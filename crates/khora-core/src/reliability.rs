//! P0-2 Hub-Side Disconnect Reconciliation, Idempotent Receipts & Cross-Node Side-Effect Ledger.
//!
//! Provides durable, restart-safe guarantees for:
//! 1. **Single-executor fencing (`executor_epoch`)**: each node session receives a monotonic epoch
//!    so stale connections / superseded executors can never mutate state after reconnect.
//! 2. **Turn Receipt Ledger (`TurnReceipt`)**: committed `op=204 TurnDone` records survive Hub
//!    restarts so replayed `TurnDone` frames after ack loss return idempotent `op=900 Ack` without
//!    double-counting usage, cost, events, or downstream flows.
//! 3. **In-Flight Turn Persistence & Reconciliation**: active dispatches are persisted so Hub
//!    restart + node reconnect can reconcile running vs completed vs missing vs frozen turns, and
//!    turn sequence numbers remain strictly monotonic across restarts.
//! 4. **Duplicate Dispatch Guard**: idempotency keys on dispatches prevent duplicate turns.
//! 5. **Cross-Node Side-Effect Ledger (`SideEffectLedger`)**:
//!    - Reproduces & prevents double-execution when "side-effect completed, ack/receipt lost":
//!      same-node retry AND cross-node failover replay return the committed receipt while business
//!      effect executes strictly ONCE.
//!    - Unknown-outcome freeze: when an external non-idempotent side-effect enters an uncertain
//!      state (transport dropped / timed out before confirmation), it is frozen in
//!      `UnknownFrozen`, refusing blind replay across ALL nodes until explicit human verification.

use std::collections::HashMap;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{ErrCode, UsageStats, compute_stable_hash_hex};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

pub const SIDE_EFFECTS_EXT_NS: &str = "khora.side_effects";
pub const SIDE_EFFECTS_LEDGER_KEY: &str = "ledger";
pub const TURN_RECEIPTS_EXT_KEY: &str = "turn_receipts";
pub const IN_FLIGHT_TURNS_EXT_KEY: &str = "in_flight_turns";
pub const DISPATCH_KEYS_EXT_KEY: &str = "dispatch_keys";
pub const TURN_SEQ_EXT_KEY: &str = "turn_seq_counter";

const MAX_TURN_RECEIPTS: usize = 2_000;
const MAX_SIDE_EFFECT_RECORDS: usize = 2_000;
const MAX_DISPATCH_KEYS: usize = 2_000;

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

/// Persistent record of a committed `op=204 TurnDone` enabling idempotent ACK replay after
/// disconnect, late-starting proxy, or Hub restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnReceipt {
    pub turn_id: String,
    pub node_id: String,
    pub space_id: String,
    pub status_code: u16,
    pub output_hash: String,
    pub usage: UsageStats,
    pub committed_at: i64,
    #[serde(default)]
    pub duplicate_replay_count: u32,
}

/// Persistent snapshot of an in-flight turn so Hub restarts can reconcile with reconnecting nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedInFlightTurn {
    pub turn_id: String,
    pub event_id: String,
    pub space_id: String,
    pub node_id: String,
    pub from_id: String,
    pub content: String,
    pub turn_token_budget: u64,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch_idempotency_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_side_effect_key: Option<String>,
}

/// Pure-numeric retry safety classification for a side-effecting business operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RetrySafety {
    /// Safe to retry when previously failed before confirmation (e.g., idempotent upsert).
    #[default]
    Idempotent = 0,
    /// Cannot safely auto-replay when execution outcome is unknown (e.g., external publish/transfer);
    /// must freeze and escalate for human verification.
    NonIdempotentUnknownFreeze = 1,
}

impl_numeric_enum_u8!(RetrySafety {
    Idempotent = 0,
    NonIdempotentUnknownFreeze = 1,
});

/// Pure-numeric lifecycle state of an entry in the cross-node [`SideEffectLedger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SideEffectStatus {
    InFlight = 0,
    Committed = 1,
    UnknownFrozen = 2,
    HumanConfirmedNotApplied = 3,
}

impl_numeric_enum_u8!(SideEffectStatus {
    InFlight = 0,
    Committed = 1,
    UnknownFrozen = 2,
    HumanConfirmedNotApplied = 3,
});

/// Pure-numeric disposition code returned when reserving a side-effect key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SideEffectDispositionCode {
    ProceedExecute = 0,
    ReplayedCommitted = 1,
    FrozenPendingHumanVerification = 2,
    InFlightConflict = 3,
}

impl_numeric_enum_u8!(SideEffectDispositionCode {
    ProceedExecute = 0,
    ReplayedCommitted = 1,
    FrozenPendingHumanVerification = 2,
    InFlightConflict = 3,
});

/// Persistent ledger record for a single logical business side effect across all nodes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SideEffectRecord {
    pub idempotency_key: String,
    pub operation: String,
    pub payload_hash: String,
    pub safety: RetrySafety,
    pub status: SideEffectStatus,
    pub first_node_id: String,
    pub last_attempt_node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    /// Number of times the underlying business effect was actually executed (must remain <= 1 on Commit).
    pub business_executions: u32,
    /// Total request attempts (initial + retries + cross-node failovers).
    pub attempt_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeze_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_by: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Request to reserve/evaluate a side-effecting operation under idempotency & freeze rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SideEffectReserveRequest {
    pub idempotency_key: String,
    pub operation: String,
    pub node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub payload: Value,
    #[serde(default)]
    pub safety: RetrySafety,
}

/// Outcome of reserving a side-effect key before running the underlying operation.
#[derive(Debug, Clone, PartialEq)]
pub enum SideEffectReserveOutcome {
    /// Caller holds exclusive reservation to execute the side effect once.
    ProceedExecute { record: SideEffectRecord },
    /// Effect was ALREADY committed (on same node or another node); return cached receipt, DO NOT re-execute!
    ReplayedCommitted { record: SideEffectRecord },
    /// Outcome is unknown and unsafe to replay; paused pending explicit human verification.
    FrozenPendingHumanVerification { record: SideEffectRecord },
    /// Another executor is currently in-flight on the exact same key; refuse duplicate concurrent execution.
    InFlightConflict { record: SideEffectRecord },
}

impl SideEffectReserveOutcome {
    #[must_use]
    pub const fn disposition_code(&self) -> SideEffectDispositionCode {
        match self {
            Self::ProceedExecute { .. } => SideEffectDispositionCode::ProceedExecute,
            Self::ReplayedCommitted { .. } => SideEffectDispositionCode::ReplayedCommitted,
            Self::FrozenPendingHumanVerification { .. } => {
                SideEffectDispositionCode::FrozenPendingHumanVerification
            }
            Self::InFlightConflict { .. } => SideEffectDispositionCode::InFlightConflict,
        }
    }
}

/// Pure-numeric operator decision to unfreeze an `UnknownFrozen` side effect after manual verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SideEffectHumanResolution {
    /// Human verified the external target ALREADY applied the effect.
    ConfirmCommitted = 1,
    /// Human verified the external target did NOT apply the effect; safe to retry once.
    ConfirmNotAppliedAllowRetry = 2,
}

impl_numeric_enum_u8!(SideEffectHumanResolution {
    ConfirmCommitted = 1,
    ConfirmNotAppliedAllowRetry = 2,
});

