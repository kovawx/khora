//! Thread-safe in-memory node registry: node profiles, `meta_version` sync,
//! lifecycle transition guards, and `reason_code=201` stop-loss + pending turn suspension.

use std::collections::{BTreeMap, HashMap};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use khora_proto::{
    CorePayload, EmpiricalStats, ErrCode, FeatureFlags, HeartbeatPayload, LifecycleState,
    MetaSyncPayload, MetricDeltaPayload, MetricRule, NodeContract, NodeKind, NodeMeta,
    NodeMetaPatchPayload, PhaseCode, ProvisionNodeRequest, ReasonCode, RegisterPayload,
    RuntimeControl, StateChangePayload, ToolStub, TurnInputRef, TurnPhaseTrace, UsageStats,
    WelcomePayload,
};

use crate::can_transition;

const HINT_CODE_ALLOWED: u16 = 1;
const HINT_CODE_APPROVAL_REQUIRED: u16 = 2;
/// Maximum total UTF-8 bytes retained across all coalesced `phase_traces` for a single turn.
const MAX_TURN_PHASE_TRACE_BYTES: usize = 4_096;
/// Per-phase byte budgets so verbose local code/shell logs never bloat persisted turn records.
const MAX_REASONING_PHASE_TRACE_BYTES: usize = 2_048;
const MAX_TOOL_EXEC_PHASE_TRACE_BYTES: usize = 512;
const MAX_VERIFICATION_PHASE_TRACE_BYTES: usize = 1_024;
const MAX_SINGLE_TOOL_EXEC_LINE_BYTES: usize = 160;

fn phase_byte_cap(phase_code: PhaseCode) -> usize {
    match phase_code {
        PhaseCode::Reasoning => MAX_REASONING_PHASE_TRACE_BYTES,
        PhaseCode::ToolExec => MAX_TOOL_EXEC_PHASE_TRACE_BYTES,
        PhaseCode::Verification => MAX_VERIFICATION_PHASE_TRACE_BYTES,
        PhaseCode::OutputDelta => 0,
    }
}

/// Compacts verbose shell/code-editing `ToolExec` deltas into a concise single-line activity label
/// while preserving short structured tool traces verbatim.
#[must_use]
pub fn compact_tool_exec_delta(delta: &str) -> String {
    let trimmed = delta.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    let is_shell_wrapper = lower.starts_with("/bin/zsh -lc")
        || lower.starts_with("/bin/bash -lc")
        || lower.starts_with("/bin/sh -c")
        || lower.starts_with("powershell ")
        || lower.starts_with("pwsh ")
        || lower.starts_with("cmd /c");
    if !trimmed.contains('\n') && trimmed.len() <= MAX_SINGLE_TOOL_EXEC_LINE_BYTES && !is_shell_wrapper
    {
        return delta.to_string();
    }

    let first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(trimmed);
    let mut cleaned = first_line;
    for prefix in [
        "/bin/zsh -lc ",
        "/bin/bash -lc ",
        "/bin/sh -c ",
        "powershell -Command ",
        "powershell -NoProfile -Command ",
        "cmd /c ",
    ] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            cleaned = rest.trim().trim_matches('"').trim_matches('\'').trim();
            break;
        }
    }
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "tool_exec".to_string();
    }
    let max_bytes = 112usize;
    if collapsed.len() <= max_bytes {
        collapsed
    } else {
        let head = truncate_utf8_bytes(&collapsed, max_bytes);
        format!("{head}...")
    }
}

/// Enforces per-phase and total byte caps on `TurnPhaseTrace` slices before persisting `TurnDone`.
#[must_use]
pub fn compact_turn_phases(phases: Vec<TurnPhaseTrace>) -> Vec<TurnPhaseTrace> {
    let mut out: Vec<TurnPhaseTrace> = Vec::new();
    let mut total_bytes: usize = 0;
    let mut used_reasoning: usize = 0;
    let mut used_tool: usize = 0;
    let mut used_verify: usize = 0;

    for trace in phases {
        if trace.phase_code == PhaseCode::OutputDelta || trace.content.trim().is_empty() {
            continue;
        }
        let total_rem = MAX_TURN_PHASE_TRACE_BYTES.saturating_sub(total_bytes);
        if total_rem == 0 {
            break;
        }
        let phase_used = match trace.phase_code {
            PhaseCode::Reasoning => &mut used_reasoning,
            PhaseCode::ToolExec => &mut used_tool,
            PhaseCode::Verification => &mut used_verify,
            PhaseCode::OutputDelta => continue,
        };
        let phase_rem = phase_byte_cap(trace.phase_code).saturating_sub(*phase_used);
        let budget = total_rem.min(phase_rem);
        if budget == 0 {
            continue;
        }

        let normalized = if trace.phase_code == PhaseCode::ToolExec {
            compact_multiline_tool_exec(&trace.content, budget)
        } else {
            truncate_utf8_bytes(&trace.content, budget).to_string()
        };
        if normalized.is_empty() {
            continue;
        }
        *phase_used = phase_used.saturating_add(normalized.len());
        total_bytes = total_bytes.saturating_add(normalized.len());
        if let Some(last) = out.last_mut()
            && last.phase_code == trace.phase_code
        {
            if trace.phase_code == PhaseCode::ToolExec
                && !last.content.is_empty()
                && !last.content.ends_with('\n')
            {
                last.content.push('\n');
            }
            last.content.push_str(&normalized);
        } else {
            out.push(TurnPhaseTrace {
                phase_code: trace.phase_code,
                content: normalized,
            });
        }
    }
    out
}

fn compact_multiline_tool_exec(raw: &str, budget: usize) -> String {
    if !raw.contains('\n') && raw.len() <= budget && raw.len() <= MAX_SINGLE_TOOL_EXEC_LINE_BYTES {
        let single = compact_tool_exec_delta(raw);
        return truncate_utf8_bytes(&single, budget).to_string();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut total_calls: usize = 0;
    let mut last_label: Option<String> = None;
    for raw_line in raw.lines() {
        let compact = compact_tool_exec_delta(raw_line);
        if compact.is_empty() {
            continue;
        }
        total_calls += 1;
        if last_label.as_deref() == Some(compact.as_str()) {
            continue;
        }
        last_label = Some(compact.clone());
        lines.push(compact);
        if lines.len() >= 6 {
            break;
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut joined = lines.join("\n");
    if total_calls > lines.len() {
        let extra = format!("\n(+{} tool events compacted)", total_calls - lines.len());
        if joined.len() + extra.len() <= budget {
            joined.push_str(&extra);
        }
    }
    truncate_utf8_bytes(&joined, budget).to_string()
}
const MAX_CLI_EXTRA_ARGS: usize = 16;
const MAX_CLI_EXTRA_ARG_CHARS: usize = 256;
const MAX_METRIC_RULES: usize = 32;
const MAX_NODE_ID_LEN: usize = 128;
const MAX_CAPABILITY_NOTE_CHARS: usize = 2048;
const DEFAULT_PROVISION_EFFECTIVE_CTX_TOKENS: u32 = 128_000;
const DEFAULT_PROVISION_IDLE_SLEEP_SEC: u32 = 900;
const DEFAULT_PROVISION_TOKEN_BUDGET_DAILY: u64 = 200_000;

/// In-flight turn currently assigned to a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTurn {
    pub turn_id: String,
    pub event_id: String,
    pub space_id: String,
    pub assigned_node_id: String,
    pub input: TurnInputRef,
    pub turn_token_budget: u64,
    pub created_at: i64,
    pub phase_traces: Vec<TurnPhaseTrace>,
    pub runtime_control: Option<RuntimeControl>,
}

/// Turn safely suspended (and optionally handed off) after node stop-loss or disconnect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuspendedTurn {
    pub turn: PendingTurn,
    pub source_node_id: String,
    pub reason_code: ReasonCode,
    pub handoff_node_id: Option<String>,
    pub suspended_at: i64,
}

/// Full runtime record tracked per registered node.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeRecord {
    pub meta: NodeMeta,
    pub node_kind: NodeKind,
    pub local_tools: Vec<String>,
    pub quota_ratio: f32,
    pub load_ratio: f32,
    pub schedulable: bool,
    pub last_heartbeat_ts: i64,
    pub last_activity_ts: i64,
    pub active_turns: Vec<PendingTurn>,
}

/// Result of handling `op=101` (`NodeRegister`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisterOutcome {
    pub welcome: WelcomePayload,
    pub state_change: Option<StateChangePayload>,
}

/// Result of applying a lifecycle transition (`op=104` or hub stop-loss).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransitionOutcome {
    pub broadcast: StateChangePayload,
    pub suspended_turns: Vec<SuspendedTurn>,
}

/// Result of handling `op=103` (`NodeHeartbeat`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartbeatOutcome {
    pub state_change: Option<StateChangePayload>,
    pub suspended_turns: Vec<SuspendedTurn>,
}

#[derive(Debug, Default)]
struct RegistryState {
    nodes: HashMap<String, NodeRecord>,
    suspended_turns: Vec<SuspendedTurn>,
}

/// Thread-safe in-memory registry for node profiles, scheduling pool, and lifecycle state.
#[derive(Debug, Default)]
pub struct NodeRegistry {
    inner: RwLock<RegistryState>,
}

