//! P0-1 Execution State Classification & Evidence-Based Stuck-Turn Recovery.
//!
//! Platform- and provider-agnostic diagnostics allowing operators and watchdogs to distinguish:
//! - `Idle` (0)
//! - `ModelWaiting` (1)
//! - `CommandExecuting` (2)
//! - `BuildTesting` (3) — long-running compile/test command, even when silent for >40m
//! - `ApprovalWaiting` (4)
//! - `SleepWaking` (5) — within post-sleep wake grace window
//! - `TelemetryLost` (6) — missing or stale process/heartbeat telemetry (insufficient evidence)
//! - `TrulyStalled` (7) — sufficient positive evidence that a turn is stuck
//!
//! Hard invariants:
//! 1. Pure numeric enum wire serialization (`#[repr(u8)]` / `#[repr(u16)]`), zero presentation strings.
//! 2. Command exit code (`command_exit_code`) and turn outcome (`turn_outcome`) are ALWAYS stored
//!    and reported separately — a hung turn after exit code 0 is NEVER misclassified as a test failure.
//! 3. Process telemetry freshness is tracked independently of plain heartbeats; a plain heartbeat
//!    NEVER refreshes stale process evidence.
//! 4. Fresh forward progress (`progress_seq` advance or `TurnChunk`) restarts the silence window.
//! 5. Targeted turn recovery is strictly two-phase: Hub requests `recover_turn` with explicit
//!    `target_turn_id` + `recovery_request_id` + `expected_progress_seq` ONLY to a connected,
//!    capable node, and NEVER releases occupancy or unlocks downstream until the node explicitly
//!    confirms `RecoveryConfirmationCode::TargetStopped`. Disconnected/legacy/failed/unknown cases
//!    escalate to human without releasing occupancy.

use std::collections::{HashMap, HashSet};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ErrCode, LifecycleState, PhaseCode, ReasonCode};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::node_registry::{NodeRecord, PendingTurn};

pub const RELIABILITY_EXT_NS: &str = "khora.reliability";
pub const RECOVERY_AUDIT_EXT_KEY: &str = "turn_recovery_audit";
/// `NodeContract.protocol_caps` bit advertising support for targeted single-turn recovery
/// (`op=107 action="recover_turn"` with explicit `target_turn_id` + `recover_turn_result` confirmation).
pub const PROTOCOL_CAP_TARGETED_TURN_RECOVERY: u64 = 1 << 0;
const MAX_RECOVERY_AUDIT_ENTRIES: usize = 200;

macro_rules! impl_numeric_enum_u8 {
    ($ty:ident { $($variant:ident = $val:expr),+ $(,)? }) => {
        impl TryFrom<u8> for $ty {
            type Error = ErrCode;
            fn try_from(v: u8) -> Result<Self, Self::Error> {
                match v {
                    $($val => Ok(Self::$variant),)+
                    _ => Err(ErrCode::InvalidPayload),
                }
            }
        }

        impl Serialize for $ty {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u8(*self as u8)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = u8::deserialize(deserializer)?;
                Self::try_from(raw)
                    .map_err(|_| serde::de::Error::custom(format!("invalid numeric code {raw}")))
            }
        }
    };
}

macro_rules! impl_numeric_enum_u16 {
    ($ty:ident { $($variant:ident = $val:expr),+ $(,)? }) => {
        impl TryFrom<u16> for $ty {
            type Error = ErrCode;
            fn try_from(v: u16) -> Result<Self, Self::Error> {
                match v {
                    $($val => Ok(Self::$variant),)+
                    _ => Err(ErrCode::InvalidPayload),
                }
            }
        }

        impl Serialize for $ty {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u16(*self as u16)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let raw = u16::deserialize(deserializer)?;
                Self::try_from(raw)
                    .map_err(|_| serde::de::Error::custom(format!("invalid numeric code {raw}")))
            }
        }
    };
}

/// Pure-numeric fine-grained execution classification for a node or active turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ExecutionActivityKind {
    Idle = 0,
    ModelWaiting = 1,
    CommandExecuting = 2,
    BuildTesting = 3,
    ApprovalWaiting = 4,
    SleepWaking = 5,
    TelemetryLost = 6,
    TrulyStalled = 7,
}

impl_numeric_enum_u8!(ExecutionActivityKind {
    Idle = 0,
    ModelWaiting = 1,
    CommandExecuting = 2,
    BuildTesting = 3,
    ApprovalWaiting = 4,
    SleepWaking = 5,
    TelemetryLost = 6,
    TrulyStalled = 7,
});

/// Pure-numeric turn-level conclusion, strictly decoupled from any command's process exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TurnOutcome {
    Running = 0,
    Completed = 1,
    Failed = 2,
    RecoveredFromStall = 3,
    EscalatedToHuman = 4,
    Cancelled = 5,
    RecoveryPendingConfirmation = 6,
}

impl_numeric_enum_u8!(TurnOutcome {
    Running = 0,
    Completed = 1,
    Failed = 2,
    RecoveredFromStall = 3,
    EscalatedToHuman = 4,
    Cancelled = 5,
    RecoveryPendingConfirmation = 6,
});

/// Pure-numeric rule code explaining why a turn received its classification or outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum ExecutionRuleCode {
    ModelWaitingActive = 100,
    ReportedCommandExecuting = 101,
    ReportedBuildTesting = 102,
    ActiveCommandChildProcess = 110,
    ActiveBuildOrTestChildProcess = 111,
    PostCommandSettling = 120,
    FreshProgressResetSilenceWindow = 121,
    ApprovalPending = 200,
    SleepWakeGrace = 201,
    TelemetryStaleOrLost = 300,
    ProcessTelemetryStaleAfterPlainHeartbeat = 301,
    PostCommandExitZeroChildrenHung = 400,
    ExplicitStalledZeroChildren = 401,
    LongSilenceInsufficientEvidence = 402,
    TurnDoneReceived = 500,
    RecoveryConfirmedTargetStopped = 501,
}

impl_numeric_enum_u16!(ExecutionRuleCode {
    ModelWaitingActive = 100,
    ReportedCommandExecuting = 101,
    ReportedBuildTesting = 102,
    ActiveCommandChildProcess = 110,
    ActiveBuildOrTestChildProcess = 111,
    PostCommandSettling = 120,
    FreshProgressResetSilenceWindow = 121,
    ApprovalPending = 200,
    SleepWakeGrace = 201,
    TelemetryStaleOrLost = 300,
    ProcessTelemetryStaleAfterPlainHeartbeat = 301,
    PostCommandExitZeroChildrenHung = 400,
    ExplicitStalledZeroChildren = 401,
    LongSilenceInsufficientEvidence = 402,
    TurnDoneReceived = 500,
    RecoveryConfirmedTargetStopped = 501,
});

/// Pure-numeric outcome of evaluating, requesting, or confirming targeted stuck-turn recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RecoveryActionOutcome {
    RecoveredTargetTurn = 1,
    RequestedPendingConfirmation = 2,
    AbortedNewProgress = 3,
    BlockedNotStalled = 4,
    EscalatedInsufficientEvidence = 5,
    EscalatedAttemptLimitReached = 6,
    EscalatedNodeUnavailable = 7,
    EscalatedNodeUnsupported = 8,
    EscalatedDeliveryFailed = 9,
    EscalatedConfirmTimeout = 10,
    EscalatedUnknownState = 11,
    TargetAlreadyFinished = 12,
}

impl_numeric_enum_u8!(RecoveryActionOutcome {
    RecoveredTargetTurn = 1,
    RequestedPendingConfirmation = 2,
    AbortedNewProgress = 3,
    BlockedNotStalled = 4,
    EscalatedInsufficientEvidence = 5,
    EscalatedAttemptLimitReached = 6,
    EscalatedNodeUnavailable = 7,
    EscalatedNodeUnsupported = 8,
    EscalatedDeliveryFailed = 9,
    EscalatedConfirmTimeout = 10,
    EscalatedUnknownState = 11,
    TargetAlreadyFinished = 12,
});

/// Pure-numeric explicit confirmation code returned by an execution node after handling
/// `op=107 action="recover_turn"` (NEVER inferred from a generic `op=900` ACK).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RecoveryConfirmationCode {
    TargetStopped = 1,
    AbortedNewProgress = 2,
    TargetAlreadyFinished = 3,
    TargetNotFoundOrUnknown = 4,
    UnsupportedAction = 5,
    StopFailed = 6,
}

impl_numeric_enum_u8!(RecoveryConfirmationCode {
    TargetStopped = 1,
    AbortedNewProgress = 2,
    TargetAlreadyFinished = 3,
    TargetNotFoundOrUnknown = 4,
    UnsupportedAction = 5,
    StopFailed = 6,
});

/// Optional execution telemetry sample sent by a node via `op=103` (`execution` field)
/// or `POST /v1/nodes/{node_id}/telemetry`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionTelemetry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<ExecutionActivityKind>,
    /// Number of active child processes for this turn (`Some(0)` proves no child command/build is alive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_child_processes: Option<u32>,
    /// Exit code of the most recently finished command in this turn (independent of turn outcome).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_command_exit_code: Option<i32>,
    /// Unix timestamp (sec) when the most recent command exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_command_finished_at: Option<i64>,
    /// Optional short sanitized label of the running or last command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_label: Option<String>,
    /// Monotonically increasing progress counter incremented on genuine forward progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_seq: Option<u64>,
    /// Unix timestamp (sec) when the host/node woke from OS sleep, if observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_wake_ts: Option<i64>,
    /// Unix timestamp (sec) when this sample was observed on the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_at: Option<i64>,
}

/// Configurable thresholds governing stall classification and safe auto-recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StallPolicyConfig {
    /// Post-command silence window (sec) after a command exits with 0 active child processes
    /// before declaring `TrulyStalled`.
    pub post_command_stall_sec: u64,
    /// General model/turn silence threshold (sec) used for human alerting when no child process is active.
    pub generic_stall_alert_sec: u64,
    /// Maximum age (sec) of node heartbeat or process telemetry before declaring `TelemetryLost`.
    pub telemetry_stale_sec: u64,
    /// Post-sleep wake grace window (sec) during which turns are classified `SleepWaking` (never killed).
    pub wake_grace_sec: u64,
    /// Maximum automatic recoveries allowed per turn before escalating to human.
    pub max_recovery_attempts_per_turn: u32,
    /// Maximum automatic recoveries allowed per node within `node_recovery_window_sec`.
    pub max_recovery_attempts_per_node: u32,
    /// Sliding window (sec) for per-node recovery rate limiting.
    pub node_recovery_window_sec: u64,
    /// Maximum seconds to wait for explicit node confirmation of a `recover_turn` request before
    /// escalating to human (occupancy remains held until explicit confirmation or manual override).
    #[serde(default = "default_recovery_confirm_timeout_sec")]
    pub recovery_confirm_timeout_sec: u64,
}

const fn default_recovery_confirm_timeout_sec() -> u64 {
    60
}

impl Default for StallPolicyConfig {
    fn default() -> Self {
        Self {
            post_command_stall_sec: 180,
            generic_stall_alert_sec: 600,
            telemetry_stale_sec: 120,
            wake_grace_sec: 120,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
            recovery_confirm_timeout_sec: default_recovery_confirm_timeout_sec(),
        }
    }
}

/// Structured, numeric-coded evidence explaining WHY a turn/node received its classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionDecisionBasis {
    pub lifecycle_state: u8,
    pub reason_code: u16,
    pub last_activity_ts: i64,
    pub last_heartbeat_ts: i64,
    pub last_telemetry_ts: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_process_telemetry_ts: Option<i64>,
    pub silence_sec: i64,
    pub heartbeat_age_sec: i64,
    pub telemetry_age_sec: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_telemetry_age_sec: Option<i64>,
    pub active_child_processes: Option<u32>,
    pub last_command_exit_code: Option<i32>,
    pub last_command_finished_at: Option<i64>,
    pub post_command_silence_sec: Option<i64>,
    pub pending_approval: bool,
    pub within_wake_grace: bool,
    pub progress_seq: u64,
    pub sufficient_evidence_for_recovery: bool,
    pub rule_code: ExecutionRuleCode,
}

/// Diagnostic snapshot for a single active turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnExecutionView {
    pub node_id: String,
    pub turn_id: String,
    pub space_id: String,
    pub activity: ExecutionActivityKind,
    pub last_activity_ts: i64,
    pub command_exit_code: Option<i32>,
    pub command_label: Option<String>,
    pub turn_outcome: TurnOutcome,
    pub recovery_attempts: u32,
    pub pending_recovery_request_id: Option<String>,
    pub escalated_to_human: bool,
    pub alert_emitted: bool,
    pub decision_basis: ExecutionDecisionBasis,
}

/// Diagnostic snapshot for a node and all of its active turns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeExecutionView {
    pub node_id: String,
    pub lifecycle_state: LifecycleState,
    pub reason_code: ReasonCode,
    pub activity: ExecutionActivityKind,
    pub supports_targeted_recovery: bool,
    pub last_activity_ts: i64,
    pub last_heartbeat_ts: i64,
    pub last_telemetry_ts: i64,
    pub active_turns: Vec<TurnExecutionView>,
    pub recent_turn_outcomes: Vec<TurnOutcomeRecord>,
}

/// Immutable summary preserved after a turn ends or is recovered so command exit code
/// and turn conclusion remain independently auditable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnOutcomeRecord {
    pub turn_id: String,
    pub node_id: String,
    pub space_id: String,
    pub command_exit_code: Option<i32>,
    pub command_label: Option<String>,
    pub turn_outcome: TurnOutcome,
    pub status_code: Option<u16>,
    pub recovery_attempts: u32,
    pub escalated_to_human: bool,
    pub decision_rule_code: ExecutionRuleCode,
    pub recorded_at: i64,
}

/// Pending targeted recovery awaiting explicit node confirmation (`RecoveryConfirmationCode::TargetStopped`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingTurnRecovery {
    pub recovery_request_id: String,
    pub actor_id: String,
    pub node_id: String,
    pub turn_id: String,
    pub space_id: String,
    pub expected_progress_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_command_finished_at: Option<i64>,
    pub reset_subtask: bool,
    pub command_exit_code: Option<i32>,
    pub command_label: Option<String>,
    pub decision_rule_code: ExecutionRuleCode,
    pub requested_at: i64,
}

/// Explicit recovery confirmation reported by the execution node to Hub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecoveryConfirmation {
    pub recovery_request_id: String,
    pub target_turn_id: String,
    pub result_code: RecoveryConfirmationCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_progress_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_child_processes: Option<u32>,
}

/// Persisted audit record for every recovery evaluation, request, or confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecoveryAuditRecord {
    pub audit_id: String,
    pub ts: i64,
    pub actor_id: String,
    pub node_id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_request_id: Option<String>,
    pub activity: ExecutionActivityKind,
    pub outcome: RecoveryActionOutcome,
    pub command_exit_code: Option<i32>,
    pub turn_outcome: TurnOutcome,
    pub recovery_attempt_number: u32,
    pub escalated_to_human: bool,
    pub decision_basis: ExecutionDecisionBasis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Result of a targeted single-turn recovery request or confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecoveryResult {
    pub recovered: bool,
    pub pending_confirmation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_request_id: Option<String>,
    pub outcome: RecoveryActionOutcome,
    pub node_id: String,
    pub turn_id: String,
    pub command_exit_code: Option<i32>,
    pub turn_outcome: TurnOutcome,
    pub escalated_to_human: bool,
    pub audit: TurnRecoveryAuditRecord,
}