/// Pure-numeric delivery lifecycle state for an idempotent client-input dispatch key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DispatchDeliveryStatus {
    /// Reserved in Hub/SQLite before outbound transport send; if observed across a restart
    /// without reconciliation, delivery is unknown and MUST NOT blindly replay or falsely ack.
    Reserved = 0,
    /// Confirmed handed off to the node's live outbound transport.
    #[default]
    Dispatched = 1,
    /// Deterministically failed before entering outbound transport (e.g., closed/disconnected
    /// channel); safe to retry once the node reconnects with the exact same logical request.
    DeliveryFailed = 2,
    /// Turn completed and committed a durable [`TurnReceipt`].
    Completed = 3,
    /// Delivery or execution outcome is unknown (e.g., Hub crashed while `Reserved` and node
    /// reconciled without the turn in flight or completed); paused pending human verification.
    UnknownFrozen = 4,
}

impl_numeric_enum_u8!(DispatchDeliveryStatus {
    Reserved = 0,
    Dispatched = 1,
    DeliveryFailed = 2,
    Completed = 3,
    UnknownFrozen = 4,
});

/// Persistent idempotency record binding a dispatch key to its authorization scope, canonical
/// request digest, assigned turn, and delivery lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchKeyRecord {
    pub turn_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    /// Canonical SHA-256 digest of `(from_id, space_id, input_type, content)`.
    /// Deliberately excludes `target_node_id` so legitimate cross-node failover retries of the
    /// exact same logical request still deduplicate while content/scope mismatches are rejected.
    #[serde(default)]
    pub request_digest: String,
    #[serde(default)]
    pub delivery_status: DispatchDeliveryStatus,
    #[serde(default)]
    pub updated_at: i64,
}

/// Computes the canonical authorization-scope + logical payload digest for a client input request.
#[must_use]
pub fn compute_client_input_digest(
    from_id: &str,
    space_id: &str,
    input_type: u8,
    content: &str,
) -> String {
    let canonical = serde_json::json!({
        "from_id": from_id.trim(),
        "space_id": space_id.trim(),
        "input_type": input_type,
        "content": content,
    });
    let serialized = serde_json::to_string(&canonical).unwrap_or_default();
    compute_stable_hash_hex(&serialized)
}

/// Parses persisted `dispatch_keys` supporting both structured [`DispatchKeyRecord`] maps and
/// legacy `key -> turn_id` string maps.
#[must_use]
pub fn parse_persisted_dispatch_keys(val: &Value) -> HashMap<String, DispatchKeyRecord> {
    let Some(obj) = val.as_object() else {
        return HashMap::new();
    };
    let mut out = HashMap::with_capacity(obj.len());
    for (k, v) in obj {
        if let Ok(rec) = serde_json::from_value::<DispatchKeyRecord>(v.clone()) {
            out.insert(k.clone(), rec);
        } else if let Some(tid) = v.as_str() {
            out.insert(
                k.clone(),
                DispatchKeyRecord {
                    turn_id: tid.to_string(),
                    node_id: None,
                    space_id: None,
                    request_digest: String::new(),
                    delivery_status: DispatchDeliveryStatus::Dispatched,
                    updated_at: 0,
                },
            );
        }
    }
    out
}

/// Result of an idempotent client-input dispatch (`POST /v1/input` or WS `op=201`).
#[derive(Debug, Clone)]
pub struct IdempotentDispatchOutcome<T> {
    pub dispatch: Option<T>,
    pub turn_id: String,
    pub node_id: Option<String>,
    pub space_id: Option<String>,
    pub idempotent_replay: bool,
}

/// Request payload for `POST /v1/nodes/{node_id}/reconcile`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeReconcileRequest {
    #[serde(default)]
    pub in_flight_turn_ids: Vec<String>,
    #[serde(default)]
    pub completed_turns: Vec<khora_proto::TurnDonePayload>,
}

/// Structured reconciliation report returned by `HubEngine::reconcile_node_state`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeReconcileReport {
    pub node_id: String,
    pub session_epoch: u64,
    pub reconciled_running: Vec<String>,
    pub reconciled_completed: Vec<String>,
    pub reconciled_idempotent_replays: Vec<String>,
    pub reconciled_missing_requeueable: Vec<String>,
    pub reconciled_frozen_unknown: Vec<String>,
    pub stale_turn_ids: Vec<String>,
}

#[derive(Debug, Default)]
struct ReliabilityState {
    /// Monotonic executor epoch per `node_id` for single-active-executor fencing.
    node_epochs: HashMap<String, u64>,
    /// Committed turn receipts keyed by `turn_id`.
    turn_receipts: HashMap<String, TurnReceipt>,
    /// Persisted active in-flight turns keyed by `turn_id`.
    in_flight_turns: HashMap<String, PersistedInFlightTurn>,
    /// Idempotent dispatch key -> structured [`DispatchKeyRecord`] mapping.
    dispatch_keys: HashMap<String, DispatchKeyRecord>,
    /// Cross-node side-effect ledger keyed by `idempotency_key`.
    side_effects: HashMap<String, SideEffectRecord>,
}

/// Parses numeric sequence suffix from turn IDs like `"t_42"` or `"ext_17"`.
#[must_use]
pub fn parse_turn_seq_from_id(turn_id: &str) -> Option<u64> {
    let trimmed = turn_id.trim();
    if let Some(num) = trimmed.strip_prefix("t_") {
        return num.parse::<u64>().ok();
    }
    if let Some(num) = trimmed.strip_prefix("ext_") {
        return num.parse::<u64>().ok();
    }
    None
}

/// Snapshot tuple of in-flight turns and dispatch idempotency keys.
pub type InFlightAndKeysSnapshot = (
    Vec<PersistedInFlightTurn>,
    HashMap<String, DispatchKeyRecord>,
);

/// Snapshot tuple of committed turn receipts, in-flight turns, and dispatch idempotency keys.
pub type ReliabilityTurnsSnapshot = (
    Vec<TurnReceipt>,
    Vec<PersistedInFlightTurn>,
    HashMap<String, DispatchKeyRecord>,
);

/// Snapshot tuple returned when resolving an uncertain dispatch key.
pub type ResolvedDispatchSnapshot = (
    DispatchKeyRecord,
    Vec<TurnReceipt>,
    Vec<PersistedInFlightTurn>,
    HashMap<String, DispatchKeyRecord>,
);

/// Snapshot of dispatch keys frozen by targeted recovery plus the updated key map.
pub type FrozenDispatchBatch = (Vec<String>, HashMap<String, DispatchKeyRecord>);

/// Summary returned by [`ReliabilityLedger::hydrate`] when orphaned in-flight side effects are
/// frozen or cleaned up during Hub restart hydration.
#[derive(Debug, Clone, Default)]
pub struct HydrateReliabilityOutcome {
    pub frozen_orphans: Vec<SideEffectRecord>,
    pub side_effects_changed: bool,
    pub side_effects_snapshot: Vec<SideEffectRecord>,
}

/// Thread-safe reconciliation & idempotency ledger owned by `HubEngine`.
#[derive(Debug, Default)]
pub struct ReliabilityLedger {
    inner: RwLock<ReliabilityState>,
}

impl ReliabilityLedger {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, ReliabilityState>, ErrCode> {
        self.inner.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, ReliabilityState>, ErrCode> {
        self.inner.write().map_err(|_| ErrCode::InternalError)
    }