impl NodeRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn read_state(&self) -> Result<RwLockReadGuard<'_, RegistryState>, ErrCode> {
        self.inner.read().map_err(|_| ErrCode::InternalError)
    }

    fn write_state(&self) -> Result<RwLockWriteGuard<'_, RegistryState>, ErrCode> {
        self.inner.write().map_err(|_| ErrCode::InternalError)
    }

    /// Pre-loads or updates a node profile (`NodeMeta`) before or after connection.
    pub fn upsert_profile(&self, mut meta: NodeMeta) -> Result<(), ErrCode> {
        meta.capability_note = sanitize_capability_note(meta.capability_note);
        let mut state = self.write_state()?;
        let schedulable = is_state_schedulable(meta.lifecycle_state, meta.reason_code, 1.0);
        if let Some(existing) = state.nodes.get_mut(&meta.node_id) {
            existing.meta = meta;
            existing.schedulable = is_state_schedulable(
                existing.meta.lifecycle_state,
                existing.meta.reason_code,
                existing.quota_ratio,
            );
        } else {
            let node_id = meta.node_id.clone();
            state.nodes.insert(
                node_id,
                NodeRecord {
                    meta,
                    node_kind: NodeKind::ApiShell,
                    local_tools: Vec::new(),
                    quota_ratio: 1.0,
                    load_ratio: 0.0,
                    schedulable,
                    last_heartbeat_ts: 0,
                    last_activity_ts: 0,
                    active_turns: Vec::new(),
                },
            );
        }
        Ok(())
    }

    /// Pre-provisions a new node in `LifecycleState::Offline (1)` (non-schedulable until `op=101`)
    /// or updates an existing non-offboarded node profile, bumping `meta_version` and returning an
    /// optional `op=105` sync payload when updating an existing node.
    pub fn provision_node(
        &self,
        req: &ProvisionNodeRequest,
        now_ts: i64,
    ) -> Result<(NodeMeta, Option<MetaSyncPayload>), ErrCode> {
        let node_id = validate_provision_node_id(&req.node_id)?;
        let mut state = self.write_state()?;

        if let Some(record) = state.nodes.get_mut(node_id) {
            if record.meta.lifecycle_state == LifecycleState::Offboarded {
                return Err(ErrCode::NodeNotFound);
            }
            let essence = req.essence.trim();
            if !essence.is_empty() {
                record.meta.core_payload.essence = essence.to_string();
            }
            if let Some(flags) = req.feature_flags {
                record.meta.feature_flags = flags;
            }
            if !req.allowed_tools.is_empty() {
                record.meta.contract.allowed_tools = sanitize_tool_list(&req.allowed_tools);
            }
            if !req.approval_required_tools.is_empty() {
                record.meta.contract.approval_required_tools =
                    sanitize_tool_list(&req.approval_required_tools);
            }
            if let Some(rc) = req.runtime_control.clone() {
                record.meta.runtime_control = Some(sanitize_runtime_control(rc));
            }
            if let Some(note) = req.capability_note.clone() {
                record.meta.capability_note = sanitize_capability_note(Some(note));
            }
            record.meta.meta_version = record.meta.meta_version.saturating_add(1);

            let sync = MetaSyncPayload {
                node_id: record.meta.node_id.clone(),
                meta_version: record.meta.meta_version,
                feature_flags: record.meta.feature_flags,
                core_payload: Some(record.meta.core_payload.clone()),
                tool_stubs: build_tool_stubs(&record.meta.contract),
                security_policy: None,
                runtime_control: record.meta.runtime_control.clone(),
                capability_note: record.meta.capability_note.clone(),
            };
            return Ok((record.meta.clone(), Some(sync)));
        }

        let default_flags = FeatureFlags::METRIC_INJECTION
            | FeatureFlags::RELATION_IMPRESSION
            | FeatureFlags::AUTO_SLEEP
            | FeatureFlags::SLEEP_CONSOLIDATION;
        let meta = NodeMeta {
            node_id: node_id.to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Offline,
            reason_code: ReasonCode::Normal,
            feature_flags: req.feature_flags.unwrap_or(default_flags),
            contract: NodeContract {
                cap_codes: Vec::new(),
                effective_ctx_tokens: DEFAULT_PROVISION_EFFECTIVE_CTX_TOKENS,
                protocol_caps: 0,
                allowed_tools: sanitize_tool_list(&req.allowed_tools),
                approval_required_tools: sanitize_tool_list(&req.approval_required_tools),
                idle_sleep_sec: DEFAULT_PROVISION_IDLE_SLEEP_SEC,
                token_budget_daily: DEFAULT_PROVISION_TOKEN_BUDGET_DAILY,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload {
                essence: req.essence.trim().to_string(),
                samples: Vec::new(),
            },
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: req.runtime_control.clone().map(sanitize_runtime_control),
            capability_note: sanitize_capability_note(req.capability_note.clone()),
        };

        state.nodes.insert(
            node_id.to_string(),
            NodeRecord {
                meta: meta.clone(),
                node_kind: req.node_kind,
                local_tools: Vec::new(),
                quota_ratio: 1.0,
                load_ratio: 0.0,
                schedulable: false,
                last_heartbeat_ts: 0,
                last_activity_ts: now_ts,
                active_turns: Vec::new(),
            },
        );
        Ok((meta, None))
    }

    /// Updates a node's `NodeMeta` in-place and increments `meta_version`.
    pub fn bump_meta_version(
        &self,
        node_id: &str,
        updater: impl FnOnce(&mut NodeMeta),
    ) -> Result<u64, ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        updater(&mut record.meta);
        record.meta.meta_version = record.meta.meta_version.saturating_add(1);
        Ok(record.meta.meta_version)
    }

    /// Handles `op=101` handshake and returns `op=102` identity card with delta-only `core_payload`.
    pub fn register_node(
        &self,
        req: RegisterPayload,
        now_ts: i64,
        heartbeat_interval_sec: u32,
    ) -> Result<RegisterOutcome, ErrCode> {
        if req.node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut state = self.write_state()?;

        let entry = state
            .nodes
            .entry(req.node_id.clone())
            .or_insert_with(|| NodeRecord {
                meta: default_node_meta(&req.node_id),
                node_kind: req.node_kind,
                local_tools: Vec::new(),
                quota_ratio: req.quota_ratio,
                load_ratio: req.load_ratio,
                schedulable: false,
                last_heartbeat_ts: now_ts,
                last_activity_ts: now_ts,
                active_turns: Vec::new(),
            });

        if entry.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        let prev_state = entry.meta.lifecycle_state;
        let (target_state, reason_code) = if req.quota_ratio <= 0.0 {
            (LifecycleState::Blocked, ReasonCode::QuotaExhausted)
        } else {
            (LifecycleState::Idle, ReasonCode::Normal)
        };

        if !can_transition(prev_state, target_state) {
            if matches!(
                prev_state,
                LifecycleState::Unregistered | LifecycleState::Offline
            ) && target_state == LifecycleState::Blocked
            {
                // Newly registering or pre-provisioned node with zero quota transitions straight into non-schedulable Blocked.
            } else {
                return Err(ErrCode::InvalidPayload);
            }
        }

        entry.node_kind = req.node_kind;
        entry.local_tools = req.local_tools;
        entry.quota_ratio = req.quota_ratio;
        entry.load_ratio = req.load_ratio;
        entry.last_heartbeat_ts = now_ts;
        entry.last_activity_ts = now_ts;
        entry.meta.lifecycle_state = target_state;
        entry.meta.reason_code = reason_code;
        entry.schedulable = is_state_schedulable(target_state, reason_code, entry.quota_ratio);

        let needs_full_payload =
            req.cached_meta_version == 0 || req.cached_meta_version != entry.meta.meta_version;
        let core_payload = if needs_full_payload {
            Some(entry.meta.core_payload.clone())
        } else {
            None
        };

        let welcome = WelcomePayload {
            node_id: entry.meta.node_id.clone(),
            lifecycle_state: entry.meta.lifecycle_state,
            meta_version: entry.meta.meta_version,
            feature_flags: entry.meta.feature_flags,
            core_payload,
            tool_stubs: build_tool_stubs(&entry.meta.contract),
            heartbeat_interval_sec,
            security_policy: None,
            runtime_control: entry.meta.runtime_control.clone(),
            capability_note: entry.meta.capability_note.clone(),
        };

        let state_change = if prev_state != target_state {
            Some(StateChangePayload {
                node_id: entry.meta.node_id.clone(),
                space_id: None,
                prev_state,
                next_state: target_state,
                reason_code,
                turn_id: None,
            })
        } else {
            None
        };

        Ok(RegisterOutcome {
            welcome,
            state_change,
        })
    }

    /// Handles `op=103` heartbeat, updating telemetry and enforcing zero-quota stop-loss.
    pub fn record_heartbeat(
        &self,
        hb: HeartbeatPayload,
        now_ts: i64,
    ) -> Result<HeartbeatOutcome, ErrCode> {
        let mut state = self.write_state()?;
        let (prev_state, triggered_quota_stop_loss, drained_turns) = {
            let record = state
                .nodes
                .get_mut(&hb.node_id)
                .ok_or(ErrCode::NodeNotFound)?;
            if record.meta.lifecycle_state == LifecycleState::Offboarded {
                return Err(ErrCode::NodeNotFound);
            }

            record.quota_ratio = hb.quota_ratio;
            record.load_ratio = hb.load_ratio;
            record.last_heartbeat_ts = now_ts;

            let prev = record.meta.lifecycle_state;
            if hb.quota_ratio <= 0.0 && record.schedulable {
                record.meta.lifecycle_state = LifecycleState::Blocked;
                record.meta.reason_code = ReasonCode::QuotaExhausted;
                record.schedulable = false;
                let drained = drain_active_turns(record, ReasonCode::QuotaExhausted, now_ts);
                (prev, true, drained)
            } else {
                (prev, false, Vec::new())
            }
        };

        if triggered_quota_stop_loss {
            state.suspended_turns.extend(drained_turns.clone());
            let state_change = StateChangePayload {
                node_id: hb.node_id,
                space_id: None,
                prev_state,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: None,
            };
            return Ok(HeartbeatOutcome {
                state_change: Some(state_change),
                suspended_turns: drained_turns,
            });
        }

        Ok(HeartbeatOutcome {
            state_change: None,
            suspended_turns: Vec::new(),
        })
    }

    /// Applies an authoritative lifecycle transition (`op=104`).
    ///
    /// When `reason_code == ReasonCode::QuotaExhausted (201)`, the node is immediately removed
    /// from the scheduling pool (`schedulable = false`), coerced out of schedulable states into
    /// `Blocked`, and all active pending turns are safely suspended for handoff.
    pub fn transition_state(
        &self,
        change: StateChangePayload,
        now_ts: i64,
    ) -> Result<TransitionOutcome, ErrCode> {
        self.transition_state_inner(
            change.node_id,
            change.space_id,
            Some(change.prev_state),
            change.next_state,
            change.reason_code,
            change.turn_id,
            now_ts,
        )
    }

    /// Applies an authoritative lifecycle transition from the node's current state (used by MCP `khora_node_state`).
    pub fn transition_state_current(
        &self,
        node_id: &str,
        next_state: LifecycleState,
        reason_code: ReasonCode,
        space_id: Option<String>,
        turn_id: Option<String>,
        now_ts: i64,
    ) -> Result<TransitionOutcome, ErrCode> {
        self.transition_state_inner(
            node_id.to_string(),
            space_id,
            None,
            next_state,
            reason_code,
            turn_id,
            now_ts,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn transition_state_inner(
        &self,
        node_id: String,
        space_id: Option<String>,
        expected_prev: Option<LifecycleState>,
        next_state: LifecycleState,
        reason_code: ReasonCode,
        turn_id: Option<String>,
        now_ts: i64,
    ) -> Result<TransitionOutcome, ErrCode> {
        let mut state = self.write_state()?;
        let (broadcast, drained_turns) = {
            let record = state.nodes.get_mut(&node_id).ok_or(ErrCode::NodeNotFound)?;

            let current = record.meta.lifecycle_state;
            if current == LifecycleState::Offboarded {
                return Err(ErrCode::NodeNotFound);
            }
            if let Some(prev) = expected_prev
                && prev != current
            {
                // Tolerate benign server-side wake/recover drift: when the hub already recovered
                // a Blocked/Sleeping node back to Idle and dispatched a new turn, the adapter's
                // local cached prev_state may still be Blocked/Sleeping until Busy begins.
                let benign_recovery_drift = current == LifecycleState::Idle
                    && next_state == LifecycleState::Busy
                    && matches!(prev, LifecycleState::Blocked | LifecycleState::Sleeping);
                if !benign_recovery_drift {
                    return Err(ErrCode::InvalidPayload);
                }
            }

            let effective_next = if reason_code == ReasonCode::QuotaExhausted
                && matches!(next_state, LifecycleState::Idle | LifecycleState::Busy)
            {
                LifecycleState::Blocked
            } else {
                next_state
            };

            if !can_transition(current, effective_next) {
                return Err(ErrCode::InvalidPayload);
            }

            record.meta.lifecycle_state = effective_next;
            record.meta.reason_code = reason_code;
            record.last_activity_ts = now_ts;

            let is_approval_pause = effective_next == LifecycleState::Blocked
                && reason_code == ReasonCode::ApprovalRequired;
            let stop_loss = reason_code == ReasonCode::QuotaExhausted
                || (!is_approval_pause
                    && matches!(
                        effective_next,
                        LifecycleState::Blocked
                            | LifecycleState::Offline
                            | LifecycleState::Sleeping
                            | LifecycleState::Offboarded
                    ));

            if reason_code == ReasonCode::QuotaExhausted {
                record.quota_ratio = 0.0;
                record.schedulable = false;
            } else {
                record.schedulable =
                    is_state_schedulable(effective_next, reason_code, record.quota_ratio);
            }

            let drained = if stop_loss {
                drain_active_turns(record, reason_code, now_ts)
            } else {
                Vec::new()
            };

            let broadcast = StateChangePayload {
                node_id,
                space_id,
                prev_state: current,
                next_state: effective_next,
                reason_code,
                turn_id,
            };

            (broadcast, drained)
        };

        if !drained_turns.is_empty() {
            state.suspended_turns.extend(drained_turns.clone());
        }

        Ok(TransitionOutcome {
            broadcast,
            suspended_turns: drained_turns,
        })
    }

    /// Marks a disconnected node `Offline` and safely suspends any in-flight turns.
    pub fn disconnect_node(
        &self,
        node_id: &str,
        reason_code: ReasonCode,
        now_ts: i64,
    ) -> Result<Option<TransitionOutcome>, ErrCode> {
        let mut state = self.write_state()?;
        let outcome = {
            let Some(record) = state.nodes.get_mut(node_id) else {
                return Ok(None);
            };
            let current = record.meta.lifecycle_state;
            if matches!(
                current,
                LifecycleState::Offline | LifecycleState::Offboarded
            ) {
                record.schedulable = false;
                return Ok(None);
            }
            record.meta.lifecycle_state = LifecycleState::Offline;
            record.meta.reason_code = reason_code;
            record.schedulable = false;
            record.last_activity_ts = now_ts;
            let drained = drain_active_turns(record, reason_code, now_ts);
            let broadcast = StateChangePayload {
                node_id: node_id.to_string(),
                space_id: None,
                prev_state: current,
                next_state: LifecycleState::Offline,
                reason_code,
                turn_id: None,
            };
            (broadcast, drained)
        };

        if !outcome.1.is_empty() {
            state.suspended_turns.extend(outcome.1.clone());
        }

        Ok(Some(TransitionOutcome {
            broadcast: outcome.0,
            suspended_turns: outcome.1,
        }))
    }

    /// Permanently transitions a node to terminal `LifecycleState::Offboarded` (`ReasonCode::OffboardCommand`),
    /// removes it from the scheduling pool, and suspends any active turns for handoff.
    pub fn offboard_node(&self, node_id: &str, now_ts: i64) -> Result<TransitionOutcome, ErrCode> {
        let mut state = self.write_state()?;
        let (broadcast, drained_turns) = {
            let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
            let current = record.meta.lifecycle_state;
            if current == LifecycleState::Offboarded {
                return Err(ErrCode::NodeNotFound);
            }
            if !can_transition(current, LifecycleState::Offboarded) {
                return Err(ErrCode::InvalidPayload);
            }
            record.meta.lifecycle_state = LifecycleState::Offboarded;
            record.meta.reason_code = ReasonCode::OffboardCommand;
            record.schedulable = false;
            let drained = drain_active_turns(record, ReasonCode::OffboardCommand, now_ts);
            let broadcast = StateChangePayload {
                node_id: node_id.to_string(),
                space_id: None,
                prev_state: current,
                next_state: LifecycleState::Offboarded,
                reason_code: ReasonCode::OffboardCommand,
                turn_id: None,
            };
            (broadcast, drained)
        };

        if !drained_turns.is_empty() {
            state.suspended_turns.extend(drained_turns.clone());
        }

        Ok(TransitionOutcome {
            broadcast,
            suspended_turns: drained_turns,
        })
    }

    /// Transitions any `Idle(2)`, `Busy(3)`, or `Blocked(4)` node whose heartbeat has timed out
    /// (`now_ts - last_heartbeat_ts > timeout_secs`) to `Offline(1)` (`ReasonCode::HeartbeatTimeout`),
    /// removes it from the scheduling pool, and suspends active turns for handoff.
    pub fn sweep_heartbeat_timeouts(
        &self,
        now_ts: i64,
        timeout_secs: u64,
    ) -> Result<Vec<TransitionOutcome>, ErrCode> {
        let mut state = self.write_state()?;
        let timeout_i64 = i64::try_from(timeout_secs).unwrap_or(i64::MAX);
        let mut timed_out_ids: Vec<String> = state
            .nodes
            .iter()
            .filter(|(_, rec)| {
                matches!(
                    rec.meta.lifecycle_state,
                    LifecycleState::Idle | LifecycleState::Busy | LifecycleState::Blocked
                ) && now_ts.saturating_sub(rec.last_heartbeat_ts) > timeout_i64
            })
            .map(|(id, _)| id.clone())
            .collect();
        timed_out_ids.sort();

        let mut outcomes = Vec::with_capacity(timed_out_ids.len());
        for node_id in timed_out_ids {
            let Some(record) = state.nodes.get_mut(&node_id) else {
                continue;
            };
            let prev_state = record.meta.lifecycle_state;
            record.meta.lifecycle_state = LifecycleState::Offline;
            record.meta.reason_code = ReasonCode::HeartbeatTimeout;
            record.schedulable = false;
            record.last_activity_ts = now_ts;
            let drained = drain_active_turns(record, ReasonCode::HeartbeatTimeout, now_ts);
            let broadcast = StateChangePayload {
                node_id,
                space_id: None,
                prev_state,
                next_state: LifecycleState::Offline,
                reason_code: ReasonCode::HeartbeatTimeout,
                turn_id: None,
            };
            if !drained.is_empty() {
                state.suspended_turns.extend(drained.clone());
            }
            outcomes.push(TransitionOutcome {
                broadcast,
                suspended_turns: drained,
            });
        }
        Ok(outcomes)
    }

    /// Transitions any `Idle(2)` node with `FeatureFlags::AUTO_SLEEP` and `idle_sleep_sec > 0`
    /// whose idle time reached `idle_sleep_sec` (`now_ts - last_activity_ts >= idle_sleep_sec`)
    /// to `Sleeping(5)` (`ReasonCode::IdleTimeout`).
    pub fn sweep_idle_sleep(&self, now_ts: i64) -> Result<Vec<StateChangePayload>, ErrCode> {
        let mut state = self.write_state()?;
        let mut sleep_ids: Vec<String> = state
            .nodes
            .iter()
            .filter(|(_, rec)| {
                rec.meta.lifecycle_state == LifecycleState::Idle
                    && rec.meta.feature_flags.contains(FeatureFlags::AUTO_SLEEP)
                    && rec.meta.contract.idle_sleep_sec > 0
                    && rec.active_turns.is_empty()
                    && now_ts.saturating_sub(rec.last_activity_ts)
                        >= i64::from(rec.meta.contract.idle_sleep_sec)
            })
            .map(|(id, _)| id.clone())
            .collect();
        sleep_ids.sort();

        let mut changes = Vec::with_capacity(sleep_ids.len());
        for node_id in sleep_ids {
            let Some(record) = state.nodes.get_mut(&node_id) else {
                continue;
            };
            record.meta.lifecycle_state = LifecycleState::Sleeping;
            record.meta.reason_code = ReasonCode::IdleTimeout;
            record.schedulable = false;
            record.last_activity_ts = now_ts;
            changes.push(StateChangePayload {
                node_id,
                space_id: None,
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Sleeping,
                reason_code: ReasonCode::IdleTimeout,
                turn_id: None,
            });
        }
        Ok(changes)
    }

    /// Checks whether a target node is immediately schedulable or can be event-woken from `Sleeping(5)`.
    ///
    /// Returns `(NodeMeta, needs_wake)`. `Offboarded` / unknown -> `NodeNotFound (3001)`;
    /// `Offline` / `Blocked` / zero-quota -> `NodeUnavailable (3002)`.
    pub fn check_dispatch_target(&self, node_id: &str) -> Result<(NodeMeta, bool), ErrCode> {
        let state = self.read_state()?;
        let record = state.nodes.get(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if record.meta.lifecycle_state == LifecycleState::Sleeping
            && record.quota_ratio > 0.0
            && record.meta.reason_code != ReasonCode::QuotaExhausted
        {
            return Ok((record.meta.clone(), true));
        }
        if !record.schedulable
            || record.meta.reason_code == ReasonCode::QuotaExhausted
            || !matches!(
                record.meta.lifecycle_state,
                LifecycleState::Idle | LifecycleState::Busy
            )
        {
            return Err(ErrCode::NodeUnavailable);
        }
        Ok((record.meta.clone(), false))
    }

    /// Wakes a `Sleeping(5)` node into `Idle(2)` (`ReasonCode::EventWake = 102`).
    pub fn wake_node(
        &self,
        node_id: &str,
        space_id: Option<String>,
        now_ts: i64,
    ) -> Result<(NodeMeta, StateChangePayload), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if record.meta.lifecycle_state != LifecycleState::Sleeping
            || record.quota_ratio <= 0.0
            || record.meta.reason_code == ReasonCode::QuotaExhausted
        {
            return Err(ErrCode::NodeUnavailable);
        }
        record.meta.lifecycle_state = LifecycleState::Idle;
        record.meta.reason_code = ReasonCode::EventWake;
        record.schedulable = true;
        record.last_activity_ts = now_ts;
        let broadcast = StateChangePayload {
            node_id: node_id.to_string(),
            space_id,
            prev_state: LifecycleState::Sleeping,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::EventWake,
            turn_id: None,
        };
        Ok((record.meta.clone(), broadcast))
    }

    /// Force-recovers a connected `Blocked (4)` (including `ReasonCode::QuotaExhausted (201)`)
    /// or `Sleeping (5)` node back to `Idle (2)` with `ReasonCode::Normal (0)` and full
    /// `quota_ratio = 1.0`, allowing operators to resume a topped-up agent without restarting its
    /// local bridge process.
    pub fn recover_node(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<(NodeMeta, StateChangePayload), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if matches!(
            record.meta.lifecycle_state,
            LifecycleState::Offline | LifecycleState::Unregistered
        ) {
            return Err(ErrCode::NodeUnavailable);
        }
        let prev_state = record.meta.lifecycle_state;
        record.quota_ratio = 1.0;
        record.meta.lifecycle_state = LifecycleState::Idle;
        record.meta.reason_code = ReasonCode::Normal;
        record.schedulable = true;
        record.last_activity_ts = now_ts;
        let broadcast = StateChangePayload {
            node_id: node_id.to_string(),
            space_id: None,
            prev_state,
            next_state: LifecycleState::Idle,
            reason_code: ReasonCode::Normal,
            turn_id: None,
        };
        Ok((record.meta.clone(), broadcast))
    }

    /// Updates `last_activity_ts` for an active node (e.g. when streaming chunks or tool calls arrive)
    /// so built-in turn-stall detection measures true silence rather than turn start time.
    pub fn touch_activity(&self, node_id: &str, now_ts: i64) -> Result<(), ErrCode> {
        let mut state = self.write_state()?;
        if let Some(record) = state.nodes.get_mut(node_id)
            && now_ts > record.last_activity_ts
        {
            record.last_activity_ts = now_ts;
        }
        Ok(())
    }

    /// Operator kill-switch for a stuck `Busy` node: drains its `active_turns` and returns it
    /// to `Idle (2)` (`ReasonCode::Normal`) so bound subtasks can be immediately re-dispatched or patched.
    pub fn force_cancel_turns(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<(Vec<PendingTurn>, Option<StateChangePayload>), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let cancelled = std::mem::take(&mut record.active_turns);
        let prev_state = record.meta.lifecycle_state;
        let broadcast = if prev_state == LifecycleState::Busy {
            record.meta.lifecycle_state = LifecycleState::Idle;
            record.meta.reason_code = ReasonCode::Normal;
            record.schedulable = true;
            record.last_activity_ts = now_ts;
            Some(StateChangePayload {
                node_id: node_id.to_string(),
                space_id: cancelled.first().map(|t| t.space_id.clone()),
                prev_state,
                next_state: LifecycleState::Idle,
                reason_code: ReasonCode::Normal,
                turn_id: cancelled.first().map(|t| t.turn_id.clone()),
            })
        } else {
            None
        };
        Ok((cancelled, broadcast))
    }

    /// Targeted single-turn recovery: removes ONLY `turn_id` from `node_id`'s `active_turns`
    /// without disturbing other active turns. Transitions `Busy -> Idle` only when no other
    /// active turns remain on the node.
    pub fn force_cancel_single_turn(
        &self,
        node_id: &str,
        turn_id: &str,
        now_ts: i64,
    ) -> Result<(PendingTurn, Option<StateChangePayload>), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let pos = record
            .active_turns
            .iter()
            .position(|t| t.turn_id == turn_id)
            .ok_or(ErrCode::InvalidPayload)?;
        let cancelled = record.active_turns.remove(pos);
        let prev_state = record.meta.lifecycle_state;
        let broadcast = if record.active_turns.is_empty() && prev_state == LifecycleState::Busy {
            record.meta.lifecycle_state = LifecycleState::Idle;
            record.meta.reason_code = ReasonCode::Normal;
            record.schedulable = true;
            record.last_activity_ts = now_ts;
            Some(StateChangePayload {
                node_id: node_id.to_string(),
                space_id: Some(cancelled.space_id.clone()),
                prev_state,
                next_state: LifecycleState::Idle,
                reason_code: ReasonCode::Normal,
                turn_id: Some(cancelled.turn_id.clone()),
            })
        } else {
            None
        };
        Ok((cancelled, broadcast))
    }

    /// Restores a previously persisted in-flight turn onto `node_id` (used after Hub restart
    /// reconciliation when a reconnecting node reports it is still executing `turn_id`).
    pub fn restore_in_flight_turn(
        &self,
        node_id: &str,
        turn: PendingTurn,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if record
            .active_turns
            .iter()
            .any(|t| t.turn_id == turn.turn_id)
        {
            if record.meta.lifecycle_state == LifecycleState::Idle {
                record.meta.lifecycle_state = LifecycleState::Busy;
                record.meta.reason_code = ReasonCode::Normal;
            }
            return Ok(false);
        }
        record.active_turns.push(turn);
        if record.meta.lifecycle_state == LifecycleState::Idle {
            record.meta.lifecycle_state = LifecycleState::Busy;
            record.meta.reason_code = ReasonCode::Normal;
        }
        record.last_activity_ts = record.last_activity_ts.max(now_ts);
        Ok(true)
    }

    /// Checks whether a specific node is currently eligible to receive dispatched turns.
    pub fn ensure_schedulable(&self, node_id: &str) -> Result<NodeMeta, ErrCode> {
        let state = self.read_state()?;
        let record = state.nodes.get(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if !record.schedulable
            || record.meta.reason_code == ReasonCode::QuotaExhausted
            || !matches!(
                record.meta.lifecycle_state,
                LifecycleState::Idle | LifecycleState::Busy
            )
        {
            return Err(ErrCode::NodeUnavailable);
        }
        Ok(record.meta.clone())
    }

    /// Returns `true` when `node_id` is online, schedulable, not quota-exhausted, and eligible
    /// to receive an autonomous Goal DAG turn (`Idle`, `Busy`, or wakeable `Sleeping` when
    /// `allow_wake_sleeping`). Concurrency is governed by the node/adapter itself rather than a
    /// Hub-enforced 1-turn serial gate; DAG dependencies and opaque `resource_locks` guard ordering.
    #[must_use]
    pub fn is_node_free_for_goal_turn(&self, node_id: &str, allow_wake_sleeping: bool) -> bool {
        let Ok(state) = self.read_state() else {
            return false;
        };
        let Some(record) = state.nodes.get(node_id) else {
            return false;
        };
        if record.meta.reason_code == ReasonCode::QuotaExhausted
            || record.meta.lifecycle_state == LifecycleState::Offboarded
        {
            return false;
        }
        match record.meta.lifecycle_state {
            LifecycleState::Idle | LifecycleState::Busy => record.schedulable,
            LifecycleState::Sleeping => allow_wake_sleeping && record.quota_ratio > 0.0,
            _ => false,
        }
    }

    /// Returns whether the node is in the scheduling pool.
    pub fn is_schedulable(&self, node_id: &str) -> Result<bool, ErrCode> {
        match self.ensure_schedulable(node_id) {
            Ok(_) => Ok(true),
            Err(ErrCode::NodeUnavailable) => Ok(false),
            Err(err) => Err(err),
        }
    }

    /// Selects the healthiest schedulable candidate from `candidates` (preferring `Idle`, then lowest load).
    pub fn select_schedulable_candidate(
        &self,
        candidates: &[String],
        exclude_node_id: Option<&str>,
    ) -> Result<Option<NodeMeta>, ErrCode> {
        self.select_schedulable_candidate_with_caps(candidates, exclude_node_id, &[])
    }

    /// Selects the healthiest schedulable candidate from `candidates` matching all `required_caps`.
    pub fn select_schedulable_candidate_with_caps(
        &self,
        candidates: &[String],
        exclude_node_id: Option<&str>,
        required_caps: &[u32],
    ) -> Result<Option<NodeMeta>, ErrCode> {
        let state = self.read_state()?;
        let best = candidates
            .iter()
            .filter(|id| exclude_node_id != Some(id.as_str()))
            .filter_map(|id| state.nodes.get(id))
            .filter(|rec| {
                rec.schedulable
                    && rec.meta.reason_code != ReasonCode::QuotaExhausted
                    && matches!(
                        rec.meta.lifecycle_state,
                        LifecycleState::Idle | LifecycleState::Busy
                    )
                    && required_caps
                        .iter()
                        .all(|cap| rec.meta.contract.cap_codes.contains(cap))
            })
            .min_by(|a, b| {
                let rank_a = u8::from(a.meta.lifecycle_state != LifecycleState::Idle);
                let rank_b = u8::from(b.meta.lifecycle_state != LifecycleState::Idle);
                rank_a
                    .cmp(&rank_b)
                    .then_with(|| a.load_ratio.total_cmp(&b.load_ratio))
                    .then_with(|| b.quota_ratio.total_cmp(&a.quota_ratio))
                    .then_with(|| a.meta.node_id.cmp(&b.meta.node_id))
            });

        Ok(best.map(|rec| rec.meta.clone()))
    }

    /// Selects any schedulable registered node (used for `GlobalPublic` spaces without explicit target).
    pub fn select_any_schedulable(
        &self,
        exclude_node_id: Option<&str>,
    ) -> Result<Option<NodeMeta>, ErrCode> {
        self.select_any_schedulable_with_caps(exclude_node_id, &[])
    }

    /// Selects any schedulable registered node matching all `required_caps`.
    pub fn select_any_schedulable_with_caps(
        &self,
        exclude_node_id: Option<&str>,
        required_caps: &[u32],
    ) -> Result<Option<NodeMeta>, ErrCode> {
        let state = self.read_state()?;
        let ids: Vec<String> = state.nodes.keys().cloned().collect();
        drop(state);
        self.select_schedulable_candidate_with_caps(&ids, exclude_node_id, required_caps)
    }

    /// Selects a wakeable `Sleeping(5)` candidate from `candidates`.
    pub fn select_wakeable_sleeping_candidate(
        &self,
        candidates: &[String],
        exclude_node_id: Option<&str>,
    ) -> Result<Option<NodeMeta>, ErrCode> {
        let state = self.read_state()?;
        let best = candidates
            .iter()
            .filter(|id| exclude_node_id != Some(id.as_str()))
            .filter_map(|id| state.nodes.get(id))
            .filter(|rec| {
                rec.meta.lifecycle_state == LifecycleState::Sleeping
                    && rec.quota_ratio > 0.0
                    && rec.meta.reason_code != ReasonCode::QuotaExhausted
            })
            .min_by(|a, b| {
                a.load_ratio
                    .total_cmp(&b.load_ratio)
                    .then_with(|| b.quota_ratio.total_cmp(&a.quota_ratio))
                    .then_with(|| a.meta.node_id.cmp(&b.meta.node_id))
            });

        Ok(best.map(|rec| rec.meta.clone()))
    }

    /// Selects any wakeable `Sleeping(5)` registered node.
    pub fn select_any_wakeable_sleeping(
        &self,
        exclude_node_id: Option<&str>,
    ) -> Result<Option<NodeMeta>, ErrCode> {
        let state = self.read_state()?;
        let ids: Vec<String> = state.nodes.keys().cloned().collect();
        drop(state);
        self.select_wakeable_sleeping_candidate(&ids, exclude_node_id)
    }

    /// Explicitly overrides whether `node_id` can accept newly scheduled turns (e.g. during
    /// graceful node drain before planned offline).
    pub fn set_node_schedulable(&self, node_id: &str, schedulable: bool) -> Result<bool, ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        let effective = schedulable
            && is_state_schedulable(
                record.meta.lifecycle_state,
                record.meta.reason_code,
                record.quota_ratio,
            );
        record.schedulable = effective;
        Ok(effective)
    }

    /// Records an active dispatched turn against the assigned node.
    pub fn assign_turn(&self, node_id: &str, turn: PendingTurn) -> Result<(), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if !record.schedulable {
            return Err(ErrCode::NodeUnavailable);
        }
        record.last_activity_ts = turn.created_at;
        record.active_turns.push(turn);
        Ok(())
    }

    /// Looks up an active turn currently assigned to `node_id`.
    pub fn get_active_turn(&self, node_id: &str, turn_id: &str) -> Result<PendingTurn, ErrCode> {
        let state = self.read_state()?;
        let record = state.nodes.get(node_id).ok_or(ErrCode::NodeNotFound)?;
        record
            .active_turns
            .iter()
            .find(|t| t.turn_id == turn_id)
            .cloned()
            .ok_or(ErrCode::InvalidPayload)
    }

    /// Verifies an active turn for `(node_id, turn_id)` and records non-`OutputDelta` phase deltas
    /// (coalescing consecutive same-phase chunks up to `MAX_TURN_PHASE_TRACE_BYTES`).
    pub fn record_turn_chunk_phase(
        &self,
        node_id: &str,
        turn_id: &str,
        phase_code: PhaseCode,
        delta: &str,
    ) -> Result<PendingTurn, ErrCode> {
        if phase_code == PhaseCode::OutputDelta || delta.is_empty() {
            return self.get_active_turn(node_id, turn_id);
        }

        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        let turn = record
            .active_turns
            .iter_mut()
            .find(|t| t.turn_id == turn_id)
            .ok_or(ErrCode::InvalidPayload)?;

        let used_bytes: usize = turn.phase_traces.iter().map(|p| p.content.len()).sum();
        let total_rem = MAX_TURN_PHASE_TRACE_BYTES.saturating_sub(used_bytes);
        let phase_used: usize = turn
            .phase_traces
            .iter()
            .filter(|p| p.phase_code == phase_code)
            .map(|p| p.content.len())
            .sum();
        let phase_rem = phase_byte_cap(phase_code).saturating_sub(phase_used);
        let remaining = total_rem.min(phase_rem);

        if remaining > 0 {
            let effective_owned;
            let effective = if phase_code == PhaseCode::ToolExec {
                effective_owned = compact_tool_exec_delta(delta);
                effective_owned.as_str()
            } else {
                delta
            };
            let slice = truncate_utf8_bytes(effective, remaining);
            if !slice.is_empty() {
                if let Some(last) = turn.phase_traces.last_mut()
                    && last.phase_code == phase_code
                {
                    if phase_code == PhaseCode::ToolExec {
                        let prev_last_line = last.content.lines().last().map(str::trim);
                        if prev_last_line != Some(slice.trim()) {
                            let sep = if !last.content.is_empty()
                                && !last.content.ends_with('\n')
                                && remaining > slice.len()
                            {
                                "\n"
                            } else {
                                ""
                            };
                            let fit = truncate_utf8_bytes(slice, remaining.saturating_sub(sep.len()));
                            if !fit.is_empty() {
                                last.content.push_str(sep);
                                last.content.push_str(fit);
                            }
                        }
                    } else {
                        last.content.push_str(slice);
                    }
                } else {
                    turn.phase_traces.push(TurnPhaseTrace {
                        phase_code,
                        content: slice.to_string(),
                    });
                }
            }
        }

        Ok(turn.clone())
    }

    /// Marks an active turn complete, removes it from the node, and updates empirical stats & activity timestamp.
    pub fn complete_turn(
        &self,
        node_id: &str,
        turn_id: &str,
        usage: &UsageStats,
        status_code: u16,
        now_ts: i64,
    ) -> Result<PendingTurn, ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        let pos = record
            .active_turns
            .iter()
            .position(|t| t.turn_id == turn_id)
            .ok_or(ErrCode::InvalidPayload)?;
        let turn = record.active_turns.remove(pos);
        record.last_activity_ts = now_ts;

        let emp = &mut record.meta.empirical;
        let prev_total = emp.tasks_total;
        emp.tasks_total = prev_total.saturating_add(1);
        if status_code == 0 {
            emp.tasks_ok = emp.tasks_ok.saturating_add(1);
        }
        let latency_ms = u32::try_from(usage.latency_ms).unwrap_or(u32::MAX);
        if prev_total == 0 {
            emp.avg_latency_ms = latency_ms;
        } else {
            let total_ms = u64::from(emp.avg_latency_ms)
                .saturating_mul(prev_total)
                .saturating_add(u64::from(latency_ms));
            let avg = total_ms / emp.tasks_total;
            emp.avg_latency_ms = u32::try_from(avg).unwrap_or(u32::MAX);
        }

        Ok(turn)
    }

    /// Marks a previously suspended turn as handed off to another node.
    pub fn mark_turn_handed_off(
        &self,
        turn_id: &str,
        handoff_node_id: &str,
    ) -> Result<(), ErrCode> {
        let mut state = self.write_state()?;
        if let Some(entry) = state
            .suspended_turns
            .iter_mut()
            .rev()
            .find(|t| t.turn.turn_id == turn_id)
        {
            entry.handoff_node_id = Some(handoff_node_id.to_string());
        }
        Ok(())
    }

    /// Returns a snapshot of suspended / handed-off turns.
    pub fn suspended_turns(&self) -> Result<Vec<SuspendedTurn>, ErrCode> {
        let state = self.read_state()?;
        Ok(state.suspended_turns.clone())
    }

    /// Returns a snapshot of a node record if registered.
    pub fn get_node(&self, node_id: &str) -> Result<Option<NodeRecord>, ErrCode> {
        let state = self.read_state()?;
        Ok(state.nodes.get(node_id).cloned())
    }

    /// Permanently removes a node from the in-memory registry (used when purging offboarded or expired guest nodes).
    pub fn remove_node(&self, node_id: &str) -> Result<bool, ErrCode> {
        let mut state = self.write_state()?;
        Ok(state.nodes.remove(node_id).is_some())
    }

    /// Returns snapshots of all registered `NodeMeta` records in deterministic `node_id` order.
    pub fn list_nodes(&self) -> Result<Vec<NodeMeta>, ErrCode> {
        let state = self.read_state()?;
        let mut nodes: Vec<NodeMeta> = state.nodes.values().map(|rec| rec.meta.clone()).collect();
        nodes.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        Ok(nodes)
    }

    /// Returns snapshots of all registered `NodeRecord` entries in deterministic `node_id` order.
    pub fn list_node_records(&self) -> Result<Vec<NodeRecord>, ErrCode> {
        let state = self.read_state()?;
        let mut records: Vec<NodeRecord> = state.nodes.values().cloned().collect();
        records.sort_by(|a, b| a.meta.node_id.cmp(&b.meta.node_id));
        Ok(records)
    }

    /// Applies a partial admin metadata patch, bumps `meta_version`, and builds an `op=105` sync payload.
    pub fn patch_node_meta(
        &self,
        node_id: &str,
        patch: NodeMetaPatchPayload,
    ) -> Result<(NodeMeta, MetaSyncPayload), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        if let Some(mut core_payload) = patch.core_payload {
            core_payload.samples = core_payload
                .samples
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            record.meta.core_payload = core_payload;
        }
        if let Some(feature_flags) = patch.feature_flags {
            record.meta.feature_flags = feature_flags;
        }
        if let Some(allowed_tools) = patch.allowed_tools {
            record.meta.contract.allowed_tools = allowed_tools;
        }
        if let Some(approval_required_tools) = patch.approval_required_tools {
            record.meta.contract.approval_required_tools = approval_required_tools;
        }
        if let Some(runtime_control) = patch.runtime_control {
            let prev_active = record
                .meta
                .runtime_control
                .as_ref()
                .and_then(|rc| rc.active_model.clone());
            let prev_available = record
                .meta
                .runtime_control
                .as_ref()
                .map(|rc| rc.available_models.clone())
                .unwrap_or_default();
            let prev_available_tiers = record
                .meta
                .runtime_control
                .as_ref()
                .map(|rc| rc.available_service_tiers.clone())
                .unwrap_or_default();
            let mut sanitized = sanitize_runtime_control(runtime_control);
            if sanitized.active_model.is_none() {
                sanitized.active_model = prev_active;
            }
            if sanitized.available_models.is_empty() {
                sanitized.available_models = prev_available;
            }
            if sanitized.available_service_tiers.is_empty() {
                sanitized.available_service_tiers = prev_available_tiers;
            }
            record.meta.runtime_control = Some(sanitized);
        }
        if let Some(idle_sleep_sec) = patch.idle_sleep_sec {
            record.meta.contract.idle_sleep_sec = idle_sleep_sec;
        }
        if let Some(token_budget_daily) = patch.token_budget_daily {
            record.meta.contract.token_budget_daily = token_budget_daily;
        }
        if let Some(metric_rules) = patch.metric_rules {
            record.meta.metric_rules = sanitize_metric_rules(metric_rules);
        }
        if let Some(capability_note) = patch.capability_note {
            record.meta.capability_note = sanitize_capability_note(Some(capability_note));
        }

        record.meta.meta_version = record.meta.meta_version.saturating_add(1);

        let sync = MetaSyncPayload {
            node_id: record.meta.node_id.clone(),
            meta_version: record.meta.meta_version,
            feature_flags: record.meta.feature_flags,
            core_payload: Some(record.meta.core_payload.clone()),
            tool_stubs: build_tool_stubs(&record.meta.contract),
            security_policy: None,
            runtime_control: record.meta.runtime_control.clone(),
            capability_note: record.meta.capability_note.clone(),
        };
        Ok((record.meta.clone(), sync))
    }

    /// Updates the live model reported by a running node without bumping `meta_version`.
    pub fn set_node_active_model(
        &self,
        node_id: &str,
        active_model: &str,
    ) -> Result<Option<String>, ErrCode> {
        let cleaned = active_model.trim();
        if cleaned.is_empty() || cleaned.chars().any(char::is_control) {
            return Err(ErrCode::InvalidPayload);
        }
        let bounded: String = cleaned.chars().take(128).collect();
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let rc = record
            .meta
            .runtime_control
            .get_or_insert_with(RuntimeControl::default);
        let mut changed = false;
        if rc.active_model.as_deref() != Some(bounded.as_str()) {
            rc.active_model = Some(bounded.clone());
            changed = true;
        }
        if !rc.available_models.iter().any(|m| m == &bounded) && rc.available_models.len() < 64 {
            rc.available_models.push(bounded.clone());
            changed = true;
        }
        if !changed {
            return Ok(None);
        }
        Ok(Some(bounded))
    }

    /// Updates the agent-reported `available_models` catalog without bumping `meta_version`.
    pub fn set_node_available_models(
        &self,
        node_id: &str,
        models: Vec<String>,
    ) -> Result<bool, ErrCode> {
        let mut sanitized = sanitize_available_models(models);
        if sanitized.is_empty() {
            return Ok(false);
        }
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let rc = record
            .meta
            .runtime_control
            .get_or_insert_with(RuntimeControl::default);
        if let Some(ref active) = rc.active_model
            && !sanitized.iter().any(|m| m == active)
            && sanitized.len() < 64
        {
            sanitized.push(active.clone());
        }
        if rc.available_models == sanitized {
            return Ok(false);
        }
        rc.available_models = sanitized;
        Ok(true)
    }

    /// Updates the agent-reported `available_service_tiers` catalog without bumping `meta_version`.
    pub fn set_node_available_service_tiers(
        &self,
        node_id: &str,
        tiers: Vec<String>,
    ) -> Result<bool, ErrCode> {
        let sanitized = sanitize_service_tier_list(tiers);
        if sanitized.is_empty() {
            return Ok(false);
        }
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let rc = record
            .meta
            .runtime_control
            .get_or_insert_with(RuntimeControl::default);
        if rc.available_service_tiers == sanitized {
            return Ok(false);
        }
        rc.available_service_tiers = sanitized;
        Ok(true)
    }

    /// Updates a single numeric metric on `NodeMeta.metrics` and returns the `op=405` delta payload.
    pub fn update_metric(
        &self,
        node_id: &str,
        metric_id: &str,
        value: f32,
    ) -> Result<MetricDeltaPayload, ErrCode> {
        if metric_id.trim().is_empty() || !value.is_finite() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let prev_value = record.meta.metrics.get(metric_id).copied().unwrap_or(0.0);
        record.meta.metrics.insert(metric_id.to_string(), value);
        Ok(MetricDeltaPayload {
            node_id: record.meta.node_id.clone(),
            metric_id: metric_id.to_string(),
            prev_value,
            next_value: value,
        })
    }

    /// Updates `core_payload.essence`, bumps `meta_version`, and builds an `op=105` sync payload.
    pub fn update_core_essence(
        &self,
        node_id: &str,
        essence: String,
    ) -> Result<(NodeMeta, MetaSyncPayload), ErrCode> {
        if essence.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        self.restore_core_essence(node_id, essence)
    }

    /// Agent-driven self-evolution (`khora.evolve_self`): updates `core_payload.essence` and
    /// optionally refines `capability_note`, bumps `meta_version`, and builds an `op=105` sync payload.
    pub fn update_self_evolution(
        &self,
        node_id: &str,
        essence: String,
        capability_note: Option<String>,
    ) -> Result<(NodeMeta, MetaSyncPayload), ErrCode> {
        if essence.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        record.meta.core_payload.essence = essence;
        if let Some(cap) = capability_note {
            let trimmed = cap.trim();
            if !trimmed.is_empty() {
                record.meta.capability_note = Some(trimmed.to_string());
            }
        }
        record.meta.meta_version = record.meta.meta_version.saturating_add(1);
        let sync = MetaSyncPayload {
            node_id: record.meta.node_id.clone(),
            meta_version: record.meta.meta_version,
            feature_flags: record.meta.feature_flags,
            core_payload: Some(record.meta.core_payload.clone()),
            tool_stubs: build_tool_stubs(&record.meta.contract),
            security_policy: None,
            runtime_control: record.meta.runtime_control.clone(),
            capability_note: record.meta.capability_note.clone(),
        };
        Ok((record.meta.clone(), sync))
    }

    /// Restores `core_payload.essence` (including rolling back to an originally empty essence),
    /// bumps `meta_version`, and builds an `op=105` sync payload.
    pub fn restore_core_essence(
        &self,
        node_id: &str,
        essence: String,
    ) -> Result<(NodeMeta, MetaSyncPayload), ErrCode> {
        let mut state = self.write_state()?;
        let record = state.nodes.get_mut(node_id).ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        record.meta.core_payload.essence = essence;
        record.meta.meta_version = record.meta.meta_version.saturating_add(1);
        let sync = MetaSyncPayload {
            node_id: record.meta.node_id.clone(),
            meta_version: record.meta.meta_version,
            feature_flags: record.meta.feature_flags,
            core_payload: Some(record.meta.core_payload.clone()),
            tool_stubs: build_tool_stubs(&record.meta.contract),
            security_policy: None,
            runtime_control: record.meta.runtime_control.clone(),
            capability_note: record.meta.capability_note.clone(),
        };
        Ok((record.meta.clone(), sync))
    }
}