/// Durable per-turn recovery attempt counter persisted independently of the bounded audit log
/// so audit rotation never resets per-turn recovery limits across Hub restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTurnRecoveryCounter {
    pub node_id: String,
    pub turn_id: String,
    pub recovery_attempts: u32,
    #[serde(default)]
    pub counted_recovery_request_ids: Vec<String>,
    #[serde(default)]
    pub escalated_to_human: bool,
}

/// Durable per-turn telemetry and stall-alert deduplication snapshot persisted across Hub restarts
/// so post-request progress/active evidence and stall alert deduplication survive restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTurnTelemetrySnapshot {
    pub node_id: String,
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_activity: Option<ExecutionActivityKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_activity_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_child_processes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_child_processes_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_command_exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_command_exit_code_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_command_finished_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_command_finished_at_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_label_ts: Option<i64>,
    #[serde(default)]
    pub progress_seq: u64,
    #[serde(default)]
    pub has_telemetry_progress_seq: bool,
    #[serde(default)]
    pub last_progress_ts: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_process_telemetry_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_second_conflict_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_wake_ts: Option<i64>,
    #[serde(default)]
    pub alerted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerted_progress_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerted_command_finished_at: Option<i64>,
}

/// Durable per-node sliding-window recovery attempt record (deduplicated by
/// `recovery_request_id`) persisted independently of the bounded audit log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedNodeRecoveryAttempt {
    pub node_id: String,
    pub recovery_request_id: String,
    pub ts: i64,
}

/// Alert emitted when a turn crosses its stall window (deduplicated to at most once per turn/window).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionStallAlert {
    pub node_id: String,
    pub turn_id: String,
    pub space_id: String,
    pub activity: ExecutionActivityKind,
    pub silent_sec: i64,
    pub command_exit_code: Option<i32>,
    pub sufficient_evidence_for_recovery: bool,
    pub escalated_to_human: bool,
    pub decision_basis: ExecutionDecisionBasis,
}

#[derive(Debug, Clone, Default)]
struct TurnTelemetryState {
    reported_activity: Option<ExecutionActivityKind>,
    reported_activity_ts: Option<i64>,
    active_child_processes: Option<u32>,
    active_child_processes_ts: Option<i64>,
    last_command_exit_code: Option<i32>,
    last_command_exit_code_ts: Option<i64>,
    last_command_finished_at: Option<i64>,
    last_command_finished_at_ts: Option<i64>,
    command_label: Option<String>,
    command_label_ts: Option<i64>,
    progress_seq: u64,
    has_telemetry_progress_seq: bool,
    last_progress_ts: i64,
    /// Timestamp of the last explicit child-process observation (`active_child_processes`).
    /// NEVER refreshed by plain `HeartbeatPayload` or partial exit-code-only telemetry!
    last_process_telemetry_ts: Option<i64>,
    /// Timestamp of an ambiguous same-second conflicting telemetry observation without an
    /// orderable sequence advance; recovery is deferred until a strictly newer unambiguous
    /// process snapshot arrives.
    same_second_conflict_ts: Option<i64>,
    last_wake_ts: Option<i64>,
    recovery_attempts: u32,
    counted_recovery_request_ids: HashSet<String>,
    pending_recovery: Option<PendingTurnRecovery>,
    escalated_to_human: bool,
    alerted: bool,
    alerted_progress_seq: Option<u64>,
    alerted_command_finished_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LiveConnectionRecoveryCaps {
    protocol_caps: Option<u64>,
    recovery_protocol_version: Option<u8>,
}

#[derive(Debug, Clone, Default)]
struct ExecutionTrackerState {
    policy: StallPolicyConfig,
    /// Per `(node_id, turn_id)` live telemetry & progress tracking.
    turns: HashMap<(String, String), TurnTelemetryState>,
    /// Per `node_id` latest wake timestamp, plain heartbeat timestamp, and process telemetry timestamp.
    node_wake_ts: HashMap<String, i64>,
    node_heartbeat_ts: HashMap<String, i64>,
    node_process_telemetry_ts: HashMap<String, i64>,
    /// Per `node_id` live WS connection recovery capability declaration (distinct from pre-seeded
    /// `NodeContract` metadata so legacy connections cannot be misclassified and capable
    /// connections advertising `protocol_caps=1` or `recovery_protocol_version>=1` are recognized).
    node_live_recovery_caps: HashMap<String, LiveConnectionRecoveryCaps>,
    /// Per `node_id` `(recovery_request_id, ts)` records of counted recovery attempts (for
    /// deduplicated sliding-window rate limiting across restarts and audit log rotation).
    node_recovery_history: HashMap<String, Vec<(String, i64)>>,
    /// Alerted `turn_id` keys ensuring single alert per declared stall window.
    alerted_turns: HashSet<String>,
    /// Preserved terminal/recovered turn outcomes (decoupling command_exit_code from turn_outcome).
    outcomes: HashMap<String, TurnOutcomeRecord>,
    /// Append-only (bounded) recovery audit log.
    audit_log: Vec<TurnRecoveryAuditRecord>,
    audit_seq: u64,
    request_seq: u64,
}

/// Opaque transactional snapshot of [`ExecutionTracker`] for rollback on storage write failures.
#[derive(Debug, Clone)]
pub struct ExecutionTrackerSnapshot(ExecutionTrackerState);

/// Thread-safe execution diagnostics & stuck-turn recovery tracker owned by `HubEngine`.
#[derive(Debug, Default)]
pub struct ExecutionTracker {
    inner: RwLock<ExecutionTrackerState>,
}

impl ExecutionTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, ExecutionTrackerState>, ErrCode> {
        self.inner.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, ExecutionTrackerState>, ErrCode> {
        self.inner.write().map_err(|_| ErrCode::InternalError)
    }

    /// Returns the active [`StallPolicyConfig`].
    #[must_use]
    pub fn policy(&self) -> StallPolicyConfig {
        self.inner.read().map(|g| g.policy).unwrap_or_default()
    }

    /// Updates [`StallPolicyConfig`].
    pub fn set_policy(&self, policy: StallPolicyConfig) -> Result<(), ErrCode> {
        let mut state = self.write_state()?;
        state.policy = policy;
        Ok(())
    }

    /// Captures a complete transactional snapshot of tracker state for rollback on write failures.
    #[must_use]
    pub fn snapshot_state(&self) -> ExecutionTrackerSnapshot {
        ExecutionTrackerSnapshot(self.inner.read().map(|g| g.clone()).unwrap_or_default())
    }

    /// Restores a previously captured [`ExecutionTrackerSnapshot`] after a failed durable write.
    pub fn restore_state(&self, snapshot: ExecutionTrackerSnapshot) {
        if let Ok(mut state) = self.write_state() {
            *state = snapshot.0;
        }
    }

    /// Records the targeted-recovery capabilities declared by a node on its active `op=101`
    /// connection (`protocol_caps` bitmask and/or `recovery_protocol_version`).
    ///
    /// When either field is `Some(_)`, the live connection declaration takes precedence over
    /// pre-seeded `NodeContract` metadata so old nodes explicitly declaring `0` are not
    /// misclassified and capable nodes declaring `protocol_caps=1` are recognized.
    pub fn set_node_connection_recovery_caps(
        &self,
        node_id: &str,
        protocol_caps: Option<u64>,
        recovery_protocol_version: Option<u8>,
    ) {
        if let Ok(mut state) = self.write_state() {
            if protocol_caps.is_none() && recovery_protocol_version.is_none() {
                state.node_live_recovery_caps.remove(node_id);
            } else {
                state.node_live_recovery_caps.insert(
                    node_id.to_string(),
                    LiveConnectionRecoveryCaps {
                        protocol_caps,
                        recovery_protocol_version,
                    },
                );
            }
        }
    }

    /// Records the targeted recovery protocol version advertised by a node on `op=101 NodeRegister`.
    pub fn set_node_recovery_protocol_version(&self, node_id: &str, version: u8) {
        self.set_node_connection_recovery_caps(
            node_id,
            None,
            if version == 0 { None } else { Some(version) },
        );
    }

    /// Returns `true` if `rec` advertises targeted turn recovery support either via the live
    /// `op=101` connection declaration (`protocol_caps & PROTOCOL_CAP_TARGETED_TURN_RECOVERY` or
    /// `recovery_protocol_version >= 1`), or (when the connection omitted both fields) via
    /// pre-seeded `NodeContract.protocol_caps`.
    #[must_use]
    pub fn node_supports_targeted_recovery(&self, rec: &NodeRecord) -> bool {
        self.inner
            .read()
            .ok()
            .is_some_and(|g| supports_targeted_recovery_inner(&g, rec))
    }

    /// Hydrates persisted recovery audit records from storage on startup.
    pub fn hydrate_audit_log(&self, records: Vec<TurnRecoveryAuditRecord>) {
        self.hydrate_persisted_state(records, Vec::new(), Vec::new());
    }

    /// Hydrates durable recovery audit records, pending recovery requests, and terminal/recovered
    /// turn outcomes from SQLite on Hub startup.
    pub fn hydrate_persisted_state(
        &self,
        records: Vec<TurnRecoveryAuditRecord>,
        pending_recoveries: Vec<PendingTurnRecovery>,
        outcomes: Vec<TurnOutcomeRecord>,
    ) {
        if let Ok(mut state) = self.write_state() {
            let mut max_audit_seq = records.len() as u64;
            let mut max_req_seq = 0_u64;
            for rec in &records {
                if let Some(seq) = parse_trailing_seq(&rec.audit_id) {
                    max_audit_seq = max_audit_seq.max(seq);
                }
                if let Some(ref rid) = rec.recovery_request_id
                    && let Some(seq) = parse_trailing_seq(rid)
                {
                    max_req_seq = max_req_seq.max(seq);
                }
            }
            state.audit_seq = state.audit_seq.max(max_audit_seq);
            state.audit_log = records;
            state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);

            // Rebuild per-turn & per-node unique recovery attempt counters from persisted audits
            // so Hub restarts never reset attempt limits.
            let audit_for_counts: Vec<(String, String, String, i64)> = state
                .audit_log
                .iter()
                .filter_map(|rec| {
                    let counts_as_attempt = matches!(
                        rec.outcome,
                        RecoveryActionOutcome::RecoveredTargetTurn
                            | RecoveryActionOutcome::EscalatedConfirmTimeout
                            | RecoveryActionOutcome::EscalatedUnknownState
                            | RecoveryActionOutcome::EscalatedNodeUnsupported
                            | RecoveryActionOutcome::EscalatedInsufficientEvidence
                    );
                    if counts_as_attempt {
                        rec.recovery_request_id.as_ref().map(|rid| {
                            (
                                rec.node_id.clone(),
                                rec.turn_id.clone(),
                                rid.clone(),
                                rec.ts,
                            )
                        })
                    } else {
                        None
                    }
                })
                .collect();
            for (nid, tid, rid, ts) in audit_for_counts {
                let entry = state.turns.entry((nid.clone(), tid)).or_default();
                if entry.counted_recovery_request_ids.insert(rid.clone()) {
                    entry.recovery_attempts = entry.recovery_attempts.saturating_add(1);
                }
                let hist = state.node_recovery_history.entry(nid).or_default();
                if !hist.iter().any(|(existing_rid, _)| existing_rid == &rid) {
                    hist.push((rid, ts));
                }
            }

            for pending in pending_recoveries {
                if let Some(seq) = parse_trailing_seq(&pending.recovery_request_id) {
                    max_req_seq = max_req_seq.max(seq);
                }
                let entry = state
                    .turns
                    .entry((pending.node_id.clone(), pending.turn_id.clone()))
                    .or_default();
                entry.progress_seq = entry.progress_seq.max(pending.expected_progress_seq);
                if pending.expected_progress_seq > 1 {
                    entry.has_telemetry_progress_seq = true;
                }
                if entry.last_command_exit_code.is_none() {
                    entry.last_command_exit_code = pending.command_exit_code;
                }
                if entry.command_label.is_none() {
                    entry.command_label = pending.command_label.clone();
                }
                entry.pending_recovery = Some(pending);
            }
            state.request_seq = state.request_seq.max(max_req_seq);

            for out in outcomes {
                state.outcomes.insert(out.turn_id.clone(), out);
            }
        }
    }

    /// Hydrates durable per-turn recovery attempt counters and per-node sliding-window attempt
    /// records independently of the bounded 200-row audit log, deduplicating by
    /// `recovery_request_id` so audit rotation never resets rate limits across restarts.
    pub fn hydrate_persisted_recovery_limits(
        &self,
        turn_counters: Vec<PersistedTurnRecoveryCounter>,
        node_attempts: Vec<PersistedNodeRecoveryAttempt>,
    ) {
        if let Ok(mut state) = self.write_state() {
            let mut max_req_seq = state.request_seq;
            for counter in turn_counters {
                for rid in &counter.counted_recovery_request_ids {
                    if let Some(seq) = parse_trailing_seq(rid) {
                        max_req_seq = max_req_seq.max(seq);
                    }
                }
                let entry = state
                    .turns
                    .entry((counter.node_id, counter.turn_id))
                    .or_default();
                for rid in counter.counted_recovery_request_ids {
                    entry.counted_recovery_request_ids.insert(rid);
                }
                let unique_len =
                    u32::try_from(entry.counted_recovery_request_ids.len()).unwrap_or(u32::MAX);
                entry.recovery_attempts = entry
                    .recovery_attempts
                    .max(counter.recovery_attempts)
                    .max(unique_len);
                entry.escalated_to_human |= counter.escalated_to_human;
            }
            for attempt in node_attempts {
                if let Some(seq) = parse_trailing_seq(&attempt.recovery_request_id) {
                    max_req_seq = max_req_seq.max(seq);
                }
                let hist = state
                    .node_recovery_history
                    .entry(attempt.node_id)
                    .or_default();
                if !hist
                    .iter()
                    .any(|(rid, _)| rid == &attempt.recovery_request_id)
                {
                    hist.push((attempt.recovery_request_id, attempt.ts));
                }
            }
            state.request_seq = state.request_seq.max(max_req_seq);
        }
    }

    /// Exports durable per-turn recovery attempt counters and per-node sliding-window attempt
    /// records independently of the bounded audit log.
    #[must_use]
    pub fn export_persisted_recovery_limits(
        &self,
    ) -> (
        Vec<PersistedTurnRecoveryCounter>,
        Vec<PersistedNodeRecoveryAttempt>,
    ) {
        self.inner
            .read()
            .map(|g| {
                let mut turn_counters: Vec<PersistedTurnRecoveryCounter> = g
                    .turns
                    .iter()
                    .filter(|(_, t)| {
                        t.recovery_attempts > 0
                            || !t.counted_recovery_request_ids.is_empty()
                            || t.escalated_to_human
                    })
                    .map(|((node_id, turn_id), t)| {
                        let mut rids: Vec<String> =
                            t.counted_recovery_request_ids.iter().cloned().collect();
                        rids.sort();
                        PersistedTurnRecoveryCounter {
                            node_id: node_id.clone(),
                            turn_id: turn_id.clone(),
                            recovery_attempts: t.recovery_attempts,
                            counted_recovery_request_ids: rids,
                            escalated_to_human: t.escalated_to_human,
                        }
                    })
                    .collect();
                turn_counters.sort_by(|a, b| {
                    a.node_id
                        .cmp(&b.node_id)
                        .then_with(|| a.turn_id.cmp(&b.turn_id))
                });

                let mut node_attempts: Vec<PersistedNodeRecoveryAttempt> = g
                    .node_recovery_history
                    .iter()
                    .flat_map(|(node_id, hist)| {
                        hist.iter().map(|(rid, ts)| PersistedNodeRecoveryAttempt {
                            node_id: node_id.clone(),
                            recovery_request_id: rid.clone(),
                            ts: *ts,
                        })
                    })
                    .collect();
                node_attempts.sort_by(|a, b| {
                    a.node_id
                        .cmp(&b.node_id)
                        .then_with(|| a.ts.cmp(&b.ts))
                        .then_with(|| a.recovery_request_id.cmp(&b.recovery_request_id))
                });
                (turn_counters, node_attempts)
            })
            .unwrap_or_default()
    }