    /// Hydrates durable receipts, in-flight turns, dispatch keys, and side-effect ledger from SQLite.
    ///
    /// Any `InFlight` non-idempotent side effect (`RetrySafety::NonIdempotentUnknownFreeze`) loaded
    /// across a Hub restart has lost its live executor without a recorded outcome and MUST transition
    /// to `SideEffectStatus::UnknownFrozen` so retries pause for explicit human verification instead
    /// of spinning in `InFlightConflict` or re-executing blindly.
    pub fn hydrate(
        &self,
        receipts: Vec<TurnReceipt>,
        in_flight: Vec<PersistedInFlightTurn>,
        dispatch_keys: HashMap<String, DispatchKeyRecord>,
        side_effects: Vec<SideEffectRecord>,
    ) -> HydrateReliabilityOutcome {
        let mut outcome = HydrateReliabilityOutcome::default();
        if let Ok(mut state) = self.write_state() {
            state.turn_receipts = receipts
                .into_iter()
                .map(|r| (r.turn_id.clone(), r))
                .collect();
            state.in_flight_turns = in_flight
                .into_iter()
                .map(|t| (t.turn_id.clone(), t))
                .collect();
            state.dispatch_keys = dispatch_keys;
            let mut hydrated_effects = HashMap::with_capacity(side_effects.len());
            for mut rec in side_effects {
                if rec.status == SideEffectStatus::InFlight {
                    if rec.safety == RetrySafety::NonIdempotentUnknownFreeze {
                        rec.status = SideEffectStatus::UnknownFrozen;
                        rec.freeze_reason = Some("hub_restart_orphan_inflight_unknown".to_string());
                        outcome.frozen_orphans.push(rec.clone());
                        outcome.side_effects_changed = true;
                        hydrated_effects.insert(rec.idempotency_key.clone(), rec);
                    } else {
                        // Idempotent in-flight reservation interrupted by Hub restart can safely retry.
                        outcome.side_effects_changed = true;
                    }
                } else {
                    hydrated_effects.insert(rec.idempotency_key.clone(), rec);
                }
            }
            state.side_effects = hydrated_effects;
            if outcome.side_effects_changed {
                outcome.side_effects_snapshot = state.side_effects.values().cloned().collect();
            }
        }
        outcome
    }

    /// Returns the maximum numeric turn sequence present across receipts, in-flight turns, and
    /// dispatch keys so restarted Hubs never reuse a historical or active turn ID.
    #[must_use]
    pub fn max_recorded_turn_seq(&self) -> u64 {
        let Ok(state) = self.read_state() else {
            return 0;
        };
        let mut max_seq = 0_u64;
        for tid in state.turn_receipts.keys() {
            if let Some(n) = parse_turn_seq_from_id(tid) {
                max_seq = max_seq.max(n);
            }
        }
        for tid in state.in_flight_turns.keys() {
            if let Some(n) = parse_turn_seq_from_id(tid) {
                max_seq = max_seq.max(n);
            }
        }
        for rec in state.dispatch_keys.values() {
            if let Some(n) = parse_turn_seq_from_id(&rec.turn_id) {
                max_seq = max_seq.max(n);
            }
        }
        max_seq
    }

