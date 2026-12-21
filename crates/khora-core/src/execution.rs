//! P0-1 Execution State Classification & Evidence-Based Stuck-Turn Recovery.
//!
//! Platform- and provider-agnostic diagnostics allowing operators and watchdogs to distinguish:
//! - `model_waiting` (LLM reasoning / waiting for model output)
//! - `command_executing` (short/general command execution with active child process)
//! - `build_testing` (long-running compile / test command, even when silent for >40m)
//! - `approval_waiting` (paused waiting for human/policy approval)
//! - `sleep_waking` (within post-sleep wake grace window)
//! - `telemetry_lost` (missing or stale telemetry — insufficient evidence to auto-recover)
//! - `truly_stalled` (sufficient positive evidence that a turn is stuck, e.g., command exited
//!   with code 0 and 0 active child processes, yet turn never terminated past declared window)
//!
//! Hard invariants:
//! 1. Command exit code (`command_exit_code`) and turn outcome (`turn_outcome`) are ALWAYS stored
//!    and reported separately — a hung turn after exit code 0 is NEVER misclassified as a test failure.
//! 2. Within a declared stall window, at most ONE alert is emitted per stalled turn.
//! 3. Auto-recovery ONLY targets the specific stuck `turn_id` when evidence is sufficient AND
//!    no fresh progress arrived right before recovery AND recovery attempts are within limit.
//! 4. Silent long builds, approval waits, sleep/wake grace, telemetry loss, and last-moment new
//!    progress produce ZERO false kills; insufficient evidence or exhausted attempts escalate to human.

use std::collections::{HashMap, HashSet};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ErrCode, LifecycleState, PhaseCode, ReasonCode};
use serde::{Deserialize, Serialize};

use crate::node_registry::{NodeRecord, PendingTurn};

pub const RELIABILITY_EXT_NS: &str = "khora.reliability";
pub const RECOVERY_AUDIT_EXT_KEY: &str = "turn_recovery_audit";
const MAX_RECOVERY_AUDIT_ENTRIES: usize = 200;

/// Operator-visible fine-grained execution classification for a node or active turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionActivityKind {
    Idle,
    ModelWaiting,
    CommandExecuting,
    BuildTesting,
    ApprovalWaiting,
    SleepWaking,
    TelemetryLost,
    TrulyStalled,
}

/// Turn-level conclusion, strictly decoupled from any command's process exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Running,
    Completed,
    Failed,
    RecoveredFromStall,
    EscalatedToHuman,
    Cancelled,
}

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
    /// Optional short sanitized label of the running or last command (e.g., `"cargo test"`).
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
    /// before declaring `truly_stalled`.
    pub post_command_stall_sec: u64,
    /// General model/turn silence threshold (sec) used for human alerting when no child process is active.
    pub generic_stall_alert_sec: u64,
    /// Maximum age (sec) of node heartbeat/telemetry before declaring `telemetry_lost`.
    pub telemetry_stale_sec: u64,
    /// Post-sleep wake grace window (sec) during which turns are classified `sleep_waking` (never killed).
    pub wake_grace_sec: u64,
    /// Maximum automatic recoveries allowed per turn before escalating to human.
    pub max_recovery_attempts_per_turn: u32,
    /// Maximum automatic recoveries allowed per node within `node_recovery_window_sec`.
    pub max_recovery_attempts_per_node: u32,
    /// Sliding window (sec) for per-node recovery rate limiting.
    pub node_recovery_window_sec: u64,
}

impl Default for StallPolicyConfig {
    fn default() -> Self {
        Self {
            post_command_stall_sec: 180,
            generic_stall_alert_sec: 1_800,
            telemetry_stale_sec: 120,
            wake_grace_sec: 120,
            max_recovery_attempts_per_turn: 2,
            max_recovery_attempts_per_node: 5,
            node_recovery_window_sec: 3_600,
        }
    }
}

/// Structured evidence explaining WHY a turn/node received its current classification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionDecisionBasis {
    pub lifecycle_state: u8,
    pub reason_code: u16,
    pub last_activity_ts: i64,
    pub last_telemetry_ts: i64,
    pub silence_sec: i64,
    pub telemetry_age_sec: i64,
    pub active_child_processes: Option<u32>,
    pub last_command_exit_code: Option<i32>,
    pub last_command_finished_at: Option<i64>,
    pub post_command_silence_sec: Option<i64>,
    pub pending_approval: bool,
    pub within_wake_grace: bool,
    pub progress_seq: u64,
    pub sufficient_evidence_for_recovery: bool,
    pub rule_matched: String,
    pub explanation: String,
}

