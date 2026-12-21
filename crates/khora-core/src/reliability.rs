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
    /// Idempotent dispatch key -> `turn_id` mapping.
    dispatch_keys: HashMap<String, String>,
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
    pub fn hydrate(
        &self,
        receipts: Vec<TurnReceipt>,
        in_flight: Vec<PersistedInFlightTurn>,
        dispatch_keys: HashMap<String, String>,
        side_effects: Vec<SideEffectRecord>,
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
            state.side_effects = side_effects
                .into_iter()
                .map(|s| (s.idempotency_key.clone(), s))
                .collect();
        }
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
        for tid in state.dispatch_keys.values() {
            if let Some(n) = parse_turn_seq_from_id(tid) {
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
    pub fn snapshot_turns_and_receipts(
        &self,
    ) -> (
        Vec<TurnReceipt>,
        Vec<PersistedInFlightTurn>,
        HashMap<String, String>,
    ) {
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
        dispatch_keys: HashMap<String, String>,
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

    /// Looks up whether `dispatch_key` already mapped to an existing `turn_id`.
    #[must_use]
    pub fn lookup_dispatch_key(&self, dispatch_key: &str) -> Option<String> {
        self.inner
            .read()
            .ok()
            .and_then(|g| g.dispatch_keys.get(dispatch_key).cloned())
    }

    /// Looks up `(turn_id, node_id, space_id)` for an already-recorded `dispatch_key`.
    #[must_use]
    pub fn lookup_dispatch_metadata(
        &self,
        dispatch_key: &str,
    ) -> Option<(String, Option<String>, Option<String>)> {
        let state = self.read_state().ok()?;
        let tid = state.dispatch_keys.get(dispatch_key)?.clone();
        if let Some(inf) = state.in_flight_turns.get(&tid) {
            return Some((tid, Some(inf.node_id.clone()), Some(inf.space_id.clone())));
        }
        if let Some(rec) = state.turn_receipts.get(&tid) {
            return Some((tid, Some(rec.node_id.clone()), Some(rec.space_id.clone())));
        }
        Some((tid, None, None))
    }

    /// Records a newly dispatched turn in the in-flight table (and optional idempotency key).
    pub fn record_in_flight(
        &self,
        turn: PersistedInFlightTurn,
    ) -> Result<(Vec<PersistedInFlightTurn>, HashMap<String, String>), ErrCode> {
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
                state
                    .dispatch_keys
                    .insert(trimmed.to_string(), turn.turn_id.clone());
            }
        }
        state.in_flight_turns.insert(turn.turn_id.clone(), turn);
        Ok((
            state.in_flight_turns.values().cloned().collect(),
            state.dispatch_keys.clone(),
        ))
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

    /// Persists a committed [`TurnReceipt`] and removes `turn_id` from `in_flight_turns`.
    pub fn commit_turn_receipt(
        &self,
        receipt: TurnReceipt,
    ) -> Result<(Vec<TurnReceipt>, Vec<PersistedInFlightTurn>), ErrCode> {
        let mut state = self.write_state()?;
        state.in_flight_turns.remove(&receipt.turn_id);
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
        let payload_hash = compute_stable_hash_hex(&format!("{op}\n{payload_canon}"));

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
        let snapshot = state.side_effects.values().cloned().collect();
        Ok((
            SideEffectReserveOutcome::ProceedExecute { record },
            snapshot,
        ))
    }

    /// Commits a reserved `InFlight` side effect after the business effect succeeded once.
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
}