    /// Snapshot helpers for transactional rollback when SQLite persistence fails.
    #[must_use]
    pub fn snapshot_side_effects(&self) -> Vec<SideEffectRecord> {
        self.inner
            .read()
            .map(|g| g.side_effects.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn restore_side_effects(&self, records: Vec<SideEffectRecord>) {
        if let Ok(mut state) = self.write_state() {
            state.side_effects = records
                .into_iter()
                .map(|r| (r.idempotency_key.clone(), r))
                .collect();
        }
    }

    #[must_use]
    pub fn snapshot_turns_and_receipts(&self) -> ReliabilityTurnsSnapshot {
        self.inner
            .read()
            .map(|g| {
                (
                    g.turn_receipts.values().cloned().collect(),
                    g.in_flight_turns.values().cloned().collect(),
                    g.dispatch_keys.clone(),
                )
            })
            .unwrap_or_default()
    }

    pub fn restore_turns_and_receipts(
        &self,
        receipts: Vec<TurnReceipt>,
        in_flight: Vec<PersistedInFlightTurn>,
        dispatch_keys: HashMap<String, DispatchKeyRecord>,
    ) {
        if let Ok(mut state) = self.write_state() {
            state.turn_receipts = receipts
                .into_iter()
                .map(|r| (r.turn_id.clone(), r))
                .collect();
            state.in_flight_turns = in_flight
                .into_iter()
                .map(|t| (t.turn_id.clone(), t))
                .collect();
            state.dispatch_keys = dispatch_keys;
        }
    }

    /// Advances and returns the monotonic fencing epoch for `node_id` on new connection registration.
    pub fn next_node_epoch(&self, node_id: &str) -> Result<u64, ErrCode> {
        let mut state = self.write_state()?;
        let entry = state.node_epochs.entry(node_id.to_string()).or_insert(0);
        *entry = entry.saturating_add(1);
        Ok(*entry)
    }

    /// Returns the current active fencing epoch for `node_id`.
    #[must_use]
    pub fn current_node_epoch(&self, node_id: &str) -> u64 {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.node_epochs.get(node_id).copied())
            .unwrap_or(0)
    }

    /// Looks up the full [`DispatchKeyRecord`] for `dispatch_key`.
    #[must_use]
    pub fn lookup_dispatch_record(&self, dispatch_key: &str) -> Option<DispatchKeyRecord> {
        let state = self.read_state().ok()?;
        let mut rec = state.dispatch_keys.get(dispatch_key)?.clone();
        if rec.node_id.is_none() || rec.space_id.is_none() {
            if let Some(inf) = state.in_flight_turns.get(&rec.turn_id) {
                rec.node_id.get_or_insert_with(|| inf.node_id.clone());
                rec.space_id.get_or_insert_with(|| inf.space_id.clone());
            } else if let Some(tr) = state.turn_receipts.get(&rec.turn_id) {
                rec.node_id.get_or_insert_with(|| tr.node_id.clone());
                rec.space_id.get_or_insert_with(|| tr.space_id.clone());
            }
        }
        Some(rec)
    }

    /// Lists persisted dispatch key records, optionally filtered by `delivery_status`.
    #[must_use]
    pub fn list_dispatch_records(
        &self,
        status_filter: Option<DispatchDeliveryStatus>,
    ) -> Vec<(String, DispatchKeyRecord)> {
        let Ok(state) = self.read_state() else {
            return Vec::new();
        };
        let mut out: Vec<(String, DispatchKeyRecord)> = state
            .dispatch_keys
            .iter()
            .filter(|(_, rec)| status_filter.is_none_or(|st| rec.delivery_status == st))
            .map(|(k, rec)| {
                let mut cloned = rec.clone();
                if cloned.node_id.is_none() || cloned.space_id.is_none() {
                    if let Some(inf) = state.in_flight_turns.get(&cloned.turn_id) {
                        cloned.node_id.get_or_insert_with(|| inf.node_id.clone());
                        cloned.space_id.get_or_insert_with(|| inf.space_id.clone());
                    } else if let Some(tr) = state.turn_receipts.get(&cloned.turn_id) {
                        cloned.node_id.get_or_insert_with(|| tr.node_id.clone());
                        cloned.space_id.get_or_insert_with(|| tr.space_id.clone());
                    }
                }
                (k.clone(), cloned)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Looks up whether `dispatch_key` already mapped to an existing `turn_id`.
    #[must_use]
    pub fn lookup_dispatch_key(&self, dispatch_key: &str) -> Option<String> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.dispatch_keys.get(dispatch_key).map(|r| r.turn_id.clone()))
    }

    /// Looks up `(turn_id, node_id, space_id)` for an already-recorded `dispatch_key`.
    #[must_use]
    pub fn lookup_dispatch_metadata(
        &self,
        dispatch_key: &str,
    ) -> Option<(String, Option<String>, Option<String>)> {
        let rec = self.lookup_dispatch_record(dispatch_key)?;
        Some((rec.turn_id, rec.node_id, rec.space_id))
    }

    /// Records a newly dispatched turn in the in-flight table (and optional idempotency key with
    /// canonical request digest and explicit delivery lifecycle state).
    pub fn record_in_flight_with_dispatch(
        &self,
        turn: PersistedInFlightTurn,
        request_digest: Option<String>,
        delivery_status: DispatchDeliveryStatus,
        now_ts: i64,
    ) -> Result<
        (
            Vec<PersistedInFlightTurn>,
            HashMap<String, DispatchKeyRecord>,
        ),
        ErrCode,
    > {
        let mut state = self.write_state()?;
        if let Some(ref key) = turn.dispatch_idempotency_key {
            let trimmed = key.trim();
            if !trimmed.is_empty() {
                if state.dispatch_keys.len() >= MAX_DISPATCH_KEYS
                    && !state.dispatch_keys.contains_key(trimmed)
                    && let Some(first_k) = state.dispatch_keys.keys().next().cloned()
                {
                    state.dispatch_keys.remove(&first_k);
                }
                state.dispatch_keys.insert(
                    trimmed.to_string(),
                    DispatchKeyRecord {
                        turn_id: turn.turn_id.clone(),
                        node_id: Some(turn.node_id.clone()),
                        space_id: Some(turn.space_id.clone()),
                        request_digest: request_digest.unwrap_or_default(),
                        delivery_status,
                        updated_at: now_ts,
                    },
                );
            }
        }
        state.in_flight_turns.insert(turn.turn_id.clone(), turn);
        Ok((
            state.in_flight_turns.values().cloned().collect(),
            state.dispatch_keys.clone(),
        ))
    }

    /// Records a newly dispatched turn in the in-flight table (defaulting to `Dispatched`).
    pub fn record_in_flight(
        &self,
        turn: PersistedInFlightTurn,
    ) -> Result<
        (
            Vec<PersistedInFlightTurn>,
            HashMap<String, DispatchKeyRecord>,
        ),
        ErrCode,
    > {
        let created_at = turn.created_at;
        self.record_in_flight_with_dispatch(
            turn,
            None,
            DispatchDeliveryStatus::Dispatched,
            created_at,
        )
    }

    /// Transitions a dispatch key's delivery lifecycle status (e.g., `Reserved -> Dispatched`).
    pub fn set_dispatch_delivery_status(
        &self,
        dispatch_key: &str,
        status: DispatchDeliveryStatus,
        now_ts: i64,
    ) -> Result<HashMap<String, DispatchKeyRecord>, ErrCode> {
        let mut state = self.write_state()?;
        if let Some(rec) = state.dispatch_keys.get_mut(dispatch_key.trim()) {
            rec.delivery_status = status;
            rec.updated_at = now_ts;
        }
        Ok(state.dispatch_keys.clone())
    }

    /// Reassigns persisted ownership of `turn_id` to `new_node_id` when a safe turn is handed off
    /// so `NodeRegistry` and `ReliabilityLedger` share a single source of truth for ownership.
    pub fn reassign_in_flight_owner(
        &self,
        turn_id: &str,
        new_node_id: &str,
        now_ts: i64,
    ) -> Result<Option<InFlightAndKeysSnapshot>, ErrCode> {
        let mut state = self.write_state()?;
        let dkey_opt = {
            let Some(turn) = state.in_flight_turns.get_mut(turn_id) else {
                return Ok(None);
            };
            turn.node_id = new_node_id.to_string();
            turn.dispatch_idempotency_key.clone()
        };
        if let Some(ref dkey) = dkey_opt
            && let Some(rec) = state.dispatch_keys.get_mut(dkey.trim())
            && rec.turn_id == turn_id
        {
            rec.node_id = Some(new_node_id.to_string());
            rec.updated_at = now_ts;
        }
        Ok(Some((
            state.in_flight_turns.values().cloned().collect(),
            state.dispatch_keys.clone(),
        )))
    }

    /// Marks a reserved dispatch key as deterministically `DeliveryFailed` (never entered
    /// outbound transport) and removes its undelivered turn from `in_flight_turns` while
    /// preserving `request_digest` so retries with matching payloads re-dispatch cleanly and
    /// mismatched payloads are still rejected.
    pub fn mark_dispatch_delivery_failed(
        &self,
        dispatch_key: &str,
        turn_id: &str,
        now_ts: i64,
    ) -> Result<
        (
            Vec<PersistedInFlightTurn>,
            HashMap<String, DispatchKeyRecord>,
        ),
        ErrCode,
    > {
        let mut state = self.write_state()?;
        state.in_flight_turns.remove(turn_id);
        if let Some(rec) = state.dispatch_keys.get_mut(dispatch_key.trim())
            && rec.turn_id == turn_id
        {
            rec.delivery_status = DispatchDeliveryStatus::DeliveryFailed;
            rec.updated_at = now_ts;
        }
        Ok((
            state.in_flight_turns.values().cloned().collect(),
            state.dispatch_keys.clone(),
        ))
    }

    /// Freezes a `Reserved` or `Dispatched` dispatch key into `UnknownFrozen` when reconciliation
    /// cannot prove whether the turn executed or completed (absence in node running list without a
    /// completion receipt is NOT proof of non-execution). Keeps the turn record and key frozen
    /// until explicit human verification.
    pub fn freeze_unknown_dispatch(
        &self,
        dispatch_key: &str,
        turn_id: &str,
        now_ts: i64,
    ) -> Result<HashMap<String, DispatchKeyRecord>, ErrCode> {
        let mut state = self.write_state()?;
        if let Some(rec) = state.dispatch_keys.get_mut(dispatch_key.trim())
            && rec.turn_id == turn_id
            && matches!(
                rec.delivery_status,
                DispatchDeliveryStatus::Reserved | DispatchDeliveryStatus::Dispatched
            )
        {
            rec.delivery_status = DispatchDeliveryStatus::UnknownFrozen;
            rec.updated_at = now_ts;
        }
        Ok(state.dispatch_keys.clone())
    }

    /// Operator resolution of an uncertain (`Reserved` or `UnknownFrozen`) dispatch key after
    /// out-of-band human verification.
    pub fn resolve_frozen_dispatch(
        &self,
        dispatch_key: &str,
        resolution: SideEffectHumanResolution,
        now_ts: i64,
    ) -> Result<ResolvedDispatchSnapshot, ErrCode> {
        let mut state = self.write_state()?;
        let key = dispatch_key.trim();
        let turn_id = {
            let rec = state
                .dispatch_keys
                .get(key)
                .ok_or(ErrCode::InvalidPayload)?;
            if !matches!(
                rec.delivery_status,
                DispatchDeliveryStatus::Reserved | DispatchDeliveryStatus::UnknownFrozen
            ) {
                return Err(ErrCode::InvalidPayload);
            }
            rec.turn_id.clone()
        };
        let removed_in_flight = state.in_flight_turns.remove(&turn_id);
        let (node_id_opt, space_id_opt) = {
            let rec = state
                .dispatch_keys
                .get_mut(key)
                .ok_or(ErrCode::InternalError)?;
            if let Some(ref inf) = removed_in_flight {
                rec.node_id.get_or_insert_with(|| inf.node_id.clone());
                rec.space_id.get_or_insert_with(|| inf.space_id.clone());
            }
            rec.delivery_status = match resolution {
                SideEffectHumanResolution::ConfirmCommitted => DispatchDeliveryStatus::Completed,
                SideEffectHumanResolution::ConfirmNotAppliedAllowRetry => {
                    DispatchDeliveryStatus::DeliveryFailed
                }
            };
            rec.updated_at = now_ts;
            (rec.node_id.clone(), rec.space_id.clone())
        };
        if resolution == SideEffectHumanResolution::ConfirmCommitted
            && !state.turn_receipts.contains_key(&turn_id)
        {
            if state.turn_receipts.len() >= MAX_TURN_RECEIPTS
                && let Some(oldest_id) = state
                    .turn_receipts
                    .values()
                    .min_by_key(|r| r.committed_at)
                    .map(|r| r.turn_id.clone())
            {
                state.turn_receipts.remove(&oldest_id);
            }
            let receipt_node = node_id_opt.unwrap_or_default();
            let receipt_space = space_id_opt.unwrap_or_default();
            state.turn_receipts.insert(
                turn_id.clone(),
                TurnReceipt {
                    turn_id: turn_id.clone(),
                    node_id: receipt_node,
                    space_id: receipt_space,
                    status_code: 0,
                    output_hash: compute_stable_hash_hex(&format!(
                        "human_confirmed_committed:{turn_id}"
                    )),
                    usage: UsageStats::default(),
                    committed_at: now_ts,
                    duplicate_replay_count: 0,
                },
            );
        }
        let updated = state
            .dispatch_keys
            .get(key)
            .cloned()
            .ok_or(ErrCode::InternalError)?;
        Ok((
            updated,
            state.turn_receipts.values().cloned().collect(),
            state.in_flight_turns.values().cloned().collect(),
            state.dispatch_keys.clone(),
        ))
    }

    /// Promotes any `Reserved` or `UnknownFrozen` dispatch key associated with `turn_id` to
    /// `Dispatched` when reconciliation positively confirms the node is running `turn_id`.
    pub fn promote_reserved_dispatch_for_turn(
        &self,
        turn_id: &str,
        now_ts: i64,
    ) -> Result<Option<HashMap<String, DispatchKeyRecord>>, ErrCode> {
        let mut state = self.write_state()?;
        let mut changed = false;
        for rec in state.dispatch_keys.values_mut() {
            if rec.turn_id == turn_id
                && matches!(
                    rec.delivery_status,
                    DispatchDeliveryStatus::Reserved | DispatchDeliveryStatus::UnknownFrozen
                )
            {
                rec.delivery_status = DispatchDeliveryStatus::Dispatched;
                rec.updated_at = now_ts;
                changed = true;
            }
        }
        Ok(changed.then(|| state.dispatch_keys.clone()))
    }

    /// Atomically freezes any `Reserved` or `Dispatched` dispatch key bound to `turn_id` into
    /// `UnknownFrozen` when the turn is stopped/recovered without a business completion receipt.
    /// Stopping a process does not prove whether external business effects were committed, so
    /// the key stays blocked until explicit human verification (`resolve_frozen_dispatch`).
    /// Returns `(frozen_key_names, updated_dispatch_keys_map)` when at least one key was frozen.
    pub fn freeze_unconfirmed_dispatch_for_turn(
        &self,
        turn_id: &str,
        now_ts: i64,
    ) -> Result<Option<FrozenDispatchBatch>, ErrCode> {
        let mut state = self.write_state()?;
        let mut frozen_keys = Vec::new();
        for (key, rec) in &mut state.dispatch_keys {
            if rec.turn_id == turn_id
                && matches!(
                    rec.delivery_status,
                    DispatchDeliveryStatus::Reserved | DispatchDeliveryStatus::Dispatched
                )
            {
                rec.delivery_status = DispatchDeliveryStatus::UnknownFrozen;
                rec.updated_at = now_ts;
                frozen_keys.push(key.clone());
            }
        }
        frozen_keys.sort();
        Ok((!frozen_keys.is_empty()).then(|| (frozen_keys, state.dispatch_keys.clone())))
    }

    /// Removes a turn from the in-flight table (on cancel/recovery/completion).
    pub fn remove_in_flight(&self, turn_id: &str) -> Result<Vec<PersistedInFlightTurn>, ErrCode> {
        let mut state = self.write_state()?;
        state.in_flight_turns.remove(turn_id);
        Ok(state.in_flight_turns.values().cloned().collect())
    }

    /// Returns a persisted in-flight turn by `turn_id`.
    #[must_use]
    pub fn get_in_flight(&self, turn_id: &str) -> Option<PersistedInFlightTurn> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.in_flight_turns.get(turn_id).cloned())
    }