/// Diagnostic snapshot for a single active (or recently terminated) turn.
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
    pub decision_rule: String,
    pub recorded_at: i64,
}

/// Outcome of attempting targeted stuck-turn recovery on a specific `turn_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryActionOutcome {
    RecoveredTargetTurn,
    AbortedNewProgress,
    BlockedNotStalled,
    EscalatedInsufficientEvidence,
    EscalatedAttemptLimitReached,
}

/// Persisted audit record for every recovery evaluation or action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecoveryAuditRecord {
    pub audit_id: String,
    pub ts: i64,
    pub actor_id: String,
    pub node_id: String,
    pub turn_id: String,
    pub activity: ExecutionActivityKind,
    pub outcome: RecoveryActionOutcome,
    pub command_exit_code: Option<i32>,
    pub turn_outcome: TurnOutcome,
    pub recovery_attempt_number: u32,
    pub escalated_to_human: bool,
    pub decision_basis: ExecutionDecisionBasis,
    pub note: String,
}

/// Result of a targeted single-turn recovery check/execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnRecoveryResult {
    pub recovered: bool,
    pub outcome: RecoveryActionOutcome,
    pub node_id: String,
    pub turn_id: String,
    pub command_exit_code: Option<i32>,
    pub turn_outcome: TurnOutcome,
    pub escalated_to_human: bool,
    pub audit: TurnRecoveryAuditRecord,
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
    active_child_processes: Option<u32>,
    last_command_exit_code: Option<i32>,
    last_command_finished_at: Option<i64>,
    command_label: Option<String>,
    progress_seq: u64,
    last_progress_ts: i64,
    last_telemetry_ts: i64,
    last_wake_ts: Option<i64>,
    recovery_attempts: u32,
    escalated_to_human: bool,
    alerted: bool,
}