/// Sanitizes an optional natural-language `capability_note` (trims whitespace, converts empty
/// strings to `None`, and caps length at `MAX_CAPABILITY_NOTE_CHARS` Unicode scalar values).
#[must_use]
pub fn sanitize_capability_note(raw: Option<String>) -> Option<String> {
    raw.map(|s| {
        s.trim()
            .chars()
            .take(MAX_CAPABILITY_NOTE_CHARS)
            .collect::<String>()
    })
    .filter(|s| !s.is_empty())
}

/// Sanitizes agent-reported model IDs (trims, removes control chars, deduplicates preserving order, caps at 64).
#[must_use]
pub fn sanitize_available_models(raw: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            continue;
        }
        let bounded: String = trimmed.chars().take(128).collect();
        if !out.iter().any(|existing| existing == &bounded) {
            out.push(bounded);
            if out.len() >= 64 {
                break;
            }
        }
    }
    out
}

fn sanitize_service_tier_value(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| {
            !s.is_empty()
                && !matches!(s.as_str(), "default" | "auto")
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .map(|s| s.chars().take(32).collect())
}

fn sanitize_service_tier_list(tiers: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in tiers {
        if let Some(clean) = sanitize_service_tier_value(Some(item))
            && !out.iter().any(|existing| existing == &clean)
        {
            out.push(clean);
            if out.len() >= 16 {
                break;
            }
        }
    }
    out
}

/// Sanitizes panel-supplied [`RuntimeControl`] fields (trims `model_override`, normalizes
/// `service_tier`, filters control chars and empty entries from `cli_extra_args`, and enforces
/// bounded arg count & length).
#[must_use]
pub fn sanitize_runtime_control(rc: RuntimeControl) -> RuntimeControl {
    let model_override = rc
        .model_override
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && !m.chars().any(char::is_control));
    let active_model = rc
        .active_model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && !m.chars().any(char::is_control))
        .map(|m| m.chars().take(128).collect());
    let available_models = sanitize_available_models(rc.available_models);
    let service_tier = sanitize_service_tier_value(rc.service_tier);
    let available_service_tiers = sanitize_service_tier_list(rc.available_service_tiers);
    let cli_extra_args = rc
        .cli_extra_args
        .into_iter()
        .map(|arg| arg.trim().to_string())
        .filter(|arg| !arg.is_empty() && !arg.chars().any(char::is_control))
        .map(|arg| {
            arg.chars()
                .take(MAX_CLI_EXTRA_ARG_CHARS)
                .collect::<String>()
        })
        .take(MAX_CLI_EXTRA_ARGS)
        .collect();
    RuntimeControl {
        reasoning_effort: rc.reasoning_effort,
        thinking_budget_tokens: rc.thinking_budget_tokens,
        model_override,
        active_model,
        available_models,
        service_tier,
        available_service_tiers,
        cli_extra_args,
    }
}