    /// Lists all persisted in-flight turns assigned to `node_id`.
    #[must_use]
    pub fn list_in_flight_for_node(&self, node_id: &str) -> Vec<PersistedInFlightTurn> {
        let mut list: Vec<PersistedInFlightTurn> = self
            .inner
            .read()
            .map(|g| {
                g.in_flight_turns
                    .values()
                    .filter(|t| t.node_id == node_id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        list.sort_by(|a, b| a.turn_id.cmp(&b.turn_id));
        list
    }

    /// Looks up a committed [`TurnReceipt`] for `turn_id` and increments `duplicate_replay_count`
    /// when a duplicate `TurnDone` replay is observed.
    pub fn record_duplicate_turn_receipt(
        &self,
        turn_id: &str,
    ) -> Result<Option<(TurnReceipt, Vec<TurnReceipt>)>, ErrCode> {
        let mut state = self.write_state()?;
        let Some(rec) = state.turn_receipts.get_mut(turn_id) else {
            return Ok(None);
        };
        rec.duplicate_replay_count = rec.duplicate_replay_count.saturating_add(1);
        let cloned = rec.clone();
        let all = state.turn_receipts.values().cloned().collect();
        Ok(Some((cloned, all)))
    }

    /// Returns a read-only snapshot of a committed [`TurnReceipt`] if present.
    #[must_use]
    pub fn get_turn_receipt(&self, turn_id: &str) -> Option<TurnReceipt> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.turn_receipts.get(turn_id).cloned())
    }

    /// Persists a committed [`TurnReceipt`] and removes `turn_id` from `in_flight_turns`,
    /// also advancing any matching dispatch key to `Completed`.
    pub fn commit_turn_receipt(
        &self,
        receipt: TurnReceipt,
    ) -> Result<ReliabilityTurnsSnapshot, ErrCode> {
        let mut state = self.write_state()?;
        state.in_flight_turns.remove(&receipt.turn_id);
        for rec in state.dispatch_keys.values_mut() {
            if rec.turn_id == receipt.turn_id {
                rec.delivery_status = DispatchDeliveryStatus::Completed;
                rec.updated_at = receipt.committed_at;
            }
        }
        if state.turn_receipts.len() >= MAX_TURN_RECEIPTS
            && !state.turn_receipts.contains_key(&receipt.turn_id)
            && let Some(oldest_id) = state
                .turn_receipts
                .values()
                .min_by_key(|r| r.committed_at)
                .map(|r| r.turn_id.clone())
        {
            state.turn_receipts.remove(&oldest_id);
        }
        state.turn_receipts.insert(receipt.turn_id.clone(), receipt);
        Ok((
            state.turn_receipts.values().cloned().collect(),
            state.in_flight_turns.values().cloned().collect(),
            state.dispatch_keys.clone(),
        ))
    }

    /// Atomically reserves a cross-node side-effect idempotency key before invoking the target.
    pub fn reserve_side_effect(
        &self,
        req: &SideEffectReserveRequest,
        now_ts: i64,
    ) -> Result<(SideEffectReserveOutcome, Vec<SideEffectRecord>), ErrCode> {
        let key = req.idempotency_key.trim();
        let op = req.operation.trim();
        let node_id = req.node_id.trim();
        if key.is_empty() || op.is_empty() || node_id.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let payload_canon =
            serde_json::to_string(&req.payload).map_err(|_| ErrCode::InvalidPayload)?;
        let scope_space = req.space_id.as_deref().map(str::trim).unwrap_or("");
        let payload_hash =
            compute_stable_hash_hex(&format!("{op}\n{scope_space}\n{payload_canon}"));

        let mut state = self.write_state()?;
        if let Some(existing) = state.side_effects.get_mut(key) {
            if existing.payload_hash != payload_hash {
                return Err(ErrCode::InvalidPayload);
            }
            existing.attempt_count = existing.attempt_count.saturating_add(1);
            existing.last_attempt_node_id = node_id.to_string();
            existing.updated_at = now_ts;
            let outcome = match existing.status {
                SideEffectStatus::Committed => SideEffectReserveOutcome::ReplayedCommitted {
                    record: existing.clone(),
                },
                SideEffectStatus::UnknownFrozen => {
                    SideEffectReserveOutcome::FrozenPendingHumanVerification {
                        record: existing.clone(),
                    }
                }
                SideEffectStatus::InFlight => SideEffectReserveOutcome::InFlightConflict {
                    record: existing.clone(),
                },
                SideEffectStatus::HumanConfirmedNotApplied => {
                    existing.status = SideEffectStatus::InFlight;
                    existing.turn_id = req.turn_id.clone();
                    existing.freeze_reason = None;
                    SideEffectReserveOutcome::ProceedExecute {
                        record: existing.clone(),
                    }
                }
            };
            let snapshot = state.side_effects.values().cloned().collect();
            return Ok((outcome, snapshot));
        }

        if state.side_effects.len() >= MAX_SIDE_EFFECT_RECORDS
            && let Some(oldest_key) = state
                .side_effects
                .values()
                .filter(|r| r.status == SideEffectStatus::Committed)
                .min_by_key(|r| r.updated_at)
                .map(|r| r.idempotency_key.clone())
        {
            state.side_effects.remove(&oldest_key);
        }

        let record = SideEffectRecord {
            idempotency_key: key.to_string(),
            operation: op.to_string(),
            payload_hash,
            safety: req.safety,
            status: SideEffectStatus::InFlight,
            first_node_id: node_id.to_string(),
            last_attempt_node_id: node_id.to_string(),
            turn_id: req.turn_id.clone(),
            space_id: req.space_id.clone(),
            business_executions: 0,
            attempt_count: 1,
            external_ref: None,
            result: None,
            freeze_reason: None,
            resolved_by: None,
            created_at: now_ts,
            updated_at: now_ts,
        };
        state.side_effects.insert(key.to_string(), record.clone());
        if let Some(ref tid) = req.turn_id
            && let Some(inf) = state.in_flight_turns.get_mut(tid)
            && inf.linked_side_effect_key.is_none()
        {
            inf.linked_side_effect_key = Some(key.to_string());
        }
        let snapshot = state.side_effects.values().cloned().collect();
        Ok((
            SideEffectReserveOutcome::ProceedExecute { record },
            snapshot,
        ))
    }

    /// Commits a reserved `InFlight` side effect after the business effect succeeded once.
    ///
    /// Duplicate identical commit acknowledgements on an already-`Committed` record are treated
    /// idempotently without incrementing `business_executions`; conflicting commit payloads or
    /// commits against non-`InFlight` states (`UnknownFrozen`, `HumanConfirmedNotApplied`) are
    /// rejected with `ErrCode::InvalidPayload`.
    pub fn commit_side_effect(
        &self,
        idempotency_key: &str,
        external_ref: Option<String>,
        result: Value,
        now_ts: i64,
    ) -> Result<(SideEffectRecord, Vec<SideEffectRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let rec = state
            .side_effects
            .get_mut(idempotency_key)
            .ok_or(ErrCode::InvalidPayload)?;
        match rec.status {
            SideEffectStatus::Committed => {
                if rec.external_ref == external_ref && rec.result.as_ref() == Some(&result) {
                    let cloned = rec.clone();
                    let snapshot = state.side_effects.values().cloned().collect();
                    Ok((cloned, snapshot))
                } else {
                    Err(ErrCode::InvalidPayload)
                }
            }
            SideEffectStatus::InFlight => {
                rec.status = SideEffectStatus::Committed;
                rec.business_executions = rec.business_executions.saturating_add(1);
                rec.external_ref = external_ref;
                rec.result = Some(result);
                rec.freeze_reason = None;
                rec.updated_at = now_ts;
                let cloned = rec.clone();
                let snapshot = state.side_effects.values().cloned().collect();
                Ok((cloned, snapshot))
            }
            SideEffectStatus::UnknownFrozen | SideEffectStatus::HumanConfirmedNotApplied => {
                Err(ErrCode::InvalidPayload)
            }
        }
    }

    /// Marks an `InFlight` side effect whose transport/confirmation failed with unknown outcome.
    pub fn mark_side_effect_unknown(
        &self,
        idempotency_key: &str,
        reason: &str,
        now_ts: i64,
    ) -> Result<(Option<SideEffectRecord>, Vec<SideEffectRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let Some(existing) = state.side_effects.get_mut(idempotency_key) else {
            return Err(ErrCode::InvalidPayload);
        };
        if existing.status == SideEffectStatus::Committed {
            let cloned = existing.clone();
            let snapshot = state.side_effects.values().cloned().collect();
            return Ok((Some(cloned), snapshot));
        }
        if existing.safety == RetrySafety::NonIdempotentUnknownFreeze {
            existing.status = SideEffectStatus::UnknownFrozen;
            existing.freeze_reason = Some(reason.trim().to_string());
            existing.updated_at = now_ts;
            let cloned = existing.clone();
            let snapshot = state.side_effects.values().cloned().collect();
            Ok((Some(cloned), snapshot))
        } else {
            state.side_effects.remove(idempotency_key);
            let snapshot = state.side_effects.values().cloned().collect();
            Ok((None, snapshot))
        }
    }

    /// Operator resolution of an `UnknownFrozen` side effect after out-of-band human verification.
    pub fn resolve_frozen_side_effect(
        &self,
        idempotency_key: &str,
        actor_id: &str,
        resolution: SideEffectHumanResolution,
        external_ref: Option<String>,
        result: Option<Value>,
        now_ts: i64,
    ) -> Result<(SideEffectRecord, Vec<SideEffectRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let rec = state
            .side_effects
            .get_mut(idempotency_key)
            .ok_or(ErrCode::InvalidPayload)?;
        if rec.status != SideEffectStatus::UnknownFrozen {
            return Err(ErrCode::InvalidPayload);
        }
        rec.resolved_by = Some(actor_id.to_string());
        rec.updated_at = now_ts;
        match resolution {
            SideEffectHumanResolution::ConfirmCommitted => {
                rec.status = SideEffectStatus::Committed;
                if rec.business_executions == 0 {
                    rec.business_executions = 1;
                }
                if external_ref.is_some() {
                    rec.external_ref = external_ref;
                }
                if result.is_some() {
                    rec.result = result;
                }
                rec.freeze_reason = None;
            }
            SideEffectHumanResolution::ConfirmNotAppliedAllowRetry => {
                rec.status = SideEffectStatus::HumanConfirmedNotApplied;
                rec.freeze_reason = None;
            }
        }
        let cloned = rec.clone();
        let snapshot = state.side_effects.values().cloned().collect();
        Ok((cloned, snapshot))
    }

    /// Reads a side-effect ledger entry by `idempotency_key`.
    #[must_use]
    pub fn get_side_effect(&self, idempotency_key: &str) -> Option<SideEffectRecord> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.side_effects.get(idempotency_key).cloned())
    }