#[derive(Debug, Default)]
struct ExecutionTrackerState {
    policy: StallPolicyConfig,
    /// Per `(node_id, turn_id)` live telemetry & progress tracking.
    turns: HashMap<(String, String), TurnTelemetryState>,
    /// Per `node_id` latest wake timestamp and latest telemetry timestamp.
    node_wake_ts: HashMap<String, i64>,
    node_telemetry_ts: HashMap<String, i64>,
    /// Per `node_id` timestamps of executed auto-recoveries (for sliding-window rate limit).
    node_recovery_history: HashMap<String, Vec<i64>>,
    /// Alerted `(turn_id, window_tag)` keys ensuring single alert per declared window.
    alerted_turns: HashSet<String>,
    /// Preserved terminal/recovered turn outcomes (decoupling command_exit_code from turn_outcome).
    outcomes: HashMap<String, TurnOutcomeRecord>,
    /// Append-only (bounded) recovery audit log.
    audit_log: Vec<TurnRecoveryAuditRecord>,
    audit_seq: u64,
}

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

    /// Hydrates persisted recovery audit records from storage on startup.
    pub fn hydrate_audit_log(&self, records: Vec<TurnRecoveryAuditRecord>) {
        if let Ok(mut state) = self.write_state() {
            state.audit_seq = records.len() as u64;
            state.audit_log = records;
            state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
        }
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
            entry.last_telemetry_ts = now_ts;
            state.node_telemetry_ts.insert(node_id.to_string(), now_ts);
        }
    }

    /// Records a streaming `TurnChunk` as fresh forward progress and refines inferred activity.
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
            entry.last_telemetry_ts = entry.last_telemetry_ts.max(now_ts);
            if phase_code == PhaseCode::ToolExec {
                let inferred = classify_command_label(delta);
                if entry.reported_activity.is_none()
                    || matches!(
                        entry.reported_activity,
                        Some(ExecutionActivityKind::ModelWaiting)
                    )
                {
                    entry.reported_activity = Some(inferred);
                }
            } else if matches!(phase_code, PhaseCode::OutputDelta | PhaseCode::Reasoning)
                && entry.reported_activity.is_none()
            {
                entry.reported_activity = Some(ExecutionActivityKind::ModelWaiting);
            }
            // Clear stale alert flag once genuine new progress arrives.
            entry.alerted = false;
            state.alerted_turns.remove(turn_id);
            state
                .node_telemetry_ts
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
                .node_telemetry_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(wake_ts))
                .or_insert(wake_ts);
        }
    }

    /// Records heartbeat receipt (keeps telemetry fresh even for legacy nodes without `execution`).
    pub fn on_heartbeat(&self, node_id: &str, telemetry: Option<&ExecutionTelemetry>, now_ts: i64) {
        if let Some(tel) = telemetry {
            self.ingest_telemetry(node_id, tel, now_ts);
            return;
        }
        if let Ok(mut state) = self.write_state() {
            state
                .node_telemetry_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(now_ts))
                .or_insert(now_ts);
            for ((nid, _), tstate) in &mut state.turns {
                if nid == node_id {
                    tstate.last_telemetry_ts = tstate.last_telemetry_ts.max(now_ts);
                }
            }
        }
    }

    /// Ingests structured [`ExecutionTelemetry`] reported by a node or operator probe.
    pub fn ingest_telemetry(&self, node_id: &str, tel: &ExecutionTelemetry, now_ts: i64) {
        let sample_ts = tel.reported_at.unwrap_or(now_ts);
        if let Ok(mut state) = self.write_state() {
            state
                .node_telemetry_ts
                .entry(node_id.to_string())
                .and_modify(|ts| *ts = (*ts).max(sample_ts))
                .or_insert(sample_ts);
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
                    entry.last_telemetry_ts = entry.last_telemetry_ts.max(sample_ts);
                    if let Some(act) = tel.activity {
                        entry.reported_activity = Some(act);
                    }
                    if tel.active_child_processes.is_some() {
                        entry.active_child_processes = tel.active_child_processes;
                    }
                    if tel.last_command_exit_code.is_some() {
                        entry.last_command_exit_code = tel.last_command_exit_code;
                    }
                    if tel.last_command_finished_at.is_some() {
                        entry.last_command_finished_at = tel.last_command_finished_at;
                    }
                    if let Some(ref lbl) = tel.command_label {
                        let cleaned: String = lbl.trim().chars().take(120).collect();
                        if !cleaned.is_empty() {
                            entry.command_label = Some(cleaned);
                        }
                    }
                    if let Some(w_ts) = tel.last_wake_ts {
                        entry.last_wake_ts = Some(entry.last_wake_ts.map_or(w_ts, |p| p.max(w_ts)));
                    }
                    if let Some(seq) = tel.progress_seq
                        && seq > prev_seq
                    {
                        entry.progress_seq = seq;
                        entry.last_progress_ts = entry.last_progress_ts.max(sample_ts);
                        entry.alerted = false;
                        state.alerted_turns.remove(tid_clean);
                    }
                }
            }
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
                    decision_rule: "turn_done_received".to_string(),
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

        let last_telemetry_ts = state
            .node_telemetry_ts
            .get(&rec.meta.node_id)
            .copied()
            .unwrap_or(rec.last_heartbeat_ts);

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
            last_activity_ts: rec.last_activity_ts,
            last_heartbeat_ts: rec.last_heartbeat_ts,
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
            for turn in &rec.active_turns {
                let has_ap = node_ap || pending_approval_turns.contains(&turn.turn_id);
                let view = classify_turn_inner(&state, rec, turn, has_ap, now_ts);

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
                    // Already alerted once within this stall window.
                    continue;
                }
                if let Some(tstate) = state
                    .turns
                    .get_mut(&(rec.meta.node_id.clone(), turn.turn_id.clone()))
                {
                    tstate.alerted = true;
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
                    decision_basis: view.decision_basis,
                });
            }
        }
        Ok(alerts)
    }

    /// Evaluates whether a specific `turn_id` on `node_id` may be safely recovered RIGHT NOW.
    ///
    /// Performs an atomic last-moment check against `expected_progress_seq` (if supplied) AND
    /// live telemetry/approval/wake/child-process evidence. Always appends an audit entry.
    /// Returns `(should_execute_recovery, TurnRecoveryResult, updated_audit_log)`.
    #[allow(clippy::too_many_arguments)]
    pub fn evaluate_and_record_recovery(
        &self,
        actor_id: &str,
        rec: &NodeRecord,
        turn: &PendingTurn,
        has_pending_approval: bool,
        expected_progress_seq: Option<u64>,
        note: Option<&str>,
        now_ts: i64,
    ) -> Result<(bool, TurnRecoveryResult, Vec<TurnRecoveryAuditRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let view = classify_turn_inner(&state, rec, turn, has_pending_approval, now_ts);
        let key = (rec.meta.node_id.clone(), turn.turn_id.clone());
        let current_seq = state.turns.get(&key).map_or(0, |t| t.progress_seq);
        let prev_attempts = state.turns.get(&key).map_or(0, |t| t.recovery_attempts);
        let window_i64 = i64::try_from(state.policy.node_recovery_window_sec).unwrap_or(i64::MAX);
        let recent_node_recoveries = state
            .node_recovery_history
            .get(&rec.meta.node_id)
            .map(|hist| {
                hist.iter()
                    .filter(|&&ts| now_ts.saturating_sub(ts) <= window_i64)
                    .count() as u32
            })
            .unwrap_or(0);

        // 1. Abort immediately if fresh progress arrived right before recovery!
        let fresh_progress = expected_progress_seq.is_some_and(|exp| current_seq > exp);
        let (should_recover, outcome, turn_outcome, escalated, reason_note) = if fresh_progress {
            (
                false,
                RecoveryActionOutcome::AbortedNewProgress,
                TurnOutcome::Running,
                false,
                format!(
                    "new_progress_observed_before_recovery(prev_seq={}, current_seq={current_seq})",
                    expected_progress_seq.unwrap_or(0)
                ),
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
                false,
                RecoveryActionOutcome::BlockedNotStalled,
                TurnOutcome::Running,
                false,
                format!(
                    "zero_false_kill_guard: activity={:?} rule={}",
                    view.activity, view.decision_basis.rule_matched
                ),
            )
        } else if !view.decision_basis.sufficient_evidence_for_recovery {
            if let Some(t) = state.turns.get_mut(&key) {
                t.escalated_to_human = true;
            }
            (
                false,
                RecoveryActionOutcome::EscalatedInsufficientEvidence,
                TurnOutcome::EscalatedToHuman,
                true,
                format!(
                    "insufficient_evidence_escalated_to_human: {}",
                    view.decision_basis.explanation
                ),
            )
        } else if prev_attempts >= state.policy.max_recovery_attempts_per_turn
            || recent_node_recoveries >= state.policy.max_recovery_attempts_per_node
        {
            if let Some(t) = state.turns.get_mut(&key) {
                t.escalated_to_human = true;
            }
            (
                false,
                RecoveryActionOutcome::EscalatedAttemptLimitReached,
                TurnOutcome::EscalatedToHuman,
                true,
                format!(
                    "recovery_limit_reached(turn_attempts={prev_attempts}/{}, node_recent={recent_node_recoveries}/{})",
                    state.policy.max_recovery_attempts_per_turn,
                    state.policy.max_recovery_attempts_per_node
                ),
            )
        } else {
            let attempt_no = prev_attempts.saturating_add(1);
            let t = state.turns.entry(key.clone()).or_default();
            t.recovery_attempts = attempt_no;
            let hist = state
                .node_recovery_history
                .entry(rec.meta.node_id.clone())
                .or_default();
            hist.retain(|&ts| now_ts.saturating_sub(ts) <= window_i64);
            hist.push(now_ts);
            state.alerted_turns.remove(&turn.turn_id);
            let outcome_rec = TurnOutcomeRecord {
                turn_id: turn.turn_id.clone(),
                node_id: rec.meta.node_id.clone(),
                space_id: turn.space_id.clone(),
                command_exit_code: view.command_exit_code,
                command_label: view.command_label.clone(),
                turn_outcome: TurnOutcome::RecoveredFromStall,
                status_code: None,
                recovery_attempts: attempt_no,
                escalated_to_human: false,
                decision_rule: view.decision_basis.rule_matched.clone(),
                recorded_at: now_ts,
            };
            state.outcomes.insert(turn.turn_id.clone(), outcome_rec);
            (
                true,
                RecoveryActionOutcome::RecoveredTargetTurn,
                TurnOutcome::RecoveredFromStall,
                false,
                note.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("recovered_target_stalled_turn_with_sufficient_evidence")
                    .to_string(),
            )
        };

        let attempt_num = state
            .turns
            .get(&key)
            .map_or(prev_attempts, |t| t.recovery_attempts);
        if should_recover {
            // Retain recovery attempt count only if turn is retried under same ID, otherwise remove live entry?
            // Keeping recovery_attempts in a tiny map? Wait: if same turn_id is ever re-observed, keeping
            // `recovery_attempts` allows enforcing per-turn attempt limits across retries!
        }

        state.audit_seq = state.audit_seq.saturating_add(1);
        let audit = TurnRecoveryAuditRecord {
            audit_id: format!("rec_{}_{}", now_ts, state.audit_seq),
            ts: now_ts,
            actor_id: actor_id.to_string(),
            node_id: rec.meta.node_id.clone(),
            turn_id: turn.turn_id.clone(),
            activity: view.activity,
            outcome,
            command_exit_code: view.command_exit_code,
            turn_outcome,
            recovery_attempt_number: attempt_num,
            escalated_to_human: escalated,
            decision_basis: view.decision_basis,
            note: reason_note,
        };
        state.audit_log.insert(0, audit.clone());
        state.audit_log.truncate(MAX_RECOVERY_AUDIT_ENTRIES);
        let audit_snapshot = state.audit_log.clone();

        Ok((
            should_recover,
            TurnRecoveryResult {
                recovered: should_recover,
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

    let last_activity_ts = tstate
        .map(|t| t.last_progress_ts)
        .unwrap_or(turn.created_at)
        .max(rec.last_activity_ts.min(now_ts))
        .max(turn.created_at);
    let last_telemetry_ts = tstate
        .map(|t| t.last_telemetry_ts)
        .unwrap_or(rec.last_heartbeat_ts)
        .max(rec.last_heartbeat_ts)
        .max(turn.created_at);
    let silence_sec = now_ts.saturating_sub(last_activity_ts).max(0);
    let telemetry_age_sec = now_ts.saturating_sub(last_telemetry_ts).max(0);

    let wake_ts = tstate
        .and_then(|t| t.last_wake_ts)
        .or_else(|| state.node_wake_ts.get(&rec.meta.node_id).copied());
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
    let post_cmd_silence = cmd_finished_at.map(|fin| now_ts.saturating_sub(fin).max(0));
    let progress_seq = tstate.map_or(0, |t| t.progress_seq);
    let recovery_attempts = tstate.map_or(0, |t| t.recovery_attempts);
    let escalated = tstate.is_some_and(|t| t.escalated_to_human);
    let alerted = tstate.is_some_and(|t| t.alerted) || state.alerted_turns.contains(&turn.turn_id);

    let telemetry_stale_i64 = i64::try_from(policy.telemetry_stale_sec).unwrap_or(i64::MAX);
    let post_cmd_stall_i64 = i64::try_from(policy.post_command_stall_sec).unwrap_or(i64::MAX);
    let generic_stall_i64 = i64::try_from(policy.generic_stall_alert_sec).unwrap_or(i64::MAX);

    let (activity, sufficient_evidence, rule_matched, explanation) = if approval_waiting {
        (
            ExecutionActivityKind::ApprovalWaiting,
            false,
            "approval_pending",
            "Turn is waiting on human/policy approval; zero auto-kill.".to_string(),
        )
    } else if within_wake_grace
        || tstate
            .and_then(|t| t.reported_activity)
            .is_some_and(|a| a == ExecutionActivityKind::SleepWaking)
    {
        (
            ExecutionActivityKind::SleepWaking,
            false,
            "sleep_wake_grace",
            "Node is within post-sleep wake grace window; zero auto-kill.".to_string(),
        )
    } else if telemetry_age_sec > telemetry_stale_i64 {
        (
            ExecutionActivityKind::TelemetryLost,
            false,
            "telemetry_stale_or_lost",
            format!(
                "Telemetry age {telemetry_age_sec}s exceeds stale threshold {telemetry_stale_i64}s; evidence insufficient for auto-kill, escalate to human."
            ),
        )
    } else if active_children.is_some_and(|n| n > 0) {
        let reported = tstate.and_then(|t| t.reported_activity);
        let is_build = matches!(reported, Some(ExecutionActivityKind::BuildTesting))
            || cmd_label
                .as_deref()
                .is_some_and(|l| classify_command_label(l) == ExecutionActivityKind::BuildTesting);
        if is_build {
            (
                ExecutionActivityKind::BuildTesting,
                false,
                "active_build_or_test_child_process",
                format!(
                    "Silent or active build/test still running with {} live child process(es); zero false kill.",
                    active_children.unwrap_or(1)
                ),
            )
        } else {
            (
                ExecutionActivityKind::CommandExecuting,
                false,
                "active_command_child_process",
                format!(
                    "Command still running with {} live child process(es); zero false kill.",
                    active_children.unwrap_or(1)
                ),
            )
        }
    } else if let (Some(exit_code), Some(0), Some(post_sil)) =
        (cmd_exit, active_children, post_cmd_silence)
    {
        if post_sil >= post_cmd_stall_i64 {
            (
                ExecutionActivityKind::TrulyStalled,
                true,
                "post_command_exit_zero_children_hung",
                format!(
                    "Command finished with exit_code={exit_code} {post_sil}s ago and active_child_processes=0 with fresh telemetry ({telemetry_age_sec}s), yet turn did not terminate (threshold={post_cmd_stall_i64}s). Sufficient evidence to recover target turn only."
                ),
            )
        } else {
            (
                ExecutionActivityKind::ModelWaiting,
                false,
                "post_command_settling",
                format!(
                    "Command exited ({exit_code}) {post_sil}s ago; waiting for model/turn finalization (threshold={post_cmd_stall_i64}s)."
                ),
            )
        }
    } else if silence_sec >= generic_stall_i64 {
        // Long silence without positive proof of post-command completion: report TrulyStalled
        // only when active_child_processes is explicitly 0 AND reported_activity is TrulyStalled,
        // otherwise evidence is insufficient (escalate to human rather than risking false kill).
        let explicit_zero_children = active_children == Some(0);
        if explicit_zero_children
            && tstate
                .and_then(|t| t.reported_activity)
                .is_some_and(|a| a == ExecutionActivityKind::TrulyStalled)
        {
            (
                ExecutionActivityKind::TrulyStalled,
                true,
                "explicit_stalled_zero_children",
                format!(
                    "Turn silent for {silence_sec}s with active_child_processes=0 and stalled telemetry."
                ),
            )
        } else {
            (
                ExecutionActivityKind::TrulyStalled,
                false,
                "long_silence_insufficient_evidence",
                format!(
                    "Turn silent for {silence_sec}s (>= {generic_stall_i64}s) without completed-command proof (active_child_processes={active_children:?}); escalate to human instead of blind kill."
                ),
            )
        }
    } else {
        match tstate.and_then(|t| t.reported_activity) {
            Some(ExecutionActivityKind::BuildTesting) => (
                ExecutionActivityKind::BuildTesting,
                false,
                "reported_build_testing",
                "Build/test activity reported within healthy telemetry window.".to_string(),
            ),
            Some(ExecutionActivityKind::CommandExecuting) => (
                ExecutionActivityKind::CommandExecuting,
                false,
                "reported_command_executing",
                "Command execution reported within healthy telemetry window.".to_string(),
            ),
            _ => (
                ExecutionActivityKind::ModelWaiting,
                false,
                "model_waiting_active",
                format!("Waiting on model/turn completion (silent {silence_sec}s)."),
            ),
        }
    };

    TurnExecutionView {
        node_id: rec.meta.node_id.clone(),
        turn_id: turn.turn_id.clone(),
        space_id: turn.space_id.clone(),
        activity,
        last_activity_ts,
        command_exit_code: cmd_exit,
        command_label: cmd_label,
        turn_outcome: if escalated {
            TurnOutcome::EscalatedToHuman
        } else {
            TurnOutcome::Running
        },
        recovery_attempts,
        escalated_to_human: escalated,
        alert_emitted: alerted,
        decision_basis: ExecutionDecisionBasis {
            lifecycle_state: rec.meta.lifecycle_state as u8,
            reason_code: rec.meta.reason_code as u16,
            last_activity_ts,
            last_telemetry_ts,
            silence_sec,
            telemetry_age_sec,
            active_child_processes: active_children,
            last_command_exit_code: cmd_exit,
            last_command_finished_at: cmd_finished_at,
            post_command_silence_sec: post_cmd_silence,
            pending_approval: approval_waiting,
            within_wake_grace,
            progress_seq,
            sufficient_evidence_for_recovery: sufficient_evidence,
            rule_matched: rule_matched.to_string(),
            explanation,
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
                    protocol_caps: 0,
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
    fn distinguishes_all_execution_states_with_zero_false_kills() -> Result<(), ErrCode> {
        let tracker = ExecutionTracker::new();
        let (mut rec, turn) = sample_node_and_turn("n_worker", "t_100", 1_000);
        tracker.on_turn_dispatched("n_worker", "t_100", 1_000);

        // 1. Model waiting
        let v1 = tracker.classify_turn(&rec, &turn, false, 1_030)?;
        assert_eq!(v1.activity, ExecutionActivityKind::ModelWaiting);
        assert!(!v1.decision_basis.sufficient_evidence_for_recovery);

        // 2. Silent long build (>40 min = 2500s silent, active child process = 1, fresh heartbeat)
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
        let (should_rec, res_build, _) = tracker
            .evaluate_and_record_recovery("watchdog", &rec, &turn, false, None, None, 3_500)?;
        assert!(!should_rec);
        assert_eq!(res_build.outcome, RecoveryActionOutcome::BlockedNotStalled);

        // 3. Approval waiting -> zero false kill
        let v_ap = tracker.classify_turn(&rec, &turn, true, 3_510)?;
        assert_eq!(v_ap.activity, ExecutionActivityKind::ApprovalWaiting);
        let (should_rec, res_ap, _) = tracker
            .evaluate_and_record_recovery("watchdog", &rec, &turn, true, None, None, 3_510)?;
        assert!(!should_rec);
        assert_eq!(res_ap.outcome, RecoveryActionOutcome::BlockedNotStalled);

        // 4. Sleep / wake grace -> zero false kill
        tracker.on_node_wake("n_worker", 3_520);
        let v_wake = tracker.classify_turn(&rec, &turn, false, 3_550)?;
        assert_eq!(v_wake.activity, ExecutionActivityKind::SleepWaking);
        let (should_rec, _, _) = tracker
            .evaluate_and_record_recovery("watchdog", &rec, &turn, false, None, None, 3_550)?;
        assert!(!should_rec);

        // 5. Telemetry lost -> insufficient evidence, escalate to human, zero false kill
        let v_lost = tracker.classify_turn(&rec, &turn, false, 3_900)?;
        assert_eq!(v_lost.activity, ExecutionActivityKind::TelemetryLost);
        assert!(!v_lost.decision_basis.sufficient_evidence_for_recovery);
        let (should_rec, res_lost, _) = tracker
            .evaluate_and_record_recovery("watchdog", &rec, &turn, false, None, None, 3_900)?;
        assert!(!should_rec);
        assert_eq!(
            res_lost.outcome,
            RecoveryActionOutcome::EscalatedInsufficientEvidence
        );
        assert!(res_lost.escalated_to_human);

        // 6. Command exited 0, 0 active children, fresh telemetry, past post_command_stall_sec -> TrulyStalled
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
        assert_eq!(v_stalled.command_exit_code, Some(0));

        // 6a. Single alert within declared window
        let empty = HashSet::new();
        let alerts_first = tracker.evaluate_stall_alerts(&[rec.clone()], &empty, &empty, 4_210)?;
        assert_eq!(alerts_first.len(), 1);
        let alerts_second = tracker.evaluate_stall_alerts(&[rec.clone()], &empty, &empty, 4_220)?;
        assert_eq!(alerts_second.len(), 0);

        // 6b. Last-moment new progress aborts recovery with zero false kill
        tracker.on_turn_chunk(
            "n_worker",
            "t_100",
            PhaseCode::OutputDelta,
            "finalizing...",
            4_225,
        );
        let (should_rec, res_abort, _) = tracker.evaluate_and_record_recovery(
            "watchdog",
            &rec,
            &turn,
            false,
            Some(5), // progress_seq moved to 6
            None,
            4_226,
        )?;
        assert!(!should_rec);
        assert_eq!(res_abort.outcome, RecoveryActionOutcome::AbortedNewProgress);

        // 6c. Recovery succeeds when evidence is sufficient and progress_seq unchanged, preserving exit_code=0 separately
        let (should_rec, res_ok, _) = tracker.evaluate_and_record_recovery(
            "watchdog",
            &rec,
            &turn,
            false,
            Some(6),
            Some("post-verify hang"),
            4_230,
        )?;
        assert!(should_rec);
        assert_eq!(res_ok.outcome, RecoveryActionOutcome::RecoveredTargetTurn);
        assert_eq!(res_ok.command_exit_code, Some(0));
        assert_eq!(res_ok.turn_outcome, TurnOutcome::RecoveredFromStall);
        Ok(())
    }
}