/// Sanitizes panel-supplied [`MetricRule`] entries (trims `metric_id` and `ephemeral_hint`,
/// drops entries where either is empty or `threshold` is non-finite, and caps to 32 rules).
#[must_use]
pub fn sanitize_metric_rules(rules: Vec<MetricRule>) -> Vec<MetricRule> {
    rules
        .into_iter()
        .filter_map(|rule| {
            let metric_id = rule.metric_id.trim().to_string();
            let ephemeral_hint = rule.ephemeral_hint.trim().to_string();
            if metric_id.is_empty() || ephemeral_hint.is_empty() || !rule.threshold.is_finite() {
                return None;
            }
            Some(MetricRule {
                metric_id,
                op: rule.op,
                threshold: rule.threshold,
                ephemeral_hint,
            })
        })
        .take(MAX_METRIC_RULES)
        .collect()
}

fn validate_provision_node_id(raw: &str) -> Result<&str, ErrCode> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > MAX_NODE_ID_LEN
        || trimmed == "."
        || trimmed == ".."
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
    {
        return Err(ErrCode::InvalidPayload);
    }
    Ok(trimmed)
}

fn sanitize_tool_list(tools: &[String]) -> Vec<String> {
    tools
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn is_state_schedulable(state: LifecycleState, reason: ReasonCode, quota_ratio: f32) -> bool {
    reason != ReasonCode::QuotaExhausted
        && quota_ratio > 0.0
        && matches!(state, LifecycleState::Idle | LifecycleState::Busy)
}

fn drain_active_turns(
    record: &mut NodeRecord,
    reason_code: ReasonCode,
    now_ts: i64,
) -> Vec<SuspendedTurn> {
    let source_node_id = record.meta.node_id.clone();
    record
        .active_turns
        .drain(..)
        .map(|turn| SuspendedTurn {
            turn,
            source_node_id: source_node_id.clone(),
            reason_code,
            handoff_node_id: None,
            suspended_at: now_ts,
        })
        .collect()
}

fn default_node_meta(node_id: &str) -> NodeMeta {
    NodeMeta {
        node_id: node_id.to_string(),
        meta_version: 1,
        lifecycle_state: LifecycleState::Unregistered,
        reason_code: ReasonCode::Normal,
        feature_flags: FeatureFlags::empty(),
        contract: NodeContract {
            cap_codes: Vec::new(),
            effective_ctx_tokens: 16_384,
            protocol_caps: 0,
            allowed_tools: Vec::new(),
            approval_required_tools: Vec::new(),
            idle_sleep_sec: 900,
            token_budget_daily: 0,
        },
        empirical: EmpiricalStats::default(),
        core_payload: CorePayload::default(),
        metrics: BTreeMap::new(),
        metric_rules: Vec::new(),
        runtime_control: None,
        capability_note: None,
    }
}

fn build_tool_stubs(contract: &NodeContract) -> Vec<ToolStub> {
    let mut stubs =
        Vec::with_capacity(contract.allowed_tools.len() + contract.approval_required_tools.len());
    for id in &contract.allowed_tools {
        stubs.push(ToolStub {
            id: id.clone(),
            hint_code: HINT_CODE_ALLOWED,
        });
    }
    for id in &contract.approval_required_tools {
        stubs.push(ToolStub {
            id: id.clone(),
            hint_code: HINT_CODE_APPROVAL_REQUIRED,
        });
    }
    stubs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_register(node_id: &str, cached_meta_version: u64) -> RegisterPayload {
        RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version,
            local_tools: vec!["fs.read".to_string()],
            quota_ratio: 0.9,
            load_ratio: 0.1,
            security_policy: None,
        }
    }

    #[test]
    fn meta_version_sync_sends_core_payload_only_when_stale() -> Result<(), ErrCode> {
        let reg = NodeRegistry::new();
        let mut meta = default_node_meta("n_c");
        meta.meta_version = 3;
        meta.core_payload = CorePayload {
            essence: "worker_core".to_string(),
            samples: vec!["s1".to_string()],
        };
        reg.upsert_profile(meta)?;

        let first = reg.register_node(sample_register("n_c", 0), 100, 30)?;
        assert_eq!(first.welcome.meta_version, 3);
        assert!(first.welcome.core_payload.is_some());

        let second = reg.register_node(sample_register("n_c", 3), 101, 30)?;
        assert_eq!(second.welcome.meta_version, 3);
        assert!(second.welcome.core_payload.is_none());
        Ok(())
    }

    #[test]
    fn quota_exhausted_201_removes_from_pool_and_suspends_pending_turns() -> Result<(), ErrCode> {
        let reg = NodeRegistry::new();
        reg.register_node(sample_register("n_c", 0), 100, 30)?;
        assert!(reg.is_schedulable("n_c")?);

        reg.assign_turn(
            "n_c",
            PendingTurn {
                turn_id: "t_1".to_string(),
                event_id: "e_1".to_string(),
                space_id: "sp_1".to_string(),
                assigned_node_id: "n_c".to_string(),
                input: TurnInputRef {
                    from_id: "client_b".to_string(),
                    content: "ping".to_string(),
                },
                turn_token_budget: 2048,
                created_at: 101,
                phase_traces: Vec::new(),
                runtime_control: None,
            },
        )?;

        reg.transition_state(
            StateChangePayload {
                node_id: "n_c".to_string(),
                space_id: Some("sp_1".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some("t_1".to_string()),
            },
            102,
        )?;

        let stop = reg.transition_state(
            StateChangePayload {
                node_id: "n_c".to_string(),
                space_id: Some("sp_1".to_string()),
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: Some("t_1".to_string()),
            },
            103,
        )?;

        assert_eq!(stop.broadcast.next_state, LifecycleState::Blocked);
        assert_eq!(stop.broadcast.reason_code, ReasonCode::QuotaExhausted);
        assert_eq!(stop.suspended_turns.len(), 1);
        assert_eq!(stop.suspended_turns[0].turn.turn_id, "t_1");
        assert!(!reg.is_schedulable("n_c")?);
        assert_eq!(reg.ensure_schedulable("n_c"), Err(ErrCode::NodeUnavailable));
        assert_eq!(reg.suspended_turns()?.len(), 1);
        Ok(())
    }

    #[test]
    fn illegal_lifecycle_transition_is_rejected() -> Result<(), ErrCode> {
        let reg = NodeRegistry::new();
        reg.register_node(sample_register("n_c", 0), 100, 30)?;

        let err = reg.transition_state(
            StateChangePayload {
                node_id: "n_c".to_string(),
                space_id: None,
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Idle,
                reason_code: ReasonCode::Normal,
                turn_id: None,
            },
            101,
        );
        assert_eq!(err, Err(ErrCode::InvalidPayload));
        Ok(())
    }

    #[test]
    fn patch_node_meta_updates_full_contract_sanitizes_rules_and_preserves_samples()
    -> Result<(), ErrCode> {
        use khora_proto::MetricOp;

        let reg = NodeRegistry::new();
        reg.register_node(sample_register("n_c", 0), 100, 30)?;

        // Build 35 valid rules + 3 invalid rules (empty metric_id, empty hint, NaN threshold)
        let mut raw_rules = vec![
            MetricRule {
                metric_id: "   ".to_string(),
                op: MetricOp::Lt,
                threshold: 0.2,
                ephemeral_hint: "drop_empty_id".to_string(),
            },
            MetricRule {
                metric_id: "energy".to_string(),
                op: MetricOp::Lt,
                threshold: 0.2,
                ephemeral_hint: "  ".to_string(),
            },
            MetricRule {
                metric_id: "energy".to_string(),
                op: MetricOp::Gt,
                threshold: f32::NAN,
                ephemeral_hint: "drop_nan".to_string(),
            },
        ];
        for idx in 0..35 {
            raw_rules.push(MetricRule {
                metric_id: format!("  m_{idx:02}  "),
                op: MetricOp::Lte,
                threshold: 0.5,
                ephemeral_hint: format!("  hint_{idx:02}  "),
            });
        }

        let (updated, sync) = reg.patch_node_meta(
            "n_c",
            NodeMetaPatchPayload {
                core_payload: Some(CorePayload {
                    essence: "essence_full".to_string(),
                    samples: vec![
                        "  sample_a  ".to_string(),
                        "   ".to_string(),
                        "sample_b".to_string(),
                    ],
                }),
                feature_flags: Some(FeatureFlags::AUTO_SLEEP | FeatureFlags::METRIC_INJECTION),
                idle_sleep_sec: Some(420),
                token_budget_daily: Some(150_000),
                metric_rules: Some(raw_rules),
                ..NodeMetaPatchPayload::default()
            },
        )?;

        assert_eq!(updated.meta_version, 2);
        assert_eq!(updated.contract.idle_sleep_sec, 420);
        assert_eq!(updated.contract.token_budget_daily, 150_000);
        assert_eq!(updated.core_payload.essence, "essence_full");
        assert_eq!(
            updated.core_payload.samples,
            vec!["sample_a".to_string(), "sample_b".to_string()]
        );
        assert_eq!(updated.metric_rules.len(), MAX_METRIC_RULES);
        assert_eq!(updated.metric_rules[0].metric_id, "m_00");
        assert_eq!(updated.metric_rules[0].ephemeral_hint, "hint_00");
        assert_eq!(updated.metric_rules[31].metric_id, "m_31");

        assert_eq!(sync.meta_version, 2);
        assert_eq!(sync.core_payload, Some(updated.core_payload));
        Ok(())
    }

    #[test]
    fn capability_note_is_sanitized_capped_synced_and_preserved_across_register()
    -> Result<(), ErrCode> {
        let reg = NodeRegistry::new();
        let long_note = format!("  {}  ", "a".repeat(MAX_CAPABILITY_NOTE_CHARS + 128));
        let (provisioned, sync_opt) = reg.provision_node(
            &ProvisionNodeRequest {
                node_id: "n_cap".to_string(),
                capability_note: Some(long_note),
                ..ProvisionNodeRequest::default()
            },
            100,
        )?;
        assert!(sync_opt.is_none());
        let saved_note = provisioned.capability_note.as_deref().unwrap_or("");
        assert_eq!(saved_note.chars().count(), MAX_CAPABILITY_NOTE_CHARS);

        // Register preserves capability_note and echoes it in op=102 WelcomePayload.
        let outcome = reg.register_node(sample_register("n_cap", 0), 101, 30)?;
        assert_eq!(outcome.welcome.capability_note.as_deref(), Some(saved_note));

        // Patching with a trimmed note updates NodeMeta + op=105 MetaSyncPayload.
        let (patched, sync) = reg.patch_node_meta(
            "n_cap",
            NodeMetaPatchPayload {
                capability_note: Some("  Rust systems & concurrency specialist  ".to_string()),
                ..NodeMetaPatchPayload::default()
            },
        )?;
        assert_eq!(
            patched.capability_note.as_deref(),
            Some("Rust systems & concurrency specialist")
        );
        assert_eq!(
            sync.capability_note.as_deref(),
            Some("Rust systems & concurrency specialist")
        );

        // Patching with whitespace-only clears capability_note to None.
        let (cleared, clear_sync) = reg.patch_node_meta(
            "n_cap",
            NodeMetaPatchPayload {
                capability_note: Some("   \t\n  ".to_string()),
                ..NodeMetaPatchPayload::default()
            },
        )?;
        assert_eq!(cleared.capability_note, None);
        assert_eq!(clear_sync.capability_note, None);
        Ok(())
    }
}