    /// Lists all side-effect ledger entries (newest updated first).
    #[must_use]
    pub fn list_side_effects(&self) -> Vec<SideEffectRecord> {
        let mut items: Vec<SideEffectRecord> = self
            .inner
            .read()
            .map(|g| g.side_effects.values().cloned().collect())
            .unwrap_or_default();
        items.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        items
    }

    /// Checks whether a given `side_effect_key` is currently `UnknownFrozen`.
    #[must_use]
    pub fn is_side_effect_frozen(&self, idempotency_key: &str) -> bool {
        self.read_state()
            .ok()
            .and_then(|g| g.side_effects.get(idempotency_key).map(|r| r.status))
            .is_some_and(|st| st == SideEffectStatus::UnknownFrozen)
    }

    /// Checks whether ANY side-effect record associated with `turn_id` is currently `UnknownFrozen`.
    #[must_use]
    pub fn has_frozen_side_effect_for_turn(&self, turn_id: &str) -> bool {
        self.read_state().ok().is_some_and(|g| {
            g.side_effects.values().any(|r| {
                r.turn_id.as_deref() == Some(turn_id) && r.status == SideEffectStatus::UnknownFrozen
            })
        })
    }

    /// Checks whether ANY side-effect record associated with `turn_id` is either already
    /// `UnknownFrozen` or `InFlight` with `RetrySafety::NonIdempotentUnknownFreeze`.
    #[must_use]
    pub fn has_uncertain_side_effect_for_turn(&self, turn_id: &str) -> bool {
        self.read_state().ok().is_some_and(|g| {
            g.side_effects.values().any(|r| {
                r.turn_id.as_deref() == Some(turn_id)
                    && (r.status == SideEffectStatus::UnknownFrozen
                        || (r.status == SideEffectStatus::InFlight
                            && r.safety == RetrySafety::NonIdempotentUnknownFreeze))
            })
        })
    }