    /// Hydrates durable per-turn telemetry and stall-alert deduplication snapshots from SQLite
    /// on Hub startup so post-request progress/active evidence and stall-alert dedup survive restarts.
    pub fn hydrate_persisted_turn_telemetry(&self, snapshots: Vec<PersistedTurnTelemetrySnapshot>) {
        if let Ok(mut state) = self.write_state() {
            for snap in snapshots {
                let nid = snap.node_id.clone();
                let tid = snap.turn_id.clone();
                let entry = state.turns.entry((snap.node_id, snap.turn_id)).or_default();
                if snap.reported_activity_ts.is_some()
                    && entry
                        .reported_activity_ts
                        .is_none_or(|p| snap.reported_activity_ts.unwrap_or(0) >= p)
                {
                    entry.reported_activity = snap.reported_activity;
                    entry.reported_activity_ts = snap.reported_activity_ts;
                }
                if snap.active_child_processes_ts.is_some()
                    && entry
                        .active_child_processes_ts
                        .is_none_or(|p| snap.active_child_processes_ts.unwrap_or(0) >= p)
                {
                    entry.active_child_processes = snap.active_child_processes;
                    entry.active_child_processes_ts = snap.active_child_processes_ts;
                }
                if snap.last_command_exit_code_ts.is_some()
                    && entry
                        .last_command_exit_code_ts
                        .is_none_or(|p| snap.last_command_exit_code_ts.unwrap_or(0) >= p)
                {
                    entry.last_command_exit_code = snap.last_command_exit_code;
                    entry.last_command_exit_code_ts = snap.last_command_exit_code_ts;
                }
                if snap.last_command_finished_at_ts.is_some()
                    && entry
                        .last_command_finished_at_ts
                        .is_none_or(|p| snap.last_command_finished_at_ts.unwrap_or(0) >= p)
                {
                    entry.last_command_finished_at = snap.last_command_finished_at;
                    entry.last_command_finished_at_ts = snap.last_command_finished_at_ts;
                }
                if snap.command_label_ts.is_some()
                    && entry
                        .command_label_ts
                        .is_none_or(|p| snap.command_label_ts.unwrap_or(0) >= p)
                {
                    entry.command_label = snap.command_label;
                    entry.command_label_ts = snap.command_label_ts;
                }
                if snap.progress_seq > entry.progress_seq {
                    entry.progress_seq = snap.progress_seq;
                }
                entry.has_telemetry_progress_seq |= snap.has_telemetry_progress_seq;
                entry.last_progress_ts = entry.last_progress_ts.max(snap.last_progress_ts);
                if let Some(pts) = snap.last_process_telemetry_ts {
                    entry.last_process_telemetry_ts =
                        Some(entry.last_process_telemetry_ts.map_or(pts, |p| p.max(pts)));
                }
                if let Some(cts) = snap.same_second_conflict_ts {
                    entry.same_second_conflict_ts =
                        Some(entry.same_second_conflict_ts.map_or(cts, |p| p.max(cts)));
                }
                if let Some(wts) = snap.last_wake_ts {
                    entry.last_wake_ts = Some(entry.last_wake_ts.map_or(wts, |p| p.max(wts)));
                }
                if snap.alerted
                    && snap.alerted_progress_seq == Some(entry.progress_seq)
                    && snap.alerted_command_finished_at == entry.last_command_finished_at
                {
                    entry.alerted = true;
                    entry.alerted_progress_seq = snap.alerted_progress_seq;
                    entry.alerted_command_finished_at = snap.alerted_command_finished_at;
                    state.alerted_turns.insert(tid);
                }
                if let Some(pts) = snap.last_process_telemetry_ts {
                    state
                        .node_process_telemetry_ts
                        .entry(nid.clone())
                        .and_modify(|p| *p = (*p).max(pts))
                        .or_insert(pts);
                }
                if let Some(wts) = snap.last_wake_ts {
                    state
                        .node_wake_ts
                        .entry(nid)
                        .and_modify(|p| *p = (*p).max(wts))
                        .or_insert(wts);
                }
            }
        }
    }

    /// Hydrates durable per-node wake timestamps from SQLite on Hub startup.
    pub fn hydrate_persisted_node_wakes(&self, wakes: HashMap<String, i64>) {
        if let Ok(mut state) = self.write_state() {
            for (nid, wts) in wakes {
                state
                    .node_wake_ts
                    .entry(nid)
                    .and_modify(|p| *p = (*p).max(wts))
                    .or_insert(wts);
            }
        }
    }

    /// Exports durable per-node wake timestamps for SQLite persistence.
    #[must_use]
    pub fn export_persisted_node_wakes(&self) -> HashMap<String, i64> {
        self.inner
            .read()
            .map(|g| g.node_wake_ts.clone())
            .unwrap_or_default()
    }

    /// Hydrates durable alerted turn IDs from SQLite on Hub startup so restarts never re-fire
    /// duplicate stall alerts for already-alerted turns.
    pub fn hydrate_persisted_alerted_turns(&self, alerted: Vec<String>) {
        if let Ok(mut state) = self.write_state() {
            for turn_id in alerted {
                let tid = turn_id.trim();
                if !tid.is_empty() {
                    state.alerted_turns.insert(tid.to_string());
                }
            }
        }
    }

    /// Exports bounded alerted turn IDs (latest 200) for SQLite persistence.
    #[must_use]
    pub fn export_persisted_alerted_turns(&self) -> Vec<String> {
        self.inner
            .read()
            .map(|g| {
                let mut ids: Vec<String> = g.alerted_turns.iter().cloned().collect();
                ids.sort();
                if ids.len() > MAX_RECOVERY_AUDIT_ENTRIES {
                    let drop_n = ids.len() - MAX_RECOVERY_AUDIT_ENTRIES;
                    ids.drain(0..drop_n);
                }
                ids
            })
            .unwrap_or_default()
    }

    /// Exports durable per-turn telemetry and stall-alert deduplication snapshots for SQLite persistence.
    #[must_use]
    pub fn export_persisted_turn_telemetry(&self) -> Vec<PersistedTurnTelemetrySnapshot> {
        self.inner
            .read()
            .map(|g| {
                let mut out: Vec<PersistedTurnTelemetrySnapshot> = g
                    .turns
                    .iter()
                    .filter(|(_, t)| {
                        t.pending_recovery.is_some()
                            || t.alerted
                            || t.progress_seq > 0
                            || t.reported_activity.is_some()
                            || t.active_child_processes.is_some()
                            || t.last_command_finished_at.is_some()
                    })
                    .map(|((node_id, turn_id), t)| PersistedTurnTelemetrySnapshot {
                        node_id: node_id.clone(),
                        turn_id: turn_id.clone(),
                        reported_activity: t.reported_activity,
                        reported_activity_ts: t.reported_activity_ts,
                        active_child_processes: t.active_child_processes,
                        active_child_processes_ts: t.active_child_processes_ts,
                        last_command_exit_code: t.last_command_exit_code,
                        last_command_exit_code_ts: t.last_command_exit_code_ts,
                        last_command_finished_at: t.last_command_finished_at,
                        last_command_finished_at_ts: t.last_command_finished_at_ts,
                        command_label: t.command_label.clone(),
                        command_label_ts: t.command_label_ts,
                        progress_seq: t.progress_seq,
                        has_telemetry_progress_seq: t.has_telemetry_progress_seq,
                        last_progress_ts: t.last_progress_ts,
                        last_process_telemetry_ts: t.last_process_telemetry_ts,
                        same_second_conflict_ts: t.same_second_conflict_ts,
                        last_wake_ts: t.last_wake_ts,
                        alerted: t.alerted,
                        alerted_progress_seq: t.alerted_progress_seq,
                        alerted_command_finished_at: t.alerted_command_finished_at,
                    })
                    .collect();
                out.sort_by(|a, b| {
                    a.node_id
                        .cmp(&b.node_id)
                        .then_with(|| a.turn_id.cmp(&b.turn_id))
                });
                out
            })
            .unwrap_or_default()
    }

    /// Exports current audit log, active pending recoveries, and preserved turn outcomes for
    /// atomic durable persistence.
    #[must_use]
    pub fn export_persisted_state(
        &self,
    ) -> (
        Vec<TurnRecoveryAuditRecord>,
        Vec<PendingTurnRecovery>,
        Vec<TurnOutcomeRecord>,
    ) {
        self.inner
            .read()
            .map(|g| {
                let mut pending: Vec<PendingTurnRecovery> = g
                    .turns
                    .values()
                    .filter_map(|t| t.pending_recovery.clone())
                    .collect();
                pending.sort_by(|a, b| a.recovery_request_id.cmp(&b.recovery_request_id));
                let mut outcomes: Vec<TurnOutcomeRecord> = g.outcomes.values().cloned().collect();
                outcomes.sort_by_key(|o| std::cmp::Reverse(o.recorded_at));
                outcomes.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
                (g.audit_log.clone(), pending, outcomes)
            })
            .unwrap_or_default()
    }