    /// Checks whether `turn_id` has a keyed dispatch record currently in `UnknownFrozen`.
    #[must_use]
    pub fn has_frozen_dispatch_for_turn(&self, turn_id: &str) -> bool {
        self.read_state().ok().is_some_and(|g| {
            g.dispatch_keys.values().any(|rec| {
                rec.turn_id == turn_id
                    && rec.delivery_status == DispatchDeliveryStatus::UnknownFrozen
            })
        })
    }

    /// Checks whether `turn_id` has a keyed dispatch whose execution/delivery outcome is not yet
    /// deterministically known (`Reserved`, `Dispatched`, or `UnknownFrozen`).
    #[must_use]
    pub fn has_uncertain_dispatch_for_turn(&self, turn_id: &str) -> bool {
        self.read_state().ok().is_some_and(|g| {
            let linked_key_uncertain = g
                .in_flight_turns
                .get(turn_id)
                .and_then(|t| t.dispatch_idempotency_key.as_deref())
                .and_then(|k| g.dispatch_keys.get(k.trim()))
                .is_some_and(|rec| {
                    matches!(
                        rec.delivery_status,
                        DispatchDeliveryStatus::Reserved
                            | DispatchDeliveryStatus::Dispatched
                            | DispatchDeliveryStatus::UnknownFrozen
                    )
                });
            linked_key_uncertain
                || g.dispatch_keys.values().any(|rec| {
                    rec.turn_id == turn_id
                        && matches!(
                            rec.delivery_status,
                            DispatchDeliveryStatus::Reserved
                                | DispatchDeliveryStatus::Dispatched
                                | DispatchDeliveryStatus::UnknownFrozen
                        )
                })
        })
    }

    /// Freezes any orphaned `InFlight` non-idempotent side-effect records associated with `turn_id`
    /// when reconciliation reports that the executor is no longer running `turn_id`.
    pub fn freeze_orphan_inflight_side_effects_for_turn(
        &self,
        turn_id: &str,
        reason: &str,
        now_ts: i64,
    ) -> Result<(Vec<SideEffectRecord>, Vec<SideEffectRecord>), ErrCode> {
        let mut state = self.write_state()?;
        let mut newly_frozen = Vec::new();
        for rec in state.side_effects.values_mut() {
            if rec.turn_id.as_deref() == Some(turn_id)
                && rec.status == SideEffectStatus::InFlight
                && rec.safety == RetrySafety::NonIdempotentUnknownFreeze
            {
                rec.status = SideEffectStatus::UnknownFrozen;
                rec.freeze_reason = Some(reason.trim().to_string());
                rec.updated_at = now_ts;
                newly_frozen.push(rec.clone());
            }
        }
        let snapshot = state.side_effects.values().cloned().collect();
        Ok((newly_frozen, snapshot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reliability_enums_serialize_as_pure_integers() -> Result<(), ErrCode> {
        assert_eq!(
            serde_json::to_string(&RetrySafety::NonIdempotentUnknownFreeze)
                .map_err(|_| ErrCode::InternalError)?,
            "1"
        );
        assert_eq!(
            serde_json::to_string(&SideEffectStatus::UnknownFrozen)
                .map_err(|_| ErrCode::InternalError)?,
            "2"
        );
        assert_eq!(
            serde_json::to_string(&SideEffectDispositionCode::ReplayedCommitted)
                .map_err(|_| ErrCode::InternalError)?,
            "1"
        );
        assert_eq!(
            serde_json::to_string(&SideEffectHumanResolution::ConfirmNotAppliedAllowRetry)
                .map_err(|_| ErrCode::InternalError)?,
            "2"
        );
        Ok(())
    }

    #[test]
    fn side_effect_commit_replays_once_across_retry_and_node_switch() -> Result<(), ErrCode> {
        let ledger = ReliabilityLedger::new();
        let req_node_a = SideEffectReserveRequest {
            idempotency_key: "publish:release-1.0".to_string(),
            operation: "publish_release".to_string(),
            node_id: "n_win".to_string(),
            turn_id: Some("t_1".to_string()),
            space_id: Some("sp_global".to_string()),
            payload: json!({ "artifact": "pkg-v1", "channel": "staging" }),
            safety: RetrySafety::NonIdempotentUnknownFreeze,
        };

        let (out1, _) = ledger.reserve_side_effect(&req_node_a, 1_000)?;
        assert!(matches!(
            out1,
            SideEffectReserveOutcome::ProceedExecute { .. }
        ));
        let (committed, _) = ledger.commit_side_effect(
            "publish:release-1.0",
            Some("ext_pub_001".to_string()),
            json!({ "published": true }),
            1_001,
        )?;
        assert_eq!(committed.business_executions, 1);

        let (out2, _) = ledger.reserve_side_effect(&req_node_a, 1_005)?;
        assert!(matches!(
            out2,
            SideEffectReserveOutcome::ReplayedCommitted { ref record }
                if record.business_executions == 1
                    && record.attempt_count == 2
                    && record.external_ref.as_deref() == Some("ext_pub_001")
        ));

        let mut req_node_b = req_node_a.clone();
        req_node_b.node_id = "n_mac".to_string();
        req_node_b.turn_id = Some("t_2".to_string());
        let (out3, _) = ledger.reserve_side_effect(&req_node_b, 1_010)?;
        assert!(matches!(
            out3,
            SideEffectReserveOutcome::ReplayedCommitted { ref record }
                if record.business_executions == 1
                    && record.attempt_count == 3
                    && record.first_node_id == "n_win"
                    && record.last_attempt_node_id == "n_mac"
        ));

        let mut bad_payload = req_node_b;
        bad_payload.payload = json!({ "artifact": "pkg-v2" });
        assert_eq!(
            ledger.reserve_side_effect(&bad_payload, 1_012),
            Err(ErrCode::InvalidPayload)
        );
        Ok(())
    }

    #[test]
    fn unknown_outcome_non_idempotent_effect_freezes_until_human_verification()
    -> Result<(), ErrCode> {
        let ledger = ReliabilityLedger::new();
        let req = SideEffectReserveRequest {
            idempotency_key: "msg:broadcast-42".to_string(),
            operation: "send_external_message".to_string(),
            node_id: "n_win".to_string(),
            turn_id: Some("t_9".to_string()),
            space_id: Some("sp_ops".to_string()),
            payload: json!({ "to": "ops-channel", "body": "deploy notice" }),
            safety: RetrySafety::NonIdempotentUnknownFreeze,
        };

        let (out1, _) = ledger.reserve_side_effect(&req, 2_000)?;
        assert!(matches!(
            out1,
            SideEffectReserveOutcome::ProceedExecute { .. }
        ));

        let (frozen, _) = ledger.mark_side_effect_unknown(
            "msg:broadcast-42",
            "upstream_timeout_outcome_unknown",
            2_010,
        )?;
        assert_eq!(
            frozen.map(|f| f.status),
            Some(SideEffectStatus::UnknownFrozen)
        );

        let (retry_same, _) = ledger.reserve_side_effect(&req, 2_015)?;
        assert!(matches!(
            retry_same,
            SideEffectReserveOutcome::FrozenPendingHumanVerification { .. }
        ));
        let mut req_other = req.clone();
        req_other.node_id = "n_mac".to_string();
        let (retry_other, _) = ledger.reserve_side_effect(&req_other, 2_020)?;
        assert!(matches!(
            retry_other,
            SideEffectReserveOutcome::FrozenPendingHumanVerification { .. }
        ));

        let (resolved, _) = ledger.resolve_frozen_side_effect(
            "msg:broadcast-42",
            "human_admin",
            SideEffectHumanResolution::ConfirmNotAppliedAllowRetry,
            None,
            None,
            2_030,
        )?;
        assert_eq!(resolved.status, SideEffectStatus::HumanConfirmedNotApplied);
        let (retry_after_human, _) = ledger.reserve_side_effect(&req_other, 2_031)?;
        assert!(matches!(
            retry_after_human,
            SideEffectReserveOutcome::ProceedExecute { .. }
        ));
        Ok(())
    }

    #[test]
    fn hydrate_freezes_orphan_non_idempotent_inflight_and_unknown_dispatch_resolution()
    -> Result<(), ErrCode> {
        let ledger = ReliabilityLedger::new();
        let req = SideEffectReserveRequest {
            idempotency_key: "orphan:publish-1".to_string(),
            operation: "publish".to_string(),
            node_id: "n_win".to_string(),
            turn_id: Some("t_55".to_string()),
            space_id: Some("sp_ops".to_string()),
            payload: json!({ "item": 1 }),
            safety: RetrySafety::NonIdempotentUnknownFreeze,
        };
        let (_, snapshot) = ledger.reserve_side_effect(&req, 100)?;
        let restarted = ReliabilityLedger::new();
        let hydrated = restarted.hydrate(Vec::new(), Vec::new(), HashMap::new(), snapshot);
        assert_eq!(hydrated.frozen_orphans.len(), 1);
        assert!(hydrated.side_effects_changed);
        assert!(restarted.has_frozen_side_effect_for_turn("t_55"));

        let (replay, _) = restarted.reserve_side_effect(&req, 86_500)?;
        assert!(matches!(
            replay,
            SideEffectReserveOutcome::FrozenPendingHumanVerification { .. }
        ));
        let (resolved, _) = restarted.resolve_frozen_side_effect(
            "orphan:publish-1",
            "admin_0",
            SideEffectHumanResolution::ConfirmCommitted,
            None,
            None,
            86_501,
        )?;
        assert_eq!(resolved.status, SideEffectStatus::Committed);
        assert_eq!(resolved.business_executions, 1);

        // Reserved dispatch frozen as UnknownFrozen must stay blocked until human resolution.
        let _ = restarted.record_in_flight_with_dispatch(
            PersistedInFlightTurn {
                turn_id: "t_56".to_string(),
                event_id: "ev_56".to_string(),
                space_id: "sp_ops".to_string(),
                node_id: "n_win".to_string(),
                from_id: "admin_0".to_string(),
                content: "send msg".to_string(),
                turn_token_budget: 0,
                created_at: 200,
                dispatch_idempotency_key: Some("disp-unknown-1".to_string()),
                linked_side_effect_key: None,
            },
            Some("digest_56".to_string()),
            DispatchDeliveryStatus::Reserved,
            200,
        )?;
        let keys = restarted.freeze_unknown_dispatch("disp-unknown-1", "t_56", 210)?;
        assert_eq!(
            keys.get("disp-unknown-1").map(|r| r.delivery_status),
            Some(DispatchDeliveryStatus::UnknownFrozen)
        );
        let (res_disp, _receipts, rem_inf, _) = restarted.resolve_frozen_dispatch(
            "disp-unknown-1",
            SideEffectHumanResolution::ConfirmNotAppliedAllowRetry,
            220,
        )?;
        assert_eq!(
            res_disp.delivery_status,
            DispatchDeliveryStatus::DeliveryFailed
        );
        assert!(rem_inf.is_empty());

        // Duplicate identical commit acknowledgement must NOT increment business_executions.
        let req_dup = SideEffectReserveRequest {
            idempotency_key: "dup-commit-key".to_string(),
            operation: "simulated_publish".to_string(),
            node_id: "n_win".to_string(),
            turn_id: None,
            space_id: Some("sp_ops".to_string()),
            payload: serde_json::json!({ "item": 42 }),
            safety: RetrySafety::NonIdempotentUnknownFreeze,
        };
        assert!(matches!(
            restarted.reserve_side_effect(&req_dup, 300)?.0,
            SideEffectReserveOutcome::ProceedExecute { .. }
        ));
        let ack = serde_json::json!({ "published": 42 });
        let (c1, _) = restarted.commit_side_effect(
            "dup-commit-key",
            Some("ext_42".to_string()),
            ack.clone(),
            301,
        )?;
        assert_eq!(c1.business_executions, 1);
        let (c2, _) =
            restarted.commit_side_effect("dup-commit-key", Some("ext_42".to_string()), ack, 302)?;
        assert_eq!(c2.business_executions, 1);
        assert_eq!(
            restarted.commit_side_effect(
                "dup-commit-key",
                Some("ext_42".to_string()),
                serde_json::json!({ "published": 999 }),
                303,
            ),
            Err(ErrCode::InvalidPayload)
        );
        Ok(())
    }
}