    /// Records the start of a newly dispatched turn.
    pub fn on_turn_dispatched(&self, node_id: &str, turn_id: &str, now_ts: i64) {
        if let Ok(mut state) = self.write_state() {
            let entry = state
                .turns
                .entry((node_id.to_string(), turn_id.to_string()))
                .or_default();
            entry.reported_activity = Some(ExecutionActivityKind::ModelWaiting);
            entry.progress_seq = entry.progress_seq.max(1);
            entry.last_progress_ts = now_ts;
            entry.pending_recovery = None;
            state
                .node_heartbeat_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(now_ts))
                .or_insert(now_ts);
        }
    }

    /// Records a streaming `TurnChunk` as fresh forward progress and refines inferred activity.
    /// Restarts the silence window without refreshing stale process-child telemetry.
    pub fn on_turn_chunk(
        &self,
        node_id: &str,
        turn_id: &str,
        phase_code: PhaseCode,
        delta: &str,
        now_ts: i64,
    ) {
        if let Ok(mut state) = self.write_state() {
            let entry = state
                .turns
                .entry((node_id.to_string(), turn_id.to_string()))
                .or_default();
            entry.progress_seq = entry.progress_seq.saturating_add(1);
            entry.last_progress_ts = entry.last_progress_ts.max(now_ts);
            if phase_code == PhaseCode::ToolExec {
                let inferred = classify_command_label(delta);
                if entry.reported_activity.is_none()
                    || matches!(
                        entry.reported_activity,
                        Some(ExecutionActivityKind::ModelWaiting)
                    )
                {
                    entry.reported_activity = Some(inferred);
                    entry.reported_activity_ts = Some(now_ts);
                }
            } else if matches!(phase_code, PhaseCode::OutputDelta | PhaseCode::Reasoning)
                && entry.reported_activity.is_none()
            {
                entry.reported_activity = Some(ExecutionActivityKind::ModelWaiting);
                entry.reported_activity_ts = Some(now_ts);
            }
            // Fresh progress invalidates prior stall alert and any unconfirmed recovery request.
            entry.alerted = false;
            entry.alerted_progress_seq = None;
            entry.alerted_command_finished_at = None;
            state.alerted_turns.remove(turn_id);
            state
                .node_heartbeat_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(now_ts))
                .or_insert(now_ts);
        }
    }

    /// Records node wake-up (`ReasonCode::EventWake` or OS sleep resume).
    pub fn on_node_wake(&self, node_id: &str, wake_ts: i64) {
        if let Ok(mut state) = self.write_state() {
            state
                .node_wake_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(wake_ts))
                .or_insert(wake_ts);
            state
                .node_heartbeat_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(wake_ts))
                .or_insert(wake_ts);
        }
    }

    /// Records heartbeat receipt. Plain heartbeats ONLY update `node_heartbeat_ts` and MUST NEVER
    /// refresh per-turn `last_process_telemetry_ts` (preventing stale process evidence reuse).
    pub fn on_heartbeat(&self, node_id: &str, telemetry: Option<&ExecutionTelemetry>, now_ts: i64) {
        if let Ok(mut state) = self.write_state() {
            state
                .node_heartbeat_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(now_ts))
                .or_insert(now_ts);
        }
        if let Some(tel) = telemetry {
            let _ = self.ingest_telemetry(node_id, tel, now_ts);
        }
    }

    /// Ingests structured [`ExecutionTelemetry`] reported by a node.
    /// Returns `true` when genuine new forward progress occurred (restarting the silence window).
    ///
    /// Enforces per-turn, per-field sampling order (`reported_at` monotonicity) so out-of-order
    /// late samples NEVER overwrite newer process/activity state, and tracks child-process
    /// observation freshness independently so partial exit-code-only telemetry NEVER renews stale
    /// zero-child-process evidence.
    pub fn ingest_telemetry(&self, node_id: &str, tel: &ExecutionTelemetry, now_ts: i64) -> bool {
        let sample_ts = tel.reported_at.unwrap_or(now_ts);
        let has_child_process_snapshot = tel.active_child_processes.is_some();
        let mut advanced_progress = false;

        if let Ok(mut state) = self.write_state() {
            state
                .node_heartbeat_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(sample_ts))
                .or_insert(sample_ts);
            if has_child_process_snapshot {
                state
                    .node_process_telemetry_ts
                    .entry(node_id.to_string())
                    .and_modify(|ts| *ts = (*ts).max(sample_ts))
                    .or_insert(sample_ts);
            }
            if let Some(w_ts) = tel.last_wake_ts {
                state
                    .node_wake_ts
                    .entry(node_id.to_string())
                    .and_modify(|ts| *ts = (*ts).max(w_ts))
                    .or_insert(w_ts);
            }
            if let Some(ref tid) = tel.turn_id {
                let tid_clean = tid.trim();
                if !tid_clean.is_empty() {
                    let entry = state
                        .turns
                        .entry((node_id.to_string(), tid_clean.to_string()))
                        .or_default();
                    let prev_seq = entry.progress_seq;
                    let prev_cmd_fin = entry.last_command_finished_at;
                    let has_strictly_newer_seq = tel.progress_seq.is_some_and(|seq| seq > prev_seq);

                    // Per-field monotonic timestamp merge with conservative same-second conflict
                    // resolution: strictly older samples are ignored; conflicting samples sharing
                    // the exact same `reported_at` without a strictly advancing `progress_seq`
                    // preserve the safer/active evidence and defer recovery until a strictly newer
                    // unambiguous process snapshot arrives.
                    if let Some(children) = tel.active_child_processes {
                        match entry.active_child_processes_ts {
                            None => {
                                entry.active_child_processes = Some(children);
                                entry.active_child_processes_ts = Some(sample_ts);
                                entry.last_process_telemetry_ts = Some(sample_ts);
                            }
                            Some(prev_ts)
                                if sample_ts > prev_ts
                                    || (sample_ts == prev_ts && has_strictly_newer_seq) =>
                            {
                                entry.active_child_processes = Some(children);
                                entry.active_child_processes_ts = Some(sample_ts);
                                entry.last_process_telemetry_ts = Some(sample_ts);
                            }
                            Some(prev_ts) if sample_ts == prev_ts => {
                                if let Some(prev_children) = entry.active_child_processes
                                    && prev_children != children
                                {
                                    entry.active_child_processes =
                                        Some(prev_children.max(children));
                                    entry.same_second_conflict_ts = Some(
                                        entry
                                            .same_second_conflict_ts
                                            .map_or(sample_ts, |p| p.max(sample_ts)),
                                    );
                                }
                            }
                            Some(_) => {}
                        }
                    }
                    if let Some(act) = tel.activity {
                        match entry.reported_activity_ts {
                            None => {
                                entry.reported_activity = Some(act);
                                entry.reported_activity_ts = Some(sample_ts);
                            }
                            Some(prev_ts)
                                if sample_ts > prev_ts
                                    || (sample_ts == prev_ts && has_strictly_newer_seq) =>
                            {
                                entry.reported_activity = Some(act);
                                entry.reported_activity_ts = Some(sample_ts);
                            }
                            Some(prev_ts) if sample_ts == prev_ts => {
                                if let Some(prev_act) = entry.reported_activity
                                    && prev_act != act
                                {
                                    if activity_protect_rank(act) > activity_protect_rank(prev_act)
                                    {
                                        entry.reported_activity = Some(act);
                                    }
                                    entry.same_second_conflict_ts = Some(
                                        entry
                                            .same_second_conflict_ts
                                            .map_or(sample_ts, |p| p.max(sample_ts)),
                                    );
                                }
                            }
                            Some(_) => {}
                        }
                    }
                    if let Some(exit_code) = tel.last_command_exit_code {
                        match entry.last_command_exit_code_ts {
                            None => {
                                entry.last_command_exit_code = Some(exit_code);
                                entry.last_command_exit_code_ts = Some(sample_ts);
                            }
                            Some(prev_ts)
                                if sample_ts > prev_ts
                                    || (sample_ts == prev_ts && has_strictly_newer_seq) =>
                            {
                                entry.last_command_exit_code = Some(exit_code);
                                entry.last_command_exit_code_ts = Some(sample_ts);
                            }
                            Some(prev_ts) if sample_ts == prev_ts => {
                                if entry.last_command_exit_code != Some(exit_code) {
                                    entry.same_second_conflict_ts = Some(
                                        entry
                                            .same_second_conflict_ts
                                            .map_or(sample_ts, |p| p.max(sample_ts)),
                                    );
                                }
                            }
                            Some(_) => {}
                        }
                    }
                    if let Some(cmd_fin) = tel.last_command_finished_at {
                        match entry.last_command_finished_at_ts {
                            None => {
                                entry.last_command_finished_at = Some(cmd_fin);
                                entry.last_command_finished_at_ts = Some(sample_ts);
                            }
                            Some(prev_ts)
                                if sample_ts > prev_ts
                                    || (sample_ts == prev_ts && has_strictly_newer_seq) =>
                            {
                                entry.last_command_finished_at = Some(cmd_fin);
                                entry.last_command_finished_at_ts = Some(sample_ts);
                            }
                            Some(prev_ts) if sample_ts == prev_ts => {
                                if entry.last_command_finished_at != Some(cmd_fin) {
                                    entry.same_second_conflict_ts = Some(
                                        entry
                                            .same_second_conflict_ts
                                            .map_or(sample_ts, |p| p.max(sample_ts)),
                                    );
                                }
                            }
                            Some(_) => {}
                        }
                    }
                    if let Some(ref lbl) = tel.command_label {
                        let cleaned: String = lbl.trim().chars().take(120).collect();
                        if !cleaned.is_empty()
                            && entry.command_label_ts.is_none_or(|prev| {
                                sample_ts > prev || (sample_ts == prev && has_strictly_newer_seq)
                            })
                        {
                            entry.command_label = Some(cleaned);
                            entry.command_label_ts = Some(sample_ts);
                        }
                    }
                    if let Some(w_ts) = tel.last_wake_ts {
                        entry.last_wake_ts = Some(entry.last_wake_ts.map_or(w_ts, |p| p.max(w_ts)));
                    }
                    if let Some(seq) = tel.progress_seq {
                        let had_telemetry_seq = entry.has_telemetry_progress_seq;
                        entry.has_telemetry_progress_seq = true;
                        if seq > prev_seq {
                            entry.progress_seq = seq;
                            // Separate initial historical command backfill (first telemetry seq
                            // ever seen AND first command completion timestamp >= prior activity)
                            // from genuine progress advances carrying delayed/revised command info.
                            let is_initial_past_cmd_report = !had_telemetry_seq
                                && prev_cmd_fin.is_none()
                                && tel.last_command_finished_at.is_some_and(|cmd_fin| {
                                    cmd_fin >= entry.last_progress_ts && cmd_fin < sample_ts
                                });
                            if is_initial_past_cmd_report {
                                if let Some(cmd_fin) = tel.last_command_finished_at {
                                    entry.last_progress_ts = entry.last_progress_ts.max(cmd_fin);
                                }
                            } else {
                                // Genuine new forward progress restarts the silence window!
                                entry.last_progress_ts = entry.last_progress_ts.max(sample_ts);
                                entry.alerted = false;
                                entry.alerted_progress_seq = None;
                                entry.alerted_command_finished_at = None;
                                advanced_progress = true;
                            }
                        }
                    }
                    // A strictly newer command completion timestamp is also genuine forward
                    // progress even when `progress_seq` did not increment (e.g. legacy or
                    // omitted progress_seq), whereas repeating the same completion timestamp
                    // is NOT new progress. Also treat a first command completion occurring at/after
                    // a pending recovery request or after an active alert as genuine new progress.
                    if let Some(cur_fin) = entry.last_command_finished_at
                        && (prev_cmd_fin.is_some_and(|prev| cur_fin > prev)
                            || (prev_cmd_fin.is_none()
                                && (entry
                                    .pending_recovery
                                    .as_ref()
                                    .is_some_and(|p| cur_fin >= p.requested_at)
                                    || (entry.alerted && cur_fin > entry.last_progress_ts))))
                    {
                        entry.last_progress_ts = entry.last_progress_ts.max(cur_fin);
                        entry.alerted = false;
                        entry.alerted_progress_seq = None;
                        entry.alerted_command_finished_at = None;
                        advanced_progress = true;
                    }
                    if advanced_progress {
                        state.alerted_turns.remove(tid_clean);
                    }
                }
            }
        }
        advanced_progress
    }

    /// Clears live telemetry/alert state when an active turn slot is cancelled or resolved as
    /// not-applied so stale entries do not linger after slot release.
    pub fn on_turn_cancelled(&self, node_id: &str, turn_id: &str) {
        if let Ok(mut state) = self.write_state() {
            state
                .turns
                .remove(&(node_id.to_string(), turn_id.to_string()));
            state.alerted_turns.remove(turn_id);
        }
    }

    /// Records normal completion of a turn while preserving `command_exit_code` independently.
    pub fn on_turn_completed(
        &self,
        node_id: &str,
        turn_id: &str,
        space_id: &str,
        status_code: u16,
        now_ts: i64,
    ) {
        if let Ok(mut state) = self.write_state() {
            let prev = state
                .turns
                .remove(&(node_id.to_string(), turn_id.to_string()))
                .unwrap_or_default();
            state.alerted_turns.remove(turn_id);
            let outcome = if status_code == 0 {
                TurnOutcome::Completed
            } else {
                TurnOutcome::Failed
            };
            state.outcomes.insert(
                turn_id.to_string(),
                TurnOutcomeRecord {
                    turn_id: turn_id.to_string(),
                    node_id: node_id.to_string(),
                    space_id: space_id.to_string(),
                    command_exit_code: prev.last_command_exit_code,
                    command_label: prev.command_label,
                    turn_outcome: outcome,
                    status_code: Some(status_code),
                    recovery_attempts: prev.recovery_attempts,
                    escalated_to_human: prev.escalated_to_human,
                    decision_rule_code: ExecutionRuleCode::TurnDoneReceived,
                    recorded_at: now_ts,
                },
            );
        }
    }

    /// Returns preserved outcome record for `turn_id`, if any.
    #[must_use]
    pub fn get_turn_outcome(&self, turn_id: &str) -> Option<TurnOutcomeRecord> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.outcomes.get(turn_id).cloned())
    }

    /// Returns active pending recovery for `(node_id, turn_id)`, if any.
    #[must_use]
    pub fn get_pending_recovery(
        &self,
        node_id: &str,
        turn_id: &str,
    ) -> Option<PendingTurnRecovery> {
        self.inner.read().ok().and_then(|g| {
            g.turns
                .get(&(node_id.to_string(), turn_id.to_string()))
                .and_then(|t| t.pending_recovery.clone())
        })
    }

    /// Returns recent recovery audit records (newest first).
    #[must_use]
    pub fn list_recovery_audit(&self) -> Vec<TurnRecoveryAuditRecord> {
        self.inner
            .read()
            .map(|g| g.audit_log.clone())
            .unwrap_or_default()
    }

    /// Evaluates a single active turn's fine-grained execution classification and decision basis.
    pub fn classify_turn(
        &self,
        rec: &NodeRecord,
        turn: &PendingTurn,
        has_pending_approval: bool,
        now_ts: i64,
    ) -> Result<TurnExecutionView, ErrCode> {
        let state = self.read_state()?;
        Ok(classify_turn_inner(
            &state,
            rec,
            turn,
            has_pending_approval,
            now_ts,
        ))
    }

    /// Builds a complete operator diagnostic snapshot for a single node.
    pub fn describe_node(
        &self,
        rec: &NodeRecord,
        pending_approval_turns: &HashSet<String>,
        node_has_pending_approval: bool,
        now_ts: i64,
    ) -> Result<NodeExecutionView, ErrCode> {
        let state = self.read_state()?;
        let mut active_turns = Vec::with_capacity(rec.active_turns.len());
        for turn in &rec.active_turns {
            let has_ap =
                node_has_pending_approval || pending_approval_turns.contains(&turn.turn_id);
            active_turns.push(classify_turn_inner(&state, rec, turn, has_ap, now_ts));
        }

        let node_activity = if let Some(first) = active_turns.first() {
            first.activity
        } else if rec.meta.lifecycle_state == LifecycleState::Blocked
            && rec.meta.reason_code == ReasonCode::ApprovalRequired
            || node_has_pending_approval
        {
            ExecutionActivityKind::ApprovalWaiting
        } else {
            let wake_ts = state.node_wake_ts.get(&rec.meta.node_id).copied();
            if wake_ts.is_some_and(|w| {
                now_ts.saturating_sub(w)
                    < i64::try_from(state.policy.wake_grace_sec).unwrap_or(i64::MAX)
            }) {
                ExecutionActivityKind::SleepWaking
            } else {
                ExecutionActivityKind::Idle
            }
        };

        let last_heartbeat_ts = state
            .node_heartbeat_ts
            .get(&rec.meta.node_id)
            .copied()
            .unwrap_or(rec.last_heartbeat_ts)
            .max(rec.last_heartbeat_ts);
        let last_telemetry_ts = state
            .node_process_telemetry_ts
            .get(&rec.meta.node_id)
            .copied()
            .unwrap_or(last_heartbeat_ts);

        let supports_targeted_recovery = supports_targeted_recovery_inner(&state, rec);

        let mut recent_outcomes: Vec<TurnOutcomeRecord> = state
            .outcomes
            .values()
            .filter(|o| o.node_id == rec.meta.node_id)
            .cloned()
            .collect();
        recent_outcomes.sort_by_key(|a| std::cmp::Reverse(a.recorded_at));
        recent_outcomes.truncate(20);

        Ok(NodeExecutionView {
            node_id: rec.meta.node_id.clone(),
            lifecycle_state: rec.meta.lifecycle_state,
            reason_code: rec.meta.reason_code,
            activity: node_activity,
            supports_targeted_recovery,
            last_activity_ts: rec.last_activity_ts,
            last_heartbeat_ts,
            last_telemetry_ts,
            active_turns,
            recent_turn_outcomes: recent_outcomes,
        })
    }

    /// Scans all nodes' active turns and returns deduplicated stall alerts (at most ONCE per turn
    /// within the declared stall window). Silent long builds, approval waits, sleep/wake grace,
    /// and active commands NEVER trigger stall alerts.
    pub fn evaluate_stall_alerts(
        &self,
        records: &[NodeRecord],
        pending_approval_nodes: &HashSet<String>,
        pending_approval_turns: &HashSet<String>,
        now_ts: i64,
    ) -> Result<Vec<ExecutionStallAlert>, ErrCode> {
        let mut state = self.write_state()?;
        let mut alerts = Vec::new();

        for rec in records {
            if rec.active_turns.is_empty() {
                continue;
            }
            let node_ap = pending_approval_nodes.contains(&rec.meta.node_id);
            let classified: Vec<(&PendingTurn, TurnExecutionView)> = rec
                .active_turns
                .iter()
                .map(|turn| {
                    let has_ap = node_ap || pending_approval_turns.contains(&turn.turn_id);
                    let view = classify_turn_inner(&state, rec, turn, has_ap, now_ts);
                    (turn, view)
                })
                .collect();

            for (turn, view) in &classified {
                if is_queued_behind_healthy_predecessor(turn, view, &classified) {
                    continue;
                }

                let should_alert = match view.activity {
                    ExecutionActivityKind::TrulyStalled => true,
                    ExecutionActivityKind::TelemetryLost => {
                        view.decision_basis.silence_sec
                            >= i64::try_from(state.policy.post_command_stall_sec)
                                .unwrap_or(i64::MAX)
                    }
                    _ => false,
                };
                if !should_alert {
                    continue;
                }
                if !state.alerted_turns.insert(turn.turn_id.clone()) {
                    continue;
                }
                if let Some(tstate) = state
                    .turns
                    .get_mut(&(rec.meta.node_id.clone(), turn.turn_id.clone()))
                {
                    tstate.alerted = true;
                    tstate.alerted_progress_seq = Some(tstate.progress_seq);
                    tstate.alerted_command_finished_at = tstate.last_command_finished_at;
                    if !view.decision_basis.sufficient_evidence_for_recovery {
                        tstate.escalated_to_human = true;
                    }
                }
                alerts.push(ExecutionStallAlert {
                    node_id: rec.meta.node_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    space_id: turn.space_id.clone(),
                    activity: view.activity,
                    silent_sec: view.decision_basis.silence_sec,
                    command_exit_code: view.command_exit_code,
                    sufficient_evidence_for_recovery: view
                        .decision_basis
                        .sufficient_evidence_for_recovery,
                    escalated_to_human: !view.decision_basis.sufficient_evidence_for_recovery,
                    decision_basis: view.decision_basis.clone(),
                });
            }
        }
        Ok(alerts)
    }

    /// Phase 1 of two-phase targeted recovery: validates evidence, fresh progress, attempt limits,
    /// live node connection, and targeted-recovery capability.
    ///
    /// NEVER marks `recovered = true` and NEVER releases occupancy! When all preconditions hold,
    /// registers a [`PendingTurnRecovery`] and returns `outcome = RequestedPendingConfirmation`
    /// so the caller delivers `op=107 action="recover_turn"` with explicit `target_turn_id` and
    /// waits for explicit `RecoveryConfirmationCode::TargetStopped`.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_recovery_request(
        &self,
        actor_id: &str,
        rec: &NodeRecord,
        turn: &PendingTurn,
        has_pending_approval: bool,
        expected_progress_seq: Option<u64>,
        node_connected: bool,
        node_supports_recovery: bool,
        reset_subtask: bool,
        note: Option<&str>,
        now_ts: i64,
    ) -> Result<
        (
            Option<PendingTurnRecovery>,
            TurnRecoveryResult,
            Vec<TurnRecoveryAuditRecord>,
        ),
        ErrCode,
    > {
        let mut state = self.write_state()?;
        let view = classify_turn_inner(&state, rec, turn, has_pending_approval, now_ts);
        let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
        let current_seq = state.turns.get(&key).map_or(0, |t| t.progress_seq);
        let current_cmd_fin = state
            .turns
            .get(&key)
            .and_then(|t| t.last_command_finished_at);
        let prev_attempts = state.turns.get(&key).map_or(0, |t| t.recovery_attempts);
        let window_i64 = i64::try_from(state.policy.node_recovery_window_sec).unwrap_or(i64::MAX);
        let recent_node_recoveries = state
            .node_recovery_history
            .get(&rec.meta.node_id)
            .map(|hist| {
                hist.iter()
                    .filter(|(_, ts)| now_ts.saturating_sub(*ts) <= window_i64)
                    .count() as u32
            })
            .unwrap_or(0);

        let existing_pending = state
            .turns
            .get(&key)
            .and_then(|t| t.pending_recovery.clone());
        let fresh_progress = expected_progress_seq.is_some_and(|exp| current_seq > exp)
            || existing_pending.as_ref().is_some_and(|p| {
                current_seq > p.expected_progress_seq
                    || current_cmd_fin.is_some_and(|fin| {
                        p.baseline_command_finished_at
                            .map_or(fin >= p.requested_at, |base| fin > base)
                    })
            });

        // Enforce single in-flight pending recovery request per turn: duplicate requests during the
        // confirmation window return the existing pending state without overwriting the request ID
        // or re-sending a second `op=107 recover_turn` frame.
        if let Some(existing) = existing_pending {
            let timed_out = is_pending_recovery_timed_out(&existing, state.policy, now_ts);
            if !fresh_progress && !timed_out {
                let audit = state
                    .audit_log
                    .iter()
                    .find(|a| {
                        a.recovery_request_id.as_deref()
                            == Some(existing.recovery_request_id.as_str())
                    })
                    .cloned()
                    .unwrap_or_else(|| TurnRecoveryAuditRecord {
                        audit_id: format!("rec_{}_{}", existing.requested_at, state.audit_seq),
                        ts: existing.requested_at,
                        actor_id: existing.actor_id.clone(),
                        node_id: rec.meta.node_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        recovery_request_id: Some(existing.recovery_request_id.clone()),
                        activity: view.activity,
                        outcome: RecoveryActionOutcome::RequestedPendingConfirmation,
                        command_exit_code: existing.command_exit_code.or(view.command_exit_code),
                        turn_outcome: TurnOutcome::RecoveryPendingConfirmation,
                        recovery_attempt_number: prev_attempts,
                        escalated_to_human: false,
                        decision_basis: view.decision_basis.clone(),
                        note: None,
                    });
                let audit_snapshot = state.audit_log.clone();
                return Ok((
                    None,
                    TurnRecoveryResult {
                        recovered: false,
                        pending_confirmation: true,
                        recovery_request_id: Some(existing.recovery_request_id),
                        outcome: RecoveryActionOutcome::RequestedPendingConfirmation,
                        node_id: rec.meta.node_id.clone(),
                        turn_id: turn.turn_id.clone(),
                        command_exit_code: existing.command_exit_code.or(view.command_exit_code),
                        turn_outcome: TurnOutcome::RecoveryPendingConfirmation,
                        escalated_to_human: false,
                        audit,
                    },
                    audit_snapshot,
                ));
            }
            if !fresh_progress && timed_out {
                let result = expire_pending_recovery_once(
                    &mut state, actor_id, rec, turn, &view, existing, now_ts,
                );
                let audit_snapshot = state.audit_log.clone();
                return Ok((None, result, audit_snapshot));
            }
            if let Some(t) = state.turns.get_mut(&key) {
                t.pending_recovery = None;
            }
        }

        let mut pending_out = None;
        let (outcome, turn_outcome, escalated, req_id_opt, audit_note) = if fresh_progress {
            (
                RecoveryActionOutcome::AbortedNewProgress,
                TurnOutcome::Running,
                false,
                None,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else if matches!(
            view.activity,
            ExecutionActivityKind::BuildTesting
                | ExecutionActivityKind::CommandExecuting
                | ExecutionActivityKind::ApprovalWaiting
                | ExecutionActivityKind::SleepWaking
                | ExecutionActivityKind::ModelWaiting
                | ExecutionActivityKind::Idle
        ) {
            (
                RecoveryActionOutcome::BlockedNotStalled,
                TurnOutcome::Running,
                false,
                None,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else if !view.decision_basis.sufficient_evidence_for_recovery {
            if let Some(t) = state.turns.get_mut(&key) {
                t.escalated_to_human = true;
            }
            (
                RecoveryActionOutcome::EscalatedInsufficientEvidence,
                TurnOutcome::EscalatedToHuman,
                true,
                None,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else if prev_attempts >= state.policy.max_recovery_attempts_per_turn
            || recent_node_recoveries >= state.policy.max_recovery_attempts_per_node
        {
            if let Some(t) = state.turns.get_mut(&key) {
                t.escalated_to_human = true;
            }
            (
                RecoveryActionOutcome::EscalatedAttemptLimitReached,
                TurnOutcome::EscalatedToHuman,
                true,
                None,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else if !node_connected {
            if let Some(t) = state.turns.get_mut(&key) {
                t.escalated_to_human = true;
            }
            (
                RecoveryActionOutcome::EscalatedNodeUnavailable,
                TurnOutcome::EscalatedToHuman,
                true,
                None,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else if !node_supports_recovery {
            if let Some(t) = state.turns.get_mut(&key) {
                t.escalated_to_human = true;
            }
            (
                RecoveryActionOutcome::EscalatedNodeUnsupported,
                TurnOutcome::EscalatedToHuman,
                true,
                None,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        } else {
            state.request_seq = state.request_seq.saturating_add(1);
            let req_id = format!("rreq_{}_{}", now_ts, state.request_seq);
            // Never allow a caller-supplied `expected_progress_seq` ahead of Hub's real observed
            // snapshot to relax confirmation guards against subsequent progress.
            let effective_expected_seq =
                expected_progress_seq.map_or(current_seq, |exp| exp.min(current_seq));
            let pending = PendingTurnRecovery {
                recovery_request_id: req_id.clone(),
                actor_id: actor_id.to_string(),
                node_id: rec.meta.node_id.clone(),
                turn_id: turn.turn_id.clone(),
                space_id: turn.space_id.clone(),
                expected_progress_seq: effective_expected_seq,
                baseline_command_finished_at: current_cmd_fin,
                reset_subtask,
                command_exit_code: view.command_exit_code,
                command_label: view.command_label.clone(),
                decision_rule_code: view.decision_basis.rule_code,
                requested_at: now_ts,
            };
            let t = state.turns.entry(key.clone()).or_default();
            t.pending_recovery = Some(pending.clone());
            pending_out = Some(pending);
            (
                RecoveryActionOutcome::RequestedPendingConfirmation,
                TurnOutcome::RecoveryPendingConfirmation,
                false,
                Some(req_id),
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            )
        };

        let attempt_num = state
            .turns
            .get(&key)
            .map_or(prev_attempts, |t| t.recovery_attempts);
        state.audit_seq = state.audit_seq.saturating_add(1);
        let audit = TurnRecoveryAuditRecord {
            audit_id: format!("rec_{}_{}", now_ts, state.audit_seq),
            ts: now_ts,
            actor_id: actor_id.to_string(),
            node_id: rec.meta.node_id.clone(),
            turn_id: turn.turn_id.clone(),
            recovery_request_id: req_id_opt.clone(),
            activity: view.activity,
            outcome,
            command_exit_code: view.command_exit_code,
            turn_outcome,
            recovery_attempt_number: attempt_num,
            escalated_to_human: escalated,
            decision_basis: view.decision_basis,
            note: audit_note,
        };
        state.audit_log.insert(0, audit.clone());
        state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
        let audit_snapshot = state.audit_log.clone();

        Ok((
            pending_out.clone(),
            TurnRecoveryResult {
                recovered: false,
                pending_confirmation: pending_out.is_some(),
                recovery_request_id: req_id_opt,
                outcome,
                node_id: rec.meta.node_id.clone(),
                turn_id: turn.turn_id.clone(),
                command_exit_code: view.command_exit_code,
                turn_outcome,
                escalated_to_human: escalated,
                audit,
            },
            audit_snapshot,
        ))
    }

    /// Rolls back a pending recovery request when WS delivery of `op=107 recover_turn` fails,
    /// escalating to human while keeping occupancy held.
    #[allow(clippy::too_many_arguments)]
    pub fn mark_recovery_delivery_failed(
        &self,
        actor_id: &str,
        rec: &NodeRecord,
        turn: &PendingTurn,
        has_pending_approval: bool,
        recovery_request_id: &str,
        now_ts: i64,
    ) -> Result<(TurnRecoveryResult, Vec<TurnRecoveryAuditRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let view = classify_turn_inner(&state, rec, turn, has_pending_approval, now_ts);
        let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
        let attempt_num = if let Some(t) = state.turns.get_mut(&key) {
            if t.pending_recovery
                .as_ref()
                .is_some_and(|p| p.recovery_request_id == recovery_request_id)
            {
                t.pending_recovery = None;
            }
            t.escalated_to_human = true;
            t.recovery_attempts
        } else {
            0
        };
        state.audit_seq = state.audit_seq.saturating_add(1);
        let audit = TurnRecoveryAuditRecord {
            audit_id: format!("rec_{}_{}", now_ts, state.audit_seq),
            ts: now_ts,
            actor_id: actor_id.to_string(),
            node_id: rec.meta.node_id.clone(),
            turn_id: turn.turn_id.clone(),
            recovery_request_id: Some(recovery_request_id.to_string()),
            activity: view.activity,
            outcome: RecoveryActionOutcome::EscalatedDeliveryFailed,
            command_exit_code: view.command_exit_code,
            turn_outcome: TurnOutcome::EscalatedToHuman,
            recovery_attempt_number: attempt_num,
            escalated_to_human: true,
            decision_basis: view.decision_basis,
            note: None,
        };
        state.audit_log.insert(0, audit.clone());
        state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
        let snapshot = state.audit_log.clone();
        Ok((
            TurnRecoveryResult {
                recovered: false,
                pending_confirmation: false,
                recovery_request_id: Some(recovery_request_id.to_string()),
                outcome: RecoveryActionOutcome::EscalatedDeliveryFailed,
                node_id: rec.meta.node_id.clone(),
                turn_id: turn.turn_id.clone(),
                command_exit_code: view.command_exit_code,
                turn_outcome: TurnOutcome::EscalatedToHuman,
                escalated_to_human: true,
                audit,
            },
            snapshot,
        ))
    }

    /// Phase 2 of two-phase targeted recovery: processes an explicit node confirmation for a
    /// pending `recover_turn` request.
    ///
    /// Returns `(should_release_target_turn, reset_subtask, TurnRecoveryResult, audit_snapshot)`.
    /// ONLY returns `should_release_target_turn = true` when `result_code == TargetStopped` AND
    /// `recovery_request_id` matches AND no newer `progress_seq` invalidated the request.
    #[allow(clippy::too_many_arguments)]
    pub fn confirm_recovery_result(
        &self,
        actor_id: &str,
        rec: &NodeRecord,
        turn: &PendingTurn,
        has_pending_approval: bool,
        conf: &TurnRecoveryConfirmation,
        now_ts: i64,
    ) -> Result<(bool, bool, TurnRecoveryResult, Vec<TurnRecoveryAuditRecord>), ErrCode> {
        if conf.target_turn_id.trim() != turn.turn_id {
            return Err(ErrCode::InvalidPayload);
        }
        let mut state = self.write_state()?;
        let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
        let pending = state
            .turns
            .get(&key)
            .and_then(|t| t.pending_recovery.clone())
            .ok_or(ErrCode::InvalidPayload)?;
        if pending.recovery_request_id != conf.recovery_request_id {
            return Err(ErrCode::InvalidPayload);
        }

        // Unified timeout enforcement across confirm, retry, and maintenance sweep: a late
        // confirmation arriving after `recovery_confirm_timeout_sec` MUST produce the exact same
        // escalation outcome as maintenance expiry (keep occupancy held, audit once, escalate).
        if is_pending_recovery_timed_out(&pending, state.policy, now_ts) {
            let view = classify_turn_inner(&state, rec, turn, has_pending_approval, now_ts);
            let result = expire_pending_recovery_once(
                &mut state, actor_id, rec, turn, &view, pending, now_ts,
            );
            let audit_snapshot = state.audit_log.clone();
            return Ok((false, false, result, audit_snapshot));
        }

        // Preserve original command_exit_code independently: a recovery confirmation MUST NEVER
        // overwrite an already-recorded command exit code with a conflicting value.
        let original_cmd_exit = state
            .turns
            .get(&key)
            .and_then(|t| t.last_command_exit_code)
            .or(pending.command_exit_code);
        let exit_conflict_note = match (original_cmd_exit, conf.command_exit_code) {
            (Some(orig), Some(reported)) if orig != reported => Some(format!(
                "confirm_command_exit_code_conflict: preserved_original={orig}, reported={reported}"
            )),
            _ => None,
        };

        // Evaluate pre-confirmation active evidence BEFORE applying any confirmation fields so a
        // late or timestamp-less `active_child_processes: Some(0)` confirmation can NEVER clobber
        // fresher active execution evidence (e.g., BuildTesting / 2 children observed since the
        // recovery request was issued).
        let pre_view = classify_turn_inner(&state, rec, turn, has_pending_approval, now_ts);
        let reported_active_children = conf.active_child_processes.is_some_and(|n| n > 0);
        let tracked_active_children = state
            .turns
            .get(&key)
            .and_then(|t| t.active_child_processes)
            .is_some_and(|n| n > 0);
        let active_evidence_since_request = state.turns.get(&key).is_some_and(|t| {
            let act_since = t
                .reported_activity_ts
                .is_some_and(|ts| ts >= pending.requested_at)
                && matches!(
                    t.reported_activity,
                    Some(
                        ExecutionActivityKind::BuildTesting
                            | ExecutionActivityKind::CommandExecuting
                            | ExecutionActivityKind::ApprovalWaiting
                            | ExecutionActivityKind::SleepWaking
                    )
                );
            let child_since = t
                .active_child_processes_ts
                .is_some_and(|ts| ts >= pending.requested_at)
                && t.active_child_processes.is_some_and(|n| n > 0);
            let wake_since = t.last_wake_ts.is_some_and(|ts| ts >= pending.requested_at);
            act_since || child_since || wake_since
        }) || state
            .node_wake_ts
            .get(&rec.meta.node_id)
            .copied()
            .is_some_and(|ts| ts >= pending.requested_at);
        let conflicting_active_evidence = reported_active_children
            || tracked_active_children
            || active_evidence_since_request
            || has_pending_approval
            || pre_view.decision_basis.pending_approval
            || matches!(
                pre_view.activity,
                ExecutionActivityKind::BuildTesting
                    | ExecutionActivityKind::CommandExecuting
                    | ExecutionActivityKind::ApprovalWaiting
                    | ExecutionActivityKind::SleepWaking
            );

        // Update observed telemetry from node confirmation without clobbering original exit code
        // or overwriting active/post-request telemetry with an un-timestamped zero-child report.
        if let Some(t) = state.turns.get_mut(&key) {
            if t.last_command_exit_code.is_none() && conf.command_exit_code.is_some() {
                t.last_command_exit_code = conf.command_exit_code;
                t.last_command_exit_code_ts = Some(now_ts);
            }
            if let Some(conf_children) = conf.active_child_processes {
                let has_newer_post_request_telemetry = t
                    .active_child_processes_ts
                    .is_some_and(|ts| ts > pending.requested_at)
                    || t.reported_activity_ts
                        .is_some_and(|ts| ts > pending.requested_at);
                if conf_children > 0 {
                    t.active_child_processes = Some(
                        t.active_child_processes
                            .map_or(conf_children, |prev| prev.max(conf_children)),
                    );
                    t.active_child_processes_ts = Some(
                        t.active_child_processes_ts
                            .map_or(now_ts, |p| p.max(now_ts)),
                    );
                    t.last_process_telemetry_ts = t.active_child_processes_ts;
                } else if !conflicting_active_evidence && !has_newer_post_request_telemetry {
                    t.active_child_processes = Some(0);
                    t.active_child_processes_ts = Some(
                        t.active_child_processes_ts
                            .map_or(now_ts, |p| p.max(now_ts)),
                    );
                    t.last_process_telemetry_ts = t.active_child_processes_ts;
                }
            }
            t.pending_recovery = None;
        }

        let view = classify_turn_inner(&state, rec, turn, has_pending_approval, now_ts);
        let current_seq = state.turns.get(&key).map_or(0, |t| t.progress_seq);
        let current_cmd_fin = state
            .turns
            .get(&key)
            .and_then(|t| t.last_command_finished_at);
        let prev_attempts = state.turns.get(&key).map_or(0, |t| t.recovery_attempts);
        let final_cmd_exit = original_cmd_exit
            .or(conf.command_exit_code)
            .or(view.command_exit_code);
        let hub_saw_new_command_finish = current_cmd_fin.is_some_and(|fin| {
            pending
                .baseline_command_finished_at
                .map_or(fin >= pending.requested_at, |base| fin > base)
        });
        let hub_or_node_saw_new_progress = current_seq > pending.expected_progress_seq
            || hub_saw_new_command_finish
            || conf
                .observed_progress_seq
                .is_some_and(|obs| obs > pending.expected_progress_seq);
        let mut extra_note: Option<String> = None;

        let (should_release, outcome, turn_outcome, escalated) = match conf.result_code {
            RecoveryConfirmationCode::TargetStopped => {
                if hub_or_node_saw_new_progress {
                    if let Some(t) = state.turns.get_mut(&key) {
                        if let Some(obs) = conf.observed_progress_seq
                            && obs > t.progress_seq
                        {
                            t.progress_seq = obs;
                            t.has_telemetry_progress_seq = true;
                        }
                        t.last_progress_ts = t.last_progress_ts.max(now_ts);
                        t.alerted = false;
                        t.alerted_progress_seq = None;
                        t.alerted_command_finished_at = None;
                        state.alerted_turns.remove(&turn.turn_id);
                    }
                    (
                        false,
                        RecoveryActionOutcome::AbortedNewProgress,
                        TurnOutcome::Running,
                        false,
                    )
                } else if conflicting_active_evidence {
                    let _attempt_no = record_recovery_attempt_once(
                        &mut state,
                        &rec.meta.node_id,
                        &turn.turn_id,
                        &pending.recovery_request_id,
                        now_ts,
                    );
                    if let Some(t) = state.turns.get_mut(&key) {
                        t.escalated_to_human = true;
                    }
                    extra_note = Some(format!(
                        "conflicting_target_stopped_evidence: activity={:?}, active_child_processes={:?}, pending_approval={}",
                        view.activity,
                        conf.active_child_processes
                            .or(view.decision_basis.active_child_processes),
                        has_pending_approval || view.decision_basis.pending_approval,
                    ));
                    (
                        false,
                        RecoveryActionOutcome::EscalatedInsufficientEvidence,
                        TurnOutcome::EscalatedToHuman,
                        true,
                    )
                } else {
                    let attempt_no = record_recovery_attempt_once(
                        &mut state,
                        &rec.meta.node_id,
                        &turn.turn_id,
                        &pending.recovery_request_id,
                        now_ts,
                    );
                    let t = state.turns.entry(key.clone()).or_default();
                    t.escalated_to_human = false;
                    state.alerted_turns.remove(&turn.turn_id);
                    state.outcomes.insert(
                        turn.turn_id.clone(),
                        TurnOutcomeRecord {
                            turn_id: turn.turn_id.clone(),
                            node_id: rec.meta.node_id.clone(),
                            space_id: turn.space_id.clone(),
                            command_exit_code: final_cmd_exit,
                            command_label: pending.command_label.clone().or(view.command_label),
                            turn_outcome: TurnOutcome::RecoveredFromStall,
                            status_code: None,
                            recovery_attempts: attempt_no,
                            escalated_to_human: false,
                            decision_rule_code: ExecutionRuleCode::RecoveryConfirmedTargetStopped,
                            recorded_at: now_ts,
                        },
                    );
                    (
                        true,
                        RecoveryActionOutcome::RecoveredTargetTurn,
                        TurnOutcome::RecoveredFromStall,
                        false,
                    )
                }
            }
            RecoveryConfirmationCode::AbortedNewProgress => {
                if let Some(t) = state.turns.get_mut(&key) {
                    if let Some(obs) = conf.observed_progress_seq
                        && obs > t.progress_seq
                    {
                        t.progress_seq = obs;
                        t.has_telemetry_progress_seq = true;
                    }
                    // An explicit `AbortedNewProgress` confirmation from the node proves fresh
                    // activity even when `observed_progress_seq` is omitted or unchanged; always
                    // restart the full post-command silence window and clear prior stall alerts.
                    t.last_progress_ts = t.last_progress_ts.max(now_ts);
                    t.alerted = false;
                    t.alerted_progress_seq = None;
                    t.alerted_command_finished_at = None;
                    state.alerted_turns.remove(&turn.turn_id);
                }
                (
                    false,
                    RecoveryActionOutcome::AbortedNewProgress,
                    TurnOutcome::Running,
                    false,
                )
            }
            RecoveryConfirmationCode::TargetAlreadyFinished => (
                false,
                RecoveryActionOutcome::TargetAlreadyFinished,
                TurnOutcome::Running,
                false,
            ),
            RecoveryConfirmationCode::UnsupportedAction => {
                let _attempt_no = record_recovery_attempt_once(
                    &mut state,
                    &rec.meta.node_id,
                    &turn.turn_id,
                    &pending.recovery_request_id,
                    now_ts,
                );
                if let Some(t) = state.turns.get_mut(&key) {
                    t.escalated_to_human = true;
                }
                (
                    false,
                    RecoveryActionOutcome::EscalatedNodeUnsupported,
                    TurnOutcome::EscalatedToHuman,
                    true,
                )
            }
            RecoveryConfirmationCode::TargetNotFoundOrUnknown
            | RecoveryConfirmationCode::StopFailed => {
                let _attempt_no = record_recovery_attempt_once(
                    &mut state,
                    &rec.meta.node_id,
                    &turn.turn_id,
                    &pending.recovery_request_id,
                    now_ts,
                );
                if let Some(t) = state.turns.get_mut(&key) {
                    t.escalated_to_human = true;
                }
                (
                    false,
                    RecoveryActionOutcome::EscalatedUnknownState,
                    TurnOutcome::EscalatedToHuman,
                    true,
                )
            }
        };

        let merged_note = match (exit_conflict_note, extra_note) {
            (Some(a), Some(b)) => Some(format!("{a}; {b}")),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let attempt_num = state
            .turns
            .get(&key)
            .map_or(prev_attempts, |t| t.recovery_attempts);
        state.audit_seq = state.audit_seq.saturating_add(1);
        let audit = TurnRecoveryAuditRecord {
            audit_id: format!("rec_{}_{}", now_ts, state.audit_seq),
            ts: now_ts,
            actor_id: actor_id.to_string(),
            node_id: rec.meta.node_id.clone(),
            turn_id: turn.turn_id.clone(),
            recovery_request_id: Some(conf.recovery_request_id.clone()),
            activity: view.activity,
            outcome,
            command_exit_code: final_cmd_exit,
            turn_outcome,
            recovery_attempt_number: attempt_num,
            escalated_to_human: escalated,
            decision_basis: view.decision_basis,
            note: merged_note,
        };
        state.audit_log.insert(0, audit.clone());
        state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
        let audit_snapshot = state.audit_log.clone();

        Ok((
            should_release,
            pending.reset_subtask,
            TurnRecoveryResult {
                recovered: should_release,
                pending_confirmation: false,
                recovery_request_id: Some(conf.recovery_request_id.clone()),
                outcome,
                node_id: rec.meta.node_id.clone(),
                turn_id: turn.turn_id.clone(),
                command_exit_code: final_cmd_exit,
                turn_outcome,
                escalated_to_human: escalated,
                audit,
            },
            audit_snapshot,
        ))
    }

    /// Expires pending recovery requests that have exceeded `recovery_confirm_timeout_sec` without
    /// explicit node confirmation, escalating to human while keeping occupancy held.
    pub fn expire_timed_out_recoveries(
        &self,
        records: &[NodeRecord],
        pending_approval_nodes: &HashSet<String>,
        pending_approval_turns: &HashSet<String>,
        now_ts: i64,
    ) -> Result<(Vec<TurnRecoveryResult>, Vec<TurnRecoveryAuditRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let mut expired = Vec::new();

        for rec in records {
            let node_ap = pending_approval_nodes.contains(&rec.meta.node_id);
            for turn in &rec.active_turns {
                let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
                let timed_out_req = state
                    .turns
                    .get(&key)
                    .and_then(|t| t.pending_recovery.as_ref())
                    .filter(|p| is_pending_recovery_timed_out(p, state.policy, now_ts))
                    .cloned();
                let Some(pending) = timed_out_req else {
                    continue;
                };
                let has_ap = node_ap || pending_approval_turns.contains(&turn.turn_id);
                let view = classify_turn_inner(&state, rec, turn, has_ap, now_ts);
                let result = expire_pending_recovery_once(
                    &mut state, "watchdog", rec, turn, &view, pending, now_ts,
                );
                expired.push(result);
            }
        }
        let snapshot = state.audit_log.clone();
        Ok((expired, snapshot))
    }
}

fn activity_protect_rank(activity: ExecutionActivityKind) -> u8 {
    match activity {
        ExecutionActivityKind::ApprovalWaiting => 5,
        ExecutionActivityKind::SleepWaking => 4,
        ExecutionActivityKind::BuildTesting => 3,
        ExecutionActivityKind::CommandExecuting => 2,
        ExecutionActivityKind::ModelWaiting => 1,
        ExecutionActivityKind::TelemetryLost
        | ExecutionActivityKind::TrulyStalled
        | ExecutionActivityKind::Idle => 0,
    }
}

fn is_pending_recovery_timed_out(
    pending: &PendingTurnRecovery,
    policy: StallPolicyConfig,
    now_ts: i64,
) -> bool {
    let timeout_i64 = i64::try_from(policy.recovery_confirm_timeout_sec).unwrap_or(i64::MAX);
    now_ts.saturating_sub(pending.requested_at) >= timeout_i64
}

fn record_recovery_attempt_once(
    state: &mut ExecutionTrackerState,
    node_id: &str,
    turn_id: &str,
    recovery_request_id: &str,
    now_ts: i64,
) -> u32 {
    let key = (node_id.to_string(), turn_id.to_string());
    let window_i64 = i64::try_from(state.policy.node_recovery_window_sec).unwrap_or(i64::MAX);
    let entry = state.turns.entry(key).or_default();
    if entry
        .counted_recovery_request_ids
        .insert(recovery_request_id.to_string())
    {
        entry.recovery_attempts = entry.recovery_attempts.saturating_add(1);
    }
    let hist = state
        .node_recovery_history
        .entry(node_id.to_string())
        .or_default();
    hist.retain(|(_, ts)| now_ts.saturating_sub(*ts) <= window_i64);
    if !hist.iter().any(|(rid, _)| rid == recovery_request_id) {
        hist.push((recovery_request_id.to_string(), now_ts));
    }
    entry.recovery_attempts
}

fn expire_pending_recovery_once(
    state: &mut ExecutionTrackerState,
    actor_id: &str,
    rec: &NodeRecord,
    turn: &PendingTurn,
    view: &TurnExecutionView,
    pending: PendingTurnRecovery,
    now_ts: i64,
) -> TurnRecoveryResult {
    let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
    if let Some(t) = state.turns.get_mut(&key) {
        t.pending_recovery = None;
        t.escalated_to_human = true;
    }
    let attempt_num = record_recovery_attempt_once(
        state,
        &rec.meta.node_id,
        &turn.turn_id,
        &pending.recovery_request_id,
        now_ts,
    );
    let final_cmd_exit = state
        .turns
        .get(&key)
        .and_then(|t| t.last_command_exit_code)
        .or(pending.command_exit_code)
        .or(view.command_exit_code);
    state.audit_seq = state.audit_seq.saturating_add(1);
    let audit = TurnRecoveryAuditRecord {
        audit_id: format!("rec_{}_{}", now_ts, state.audit_seq),
        ts: now_ts,
        actor_id: actor_id.to_string(),
        node_id: rec.meta.node_id.clone(),
        turn_id: turn.turn_id.clone(),
        recovery_request_id: Some(pending.recovery_request_id.clone()),
        activity: view.activity,
        outcome: RecoveryActionOutcome::EscalatedConfirmTimeout,
        command_exit_code: final_cmd_exit,
        turn_outcome: TurnOutcome::EscalatedToHuman,
        recovery_attempt_number: attempt_num,
        escalated_to_human: true,
        decision_basis: view.decision_basis.clone(),
        note: None,
    };
    state.audit_log.insert(0, audit.clone());
    state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
    TurnRecoveryResult {
        recovered: false,
        pending_confirmation: false,
        recovery_request_id: Some(pending.recovery_request_id),
        outcome: RecoveryActionOutcome::EscalatedConfirmTimeout,
        node_id: rec.meta.node_id.clone(),
        turn_id: turn.turn_id.clone(),
        command_exit_code: final_cmd_exit,
        turn_outcome: TurnOutcome::EscalatedToHuman,
        escalated_to_human: true,
        audit,
    }
}

fn supports_targeted_recovery_inner(state: &ExecutionTrackerState, rec: &NodeRecord) -> bool {
    if let Some(live) = state.node_live_recovery_caps.get(&rec.meta.node_id)
        && (live.protocol_caps.is_some() || live.recovery_protocol_version.is_some())
    {
        let by_caps = live
            .protocol_caps
            .is_some_and(|c| (c & PROTOCOL_CAP_TARGETED_TURN_RECOVERY) != 0);
        let by_ver = live.recovery_protocol_version.is_some_and(|v| v >= 1);
        return by_caps || by_ver;
    }
    (rec.meta.contract.protocol_caps & PROTOCOL_CAP_TARGETED_TURN_RECOVERY) != 0
}

fn parse_trailing_seq(id: &str) -> Option<u64> {
    id.rsplit('_').next()?.parse::<u64>().ok()
}

/// Returns `true` when `turn` has never emitted post-dispatch progress (`progress_seq <= 1`,
/// i.e. queued locally on a serial adapter) while an earlier sibling turn on the same node is
/// still actively making healthy progress.
///
/// Uses a strict total order (`created_at`, then higher `progress_seq`, then `turn_id`) so two
/// turns can never mutually suppress each other, and a genuinely stalled head turn always alerts.
fn is_queued_behind_healthy_predecessor(
    turn: &PendingTurn,
    view: &TurnExecutionView,
    all_turns: &[(&PendingTurn, TurnExecutionView)],
) -> bool {
    if view.decision_basis.progress_seq > 1 {
        return false;
    }
    all_turns.iter().any(|(other_turn, other_view)| {
        if other_turn.turn_id == turn.turn_id {
            return false;
        }
        let other_is_healthy = !matches!(
            other_view.activity,
            ExecutionActivityKind::TrulyStalled | ExecutionActivityKind::TelemetryLost
        );
        if !other_is_healthy {
            return false;
        }
        other_turn.created_at < turn.created_at
            || (other_turn.created_at == turn.created_at
                && (other_view.decision_basis.progress_seq > view.decision_basis.progress_seq
                    || other_turn.turn_id < turn.turn_id))
    })
}

fn classify_turn_inner(
    state: &ExecutionTrackerState,
    rec: &NodeRecord,
    turn: &PendingTurn,
    has_pending_approval: bool,
    now_ts: i64,
) -> TurnExecutionView {
    let policy = state.policy;
    let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
    let tstate = state.turns.get(&key);

    // Per-turn activity timestamp (never masked by sibling turns on the same node).
    let last_activity_ts = tstate
        .map(|t| t.last_progress_ts)
        .unwrap_or(turn.created_at)
        .max(turn.created_at);
    let last_heartbeat_ts = state
        .node_heartbeat_ts
        .get(&rec.meta.node_id)
        .copied()
        .unwrap_or(rec.last_heartbeat_ts)
        .max(rec.last_heartbeat_ts)
        .max(turn.created_at);
    let last_process_telemetry_ts = tstate.and_then(|t| t.last_process_telemetry_ts);
    let last_telemetry_ts = last_process_telemetry_ts.unwrap_or(last_heartbeat_ts);

    let silence_sec = now_ts.saturating_sub(last_activity_ts).max(0);
    let heartbeat_age_sec = now_ts.saturating_sub(last_heartbeat_ts).max(0);
    let telemetry_age_sec = now_ts.saturating_sub(last_telemetry_ts).max(0);
    let process_telemetry_age_sec =
        last_process_telemetry_ts.map(|ts| now_ts.saturating_sub(ts).max(0));

    let wake_ts = match (
        tstate.and_then(|t| t.last_wake_ts),
        state.node_wake_ts.get(&rec.meta.node_id).copied(),
    ) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let wake_grace_i64 = i64::try_from(policy.wake_grace_sec).unwrap_or(i64::MAX);
    let within_wake_grace = wake_ts.is_some_and(|w| {
        let elapsed = now_ts.saturating_sub(w);
        elapsed >= 0 && elapsed < wake_grace_i64
    }) || (rec.meta.reason_code == ReasonCode::EventWake
        && now_ts.saturating_sub(rec.last_activity_ts) < wake_grace_i64);

    let approval_waiting = has_pending_approval
        || (rec.meta.lifecycle_state == LifecycleState::Blocked
            && rec.meta.reason_code == ReasonCode::ApprovalRequired)
        || tstate
            .and_then(|t| t.reported_activity)
            .is_some_and(|a| a == ExecutionActivityKind::ApprovalWaiting);

    let active_children = tstate.and_then(|t| t.active_child_processes);
    let cmd_exit = tstate.and_then(|t| t.last_command_exit_code);
    let cmd_finished_at = tstate.and_then(|t| t.last_command_finished_at);
    let cmd_label = tstate.and_then(|t| t.command_label.clone());
    let raw_post_cmd_silence = cmd_finished_at.map(|fin| now_ts.saturating_sub(fin).max(0));
    // Fresh progress after command finish restarts the effective silence window.
    let effective_post_cmd_silence = raw_post_cmd_silence.map(|ps| ps.min(silence_sec));
    let progress_seq = tstate.map_or(0, |t| t.progress_seq);
    let recovery_attempts = tstate.map_or(0, |t| t.recovery_attempts);
    let pending_req_id = tstate
        .and_then(|t| t.pending_recovery.as_ref())
        .map(|p| p.recovery_request_id.clone());
    let escalated = tstate.is_some_and(|t| t.escalated_to_human);
    let alerted = tstate.is_some_and(|t| t.alerted) || state.alerted_turns.contains(&turn.turn_id);

    let telemetry_stale_i64 = i64::try_from(policy.telemetry_stale_sec).unwrap_or(i64::MAX);
    let post_cmd_stall_i64 = i64::try_from(policy.post_command_stall_sec).unwrap_or(i64::MAX);
    let generic_stall_i64 = i64::try_from(policy.generic_stall_alert_sec).unwrap_or(i64::MAX);

    let process_telemetry_stale =
        process_telemetry_age_sec.is_some_and(|age| age > telemetry_stale_i64);
    let reported_activity = tstate.and_then(|t| t.reported_activity);
    let reported_activity_ts = tstate.and_then(|t| t.reported_activity_ts);
    let active_children_ts = tstate.and_then(|t| t.active_child_processes_ts);
    let active_report_supersedes_zero_children = matches!(
        reported_activity,
        Some(ExecutionActivityKind::BuildTesting | ExecutionActivityKind::CommandExecuting)
    ) && reported_activity_ts
        .is_some_and(|act_ts| active_children_ts.is_none_or(|ch_ts| act_ts >= ch_ts));
    let unresolved_same_second_conflict = tstate
        .and_then(|t| t.same_second_conflict_ts)
        .is_some_and(|c_ts| last_process_telemetry_ts.is_none_or(|p_ts| p_ts <= c_ts));

    let (activity, sufficient_evidence, rule_code) = if approval_waiting {
        (
            ExecutionActivityKind::ApprovalWaiting,
            false,
            ExecutionRuleCode::ApprovalPending,
        )
    } else if within_wake_grace
        || reported_activity.is_some_and(|a| a == ExecutionActivityKind::SleepWaking)
    {
        (
            ExecutionActivityKind::SleepWaking,
            false,
            ExecutionRuleCode::SleepWakeGrace,
        )
    } else if heartbeat_age_sec > telemetry_stale_i64 && telemetry_age_sec > telemetry_stale_i64 {
        (
            ExecutionActivityKind::TelemetryLost,
            false,
            ExecutionRuleCode::TelemetryStaleOrLost,
        )
    } else if process_telemetry_stale {
        // Plain heartbeat MUST NEVER refresh stale process/child-process telemetry!
        (
            ExecutionActivityKind::TelemetryLost,
            false,
            ExecutionRuleCode::ProcessTelemetryStaleAfterPlainHeartbeat,
        )
    } else if active_children.is_some_and(|n| n > 0) {
        let is_build = matches!(reported_activity, Some(ExecutionActivityKind::BuildTesting))
            || cmd_label
                .as_deref()
                .is_some_and(|l| classify_command_label(l) == ExecutionActivityKind::BuildTesting);
        let child_silence_cap = if is_build {
            generic_stall_i64.saturating_mul(6).max(3_600)
        } else {
            generic_stall_i64.saturating_mul(2).max(1_200)
        };
        if silence_sec >= child_silence_cap {
            (
                ExecutionActivityKind::TrulyStalled,
                false,
                ExecutionRuleCode::LongSilenceInsufficientEvidence,
            )
        } else if is_build {
            (
                ExecutionActivityKind::BuildTesting,
                false,
                ExecutionRuleCode::ActiveBuildOrTestChildProcess,
            )
        } else {
            (
                ExecutionActivityKind::CommandExecuting,
                false,
                ExecutionRuleCode::ActiveCommandChildProcess,
            )
        }
    } else if active_report_supersedes_zero_children
        && silence_sec
            < if matches!(reported_activity, Some(ExecutionActivityKind::BuildTesting)) {
                generic_stall_i64.saturating_mul(3).max(1_800)
            } else {
                generic_stall_i64
            }
    {
        // A newer (or concurrent) partial active-execution report supersedes an older 0-child
        // observation; wait for a strictly newer unambiguous process snapshot.
        match reported_activity {
            Some(ExecutionActivityKind::BuildTesting) => (
                ExecutionActivityKind::BuildTesting,
                false,
                ExecutionRuleCode::ReportedBuildTesting,
            ),
            _ => (
                ExecutionActivityKind::CommandExecuting,
                false,
                ExecutionRuleCode::ReportedCommandExecuting,
            ),
        }
    } else if unresolved_same_second_conflict {
        // Conflicting same-second telemetry without an orderable sequence advance: defer recovery
        // until a strictly newer unambiguous process snapshot arrives.
        match reported_activity {
            Some(ExecutionActivityKind::BuildTesting) => (
                ExecutionActivityKind::BuildTesting,
                false,
                ExecutionRuleCode::ReportedBuildTesting,
            ),
            Some(ExecutionActivityKind::CommandExecuting) => (
                ExecutionActivityKind::CommandExecuting,
                false,
                ExecutionRuleCode::ReportedCommandExecuting,
            ),
            _ => (
                ExecutionActivityKind::ModelWaiting,
                false,
                ExecutionRuleCode::LongSilenceInsufficientEvidence,
            ),
        }
    } else if let (Some(_exit_code), Some(0), Some(eff_post_sil), Some(raw_post_sil)) = (
        cmd_exit,
        active_children,
        effective_post_cmd_silence,
        raw_post_cmd_silence,
    ) {
        if eff_post_sil >= post_cmd_stall_i64 && last_process_telemetry_ts.is_some() {
            (
                ExecutionActivityKind::TrulyStalled,
                true,
                ExecutionRuleCode::PostCommandExitZeroChildrenHung,
            )
        } else if raw_post_sil >= post_cmd_stall_i64 && silence_sec < post_cmd_stall_i64 {
            (
                ExecutionActivityKind::ModelWaiting,
                false,
                ExecutionRuleCode::FreshProgressResetSilenceWindow,
            )
        } else {
            (
                ExecutionActivityKind::ModelWaiting,
                false,
                ExecutionRuleCode::PostCommandSettling,
            )
        }
    } else if silence_sec >= generic_stall_i64 {
        let explicit_zero_children =
            active_children == Some(0) && last_process_telemetry_ts.is_some();
        if explicit_zero_children
            && tstate
                .and_then(|t| t.reported_activity)
                .is_some_and(|a| a == ExecutionActivityKind::TrulyStalled)
        {
            (
                ExecutionActivityKind::TrulyStalled,
                true,
                ExecutionRuleCode::ExplicitStalledZeroChildren,
            )
        } else {
            (
                ExecutionActivityKind::TrulyStalled,
                false,
                ExecutionRuleCode::LongSilenceInsufficientEvidence,
            )
        }
    } else {
        match tstate.and_then(|t| t.reported_activity) {
            Some(ExecutionActivityKind::BuildTesting) => (
                ExecutionActivityKind::BuildTesting,
                false,
                ExecutionRuleCode::ReportedBuildTesting,
            ),
            Some(ExecutionActivityKind::CommandExecuting) => (
                ExecutionActivityKind::CommandExecuting,
                false,
                ExecutionRuleCode::ReportedCommandExecuting,
            ),
            _ => (
                ExecutionActivityKind::ModelWaiting,
                false,
                ExecutionRuleCode::ModelWaitingActive,
            ),
        }
    };

    let turn_outcome = if pending_req_id.is_some() {
        TurnOutcome::RecoveryPendingConfirmation
    } else if escalated {
        TurnOutcome::EscalatedToHuman
    } else {
        TurnOutcome::Running
    };

    TurnExecutionView {
        node_id: rec.meta.node_id.clone(),
        turn_id: turn.turn_id.clone(),
        space_id: turn.space_id.clone(),
        activity,
        last_activity_ts,
        command_exit_code: cmd_exit,
        command_label: cmd_label,
        turn_outcome,
        recovery_attempts,
        pending_recovery_request_id: pending_req_id,
        escalated_to_human: escalated,
        alert_emitted: alerted,
        decision_basis: ExecutionDecisionBasis {
            lifecycle_state: rec.meta.lifecycle_state as u8,
            reason_code: rec.meta.reason_code as u16,
            last_activity_ts,
            last_heartbeat_ts,
            last_telemetry_ts,
            last_process_telemetry_ts,
            silence_sec,
            heartbeat_age_sec,
            telemetry_age_sec,
            process_telemetry_age_sec,
            active_child_processes: active_children,
            last_command_exit_code: cmd_exit,
            last_command_finished_at: cmd_finished_at,
            post_command_silence_sec: effective_post_cmd_silence,
            pending_approval: approval_waiting,
            within_wake_grace,
            progress_seq,
            sufficient_evidence_for_recovery: sufficient_evidence,
            rule_code,
        },
    }
}

/// Generic heuristic classifying a command/tool trace snippet as `BuildTesting` vs `CommandExecuting`.
#[must_use]
pub fn classify_command_label(text: &str) -> ExecutionActivityKind {
    let lower = text.to_ascii_lowercase();
    const BUILD_TEST_TOKENS: &[&str] = &[
        "cargo build",
        "cargo test",
        "cargo check",
        "cargo clippy",
        "pnpm verify",
        "pnpm build",
        "pnpm test",
        "npm test",
        "npm run build",
        "pytest",
        "go test",
        "go build",
        "gradle",
        "mvn ",
        "cmake",
        "make ",
        "rustc",
        "tsc ",
        "vitest",
        "jest",
    ];
    if BUILD_TEST_TOKENS.iter().any(|tok| lower.contains(tok)) {
        ExecutionActivityKind::BuildTesting
    } else {
        ExecutionActivityKind::CommandExecuting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use khora_proto::{
        CorePayload, EmpiricalStats, FeatureFlags, NodeContract, NodeKind, NodeMeta, TurnInputRef,
    };
    use std::collections::BTreeMap;

    fn sample_node_and_turn(
        node_id: &str,
        turn_id: &str,
        created_at: i64,
    ) -> (NodeRecord, PendingTurn) {
        let turn = PendingTurn {
            turn_id: turn_id.to_string(),
            event_id: "e_1".to_string(),
            space_id: "sp_1".to_string(),
            assigned_node_id: node_id.to_string(),
            input: TurnInputRef {
                from_id: "admin".to_string(),
                content: "run verify".to_string(),
            },
            turn_token_budget: 1000,
            created_at,
            phase_traces: Vec::new(),
            runtime_control: None,
        };
        let rec = NodeRecord {
            meta: NodeMeta {
                node_id: node_id.to_string(),
                meta_version: 1,
                lifecycle_state: LifecycleState::Busy,
                reason_code: ReasonCode::Normal,
                feature_flags: FeatureFlags::empty(),
                contract: NodeContract {
                    cap_codes: Vec::new(),
                    effective_ctx_tokens: 32_000,
                    protocol_caps: PROTOCOL_CAP_TARGETED_TURN_RECOVERY,
                    allowed_tools: Vec::new(),
                    approval_required_tools: Vec::new(),
                    idle_sleep_sec: 900,
                    token_budget_daily: 100_000,
                },
                empirical: EmpiricalStats::default(),
                core_payload: CorePayload::default(),
                metrics: BTreeMap::new(),
                metric_rules: Vec::new(),
                runtime_control: None,
                capability_note: None,
            },
            node_kind: NodeKind::ExternalAdapter,
            local_tools: Vec::new(),
            quota_ratio: 1.0,
            load_ratio: 0.5,
            schedulable: true,
            last_heartbeat_ts: created_at,
            last_activity_ts: created_at,
            active_turns: vec![turn.clone()],
        };
        (rec, turn)
    }

    #[test]
    fn numeric_enums_serialize_as_pure_integers() -> Result<(), ErrCode> {
        let act = serde_json::to_string(&ExecutionActivityKind::TrulyStalled)
            .map_err(|_| ErrCode::InternalError)?;
        assert_eq!(act, "7");
        let out = serde_json::to_string(&TurnOutcome::RecoveredFromStall)
            .map_err(|_| ErrCode::InternalError)?;
        assert_eq!(out, "3");
        let rule = serde_json::to_string(&ExecutionRuleCode::PostCommandExitZeroChildrenHung)
            .map_err(|_| ErrCode::InternalError)?;
        assert_eq!(rule, "400");
        let rec_out = serde_json::to_string(&RecoveryActionOutcome::RequestedPendingConfirmation)
            .map_err(|_| ErrCode::InternalError)?;
        assert_eq!(rec_out, "2");
        let conf = serde_json::to_string(&RecoveryConfirmationCode::TargetStopped)
            .map_err(|_| ErrCode::InternalError)?;
        assert_eq!(conf, "1");
        Ok(())
    }

    #[test]
    fn distinguishes_states_enforces_stale_process_fresh_progress_and_two_phase_confirm()
    -> Result<(), ErrCode> {
        let tracker = ExecutionTracker::new();
        let (mut rec, turn) = sample_node_and_turn("n_worker", "t_100", 1_000);
        tracker.on_turn_dispatched("n_worker", "t_100", 1_000);

        // 1. Model waiting
        let v1 = tracker.classify_turn(&rec, &turn, false, 1_030)?;
        assert_eq!(v1.activity, ExecutionActivityKind::ModelWaiting);
        assert!(!v1.decision_basis.sufficient_evidence_for_recovery);

        // 2. Silent long build (>40 min = 2500s silent, active child process = 1, fresh telemetry)
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_100".to_string()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(1),
                command_label: Some("cargo test --workspace".to_string()),
                reported_at: Some(3_490),
                ..Default::default()
            },
            3_490,
        );
        rec.last_heartbeat_ts = 3_490;
        let v_build = tracker.classify_turn(&rec, &turn, false, 3_500)?;
        assert_eq!(v_build.activity, ExecutionActivityKind::BuildTesting);
        assert!(!v_build.decision_basis.sufficient_evidence_for_recovery);

        // 3. Plain heartbeat MUST NOT refresh stale process telemetry!
        tracker.on_heartbeat("n_worker", None, 3_700);
        rec.last_heartbeat_ts = 3_700;
        let v_stale = tracker.classify_turn(&rec, &turn, false, 3_701)?;
        assert_eq!(v_stale.activity, ExecutionActivityKind::TelemetryLost);
        assert_eq!(
            v_stale.decision_basis.rule_code,
            ExecutionRuleCode::ProcessTelemetryStaleAfterPlainHeartbeat
        );
        assert!(!v_stale.decision_basis.sufficient_evidence_for_recovery);

        // 4. Command exited 0, 0 active children, fresh telemetry -> TrulyStalled
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_100".to_string()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(4_000),
                command_label: Some("pnpm verify".to_string()),
                progress_seq: Some(5),
                reported_at: Some(4_200),
                ..Default::default()
            },
            4_200,
        );
        rec.last_heartbeat_ts = 4_200;
        let v_stalled = tracker.classify_turn(&rec, &turn, false, 4_210)?;
        assert_eq!(v_stalled.activity, ExecutionActivityKind::TrulyStalled);
        assert!(v_stalled.decision_basis.sufficient_evidence_for_recovery);

        // 5. Fresh progress restarts silence window!
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_100".to_string()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                progress_seq: Some(6),
                reported_at: Some(4_220),
                ..Default::default()
            },
            4_220,
        );
        let v_after_prog = tracker.classify_turn(&rec, &turn, false, 4_221)?;
        assert_eq!(v_after_prog.activity, ExecutionActivityKind::ModelWaiting);
        assert!(!v_after_prog.decision_basis.sufficient_evidence_for_recovery);
        assert_eq!(
            v_after_prog.decision_basis.rule_code,
            ExecutionRuleCode::FreshProgressResetSilenceWindow
        );

        // 6. After going silent again past post_command_stall_sec (180s) with fresh process evidence:
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_100".to_string()),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(4_000),
                reported_at: Some(4_410),
                ..Default::default()
            },
            4_410,
        );
        rec.last_heartbeat_ts = 4_410;

        // 6a. Disconnected node -> EscalatedNodeUnavailable, recovered=false!
        let (pend_off, res_off, _) = tracker.begin_recovery_request(
            "watchdog",
            &rec,
            &turn,
            false,
            Some(6),
            false,
            true,
            true,
            None,
            4_415,
        )?;
        assert!(pend_off.is_none());
        assert!(!res_off.recovered);
        assert!(res_off.escalated_to_human);
        assert_eq!(
            res_off.outcome,
            RecoveryActionOutcome::EscalatedNodeUnavailable
        );

        // 6b. Connected capable node -> Phase 1 returns RequestedPendingConfirmation (recovered=false!)
        let (pend_ok, res_req, _) = tracker.begin_recovery_request(
            "watchdog",
            &rec,
            &turn,
            false,
            Some(6),
            true,
            true,
            true,
            None,
            4_416,
        )?;
        let pending = pend_ok.ok_or(ErrCode::InternalError)?;
        assert!(!res_req.recovered);
        assert!(res_req.pending_confirmation);
        assert_eq!(
            res_req.outcome,
            RecoveryActionOutcome::RequestedPendingConfirmation
        );

        // 6c. Phase 2 explicit node confirmation TargetStopped -> recovered=true, exit_code=0 preserved!
        let (should_release, reset_subtask, res_done, _) = tracker.confirm_recovery_result(
            "n_worker",
            &rec,
            &turn,
            false,
            &TurnRecoveryConfirmation {
                recovery_request_id: pending.recovery_request_id,
                target_turn_id: "t_100".to_string(),
                result_code: RecoveryConfirmationCode::TargetStopped,
                observed_progress_seq: Some(6),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
            },
            4_418,
        )?;
        assert!(should_release);
        assert!(reset_subtask);
        assert!(res_done.recovered);
        assert_eq!(res_done.outcome, RecoveryActionOutcome::RecoveredTargetTurn);
        assert_eq!(res_done.command_exit_code, Some(0));
        assert_eq!(res_done.turn_outcome, TurnOutcome::RecoveredFromStall);
        Ok(())
    }

    #[test]
    fn conservative_evidence_merge_latest_wake_and_unified_confirm_timeout() -> Result<(), ErrCode>
    {
        let tracker = ExecutionTracker::new();
        let (mut rec, turn) = sample_node_and_turn("n_worker", "t_200", 1_000);
        tracker.on_turn_dispatched("n_worker", "t_200", 1_000);

        // Prior turn-level wake at 1_100, then stall at 1_600.
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_200".to_string()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(1_200),
                last_wake_ts: Some(1_100),
                progress_seq: Some(4),
                reported_at: Some(1_600),
                ..Default::default()
            },
            1_600,
        );
        rec.last_heartbeat_ts = 1_600;
        assert!(
            tracker
                .classify_turn(&rec, &turn, false, 1_601)?
                .decision_basis
                .sufficient_evidence_for_recovery
        );

        // 1. Second node-wide wake (turn_id=None) takes max over prior turn-level wake!
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                last_wake_ts: Some(1_602),
                reported_at: Some(1_602),
                ..Default::default()
            },
            1_602,
        );
        let v_wake2 = tracker.classify_turn(&rec, &turn, false, 1_603)?;
        assert_eq!(v_wake2.activity, ExecutionActivityKind::SleepWaking);
        assert!(!v_wake2.decision_basis.sufficient_evidence_for_recovery);

        // 2. After wake grace expires (1_730), partial newer BuildTesting supersedes stale 0 children.
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_200".to_string()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(1_200),
                reported_at: Some(1_730),
                ..Default::default()
            },
            1_730,
        );
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_200".to_string()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                reported_at: Some(1_731),
                ..Default::default()
            },
            1_731,
        );
        let v_new_build = tracker.classify_turn(&rec, &turn, false, 1_732)?;
        assert_eq!(v_new_build.activity, ExecutionActivityKind::BuildTesting);
        assert!(!v_new_build.decision_basis.sufficient_evidence_for_recovery);

        // 3. Same-second conflicting snapshots without seq advance preserve active evidence
        //    regardless of arrival order (2->0 AND 0->2).
        for (c, act) in [
            (2, ExecutionActivityKind::BuildTesting),
            (0, ExecutionActivityKind::ModelWaiting),
        ] {
            tracker.ingest_telemetry(
                "n_worker",
                &ExecutionTelemetry {
                    turn_id: Some("t_200".to_string()),
                    activity: Some(act),
                    active_child_processes: Some(c),
                    reported_at: Some(1_740),
                    ..Default::default()
                },
                1_740,
            );
        }
        let v_conflict_1 = tracker.classify_turn(&rec, &turn, false, 1_741)?;
        assert_eq!(v_conflict_1.activity, ExecutionActivityKind::BuildTesting);
        assert!(!v_conflict_1.decision_basis.sufficient_evidence_for_recovery);

        for (c, act) in [
            (0, ExecutionActivityKind::ModelWaiting),
            (2, ExecutionActivityKind::BuildTesting),
        ] {
            tracker.ingest_telemetry(
                "n_worker",
                &ExecutionTelemetry {
                    turn_id: Some("t_200".to_string()),
                    activity: Some(act),
                    active_child_processes: Some(c),
                    reported_at: Some(1_745),
                    ..Default::default()
                },
                1_745,
            );
        }
        let v_conflict_2 = tracker.classify_turn(&rec, &turn, false, 1_746)?;
        assert_eq!(v_conflict_2.activity, ExecutionActivityKind::BuildTesting);
        assert!(!v_conflict_2.decision_basis.sufficient_evidence_for_recovery);

        // 4. Strictly newer unambiguous 0-child snapshot restores genuine stall detection,
        //    and a late confirmation (>60s) before maintenance expires with EscalatedConfirmTimeout.
        tracker.ingest_telemetry(
            "n_worker",
            &ExecutionTelemetry {
                turn_id: Some("t_200".to_string()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                active_child_processes: Some(0),
                last_command_exit_code: Some(0),
                last_command_finished_at: Some(1_200),
                reported_at: Some(1_750),
                ..Default::default()
            },
            1_750,
        );
        let (pend, _, _) = tracker.begin_recovery_request(
            "admin_0",
            &rec,
            &turn,
            false,
            Some(4),
            true,
            true,
            true,
            None,
            1_751,
        )?;
        let req_id = pend.ok_or(ErrCode::InternalError)?.recovery_request_id;
        let (should_release, _, res_late, _) = tracker.confirm_recovery_result(
            "n_worker",
            &rec,
            &turn,
            false,
            &TurnRecoveryConfirmation {
                recovery_request_id: req_id.clone(),
                target_turn_id: "t_200".to_string(),
                result_code: RecoveryConfirmationCode::TargetStopped,
                observed_progress_seq: Some(4),
                command_exit_code: Some(0),
                active_child_processes: Some(0),
            },
            1_751 + 61,
        )?;
        assert!(!should_release);
        assert!(!res_late.recovered);
        assert!(res_late.escalated_to_human);
        assert_eq!(
            res_late.outcome,
            RecoveryActionOutcome::EscalatedConfirmTimeout
        );
        // Subsequent maintenance sweep must NOT double-audit the same expired request.
        let (expired_after, _) = tracker.expire_timed_out_recoveries(
            &[rec],
            &HashSet::new(),
            &HashSet::new(),
            1_751 + 62,
        )?;
        assert!(expired_after.is_empty());
        assert_eq!(
            tracker
                .list_recovery_audit()
                .iter()
                .filter(|a| {
                    a.outcome == RecoveryActionOutcome::EscalatedConfirmTimeout
                        && a.recovery_request_id.as_deref() == Some(req_id.as_str())
                })
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn queued_tail_turn_behind_healthy_head_does_not_emit_false_stall_alert() -> Result<(), ErrCode>
    {
        let tracker = ExecutionTracker::new();
        let (mut rec, head_turn) = sample_node_and_turn("n_mac", "t_head", 1_000);
        let mut tail_turn = head_turn;
        tail_turn.turn_id = "t_tail".to_string();
        tail_turn.created_at = 1_060;
        rec.active_turns.push(tail_turn);

        tracker.on_turn_dispatched("n_mac", "t_head", 1_000);
        tracker.on_turn_dispatched("n_mac", "t_tail", 1_060);

        // Head turn is actively building (`progress_seq` advanced + active child process).
        // Tail turn is queued behind it (`progress_seq == 1`, silent 650s > 600s generic threshold).
        tracker.ingest_telemetry(
            "n_mac",
            &ExecutionTelemetry {
                turn_id: Some("t_head".to_string()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(1),
                command_label: Some("cargo test".to_string()),
                progress_seq: Some(5),
                reported_at: Some(1_700),
                ..Default::default()
            },
            1_700,
        );
        rec.last_heartbeat_ts = 1_700;

        let alerts = tracker.evaluate_stall_alerts(
            std::slice::from_ref(&rec),
            &HashSet::new(),
            &HashSet::new(),
            1_710,
        )?;
        assert!(
            alerts.is_empty(),
            "queued tail turn must not false-alert while head turn is healthy: {alerts:?}"
        );

        // If a concurrent turn actually started running (`progress_seq >= 2`) and then goes silent
        // past the generic stall threshold, it MUST alert even while the head turn is healthy.
        tracker.ingest_telemetry(
            "n_mac",
            &ExecutionTelemetry {
                turn_id: Some("t_tail".to_string()),
                activity: Some(ExecutionActivityKind::ModelWaiting),
                progress_seq: Some(2),
                reported_at: Some(1_715),
                ..Default::default()
            },
            1_715,
        );
        tracker.on_heartbeat("n_mac", None, 2_330);
        tracker.ingest_telemetry(
            "n_mac",
            &ExecutionTelemetry {
                turn_id: Some("t_head".to_string()),
                activity: Some(ExecutionActivityKind::BuildTesting),
                active_child_processes: Some(1),
                command_label: Some("cargo test".to_string()),
                progress_seq: Some(6),
                reported_at: Some(2_330),
                ..Default::default()
            },
            2_330,
        );
        rec.last_heartbeat_ts = 2_330;

        let alerts_after_started = tracker.evaluate_stall_alerts(
            std::slice::from_ref(&rec),
            &HashSet::new(),
            &HashSet::new(),
            2_340,
        )?;
        assert_eq!(alerts_after_started.len(), 1);
        assert_eq!(alerts_after_started[0].turn_id, "t_tail");

        // Persisting + hydrating alerted_turns prevents duplicate alerts across Hub restarts.
        let persisted = tracker.export_persisted_alerted_turns();
        assert!(persisted.iter().any(|id| id == "t_tail"));
        let restored = ExecutionTracker::new();
        restored.hydrate_persisted_turn_telemetry(tracker.export_persisted_turn_telemetry());
        restored.hydrate_persisted_alerted_turns(persisted);
        let dup_alerts = restored.evaluate_stall_alerts(
            std::slice::from_ref(&rec),
            &HashSet::new(),
            &HashSet::new(),
            2_350,
        )?;
        assert!(
            !dup_alerts.iter().any(|a| a.turn_id == "t_tail"),
            "hydrated alerted turn must not re-alert after Hub restart: {dup_alerts:?}"
        );
        Ok(())
    }
}
