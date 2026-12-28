//! Headless Hub engine wiring `NodeRegistry`, `SpaceManager`, `EventBus`, and `SqliteMemoryStore`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use khora_memory::{
    ConsolidatorConfig, DecayConfig, EmbeddingProvider, MemoryStore, MemorySynapseRecord,
    OpenAiCompatConsolidator, OpenAiCompatEmbedder, RuleConsolidator, SleepConsolidator,
    SqliteMemoryStore, StoragePruneReport, StorageRetentionPolicy, StorageStats,
    build_consolidation_curator_prompt, estimate_tokens, extract_consolidatable_snippets,
    parse_distilled_cards_json,
};
use khora_proto::{
    ApprovalDecision, ApprovalDecisionPayload, ApprovalPendingPayload, ApprovalTimeoutAction,
    ClientInputPayload, CreateGoalBody, CreateSubtaskBody, DistillMemoryOutcome, DistillMemoryReq,
    ErrCode, EventLogRecord, EvolutionProposal, ExtDocDeltaPayload, ExtDocument, FeatureFlags,
    FlowEdge, GoalRecord, GoalStatus, GoalWithSubtasks, GovPolicy, HeartbeatPayload,
    HistoryMessage, HistoryRole, LifecycleState, MemScope, MemSearchReqPayload,
    MemSearchResPayload, MemTier, MemTierUpdateReqPayload, MemWriteReqPayload, MemWriteResPayload,
    MemoryCard, MemorySyncReq, MemorySyncRes, MetaSyncPayload, MetricDeltaPayload, NodeMeta,
    NodeMetaPatchPayload, NodePricing, NodeRecordsResponse, OffboardReqPayload, OffboardResPayload,
    OpCode, PatchScheduledTaskBody, PersonaSyncReq, PersonaSyncRes, PhaseCode, ProposalStatus,
    ProvisionNodeRequest, ReasonCode, ReasoningEffort, RecalledCardSlice, RegisterPayload,
    RelationImpression, RelationUpsertBody, ReviewRoundRecord, ScheduledTask, SecurityPolicy,
    SecurityTier, Space, SpaceType, StateChangePayload, StreamEventKind, SubtaskRecord,
    SubtaskStatus, SyncMode, SyncResolution, TokenRole, ToolExecReqPayload, ToolExecResPayload,
    ToolMountReqPayload, ToolMountResPayload, TurnChunkPayload, TurnDispatchPayload,
    TurnDonePayload, TurnInputRef, TurnStreamPayload, UsageStats, WelcomePayload,
    WorldStimulusBroadcastPayload, WorldStimulusRequest, WorldStimulusResponse,
    compute_core_payload_hash, compute_stable_hash_hex, default_goal_max_retries,
    default_subtask_max_review_rounds,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::event_bus::EventBus;
use crate::execution::{
    ExecutionStallAlert, ExecutionTelemetry, ExecutionTracker, NodeExecutionView,
    PendingTurnRecovery, PersistedNodeRecoveryAttempt, PersistedTurnRecoveryCounter,
    RECOVERY_AUDIT_EXT_KEY, RELIABILITY_EXT_NS, StallPolicyConfig, TurnOutcomeRecord,
    TurnRecoveryAuditRecord, TurnRecoveryConfirmation, TurnRecoveryResult,
};
use crate::flow_router::FlowRouter;
use crate::node_registry::{
    NodeRecord, NodeRegistry, PendingTurn, SuspendedTurn, compact_tool_exec_delta,
    compact_turn_phases,
};
use crate::reliability::{
    DISPATCH_KEYS_EXT_KEY, DispatchDeliveryStatus, DispatchKeyRecord, IN_FLIGHT_TURNS_EXT_KEY,
    IdempotentDispatchOutcome, NodeReconcileReport, NodeReconcileRequest, PersistedInFlightTurn,
    ReliabilityLedger, RetrySafety, SIDE_EFFECTS_EXT_NS, SIDE_EFFECTS_LEDGER_KEY,
    SideEffectHumanResolution, SideEffectRecord, SideEffectReserveOutcome,
    SideEffectReserveRequest, TURN_RECEIPTS_EXT_KEY, TURN_SEQ_EXT_KEY, TurnReceipt,
    compute_client_input_digest, parse_persisted_dispatch_keys, parse_turn_seq_from_id,
};
use crate::security_boundary::{
    AuditActorRoleCode, ModelBoundaryVerdict, SECURITY_AUDIT_EXT_KEY, SECURITY_AUDIT_EXT_NS,
    SECURITY_BOUNDARY_EXT_NS, SecurityAuditEntry, SecurityBoundaryManager, SecurityBoundaryPolicy,
    SecurityDecisionCode, SecurityExecResultCode,
};
use crate::space_manager::SpaceManager;
use crate::supervisor::{
    DeterministicSupervisor, EngineSupervisor, HandoffObservation, SupervisorDecision,
};
use crate::tools::{ApprovalGate, ToolCatalog};
use crate::{ToolGateDecision, collect_triggered_hints, evaluate_tool_gate};

/// Default node heartbeat interval advertised in `op=102`.
pub const DEFAULT_HEARTBEAT_INTERVAL_SEC: u32 = 30;

/// Default disconnect grace window (seconds) during which an `Offline` node's in-flight `Running`
/// or `InReview` subtasks are preserved for seamless reconnect reconciliation instead of being
/// prematurely reassigned to another node (10 minutes).
pub const DEFAULT_DISCONNECT_REASSIGN_GRACE_SEC: i64 = 600;

/// Default owner-affinity wait window (seconds) before a `Ready` subtask whose pre-assigned
/// owner is currently `Busy` on another turn is dynamically rebalanced (work-stolen) to an
/// idle, capability-matched peer in the same space (2 minutes).
pub const DEFAULT_BUSY_OWNER_WORK_STEAL_SEC: i64 = 120;

/// Reserved actor identifier for engine-level System One (JEV) usage & cost telemetry.
/// Never registered as an Agent node in `NodeRegistry`.
pub const SYSTEM_DECISION_ENGINE_ACTOR_ID: &str = "sys_decision_engine";

/// Engine-owned external document namespace for canonical node identities (`display_name`, etc.).
pub const WORLD_IDENTITIES_EXT_NS: &str = "world.identities";

/// Engine-owned external document namespace for dynamic observer tokens, guest passes, and renewals.
pub const WORLD_ACCESS_EXT_NS: &str = "world.access";

/// Engine-owned external document namespace for storage retention policies & last prune reports.
pub const WORLD_RETENTION_EXT_NS: &str = "world.retention";

/// Engine-owned external document namespace for per-goal budget caps and accumulated USD spend.
pub const WORLD_GOAL_BUDGETS_EXT_NS: &str = "world.goal_budgets";

/// Engine-owned external document namespace for non-blocking follow-up items filed during conditional verification.
pub const WORLD_FOLLOWUPS_EXT_NS: &str = "world.followups";
/// Engine-owned external document namespace persisting per-subtask peer-review revision ledgers,
/// human tie-breaker directives, and structured decision briefs.
pub const WORLD_SUBTASK_REVIEWS_EXT_NS: &str = "world.subtask_reviews";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SubtaskReviewState {
    #[serde(default)]
    review_rounds: u8,
    #[serde(default = "default_subtask_max_review_rounds")]
    max_review_rounds: u8,
    #[serde(default)]
    review_history: Vec<ReviewRoundRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    human_directive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decision_brief: Option<String>,
}

impl Default for SubtaskReviewState {
    fn default() -> Self {
        Self {
            review_rounds: 0,
            max_review_rounds: default_subtask_max_review_rounds(),
            review_history: Vec::new(),
            human_directive: None,
            decision_brief: None,
        }
    }
}

fn compact_brief_text(raw: &str, max_chars: usize) -> String {
    let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (idx, ch) in cleaned.chars().enumerate() {
        if idx >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn review_feedback_overlap_ratio(prev: &str, curr: &str) -> f64 {
    let tok = |s: &str| -> HashSet<String> {
        s.to_ascii_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| w.chars().count() >= 2)
            .map(str::to_string)
            .collect()
    };
    let a = tok(prev);
    let b = tok(curr);
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(&b).count() as f64;
    let union = a.union(&b).count() as f64;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// Builds a complete, structured human-readable Decision Brief when peer review reaches its
/// automatic round checkpoint (`SubtaskStatus::NeedsDecision`), returning `(brief_markdown, signal)`.
fn build_review_decision_brief(
    goal: Option<&GoalRecord>,
    st: &SubtaskRecord,
    review: &SubtaskReviewState,
) -> (String, &'static str) {
    let owner = st.owner_node_id.as_deref().unwrap_or("unassigned");
    let verifier = review
        .review_history
        .last()
        .map(|r| r.verifier_node_id.as_str())
        .or(st.verifier_node_id.as_deref())
        .unwrap_or("verifier");

    let (signal, recommendation) = if review.review_history.len() >= 2 {
        let prev = &review.review_history[review.review_history.len() - 2];
        let curr = &review.review_history[review.review_history.len() - 1];
        let overlap = review_feedback_overlap_ratio(&prev.feedback, &curr.feedback);
        if overlap >= 0.45 {
            (
                "possible_deadlock",
                "Possible deadlock (similar objection repeated across rounds): recommend giving a 1-line tie-breaker via `/continue 2 <directive>`, or `/accept` if the remaining objection is non-blocking.",
            )
        } else {
            (
                "converging",
                "Active convergence (each round addressed prior defects and surfaced new concrete findings): recommend `/continue 2` to let them finish cleanly.",
            )
        }
    } else {
        (
            "checkpoint",
            "Review checkpoint reached: inspect the objection below and reply `/continue 2 [directive]`, `/accept`, or `/drop`.",
        )
    };

    let mut lines: Vec<String> = Vec::new();
    lines.push(format!(
        "### Review Checkpoint — Human Decision Needed (`{}`)",
        st.subtask_id
    ));
    if let Some(g) = goal {
        lines.push(format!(
            "- **Goal**: `{}` — {}",
            g.goal_id,
            compact_brief_text(&g.objective, 140)
        ));
    }
    lines.push(format!(
        "- **Subtask**: {}",
        compact_brief_text(&st.content, 180)
    ));
    lines.push(format!(
        "- **Review Rounds**: `{}/{}` (Owner: `{owner}` · Verifier: `{verifier}` · NOT marked Failed)",
        review.review_rounds, review.max_review_rounds
    ));

    if !review.review_history.is_empty() {
        lines.push(String::new());
        lines.push("**Round-by-Round Progression**".to_string());
        for rec in &review.review_history {
            let verdict = if rec.approved { "Approved" } else { "Revision Requested" };
            let owner_note = rec
                .owner_summary
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| format!("Owner: {} | ", compact_brief_text(s, 110)))
                .unwrap_or_default();
            lines.push(format!(
                "- **R{}** ({}, {}): {}{}",
                rec.round,
                rec.verifier_node_id,
                verdict,
                owner_note,
                compact_brief_text(&rec.feedback, 180)
            ));
        }
    }

    lines.push(String::new());
    lines.push("**Current Disagreement**".to_string());
    if let Some(ref summary) = st.result_summary
        && !summary.trim().is_empty()
    {
        lines.push(format!(
            "- **Latest Delivery (`{owner}`)**: {}",
            compact_brief_text(summary, 360)
        ));
    }
    if let Some(last) = review.review_history.last() {
        lines.push(format!(
            "- **Latest Objection (`{verifier}`)**: {}",
            compact_brief_text(&last.feedback, 520)
        ));
    }

    lines.push(String::new());
    lines.push(format!("**Diagnosis & Recommendation**: {recommendation}"));
    lines.push(String::new());
    lines.push("**Reply Directly in IM (no Console needed)**".to_string());
    lines.push(
        "- `/continue [rounds] [directive]` — Grant +2 review rounds & inject your tie-breaker guidance"
            .to_string(),
    );
    lines.push(
        "- `/accept [note]` — Approve as Done & archive remaining remarks as follow-ups".to_string(),
    );
    lines.push("- `/drop [reason]` — Stop this subtask & mark Failed".to_string());
    lines.push(
        "- Or quote this card and ask any plain question (e.g. \"Explain in plain terms why verifier blocked this?\")"
            .to_string(),
    );

    (lines.join("\n"), signal)
}

/// Non-blocking follow-up item recorded when a verifier approves a milestone with edge-case follow-ups
/// (or when System One adjudicates a Round 2+ re-verification impasse so main-path delivery never deadlocks).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GoalFollowupItem {
    pub followup_id: String,
    pub goal_id: String,
    pub source_subtask_id: String,
    pub filed_by: String,
    pub summary: String,
    #[serde(default)]
    pub arbitrated_by: Option<String>,
    #[serde(default)]
    pub resolved: bool,
    pub created_at: i64,
}

/// Per-goal cost guardrail configuration and live accumulated spend (`world.goal_budgets/<goal_id>`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GoalBudgetState {
    pub goal_id: String,
    #[serde(default)]
    pub soft_usd: f64,
    #[serde(default)]
    pub hard_usd: f64,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub turns: u64,
    #[serde(default)]
    pub soft_alerted: bool,
    #[serde(default)]
    pub hard_paused: bool,
    #[serde(default)]
    pub updated_at: i64,
}

/// Engine-enforced sandbox rules for temporary external guest agent passes (`khg_*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestSandboxPolicy {
    pub pass_id: String,
    pub allowed_space_id: String,
    pub max_turns_per_hour: u32,
    pub expires_at: i64,
    #[serde(default = "default_guest_allowed_tools")]
    pub allowed_tools: Vec<String>,
}

/// Default safe tool allowlist for temporary external guest agents:
/// allows observation, lobby conversation, expressions, inner monologue, public memory search,
/// and self-display-name evolution; strictly blocks goals, schedules, human paging, skills,
/// artifacts, handoffs, and world object mutations.
#[must_use]
pub fn default_guest_allowed_tools() -> Vec<String> {
    vec![
        WORLD_TOOL_WORLD_OBSERVE.to_string(),
        WORLD_TOOL_SPEAK.to_string(),
        WORLD_TOOL_EXPRESS_ACTION.to_string(),
        WORLD_TOOL_INNER_THOUGHT.to_string(),
        WORLD_TOOL_STEP_ASIDE.to_string(),
        WORLD_TOOL_MEM_SEARCH.to_string(),
        WORLD_TOOL_EVOLVE_SELF.to_string(),
    ]
}

/// Minimum cooldown floor (seconds) for automated peer/same-zone sensory LLM wakes so
/// active perception & monologues stay lightweight and never spam tokens.
const MIN_LIGHT_SENSORY_COOLDOWN_SEC: u64 = 1_800;

/// Maximum token budget for lightweight sensory reflex/monologue turns.
const LIGHT_SENSORY_TOKEN_BUDGET: u64 = 600;

/// Returns `true` when `actor_id` represents an engine-level infrastructure service
/// (not an Agent node) tracked for token/USD cost accounting.
#[must_use]
pub fn is_system_service_actor(actor_id: &str) -> bool {
    actor_id.starts_with("sys_")
}

/// Default hard recall token budget injected into `TurnDispatchPayload.recalled_cards`.
pub const DEFAULT_RECALL_TOKEN_BUDGET: u32 = 1024;

/// Default maximum recent messages included in `TurnDispatchPayload.recent_history`.
pub const DEFAULT_MAX_HISTORY_TURNS: usize = 6;

/// Default hard token budget for `TurnDispatchPayload.recent_history`.
pub const DEFAULT_HISTORY_TOKEN_BUDGET: u32 = 1024;

/// Maximum events polled per sleep consolidation batch.
const DEFAULT_CONSOLIDATION_BATCH_LIMIT: usize = 256;
/// Safety cooldown (seconds) between consecutive consolidation dispatches while a node is `Sleeping`.
const DEFAULT_CONSOLIDATION_SLEEP_COOLDOWN_SEC: i64 = 600;
/// Minimum interval (seconds, 1 hour) before an `Idle` (awake) node triggers fallback batch consolidation.
const DEFAULT_CONSOLIDATION_IDLE_INTERVAL_SEC: i64 = 3_600;
/// Minimum accumulated substantive events required for an `Idle` (awake) fallback batch consolidation.
const DEFAULT_CONSOLIDATION_IDLE_MIN_EVENTS: usize = 6;
/// High-volume event burst threshold allowing an `Idle` node to consolidate without waiting for a prior timestamp.
const DEFAULT_CONSOLIDATION_IDLE_BURST_EVENTS: usize = 12;

/// Maximum top Hot private cards referenced in a deterministic persona evolution proposal.
const MAX_EVOLUTION_SOURCE_CARDS: usize = 5;

/// Maximum character length of a generated `proposed_essence`.
const MAX_PROPOSED_ESSENCE_CHARS: usize = 480;

/// Maximum length of an external document `namespace` or `key` identifier.
const MAX_EXT_IDENT_LEN: usize = 128;

fn validate_ext_ident(ident: &str) -> Result<(), ErrCode> {
    if ident.is_empty()
        || ident.len() > MAX_EXT_IDENT_LEN
        || ident == "."
        || ident == ".."
        || !ident
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(ErrCode::InvalidPayload);
    }
    Ok(())
}

/// Instruction produced by `HubEngine` to send an `op=202` frame to a specific live node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchInstruction {
    pub target_node_id: String,
    pub payload: TurnDispatchPayload,
}

struct StagedPeerClientInput {
    dispatch: DispatchInstruction,
    in_flight: PersistedInFlightTurn,
    client_input_event: EventLogRecord,
    wake_event: Option<(EventLogRecord, StateChangePayload)>,
    next_turn_seq: u64,
    recalled_skill_ids: Vec<String>,
}

/// Outcome of handling `op=104` or `op=103` stop-loss, including any auto-handed-off turns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopLossOutcome {
    pub suspended_turns: Vec<SuspendedTurn>,
    pub handoff_dispatches: Vec<DispatchInstruction>,
}

/// Outcome of a deterministic heartbeat watchdog sweep (`reason_code=302`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeartbeatSweepOutcome {
    pub state_changes: Vec<StateChangePayload>,
    pub suspended_turns: Vec<SuspendedTurn>,
    pub handoff_dispatches: Vec<DispatchInstruction>,
}

/// Outcome of admin node offboarding, including pure-numeric summary and any handoffs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffboardOutcome {
    pub response: OffboardResPayload,
    pub handoff_dispatches: Vec<DispatchInstruction>,
}

/// Canonical Hub-native world-citizen tool IDs executed directly inside `HubEngine`.
pub const WORLD_TOOL_HANDOFF: &str = "khora.handoff";
pub const WORLD_TOOL_SPACE_POST: &str = "khora.space_post";
pub const WORLD_TOOL_MEM_SEARCH: &str = "khora.mem_search";
pub const WORLD_TOOL_MEM_WRITE: &str = "khora.mem_write";
pub const WORLD_TOOL_SCHEDULE_TASK: &str = "khora.schedule_task";
pub const WORLD_TOOL_SCHEDULE_LIST: &str = "khora.schedule_list";
pub const WORLD_TOOL_SCHEDULE_UPDATE: &str = "khora.schedule_update";
pub const WORLD_TOOL_SCHEDULE_CANCEL: &str = "khora.schedule_cancel";
pub const WORLD_TOOL_WORLD_OBSERVE: &str = "khora.world_observe";
pub const WORLD_TOOL_MOVE_SPACE: &str = "khora.move_space";
pub const WORLD_TOOL_CONVENE_MEETING: &str = "khora.convene_meeting";
pub const WORLD_TOOL_DISMISS_MEETING: &str = "khora.dismiss_meeting";
pub const WORLD_TOOL_SPEAK: &str = "khora.speak";
pub const WORLD_TOOL_UPDATE_RELATION: &str = "khora.update_relation";
pub const WORLD_TOOL_GOAL_CREATE: &str = "khora.goal_create";
pub const WORLD_TOOL_GOAL_ADD_SUBTASK: &str = "khora.goal_add_subtask";
pub const WORLD_TOOL_GOAL_STATUS: &str = "khora.goal_status";
pub const WORLD_TOOL_SUBTASK_COMPLETE: &str = "khora.subtask_complete";
pub const WORLD_TOOL_SUBTASK_VERIFY: &str = "khora.subtask_verify";
pub const WORLD_TOOL_INNER_THOUGHT: &str = "khora.inner_thought";
pub const WORLD_TOOL_STEP_ASIDE: &str = "khora.step_aside";
pub const WORLD_TOOL_EXPRESS_ACTION: &str = "khora.express_action";
pub const WORLD_TOOL_EVOLVE_SELF: &str = "khora.evolve_self";
pub const WORLD_TOOL_WORLD_INTERACT: &str = "khora.world_interact";
pub const WORLD_TOOL_SKILL_PUBLISH: &str = "khora.skill_publish";
pub const WORLD_TOOL_SKILL_SEARCH: &str = "khora.skill_search";
pub const WORLD_TOOL_SUBTASK_CLAIM: &str = "khora.subtask_claim";
pub const WORLD_TOOL_SUBTASK_PROGRESS: &str = "khora.subtask_progress";
pub const WORLD_TOOL_SUBTASK_HANDOFF: &str = "khora.subtask_handoff";
pub const WORLD_TOOL_SUBTASK_YIELD: &str = "khora.subtask_yield";
/// Default automatic wake interval (seconds) when an agent cooperatively yields a subtask
/// via `khora.subtask_yield` without specifying `resume_after_sec`.
pub const DEFAULT_SUBTASK_YIELD_RESUME_SEC: u64 = 300;
/// Minimum allowed `resume_after_sec` for `khora.subtask_yield` (prevents tight spin loops).
pub const MIN_SUBTASK_YIELD_RESUME_SEC: u64 = 15;
/// Maximum allowed `resume_after_sec` for `khora.subtask_yield` (24 hours).
pub const MAX_SUBTASK_YIELD_RESUME_SEC: u64 = 86_400;
pub const WORLD_TOOL_ARTIFACT_PUT: &str = "khora.artifact_put";
pub const WORLD_TOOL_ARTIFACT_GET: &str = "khora.artifact_get";
pub const WORLD_TOOL_ARTIFACT_LIST: &str = "khora.artifact_list";
pub const WORLD_TOOL_NOTIFY_HUMAN: &str = "khora.notify_human";
/// Neutral ext-store namespace where any frontend/world skin registers its active
/// worldview zones and allowed action catalog (`PUT /v1/ext/world.manifest/default`).
pub const WORLD_MANIFEST_EXT_NS: &str = "world.manifest";
/// Neutral ext-store namespace tracking logical node placement across registered zones
/// (`world.placement/default` -> `{ "zone_by_node": { "<node_id>": "<zone_id>" } }`).
pub const WORLD_PLACEMENT_EXT_NS: &str = "world.placement";
/// Neutral ext-store namespace persisting global autonomy guardrails (`autonomy_paused`).
pub const WORLD_GUARDRAILS_EXT_NS: &str = "world.guardrails";
/// Neutral ext-store namespace holding declarative interactive world objects & their live state
/// (`PUT /v1/ext/world.objects/default`).
pub const WORLD_OBJECTS_EXT_NS: &str = "world.objects";
/// Neutral ext-store namespace storing structured reusable Playbooks / procedural skills
/// distilled by agents (`world.skills/<skill_id>`).
pub const WORLD_SKILLS_EXT_NS: &str = "world.skills";
/// Neutral ext-store namespace storing versioned cross-host deliverables / shared artifacts
/// exchanged between heterogeneous agents (`world.artifacts/<artifact_id>`).
pub const WORLD_ARTIFACTS_EXT_NS: &str = "world.artifacts";
/// Neutral ext-store namespace storing outbound notification webhook endpoints
/// (`world.webhooks/default` -> `{ "webhooks": [...] }`).
pub const WORLD_WEBHOOKS_EXT_NS: &str = "world.webhooks";
/// Neutral ext-store namespace storing optional mid-execution subtask progress checkpoints
/// (`world.subtask_progress/<subtask_id>` -> `{ progress_pct, stage_note, history }`).
pub const WORLD_SUBTASK_PROGRESS_EXT_NS: &str = "world.subtask_progress";
/// Neutral ext-store namespace persisting planned graceful-drain state per node
/// (`world.node_drain/<node_id>` -> [`NodeDrainState`]).
pub const WORLD_NODE_DRAIN_EXT_NS: &str = "world.node_drain";
/// Neutral ext-store namespace persisting configurable sleep consolidation & passive recall policy
/// (`world.memory_policy/default` -> [`MemoryConsolidationPolicy`]).
pub const WORLD_MEMORY_POLICY_EXT_NS: &str = "world.memory_policy";
/// Canonical system actor ID used when dispatching internal memory consolidation turns to an agent curator.
pub const SYSTEM_MEMORY_CONSOLIDATOR_ACTOR_ID: &str = "sys_memory_consolidator";

/// Configurable strategy determining WHO performs sleep-time memory distillation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConsolidationStrategy {
    /// Deterministic 0-Token rule extraction (no LLM calls).
    #[default]
    RuleOnly,
    /// OpenAI-compatible external model endpoint (explicit config or fallback to KHORA_CONSOLIDATOR_* / JEV).
    ModelEndpoint,
    /// Dispatch lightweight distillation turns to a designated registered Agent node when idle.
    DesignatedAgent,
    /// Automatically pick an online idle/sleeping Agent node (preferring lowest cost or candidate list).
    IdleAgent,
    /// Each Agent distills its own unconsolidated sleep batch when idle.
    SelfAgent,
}

fn default_true_flag() -> bool {
    true
}

fn default_passive_recall_max_tokens() -> u32 {
    256
}

fn default_passive_recall_max_cards() -> usize {
    3
}

/// Configurable engine policy for sleep-time memory consolidation and anti-storm passive recall.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryConsolidationPolicy {
    #[serde(default)]
    pub strategy: ConsolidationStrategy,
    /// Preferred curator `node_id` when `strategy == DesignatedAgent`.
    #[serde(default)]
    pub designated_node_id: Option<String>,
    /// Optional candidate allowlist when `strategy == IdleAgent` (empty = any online idle/sleeping node).
    #[serde(default)]
    pub candidate_node_ids: Vec<String>,
    /// Optional explicit OpenAI-compatible base URL when `strategy == ModelEndpoint`.
    #[serde(default)]
    pub model_base_url: Option<String>,
    /// Optional explicit model name when `strategy == ModelEndpoint`.
    #[serde(default)]
    pub model_name: Option<String>,
    /// Optional explicit API key when `strategy == ModelEndpoint` (omitted/masked on read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_api_key: Option<String>,
    /// When true and an agent curator is currently busy, defer until the next idle window instead of degrading.
    #[serde(default = "default_true_flag")]
    pub defer_when_curator_busy: bool,
    /// Fall back to clean 0-Token rule consolidation if the selected strategy cannot run.
    #[serde(default = "default_true_flag")]
    pub fallback_to_rule: bool,
    /// Hard passive recall token budget per turn (`0` disables passive injection completely; pure MCP on-demand).
    #[serde(default = "default_passive_recall_max_tokens")]
    pub passive_recall_max_tokens: u32,
    /// Hard passive recall card count cap per turn (`0` disables passive injection completely).
    #[serde(default = "default_passive_recall_max_cards")]
    pub passive_recall_max_cards: usize,
}

impl Default for MemoryConsolidationPolicy {
    fn default() -> Self {
        Self {
            strategy: ConsolidationStrategy::RuleOnly,
            designated_node_id: None,
            candidate_node_ids: Vec::new(),
            model_base_url: None,
            model_name: None,
            model_api_key: None,
            defer_when_curator_busy: true,
            fallback_to_rule: true,
            passive_recall_max_tokens: default_passive_recall_max_tokens(),
            passive_recall_max_cards: default_passive_recall_max_cards(),
        }
    }
}

#[derive(Debug, Clone)]
struct PendingConsolidationJob {
    target_node_id: String,
    curator_node_id: String,
    max_seq: i64,
    valid_event_ids: Vec<String>,
    dispatched_at: i64,
}
/// Default handover deadline (seconds) before a draining node's remaining running subtasks are
/// force-rebalanced to available peers even if the node has not yet called `khora_subtask_handoff`.
pub const DEFAULT_DRAIN_DEADLINE_SEC: i64 = 600;
/// Minimum offline duration (seconds) after which a drained node reconnecting (e.g. next morning)
/// automatically clears its drain flag and resumes normal scheduling.
pub const DEFAULT_DRAIN_AUTO_RESUME_OFFLINE_SEC: i64 = 600;
/// Dispatch-weight threshold at or below which a node is treated as a lightweight/passive
/// assistant (e.g. chat/triage/summary) and excluded from automatic Goal subtask/review
/// assignment whenever standard/primary teammates (`weight > 50`) exist in the space.
pub const PASSIVE_DISPATCH_WEIGHT_MAX: u16 = 50;
/// Freshness window (seconds) during which an online owner's `khora_subtask_progress` heartbeat
/// proves local work is still actively progressing (e.g. after a Hub restart cleared in-memory
/// `active_turns`), suppressing false `recovered_orphaned_running_subtask` re-dispatch loops.
pub const DEFAULT_SUBTASK_PROGRESS_LEASE_SEC: i64 = 300;

/// Persistent graceful-drain metadata stored per node under `world.node_drain/<node_id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeDrainState {
    pub node_id: String,
    pub draining: bool,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub requested_by: String,
    pub started_at: i64,
    pub deadline_ts: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline_since: Option<i64>,
    #[serde(default)]
    pub completed_notified: bool,
}

/// Summary returned by [`HubEngine::drain_node`].
#[derive(Debug, Clone)]
pub struct DrainNodeOutcome {
    pub drain_state: NodeDrainState,
    pub reassigned_subtask_ids: Vec<String>,
    pub reassigned_verification_ids: Vec<String>,
    pub active_subtask_ids: Vec<String>,
    pub handover_signal_dispatched: bool,
    pub immediately_drained: bool,
    pub dispatches: Vec<DispatchInstruction>,
}

/// Operator / Kanban board patch payload for reassigning or resetting a Goal subtask.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PatchSubtaskRequest {
    /// `Some("")` clears owner for auto self-organize; `Some("n_x")` assigns `n_x`; `None` leaves unchanged.
    #[serde(default)]
    pub owner_node_id: Option<String>,
    /// `Some("")` clears verifier; `Some("n_y")` assigns `n_y`; `None` leaves unchanged.
    #[serde(default)]
    pub verifier_node_id: Option<String>,
    /// When `true`, resets subtask back to `Ready (1)`, clears `active_turn_id` & `retries`,
    /// reopens parent Goal if terminal, and triggers an immediate Goal board sweep.
    #[serde(default)]
    pub reset_to_ready: bool,
    /// Optional operator/board progress percentage checkpoint (`0..=100`).
    #[serde(default)]
    pub progress_pct: Option<u8>,
    /// Optional operator/board stage note.
    #[serde(default)]
    pub stage_note: Option<String>,
    /// Optional admin-only forced status transition (e.g., `Done (4)` to skip/pass a stage).
    #[serde(default)]
    pub force_status: Option<SubtaskStatus>,
    /// Optional admin-only replacement for `depends_on` DAG edges.
    #[serde(default)]
    pub depends_on: Option<Vec<String>>,
    /// Optional replacement for hard capability constraints (`required_caps`).
    #[serde(default)]
    pub required_caps: Option<Vec<String>>,
    /// Optional replacement for opaque mutual-exclusion lock tags (`resource_locks`).
    #[serde(default)]
    pub resource_locks: Option<Vec<String>>,
    /// Optional replacement for per-subtask reasoning effort hint (`Some(Auto)` clears to default).
    #[serde(default)]
    pub reasoning_effort: Option<ReasoningEffort>,
    /// Optional summary note when forcing completion or documenting an override.
    #[serde(default)]
    pub result_summary: Option<String>,
}

/// Alert emitted when aggregate daily USD consumption crosses a configured guardrail threshold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyCostGuardrailAlert {
    pub hard_cap_triggered: bool,
    pub threshold_usd: f64,
    pub spent_usd: f64,
    pub utc_day: i64,
}

/// Alert emitted by the built-in 0-Token turn-stall watchdog when a `Busy` node stays silent
/// past the configured threshold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StalledTurnAlert {
    pub node_id: String,
    pub turn_id: String,
    pub space_id: String,
    pub silent_sec: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtask_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
}

/// Canonical entity tag identifying distilled long-term knowledge cards.
pub const DISTILLED_KNOWLEDGE_TAG: &str = "distilled";
/// Canonical entity tag identifying associative memory projections of reusable Playbook skills.
pub const SKILL_CARD_TAG: &str = "khora_skill";

const MAX_GOAL_RETRIES: u8 = 5;
const AUTO_EVOLUTION_MIN_HOT_CARDS: usize = 3;
const DEFAULT_PULSE_TOKEN_BUDGET: u64 = 2_048;
const ENERGY_TURN_DRAIN: f32 = 0.05;
const COLLAB_AFFINITY_DELTA: f32 = 0.05;
const MAX_COLLAB_EXCERPT_CHARS: usize = 80;
const DEFAULT_STIMULUS_COOLDOWN_SEC: u64 = 30;
const MAX_INNER_THOUGHT_CHARS: usize = 1024;
/// Canonical synthetic actor ID used by engine-driven World-Rule reflection turns.
pub const WORLD_RULE_ACTOR_ID: &str = "world_rule";
/// Canonical synthetic actor ID used by neutral World Sensory Stimulus turns.
pub const WORLD_STIMULUS_ACTOR_ID: &str = "world_stimulus";

/// Outcome of running [`HubEngine::sweep_goal_boards`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoalSweepOutcome {
    pub dispatches: Vec<DispatchInstruction>,
    pub completed_goal_ids: Vec<String>,
    pub failed_goal_ids: Vec<String>,
}

/// Outcome of running [`HubEngine::sweep_scheduled_tasks`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScheduleSweepOutcome {
    pub dispatched_task_ids: Vec<String>,
    pub dispatches: Vec<DispatchInstruction>,
}

/// Outcome of handling `op=207` (`ToolExecReq`) under the deterministic hard tool gate.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolExecOutcome {
    /// Allowed immediately (or already space-approved); returns `op=208` payload.
    Executed(ToolExecResPayload),
    /// Paused pending human approval; `op=401` and `op=404` already broadcast.
    PendingApproval(ApprovalPendingPayload),
}

/// Extended `op=207` outcome including any autonomous peer dispatches triggered by `khora.handoff`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolExecWithDispatches {
    pub outcome: ToolExecOutcome,
    pub dispatches: Vec<DispatchInstruction>,
}

/// Outcome of resolving a pending approval via `op=209` or `POST /v1/approvals/{approval_id}`.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalResolutionOutcome {
    pub approval_id: String,
    pub node_id: String,
    pub space_id: Option<String>,
    pub turn_id: String,
    pub decision: ApprovalDecision,
    pub tool_exec_res: ToolExecResPayload,
}

type StimulusCooldownKey = (String, Option<String>, u8);

#[derive(Debug, Clone, Copy, Default)]
struct DailyNodeConsumption {
    utc_day: i64,
    in_tokens: u64,
    uncached_in_tokens: u64,
    cached_in_tokens: u64,
    out_tokens: u64,
    turns: u64,
    total_latency_ms: u64,
}

impl DailyNodeConsumption {
    fn spent_tokens(self) -> u64 {
        self.uncached_in_tokens
            .saturating_add(self.cached_in_tokens)
            .saturating_add(self.out_tokens)
    }

    fn cost_usd(self, pricing: &NodePricing) -> f64 {
        estimate_usage_cost_usd_parts(
            self.uncached_in_tokens,
            self.cached_in_tokens,
            self.out_tokens,
            pricing,
        )
    }

    fn add_usage(&mut self, day: i64, usage: &UsageStats) {
        let uncached_in = compute_uncached_in_tokens(usage.in_tokens, usage.cached_in_tokens);
        if self.utc_day != day {
            *self = Self {
                utc_day: day,
                in_tokens: usage.in_tokens,
                uncached_in_tokens: uncached_in,
                cached_in_tokens: usage.cached_in_tokens,
                out_tokens: usage.out_tokens,
                turns: 1,
                total_latency_ms: usage.latency_ms,
            };
        } else {
            self.in_tokens = self.in_tokens.saturating_add(usage.in_tokens);
            self.uncached_in_tokens = self.uncached_in_tokens.saturating_add(uncached_in);
            self.cached_in_tokens = self.cached_in_tokens.saturating_add(usage.cached_in_tokens);
            self.out_tokens = self.out_tokens.saturating_add(usage.out_tokens);
            self.turns = self.turns.saturating_add(1);
            self.total_latency_ms = self.total_latency_ms.saturating_add(usage.latency_ms);
        }
    }
}

#[derive(Debug, Clone)]
struct InflightTurnUsage {
    node_id: String,
    usage: UsageStats,
    updated_at: i64,
}

fn has_nonzero_usage(usage: &UsageStats) -> bool {
    usage.in_tokens > 0 || usage.cached_in_tokens > 0 || usage.out_tokens > 0
}

fn merge_monotonic_usage(prev: &UsageStats, next: &UsageStats) -> UsageStats {
    UsageStats {
        in_tokens: prev.in_tokens.max(next.in_tokens),
        cached_in_tokens: prev.cached_in_tokens.max(next.cached_in_tokens),
        out_tokens: prev.out_tokens.max(next.out_tokens),
        latency_ms: prev.latency_ms.max(next.latency_ms),
    }
}

fn compute_uncached_in_tokens(in_tokens: u64, cached_in_tokens: u64) -> u64 {
    // Support both OpenAI-style inclusive prompt_tokens (`in_tokens >= cached_in_tokens`)
    // and Anthropic/CLI-style split usage (`in_tokens` = uncached input, `cached_in_tokens` = cache reads).
    if cached_in_tokens > in_tokens {
        in_tokens
    } else {
        in_tokens.saturating_sub(cached_in_tokens)
    }
}

fn compute_total_usage_tokens(in_tokens: u64, cached_in_tokens: u64, out_tokens: u64) -> u64 {
    compute_uncached_in_tokens(in_tokens, cached_in_tokens)
        .saturating_add(cached_in_tokens)
        .saturating_add(out_tokens)
}

fn estimate_usage_cost_usd_parts(
    uncached_in: u64,
    cached_in_tokens: u64,
    out_tokens: u64,
    pricing: &NodePricing,
) -> f64 {
    let in_rate = pricing.base_in_micros_per_1m as f64;
    let cached_rate = if pricing.base_cached_in_micros_per_1m > 0 {
        pricing.base_cached_in_micros_per_1m as f64
    } else {
        in_rate * 0.25
    };
    let out_rate = pricing.base_out_micros_per_1m as f64;
    let usd = (uncached_in as f64 * in_rate
        + cached_in_tokens as f64 * cached_rate
        + out_tokens as f64 * out_rate)
        / 1_000_000_000_000.0;
    (usd * 10_000.0).round() / 10_000.0
}

fn estimate_usage_cost_usd(
    in_tokens: u64,
    cached_in_tokens: u64,
    out_tokens: u64,
    pricing: &NodePricing,
) -> f64 {
    let uncached_in = compute_uncached_in_tokens(in_tokens, cached_in_tokens);
    estimate_usage_cost_usd_parts(uncached_in, cached_in_tokens, out_tokens, pricing)
}

fn skill_status_rank(status: &str) -> u8 {
    match status {
        "verified" => 0,
        "active" => 1,
        "needs_review" => 2,
        _ => 1,
    }
}

#[derive(Debug, Clone)]
struct RecentHandoffEdge {
    space_id: String,
    from_node_id: String,
    to_node_id: String,
    ts: i64,
}

const HANDOFF_LOOP_WINDOW_SECS: i64 = 600;
const HANDOFF_LOOP_PAIR_THRESHOLD: usize = 3;
const HANDOFF_LOOP_SPACE_THRESHOLD: usize = 6;
const HANDOFF_REMINDER_COOLDOWN_SECS: i64 = 60;

/// Thread-safe, transport-agnostic Khora Hub kernel with persistent WAL cognitive memory.
pub struct HubEngine {
    nodes: NodeRegistry,
    spaces: SpaceManager,
    events: EventBus,
    tools: ToolCatalog,
    approvals: ApprovalGate,
    flows: FlowRouter,
    execution: ExecutionTracker,
    reliability: ReliabilityLedger,
    security_boundary: SecurityBoundaryManager,
    memory: Arc<Mutex<SqliteMemoryStore>>,
    consolidator: Arc<dyn SleepConsolidator>,
    security_policies: Mutex<HashMap<String, SecurityPolicy>>,
    node_pricings: Mutex<HashMap<String, NodePricing>>,
    last_pulse_ts: Mutex<HashMap<String, i64>>,
    last_pulse_node_ts: Mutex<HashMap<String, i64>>,
    pulse_empty_streak: Mutex<HashMap<String, u32>>,
    last_pulse_output: Mutex<HashMap<String, String>>,
    last_consolidation_ts: Mutex<HashMap<String, i64>>,
    stimulus_cooldowns: Mutex<HashMap<StimulusCooldownKey, i64>>,
    reflection_cooldowns: Mutex<HashMap<String, i64>>,
    daily_consumption: Mutex<HashMap<String, DailyNodeConsumption>>,
    budget_overrides: Mutex<HashMap<String, i64>>,
    daily_cost_soft_usd: Mutex<f64>,
    daily_cost_hard_usd: Mutex<f64>,
    budget_warned_day: Mutex<Option<i64>>,
    budget_capped_day: Mutex<Option<i64>>,
    inflight_turn_usage: Mutex<HashMap<String, InflightTurnUsage>>,
    dispatch_weights: Mutex<HashMap<String, u16>>,
    recalled_skills_by_turn: Mutex<HashMap<String, Vec<String>>>,
    world_law_last_run: Mutex<HashMap<String, i64>>,
    recent_handoffs: Mutex<VecDeque<RecentHandoffEdge>>,
    handoff_reminder_cooldowns: Mutex<HashMap<String, i64>>,
    alerted_stalled_turns: Mutex<HashSet<String>>,
    pending_consolidation_jobs: Mutex<HashMap<String, PendingConsolidationJob>>,
    guest_policies: Mutex<HashMap<String, GuestSandboxPolicy>>,
    guest_hourly_turns: Mutex<HashMap<String, (i64, u32)>>,
    idempotent_post_lock: Mutex<()>,
    goal_sweep_lock: Mutex<()>,
    supervisor: Arc<dyn EngineSupervisor>,
    autonomy_paused: AtomicBool,
    require_independent_verify: AtomicBool,
    sensory_llm_dispatch: AtomicBool,
    strict_sleep_guard: AtomicBool,
    inject_ext_write_failure: AtomicBool,
    inject_ext_write_failure_key: Mutex<Option<String>>,
    schedule_seq: AtomicU64,
    goal_seq: AtomicU64,
    subtask_seq: AtomicU64,
    meeting_seq: AtomicU64,
    turn_seq: AtomicU64,
    event_seq: AtomicU64,
    heartbeat_interval_sec: u32,
    recall_token_budget: AtomicU32,
    max_history_turns: AtomicUsize,
    history_token_budget: AtomicU32,
}

impl fmt::Debug for HubEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubEngine")
            .field("heartbeat_interval_sec", &self.heartbeat_interval_sec)
            .field(
                "recall_token_budget",
                &self.recall_token_budget.load(Ordering::Relaxed),
            )
            .field(
                "max_history_turns",
                &self.max_history_turns.load(Ordering::Relaxed),
            )
            .field(
                "history_token_budget",
                &self.history_token_budget.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl HubEngine {
    /// Creates an in-memory SQLite-backed `HubEngine` (ideal for tests and ephemeral runs).
    pub fn new() -> Result<Self, ErrCode> {
        Self::with_event_bus(EventBus::default())
    }

    /// Creates an in-memory SQLite-backed `HubEngine` with a custom `EventBus`.
    pub fn with_event_bus(events: EventBus) -> Result<Self, ErrCode> {
        let store = SqliteMemoryStore::open_in_memory()?;
        Self::from_store(store, events)
    }

    /// Attaches a custom pluggable [`EngineSupervisor`] (e.g. a future `jev` model advisor).
    #[must_use]
    pub fn with_supervisor(mut self, supervisor: Arc<dyn EngineSupervisor>) -> Self {
        self.supervisor = supervisor;
        self
    }

    /// Creates a WAL-mode persistent SQLite-backed `HubEngine` at `path`.
    pub fn with_db_path(path: impl AsRef<Path>) -> Result<Self, ErrCode> {
        Self::with_db_path_and_bus(path, EventBus::default())
    }

    /// Creates a WAL-mode persistent SQLite-backed `HubEngine` at `path` with a custom `EventBus`.
    pub fn with_db_path_and_bus(path: impl AsRef<Path>, events: EventBus) -> Result<Self, ErrCode> {
        let store = SqliteMemoryStore::open_file(path)?;
        Self::from_store(store, events)
    }

    fn from_store(store: SqliteMemoryStore, events: EventBus) -> Result<Self, ErrCode> {
        let next_event_seq = store.max_event_seq()?.saturating_add(1);
        let engine = Self {
            nodes: NodeRegistry::new(),
            spaces: SpaceManager::new(),
            events,
            tools: ToolCatalog::new(),
            approvals: ApprovalGate::new(),
            flows: FlowRouter::new(),
            execution: ExecutionTracker::new(),
            reliability: ReliabilityLedger::new(),
            security_boundary: SecurityBoundaryManager::new(),
            memory: Arc::new(Mutex::new(store)),
            consolidator: Arc::new(RuleConsolidator::default()),
            security_policies: Mutex::new(HashMap::new()),
            node_pricings: Mutex::new(HashMap::new()),
            last_pulse_ts: Mutex::new(HashMap::new()),
            last_pulse_node_ts: Mutex::new(HashMap::new()),
            pulse_empty_streak: Mutex::new(HashMap::new()),
            last_pulse_output: Mutex::new(HashMap::new()),
            last_consolidation_ts: Mutex::new(HashMap::new()),
            stimulus_cooldowns: Mutex::new(HashMap::new()),
            reflection_cooldowns: Mutex::new(HashMap::new()),
            daily_consumption: Mutex::new(HashMap::new()),
            budget_overrides: Mutex::new(HashMap::new()),
            daily_cost_soft_usd: Mutex::new(0.0),
            daily_cost_hard_usd: Mutex::new(0.0),
            budget_warned_day: Mutex::new(None),
            budget_capped_day: Mutex::new(None),
            inflight_turn_usage: Mutex::new(HashMap::new()),
            dispatch_weights: Mutex::new(HashMap::new()),
            recalled_skills_by_turn: Mutex::new(HashMap::new()),
            world_law_last_run: Mutex::new(HashMap::new()),
            recent_handoffs: Mutex::new(VecDeque::new()),
            handoff_reminder_cooldowns: Mutex::new(HashMap::new()),
            alerted_stalled_turns: Mutex::new(HashSet::new()),
            pending_consolidation_jobs: Mutex::new(HashMap::new()),
            guest_policies: Mutex::new(HashMap::new()),
            guest_hourly_turns: Mutex::new(HashMap::new()),
            idempotent_post_lock: Mutex::new(()),
            goal_sweep_lock: Mutex::new(()),
            supervisor: Arc::new(DeterministicSupervisor::new(
                HANDOFF_LOOP_PAIR_THRESHOLD,
                HANDOFF_LOOP_SPACE_THRESHOLD,
            )),
            autonomy_paused: AtomicBool::new(false),
            require_independent_verify: AtomicBool::new(false),
            sensory_llm_dispatch: AtomicBool::new(true),
            strict_sleep_guard: AtomicBool::new(false),
            inject_ext_write_failure: AtomicBool::new(false),
            inject_ext_write_failure_key: Mutex::new(None),
            schedule_seq: AtomicU64::new(1),
            goal_seq: AtomicU64::new(1),
            subtask_seq: AtomicU64::new(1),
            meeting_seq: AtomicU64::new(1),
            turn_seq: AtomicU64::new(1),
            event_seq: AtomicU64::new(next_event_seq),
            heartbeat_interval_sec: DEFAULT_HEARTBEAT_INTERVAL_SEC,
            recall_token_budget: AtomicU32::new(DEFAULT_RECALL_TOKEN_BUDGET),
            max_history_turns: AtomicUsize::new(DEFAULT_MAX_HISTORY_TURNS),
            history_token_budget: AtomicU32::new(DEFAULT_HISTORY_TOKEN_BUDGET),
        };
        engine.register_builtin_world_tools()?;
        engine.hydrate_from_store()?;
        if let Ok(doc) = engine.get_ext_doc(WORLD_GUARDRAILS_EXT_NS, "default") {
            if let Some(paused) = doc.data.get("autonomy_paused").and_then(Value::as_bool) {
                engine.autonomy_paused.store(paused, Ordering::Relaxed);
            }
            if let Some(req_verify) = doc
                .data
                .get("require_independent_verify")
                .and_then(Value::as_bool)
            {
                engine
                    .require_independent_verify
                    .store(req_verify, Ordering::Relaxed);
            }
            if let Some(sensory_enabled) = doc
                .data
                .get("sensory_llm_dispatch")
                .and_then(Value::as_bool)
            {
                engine
                    .sensory_llm_dispatch
                    .store(sensory_enabled, Ordering::Relaxed);
            }
            if let Some(strict_sleep) = doc.data.get("strict_sleep_guard").and_then(Value::as_bool)
            {
                engine
                    .strict_sleep_guard
                    .store(strict_sleep, Ordering::Relaxed);
            }
            if let Some(obj) = doc.data.get("budget_overrides").and_then(Value::as_object)
                && let Ok(mut guard) = engine.budget_overrides.lock()
            {
                let today = current_unix_ts() / 86_400;
                for (nid, day_val) in obj {
                    if let Some(day) = day_val.as_i64()
                        && day >= today
                    {
                        guard.insert(nid.clone(), day);
                    }
                }
            }
            if let Some(soft) = doc
                .data
                .get("daily_cost_soft_usd")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
                && let Ok(mut guard) = engine.daily_cost_soft_usd.lock()
            {
                *guard = soft;
            }
            if let Some(hard) = doc
                .data
                .get("daily_cost_hard_usd")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v > 0.0)
                && let Ok(mut guard) = engine.daily_cost_hard_usd.lock()
            {
                *guard = hard;
            }
            if let Some(obj) = doc.data.get("dispatch_weights").and_then(Value::as_object)
                && let Ok(mut guard) = engine.dispatch_weights.lock()
            {
                for (nid, w_val) in obj {
                    if let Some(w) = w_val.as_u64() {
                        guard.insert(nid.clone(), u16::try_from(w.min(200)).unwrap_or(200));
                    }
                }
            }
        }
        Ok(engine)
    }

    fn register_builtin_world_tools(&self) -> Result<(), ErrCode> {
        self.tools.register_tool(
            WORLD_TOOL_HANDOFF,
            json!({
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["target_node_id", "content"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SPACE_POST,
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["content"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_MEM_SEARCH,
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "scopes": {
                        "type": "array",
                        "items": { "type": "integer", "minimum": 0, "maximum": 2 }
                    },
                    "space_id": { "type": "string" },
                    "max_tokens": { "type": "integer", "minimum": 1 }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_MEM_WRITE,
            json!({
                "type": "object",
                "properties": {
                    "mem_scope": { "type": "integer", "minimum": 0, "maximum": 2 },
                    "space_id": { "type": "string" },
                    "summary": { "type": "string" },
                    "entity_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "importance": { "type": "number", "minimum": 0.0, "maximum": 1.0 }
                },
                "required": ["mem_scope", "summary", "importance"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SCHEDULE_TASK,
            json!({
                "type": "object",
                "properties": {
                    "owner_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "content": { "type": "string" },
                    "start_at_ts": { "type": "integer" },
                    "delay_sec": { "type": "integer", "minimum": 0 },
                    "repeat_interval_sec": { "type": "integer", "minimum": 0 }
                },
                "required": ["content"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SCHEDULE_LIST,
            json!({
                "type": "object",
                "properties": {
                    "owner_node_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "include_disabled": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SCHEDULE_UPDATE,
            json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "minLength": 1 },
                    "enabled": { "type": "boolean" },
                    "start_at_ts": { "type": "integer" },
                    "delay_sec": { "type": "integer", "minimum": 0 },
                    "repeat_interval_sec": { "type": "integer", "minimum": 0 },
                    "content": { "type": "string" },
                    "owner_node_id": { "type": "string" }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SCHEDULE_CANCEL,
            json!({
                "type": "object",
                "properties": {
                    "task_id": { "type": "string", "minLength": 1 }
                },
                "required": ["task_id"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_WORLD_OBSERVE,
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_MOVE_SPACE,
            json!({
                "type": "object",
                "properties": {
                    "target_space_id": { "type": "string" },
                    "leave_space_id": { "type": "string" },
                    "stay_in_current": { "type": "boolean" }
                },
                "required": ["target_space_id"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_CONVENE_MEETING,
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "topic": { "type": "string" },
                    "participant_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "agenda": { "type": "string" },
                    "standards": { "type": "string" }
                },
                "required": ["topic", "participant_ids"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_DISMISS_MEETING,
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "participant_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "dismiss_all": { "type": "boolean" },
                    "summary": { "type": "string" }
                },
                "required": ["space_id"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SPEAK,
            json!({
                "type": "object",
                "properties": {
                    "space_id": { "type": "string" },
                    "content": { "type": "string" },
                    "mention_node_id": { "type": "string" },
                    "mention_node_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "expect_reply": { "type": "boolean" }
                },
                "required": ["content"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_UPDATE_RELATION,
            json!({
                "type": "object",
                "properties": {
                    "target_node_id": { "type": "string" },
                    "impression": { "type": "string" },
                    "affinity": { "type": "number", "minimum": -1.0, "maximum": 1.0 },
                    "affinity_delta": { "type": "number", "minimum": -0.5, "maximum": 0.5 }
                },
                "required": ["target_node_id", "impression"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_GOAL_CREATE,
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "space_id": { "type": "string" },
                    "objective": { "type": "string" },
                    "acceptance_criteria": { "type": "string" },
                    "max_retries": { "type": "integer", "minimum": 0, "maximum": 5 }
                },
                "required": ["objective"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_GOAL_ADD_SUBTASK,
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "subtask_id": { "type": "string" },
                    "owner_node_id": { "type": "string" },
                    "verifier_node_id": { "type": "string" },
                    "depends_on": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "required_caps": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "resource_locks": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "reasoning_effort": { "type": "integer", "minimum": 0, "maximum": 5 },
                    "content": { "type": "string" },
                    "max_retries": { "type": "integer", "minimum": 0, "maximum": 5 }
                },
                "required": ["goal_id", "content"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_GOAL_STATUS,
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string" },
                    "space_id": { "type": "string" }
                },
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SUBTASK_COMPLETE,
            json!({
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string" },
                    "ok": { "type": "boolean" },
                    "summary": { "type": "string" }
                },
                "required": ["subtask_id", "summary"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SUBTASK_VERIFY,
            json!({
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string" },
                    "approved": { "type": "boolean" },
                    "feedback": { "type": "string" }
                },
                "required": ["subtask_id", "approved"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_SUBTASK_YIELD,
            json!({
                "type": "object",
                "properties": {
                    "subtask_id": { "type": "string", "minLength": 1 },
                    "wait_reason": { "type": "string", "minLength": 1, "maxLength": 320 },
                    "resume_after_sec": { "type": "integer", "minimum": 15, "maximum": 86400 },
                    "checkpoint": { "type": "string", "maxLength": 2000 },
                    "hold_locks": { "type": "boolean" }
                },
                "required": ["subtask_id", "wait_reason"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_INNER_THOUGHT,
            json!({
                "type": "object",
                "properties": {
                    "thought": { "type": "string" },
                    "mood": { "type": "string" }
                },
                "required": ["thought"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_STEP_ASIDE,
            json!({
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["left", "right", "auto"] },
                    "away_from_node_id": { "type": "string" },
                    "reason": { "type": "string" }
                },
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_EXPRESS_ACTION,
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "minLength": 1, "maxLength": 48 },
                    "zone_id": { "type": "string", "maxLength": 64 },
                    "room_id": { "type": "string", "maxLength": 64 },
                    "caption": { "type": "string", "maxLength": 160 },
                    "duration_sec": { "type": "integer", "minimum": 2, "maximum": 60 }
                },
                "required": ["action"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_EVOLVE_SELF,
            json!({
                "type": "object",
                "properties": {
                    "proposed_essence": { "type": "string", "minLength": 1, "maxLength": 1000 },
                    "capability_note": { "type": "string", "maxLength": 400 },
                    "source_card_ids": {
                        "type": "array",
                        "items": { "type": "string" }
                    },
                    "rationale": { "type": "string", "maxLength": 300 },
                    "auto_apply": { "type": "boolean", "default": true }
                },
                "required": ["proposed_essence"],
                "additionalProperties": false
            }),
        )?;
        self.tools.register_tool(
            WORLD_TOOL_NOTIFY_HUMAN,
            json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "minLength": 1, "maxLength": 120 },
                    "message": { "type": "string", "minLength": 1, "maxLength": 1200 },
                    "urgency": { "type": "string", "enum": ["info", "attention", "urgent"] },
                    "artifact_id": { "type": "string", "maxLength": 64 }
                },
                "required": ["title", "message"],
                "additionalProperties": false
            }),
        )?;
        Ok(())
    }

    /// Hydrates persisted `nodes_state`, `spaces_state`, and `flow_edges` from SQLite into memory.
    ///
    /// Non-offboarded nodes safely boot in `LifecycleState::Offline (1)` with `ReasonCode::Normal (0)`
    /// (preserving `meta_version`, `core_payload`, `feature_flags`, `contract`, `empirical`, `metrics`,
    /// and `metric_rules`), while persisted `LifecycleState::Offboarded (6)` nodes stay permanently offboarded.
    pub fn hydrate_from_store(&self) -> Result<(), ErrCode> {
        let (nodes, spaces, flows, policies) = {
            let store = self.lock_memory()?;
            (
                store.load_all_node_metas()?,
                store.load_all_spaces()?,
                store.load_all_flow_edges()?,
                store.load_all_node_policies()?,
            )
        };

        for (node_id, security, pricing) in policies {
            if let Some(pol) = security
                && let Ok(mut guard) = self.security_policies.lock()
            {
                guard.insert(node_id.clone(), pol);
            }
            if let Some(price) = pricing
                && let Ok(mut guard) = self.node_pricings.lock()
            {
                guard.insert(node_id, price);
            }
        }

        for mut meta in nodes {
            if meta.lifecycle_state != LifecycleState::Offboarded {
                meta.lifecycle_state = LifecycleState::Offline;
                meta.reason_code = ReasonCode::Normal;
            }
            self.nodes.upsert_profile(meta)?;
        }

        for space in spaces {
            self.spaces.create_space(space)?;
        }

        for edge in flows {
            self.flows.register_flow(edge)?;
        }

        // Hydrate today's UTC local consumption ledger from persisted TurnDone events so restarts
        // never reset daily token/cost visibility or budget circuit breakers.
        let now_ts = current_unix_ts();
        let today = now_ts / 86_400;
        let day_start_ts = today.saturating_mul(86_400);
        let usage_rows = {
            let store = self.lock_memory()?;
            store.load_turn_usage_events(day_start_ts, now_ts.saturating_add(86_400))?
        };
        for (actor_id, ts, usage) in usage_rows {
            if (ts / 86_400) == today {
                self.record_daily_node_usage(&actor_id, &usage, ts);
            }
        }

        // Hydrate P0-1/P0-2/P0-3 durable reliability & security boundary ledgers from SQLite.
        self.hydrate_reliability_and_security_ledgers();

        Ok(())
    }

    /// Replaces the sleep consolidation backend (e.g. with a custom cheap LLM consolidator).
    #[must_use]
    pub fn with_consolidator(mut self, consolidator: Arc<dyn SleepConsolidator>) -> Self {
        self.consolidator = consolidator;
        self
    }

    /// Attaches an optional semantic embedding provider to the underlying SQLite memory store.
    pub fn with_embedder(self, embedder: Arc<dyn EmbeddingProvider>) -> Result<Self, ErrCode> {
        {
            let mut store = self.lock_memory()?;
            store.set_embedder(Some(embedder));
        }
        Ok(self)
    }

    /// Optionally attaches [`OpenAiCompatEmbedder`] (`KHORA_EMBEDDING_*`) and/or
    /// [`OpenAiCompatConsolidator`] (`KHORA_CONSOLIDATOR_*`) when configured via environment.
    ///
    /// When neither is configured, preserves the 0-Token default (`embedder = None`, `RuleConsolidator`).
    pub fn configure_semantic_from_env(mut self) -> Result<Self, ErrCode> {
        if let Some(embedder) = OpenAiCompatEmbedder::from_env()? {
            self = self.with_embedder(Arc::new(embedder))?;
        }
        if let Some(consolidator) = OpenAiCompatConsolidator::from_env()? {
            self.consolidator = Arc::new(consolidator);
        }
        Ok(self)
    }

    #[must_use]
    pub fn nodes(&self) -> &NodeRegistry {
        &self.nodes
    }

    #[must_use]
    pub fn spaces(&self) -> &SpaceManager {
        &self.spaces
    }

    #[must_use]
    pub fn events(&self) -> &EventBus {
        &self.events
    }

    #[must_use]
    pub fn tools(&self) -> &ToolCatalog {
        &self.tools
    }

    #[must_use]
    pub fn approvals(&self) -> &ApprovalGate {
        &self.approvals
    }

    #[must_use]
    pub fn flows(&self) -> &FlowRouter {
        &self.flows
    }

    #[must_use]
    pub fn memory(&self) -> &Arc<Mutex<SqliteMemoryStore>> {
        &self.memory
    }

    #[must_use]
    pub fn recall_token_budget(&self) -> u32 {
        self.recall_token_budget.load(Ordering::Relaxed)
    }

    pub fn set_recall_token_budget(&self, budget: u32) {
        self.recall_token_budget.store(budget, Ordering::Relaxed);
    }

    #[must_use]
    pub fn max_history_turns(&self) -> usize {
        self.max_history_turns.load(Ordering::Relaxed)
    }

    pub fn set_max_history_turns(&self, max_turns: usize) {
        self.max_history_turns.store(max_turns, Ordering::Relaxed);
    }

    #[must_use]
    pub fn history_token_budget(&self) -> u32 {
        self.history_token_budget.load(Ordering::Relaxed)
    }

    pub fn set_history_token_budget(&self, budget: u32) {
        self.history_token_budget.store(budget, Ordering::Relaxed);
    }

    /// Pre-loads or updates a node profile (`NodeMeta`) and persists it to SQLite.
    pub fn upsert_node_meta(&self, mut meta: NodeMeta) -> Result<(), ErrCode> {
        meta.capability_note = crate::node_registry::sanitize_capability_note(meta.capability_note);
        self.nodes.upsert_profile(meta.clone())?;
        self.persist_node_meta(&meta, current_unix_ts())
    }

    /// Registers or replaces a directed auto-handoff flow rule and persists it to SQLite.
    pub fn register_flow(&self, edge: FlowEdge) -> Result<FlowEdge, ErrCode> {
        let saved = self.flows.register_flow(edge)?;
        self.persist_flow_edge(&saved, current_unix_ts())?;
        Ok(saved)
    }

    /// Lists registered flow rules, optionally filtered by `space_id`.
    pub fn list_flows(&self, space_id: Option<&str>) -> Result<Vec<FlowEdge>, ErrCode> {
        self.flows.list_flows(space_id)
    }

    /// Deletes a registered flow rule by `flow_id` and removes it from SQLite.
    pub fn delete_flow(&self, flow_id: &str) -> Result<bool, ErrCode> {
        let deleted = self.flows.delete_flow(flow_id)?;
        let store = self.lock_memory()?;
        let _ = store.delete_flow_edge(flow_id)?;
        Ok(deleted)
    }

    /// Upserts an opaque external JSON document under `(namespace, key)`, persists to SQLite,
    /// and broadcasts a lightweight `op=406` (`ExtDocBroadcast`) invalidation frame.
    pub fn put_ext_doc(
        &self,
        namespace: &str,
        key: &str,
        data: serde_json::Value,
        now_ts: i64,
    ) -> Result<ExtDocument, ErrCode> {
        validate_ext_ident(namespace)?;
        validate_ext_ident(key)?;
        let doc = {
            let store = self.lock_memory()?;
            store.put_ext_doc(namespace, key, &data, now_ts)?
        };
        self.events.publish_ext_doc_delta(ExtDocDeltaPayload {
            namespace: doc.namespace.clone(),
            key: doc.key.clone(),
            version: doc.version,
            deleted: false,
        });
        Ok(doc)
    }

    /// Explicitly wakes a `Sleeping(5)` node into `Idle(2)` (`ReasonCode::EventWake = 102`),
    /// broadcasts `op=401`, and appends an audit event log record. If the node is already
    /// `Idle(2)` or `Busy(3)`, returns its current metadata idempotently.
    pub fn wake_sleeping_node(&self, node_id: &str, now_ts: i64) -> Result<NodeMeta, ErrCode> {
        let Some(rec) = self.nodes.get_node(node_id)? else {
            return Err(ErrCode::NodeNotFound);
        };
        if matches!(
            rec.meta.lifecycle_state,
            LifecycleState::Idle | LifecycleState::Busy
        ) {
            return Ok(rec.meta);
        }
        let (woken_meta, wake_change) = self.nodes.wake_node(node_id, None, now_ts)?;
        self.execution.on_node_wake(node_id, now_ts);
        let _ = self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            RECOVERY_AUDIT_EXT_KEY,
            self.build_recovery_state_ext_doc(now_ts),
            now_ts,
        );
        let log_payload = serde_json::to_value(&wake_change).map_err(|_| ErrCode::InternalError)?;
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: node_id.to_string(),
            op: OpCode::NodeStateChange,
            payload: log_payload,
            ts: now_ts,
        })?;
        self.events.publish_node_state(wake_change);
        let _ = self.persist_node_meta(&woken_meta, now_ts);
        Ok(woken_meta)
    }

    /// Force-recovers a connected `Blocked (4)` (e.g. after topping up external API balance from
    /// `ReasonCode::QuotaExhausted (201)`) or `Sleeping (5)` node back to `Idle (2)` without
    /// restarting its local adapter script, then sweeps active Goal boards.
    pub fn recover_blocked_node(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<(NodeMeta, GoalSweepOutcome), ErrCode> {
        let (meta, change) = self.nodes.recover_node(node_id, now_ts)?;
        let log_payload = serde_json::to_value(&change).map_err(|_| ErrCode::InternalError)?;
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: node_id.to_string(),
            op: OpCode::NodeStateChange,
            payload: log_payload,
            ts: now_ts,
        })?;
        self.events.publish_node_state(change);
        let _ = self.persist_node_meta(&meta, now_ts);
        if let Ok(mut guard) = self.pulse_empty_streak.lock() {
            guard.remove(node_id);
        }
        let sweep = self.sweep_goal_boards(now_ts).unwrap_or_default();
        Ok((meta, sweep))
    }

    /// Fetches an opaque external JSON document by `(namespace, key)`, returning
    /// `ErrCode::ExtDocNotFound (4003)` when missing.
    pub fn get_ext_doc(&self, namespace: &str, key: &str) -> Result<ExtDocument, ErrCode> {
        validate_ext_ident(namespace)?;
        validate_ext_ident(key)?;
        let store = self.lock_memory()?;
        store
            .get_ext_doc(namespace, key)?
            .ok_or(ErrCode::ExtDocNotFound)
    }

    /// Lists all opaque external JSON documents within `namespace` in deterministic key order.
    pub fn list_ext_docs(&self, namespace: &str) -> Result<Vec<ExtDocument>, ErrCode> {
        validate_ext_ident(namespace)?;
        let store = self.lock_memory()?;
        store.list_ext_docs(namespace)
    }

    /// Deletes an opaque external JSON document by `(namespace, key)` and broadcasts `op=406`
    /// (`deleted = true`) when a row was removed.
    pub fn delete_ext_doc(&self, namespace: &str, key: &str) -> Result<bool, ErrCode> {
        validate_ext_ident(namespace)?;
        validate_ext_ident(key)?;
        let removed_version = {
            let store = self.lock_memory()?;
            let existing = store.get_ext_doc(namespace, key)?;
            let deleted = store.delete_ext_doc(namespace, key)?;
            if deleted {
                Some(existing.map_or(0, |doc| doc.version))
            } else {
                None
            }
        };
        if let Some(version) = removed_version {
            self.events.publish_ext_doc_delta(ExtDocDeltaPayload {
                namespace: namespace.to_string(),
                key: key.to_string(),
                version,
                deleted: true,
            });
            return Ok(true);
        }
        Ok(false)
    }

    /// Returns live SQLite storage telemetry (file size, freelist, table row counts, top ext namespaces).
    pub fn storage_stats(&self) -> Result<StorageStats, ErrCode> {
        let store = self.lock_memory()?;
        store.storage_stats()
    }

    /// Loads the persisted `StorageRetentionPolicy` from `world.retention/policy` (or defaults).
    pub fn get_retention_policy(&self) -> StorageRetentionPolicy {
        self.get_ext_doc(WORLD_RETENTION_EXT_NS, "policy")
            .ok()
            .and_then(|doc| serde_json::from_value::<StorageRetentionPolicy>(doc.data).ok())
            .unwrap_or_default()
    }

    /// Persists an updated `StorageRetentionPolicy` into `world.retention/policy`.
    pub fn set_retention_policy(
        &self,
        policy: StorageRetentionPolicy,
        now_ts: i64,
    ) -> Result<StorageRetentionPolicy, ErrCode> {
        let data = serde_json::to_value(&policy).map_err(|_| ErrCode::InvalidPayload)?;
        let _ = self.put_ext_doc(WORLD_RETENTION_EXT_NS, "policy", data, now_ts)?;
        Ok(policy)
    }

    /// Runs a 0-Token storage retention & garbage-collection sweep using the active policy.
    /// Automatically protects artifact keys linked to active (`InProgress` / `Active`) goals.
    pub fn prune_storage(
        &self,
        now_ts: i64,
        vacuum: bool,
    ) -> Result<StoragePruneReport, ErrCode> {
        let policy = self.get_retention_policy();
        let mut protected_keys = HashSet::new();
        {
            let store = self.lock_memory()?;
            if let Ok(goals) = store.list_goals(None) {
                for g in goals.into_iter().filter(|g| g.status == GoalStatus::Active) {
                    let gid = g.goal_id;
                    if let Ok(docs) = store.list_ext_docs(WORLD_ARTIFACTS_EXT_NS) {
                        for doc in docs {
                            if doc.data.get("goal_id").and_then(Value::as_str) == Some(gid.as_str())
                            {
                                protected_keys.insert(doc.key);
                            }
                        }
                    }
                    if let Ok(docs) = store.list_ext_docs(WORLD_SUBTASK_PROGRESS_EXT_NS) {
                        for doc in docs {
                            if doc.data.get("goal_id").and_then(Value::as_str) == Some(gid.as_str())
                            {
                                protected_keys.insert(doc.key);
                            }
                        }
                    }
                }
            }
        }
        let report = {
            let mut store = self.lock_memory()?;
            store.prune_storage(&policy, now_ts, &protected_keys, vacuum)?
        };
        if let Ok(val) = serde_json::to_value(&report) {
            let _ = self.put_ext_doc(WORLD_RETENTION_EXT_NS, "last_report", val, now_ts);
        }
        Ok(report)
    }

    /// Permanently deletes a goal and all its subtasks.
    /// Refuses deleting an `Active` goal unless `force == true`.
    pub fn delete_goal(&self, goal_id: &str, force: bool) -> Result<bool, ErrCode> {
        let store = self.lock_memory()?;
        let Some(goal) = store.get_goal(goal_id)? else {
            return Ok(false);
        };
        if goal.status == GoalStatus::Active && !force {
            return Err(ErrCode::InvalidPayload);
        }
        store.delete_goal(goal_id)
    }

    /// Permanently removes a non-busy node (e.g. expired/deleted guest node or offboarded node)
    /// from in-memory registries and SQLite persistence tables.
    pub fn purge_node(&self, node_id: &str) -> Result<bool, ErrCode> {
        if let Some(rec) = self.nodes.get_node(node_id)?
            && rec.meta.lifecycle_state == LifecycleState::Busy
        {
            return Err(ErrCode::InvalidPayload);
        }
        self.remove_guest_policy(node_id);
        let _ = self.set_node_display_name(node_id, None, 0);
        let removed_mem = self.nodes.remove_node(node_id)?;
        let removed_db = {
            let store = self.lock_memory()?;
            store.delete_node_state(node_id)?
        };
        Ok(removed_mem || removed_db)
    }

    fn lock_memory(&self) -> Result<MutexGuard<'_, SqliteMemoryStore>, ErrCode> {
        self.memory.lock().map_err(|_| ErrCode::InternalError)
    }

    fn persist_node_meta(&self, meta: &NodeMeta, now_ts: i64) -> Result<(), ErrCode> {
        let store = self.lock_memory()?;
        store.save_node_meta(meta, now_ts)
    }

    fn persist_node_by_id(&self, node_id: &str, now_ts: i64) -> Result<(), ErrCode> {
        if let Some(record) = self.nodes.get_node(node_id)? {
            self.persist_node_meta(&record.meta, now_ts)?;
        }
        Ok(())
    }

    fn persist_space(&self, space: &Space, now_ts: i64) -> Result<(), ErrCode> {
        let store = self.lock_memory()?;
        store.save_space(space, now_ts)
    }

    fn persist_space_by_id(&self, space_id: &str, now_ts: i64) -> Result<(), ErrCode> {
        if let Some(space) = self.spaces.get_space(space_id)? {
            self.persist_space(&space, now_ts)?;
        }
        Ok(())
    }

    fn persist_flow_edge(&self, edge: &FlowEdge, now_ts: i64) -> Result<(), ErrCode> {
        let store = self.lock_memory()?;
        store.save_flow_edge(edge, now_ts)
    }

    fn next_event_id(&self) -> String {
        format!("e_{}", self.event_seq.fetch_add(1, Ordering::Relaxed))
    }

    fn append_event_log(&self, record: &EventLogRecord) -> Result<(), ErrCode> {
        let mut store = self.lock_memory()?;
        store.append_event(record)
    }

    /// Polls persisted 0-Token events from `event_log`.
    pub fn poll_events(
        &self,
        space_id: Option<&str>,
        after_event_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        let store = self.lock_memory()?;
        store.poll_events(space_id, after_event_id, limit)
    }

    /// Loads the latest dialogue events (`ClientInput` & `TurnDone`) in chronological order,
    /// excluding engine infrastructure service records (`sys_*`).
    pub fn recent_dialogue_events(
        &self,
        space_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        let store = self.lock_memory()?;
        store.load_recent_dialogue_events(space_id, limit)
    }

    /// Loads up to `limit` newest events since `since_ts` in chronological order.
    pub fn recent_events_since(
        &self,
        since_ts: i64,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        let store = self.lock_memory()?;
        store.load_events_since(since_ts, limit)
    }

    /// Queries node-scoped `event_log` records in reverse chronological (`seq_id DESC`) order.
    pub fn query_node_records(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        ops: Option<&[u16]>,
        before_seq: Option<i64>,
        limit: usize,
    ) -> Result<NodeRecordsResponse, ErrCode> {
        let store = self.lock_memory()?;
        store.query_node_records(node_id, space_id, ops, before_seq, limit)
    }

    /// Runs a 0-Token mathematical decay sweep over all non-pinned memory cards.
    pub fn run_memory_decay_sweep(&self, now_ts: i64, cfg: DecayConfig) -> Result<u32, ErrCode> {
        let mut store = self.lock_memory()?;
        store.run_decay_sweep(now_ts, cfg)
    }

    /// Sweeps nodes in `Idle(2)`, `Busy(3)`, or `Blocked(4)` whose heartbeat has timed out
    /// (`now_ts - last_heartbeat_ts > timeout_secs`), transitioning them to `Offline(1)` with
    /// `ReasonCode::HeartbeatTimeout (302)`, suspending/handing off pending turns to peers with
    /// matching `cap_codes`, persisting `event_log`, and broadcasting `op=401`.
    pub fn sweep_heartbeat_timeouts_with_handoffs(
        &self,
        now_ts: i64,
        timeout_secs: u64,
    ) -> Result<HeartbeatSweepOutcome, ErrCode> {
        let outcomes = self.nodes.sweep_heartbeat_timeouts(now_ts, timeout_secs)?;
        let mut state_changes = Vec::with_capacity(outcomes.len());
        let mut suspended_turns = Vec::new();
        let mut handoff_dispatches = Vec::new();

        for outcome in outcomes {
            let change = outcome.broadcast.clone();
            let stop = self.finalize_state_transition(outcome, now_ts)?;
            state_changes.push(change);
            suspended_turns.extend(stop.suspended_turns);
            handoff_dispatches.extend(stop.handoff_dispatches);
        }

        Ok(HeartbeatSweepOutcome {
            state_changes,
            suspended_turns,
            handoff_dispatches,
        })
    }

    /// Deterministic heartbeat watchdog sweep returning transitioned `StateChangePayload`s (`reason_code=302`).
    pub fn sweep_heartbeat_timeouts(
        &self,
        now_ts: i64,
        timeout_secs: u64,
    ) -> Result<Vec<StateChangePayload>, ErrCode> {
        let outcome = self.sweep_heartbeat_timeouts_with_handoffs(now_ts, timeout_secs)?;
        Ok(outcome.state_changes)
    }

    /// Sweeps idle nodes with `FeatureFlags::AUTO_SLEEP` and `idle_sleep_sec > 0` whose idle
    /// duration reached `idle_sleep_sec`, transitioning `Idle(2) -> Sleeping(5)` (`ReasonCode::IdleTimeout = 101`),
    /// persisting `event_log`, broadcasting `op=401`, and triggering sleep consolidation for nodes with Bit 4 enabled.
    pub fn sweep_idle_sleep(&self, now_ts: i64) -> Result<Vec<StateChangePayload>, ErrCode> {
        let changes = self.nodes.sweep_idle_sleep(now_ts)?;
        for change in &changes {
            let payload = serde_json::to_value(change).map_err(|_| ErrCode::InternalError)?;
            self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: change.space_id.clone(),
                actor_id: change.node_id.clone(),
                op: OpCode::NodeStateChange,
                payload,
                ts: now_ts,
            })?;
            self.events.publish_node_state(change.clone());
            self.on_node_entered_sleep(&change.node_id, now_ts)?;
        }
        Ok(changes)
    }

    /// Persists and activates a node's [`SecurityPolicy`] (default/admin policy) and builds an
    /// optional `op=105` [`MetaSyncPayload`] to hot-push the updated tier to the live node/adapter.
    pub fn set_node_security_policy(
        &self,
        node_id: &str,
        policy: SecurityPolicy,
        now_ts: i64,
    ) -> Result<(SecurityPolicy, Option<MetaSyncPayload>), ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        {
            let mut store = self.lock_memory()?;
            store.upsert_node_security_policy(node_id, &policy, now_ts)?;
        }
        {
            let mut guard = self
                .security_policies
                .lock()
                .map_err(|_| ErrCode::InternalError)?;
            guard.insert(node_id.to_string(), policy.clone());
        }

        let sync = if let Some(rec) = self.nodes.get_node(node_id)?
            && rec.meta.lifecycle_state != LifecycleState::Offboarded
        {
            Some(MetaSyncPayload {
                node_id: rec.meta.node_id,
                meta_version: rec.meta.meta_version,
                feature_flags: rec.meta.feature_flags,
                core_payload: None,
                tool_stubs: Vec::new(),
                security_policy: Some(policy.clone()),
                runtime_control: rec.meta.runtime_control,
                capability_note: rec.meta.capability_note,
            })
        } else {
            None
        };
        Ok((policy, sync))
    }

    /// Returns a node's effective [`SecurityPolicy`] (defaults to `SecurityTier::RequireApproval`).
    pub fn get_node_security_policy(&self, node_id: &str) -> Result<SecurityPolicy, ErrCode> {
        let guard = self
            .security_policies
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        Ok(guard.get(node_id).cloned().unwrap_or_default())
    }

    /// Persists and activates a node's [`NodePricing`] rate card (base rates + optional time-of-day
    /// discount/surge windows). Pure pricing: never restricts node availability at any hour.
    pub fn set_node_pricing(
        &self,
        node_id: &str,
        pricing: NodePricing,
        now_ts: i64,
    ) -> Result<NodePricing, ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        {
            let mut store = self.lock_memory()?;
            store.upsert_node_pricing(node_id, &pricing, now_ts)?;
        }
        let mut guard = self
            .node_pricings
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        guard.insert(node_id.to_string(), pricing.clone());
        Ok(pricing)
    }

    /// Registers or updates an engine-enforced [`GuestSandboxPolicy`] for a guest node.
    pub fn set_guest_policy(&self, node_id: &str, policy: GuestSandboxPolicy) {
        if let Ok(mut map) = self.guest_policies.lock() {
            map.insert(node_id.to_string(), policy);
        }
    }

    /// Removes any guest sandbox policy bound to `node_id`.
    pub fn remove_guest_policy(&self, node_id: &str) {
        if let Ok(mut map) = self.guest_policies.lock() {
            map.remove(node_id);
        }
    }

    /// Returns the active [`GuestSandboxPolicy`] for `node_id`, if it is a guest node.
    #[must_use]
    pub fn get_guest_policy(&self, node_id: &str) -> Option<GuestSandboxPolicy> {
        self.guest_policies
            .lock()
            .ok()
            .and_then(|m| m.get(node_id).cloned())
    }

    /// Returns how many turns `node_id` has consumed in the current UTC hour bucket.
    #[must_use]
    pub fn guest_hourly_turns_used(&self, node_id: &str, now_ts: i64) -> u32 {
        let hour_bucket = now_ts.div_euclid(3_600);
        self.guest_hourly_turns
            .lock()
            .ok()
            .and_then(|m| m.get(node_id).copied())
            .filter(|(b, _)| *b == hour_bucket)
            .map_or(0, |(_, count)| count)
    }

    /// Checks and consumes 1 turn from a guest node's hourly interaction quota.
    pub fn consume_guest_turn_quota(&self, node_id: &str, now_ts: i64) -> Result<u32, ErrCode> {
        let Some(policy) = self.get_guest_policy(node_id) else {
            return Ok(0);
        };
        if policy.expires_at > 0 && now_ts >= policy.expires_at {
            return Err(ErrCode::AuthInvalid);
        }
        if policy.max_turns_per_hour == 0 {
            return Ok(0);
        }
        let hour_bucket = now_ts.div_euclid(3_600);
        let mut map = self
            .guest_hourly_turns
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let entry = map.entry(node_id.to_string()).or_insert((hour_bucket, 0));
        if entry.0 != hour_bucket {
            *entry = (hour_bucket, 0);
        }
        if entry.1 >= policy.max_turns_per_hour {
            return Err(ErrCode::MaxTurnsExceeded);
        }
        entry.1 = entry.1.saturating_add(1);
        Ok(entry.1)
    }

    /// Enforces engine-level guest sandbox rules on every native world tool invocation.
    fn enforce_guest_tool_policy(
        &self,
        node_id: &str,
        tool_id: &str,
        active_space_id: Option<&str>,
        args: &Value,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let Some(policy) = self.get_guest_policy(node_id) else {
            return Ok(());
        };
        if policy.expires_at > 0 && now_ts >= policy.expires_at {
            return Err(ErrCode::AuthInvalid);
        }
        if !policy.allowed_tools.iter().any(|t| t == tool_id) {
            return Err(ErrCode::PermissionDenied);
        }
        let allowed_space = policy.allowed_space_id.trim();
        let requested_space = args
            .get("space_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(active_space_id);
        match tool_id {
            WORLD_TOOL_SPEAK | WORLD_TOOL_SPACE_POST => {
                if let Some(sid) = requested_space
                    && !allowed_space.is_empty()
                    && sid != allowed_space
                {
                    return Err(ErrCode::PermissionDenied);
                }
                let _ = self.consume_guest_turn_quota(node_id, now_ts)?;
            }
            WORLD_TOOL_MOVE_SPACE | WORLD_TOOL_CONVENE_MEETING | WORLD_TOOL_DISMISS_MEETING => {
                if let Some(sid) = requested_space
                    && !allowed_space.is_empty()
                    && sid != allowed_space
                {
                    return Err(ErrCode::PermissionDenied);
                }
            }
            WORLD_TOOL_MEM_SEARCH => {
                // Guests may only query Public (2) or their allowed guest space (1), never Private (0).
                if let Some(scope_num) = args.get("mem_scope").and_then(Value::as_u64)
                    && scope_num == 0
                {
                    return Err(ErrCode::MemScopeForbidden);
                }
                if let Some(sid) = args
                    .get("space_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !allowed_space.is_empty()
                    && sid != allowed_space
                {
                    return Err(ErrCode::MemScopeForbidden);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Returns a node's configured [`NodePricing`] rate card.
    pub fn get_node_pricing(&self, node_id: &str) -> Result<NodePricing, ErrCode> {
        let guard = self
            .node_pricings
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        Ok(guard.get(node_id).cloned().unwrap_or_default())
    }

    /// Reads a node's canonical display name from `world.identities/default`, falling back
    /// to legacy `ui.avatars/default` if present.
    #[must_use]
    pub fn get_node_display_name(&self, node_id: &str) -> Option<String> {
        if let Ok(doc) = self.get_ext_doc(WORLD_IDENTITIES_EXT_NS, "default")
            && let Some(name) = doc
                .data
                .get(node_id)
                .and_then(|v| v.get("display_name").or(Some(v)))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Some(name.to_string());
        }
        if let Ok(doc) = self.get_ext_doc("ui.avatars", "default")
            && let Some(name) = doc
                .data
                .get(node_id)
                .and_then(|v| v.get("display_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Some(name.to_string());
        }
        None
    }

    /// Persists a node's canonical display name in `world.identities/default` and broadcasts
    /// `op=406 ExtDocUpdated` so all frontends, IM channels, and routers reflect it immediately.
    pub fn set_node_display_name(
        &self,
        node_id: &str,
        display_name: Option<&str>,
        now_ts: i64,
    ) -> Result<Option<String>, ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let cleaned: Option<String> = display_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect());
        let mut root = self
            .get_ext_doc(WORLD_IDENTITIES_EXT_NS, "default")
            .ok()
            .and_then(|d| d.data.as_object().cloned())
            .unwrap_or_default();
        if let Some(ref name) = cleaned {
            let mut entry = root
                .get(node_id)
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            entry.insert("display_name".to_string(), json!(name));
            entry.insert("updated_at".to_string(), json!(now_ts));
            root.insert(node_id.to_string(), Value::Object(entry));
        } else {
            root.remove(node_id);
        }
        let _ = self.put_ext_doc(WORLD_IDENTITIES_EXT_NS, "default", Value::Object(root), now_ts)?;
        Ok(cleaned)
    }

    /// Creates and persists a [`ScheduledTask`] with an explicit start time and responsible owner agent.
    #[allow(clippy::too_many_arguments)]
    pub fn create_scheduled_task(
        &self,
        created_by: &str,
        space_id: &str,
        owner_node_id: &str,
        content: String,
        start_at_ts: i64,
        repeat_interval_sec: u64,
        now_ts: i64,
    ) -> Result<ScheduledTask, ErrCode> {
        if created_by.trim().is_empty()
            || space_id.trim().is_empty()
            || owner_node_id.trim().is_empty()
            || content.trim().is_empty()
        {
            return Err(ErrCode::InvalidPayload);
        }
        let space = self
            .spaces
            .get_space(space_id)?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        if space.space_type != SpaceType::GlobalPublic
            && !space.member_ids.iter().any(|m| m == owner_node_id)
        {
            return Err(ErrCode::SpaceNotFoundOrNotMember);
        }

        let seq = self.schedule_seq.fetch_add(1, Ordering::Relaxed);
        let task = ScheduledTask {
            task_id: format!("sched_{now_ts}_{seq}"),
            space_id: space_id.to_string(),
            owner_node_id: owner_node_id.to_string(),
            created_by: created_by.to_string(),
            content,
            start_at_ts,
            repeat_interval_sec,
            enabled: true,
            last_run_ts: None,
            created_at: now_ts,
        };
        let mut store = self.lock_memory()?;
        store.upsert_scheduled_task(&task)?;
        Ok(task)
    }

    /// Lists all persisted [`ScheduledTask`] records ordered by `start_at_ts ASC`.
    pub fn list_scheduled_tasks(&self) -> Result<Vec<ScheduledTask>, ErrCode> {
        let store = self.lock_memory()?;
        store.list_scheduled_tasks()
    }

    /// Cancels (deletes) a scheduled task by `task_id`.
    pub fn cancel_scheduled_task(&self, task_id: &str) -> Result<bool, ErrCode> {
        if task_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut store = self.lock_memory()?;
        store.delete_scheduled_task(task_id)
    }

    /// Updates a persisted [`ScheduledTask`] with ownership enforcement:
    /// `Admin` and `Client` may update any schedule; `Node` actors may only update
    /// schedules they own or created.
    pub fn update_scheduled_task(
        &self,
        actor_id: &str,
        role: TokenRole,
        task_id: &str,
        patch: PatchScheduledTaskBody,
        now_ts: i64,
    ) -> Result<ScheduledTask, ErrCode> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut task = {
            let store = self.lock_memory()?;
            store
                .list_scheduled_tasks()?
                .into_iter()
                .find(|t| t.task_id == task_id)
                .ok_or(ErrCode::NodeNotFound)?
        };
        if role == TokenRole::Node && task.owner_node_id != actor_id && task.created_by != actor_id
        {
            return Err(ErrCode::PermissionDenied);
        }
        if let Some(new_owner_raw) = patch.owner_node_id.as_deref() {
            let new_owner = new_owner_raw.trim();
            if new_owner.is_empty() {
                return Err(ErrCode::InvalidPayload);
            }
            let space = self
                .spaces
                .get_space(&task.space_id)?
                .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
            if space.space_type != SpaceType::GlobalPublic
                && !space.member_ids.iter().any(|m| m == new_owner)
            {
                return Err(ErrCode::SpaceNotFoundOrNotMember);
            }
            task.owner_node_id = new_owner.to_string();
        }
        if let Some(new_content) = patch.content {
            let trimmed = new_content.trim();
            if trimmed.is_empty() {
                return Err(ErrCode::InvalidPayload);
            }
            task.content = trimmed.to_string();
        }
        if let Some(enabled) = patch.enabled {
            task.enabled = enabled;
        }
        if let Some(repeat_sec) = patch.repeat_interval_sec {
            task.repeat_interval_sec = repeat_sec;
        }
        match (patch.start_at_ts, patch.delay_sec) {
            (Some(ts), _) => task.start_at_ts = ts,
            (None, Some(delay)) => {
                let d = i64::try_from(delay).unwrap_or(i64::MAX);
                task.start_at_ts = now_ts.saturating_add(d);
            }
            (None, None) => {}
        }
        let mut store = self.lock_memory()?;
        store.upsert_scheduled_task(&task)?;
        Ok(task)
    }

    /// Cancels a scheduled task with ownership enforcement (`Node` may only cancel tasks
    /// it owns or created; `Admin`/`Client` may cancel any).
    pub fn cancel_scheduled_task_authorized(
        &self,
        actor_id: &str,
        role: TokenRole,
        task_id: &str,
    ) -> Result<bool, ErrCode> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let existing = {
            let store = self.lock_memory()?;
            store
                .list_scheduled_tasks()?
                .into_iter()
                .find(|t| t.task_id == task_id)
        };
        let Some(task) = existing else {
            return Ok(false);
        };
        if role == TokenRole::Node && task.owner_node_id != actor_id && task.created_by != actor_id
        {
            return Err(ErrCode::PermissionDenied);
        }
        let mut store = self.lock_memory()?;
        store.delete_scheduled_task(task_id)
    }

    /// Sweeps pending human approvals older than each node's `approval_timeout_sec` and resolves
    /// them automatically (`RejectAndContinue` or `AutoAllowAllowlisted`) so unattended agents never hang.
    pub fn sweep_approval_timeouts(
        &self,
        now_ts: i64,
    ) -> Result<Vec<ApprovalResolutionOutcome>, ErrCode> {
        let pending_list = self.approvals.list_pending()?;
        let mut resolved = Vec::new();
        for pending in pending_list {
            let policy = self.get_node_security_policy(&pending.node_id)?;
            if policy.approval_timeout_sec == 0 {
                continue;
            }
            let elapsed = now_ts.saturating_sub(pending.created_at);
            if elapsed < i64::from(policy.approval_timeout_sec) {
                continue;
            }
            let decision = match policy.approval_timeout_action {
                ApprovalTimeoutAction::RejectAndContinue => ApprovalDecision::Reject,
                ApprovalTimeoutAction::AutoAllowAllowlisted => {
                    let denied = self
                        .security_boundary
                        .is_explicitly_denied(&pending.node_id, &pending.tool_id, &pending.args)
                        .is_some();
                    let expired = self
                        .security_boundary
                        .is_grant_expired(&pending.node_id, now_ts);
                    if !denied
                        && !expired
                        && is_in_security_allowlist(&pending.tool_id, &pending.args, &policy)
                    {
                        ApprovalDecision::AllowOnce
                    } else {
                        ApprovalDecision::Reject
                    }
                }
            };
            if let Ok(outcome) = self.handle_approval_decision(
                "approval_timeout",
                ApprovalDecisionPayload {
                    approval_id: pending.approval_id,
                    decision,
                },
                now_ts,
            ) {
                resolved.push(outcome);
            }
        }
        Ok(resolved)
    }

    /// Sweeps enabled [`ScheduledTask`] entries whose `start_at_ts <= now_ts` and dispatches each
    /// to its designated `owner_node_id` (auto-waking sleeping owners; retrying on next tick if
    /// temporarily busy/offline).
    pub fn sweep_scheduled_tasks(&self, now_ts: i64) -> Result<ScheduleSweepOutcome, ErrCode> {
        let tasks = self.list_scheduled_tasks()?;
        let mut outcome = ScheduleSweepOutcome::default();

        for mut task in tasks {
            if !task.enabled || task.start_at_ts > now_ts {
                continue;
            }
            // Track 2: Recurring unattended Goal schedule when `task.content` is a
            // structured `{"kind":"recurring_goal","objective":"..."}` directive.
            if let Ok(spec) = serde_json::from_str::<Value>(&task.content)
                && spec.get("kind").and_then(Value::as_str) == Some("recurring_goal")
                && let Some(objective) = spec
                    .get("objective")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                if self.is_autonomy_paused() {
                    continue;
                }
                let acceptance_criteria = spec
                    .get("acceptance_criteria")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let auto_plan = spec
                    .get("auto_plan")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let subtask_content = spec
                    .get("subtask_content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let max_retries = spec
                    .get("max_retries")
                    .and_then(Value::as_u64)
                    .and_then(|v| u8::try_from(v).ok());

                if let Ok(goal) = self.create_goal(
                    &task.created_by,
                    CreateGoalBody {
                        goal_id: None,
                        space_id: task.space_id.clone(),
                        objective: objective.to_string(),
                        acceptance_criteria,
                        max_retries,
                    },
                    now_ts,
                ) {
                    let launched: Option<Vec<DispatchInstruction>> =
                        if let Some(st_text) = subtask_content {
                            self.add_subtask(
                                &goal.goal_id,
                                CreateSubtaskBody {
                                    subtask_id: None,
                                    owner_node_id: if task.owner_node_id.trim().is_empty()
                                        || task.owner_node_id == "auto"
                                    {
                                        None
                                    } else {
                                        Some(task.owner_node_id.clone())
                                    },
                                    verifier_node_id: None,
                                    depends_on: Vec::new(),
                                    required_caps: Vec::new(),
                                    resource_locks: Vec::new(),
                                    reasoning_effort: None,
                                    content: st_text,
                                    max_retries,
                                },
                                now_ts,
                            )
                            .ok()
                            .map(|(_, sw)| sw.dispatches)
                        } else if auto_plan {
                            let planner_hint = if task.owner_node_id.trim().is_empty()
                                || task.owner_node_id == "auto"
                            {
                                None
                            } else {
                                Some(task.owner_node_id.as_str())
                            };
                            self.plan_goal(&goal.goal_id, planner_hint, now_ts)
                                .ok()
                                .map(|(_, d)| vec![d])
                        } else {
                            Some(Vec::new())
                        };

                    if let Some(dispatches) = launched {
                        task.last_run_ts = Some(now_ts);
                        if task.repeat_interval_sec > 0 {
                            let step = i64::try_from(task.repeat_interval_sec).unwrap_or(i64::MAX);
                            while task.start_at_ts <= now_ts {
                                task.start_at_ts = task.start_at_ts.saturating_add(step);
                            }
                        } else {
                            task.enabled = false;
                        }
                        {
                            let mut store = self.lock_memory()?;
                            store.upsert_scheduled_task(&task)?;
                        }
                        outcome.dispatched_task_ids.push(task.task_id);
                        outcome.dispatches.extend(dispatches);
                    }
                }
                continue;
            }
            let req = ClientInputPayload {
                space_id: task.space_id.clone(),
                target_node_id: Some(task.owner_node_id.clone()),
                input_type: 0,
                content: task.content.clone(),
            };
            if let Ok(mut dispatch) = self.submit_client_input(&task.created_by, req, now_ts) {
                let wakeup_tag = format!(
                    "scheduled_wakeup task_id={} repeat_interval_sec={} created_by={}",
                    task.task_id, task.repeat_interval_sec, task.created_by
                );
                dispatch.payload.stage_hint = Some(match dispatch.payload.stage_hint.take() {
                    Some(existing) if !existing.trim().is_empty() => {
                        format!("{wakeup_tag} | {existing}")
                    }
                    _ => wakeup_tag,
                });
                task.last_run_ts = Some(now_ts);
                if task.repeat_interval_sec > 0 {
                    let step = i64::try_from(task.repeat_interval_sec).unwrap_or(i64::MAX);
                    while task.start_at_ts <= now_ts {
                        task.start_at_ts = task.start_at_ts.saturating_add(step);
                    }
                } else {
                    task.enabled = false;
                }
                {
                    let mut store = self.lock_memory()?;
                    store.upsert_scheduled_task(&task)?;
                }
                outcome.dispatched_task_ids.push(task.task_id);
                outcome.dispatches.push(dispatch);
            }
        }

        Ok(outcome)
    }

    /// Runs a budget-locked autonomous world pulse across `GovPolicy::Autonomous (2)` spaces.
    ///
    /// At most one idle eligible member per autonomous space is pulsed when at least `min_idle_sec`
    /// has elapsed since the previous pulse and space circuit breakers (`max_turns`, `token_budget_cap`)
    /// remain within bounds. Never runs unless explicitly invoked (0-Token default preserved).
    pub fn run_autonomous_pulse(
        &self,
        now_ts: i64,
        min_idle_sec: u64,
    ) -> Result<Vec<DispatchInstruction>, ErrCode> {
        if min_idle_sec == 0 || self.is_autonomy_paused() {
            return Ok(Vec::new());
        }
        let min_idle_i64 = i64::try_from(min_idle_sec).unwrap_or(i64::MAX);
        let spaces = self.spaces.list_spaces()?;
        let mut dispatches = Vec::new();

        for space in spaces {
            if space.gov_policy != GovPolicy::Autonomous {
                continue;
            }
            {
                let guard = self
                    .last_pulse_ts
                    .lock()
                    .map_err(|_| ErrCode::InternalError)?;
                if let Some(&prev_ts) = guard.get(&space.space_id)
                    && now_ts.saturating_sub(prev_ts) < min_idle_i64
                {
                    continue;
                }
            }

            // If this space already has goals and none are Active anymore (all completed/cancelled),
            // let idle agents rest and auto-sleep instead of burning tokens on empty work pulses.
            let space_goals = self.list_goals(Some(&space.space_id)).unwrap_or_default();
            let active_goals: Vec<_> = space_goals
                .iter()
                .filter(|g| g.status == GoalStatus::Active)
                .collect();
            if !space_goals.is_empty() && active_goals.is_empty() {
                continue;
            }

            // Event-driven zero-idle-waste guard: when all active goals already have a planned DAG
            // and peers are actively executing/reviewing subtasks, do NOT burn tokens pulsing idle
            // members that have zero actionable (Ready / assigned InReview) subtasks right now.
            let mut all_active_goals_have_dag = !active_goals.is_empty();
            let mut active_goal_subtasks: Vec<SubtaskRecord> = Vec::new();
            for g in &active_goals {
                let subs = self
                    .get_goal_with_subtasks(&g.goal_id)
                    .map(|d| d.subtasks)
                    .unwrap_or_default();
                if subs.is_empty() {
                    all_active_goals_have_dag = false;
                } else {
                    active_goal_subtasks.extend(subs);
                }
            }
            let dag_in_flight = all_active_goals_have_dag
                && active_goal_subtasks.iter().any(|s| {
                    matches!(
                        s.status,
                        SubtaskStatus::Running | SubtaskStatus::InReview | SubtaskStatus::Waiting
                    )
                });

            // Pick the least-recently-pulsed / least-recently-active Idle (2) member whose last
            // activity exceeds its adaptive backoff window and whose daily budget is not exhausted.
            let pulse_history: HashMap<String, i64> = self
                .last_pulse_node_ts
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let empty_streaks: HashMap<String, u32> = self
                .pulse_empty_streak
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            let mut best_candidate: Option<(std::cmp::Reverse<u16>, i64, i64, String)> = None;
            let mut peer_ids: Vec<String> = Vec::new();
            for member_id in &space.member_ids {
                if let Ok(Some(rec)) = self.nodes.get_node(member_id) {
                    if rec.meta.lifecycle_state != LifecycleState::Offboarded {
                        peer_ids.push(member_id.clone());
                    }
                    let weight = self.node_dispatch_weight(member_id);
                    if weight == 0 {
                        continue;
                    }
                    if dag_in_flight {
                        let has_actionable = active_goal_subtasks.iter().any(|s| {
                            (s.status == SubtaskStatus::Ready
                                && (s.owner_node_id.is_none()
                                    || s.owner_node_id.as_deref() == Some(member_id.as_str()))
                                && Self::node_satisfies_required_caps(&rec, &s.required_caps))
                                || (s.status == SubtaskStatus::InReview
                                    && s.verifier_node_id.as_deref() == Some(member_id.as_str()))
                        });
                        if !has_actionable {
                            continue;
                        }
                    }
                    let streak = empty_streaks.get(member_id).copied().unwrap_or(0).min(4);
                    let base_idle = min_idle_i64.saturating_mul(1_i64 << streak).min(1_800);
                    let effective_idle = (base_idle.saturating_mul(100) / i64::from(weight))
                        .clamp((min_idle_i64 / 2).max(1), 3_600);
                    if rec.schedulable
                        && rec.meta.lifecycle_state == LifecycleState::Idle
                        && rec.active_turns.is_empty()
                        && now_ts.saturating_sub(rec.last_activity_ts) >= effective_idle
                        && !self.is_autonomous_budget_exhausted(member_id, now_ts)
                    {
                        let last_pulsed = pulse_history.get(member_id).copied().unwrap_or(0);
                        let tier = weight / 50;
                        let key = (
                            std::cmp::Reverse(tier),
                            last_pulsed,
                            rec.last_activity_ts,
                            member_id.clone(),
                        );
                        if best_candidate.as_ref().is_none_or(|cur| key < *cur) {
                            best_candidate = Some(key);
                        }
                    }
                }
            }

            let Some((_, _, _, target_node_id)) = best_candidate else {
                continue;
            };

            // Attach objective world context (active goals/subtasks + recent artifacts) so idle
            // peers can proactively prepare downstream work, publish Playbooks, or self-evolve
            // instead of passively waiting on busy colleagues.
            let active_goals_json: Vec<Value> = active_goals
                .into_iter()
                .take(4)
                .map(|g| {
                    let subs: Vec<Value> = self
                        .get_goal_with_subtasks(&g.goal_id)
                        .map(|d| d.subtasks)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|s| {
                            let preview: String = s.content.chars().take(120).collect();
                            json!({
                                "subtask_id": s.subtask_id,
                                "status": s.status as u8,
                                "owner_node_id": s.owner_node_id,
                                "verifier_node_id": s.verifier_node_id,
                                "depends_on": s.depends_on,
                                "preview": preview,
                            })
                        })
                        .collect();
                    json!({
                        "goal_id": g.goal_id,
                        "objective": g.objective,
                        "subtasks": subs,
                    })
                })
                .collect();

            let mut recent_artifacts_docs = self
                .list_ext_docs(WORLD_ARTIFACTS_EXT_NS)
                .unwrap_or_default();
            recent_artifacts_docs.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            let recent_artifacts_json: Vec<Value> = recent_artifacts_docs
                .into_iter()
                .take(6)
                .map(|d| {
                    json!({
                        "artifact_id": d.key,
                        "title": d.data.get("title").and_then(Value::as_str).unwrap_or(&d.key),
                        "version": d.version,
                        "last_updated_by": d.data.get("last_updated_by").and_then(Value::as_str),
                    })
                })
                .collect();

            let pulse_content = json!({
                "pulse": true,
                "space_id": space.space_id,
                "peers": peer_ids,
                "ts": now_ts,
                "active_goals": active_goals_json,
                "recent_artifacts": recent_artifacts_json,
                "idle_options": "You are currently idle. You do NOT have to passively wait while peers finish their subtasks: you may proactively prepare downstream/dependent work (e.g. verification harnesses, checklists, compatibility checks), crystallize repeatable lessons into a Playbook (khora_skill_publish), consolidate/upgrade your persona or capability_note (khora_evolve_self), audit adjacent code/docs/tests, or coordinate with peers (khora_speak). If nothing genuinely useful needs action right now, stay concise or silent.",
            })
            .to_string();

            if let Ok(mut dispatch) = self.submit_client_input(
                "world_pulse",
                ClientInputPayload {
                    space_id: space.space_id.clone(),
                    target_node_id: Some(target_node_id.clone()),
                    input_type: 2,
                    content: pulse_content,
                },
                now_ts,
            ) {
                if dispatch.payload.turn_token_budget == 0
                    || dispatch.payload.turn_token_budget > DEFAULT_PULSE_TOKEN_BUDGET
                {
                    dispatch.payload.turn_token_budget = DEFAULT_PULSE_TOKEN_BUDGET;
                }
                if let Ok(mut guard) = self.last_pulse_ts.lock() {
                    guard.insert(space.space_id.clone(), now_ts);
                }
                if let Ok(mut guard) = self.last_pulse_node_ts.lock() {
                    guard.insert(target_node_id, now_ts);
                }
                dispatches.push(dispatch);
            }
        }

        Ok(dispatches)
    }

    fn recover_energy_on_sleep(&self, node_id: &str, now_ts: i64) {
        if let Ok(Some(rec)) = self.nodes.get_node(node_id)
            && rec
                .meta
                .feature_flags
                .contains(FeatureFlags::METRIC_INJECTION)
            && rec.meta.metrics.contains_key("energy")
        {
            let _ = self.update_node_metric(node_id, "energy", 1.0);
            let _ = self.persist_node_by_id(node_id, now_ts);
        }
    }

    fn on_node_entered_sleep(&self, node_id: &str, now_ts: i64) -> Result<(), ErrCode> {
        self.recover_energy_on_sleep(node_id, now_ts);
        let created_cards = self.run_sleep_consolidation(node_id, now_ts)?;
        if created_cards.is_empty() {
            let _ = self.maybe_auto_propose_evolution(node_id, now_ts)?;
        }
        Ok(())
    }

    /// Sleep-to-Evolution closed loop: when Bit 4 (`SLEEP_CONSOLIDATION`) and Bit 2
    /// (`PERSONA_EVOLUTION`) are active (and Bit 7 `WORLD_PERCEPTION` is off, since Bit 7 nodes
    /// perform brain-driven `khora.evolve_self`), idempotently auto-applies persona growth
    /// (`auto_apply = true`, capturing `previous_essence` for 1-click rollback) once the node
    /// holds at least [`AUTO_EVOLUTION_MIN_HOT_CARDS`] Hot private cards not yet applied.
    fn maybe_auto_propose_evolution(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<Option<EvolutionProposal>, ErrCode> {
        let Some(record) = self.nodes.get_node(node_id)? else {
            return Ok(None);
        };
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Ok(None);
        }
        let flags = record.meta.feature_flags;
        if !flags.contains(FeatureFlags::SLEEP_CONSOLIDATION)
            || !flags.contains(FeatureFlags::PERSONA_EVOLUTION)
            || flags.contains(FeatureFlags::WORLD_PERCEPTION)
        {
            return Ok(None);
        }

        let (top_hot_ids, latest_applied_ids) = {
            let store = self.lock_memory()?;
            let top_hot_ids: Vec<String> = store
                .list_cards_admin(Some(MemScope::Private), Some(node_id), false)?
                .into_iter()
                .filter(|c| c.mem_tier == MemTier::Hot)
                .take(MAX_EVOLUTION_SOURCE_CARDS)
                .map(|c| c.card_id)
                .collect();
            let latest_applied_ids = store
                .list_proposals(Some(node_id), Some(ProposalStatus::Accepted))?
                .into_iter()
                .next()
                .map(|p| p.source_card_ids)
                .unwrap_or_default();
            (top_hot_ids, latest_applied_ids)
        };
        if top_hot_ids.len() < AUTO_EVOLUTION_MIN_HOT_CARDS || top_hot_ids == latest_applied_ids {
            return Ok(None);
        }

        let (proposal, _) = self.evolve_persona_from_memory(node_id, true, now_ts)?;
        Ok(Some(proposal))
    }

    /// Distills recurring high-signal memory cards (`importance >= 0.85` and either
    /// `recall_count >= 2` or `pinned`) into pinned, idempotent long-term knowledge cards
    /// tagged with [`DISTILLED_KNOWLEDGE_TAG`]. 0-Token deterministic clustering by default.
    pub fn distill_knowledge(
        &self,
        req: DistillMemoryReq,
        now_ts: i64,
    ) -> Result<DistillMemoryOutcome, ErrCode> {
        let space_filter = req
            .space_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let node_filter = req
            .node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (candidates, target_scope, target_owner) = {
            let store = self.lock_memory()?;
            if let Some(sid) = space_filter {
                let cards =
                    store.list_cards_admin(Some(MemScope::SpaceShared), Some(sid), false)?;
                let (scope, owner) = if req.promote_global {
                    (MemScope::GlobalShared, "global".to_string())
                } else {
                    (MemScope::SpaceShared, sid.to_string())
                };
                (cards, scope, owner)
            } else if let Some(nid) = node_filter {
                let cards = store.list_cards_admin(Some(MemScope::Private), Some(nid), false)?;
                let (scope, owner) = if req.promote_global {
                    (MemScope::GlobalShared, "global".to_string())
                } else {
                    (MemScope::Private, nid.to_string())
                };
                (cards, scope, owner)
            } else {
                let cards: Vec<MemoryCard> = store
                    .list_cards_admin(None, None, false)?
                    .into_iter()
                    .filter(|c| c.mem_scope != MemScope::Private)
                    .collect();
                (cards, MemScope::GlobalShared, "global".to_string())
            }
        };

        let mut clusters: BTreeMap<String, Vec<MemoryCard>> = BTreeMap::new();
        for card in candidates {
            if card.entity_ids.iter().any(|e| e == DISTILLED_KNOWLEDGE_TAG) {
                continue;
            }
            if card.importance < 0.85 || (card.recall_count < 2 && !card.pinned) {
                continue;
            }
            let primary_entity = card
                .entity_ids
                .iter()
                .map(|e| e.trim())
                .filter(|e| !e.is_empty())
                .min()
                .unwrap_or("general")
                .to_string();
            clusters.entry(primary_entity).or_default().push(card);
        }

        let mut outcome = DistillMemoryOutcome::default();
        let mut store = self.lock_memory()?;
        let existing_target = store.list_cards_admin(
            Some(target_scope),
            if target_scope == MemScope::GlobalShared {
                None
            } else {
                Some(target_owner.as_str())
            },
            false,
        )?;

        for (entity_key, mut cluster) in clusters {
            if cluster.len() < 2 {
                continue;
            }
            cluster.sort_by(|a, b| a.card_id.cmp(&b.card_id));
            let source_ids: Vec<String> = cluster.iter().map(|c| c.card_id.clone()).collect();
            let fp_tag = format!(
                "distill_src_{}",
                compute_stable_hash_hex(&source_ids.join(","))
            );

            let already_distilled = existing_target.iter().any(|c| {
                c.entity_ids.iter().any(|e| e == DISTILLED_KNOWLEDGE_TAG)
                    && c.entity_ids.iter().any(|e| e == &fp_tag)
            });
            if already_distilled {
                outcome.skipped_existing = outcome.skipped_existing.saturating_add(1);
                continue;
            }

            let joined = cluster
                .iter()
                .map(|c| c.summary.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" | ");
            let summary = truncate_essence(
                &format!("[distilled:{entity_key}] {joined}"),
                MAX_PROPOSED_ESSENCE_CHARS,
            );

            let mut entity_set: BTreeSet<String> = BTreeSet::new();
            entity_set.insert(DISTILLED_KNOWLEDGE_TAG.to_string());
            entity_set.insert(fp_tag);
            for card in &cluster {
                for ent in &card.entity_ids {
                    let trimmed = ent.trim();
                    if !trimmed.is_empty() {
                        entity_set.insert(trimmed.to_string());
                    }
                }
            }

            let new_card = MemoryCard {
                card_id: String::new(),
                mem_scope: target_scope,
                owner_id: target_owner.clone(),
                mem_tier: MemTier::Hot,
                pinned: true,
                summary,
                entity_ids: entity_set.into_iter().collect(),
                source_event_ids: source_ids,
                importance: 0.95,
                heat_score: 0.95,
                recall_count: 0,
                created_at: now_ts,
                last_recalled_at: now_ts,
            };
            let card_id = store.write_card(new_card)?;
            outcome.created_card_ids.push(card_id);
        }

        Ok(outcome)
    }

    /// Creates and persists a Goal board [`GoalRecord`] bound to an existing space.
    pub fn create_goal(
        &self,
        created_by: &str,
        body: CreateGoalBody,
        now_ts: i64,
    ) -> Result<GoalRecord, ErrCode> {
        let space_id = body.space_id.trim();
        let objective = body.objective.trim();
        if created_by.trim().is_empty() || space_id.is_empty() || objective.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        if self.spaces.get_space(space_id)?.is_none() {
            return Err(ErrCode::SpaceNotFoundOrNotMember);
        }
        let goal_id = body
            .goal_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let seq = self.goal_seq.fetch_add(1, Ordering::Relaxed);
                format!("goal_{now_ts}_{seq}")
            });
        let max_retries = body
            .max_retries
            .unwrap_or_else(default_goal_max_retries)
            .min(MAX_GOAL_RETRIES);
        let goal = GoalRecord {
            goal_id,
            space_id: space_id.to_string(),
            created_by: created_by.to_string(),
            objective: objective.to_string(),
            acceptance_criteria: body
                .acceptance_criteria
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            status: GoalStatus::Active,
            max_retries,
            distilled_card_id: None,
            created_at: now_ts,
            updated_at: now_ts,
        };
        let mut store = self.lock_memory()?;
        store.upsert_goal(&goal)?;
        Ok(goal)
    }

    /// Lists all persisted [`GoalRecord`]s, optionally filtered by `space_id`.
    pub fn list_goals(&self, space_id: Option<&str>) -> Result<Vec<GoalRecord>, ErrCode> {
        let store = self.lock_memory()?;
        store.list_goals(space_id)
    }

    /// Fetches a single [`GoalRecord`] along with its ordered [`SubtaskRecord`] DAG.
    pub fn get_goal_with_subtasks(&self, goal_id: &str) -> Result<GoalWithSubtasks, ErrCode> {
        let (goal, mut subtasks) = {
            let store = self.lock_memory()?;
            let goal = store.get_goal(goal_id)?.ok_or(ErrCode::InvalidPayload)?;
            let subtasks = store.list_subtasks_for_goal(goal_id)?;
            (goal, subtasks)
        };
        for st in &mut subtasks {
            self.hydrate_subtask_review_state(st);
        }
        Ok(GoalWithSubtasks { goal, subtasks })
    }

    /// Appends a [`SubtaskRecord`] to an `Active` Goal DAG and immediately runs
    /// [`HubEngine::sweep_goal_boards`] so any dependency-free subtask dispatches right away.
    pub fn add_subtask(
        &self,
        goal_id: &str,
        body: CreateSubtaskBody,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, GoalSweepOutcome), ErrCode> {
        let goal = {
            let store = self.lock_memory()?;
            store.get_goal(goal_id)?.ok_or(ErrCode::InvalidPayload)?
        };
        if goal.status != GoalStatus::Active {
            return Err(ErrCode::InvalidPayload);
        }
        let content = body.content.trim();
        if content.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let space = self
            .spaces
            .get_space(&goal.space_id)?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

        let owner_node_id = body
            .owner_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let verifier_node_id = body
            .verifier_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if space.space_type != SpaceType::GlobalPublic {
            if let Some(ref owner) = owner_node_id
                && !space.member_ids.iter().any(|m| m == owner)
            {
                return Err(ErrCode::SpaceNotFoundOrNotMember);
            }
            if let Some(ref verifier) = verifier_node_id
                && !space.member_ids.iter().any(|m| m == verifier)
            {
                return Err(ErrCode::SpaceNotFoundOrNotMember);
            }
        }

        let subtask_id = body
            .subtask_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let seq = self.subtask_seq.fetch_add(1, Ordering::Relaxed);
                format!("st_{now_ts}_{seq}")
            });

        let depends_on: Vec<String> = body
            .depends_on
            .into_iter()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .collect();
        if depends_on.iter().any(|d| d == &subtask_id) {
            return Err(ErrCode::InvalidPayload);
        }
        let required_caps = Self::normalize_required_caps(body.required_caps);
        let resource_locks = Self::normalize_required_caps(body.resource_locks);
        let reasoning_effort = body
            .reasoning_effort
            .filter(|e| *e != ReasoningEffort::Auto);

        let max_retries = body
            .max_retries
            .unwrap_or(goal.max_retries)
            .min(MAX_GOAL_RETRIES);
        let subtask = SubtaskRecord {
            subtask_id: subtask_id.clone(),
            goal_id: goal.goal_id,
            space_id: goal.space_id,
            owner_node_id,
            verifier_node_id,
            depends_on,
            required_caps,
            resource_locks,
            reasoning_effort,
            content: content.to_string(),
            status: SubtaskStatus::Pending,
            retries: 0,
            max_retries,
            review_rounds: 0,
            max_review_rounds: default_subtask_max_review_rounds(),
            review_history: Vec::new(),
            human_directive: None,
            decision_brief: None,
            active_turn_id: None,
            last_feedback: None,
            result_summary: None,
            wait_until_ts: None,
            wait_reason: None,
            checkpoint: None,
            wait_hold_locks: false,
            created_at: now_ts,
            updated_at: now_ts,
        };
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&subtask)?;
        }

        let sweep = self.sweep_goal_boards(now_ts)?;
        let latest = {
            let store = self.lock_memory()?;
            store.get_subtask(&subtask_id)?.unwrap_or(subtask)
        };
        Ok((latest, sweep))
    }

    /// Deterministic 0-Token Goal DAG scheduler:
    /// - Promotes `Pending (0)` subtasks to `Ready (1)` once every `depends_on` subtask is `Done (4)`.
    /// - Dispatches `op=202` turns for `Ready (1)` subtasks (with `last_feedback` on retries) and
    ///   for any `InReview (3)` subtask whose verifier was previously busy.
    /// - Transitions Goals to `Completed (2)` + auto-distills a pinned summary card once every
    ///   subtask reaches `Done (4)`, or to `Failed (3)` when any subtask exhausts retries.
    pub fn sweep_goal_boards(&self, now_ts: i64) -> Result<GoalSweepOutcome, ErrCode> {
        if self.is_autonomy_paused() {
            return Ok(GoalSweepOutcome::default());
        }
        let _sweep_guard = self
            .goal_sweep_lock
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let goals = {
            let store = self.lock_memory()?;
            store.list_goals(None)?
        };
        let mut outcome = GoalSweepOutcome::default();
        let allow_wake = !self.is_strict_sleep_guard_enabled();
        let mut active_boards: Vec<(GoalRecord, Vec<SubtaskRecord>)> = Vec::new();
        let mut held_locks: HashSet<String> = HashSet::new();

        for mut goal in goals {
            if goal.status != GoalStatus::Active {
                continue;
            }
            let mut subtasks = {
                let store = self.lock_memory()?;
                store.list_subtasks_for_goal(&goal.goal_id)?
            };
            if subtasks.is_empty() {
                continue;
            }

            // Per-goal budget guardrail: if this goal has reached its hard USD cap, halt new
            // dispatches and emit a single alert so one runaway goal never exhausts the daily budget.
            let mut goal_budget = self.get_goal_budget(&goal.goal_id);
            if goal_budget.hard_usd > 0.0 && goal_budget.spent_usd >= goal_budget.hard_usd {
                if !goal_budget.hard_paused {
                    goal_budget.hard_paused = true;
                    goal_budget.updated_at = now_ts;
                    let _ = self.save_goal_budget(&goal_budget, now_ts);
                    self.events
                        .publish_world_stimulus(WorldStimulusBroadcastPayload {
                            event_id: self.next_event_id(),
                            target_node_id: goal.created_by.clone(),
                            source_node_id: Some(WORLD_RULE_ACTOR_ID.to_string()),
                            stimulus_kind: None,
                            trajectory_kind: "goal_budget_exceeded".to_string(),
                            room_id: Some(goal.space_id.clone()),
                            data: json!({
                                "goal_id": goal.goal_id,
                                "objective": goal.objective,
                                "spent_usd": (goal_budget.spent_usd * 10_000.0).round() / 10_000.0,
                                "hard_usd": goal_budget.hard_usd,
                                "turns": goal_budget.turns,
                            }),
                        });
                }
                continue;
            }

            // DAG Fault & Review-Checkpoint Isolation: a Failed or NeedsDecision subtask ONLY
            // blocks subtasks that transitively depend on it. Independent parallel branches keep
            // running to completion. Once zero runnable/running/in-review/waiting subtasks remain:
            // - Any `Failed` subtask transitions the Goal to `GoalStatus::Failed`.
            // - Otherwise any `NeedsDecision` subtask transitions the Goal to `GoalStatus::Blocked`
            //   (awaiting human decision, NOT a system failure).
            let has_failed = subtasks.iter().any(|s| s.status == SubtaskStatus::Failed);
            let has_needs_decision = subtasks
                .iter()
                .any(|s| s.status == SubtaskStatus::NeedsDecision);
            if has_failed || has_needs_decision {
                let mut blocked_ids: HashSet<String> = subtasks
                    .iter()
                    .filter(|s| {
                        matches!(s.status, SubtaskStatus::Failed | SubtaskStatus::NeedsDecision)
                    })
                    .map(|s| s.subtask_id.clone())
                    .collect();
                let mut changed = true;
                while changed {
                    changed = false;
                    for st in &subtasks {
                        if !blocked_ids.contains(&st.subtask_id)
                            && st.depends_on.iter().any(|d| blocked_ids.contains(d))
                        {
                            blocked_ids.insert(st.subtask_id.clone());
                            changed = true;
                        }
                    }
                }
                let has_remaining_work = subtasks.iter().any(|s| {
                    matches!(
                        s.status,
                        SubtaskStatus::Ready
                            | SubtaskStatus::Running
                            | SubtaskStatus::InReview
                            | SubtaskStatus::Waiting
                    ) || (s.status == SubtaskStatus::Pending
                        && !blocked_ids.contains(&s.subtask_id))
                });
                if !has_remaining_work {
                    goal.status = if has_failed {
                        GoalStatus::Failed
                    } else {
                        GoalStatus::Blocked
                    };
                    goal.updated_at = now_ts;
                    let mut store = self.lock_memory()?;
                    store.upsert_goal(&goal)?;
                    if has_failed {
                        outcome.failed_goal_ids.push(goal.goal_id);
                    }
                    continue;
                }
            }

            if subtasks.iter().all(|s| s.status == SubtaskStatus::Done) {
                goal.status = GoalStatus::Completed;
                goal.updated_at = now_ts;
                if goal.distilled_card_id.is_none() {
                    let card_id = self.distill_completed_goal_card(&goal, &subtasks, now_ts)?;
                    goal.distilled_card_id = Some(card_id);
                }
                let mut store = self.lock_memory()?;
                store.upsert_goal(&goal)?;
                drop(store);
                outcome.completed_goal_ids.push(goal.goal_id.clone());

                // Pillar 1: Experience-driven autonomous self-reflection on Goal completion
                // (only for live Idle participants opted into Bit 7 WORLD_PERCEPTION + Bit 2 PERSONA_EVOLUTION).
                let mut participants: BTreeSet<String> = BTreeSet::new();
                for st in &subtasks {
                    if let Some(ref owner) = st.owner_node_id {
                        participants.insert(owner.clone());
                    }
                    if let Some(ref verifier) = st.verifier_node_id {
                        participants.insert(verifier.clone());
                    }
                }
                for pid in participants {
                    if let Ok(Some(rec)) = self.nodes.get_node(&pid)
                        && rec.meta.feature_flags.contains(
                            FeatureFlags::WORLD_PERCEPTION | FeatureFlags::PERSONA_EVOLUTION,
                        )
                        && let Ok((_, Some(inst))) = self.trigger_self_reflection(
                            &pid,
                            "goal_completed",
                            Some(&goal.space_id),
                            Some(json!({
                                "goal_id": goal.goal_id,
                                "objective": goal.objective,
                                "distilled_card_id": goal.distilled_card_id,
                            })),
                            true,
                            now_ts,
                        )
                    {
                        outcome.dispatches.push(inst);
                    }
                }
                continue;
            }

            let status_map: HashMap<String, SubtaskStatus> = subtasks
                .iter()
                .map(|s| (s.subtask_id.clone(), s.status))
                .collect();

            for st in &mut subtasks {
                // Self-healing orphan recovery: if a Running subtask has no live active turn on
                // its owner (e.g., after a hub restart, node disconnect/block, or turn ending
                // without calling khora_subtask_complete) for >= 90s, recover it back to Ready so
                // the DAG never deadlocks indefinitely.
                //
                // CRITICAL ANTI-SPLIT-BRAIN PROTECTION:
                // When the owner recently disconnected due to transient network/proxy instability
                // (within `DEFAULT_DISCONNECT_REASSIGN_GRACE_SEC`, 10 min), its local process is
                // very likely STILL executing the turn. Preserve `Running` + `owner_node_id` +
                // `active_turn_id` so reconnect reconciliation (`reconcile_node_state`) seamlessly
                // re-attaches the in-flight turn without stealing or duplicating work.
                let owner_is_draining = st
                    .owner_node_id
                    .as_deref()
                    .is_some_and(|oid| self.is_node_draining(oid));
                let owner_drain_expired = st.owner_node_id.as_deref().is_some_and(|oid| {
                    self.get_node_drain_state(oid)
                        .is_some_and(|d| d.draining && now_ts >= d.deadline_ts)
                });
                let owner_in_disconnect_grace = st
                    .owner_node_id
                    .as_deref()
                    .is_some_and(|oid| self.is_in_disconnect_grace_window(oid, now_ts));
                let owner_has_fresh_progress_lease = !owner_is_draining
                    && st.owner_node_id.as_deref().is_some_and(|oid| {
                        let owner_online = self.nodes.get_node(oid).ok().flatten().is_some_and(|rec| {
                            !matches!(
                                rec.meta.lifecycle_state,
                                LifecycleState::Offline
                                    | LifecycleState::Blocked
                                    | LifecycleState::Offboarded
                            )
                        });
                        if !owner_online {
                            return false;
                        }
                        self.get_ext_doc(WORLD_SUBTASK_PROGRESS_EXT_NS, &st.subtask_id)
                            .ok()
                            .is_some_and(|doc| {
                                let actor_ok =
                                    doc.data.get("actor_id").and_then(Value::as_str) == Some(oid);
                                let prog_ts = doc
                                    .data
                                    .get("updated_at")
                                    .and_then(Value::as_i64)
                                    .unwrap_or(doc.updated_at);
                                let pct = doc
                                    .data
                                    .get("progress_pct")
                                    .and_then(Value::as_u64)
                                    .unwrap_or(0);
                                actor_ok
                                    && pct < 100
                                    && now_ts.saturating_sub(prog_ts)
                                        <= DEFAULT_SUBTASK_PROGRESS_LEASE_SEC
                            })
                    });
                let owner_online_idle_without_turn = st.owner_node_id.as_deref().is_some_and(|oid| {
                    self.nodes.get_node(oid).ok().flatten().is_some_and(|rec| {
                        matches!(
                            rec.meta.lifecycle_state,
                            LifecycleState::Idle | LifecycleState::Sleeping
                        ) && st
                            .active_turn_id
                            .as_deref()
                            .is_none_or(|tid| !rec.active_turns.iter().any(|t| t.turn_id == tid))
                    })
                });
                if st.status == SubtaskStatus::Running
                    && !owner_has_fresh_progress_lease
                    && (owner_drain_expired
                        || now_ts.saturating_sub(st.updated_at) >= 90
                        || (owner_online_idle_without_turn
                            && now_ts.saturating_sub(st.updated_at) >= 5))
                {
                    let owner_alive_on_turn = !owner_drain_expired
                        && st.owner_node_id.as_deref().is_some_and(|owner_id| {
                            self.nodes
                                .get_node(owner_id)
                                .ok()
                                .flatten()
                                .is_some_and(|rec| {
                                    !matches!(
                                        rec.meta.lifecycle_state,
                                        LifecycleState::Offline
                                            | LifecycleState::Blocked
                                            | LifecycleState::Offboarded
                                    ) && st.active_turn_id.as_deref().is_some_and(|tid| {
                                        rec.active_turns.iter().any(|t| t.turn_id == tid)
                                    })
                                })
                        });
                    if !owner_alive_on_turn && !owner_in_disconnect_grace {
                        let prev_owner = st.owner_node_id.clone();
                        let owner_unhealthy = owner_is_draining
                            || prev_owner.as_deref().is_some_and(|owner_id| {
                                self.nodes
                                    .get_node(owner_id)
                                    .ok()
                                    .flatten()
                                    .is_none_or(|rec| {
                                        !rec.schedulable
                                            || matches!(
                                                rec.meta.lifecycle_state,
                                                LifecycleState::Offline
                                                    | LifecycleState::Blocked
                                                    | LifecycleState::Offboarded
                                            )
                                            || self.is_autonomous_budget_exhausted(owner_id, now_ts)
                                    })
                            });
                        // Sticky capability-pinned protection: if this subtask requires specific
                        // platform/host capabilities (e.g. `["mac"]`) and no OTHER live capable
                        // node exists, keep `owner_node_id` bound instead of mis-routing cross-OS.
                        let can_reassign_elsewhere = if st.required_caps.is_empty() {
                            true
                        } else {
                            self.has_other_capable_node(
                                prev_owner.as_deref(),
                                &st.required_caps,
                                allow_wake,
                            )
                        };
                        if owner_unhealthy && can_reassign_elsewhere {
                            st.owner_node_id = None;
                        }
                        st.status = SubtaskStatus::Ready;
                        st.active_turn_id = None;
                        st.last_feedback = Some(match prev_owner {
                            Some(ref nid) if owner_unhealthy && can_reassign_elsewhere => format!(
                                "recovered_orphaned_running_subtask: previous owner {nid} unavailable past disconnect grace window; reassigning"
                            ),
                            Some(ref nid) if owner_unhealthy => format!(
                                "recovered_orphaned_running_subtask: pinned owner {nid} offline past grace window; holding for capable node"
                            ),
                            Some(ref nid) => format!(
                                "recovered_orphaned_running_subtask: no active turn on {nid} for >=90s; re-dispatching"
                            ),
                            None => {
                                "recovered_orphaned_running_subtask: re-dispatching".to_string()
                            }
                        });
                        st.updated_at = now_ts;
                        let mut store = self.lock_memory()?;
                        store.upsert_subtask(st)?;
                    }
                } else if st.status == SubtaskStatus::InReview && st.active_turn_id.is_some() {
                    let verifier_alive_on_turn =
                        st.verifier_node_id.as_deref().is_some_and(|vid| {
                            self.nodes.get_node(vid).ok().flatten().is_some_and(|rec| {
                                !matches!(
                                    rec.meta.lifecycle_state,
                                    LifecycleState::Offline
                                        | LifecycleState::Blocked
                                        | LifecycleState::Offboarded
                                ) && st.active_turn_id.as_deref().is_some_and(|tid| {
                                    rec.active_turns.iter().any(|t| t.turn_id == tid)
                                })
                            })
                        });
                    let verifier_in_disconnect_grace = st
                        .verifier_node_id
                        .as_deref()
                        .is_some_and(|vid| self.is_in_disconnect_grace_window(vid, now_ts));
                    let verifier_back_idle_without_turn =
                        st.verifier_node_id.as_deref().is_some_and(|vid| {
                            self.nodes.get_node(vid).ok().flatten().is_some_and(|rec| {
                                matches!(
                                    rec.meta.lifecycle_state,
                                    LifecycleState::Idle | LifecycleState::Sleeping
                                ) && st.active_turn_id.as_deref().is_some_and(|tid| {
                                    !rec.active_turns.iter().any(|t| t.turn_id == tid)
                                })
                            })
                        });
                    if !verifier_alive_on_turn
                        && !verifier_in_disconnect_grace
                        && (now_ts.saturating_sub(st.updated_at) >= 90
                            || verifier_back_idle_without_turn)
                    {
                        st.active_turn_id = None;
                        st.updated_at = now_ts;
                        let mut store = self.lock_memory()?;
                        store.upsert_subtask(st)?;
                    }
                }

                if st.status == SubtaskStatus::Pending {
                    let deps_done = st
                        .depends_on
                        .iter()
                        .all(|dep| status_map.get(dep) == Some(&SubtaskStatus::Done));
                    if deps_done {
                        st.status = SubtaskStatus::Ready;
                        st.updated_at = now_ts;
                        let mut store = self.lock_memory()?;
                        store.upsert_subtask(st)?;
                    }
                }

                if st.status == SubtaskStatus::Waiting {
                    let wake_due = st.wait_until_ts.is_none_or(|wake_at| now_ts >= wake_at);
                    if wake_due {
                        st.status = SubtaskStatus::Ready;
                        st.active_turn_id = None;
                        st.wait_until_ts = None;
                        st.wait_hold_locks = false;
                        st.updated_at = now_ts;
                        let mut store = self.lock_memory()?;
                        store.upsert_subtask(st)?;
                        drop(store);
                        let _ = self.append_event_log(&EventLogRecord {
                            event_id: self.next_event_id(),
                            space_id: Some(st.space_id.clone()),
                            actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                            op: OpCode::WorldStimulus,
                            payload: json!({
                                "trajectory_kind": "subtask_wake",
                                "goal_id": goal.goal_id,
                                "subtask_id": st.subtask_id,
                                "owner_node_id": st.owner_node_id,
                                "wait_reason": st.wait_reason,
                                "trigger": "timer_due",
                            }),
                            ts: now_ts,
                        });
                    } else if st.wait_hold_locks {
                        for lock in &st.resource_locks {
                            held_locks.insert(lock.clone());
                        }
                    }
                }

                if st.status == SubtaskStatus::Running {
                    for lock in &st.resource_locks {
                        held_locks.insert(lock.clone());
                    }
                }
            }

            active_boards.push((goal, subtasks));
        }

        // Pass 1: Prioritize `InReview` verifications ahead of new `Ready` dispatches so finished
        // work closes out and unlocks downstream DAG stages first. Never stack onto a `Busy` node.
        for (goal, subtasks) in &mut active_boards {
            for st in subtasks.iter_mut() {
                if st.status == SubtaskStatus::InReview
                    && st.active_turn_id.is_none()
                    && let Some(ref verifier) = st.verifier_node_id
                    && !self.is_node_draining(verifier)
                    && self.nodes.is_node_free_for_goal_turn(verifier, allow_wake)
                    && let Ok(dispatch) =
                        self.dispatch_subtask_verification(goal, st, verifier, now_ts)
                {
                    st.active_turn_id = Some(dispatch.payload.turn_id.clone());
                    st.updated_at = now_ts;
                    let mut store = self.lock_memory()?;
                    store.upsert_subtask(st)?;
                    outcome.dispatches.push(dispatch);
                }
            }
        }

        // Pass 2: Dispatch `Ready` subtasks respecting opaque `resource_locks`, hard
        // `required_caps`, and strict 1-in-flight autonomous turn per node (zero queue stacking).
        for (goal, subtasks) in &mut active_boards {
            for st in subtasks.iter_mut() {
                if st.status != SubtaskStatus::Ready {
                    continue;
                }
                if st.resource_locks.iter().any(|l| held_locks.contains(l)) {
                    // Wait cleanly in `Ready` until the active holder releases the opaque lock.
                    continue;
                }
                // Enforce hard `required_caps` constraint on pre-assigned owner whenever at least
                // one non-offboarded node in the space actually advertises those capabilities.
                // If ZERO nodes in the space match invented/free-form capability tags, preserve
                // the explicit `owner_node_id` instead of silently deadlocking in `Ready` forever.
                if !st.required_caps.is_empty()
                    && let Some(ref cur_owner) = st.owner_node_id
                    && self.space_has_node_matching_caps(&st.space_id, &st.required_caps)
                    && self
                        .nodes
                        .get_node(cur_owner)
                        .ok()
                        .flatten()
                        .is_some_and(|rec| {
                            !Self::node_satisfies_required_caps(&rec, &st.required_caps)
                        })
                {
                    st.owner_node_id = None;
                }
                // Phase 2: Self-organizing capability + empirical reputation assignment when
                // no owner was manually hardcoded (`owner_node_id == None`).
                if st.owner_node_id.is_none()
                    && let Some((chosen_owner, chosen_verifier)) = self
                        .select_best_owner_and_verifier_with_caps(
                            &st.space_id,
                            &st.content,
                            None,
                            &st.required_caps,
                            now_ts,
                        )
                {
                    st.owner_node_id = Some(chosen_owner.clone());
                    if st.verifier_node_id.is_none() && self.is_independent_verify_required() {
                        st.verifier_node_id = chosen_verifier.clone();
                    }
                    st.updated_at = now_ts;
                    let _ = self.append_event_log(&EventLogRecord {
                        event_id: self.next_event_id(),
                        space_id: Some(st.space_id.clone()),
                        actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                        op: OpCode::WorldStimulus,
                        payload: json!({
                            "trajectory_kind": "self_organize_assign",
                            "goal_id": goal.goal_id,
                            "subtask_id": st.subtask_id,
                            "owner_node_id": chosen_owner,
                            "verifier_node_id": chosen_verifier,
                            "required_caps": st.required_caps,
                        }),
                        ts: now_ts,
                    });
                }
                if !st.required_caps.is_empty() && st.owner_node_id.is_none() {
                    // No node currently satisfies hard `required_caps`; keep Ready without misrouting.
                    continue;
                }
                if let Some(ref owner) = st.owner_node_id.clone() {
                    if self.is_node_draining(owner)
                        || !self.nodes.is_node_free_for_goal_turn(owner, allow_wake)
                    {
                        // Owner is currently unavailable (Offline / Blocked / Draining / QuotaExhausted).
                        // After the owner-affinity grace window, rebalance to an eligible,
                        // capability-matched peer of compatible dispatch tier so work never stalls.
                        let waited_enough = now_ts.saturating_sub(st.updated_at)
                            >= DEFAULT_BUSY_OWNER_WORK_STEAL_SEC;
                        let mut rebalanced = false;
                        if st.active_turn_id.is_none() && waited_enough {
                            let owner_weight = self.node_dispatch_weight(owner);
                            if let Some((alt_owner, _)) = self
                                .select_best_owner_and_verifier_with_caps(
                                    &st.space_id,
                                    &st.content,
                                    Some(owner),
                                    &st.required_caps,
                                    now_ts,
                                )
                            {
                                let alt_is_eligible = !self.is_node_draining(&alt_owner)
                                    && self
                                        .nodes
                                        .is_node_free_for_goal_turn(&alt_owner, allow_wake);
                                let alt_weight = self.node_dispatch_weight(&alt_owner);
                                let tier_ok = alt_weight > PASSIVE_DISPATCH_WEIGHT_MAX
                                    && (owner_weight <= PASSIVE_DISPATCH_WEIGHT_MAX
                                        || alt_weight.saturating_mul(2) >= owner_weight);
                                if alt_is_eligible && tier_ok {
                                    let prev_owner = owner.clone();
                                    st.owner_node_id = Some(alt_owner.clone());
                                    if st.verifier_node_id.as_deref() == Some(alt_owner.as_str()) {
                                        st.verifier_node_id = Some(prev_owner.clone());
                                    }
                                    st.updated_at = now_ts;
                                    let _ = self.append_event_log(&EventLogRecord {
                                        event_id: self.next_event_id(),
                                        space_id: Some(st.space_id.clone()),
                                        actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                                        op: OpCode::WorldStimulus,
                                        payload: json!({
                                            "trajectory_kind": "self_organize_rebalance",
                                            "goal_id": goal.goal_id,
                                            "subtask_id": st.subtask_id,
                                            "from_owner_node_id": prev_owner,
                                            "owner_node_id": alt_owner,
                                            "verifier_node_id": st.verifier_node_id,
                                            "required_caps": st.required_caps,
                                            "reason": "owner_unavailable_peer_eligible",
                                        }),
                                        ts: now_ts,
                                    });
                                    rebalanced = true;
                                }
                            }
                        }
                        if !rebalanced {
                            // Wait cleanly in `Ready` until the owner recovers or a compatible peer is available.
                            continue;
                        }
                    }
                } else {
                    // Auto-route fallback: explicitly assign an eligible non-draining space member
                    // before dispatching so `submit_client_input_with_effort` can NEVER leak a heavy
                    // subtask onto a lightweight/passive teammate (`dispatch_weight <= PASSIVE_DISPATCH_WEIGHT_MAX`)
                    // when primary workers exist.
                    let chosen_owner: Option<(String, Option<String>)> = self
                        .select_best_owner_and_verifier_with_caps(
                            &st.space_id,
                            &st.content,
                            None,
                            &st.required_caps,
                            now_ts,
                        )
                        .filter(|(owner, _)| {
                            self.nodes.is_node_free_for_goal_turn(owner, allow_wake)
                        })
                        .or_else(|| {
                            let sp = self.spaces.get_space(&st.space_id).ok().flatten()?;
                            let members: Vec<String> = if sp.space_type == SpaceType::GlobalPublic
                                && sp.member_ids.is_empty()
                            {
                                self.list_nodes()
                                    .ok()
                                    .into_iter()
                                    .flatten()
                                    .map(|n| n.node_id)
                                    .collect()
                            } else {
                                sp.member_ids
                            };
                            let has_primary = members.iter().any(|m| {
                                self.node_dispatch_weight(m) > PASSIVE_DISPATCH_WEIGHT_MAX
                                    && self.nodes.get_node(m).ok().flatten().is_some_and(|rec| {
                                        rec.meta.lifecycle_state != LifecycleState::Offboarded
                                            && Self::node_satisfies_required_caps(
                                                &rec,
                                                &st.required_caps,
                                            )
                                    })
                            });
                            let mut eligible: Vec<(String, u16, bool)> = Vec::new();
                            for m in members {
                                if self.is_node_draining(&m) {
                                    continue;
                                }
                                let weight = self.node_dispatch_weight(&m);
                                if has_primary && weight <= PASSIVE_DISPATCH_WEIGHT_MAX {
                                    continue;
                                }
                                if !self.nodes.is_node_free_for_goal_turn(&m, allow_wake) {
                                    continue;
                                }
                                let Ok(Some(rec)) = self.nodes.get_node(&m) else {
                                    continue;
                                };
                                if !Self::node_satisfies_required_caps(&rec, &st.required_caps) {
                                    continue;
                                }
                                let is_idle = rec.meta.lifecycle_state == LifecycleState::Idle;
                                eligible.push((m, weight, is_idle));
                            }
                            eligible.sort_by(|a, b| {
                                b.1.cmp(&a.1)
                                    .then_with(|| b.2.cmp(&a.2))
                                    .then_with(|| a.0.cmp(&b.0))
                            });
                            eligible.into_iter().next().map(|(m, _, _)| (m, None))
                        });
                    let Some((owner_id, maybe_verifier)) = chosen_owner else {
                        continue;
                    };
                    st.owner_node_id = Some(owner_id.clone());
                    if self.is_independent_verify_required()
                        && (st.verifier_node_id.is_none()
                            || st.verifier_node_id.as_deref() == Some(owner_id.as_str()))
                        && maybe_verifier.is_some()
                    {
                        st.verifier_node_id = maybe_verifier;
                    }
                }
                self.hydrate_subtask_review_state(st);
                let mut prompt_obj = json!({
                    "kind": "goal_subtask",
                    "goal_id": goal.goal_id,
                    "objective": goal.objective,
                    "acceptance_criteria": goal.acceptance_criteria,
                    "subtask_id": st.subtask_id,
                    "content": st.content,
                    "retry": st.retries,
                    "max_retries": st.max_retries,
                    "review_round": st.review_rounds,
                    "max_review_rounds": st.max_review_rounds,
                    "last_feedback": st.last_feedback,
                    "complete_tool": WORLD_TOOL_SUBTASK_COMPLETE,
                    "yield_tool": WORLD_TOOL_SUBTASK_YIELD,
                    "artifact_tool": WORLD_TOOL_ARTIFACT_PUT,
                });
                if let Some(obj) = prompt_obj.as_object_mut() {
                    if let Some(ref dir) = st.human_directive {
                        obj.insert("human_decision_directive".to_string(), json!(dir));
                    }
                    if let Some(ref cp) = st.checkpoint {
                        obj.insert("resume_checkpoint".to_string(), json!(cp));
                    }
                    if let Some(ref wr) = st.wait_reason {
                        obj.insert("previous_wait_reason".to_string(), json!(wr));
                    }
                }
                let prompt = prompt_obj.to_string();
                let req = ClientInputPayload {
                    space_id: st.space_id.clone(),
                    target_node_id: st.owner_node_id.clone(),
                    input_type: 1,
                    content: prompt,
                };
                if let Ok(dispatch) = self.submit_client_input_with_effort(
                    &goal.created_by,
                    req,
                    st.reasoning_effort,
                    now_ts,
                ) {
                    st.status = SubtaskStatus::Running;
                    st.active_turn_id = Some(dispatch.payload.turn_id.clone());
                    st.updated_at = now_ts;
                    for lock in &st.resource_locks {
                        held_locks.insert(lock.clone());
                    }
                    let mut store = self.lock_memory()?;
                    store.upsert_subtask(st)?;
                    outcome.dispatches.push(dispatch);
                }
            }
        }

        Ok(outcome)
    }

    /// Automatic self-healing when a turn bound to an active Goal DAG subtask finishes:
    /// - If `status_code != 0` on a `Running` subtask, increments `retries`, records the failure
    ///   reason, fails over to a healthy distinct peer when available (`retries <= max_retries`),
    ///   and immediately advances the goal so the DAG never deadlocks on a broken/out-of-balance node.
    /// - If `status_code != 0` on an `InReview` subtask, clears `active_turn_id` so verification
    ///   can be retried or reassigned cleanly.
    /// - If `status_code == 0` on a still-`Running` subtask (turn ended without calling
    ///   `khora_subtask_complete`), clears `active_turn_id` so the 90s orphan guard can recover it.
    fn recover_subtask_after_turn_done(
        &self,
        node_id: &str,
        turn_id: &str,
        status_code: u16,
        output_excerpt: &str,
        now_ts: i64,
    ) -> Vec<DispatchInstruction> {
        let Ok(goals) = self.list_goals(None) else {
            return Vec::new();
        };
        let mut should_sweep = false;
        for goal in goals {
            if goal.status != GoalStatus::Active {
                continue;
            }
            let Ok(subtasks) = self
                .lock_memory()
                .and_then(|s| s.list_subtasks_for_goal(&goal.goal_id))
            else {
                continue;
            };
            for mut st in subtasks {
                if st.active_turn_id.as_deref() != Some(turn_id) {
                    continue;
                }
                if st.status == SubtaskStatus::Running {
                    st.active_turn_id = None;
                    st.updated_at = now_ts;
                    if status_code != 0 {
                        st.retries = st.retries.saturating_add(1);
                        let reason_snippet = if output_excerpt.is_empty() {
                            format!("owner_turn_failed(node={node_id}, code={status_code})")
                        } else {
                            format!(
                                "owner_turn_failed(node={node_id}, code={status_code}): {output_excerpt}"
                            )
                        };
                        st.last_feedback = Some(reason_snippet.clone());
                        if st.retries <= st.max_retries {
                            st.status = SubtaskStatus::Ready;
                            // Fail over away from the failing node only to a peer that satisfies
                            // hard `required_caps` (never misroute e.g. macOS builds to Windows).
                            if let Some((alt_owner, alt_verifier)) = self
                                .select_best_owner_and_verifier_with_caps(
                                    &st.space_id,
                                    &st.content,
                                    Some(node_id),
                                    &st.required_caps,
                                    now_ts,
                                )
                            {
                                st.owner_node_id = Some(alt_owner.clone());
                                if st.verifier_node_id.as_deref() == Some(alt_owner.as_str()) {
                                    st.verifier_node_id = alt_verifier;
                                }
                            } else if st.required_caps.is_empty() {
                                st.owner_node_id = None;
                            }
                            let _ = self.append_event_log(&EventLogRecord {
                                event_id: self.next_event_id(),
                                space_id: Some(st.space_id.clone()),
                                actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                                op: OpCode::WorldStimulus,
                                payload: json!({
                                    "trajectory_kind": "subtask_auto_failover",
                                    "goal_id": goal.goal_id,
                                    "subtask_id": st.subtask_id,
                                    "failed_node_id": node_id,
                                    "new_owner_node_id": st.owner_node_id,
                                    "status_code": status_code,
                                    "reason": reason_snippet,
                                }),
                                ts: now_ts,
                            });
                            should_sweep = true;
                        } else {
                            st.status = SubtaskStatus::Failed;
                            should_sweep = true;
                        }
                    }
                    if let Ok(mut store) = self.lock_memory() {
                        let _ = store.upsert_subtask(&st);
                    }
                } else if st.status == SubtaskStatus::InReview && status_code != 0 {
                    st.active_turn_id = None;
                    st.updated_at = now_ts;
                    st.last_feedback = Some(format!(
                        "verifier_turn_failed(node={node_id}, code={status_code}): {output_excerpt}"
                    ));
                    if let Ok(mut store) = self.lock_memory() {
                        let _ = store.upsert_subtask(&st);
                    }
                }
            }
        }
        // Whenever the finishing node is now free (`Idle` with 0 active turns) and any active goal
        // has a waiting `Ready` or un-dispatched `InReview` subtask, immediately sweep so queued
        // subtasks start with zero polling delay instead of waiting for the next maintenance tick.
        if !should_sweep && self.nodes.is_node_free_for_goal_turn(node_id, false) {
            if let Ok(all_goals) = self.list_goals(None) {
                for g in all_goals {
                    if g.status != GoalStatus::Active {
                        continue;
                    }
                    if let Ok(sts) = self
                        .lock_memory()
                        .and_then(|s| s.list_subtasks_for_goal(&g.goal_id))
                        && sts.iter().any(|s| {
                            s.status == SubtaskStatus::Ready
                                || (s.status == SubtaskStatus::InReview
                                    && s.active_turn_id.is_none())
                        })
                    {
                        should_sweep = true;
                        break;
                    }
                }
            }
        }
        if !should_sweep {
            return Vec::new();
        }
        self.sweep_goal_boards(now_ts)
            .map(|o| o.dispatches)
            .unwrap_or_default()
    }

    /// Reports execution completion or failure of a Goal DAG subtask:
    /// - `ok = true` with a distinct `verifier_node_id` moves the subtask to `InReview (3)` and
    ///   auto-dispatches a verification turn to `verifier_node_id`.
    /// - `ok = true` without a separate verifier marks `Done (4)` and unlocks downstream DAG tasks.
    /// - `ok = false` self-heals by retrying (if `retries < max_retries`) or marks `Failed (5)`.
    pub fn complete_subtask(
        &self,
        actor_id: &str,
        subtask_id: &str,
        ok: bool,
        summary: String,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let (mut st, goal) = {
            let store = self.lock_memory()?;
            let st = store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?;
            let goal = store
                .get_goal(&st.goal_id)?
                .ok_or(ErrCode::InvalidPayload)?;
            (st, goal)
        };
        if let Some(ref owner) = st.owner_node_id
            && owner != actor_id
            && !Self::is_admin_actor(actor_id)
        {
            return Err(ErrCode::PermissionDenied);
        }
        if !matches!(st.status, SubtaskStatus::Running | SubtaskStatus::Ready) {
            return Err(ErrCode::InvalidPayload);
        }

        st.result_summary = Some(summary.clone());
        st.active_turn_id = None;
        st.wait_until_ts = None;
        st.wait_reason = None;
        st.wait_hold_locks = false;
        st.updated_at = now_ts;

        if ok {
            // Track 1: Late-binding independent peer verifier when `require_independent_verify`
            // guardrail is enabled (or `verifier_node_id == None / self`), preventing self-review
            // whenever another live/sleeping/busy peer exists in the space.
            let mut effective_verifier = st.verifier_node_id.clone().filter(|v| v != actor_id);
            if effective_verifier.is_none()
                && self.is_independent_verify_required()
                && let Some(late_v) = self.select_distinct_verifier(&st.space_id, actor_id, now_ts)
            {
                st.verifier_node_id = Some(late_v.clone());
                effective_verifier = Some(late_v.clone());
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: Some(st.space_id.clone()),
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "late_bind_verifier",
                        "goal_id": goal.goal_id,
                        "subtask_id": st.subtask_id,
                        "owner_node_id": actor_id,
                        "verifier_node_id": late_v,
                    }),
                    ts: now_ts,
                });
            }

            if let Some(verifier) = effective_verifier {
                let _sweep_guard = self
                    .goal_sweep_lock
                    .lock()
                    .map_err(|_| ErrCode::InternalError)?;
                st.status = SubtaskStatus::InReview;
                let mut dispatches = Vec::new();
                let allow_wake = !self.is_strict_sleep_guard_enabled();
                if !self.is_autonomy_paused()
                    && !self.is_node_draining(&verifier)
                    && self.nodes.is_node_free_for_goal_turn(&verifier, allow_wake)
                    && let Ok(dispatch) =
                        self.dispatch_subtask_verification(&goal, &st, &verifier, now_ts)
                {
                    st.active_turn_id = Some(dispatch.payload.turn_id.clone());
                    dispatches.push(dispatch);
                }
                let mut store = self.lock_memory()?;
                store.upsert_subtask(&st)?;
                return Ok((st, dispatches));
            }
            st.status = SubtaskStatus::Done;
            {
                let mut store = self.lock_memory()?;
                store.upsert_subtask(&st)?;
            }
            let sweep = self.sweep_goal_boards(now_ts)?;
            return Ok((st, sweep.dispatches));
        }

        self.handle_subtask_failure_or_rejection(st, summary, now_ts)
    }

    /// Records the independent verifier's decision (`approved = true/false`) on an `InReview (3)`
    /// Fetches a single persisted subtask by `subtask_id`.
    pub fn get_subtask(&self, subtask_id: &str) -> Result<Option<SubtaskRecord>, ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?
        };
        if let Some(ref mut rec) = st {
            self.hydrate_subtask_review_state(rec);
        }
        Ok(st)
    }

    /// Lists all subtasks currently paused in `SubtaskStatus::NeedsDecision (7)`, newest first,
    /// hydrated with their full review history and decision brief.
    pub fn list_subtasks_needing_decision(&self) -> Result<Vec<SubtaskRecord>, ErrCode> {
        let mut items: Vec<SubtaskRecord> = {
            let store = self.lock_memory()?;
            store
                .list_all_subtasks()?
                .into_iter()
                .filter(|s| s.status == SubtaskStatus::NeedsDecision)
                .collect()
        };
        for st in &mut items {
            self.hydrate_subtask_review_state(st);
        }
        items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(items)
    }

    fn load_subtask_review_state(&self, subtask_id: &str) -> SubtaskReviewState {
        self.get_ext_doc(WORLD_SUBTASK_REVIEWS_EXT_NS, subtask_id)
            .ok()
            .and_then(|d| serde_json::from_value::<SubtaskReviewState>(d.data).ok())
            .unwrap_or_default()
    }

    fn save_subtask_review_state(
        &self,
        subtask_id: &str,
        review: &SubtaskReviewState,
        now_ts: i64,
    ) {
        if let Ok(val) = serde_json::to_value(review) {
            let _ = self.put_ext_doc(WORLD_SUBTASK_REVIEWS_EXT_NS, subtask_id, val, now_ts);
        }
    }

    fn hydrate_subtask_review_state(&self, st: &mut SubtaskRecord) {
        let review = self.load_subtask_review_state(&st.subtask_id);
        st.review_rounds = review.review_rounds;
        st.max_review_rounds = review.max_review_rounds.max(1);
        st.review_history = review.review_history;
        st.human_directive = review.human_directive;
        st.decision_brief = review.decision_brief;
    }

    /// Lists non-blocking follow-up items recorded under `world.followups/<goal_id>`.
    pub fn list_goal_followups(&self, goal_id: &str) -> Vec<GoalFollowupItem> {
        self.get_ext_doc(WORLD_FOLLOWUPS_EXT_NS, goal_id)
            .ok()
            .and_then(|d| {
                d.data
                    .get("items")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<Vec<GoalFollowupItem>>(v).ok())
            })
            .unwrap_or_default()
    }

    /// Appends non-blocking follow-up items under `world.followups/<goal_id>` without blocking
    /// the main Goal DAG.
    pub fn record_goal_followups(
        &self,
        goal_id: &str,
        source_subtask_id: &str,
        filed_by: &str,
        summaries: &[String],
        arbitrated_by: Option<&str>,
        now_ts: i64,
    ) -> Result<Vec<GoalFollowupItem>, ErrCode> {
        let cleaned: Vec<String> = summaries
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(600).collect::<String>())
            .take(20)
            .collect();
        if cleaned.is_empty() {
            return Ok(Vec::new());
        }
        let mut existing = self.list_goal_followups(goal_id);
        let mut added = Vec::with_capacity(cleaned.len());
        for summary in cleaned {
            let item = GoalFollowupItem {
                followup_id: format!("fu_{}", self.next_event_id()),
                goal_id: goal_id.to_string(),
                source_subtask_id: source_subtask_id.to_string(),
                filed_by: filed_by.to_string(),
                summary,
                arbitrated_by: arbitrated_by.map(ToString::to_string),
                resolved: false,
                created_at: now_ts,
            };
            existing.push(item.clone());
            added.push(item);
        }
        let _ = self.put_ext_doc(
            WORLD_FOLLOWUPS_EXT_NS,
            goal_id,
            json!({ "items": existing, "updated_at": now_ts }),
            now_ts,
        )?;
        Ok(added)
    }

    /// Verifier-only (or admin) decision for an `InReview (3)` subtask:
    /// approves -> `Done (4)` + unlocks downstream DAG (and records optional non-blocking followups);
    /// rejects -> self-heals with reviewer feedback (`retries += 1`, auto re-dispatch to owner)
    /// or marks subtask `Failed` (emitting `subtask_blocked` stimulus while isolating parallel branches).
    pub fn verify_subtask(
        &self,
        verifier_id: &str,
        subtask_id: &str,
        approved: bool,
        feedback: String,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let (st, dispatches, _) = self.verify_subtask_with_followups(
            verifier_id,
            subtask_id,
            approved,
            feedback,
            &[],
            None,
            now_ts,
        )?;
        Ok((st, dispatches))
    }

    /// Extended verifier decision supporting conditional approval (`approve_with_followups`):
    /// marks the subtask `Done` to keep main-path delivery unblocked while persisting non-blocking
    /// edge-case follow-up items under `world.followups/<goal_id>`.
    pub fn verify_subtask_with_followups(
        &self,
        verifier_id: &str,
        subtask_id: &str,
        approved: bool,
        feedback: String,
        followups: &[String],
        arbitrated_by: Option<&str>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>, Vec<GoalFollowupItem>), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if st.status != SubtaskStatus::InReview {
            return Err(ErrCode::InvalidPayload);
        }
        if st.verifier_node_id.as_deref() != Some(verifier_id) && !Self::is_admin_actor(verifier_id)
        {
            return Err(ErrCode::PermissionDenied);
        }

        st.active_turn_id = None;
        st.updated_at = now_ts;

        if approved {
            let mut review = self.load_subtask_review_state(&st.subtask_id);
            let round_num = review.review_rounds.saturating_add(1);
            review.review_history.push(ReviewRoundRecord {
                round: round_num,
                verifier_node_id: verifier_id.to_string(),
                approved: true,
                owner_summary: st.result_summary.clone(),
                feedback: feedback.clone(),
                ts: now_ts,
            });
            review.decision_brief = None;
            self.save_subtask_review_state(&st.subtask_id, &review, now_ts);

            st.status = SubtaskStatus::Done;
            if !feedback.trim().is_empty() {
                st.last_feedback = Some(feedback);
            }
            let recorded_followups = self
                .record_goal_followups(
                    &st.goal_id,
                    &st.subtask_id,
                    verifier_id,
                    followups,
                    arbitrated_by,
                    now_ts,
                )
                .unwrap_or_default();
            {
                let mut store = self.lock_memory()?;
                store.upsert_subtask(&st)?;
            }
            let sweep = self.sweep_goal_boards(now_ts)?;
            self.hydrate_subtask_review_state(&mut st);
            return Ok((st, sweep.dispatches, recorded_followups));
        }

        let (latest, dispatches) =
            self.handle_subtask_review_rejection(st, verifier_id, feedback, now_ts)?;
        Ok((latest, dispatches, Vec::new()))
    }

    /// Handles a peer-review rejection separately from execution failures:
    /// - Increments `review_rounds` (never execution `retries`).
    /// - Records the full round (owner delivery + verifier feedback) into `review_history`.
    /// - While under `max_review_rounds`, returns the subtask to `Ready` for another revision.
    /// - At `max_review_rounds`, pauses cleanly in `SubtaskStatus::NeedsDecision (7)` (NOT `Failed`),
    ///   generates a complete human-readable Decision Brief, and publishes `subtask_needs_decision`.
    fn handle_subtask_review_rejection(
        &self,
        mut st: SubtaskRecord,
        verifier_id: &str,
        feedback: String,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let subtask_id = st.subtask_id.clone();
        let mut review = self.load_subtask_review_state(&subtask_id);
        review.review_rounds = review.review_rounds.saturating_add(1);
        review.review_history.push(ReviewRoundRecord {
            round: review.review_rounds,
            verifier_node_id: verifier_id.to_string(),
            approved: false,
            owner_summary: st.result_summary.clone(),
            feedback: feedback.clone(),
            ts: now_ts,
        });

        st.active_turn_id = None;
        st.last_feedback = Some(feedback.clone());
        st.updated_at = now_ts;

        if review.review_rounds < review.max_review_rounds {
            review.decision_brief = None;
            st.status = SubtaskStatus::Ready;
            self.save_subtask_review_state(&subtask_id, &review, now_ts);
        } else {
            st.status = SubtaskStatus::NeedsDecision;
            let goal_opt = self
                .lock_memory()
                .ok()
                .and_then(|s| s.get_goal(&st.goal_id).ok().flatten());
            let (brief, convergence_signal) =
                build_review_decision_brief(goal_opt.as_ref(), &st, &review);
            review.decision_brief = Some(brief.clone());
            self.save_subtask_review_state(&subtask_id, &review, now_ts);

            self.events
                .publish_world_stimulus(WorldStimulusBroadcastPayload {
                    event_id: self.next_event_id(),
                    target_node_id: st
                        .owner_node_id
                        .clone()
                        .unwrap_or_else(|| "admin".to_string()),
                    source_node_id: Some(WORLD_RULE_ACTOR_ID.to_string()),
                    stimulus_kind: None,
                    trajectory_kind: "subtask_needs_decision".to_string(),
                    room_id: Some(st.space_id.clone()),
                    data: json!({
                        "goal_id": st.goal_id,
                        "subtask_id": st.subtask_id,
                        "owner_node_id": st.owner_node_id,
                        "verifier_node_id": verifier_id,
                        "review_rounds": review.review_rounds,
                        "max_review_rounds": review.max_review_rounds,
                        "convergence_signal": convergence_signal,
                        "owner_summary": st.result_summary,
                        "feedback": feedback,
                        "decision_brief": brief,
                        "review_history": review.review_history,
                    }),
                });
        }
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }
        let sweep = self.sweep_goal_boards(now_ts)?;
        let mut latest = {
            let store = self.lock_memory()?;
            store.get_subtask(&subtask_id)?.unwrap_or(st)
        };
        self.hydrate_subtask_review_state(&mut latest);
        Ok((latest, sweep.dispatches))
    }

    fn handle_subtask_failure_or_rejection(
        &self,
        mut st: SubtaskRecord,
        feedback: String,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let subtask_id = st.subtask_id.clone();
        st.active_turn_id = None;
        st.last_feedback = Some(feedback);
        st.updated_at = now_ts;
        if st.retries < st.max_retries {
            st.retries = st.retries.saturating_add(1);
            st.status = SubtaskStatus::Ready;
        } else {
            st.status = SubtaskStatus::Failed;
            self.events
                .publish_world_stimulus(WorldStimulusBroadcastPayload {
                    event_id: self.next_event_id(),
                    target_node_id: st
                        .owner_node_id
                        .clone()
                        .unwrap_or_else(|| "admin".to_string()),
                    source_node_id: Some(WORLD_RULE_ACTOR_ID.to_string()),
                    stimulus_kind: None,
                    trajectory_kind: "subtask_blocked".to_string(),
                    room_id: Some(st.space_id.clone()),
                    data: json!({
                        "goal_id": st.goal_id,
                        "subtask_id": st.subtask_id,
                        "owner_node_id": st.owner_node_id,
                        "verifier_node_id": st.verifier_node_id,
                        "retries": st.retries,
                        "max_retries": st.max_retries,
                        "feedback": st.last_feedback,
                    }),
                });
        }
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }
        let sweep = self.sweep_goal_boards(now_ts)?;
        let latest = {
            let store = self.lock_memory()?;
            store.get_subtask(&subtask_id)?.unwrap_or(st)
        };
        Ok((latest, sweep.dispatches))
    }

    /// Loads the persisted per-goal budget state (`world.goal_budgets/<goal_id>`).
    pub fn get_goal_budget(&self, goal_id: &str) -> GoalBudgetState {
        self.get_ext_doc(WORLD_GOAL_BUDGETS_EXT_NS, goal_id)
            .ok()
            .and_then(|doc| serde_json::from_value::<GoalBudgetState>(doc.data).ok())
            .unwrap_or_else(|| GoalBudgetState {
                goal_id: goal_id.to_string(),
                ..GoalBudgetState::default()
            })
    }

    fn save_goal_budget(&self, budget: &GoalBudgetState, now_ts: i64) -> Result<(), ErrCode> {
        let val = serde_json::to_value(budget).map_err(|_| ErrCode::InvalidPayload)?;
        let _ = self.put_ext_doc(WORLD_GOAL_BUDGETS_EXT_NS, &budget.goal_id, val, now_ts)?;
        Ok(())
    }

    /// Updates the soft/hard USD budget cap for a single goal. Raising `hard_usd` above `spent_usd`
    /// (or disabling it with `0.0`) automatically clears `hard_paused`.
    pub fn set_goal_budget(
        &self,
        goal_id: &str,
        soft_usd: f64,
        hard_usd: f64,
        now_ts: i64,
    ) -> Result<GoalBudgetState, ErrCode> {
        if !soft_usd.is_finite() || !hard_usd.is_finite() || soft_usd < 0.0 || hard_usd < 0.0 {
            return Err(ErrCode::InvalidPayload);
        }
        let mut cur = self.get_goal_budget(goal_id);
        cur.goal_id = goal_id.to_string();
        cur.soft_usd = soft_usd;
        cur.hard_usd = hard_usd;
        if hard_usd <= 0.0 || cur.spent_usd < hard_usd {
            cur.hard_paused = false;
        }
        if soft_usd <= 0.0 || cur.spent_usd < soft_usd {
            cur.soft_alerted = false;
        }
        cur.updated_at = now_ts;
        self.save_goal_budget(&cur, now_ts)?;
        Ok(cur)
    }

    fn record_goal_turn_cost(
        &self,
        goal_id: &str,
        node_id: &str,
        usage: &UsageStats,
        now_ts: i64,
    ) {
        let pricing = self.get_node_pricing(node_id).unwrap_or_default();
        let cost = estimate_usage_cost_usd(
            usage.in_tokens,
            usage.cached_in_tokens,
            usage.out_tokens,
            &pricing,
        );
        let mut cur = self.get_goal_budget(goal_id);
        cur.goal_id = goal_id.to_string();
        cur.spent_usd += cost;
        cur.turns = cur.turns.saturating_add(1);
        cur.updated_at = now_ts;
        let emit_soft = cur.soft_usd > 0.0 && cur.spent_usd >= cur.soft_usd && !cur.soft_alerted;
        if emit_soft {
            cur.soft_alerted = true;
        }
        let _ = self.save_goal_budget(&cur, now_ts);
        if emit_soft {
            self.events
                .publish_world_stimulus(WorldStimulusBroadcastPayload {
                    event_id: self.next_event_id(),
                    target_node_id: node_id.to_string(),
                    source_node_id: Some(WORLD_RULE_ACTOR_ID.to_string()),
                    stimulus_kind: None,
                    trajectory_kind: "goal_budget_warning".to_string(),
                    room_id: None,
                    data: json!({
                        "goal_id": goal_id,
                        "spent_usd": (cur.spent_usd * 10_000.0).round() / 10_000.0,
                        "soft_usd": cur.soft_usd,
                        "hard_usd": cur.hard_usd,
                        "turns": cur.turns,
                    }),
                });
        }
    }

    /// Human decision: grant extra peer-review revision rounds (and an optional 1-line tie-breaker
    /// directive injected into subsequent owner & verifier turns) to a `NeedsDecision`, `Failed`,
    /// or `InReview` subtask, reactivating a `Blocked`/`Failed` parent goal immediately.
    pub fn continue_subtask_decision(
        &self,
        subtask_id: &str,
        extra_rounds: u8,
        directive: Option<String>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        let bump = extra_rounds.clamp(1, 10);
        let mut review = self.load_subtask_review_state(subtask_id);
        review.max_review_rounds = review
            .max_review_rounds
            .max(review.review_rounds)
            .saturating_add(bump);
        review.decision_brief = None;
        if let Some(dir) = directive.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            review.human_directive = Some(dir.to_string());
            let existing = st.last_feedback.as_deref().unwrap_or("").trim();
            st.last_feedback = Some(if existing.is_empty() {
                format!("[Human Decision Directive] {dir}")
            } else {
                format!("[Human Decision Directive] {dir}\n\n[Previous Verifier Feedback] {existing}")
            });
        }
        self.save_subtask_review_state(subtask_id, &review, now_ts);

        if st.status == SubtaskStatus::Failed {
            st.max_retries = st.max_retries.saturating_add(bump);
        }
        st.status = SubtaskStatus::Ready;
        st.active_turn_id = None;
        st.updated_at = now_ts;
        let goal_id = st.goal_id.clone();
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
            if let Some(mut goal) = store.get_goal(&goal_id)?
                && matches!(goal.status, GoalStatus::Failed | GoalStatus::Blocked)
            {
                goal.status = GoalStatus::Active;
                goal.updated_at = now_ts;
                store.upsert_goal(&goal)?;
            }
        }
        let sweep = self.sweep_goal_boards(now_ts)?;
        let mut latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        self.hydrate_subtask_review_state(&mut latest);
        Ok((latest, sweep.dispatches))
    }

    /// Human decision: explicitly stop/abandon a paused or active subtask as `Failed (5)` so it
    /// stops spending tokens and lets the DAG settle cleanly.
    pub fn drop_subtask_decision(
        &self,
        subtask_id: &str,
        reason: Option<String>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        let mut review = self.load_subtask_review_state(subtask_id);
        review.decision_brief = None;
        self.save_subtask_review_state(subtask_id, &review, now_ts);

        let clean_reason = reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("stopped_by_human_decision");
        st.status = SubtaskStatus::Failed;
        st.active_turn_id = None;
        st.last_feedback = Some(format!("human_dropped: {clean_reason}"));
        st.updated_at = now_ts;
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }
        let sweep = self.sweep_goal_boards(now_ts)?;
        let mut latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        self.hydrate_subtask_review_state(&mut latest);
        Ok((latest, sweep.dispatches))
    }

    /// Admin recovery: grants extra retries (or extra review rounds for `NeedsDecision`) and
    /// resets the subtask to `Ready`, reactivating a `Blocked`/`Failed` parent goal immediately.
    pub fn retry_failed_subtask(
        &self,
        subtask_id: &str,
        extra_retries: u32,
        note: Option<String>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let bump = u8::try_from(extra_retries.clamp(1, 10)).unwrap_or(1);
        let cur_status = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
                .status
        };
        if cur_status == SubtaskStatus::NeedsDecision {
            return self.continue_subtask_decision(subtask_id, bump, note, now_ts);
        }
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        st.max_retries = st.max_retries.saturating_add(bump);
        st.status = SubtaskStatus::Ready;
        st.active_turn_id = None;
        if let Some(n) = note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            st.last_feedback = Some(format!("admin_retry: {n}"));
        }
        st.updated_at = now_ts;
        let goal_id = st.goal_id.clone();
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
            if let Some(mut goal) = store.get_goal(&goal_id)?
                && matches!(goal.status, GoalStatus::Failed | GoalStatus::Blocked)
            {
                goal.status = GoalStatus::Active;
                goal.updated_at = now_ts;
                store.upsert_goal(&goal)?;
            }
        }
        let sweep = self.sweep_goal_boards(now_ts)?;
        let mut latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        self.hydrate_subtask_review_state(&mut latest);
        Ok((latest, sweep.dispatches))
    }

    /// Admin override: accepts a `NeedsDecision`, `Failed`, `InReview`, or `Ready` subtask as
    /// `Done` (archiving remaining verifier feedback as a non-blocking follow-up), reactivates
    /// a `Blocked`/`Failed` parent goal, and immediately unblocks downstream DAG subtasks.
    pub fn accept_subtask_override(
        &self,
        subtask_id: &str,
        note: Option<String>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if !matches!(
            st.status,
            SubtaskStatus::NeedsDecision
                | SubtaskStatus::Failed
                | SubtaskStatus::InReview
                | SubtaskStatus::Ready
        ) {
            return Err(ErrCode::InvalidPayload);
        }
        let mut review = self.load_subtask_review_state(subtask_id);
        review.decision_brief = None;
        if let Some(last_fb) = st
            .last_feedback
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with("admin_override_accepted:"))
        {
            let _ = self.record_goal_followups(
                &st.goal_id,
                &st.subtask_id,
                "admin_override",
                &[last_fb.chars().take(280).collect()],
                Some("human_decision"),
                now_ts,
            );
        }
        self.save_subtask_review_state(subtask_id, &review, now_ts);

        st.status = SubtaskStatus::Done;
        st.active_turn_id = None;
        let clean_note = note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("accepted_by_admin_override");
        st.last_feedback = Some(format!("admin_override_accepted: {clean_note}"));
        st.updated_at = now_ts;
        let goal_id = st.goal_id.clone();
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
            if let Some(mut goal) = store.get_goal(&goal_id)?
                && matches!(goal.status, GoalStatus::Failed | GoalStatus::Blocked)
            {
                goal.status = GoalStatus::Active;
                goal.updated_at = now_ts;
                store.upsert_goal(&goal)?;
            }
        }
        let sweep = self.sweep_goal_boards(now_ts)?;
        let mut latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        self.hydrate_subtask_review_state(&mut latest);
        Ok((latest, sweep.dispatches))
    }

    fn dispatch_subtask_verification(
        &self,
        goal: &GoalRecord,
        st: &SubtaskRecord,
        verifier_node_id: &str,
        now_ts: i64,
    ) -> Result<DispatchInstruction, ErrCode> {
        let review = self.load_subtask_review_state(&st.subtask_id);
        let verify_round = review.review_rounds.saturating_add(1);
        let mut prompt_val = json!({
            "kind": "goal_subtask_verify",
            "goal_id": goal.goal_id,
            "objective": goal.objective,
            "acceptance_criteria": goal.acceptance_criteria,
            "subtask_id": st.subtask_id,
            "owner_node_id": st.owner_node_id,
            "content": st.content,
            "result_summary": st.result_summary,
            "verify_round": verify_round,
            "max_review_rounds": review.max_review_rounds,
            "previous_feedback": st.last_feedback,
            "verify_tool": WORLD_TOOL_SUBTASK_VERIFY,
            "artifact_tool": WORLD_TOOL_ARTIFACT_PUT,
        });
        if let Some(obj) = prompt_val.as_object_mut() {
            if let Some(ref dir) = review.human_directive {
                obj.insert("human_decision_directive".to_string(), json!(dir));
            }
            if !review.review_history.is_empty() {
                let compact_hist: Vec<Value> = review
                    .review_history
                    .iter()
                    .rev()
                    .take(4)
                    .rev()
                    .map(|r| {
                        json!({
                            "round": r.round,
                            "verifier": r.verifier_node_id,
                            "approved": r.approved,
                            "feedback": r.feedback.chars().take(240).collect::<String>(),
                        })
                    })
                    .collect();
                obj.insert("review_history".to_string(), Value::Array(compact_hist));
            }
        }
        let prompt = prompt_val.to_string();
        let from_id = st.owner_node_id.as_deref().unwrap_or(&goal.created_by);
        self.submit_client_input(
            from_id,
            ClientInputPayload {
                space_id: st.space_id.clone(),
                target_node_id: Some(verifier_node_id.to_string()),
                input_type: 1,
                content: prompt,
            },
            now_ts,
        )
    }

    fn distill_completed_goal_card(
        &self,
        goal: &GoalRecord,
        subtasks: &[SubtaskRecord],
        now_ts: i64,
    ) -> Result<String, ErrCode> {
        let results: Vec<String> = subtasks
            .iter()
            .filter_map(|s| {
                s.result_summary
                    .as_deref()
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(|r| format!("{}:{r}", s.subtask_id))
            })
            .collect();
        let summary = truncate_essence(
            &format!(
                "[goal:{}] {} | {}",
                goal.goal_id,
                goal.objective,
                results.join("; ")
            ),
            MAX_PROPOSED_ESSENCE_CHARS,
        );
        let source_ids: Vec<String> = subtasks.iter().map(|s| s.subtask_id.clone()).collect();
        let card = MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::SpaceShared,
            owner_id: goal.space_id.clone(),
            mem_tier: MemTier::Hot,
            pinned: true,
            summary,
            entity_ids: vec![DISTILLED_KNOWLEDGE_TAG.to_string(), goal.goal_id.clone()],
            source_event_ids: source_ids,
            importance: 0.95,
            heat_score: 0.95,
            recall_count: 0,
            created_at: now_ts,
            last_recalled_at: now_ts,
        };
        let mut store = self.lock_memory()?;
        store.write_card(card)
    }

    fn evolve_collaborative_state_after_turn(
        &self,
        node_id: &str,
        from_id: &str,
        space_id: &str,
        status_code: u16,
        output_excerpt: &str,
        now_ts: i64,
    ) {
        // 1. Deterministic 0-Token passive turn metric deltas when METRIC_INJECTION is active.
        //    Prefers declarative `turn_metric_deltas` from `world.manifest/default` (zero worldview
        //    hardcoding); falls back to legacy `ENERGY_TURN_DRAIN` on `energy` when absent.
        if let Ok(Some(rec)) = self.nodes.get_node(node_id)
            && rec
                .meta
                .feature_flags
                .contains(FeatureFlags::METRIC_INJECTION)
        {
            let manifest_turn_deltas: Option<Vec<(String, f32)>> = self
                .get_ext_doc(WORLD_MANIFEST_EXT_NS, "default")
                .ok()
                .and_then(|d| {
                    d.data
                        .get("turn_metric_deltas")
                        .and_then(Value::as_object)
                        .map(|obj| {
                            obj.iter()
                                .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n as f32)))
                                .collect::<Vec<_>>()
                        })
                })
                .filter(|v| !v.is_empty());
            if let Some(deltas) = manifest_turn_deltas {
                for (metric_id, delta) in deltas {
                    let prev = rec.meta.metrics.get(&metric_id).copied().unwrap_or(0.5);
                    let next_val = (prev + delta).clamp(0.0, 1.0);
                    let _ = self.update_node_metric(node_id, &metric_id, next_val);
                }
            } else if let Some(&cur_energy) = rec.meta.metrics.get("energy") {
                let next_energy = (cur_energy - ENERGY_TURN_DRAIN).clamp(0.0, 1.0);
                let _ = self.update_node_metric(node_id, "energy", next_energy);
            }
        }

        // 2. Engine-driven peer RelationImpression evolution after peer collaboration.
        //    Guard against self-turns, synthetic World-Rule reflection turns (`world_rule`),
        //    and neutral World Sensory Stimulus turns (`world_stimulus`) so sensory turns
        //    never auto-nudge relation affinity blindly (the Agent decides via `khora.update_relation`).
        if from_id != node_id
            && from_id != WORLD_RULE_ACTOR_ID
            && from_id != WORLD_STIMULUS_ACTOR_ID
            && let Ok(Some(peer_rec)) = self.nodes.get_node(from_id)
            && peer_rec.meta.lifecycle_state != LifecycleState::Offboarded
        {
            let delta = if status_code == 0 {
                COLLAB_AFFINITY_DELTA
            } else {
                -COLLAB_AFFINITY_DELTA
            };
            self.nudge_peer_relation(
                node_id,
                from_id,
                space_id,
                status_code,
                output_excerpt,
                delta,
                now_ts,
            );
            self.nudge_peer_relation(
                from_id,
                node_id,
                space_id,
                status_code,
                output_excerpt,
                delta,
                now_ts,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn nudge_peer_relation(
        &self,
        source: &str,
        target: &str,
        space_id: &str,
        status_code: u16,
        output_excerpt: &str,
        delta: f32,
        now_ts: i64,
    ) {
        let Ok(Some(src_rec)) = self.nodes.get_node(source) else {
            return;
        };
        if !src_rec
            .meta
            .feature_flags
            .contains(FeatureFlags::RELATION_IMPRESSION)
        {
            return;
        }
        let existing = self
            .list_relations(source)
            .ok()
            .and_then(|rels| rels.into_iter().find(|r| r.target_node_id == target));
        let (base_affinity, note) = match existing {
            Some(rel) => (
                rel.affinity,
                build_collab_relation_note(Some(&rel.note), space_id, status_code, output_excerpt),
            ),
            None => (
                0.5_f32,
                build_collab_relation_note(None, space_id, status_code, output_excerpt),
            ),
        };
        let next_affinity = (base_affinity + delta).clamp(-1.0, 1.0);
        if let Ok(saved) = self.upsert_relation(
            source,
            target,
            RelationUpsertBody {
                affinity: next_affinity,
                note,
            },
            now_ts,
        ) {
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: Some(space_id.to_string()),
                actor_id: source.to_string(),
                op: OpCode::NodeMetaSync,
                payload: json!({
                    "rule": "relation_collab",
                    "source_node_id": saved.source_node_id,
                    "target_node_id": saved.target_node_id,
                    "affinity": saved.affinity,
                    "note": saved.note,
                    "status_code": status_code,
                }),
                ts: now_ts,
            });
        }
    }

    /// Ensures the baseline `RelationImpression` for `node_id -> target_node_id` exists/updates
    /// in SQLite (validating `RELATION_IMPRESSION` and both nodes), returning `(relation, resolved_space_id)`.
    pub fn ensure_relation_reflection_baseline(
        &self,
        node_id: &str,
        target_node_id: &str,
        space_id: Option<&str>,
        context_excerpt: Option<&str>,
        now_ts: i64,
    ) -> Result<(RelationImpression, Option<String>), ErrCode> {
        let target_id = target_node_id.trim();
        if target_id.is_empty() || target_id == node_id {
            return Err(ErrCode::InvalidPayload);
        }

        let src_rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if src_rec.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let tgt_rec = self
            .nodes
            .get_node(target_id)?
            .ok_or(ErrCode::NodeNotFound)?;
        if tgt_rec.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if !src_rec
            .meta
            .feature_flags
            .contains(FeatureFlags::RELATION_IMPRESSION)
        {
            return Err(ErrCode::PermissionDenied);
        }

        let resolved_space_id =
            if let Some(raw_sid) = space_id.map(str::trim).filter(|s| !s.is_empty()) {
                let space = self
                    .spaces
                    .get_space(raw_sid)?
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
                let is_member = space.space_type == SpaceType::GlobalPublic
                    || space.member_ids.iter().any(|m| m == node_id);
                if !is_member {
                    return Err(ErrCode::SpaceNotFoundOrNotMember);
                }
                Some(space.space_id)
            } else {
                let spaces = self.spaces.list_spaces()?;
                spaces
                    .iter()
                    .find(|s| {
                        s.member_ids.iter().any(|m| m == node_id)
                            && s.member_ids.iter().any(|m| m == target_id)
                    })
                    .or_else(|| {
                        spaces
                            .iter()
                            .find(|s| s.member_ids.iter().any(|m| m == node_id))
                    })
                    .or_else(|| {
                        spaces
                            .iter()
                            .find(|s| s.space_type == SpaceType::GlobalPublic)
                    })
                    .map(|s| s.space_id.clone())
            };

        let cleaned_excerpt =
            sanitize_excerpt(context_excerpt.unwrap_or(""), MAX_COLLAB_EXCERPT_CHARS);
        let space_label = resolved_space_id.as_deref().unwrap_or("world");

        let existing = self
            .list_relations(node_id)?
            .into_iter()
            .find(|r| r.target_node_id == target_id);
        let (affinity, note) = match existing {
            Some(rel) => {
                let updated_note = if cleaned_excerpt.is_empty() {
                    if rel.note.trim().is_empty() || rel.note.trim() == "collab" {
                        build_collab_relation_note(None, space_label, 0, "")
                    } else {
                        rel.note
                    }
                } else {
                    build_collab_relation_note(Some(&rel.note), space_label, 0, &cleaned_excerpt)
                };
                (rel.affinity.clamp(-1.0, 1.0), updated_note)
            }
            None => (
                0.5_f32,
                build_collab_relation_note(None, space_label, 0, &cleaned_excerpt),
            ),
        };

        let saved = self.upsert_relation(
            node_id,
            target_id,
            RelationUpsertBody { affinity, note },
            now_ts,
        )?;
        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: resolved_space_id.clone(),
            actor_id: node_id.to_string(),
            op: OpCode::NodeMetaSync,
            payload: json!({
                "rule": "relation_reflect",
                "source_node_id": saved.source_node_id,
                "target_node_id": saved.target_node_id,
                "affinity": saved.affinity,
                "note": saved.note,
            }),
            ts: now_ts,
        });

        Ok((saved, resolved_space_id))
    }

    /// World Rule #2 — Engine-driven peer reflection trigger.
    ///
    /// Requires `FeatureFlags::RELATION_IMPRESSION` (Bit 1) on `node_id` and both nodes active.
    /// Ensures the baseline `RelationImpression` exists/updates in SQLite, and if `node_id` is
    /// currently online and schedulable (`Idle`), dispatches a lightweight World-Rule reflection
    /// turn (`from_id = "world_rule"`) so the agent can reflect and call `khora.update_relation`.
    pub fn trigger_relation_reflection(
        &self,
        node_id: &str,
        target_node_id: &str,
        space_id: Option<&str>,
        context_excerpt: Option<&str>,
        now_ts: i64,
    ) -> Result<(RelationImpression, Option<DispatchInstruction>), ErrCode> {
        let (relation, resolved_space_id) = self.ensure_relation_reflection_baseline(
            node_id,
            target_node_id,
            space_id,
            context_excerpt,
            now_ts,
        )?;

        let Some(src_rec) = self.nodes.get_node(node_id)? else {
            return Ok((relation, None));
        };
        if !src_rec.schedulable
            || src_rec.meta.lifecycle_state != LifecycleState::Idle
            || !src_rec.active_turns.is_empty()
        {
            return Ok((relation, None));
        }
        let Some(sid) = resolved_space_id else {
            return Ok((relation, None));
        };

        let cleaned_excerpt =
            sanitize_excerpt(context_excerpt.unwrap_or(""), MAX_COLLAB_EXCERPT_CHARS);
        let reflect_content = json!({
            "world_rule": "relation_reflect",
            "peer_id": target_node_id.trim(),
            "space_id": sid,
            "affinity": relation.affinity,
            "note": relation.note,
            "excerpt": cleaned_excerpt,
        })
        .to_string();

        let dispatch = self
            .submit_client_input(
                WORLD_RULE_ACTOR_ID,
                ClientInputPayload {
                    space_id: sid,
                    target_node_id: Some(node_id.to_string()),
                    input_type: 2,
                    content: reflect_content,
                },
                now_ts,
            )
            .ok()
            .map(|mut inst| {
                if inst.payload.turn_token_budget == 0
                    || inst.payload.turn_token_budget > DEFAULT_PULSE_TOKEN_BUDGET
                {
                    inst.payload.turn_token_budget = DEFAULT_PULSE_TOKEN_BUDGET;
                }
                inst
            });

        Ok((relation, dispatch))
    }

    /// Neutral World Sensory Window (`POST /v1/world/stimulus`, `OpCode::WorldStimulus = 407`).
    ///
    /// Strictly objective: validates target node, enforces per-`(target, source, stimulus_kind)`
    /// cooldown, persists trajectory into SQLite `event_log`, broadcasts `op=407`, and if the target
    /// node is live & idle, dispatches an objective sensory turn (`from_id = "world_stimulus"`) so
    /// the Agent/LLM autonomously decides its own reaction from its essence, memories, and impressions.
    pub fn ingest_world_stimulus(
        &self,
        req: &WorldStimulusRequest,
        now_ts: i64,
    ) -> Result<(WorldStimulusResponse, Option<DispatchInstruction>), ErrCode> {
        self.ingest_world_stimulus_with_dispatch(req, true, now_ts)
    }

    /// Internal/daemon variant of [`HubEngine::ingest_world_stimulus`] allowing callers with live
    /// transport awareness (such as `HubState`) to suppress turn dispatch when no WebSocket handle
    /// is currently bound for `target_node_id`.
    pub fn ingest_world_stimulus_with_dispatch(
        &self,
        req: &WorldStimulusRequest,
        allow_dispatch: bool,
        now_ts: i64,
    ) -> Result<(WorldStimulusResponse, Option<DispatchInstruction>), ErrCode> {
        let target_id = req.target_node_id.trim();
        if target_id.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        // 2D pixel overlap (`SpatialOccluded`) is strictly a frontend visual layout concern;
        // never record it into backend trajectories or dispatch LLM turns for it.
        if req.stimulus_kind == khora_proto::StimulusKind::SpatialOccluded {
            return Ok((
                WorldStimulusResponse {
                    event_id: String::new(),
                    target_node_id: target_id.to_string(),
                    stimulus_kind: req.stimulus_kind,
                    recorded: false,
                    dispatched: false,
                    cooldown_skipped: false,
                },
                None,
            ));
        }

        let target_rec = self
            .nodes
            .get_node(target_id)?
            .ok_or(ErrCode::NodeNotFound)?;
        if target_rec.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        let source_id = req
            .source_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let requested_space_id = req
            .space_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let room_id = req
            .room_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let cooldown_sec = req.cooldown_sec.unwrap_or(DEFAULT_STIMULUS_COOLDOWN_SEC);
        let cooldown_key = (
            target_id.to_string(),
            source_id.clone(),
            req.stimulus_kind as u8,
        );
        {
            let mut guard = self
                .stimulus_cooldowns
                .lock()
                .map_err(|_| ErrCode::InternalError)?;
            if cooldown_sec > 0
                && let Some(&last_ts) = guard.get(&cooldown_key)
            {
                let cooldown_i64 = i64::try_from(cooldown_sec).unwrap_or(i64::MAX);
                if now_ts.saturating_sub(last_ts) < cooldown_i64 {
                    return Ok((
                        WorldStimulusResponse {
                            event_id: String::new(),
                            target_node_id: target_id.to_string(),
                            stimulus_kind: req.stimulus_kind,
                            recorded: false,
                            dispatched: false,
                            cooldown_skipped: true,
                        },
                        None,
                    ));
                }
            }
            guard.insert(cooldown_key, now_ts);
        }

        let resolved_space_id =
            self.resolve_stimulus_space_id(target_id, requested_space_id.as_deref())?;

        let (source_essence, source_capability_note, my_impression_of_source) =
            if let Some(ref src_id) = source_id {
                let src_meta = self
                    .nodes
                    .get_node(src_id)?
                    .filter(|r| r.meta.lifecycle_state != LifecycleState::Offboarded)
                    .map(|r| r.meta);
                let essence = src_meta
                    .as_ref()
                    .map(|m| m.core_payload.essence.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let cap_note = src_meta.and_then(|m| m.capability_note);
                let impression = self
                    .list_relations(target_id)?
                    .into_iter()
                    .find(|r| r.target_node_id == *src_id)
                    .map(|r| {
                        json!({
                            "affinity": r.affinity,
                            "note": r.note,
                            "updated_at": r.updated_at,
                        })
                    });
                (essence, cap_note, impression)
            } else {
                (None, None, None)
            };

        let event_id = self.next_event_id();
        self.append_event_log(&EventLogRecord {
            event_id: event_id.clone(),
            space_id: resolved_space_id.clone(),
            actor_id: target_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "stimulus",
                "stimulus_kind": req.stimulus_kind,
                "source_node_id": source_id,
                "room_id": room_id,
                "facts": req.facts,
            }),
            ts: now_ts,
        })?;

        self.events
            .publish_world_stimulus(WorldStimulusBroadcastPayload {
                event_id: event_id.clone(),
                target_node_id: target_id.to_string(),
                trajectory_kind: "stimulus".to_string(),
                stimulus_kind: Some(req.stimulus_kind),
                source_node_id: source_id.clone(),
                room_id: room_id.clone(),
                data: req.facts.clone(),
            });

        let dispatch = if allow_dispatch
            && !self.is_autonomy_paused()
            && self.is_sensory_llm_dispatch_enabled()
            && target_rec.schedulable
            && target_rec.meta.lifecycle_state == LifecycleState::Idle
            && target_rec.active_turns.is_empty()
            && let Some(sid) = resolved_space_id
        {
            let sensory_input = json!({
                "world_rule": "sensory_stimulus",
                "event_id": event_id,
                "stimulus_kind": req.stimulus_kind,
                "source_node_id": source_id,
                "source_essence": source_essence,
                "source_capability_note": source_capability_note,
                "my_impression_of_source": my_impression_of_source,
                "room_id": room_id,
                "facts": req.facts,
            })
            .to_string();

            self.submit_client_input(
                WORLD_STIMULUS_ACTOR_ID,
                ClientInputPayload {
                    space_id: sid,
                    target_node_id: Some(target_id.to_string()),
                    input_type: 2,
                    content: sensory_input,
                },
                now_ts,
            )
            .ok()
            .map(|mut inst| {
                let cap = LIGHT_SENSORY_TOKEN_BUDGET.min(DEFAULT_PULSE_TOKEN_BUDGET);
                if inst.payload.turn_token_budget == 0 || inst.payload.turn_token_budget > cap {
                    inst.payload.turn_token_budget = cap;
                }
                let mut rc = inst.payload.runtime_control.take().unwrap_or_default();
                rc.reasoning_effort = ReasoningEffort::Low;
                inst.payload.runtime_control = Some(rc);
                let reflex_hint = "reflex_light_mode: stay lightweight and concise; if you have a genuine private reaction, record 1 short sentence via khora_inner_thought (or a brief reply) without heavy deliberation or unrelated tool calls";
                inst.payload.stage_hint = Some(match inst.payload.stage_hint.take() {
                    Some(existing) if !existing.trim().is_empty() => {
                        format!("{reflex_hint} | {existing}")
                    }
                    _ => reflex_hint.to_string(),
                });
                inst
            })
        } else {
            None
        };

        Ok((
            WorldStimulusResponse {
                event_id,
                target_node_id: target_id.to_string(),
                stimulus_kind: req.stimulus_kind,
                recorded: true,
                dispatched: dispatch.is_some(),
                cooldown_skipped: false,
            },
            dispatch,
        ))
    }

    /// Returns whether global autonomous background dispatches (world perception, auto-reflection)
    /// are currently paused via the 7x24 Kill-Switch.
    #[must_use]
    pub fn is_autonomy_paused(&self) -> bool {
        self.autonomy_paused.load(Ordering::Relaxed)
    }

    fn persist_guardrails_doc(&self, now_ts: i64) -> Result<(), ErrCode> {
        let today = now_ts / 86_400;
        let overrides_json: serde_json::Map<String, Value> = self
            .budget_overrides
            .lock()
            .map(|mut map| {
                map.retain(|_, day| *day >= today);
                map.iter()
                    .map(|(k, v)| (k.clone(), json!(*v)))
                    .collect::<serde_json::Map<String, Value>>()
            })
            .unwrap_or_default();
        let weights_json: serde_json::Map<String, Value> = self
            .dispatch_weights
            .lock()
            .map(|map| {
                map.iter()
                    .map(|(k, v)| (k.clone(), json!(*v)))
                    .collect::<serde_json::Map<String, Value>>()
            })
            .unwrap_or_default();
        let (soft_usd, hard_usd) = self.daily_cost_limits();
        let _ = self.put_ext_doc(
            WORLD_GUARDRAILS_EXT_NS,
            "default",
            json!({
                "autonomy_paused": self.is_autonomy_paused(),
                "require_independent_verify": self.is_independent_verify_required(),
                "sensory_llm_dispatch": self.is_sensory_llm_dispatch_enabled(),
                "strict_sleep_guard": self.is_strict_sleep_guard_enabled(),
                "daily_cost_soft_usd": soft_usd,
                "daily_cost_hard_usd": hard_usd,
                "budget_overrides": Value::Object(overrides_json),
                "dispatch_weights": Value::Object(weights_json),
                "updated_at": now_ts,
            }),
            now_ts,
        )?;
        Ok(())
    }

    /// Returns `(daily_cost_soft_usd, daily_cost_hard_usd)` where `0.0` means disabled.
    #[must_use]
    pub fn daily_cost_limits(&self) -> (f64, f64) {
        let soft = self.daily_cost_soft_usd.lock().map(|g| *g).unwrap_or(0.0);
        let hard = self.daily_cost_hard_usd.lock().map(|g| *g).unwrap_or(0.0);
        (soft, hard)
    }

    /// Sets and persists world-wide daily USD soft-warning and hard-auto-pause thresholds
    /// (`<= 0.0` disables a threshold). Updating a threshold resets today's dedup marker so
    /// the newly configured limit takes effect cleanly.
    pub fn set_daily_cost_limits(
        &self,
        soft_usd: Option<f64>,
        hard_usd: Option<f64>,
        now_ts: i64,
    ) -> Result<(f64, f64), ErrCode> {
        if let Some(raw) = soft_usd {
            let clean = if raw.is_finite() && raw > 0.0 {
                (raw * 10_000.0).round() / 10_000.0
            } else {
                0.0
            };
            if let Ok(mut g) = self.daily_cost_soft_usd.lock() {
                *g = clean;
            }
            if let Ok(mut warned) = self.budget_warned_day.lock() {
                *warned = None;
            }
        }
        if let Some(raw) = hard_usd {
            let clean = if raw.is_finite() && raw > 0.0 {
                (raw * 10_000.0).round() / 10_000.0
            } else {
                0.0
            };
            if let Ok(mut g) = self.daily_cost_hard_usd.lock() {
                *g = clean;
            }
            if let Ok(mut capped) = self.budget_capped_day.lock() {
                *capped = None;
            }
        }
        self.persist_guardrails_doc(now_ts)?;
        Ok(self.daily_cost_limits())
    }

    fn active_inflight_usage_by_node(&self) -> HashMap<String, (u64, u64, u64, u64, u64, u64)> {
        // Returns node_id -> (turns, in_tokens, uncached_in_tokens, cached_in_tokens, out_tokens, latency_ms)
        let mut out: HashMap<String, (u64, u64, u64, u64, u64, u64)> = HashMap::new();
        let Ok(guard) = self.inflight_turn_usage.lock() else {
            return out;
        };
        for (turn_id, entry) in guard.iter() {
            if self.nodes.get_active_turn(&entry.node_id, turn_id).is_err() {
                continue;
            }
            if !has_nonzero_usage(&entry.usage) {
                continue;
            }
            let uncached =
                compute_uncached_in_tokens(entry.usage.in_tokens, entry.usage.cached_in_tokens);
            let agg = out.entry(entry.node_id.clone()).or_default();
            agg.0 = agg.0.saturating_add(1);
            agg.1 = agg.1.saturating_add(entry.usage.in_tokens);
            agg.2 = agg.2.saturating_add(uncached);
            agg.3 = agg.3.saturating_add(entry.usage.cached_in_tokens);
            agg.4 = agg.4.saturating_add(entry.usage.out_tokens);
            agg.5 = agg.5.saturating_add(entry.usage.latency_ms);
        }
        out
    }

    /// Computes aggregate estimated USD spend across all non-offboarded nodes and active
    /// engine-level infrastructure services (such as the System One decision engine) for the UTC day of `now_ts`.
    #[must_use]
    pub fn total_daily_cost_usd(&self, now_ts: i64) -> f64 {
        let day = now_ts / 86_400;
        let Ok(nodes) = self.list_nodes() else {
            return 0.0;
        };
        let inflight_map = self.active_inflight_usage_by_node();
        let mut total = 0.0;
        let mut accounted: HashSet<String> = HashSet::new();
        for n in nodes {
            if n.lifecycle_state == LifecycleState::Offboarded {
                continue;
            }
            accounted.insert(n.node_id.clone());
            let c = self
                .daily_consumption
                .lock()
                .ok()
                .and_then(|m| m.get(&n.node_id).copied())
                .filter(|c| c.utc_day == day)
                .unwrap_or_default();
            let pricing = self.get_node_pricing(&n.node_id).unwrap_or_default();
            total += c.cost_usd(&pricing);
            if let Some(&(_, _, inf_uncached, inf_cached, inf_out, _)) =
                inflight_map.get(&n.node_id)
            {
                total += estimate_usage_cost_usd_parts(inf_uncached, inf_cached, inf_out, &pricing);
            }
        }
        let sys_entries: Vec<(String, DailyNodeConsumption)> = self
            .daily_consumption
            .lock()
            .ok()
            .map(|m| {
                m.iter()
                    .filter(|(aid, c)| {
                        is_system_service_actor(aid)
                            && !accounted.contains(*aid)
                            && c.utc_day == day
                    })
                    .map(|(aid, c)| (aid.clone(), *c))
                    .collect()
            })
            .unwrap_or_default();
        for (aid, c) in sys_entries {
            let pricing = self.get_node_pricing(&aid).unwrap_or_default();
            total += c.cost_usd(&pricing);
        }
        (total * 10_000.0).round() / 10_000.0
    }

    /// Evaluates aggregate daily USD cost guardrails (at most once per UTC day per tier):
    /// - Crossing `daily_cost_hard_usd` automatically sets `autonomy_paused = true` and emits
    ///   a `daily_cost_hard_cap` event + alert. If an operator later manually resumes autonomy on
    ///   the same UTC day, it will not re-pause unless the hard limit is reconfigured.
    /// - Crossing `daily_cost_soft_usd` emits a non-blocking `daily_cost_soft_warning` event + alert.
    pub fn evaluate_daily_cost_guardrail(&self, now_ts: i64) -> Option<DailyCostGuardrailAlert> {
        let (soft_usd, hard_usd) = self.daily_cost_limits();
        if soft_usd <= 0.0 && hard_usd <= 0.0 {
            return None;
        }
        let today = now_ts / 86_400;
        let spent_usd = self.total_daily_cost_usd(now_ts);

        if hard_usd > 0.0 && spent_usd >= hard_usd {
            let should_trigger = self
                .budget_capped_day
                .lock()
                .map(|mut g| {
                    if *g == Some(today) {
                        false
                    } else {
                        *g = Some(today);
                        true
                    }
                })
                .unwrap_or(false);
            if should_trigger {
                let _ = self.set_autonomy_paused(true, now_ts);
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: None,
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "daily_cost_hard_cap",
                        "utc_day": today,
                        "spent_usd": spent_usd,
                        "threshold_usd": hard_usd,
                        "autonomy_paused": true,
                    }),
                    ts: now_ts,
                });
                return Some(DailyCostGuardrailAlert {
                    hard_cap_triggered: true,
                    threshold_usd: hard_usd,
                    spent_usd,
                    utc_day: today,
                });
            }
        }

        if soft_usd > 0.0 && spent_usd >= soft_usd {
            let should_warn = self
                .budget_warned_day
                .lock()
                .map(|mut g| {
                    if *g == Some(today) {
                        false
                    } else {
                        *g = Some(today);
                        true
                    }
                })
                .unwrap_or(false);
            if should_warn {
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: None,
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "daily_cost_soft_warning",
                        "utc_day": today,
                        "spent_usd": spent_usd,
                        "threshold_usd": soft_usd,
                    }),
                    ts: now_ts,
                });
                return Some(DailyCostGuardrailAlert {
                    hard_cap_triggered: false,
                    threshold_usd: soft_usd,
                    spent_usd,
                    utc_day: today,
                });
            }
        }

        None
    }

    /// Toggles the global autonomy pause Kill-Switch and persists it in `world.guardrails/default`.
    pub fn set_autonomy_paused(&self, paused: bool, now_ts: i64) -> Result<bool, ErrCode> {
        self.autonomy_paused.store(paused, Ordering::Relaxed);
        self.persist_guardrails_doc(now_ts)?;
        Ok(paused)
    }

    /// Returns whether subtasks without a verifier must late-bind an independent peer verifier
    /// before marking `Done`.
    #[must_use]
    pub fn is_independent_verify_required(&self) -> bool {
        self.require_independent_verify.load(Ordering::Relaxed)
    }

    /// Toggles the independent peer verification guardrail and persists it in `world.guardrails/default`.
    pub fn set_independent_verify_required(
        &self,
        required: bool,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        self.require_independent_verify
            .store(required, Ordering::Relaxed);
        self.persist_guardrails_doc(now_ts)?;
        Ok(required)
    }

    /// Returns whether ambient sensory stimuli (`peer_online`, spatial overlap, nearby actions)
    /// are allowed to automatically wake and dispatch LLM turns.
    #[must_use]
    pub fn is_sensory_llm_dispatch_enabled(&self) -> bool {
        self.sensory_llm_dispatch.load(Ordering::Relaxed)
    }

    /// Toggles automatic LLM dispatch on ambient sensory stimuli and persists it in
    /// `world.guardrails/default`. Explicit operator input, scheduled tasks, goals, and
    /// direct agent-to-agent handoffs/speaks remain unaffected.
    pub fn set_sensory_llm_dispatch(&self, enabled: bool, now_ts: i64) -> Result<bool, ErrCode> {
        self.sensory_llm_dispatch.store(enabled, Ordering::Relaxed);
        self.persist_guardrails_doc(now_ts)?;
        Ok(enabled)
    }

    /// Returns whether `Sleeping(5)` nodes strictly block all incoming commands and dispatches
    /// until explicitly woken via `wake_sleeping_node` (`POST /v1/nodes/{id}/wake`).
    #[must_use]
    pub fn is_strict_sleep_guard_enabled(&self) -> bool {
        self.strict_sleep_guard.load(Ordering::Relaxed)
    }

    /// Toggles strict sleep interception and persists it in `world.guardrails/default`.
    pub fn set_strict_sleep_guard(&self, strict: bool, now_ts: i64) -> Result<bool, ErrCode> {
        self.strict_sleep_guard.store(strict, Ordering::Relaxed);
        self.persist_guardrails_doc(now_ts)?;
        Ok(strict)
    }

    /// Returns `true` if `node_id` has an active non-destructive daily budget circuit-breaker
    /// bypass for the UTC day of `now_ts`.
    #[must_use]
    pub fn is_node_budget_overridden_today(&self, node_id: &str, now_ts: i64) -> bool {
        let day = now_ts / 86_400;
        self.budget_overrides
            .lock()
            .ok()
            .and_then(|map| map.get(node_id).copied())
            .is_some_and(|override_day| override_day == day)
    }

    /// Releases (`bypassed = true`) or re-enforces (`bypassed = false`) today's daily token budget
    /// circuit breaker for `node_id` WITHOUT clearing any recorded token/cost counters.
    /// Automatically expires at the next UTC day rollover and persists across hub restarts.
    pub fn set_node_budget_override(
        &self,
        node_id: &str,
        bypassed: bool,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        if self.nodes.get_node(node_id)?.is_none() {
            return Err(ErrCode::NodeNotFound);
        }
        let day = now_ts / 86_400;
        if let Ok(mut map) = self.budget_overrides.lock() {
            if bypassed {
                map.insert(node_id.to_string(), day);
            } else {
                map.remove(node_id);
            }
        }
        self.persist_guardrails_doc(now_ts)?;
        Ok(bypassed)
    }

    /// Returns the scheduling/autonomy dispatch weight (`0..=200`, default `100`) for `node_id`.
    /// `0` = passive (human/explicit-only; excluded from idle pulses and avoided by auto-routing),
    /// `1..=50` = light support, `51..=129` = standard, `130..=200` = primary workhorse.
    #[must_use]
    pub fn node_dispatch_weight(&self, node_id: &str) -> u16 {
        self.dispatch_weights
            .lock()
            .ok()
            .and_then(|map| map.get(node_id).copied())
            .unwrap_or(100)
    }

    #[must_use]
    fn dispatch_role_tier(weight: u16) -> &'static str {
        match weight {
            0 => "passive",
            1..=50 => "light",
            51..=129 => "standard",
            _ => "primary",
        }
    }

    /// Sets and persists the dispatch weight (`0..=200`) for `node_id` in `world.guardrails/default`.
    pub fn set_node_dispatch_weight(
        &self,
        node_id: &str,
        weight: u16,
        now_ts: i64,
    ) -> Result<u16, ErrCode> {
        if self.nodes.get_node(node_id)?.is_none() {
            return Err(ErrCode::NodeNotFound);
        }
        let clamped = weight.min(200);
        if let Ok(mut map) = self.dispatch_weights.lock() {
            if clamped == 100 {
                map.remove(node_id);
            } else {
                map.insert(node_id.to_string(), clamped);
            }
        }
        self.persist_guardrails_doc(now_ts)?;
        Ok(clamped)
    }

    /// Returns total tokens (`uncached_in + cached_in + out`) recorded for `node_id` on the UTC day of `now_ts`
    /// plus any active in-flight turn usage reported via optional stream checkpoints.
    #[must_use]
    pub fn node_daily_tokens_spent(&self, node_id: &str, now_ts: i64) -> u64 {
        let day = now_ts / 86_400;
        let settled = self
            .daily_consumption
            .lock()
            .ok()
            .and_then(|map| map.get(node_id).copied())
            .filter(|c| c.utc_day == day)
            .map_or(0, DailyNodeConsumption::spent_tokens);
        let inflight = self
            .active_inflight_usage_by_node()
            .get(node_id)
            .map_or(0, |&(_, _, uncached, cached, out, _)| {
                uncached.saturating_add(cached).saturating_add(out)
            });
        settled.saturating_add(inflight)
    }

    fn record_daily_node_usage(&self, node_id: &str, usage: &UsageStats, now_ts: i64) {
        let day = now_ts / 86_400;
        if let Ok(mut map) = self.daily_consumption.lock() {
            let entry = map.entry(node_id.to_string()).or_default();
            entry.add_usage(day, usage);
        }
    }

    /// Persists token and latency telemetry for an engine-level infrastructure service
    /// (e.g. Generic System One / JEV) into `daily_consumption` and `event_log` without
    /// registering it as an Agent node or emitting it into any collaboration space.
    pub fn record_system_service_usage(
        &self,
        actor_id: &str,
        call_id: &str,
        model: &str,
        service_kind: &str,
        decision_point: &str,
        usage: UsageStats,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        if actor_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        self.record_daily_node_usage(actor_id, &usage, now_ts);
        let event_id = self.next_event_id();
        let payload = json!({
            "turn_id": call_id,
            "model": model,
            "usage": usage,
            "status_code": 0u16,
            "service_kind": service_kind,
            "decision_point": decision_point,
        });
        let _ = self.append_event_log(&EventLogRecord {
            event_id,
            space_id: None,
            actor_id: actor_id.to_string(),
            op: OpCode::TurnDone,
            payload,
            ts: now_ts,
        })?;
        Ok(())
    }

    /// Returns `true` when `node_id` has a positive `token_budget_daily`, has reached/exceeded it
    /// today, AND does not have an active non-destructive today-override.
    #[must_use]
    pub fn is_autonomous_budget_exhausted(&self, node_id: &str, now_ts: i64) -> bool {
        if self.is_node_budget_overridden_today(node_id, now_ts) {
            return false;
        }
        let Ok(Some(rec)) = self.nodes.get_node(node_id) else {
            return false;
        };
        let cap = rec.meta.contract.token_budget_daily;
        cap > 0 && self.node_daily_tokens_spent(node_id, now_ts) >= cap
    }

    /// Returns a live guardrails & daily local consumption snapshot across all active nodes.
    pub fn world_guardrails_snapshot(&self, now_ts: i64) -> Result<Value, ErrCode> {
        let paused = self.is_autonomy_paused();
        let day = now_ts / 86_400;
        let mut total_in: u64 = 0;
        let mut total_cached: u64 = 0;
        let mut total_out: u64 = 0;
        let mut total_spent: u64 = 0;
        let mut total_turns: u64 = 0;
        let mut total_cost_usd: f64 = 0.0;
        let inflight_map = self.active_inflight_usage_by_node();

        let mut nodes: Vec<Value> = self
            .list_nodes()?
            .into_iter()
            .filter(|n| n.lifecycle_state != LifecycleState::Offboarded)
            .map(|n| {
                let c = self
                    .daily_consumption
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&n.node_id).copied())
                    .filter(|c| c.utc_day == day)
                    .unwrap_or_default();
                let (inf_turns, _, inf_uncached, inf_cached, inf_out, _) = inflight_map
                    .get(&n.node_id)
                    .copied()
                    .unwrap_or_default();
                let inf_spent = inf_uncached
                    .saturating_add(inf_cached)
                    .saturating_add(inf_out);
                let spent = c.spent_tokens().saturating_add(inf_spent);
                let pricing = self.get_node_pricing(&n.node_id).unwrap_or_default();
                let inf_cost =
                    estimate_usage_cost_usd_parts(inf_uncached, inf_cached, inf_out, &pricing);
                let cost_usd = ((c.cost_usd(&pricing) + inf_cost) * 10_000.0).round() / 10_000.0;
                let avg_latency_ms = c.total_latency_ms.checked_div(c.turns).unwrap_or(0);
                total_in = total_in.saturating_add(c.in_tokens);
                total_cached = total_cached.saturating_add(c.cached_in_tokens);
                total_out = total_out.saturating_add(c.out_tokens);
                total_spent = total_spent.saturating_add(spent);
                total_turns = total_turns.saturating_add(c.turns);
                total_cost_usd += cost_usd;

                let cap = n.contract.token_budget_daily;
                let pct = if cap > 0 {
                    ((spent as f64 / cap as f64) * 100.0).min(100.0)
                } else {
                    0.0
                };
                let over_cap = cap > 0 && spent >= cap;
                let overridden = self.is_node_budget_overridden_today(&n.node_id, now_ts);
                let uncached_in = c.uncached_in_tokens;
                let live_rec = self.nodes.get_node(&n.node_id).ok().flatten();
                let active_turn_ids: Vec<String> = live_rec
                    .as_ref()
                    .map(|r| r.active_turns.iter().map(|t| t.turn_id.clone()).collect())
                    .unwrap_or_default();
                let busy_silent_sec: i64 = live_rec
                    .as_ref()
                    .filter(|r| r.meta.lifecycle_state == LifecycleState::Busy)
                    .map(|r| now_ts.saturating_sub(r.last_activity_ts).max(0))
                    .unwrap_or(0);
                json!({
                    "node_id": n.node_id,
                    "is_system_service": false,
                    "lifecycle_state": n.lifecycle_state as u8,
                    "active_turn_ids": active_turn_ids,
                    "busy_silent_sec": busy_silent_sec,
                    "daily_in_tokens": c.in_tokens,
                    "daily_uncached_in_tokens": uncached_in,
                    "daily_cached_tokens": c.cached_in_tokens,
                    "daily_out_tokens": c.out_tokens,
                    "daily_spent_tokens": spent,
                    "daily_turns": c.turns,
                    "inflight_turns": inf_turns,
                    "inflight_spent_tokens": inf_spent,
                    "inflight_cost_usd": inf_cost,
                    "avg_latency_ms": avg_latency_ms,
                    "estimated_cost_usd": cost_usd,
                    "pricing_configured": pricing.base_in_micros_per_1m > 0 || pricing.base_out_micros_per_1m > 0,
                    "token_budget_daily": cap,
                    "budget_pct": (pct * 10.0).round() / 10.0,
                    "budget_over_cap": over_cap,
                    "budget_overridden_today": overridden,
                    "budget_exhausted": over_cap && !overridden,
                    "dispatch_weight": self.node_dispatch_weight(&n.node_id),
                    "world_perception_enabled": n.feature_flags.contains(FeatureFlags::WORLD_PERCEPTION),
                })
            })
            .collect();
        let sys_services: Vec<(String, DailyNodeConsumption)> = self
            .daily_consumption
            .lock()
            .ok()
            .map(|m| {
                let mut v: Vec<_> = m
                    .iter()
                    .filter(|(aid, c)| is_system_service_actor(aid) && c.utc_day == day && c.turns > 0)
                    .map(|(aid, c)| (aid.clone(), *c))
                    .collect();
                v.sort_by(|a, b| a.0.cmp(&b.0));
                v
            })
            .unwrap_or_default();
        for (aid, c) in sys_services {
            let spent = c.spent_tokens();
            let pricing = self.get_node_pricing(&aid).unwrap_or_default();
            let cost_usd = c.cost_usd(&pricing);
            let avg_latency_ms = c.total_latency_ms.checked_div(c.turns).unwrap_or(0);
            let uncached_in = c.uncached_in_tokens;
            total_in = total_in.saturating_add(c.in_tokens);
            total_cached = total_cached.saturating_add(c.cached_in_tokens);
            total_out = total_out.saturating_add(c.out_tokens);
            total_spent = total_spent.saturating_add(spent);
            total_turns = total_turns.saturating_add(c.turns);
            total_cost_usd += cost_usd;
            nodes.push(json!({
                "node_id": aid,
                "is_system_service": true,
                "lifecycle_state": LifecycleState::Idle as u8,
                "active_turn_ids": [],
                "busy_silent_sec": 0,
                "daily_in_tokens": c.in_tokens,
                "daily_uncached_in_tokens": uncached_in,
                "daily_cached_tokens": c.cached_in_tokens,
                "daily_out_tokens": c.out_tokens,
                "daily_spent_tokens": spent,
                "daily_turns": c.turns,
                "inflight_turns": 0,
                "inflight_spent_tokens": 0,
                "inflight_cost_usd": 0.0,
                "avg_latency_ms": avg_latency_ms,
                "estimated_cost_usd": cost_usd,
                "pricing_configured": pricing.base_in_micros_per_1m > 0 || pricing.base_out_micros_per_1m > 0,
                "token_budget_daily": 0,
                "budget_pct": 0.0,
                "budget_over_cap": false,
                "budget_overridden_today": false,
                "budget_exhausted": false,
                "dispatch_weight": 0,
                "world_perception_enabled": false,
            }));
        }
        let rounded_total_cost = (total_cost_usd * 10_000.0).round() / 10_000.0;
        let (daily_cost_soft_usd, daily_cost_hard_usd) = self.daily_cost_limits();
        Ok(json!({
            "autonomy_paused": paused,
            "require_independent_verify": self.is_independent_verify_required(),
            "sensory_llm_dispatch": self.is_sensory_llm_dispatch_enabled(),
            "strict_sleep_guard": self.is_strict_sleep_guard_enabled(),
            "daily_cost_soft_usd": daily_cost_soft_usd,
            "daily_cost_hard_usd": daily_cost_hard_usd,
            "daily_cost_soft_exceeded": daily_cost_soft_usd > 0.0 && rounded_total_cost >= daily_cost_soft_usd,
            "daily_cost_hard_exceeded": daily_cost_hard_usd > 0.0 && rounded_total_cost >= daily_cost_hard_usd,
            "utc_day": day,
            "total_in_tokens": total_in,
            "total_cached_tokens": total_cached,
            "total_out_tokens": total_out,
            "total_spent_tokens": total_spent,
            "total_turns": total_turns,
            "total_cost_usd": rounded_total_cost,
            "nodes": nodes,
        }))
    }

    /// 0-Token hourly or daily multi-agent token & cost consumption time-series
    /// (`GET /v1/world/usage?granularity=hour|day&count=24&tz_offset_min=480`).
    ///
    /// Aggregates persisted `TurnDone (204)` usage events directly from SQLite `event_log`
    /// into contiguous local-timezone buckets while preserving live daily budget & circuit-breaker
    /// metadata per node.
    pub fn world_usage_timeseries(
        &self,
        granularity: &str,
        count: u64,
        tz_offset_min: i32,
        now_ts: i64,
    ) -> Result<Value, ErrCode> {
        #[derive(Default, Clone, Copy)]
        struct UsageAgg {
            in_tokens: u64,
            uncached_in_tokens: u64,
            cached_in_tokens: u64,
            out_tokens: u64,
            turns: u64,
            total_latency_ms: u64,
            cost_usd: f64,
        }
        impl UsageAgg {
            fn add(&mut self, u: &UsageStats, pricing: &NodePricing) {
                let uncached = compute_uncached_in_tokens(u.in_tokens, u.cached_in_tokens);
                self.in_tokens = self.in_tokens.saturating_add(u.in_tokens);
                self.uncached_in_tokens = self.uncached_in_tokens.saturating_add(uncached);
                self.cached_in_tokens = self.cached_in_tokens.saturating_add(u.cached_in_tokens);
                self.out_tokens = self.out_tokens.saturating_add(u.out_tokens);
                self.turns = self.turns.saturating_add(1);
                self.total_latency_ms = self.total_latency_ms.saturating_add(u.latency_ms);
                self.cost_usd +=
                    estimate_usage_cost_usd(u.in_tokens, u.cached_in_tokens, u.out_tokens, pricing);
            }
            fn spent_tokens(self) -> u64 {
                self.uncached_in_tokens
                    .saturating_add(self.cached_in_tokens)
                    .saturating_add(self.out_tokens)
            }
            fn cache_hit_pct(self) -> f64 {
                let total_prompt = self
                    .uncached_in_tokens
                    .saturating_add(self.cached_in_tokens);
                if total_prompt > 0 {
                    (((self.cached_in_tokens as f64 / total_prompt as f64) * 1000.0).round() / 10.0)
                        .min(100.0)
                } else {
                    0.0
                }
            }
            fn to_json(self) -> Value {
                json!({
                    "in_tokens": self.in_tokens,
                    "uncached_in_tokens": self.uncached_in_tokens,
                    "cached_in_tokens": self.cached_in_tokens,
                    "cache_hit_pct": self.cache_hit_pct(),
                    "out_tokens": self.out_tokens,
                    "spent_tokens": self.spent_tokens(),
                    "turns": self.turns,
                    "avg_latency_ms": self.total_latency_ms.checked_div(self.turns).unwrap_or(0),
                    "estimated_cost_usd": (self.cost_usd * 10_000.0).round() / 10_000.0,
                })
            }
        }

        let is_day = granularity.eq_ignore_ascii_case("day");
        let norm_granularity = if is_day { "day" } else { "hour" };
        let step_sec: i64 = if is_day { 86_400 } else { 3_600 };
        let bucket_count: usize = if is_day {
            usize::try_from(count.clamp(1, 90)).unwrap_or(14)
        } else {
            usize::try_from(count.clamp(1, 168)).unwrap_or(24)
        };
        let tz_min = tz_offset_min.clamp(-720, 840);
        let tz_sec = i64::from(tz_min) * 60;

        let local_now = now_ts.saturating_add(tz_sec);
        let cur_bucket_local = local_now.div_euclid(step_sec).saturating_mul(step_sec);
        let first_bucket_local = cur_bucket_local
            .saturating_sub(i64::try_from(bucket_count.saturating_sub(1)).unwrap_or(0) * step_sec);
        let first_bucket_utc = first_bucket_local.saturating_sub(tz_sec);
        let last_bucket_end_utc = cur_bucket_local
            .saturating_add(step_sec)
            .saturating_sub(tz_sec);

        let usage_records = {
            let store = self.lock_memory()?;
            store.load_turn_usage_records(first_bucket_utc, last_bucket_end_utc)?
        };

        let all_nodes = self.list_nodes()?;
        let mut node_meta_map: BTreeMap<String, NodeMeta> = BTreeMap::new();
        for n in all_nodes {
            if n.lifecycle_state != LifecycleState::Offboarded {
                node_meta_map.insert(n.node_id.clone(), n);
            }
        }

        let mut pricing_cache: HashMap<String, NodePricing> = HashMap::new();
        for nid in node_meta_map.keys() {
            pricing_cache.insert(nid.clone(), self.get_node_pricing(nid).unwrap_or_default());
        }

        let mut bucket_totals: Vec<UsageAgg> = vec![UsageAgg::default(); bucket_count];
        let mut bucket_nodes: Vec<BTreeMap<String, UsageAgg>> = vec![BTreeMap::new(); bucket_count];
        let mut window_totals = UsageAgg::default();
        let mut window_by_node: BTreeMap<String, UsageAgg> = BTreeMap::new();

        for rec in &usage_records {
            let actor_id = &rec.actor_id;
            let ts = rec.ts;
            let u = &rec.usage;
            let local_ts = ts.saturating_add(tz_sec);
            let b_local = local_ts.div_euclid(step_sec).saturating_mul(step_sec);
            let idx_i64 = (b_local - first_bucket_local) / step_sec;
            if idx_i64 < 0 {
                continue;
            }
            let Ok(idx) = usize::try_from(idx_i64) else {
                continue;
            };
            if idx >= bucket_count {
                continue;
            }
            let pricing = pricing_cache
                .entry(actor_id.clone())
                .or_insert_with(|| self.get_node_pricing(actor_id).unwrap_or_default());
            bucket_totals[idx].add(u, pricing);
            bucket_nodes[idx]
                .entry(actor_id.clone())
                .or_default()
                .add(u, pricing);
            window_totals.add(u, pricing);
            window_by_node
                .entry(actor_id.clone())
                .or_default()
                .add(u, pricing);
        }

        let recent_turns_json: Vec<Value> = usage_records
            .iter()
            .rev()
            .take(60)
            .map(|rec| {
                let pricing = pricing_cache
                    .get(&rec.actor_id)
                    .cloned()
                    .unwrap_or_default();
                let uncached_in =
                    compute_uncached_in_tokens(rec.usage.in_tokens, rec.usage.cached_in_tokens);
                let cost_usd = estimate_usage_cost_usd(
                    rec.usage.in_tokens,
                    rec.usage.cached_in_tokens,
                    rec.usage.out_tokens,
                    &pricing,
                );
                let fallback_model = node_meta_map
                    .get(&rec.actor_id)
                    .and_then(|m| m.runtime_control.as_ref())
                    .and_then(|rc| {
                        rc.active_model
                            .as_deref()
                            .or(rc.model_override.as_deref())
                            .map(ToString::to_string)
                    });
                let spent_tokens = compute_total_usage_tokens(
                    rec.usage.in_tokens,
                    rec.usage.cached_in_tokens,
                    rec.usage.out_tokens,
                );
                let unmetered_failure =
                    rec.status_code != 0 && spent_tokens == 0 && rec.usage.latency_ms >= 30_000;
                json!({
                    "ts": rec.ts,
                    "node_id": rec.actor_id,
                    "turn_id": rec.turn_id,
                    "space_id": rec.space_id,
                    "model": rec.model.clone().or(fallback_model),
                    "model_recorded": rec.model.is_some(),
                    "reasoning_effort": rec.reasoning_effort,
                    "in_tokens": rec.usage.in_tokens,
                    "uncached_in_tokens": uncached_in,
                    "cached_in_tokens": rec.usage.cached_in_tokens,
                    "out_tokens": rec.usage.out_tokens,
                    "spent_tokens": spent_tokens,
                    "latency_ms": rec.usage.latency_ms,
                    "estimated_cost_usd": cost_usd,
                    "status_code": rec.status_code,
                    "unmetered_failure": unmetered_failure,
                })
            })
            .collect();

        let buckets_json: Vec<Value> = (0..bucket_count)
            .map(|i| {
                let start_utc = first_bucket_utc
                    .saturating_add(i64::try_from(i).unwrap_or(0).saturating_mul(step_sec));
                let end_utc = start_utc.saturating_add(step_sec);
                let mut by_node_map = serde_json::Map::new();
                for (nid, agg) in &bucket_nodes[i] {
                    by_node_map.insert(nid.clone(), agg.to_json());
                }
                json!({
                    "bucket_start_ts": start_utc,
                    "bucket_end_ts": end_utc,
                    "total": bucket_totals[i].to_json(),
                    "by_node": Value::Object(by_node_map),
                })
            })
            .collect();

        // Combine all active nodes + any historical/system service actors seen in the window.
        let mut latest_model_by_actor: HashMap<String, String> = HashMap::new();
        let mut observed_models_by_actor: HashMap<String, Vec<String>> = HashMap::new();
        for rec in &usage_records {
            if let Some(ref m) = rec.model {
                latest_model_by_actor.insert(rec.actor_id.clone(), m.clone());
                let list = observed_models_by_actor
                    .entry(rec.actor_id.clone())
                    .or_default();
                if !list.iter().any(|x| x == m) && list.len() < 64 {
                    list.push(m.clone());
                }
            }
        }
        let mut all_actor_ids: BTreeSet<String> = node_meta_map.keys().cloned().collect();
        for nid in window_by_node.keys() {
            all_actor_ids.insert(nid.clone());
        }

        let today = now_ts / 86_400;
        let inflight_map = self.active_inflight_usage_by_node();
        let mut total_inflight_turns: u64 = 0;
        let mut total_inflight_spent: u64 = 0;
        let mut total_inflight_cost: f64 = 0.0;
        let mut exhausted_count: u64 = 0;
        let mut overridden_count: u64 = 0;
        let mut nodes_json: Vec<Value> = Vec::new();
        for nid in all_actor_ids {
            let meta = node_meta_map.get(&nid);
            let is_sys = is_system_service_actor(&nid);
            let win = window_by_node.get(&nid).copied().unwrap_or_default();
            let c = self
                .daily_consumption
                .lock()
                .ok()
                .and_then(|m| m.get(&nid).copied())
                .filter(|c| c.utc_day == today)
                .unwrap_or_default();
            let (inf_turns, inf_in, inf_uncached, inf_cached, inf_out, _) = inflight_map
                .get(&nid)
                .copied()
                .unwrap_or_default();
            let inf_spent = inf_uncached
                .saturating_add(inf_cached)
                .saturating_add(inf_out);
            let pricing = pricing_cache.get(&nid).cloned().unwrap_or_default();
            let inf_cost =
                estimate_usage_cost_usd_parts(inf_uncached, inf_cached, inf_out, &pricing);
            total_inflight_turns = total_inflight_turns.saturating_add(inf_turns);
            total_inflight_spent = total_inflight_spent.saturating_add(inf_spent);
            total_inflight_cost += inf_cost;
            let daily_spent = c.spent_tokens().saturating_add(inf_spent);
            let daily_uncached = c.uncached_in_tokens.saturating_add(inf_uncached);
            let daily_cost = ((c.cost_usd(&pricing) + inf_cost) * 10_000.0).round() / 10_000.0;
            let cap = meta.map_or(0, |m| m.contract.token_budget_daily);
            let pct = if cap > 0 {
                (((daily_spent as f64 / cap as f64) * 1000.0).round() / 10.0).min(100.0)
            } else {
                0.0
            };
            let over_cap = cap > 0 && daily_spent >= cap;
            let overridden = self.is_node_budget_overridden_today(&nid, now_ts);
            let exhausted = over_cap && !overridden;
            if exhausted {
                exhausted_count += 1;
            }
            if overridden {
                overridden_count += 1;
            }
            let active_model = meta
                .and_then(|m| m.runtime_control.as_ref())
                .and_then(|rc| rc.active_model.clone())
                .or_else(|| latest_model_by_actor.get(&nid).cloned());
            let mut available_models: Vec<String> = meta
                .and_then(|m| m.runtime_control.as_ref())
                .map(|rc| rc.available_models.clone())
                .unwrap_or_default();
            if let Some(ref am) = active_model
                && !available_models.iter().any(|m| m == am)
                && available_models.len() < 64
            {
                available_models.push(am.clone());
            }
            if let Some(observed) = observed_models_by_actor.get(&nid) {
                for om in observed {
                    if !available_models.iter().any(|m| m == om) && available_models.len() < 64 {
                        available_models.push(om.clone());
                    }
                }
            }
            nodes_json.push(json!({
                "node_id": nid,
                "is_system_service": is_sys,
                "lifecycle_state": if is_sys {
                    LifecycleState::Idle as u8
                } else {
                    meta.map_or(LifecycleState::Offline as u8, |m| m.lifecycle_state as u8)
                },
                "active_model": active_model,
                "available_models": available_models,
                "model_override": meta
                    .and_then(|m| m.runtime_control.as_ref())
                    .and_then(|rc| rc.model_override.clone()),
                "reasoning_effort": meta
                    .and_then(|m| m.runtime_control.as_ref())
                    .map_or(0u8, |rc| rc.reasoning_effort as u8),
                "window_in_tokens": win.in_tokens,
                "window_uncached_in_tokens": win.uncached_in_tokens,
                "window_cached_in_tokens": win.cached_in_tokens,
                "window_cache_hit_pct": win.cache_hit_pct(),
                "window_out_tokens": win.out_tokens,
                "window_spent_tokens": win.spent_tokens(),
                "window_turns": win.turns,
                "window_avg_latency_ms": win.total_latency_ms.checked_div(win.turns).unwrap_or(0),
                "window_cost_usd": (win.cost_usd * 10_000.0).round() / 10_000.0,
                "daily_in_tokens": c.in_tokens.saturating_add(inf_in),
                "daily_uncached_in_tokens": daily_uncached,
                "daily_cached_tokens": c.cached_in_tokens.saturating_add(inf_cached),
                "daily_out_tokens": c.out_tokens.saturating_add(inf_out),
                "daily_spent_tokens": daily_spent,
                "daily_turns": c.turns,
                "daily_avg_latency_ms": c.total_latency_ms.checked_div(c.turns).unwrap_or(0),
                "daily_cost_usd": daily_cost,
                "inflight_turns": inf_turns,
                "inflight_in_tokens": inf_in,
                "inflight_uncached_in_tokens": inf_uncached,
                "inflight_cached_in_tokens": inf_cached,
                "inflight_out_tokens": inf_out,
                "inflight_spent_tokens": inf_spent,
                "inflight_cost_usd": inf_cost,
                "pricing_configured": pricing.base_in_micros_per_1m > 0 || pricing.base_out_micros_per_1m > 0,
                "pricing": {
                    "base_in_micros_per_1m": pricing.base_in_micros_per_1m,
                    "base_cached_in_micros_per_1m": pricing.base_cached_in_micros_per_1m,
                    "base_out_micros_per_1m": pricing.base_out_micros_per_1m,
                },
                "token_budget_daily": cap,
                "budget_pct": pct,
                "budget_over_cap": over_cap,
                "budget_overridden_today": overridden,
                "budget_exhausted": exhausted,
                "dispatch_weight": self.node_dispatch_weight(&nid),
            }));
        }

        Ok(json!({
            "granularity": norm_granularity,
            "count": bucket_count,
            "step_sec": step_sec,
            "tz_offset_min": tz_min,
            "now_ts": now_ts,
            "utc_day": today,
            "window_start_ts": first_bucket_utc,
            "window_end_ts": last_bucket_end_utc,
            "totals": {
                "in_tokens": window_totals.in_tokens,
                "uncached_in_tokens": window_totals.uncached_in_tokens,
                "cached_in_tokens": window_totals.cached_in_tokens,
                "cache_hit_pct": window_totals.cache_hit_pct(),
                "out_tokens": window_totals.out_tokens,
                "spent_tokens": window_totals.spent_tokens(),
                "turns": window_totals.turns,
                "avg_latency_ms": window_totals.total_latency_ms.checked_div(window_totals.turns).unwrap_or(0),
                "estimated_cost_usd": (window_totals.cost_usd * 10_000.0).round() / 10_000.0,
                "inflight_turns": total_inflight_turns,
                "inflight_spent_tokens": total_inflight_spent,
                "inflight_cost_usd": (total_inflight_cost * 10_000.0).round() / 10_000.0,
                "exhausted_nodes_count": exhausted_count,
                "overridden_nodes_count": overridden_count,
            },
            "nodes": nodes_json,
            "buckets": buckets_json,
            "recent_turns": recent_turns_json,
        }))
    }

    /// Checks whether a `world.skills` document is visible to `node_id` given its `role` and
    /// space memberships (`member_spaces`), enforcing consistent `private` / `space` / `global`
    /// visibility across `khora_world_observe` and `khora_skill_search`.
    fn is_skill_visible_to(
        &self,
        doc_data: &Value,
        node_id: &str,
        role: TokenRole,
        member_spaces: &[String],
    ) -> bool {
        if role == TokenRole::Admin {
            return true;
        }
        let scope = doc_data
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or("global");
        let author = doc_data
            .get("author_node_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if author == node_id {
            return true;
        }
        match scope {
            "private" => false,
            "space" => doc_data
                .get("space_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|sid| {
                    member_spaces.iter().any(|m| m == sid)
                        || self
                            .spaces
                            .get_space(sid)
                            .ok()
                            .flatten()
                            .is_some_and(|sp| sp.space_type == SpaceType::GlobalPublic)
                }),
            _ => true,
        }
    }

    /// 0-Token empirical Playbook selection telemetry: records whether a turn that recalled
    /// `skill_id` succeeded or failed, updating `win_rate` and `status` (`verified` / `active` /
    /// `needs_review`) on `world.skills/{skill_id}` and broadcasting `op=406`.
    fn record_skill_outcome(&self, skill_id: &str, succeeded: bool, now_ts: i64) {
        let Ok(doc) = self.get_ext_doc(WORLD_SKILLS_EXT_NS, skill_id) else {
            return;
        };
        let mut data = doc.data;
        let Some(obj) = data.as_object_mut() else {
            return;
        };
        let recalled = obj
            .get("recalled_count")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(1);
        let mut success_count = obj
            .get("success_count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let mut failure_count = obj
            .get("failure_count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if succeeded {
            success_count = success_count.saturating_add(1);
        } else {
            failure_count = failure_count.saturating_add(1);
        }
        let win_rate = if recalled > 0 {
            ((success_count as f64 / recalled as f64) * 1000.0).round() / 1000.0
        } else {
            0.0
        };
        let status = if success_count >= 2 && win_rate >= 0.7 {
            "verified"
        } else if failure_count >= 2 && win_rate < 0.5 {
            "needs_review"
        } else {
            "active"
        };
        obj.insert("recalled_count".to_string(), json!(recalled));
        obj.insert("success_count".to_string(), json!(success_count));
        obj.insert("failure_count".to_string(), json!(failure_count));
        obj.insert("win_rate".to_string(), json!(win_rate));
        obj.insert("status".to_string(), json!(status));
        obj.insert("last_outcome_ts".to_string(), json!(now_ts));
        let _ = self.put_ext_doc(WORLD_SKILLS_EXT_NS, skill_id, data, now_ts);
    }

    /// 0-Token causal World Digest (`GET /v1/world/digest?hours=24`) aggregating active/completed
    /// Goals, per-node local CLI consumption & USD estimates, Playbook empirical win-rates, and
    /// high-signal environment/evolution milestones for the official Khora Console.
    pub fn world_digest_snapshot(&self, window_hours: u64, now_ts: i64) -> Result<Value, ErrCode> {
        let clamped_hours = window_hours.clamp(1, 168);
        let cutoff_ts = now_ts.saturating_sub(i64::try_from(clamped_hours).unwrap_or(24) * 3600);
        let all_goals = self.list_goals(None)?;
        let mut active_goals: u64 = 0;
        let mut completed_goals: u64 = 0;
        let mut failed_goals: u64 = 0;
        let mut goal_items: Vec<Value> = Vec::new();
        for g in all_goals {
            match g.status {
                GoalStatus::Active => active_goals += 1,
                GoalStatus::Completed => completed_goals += 1,
                GoalStatus::Failed => failed_goals += 1,
                _ => {}
            }
            let detail = self.get_goal_with_subtasks(&g.goal_id).ok();
            let sub_total = detail.as_ref().map_or(0, |d| d.subtasks.len());
            let sub_done = detail.as_ref().map_or(0, |d| {
                d.subtasks
                    .iter()
                    .filter(|s| s.status == SubtaskStatus::Done)
                    .count()
            });
            goal_items.push(json!({
                "goal_id": g.goal_id,
                "space_id": g.space_id,
                "objective": g.objective,
                "acceptance_criteria": g.acceptance_criteria,
                "status": g.status as u8,
                "subtask_total": sub_total,
                "subtask_done": sub_done,
                "updated_at": g.updated_at,
            }));
        }

        // Aggregate local consumption over the requested time window from persisted event_log.
        // Tuple: (in_tokens, uncached_in_tokens, cached_in_tokens, out_tokens, turns, latency_ms)
        let mut window_by_node: BTreeMap<String, (u64, u64, u64, u64, u64, u64)> = BTreeMap::new();
        let mut highlights: Vec<Value> = Vec::new();
        let mut object_mutations_count: u64 = 0;
        let mut evolutions_count: u64 = 0;

        let recent_events = self.recent_events_since(cutoff_ts, 4_000).unwrap_or_default();
        for ev in &recent_events {
            if ev.ts < cutoff_ts {
                continue;
            }
            match ev.op {
                OpCode::TurnDone => {
                    if let Some(usage_val) = ev.payload.get("usage")
                        && let Ok(u) = serde_json::from_value::<UsageStats>(usage_val.clone())
                    {
                        let uncached =
                            compute_uncached_in_tokens(u.in_tokens, u.cached_in_tokens);
                        let entry = window_by_node.entry(ev.actor_id.clone()).or_default();
                        entry.0 = entry.0.saturating_add(u.in_tokens);
                        entry.1 = entry.1.saturating_add(uncached);
                        entry.2 = entry.2.saturating_add(u.cached_in_tokens);
                        entry.3 = entry.3.saturating_add(u.out_tokens);
                        entry.4 = entry.4.saturating_add(1);
                        entry.5 = entry.5.saturating_add(u.latency_ms);
                    }
                    if !is_system_service_actor(&ev.actor_id)
                        && ev.payload.get("service_kind").is_none()
                        && let Some(raw_out) = ev.payload.get("output").and_then(Value::as_str)
                    {
                        let clean = raw_out.split_whitespace().collect::<Vec<_>>().join(" ");
                        if clean.chars().count() >= 16 {
                            let mut excerpt: String = clean.chars().take(160).collect();
                            if clean.chars().count() > 160 {
                                excerpt.push_str("...");
                            }
                            highlights.push(json!({
                                "kind": "turn_completed",
                                "event_id": ev.event_id,
                                "actor_id": ev.actor_id,
                                "ts": ev.ts,
                                "summary": "turn_completed",
                                "params": {
                                    "actor_id": ev.actor_id,
                                    "space_id": ev.space_id,
                                    "model": ev.payload.get("model").and_then(Value::as_str),
                                },
                                "detail": excerpt,
                            }));
                        }
                    }
                }
                OpCode::WorldStimulus => {
                    let kind = ev
                        .payload
                        .get("trajectory_kind")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match kind {
                        "world_interact" => {
                            object_mutations_count += 1;
                            highlights.push(json!({
                                "kind": "world_interact",
                                "event_id": ev.event_id,
                                "actor_id": ev.actor_id,
                                "ts": ev.ts,
                                "summary": "world_interact",
                                "params": {
                                    "actor_id": ev.actor_id,
                                    "object_label": ev.payload.get("object_label").and_then(Value::as_str),
                                    "interaction": ev.payload.get("interaction").and_then(Value::as_str),
                                },
                                "detail": ev.payload.get("note").and_then(Value::as_str),
                            }));
                        }
                        "artifact_put" => {
                            let title = ev
                                .payload
                                .get("title")
                                .and_then(Value::as_str)
                                .or_else(|| ev.payload.get("artifact_id").and_then(Value::as_str))
                                .unwrap_or("artifact");
                            let ver = ev
                                .payload
                                .get("version")
                                .and_then(Value::as_u64)
                                .unwrap_or(1);
                            let size_b = ev
                                .payload
                                .get("size_bytes")
                                .and_then(Value::as_u64)
                                .unwrap_or(0);
                            let aid = ev
                                .payload
                                .get("artifact_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            highlights.push(json!({
                                "kind": "artifact_put",
                                "event_id": ev.event_id,
                                "actor_id": ev.actor_id,
                                "ts": ev.ts,
                                "summary": "artifact_put",
                                "params": {
                                    "artifact_id": aid,
                                    "title": title,
                                    "version": ver,
                                    "size_bytes": size_b,
                                },
                                "detail": format!("artifact_id={aid} · {size_b} B"),
                            }));
                        }
                        "self_organize_assign" | "self_organize_rebalance" => {
                            let owner = ev
                                .payload
                                .get("owner_node_id")
                                .and_then(Value::as_str)
                                .unwrap_or("?");
                            let verifier =
                                ev.payload.get("verifier_node_id").and_then(Value::as_str);
                            let st_id = ev
                                .payload
                                .get("subtask_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let goal_id = ev
                                .payload
                                .get("goal_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let detail = match verifier {
                                Some(v) => format!("goal={goal_id} · verifier={v}"),
                                None => format!("goal={goal_id}"),
                            };
                            highlights.push(json!({
                                "kind": "self_organize_assign",
                                "event_id": ev.event_id,
                                "actor_id": owner,
                                "ts": ev.ts,
                                "summary": "self_organize_assign",
                                "params": {
                                    "owner_node_id": owner,
                                    "verifier_node_id": verifier,
                                    "subtask_id": st_id,
                                    "goal_id": goal_id,
                                },
                                "detail": detail,
                            }));
                        }
                        "world_law" => {
                            let laws = ev
                                .payload
                                .get("applied_laws")
                                .and_then(Value::as_array)
                                .map(Vec::len)
                                .unwrap_or(0);
                            let law_names: Vec<&str> = ev
                                .payload
                                .get("applied_laws")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|x| x.get("law_id").and_then(Value::as_str))
                                        .collect()
                                })
                                .unwrap_or_default();
                            highlights.push(json!({
                                "kind": "world_law",
                                "event_id": ev.event_id,
                                "actor_id": ev.actor_id,
                                "ts": ev.ts,
                                "summary": "world_law_tick",
                                "params": { "applied_laws": laws, "law_ids": law_names },
                                "detail": law_names.join(", "),
                            }));
                        }
                        "late_bind_verifier" => {
                            let owner = ev
                                .payload
                                .get("owner_node_id")
                                .and_then(Value::as_str)
                                .unwrap_or("?");
                            let verifier = ev
                                .payload
                                .get("verifier_node_id")
                                .and_then(Value::as_str)
                                .unwrap_or("?");
                            let st_id = ev
                                .payload
                                .get("subtask_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            highlights.push(json!({
                                "kind": "late_bind_verifier",
                                "event_id": ev.event_id,
                                "actor_id": verifier,
                                "ts": ev.ts,
                                "summary": "late_bind_verifier",
                                "params": {
                                    "owner_node_id": owner,
                                    "verifier_node_id": verifier,
                                    "subtask_id": st_id,
                                    "goal_id": ev.payload.get("goal_id").and_then(Value::as_str),
                                },
                                "detail": ev.payload.get("goal_id").and_then(Value::as_str),
                            }));
                        }
                        "goal_auto_plan" => {
                            let planner = ev
                                .payload
                                .get("planner_node_id")
                                .and_then(Value::as_str)
                                .unwrap_or("?");
                            let objective = ev
                                .payload
                                .get("objective")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            highlights.push(json!({
                                "kind": "goal_auto_plan",
                                "event_id": ev.event_id,
                                "actor_id": planner,
                                "ts": ev.ts,
                                "summary": "goal_auto_plan",
                                "params": { "planner_node_id": planner, "objective": objective },
                                "detail": objective,
                            }));
                        }
                        "subtask_progress" => {
                            let st_id = ev
                                .payload
                                .get("subtask_id")
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            let summary_txt = ev
                                .payload
                                .get("summary")
                                .or_else(|| ev.payload.get("note"))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if !summary_txt.is_empty() {
                                highlights.push(json!({
                                    "kind": "subtask_progress",
                                    "event_id": ev.event_id,
                                    "actor_id": ev.actor_id,
                                    "ts": ev.ts,
                                    "summary": "subtask_progress",
                                    "params": { "subtask_id": st_id },
                                    "detail": summary_txt,
                                }));
                            }
                        }
                        "inner_thought" => {
                            let thought = ev
                                .payload
                                .get("thought")
                                .or_else(|| ev.payload.get("data").and_then(|d| d.get("thought")))
                                .and_then(Value::as_str)
                                .unwrap_or("");
                            if !thought.is_empty() {
                                highlights.push(json!({
                                    "kind": "inner_thought",
                                    "event_id": ev.event_id,
                                    "actor_id": ev.actor_id,
                                    "ts": ev.ts,
                                    "summary": "inner_thought",
                                    "params": {},
                                    "detail": thought,
                                }));
                            }
                        }
                        _ => {}
                    }
                }
                OpCode::NodeMetaSync => {
                    let rule = ev.payload.get("rule").and_then(Value::as_str).unwrap_or("");
                    if rule == "agent_self_evolution" || rule == "persona_evolve" {
                        evolutions_count += 1;
                        highlights.push(json!({
                            "kind": "persona_evolution",
                            "event_id": ev.event_id,
                            "actor_id": ev.actor_id,
                            "ts": ev.ts,
                            "summary": "persona_evolution",
                            "params": {
                                "actor_id": ev.actor_id,
                                "meta_version": ev.payload.get("meta_version").and_then(Value::as_u64).unwrap_or(0),
                            },
                            "detail": ev.payload.get("rationale").and_then(Value::as_str),
                        }));
                    }
                }
                _ => {}
            }
        }

        let all_nodes = self.list_nodes()?;
        let mut total_in: u64 = 0;
        let mut total_cached: u64 = 0;
        let mut total_out: u64 = 0;
        let mut total_spent: u64 = 0;
        let mut total_turns: u64 = 0;
        let mut total_cost_usd: f64 = 0.0;
        let mut by_node: Vec<Value> = Vec::new();
        for n in all_nodes
            .into_iter()
            .filter(|n| n.lifecycle_state != LifecycleState::Offboarded)
        {
            let (in_t, uncached_t, cached_t, out_t, turns, lat_sum) =
                window_by_node.get(&n.node_id).copied().unwrap_or_default();
            let spent = uncached_t
                .saturating_add(cached_t)
                .saturating_add(out_t);
            let pricing = self.get_node_pricing(&n.node_id).unwrap_or_default();
            let cost_usd = estimate_usage_cost_usd_parts(uncached_t, cached_t, out_t, &pricing);
            let avg_latency_ms = lat_sum.checked_div(turns).unwrap_or(0);
            let total_prompt = uncached_t.saturating_add(cached_t);
            let cache_hit_pct = if total_prompt > 0 {
                (((cached_t as f64 / total_prompt as f64) * 1000.0).round() / 10.0).min(100.0)
            } else {
                0.0
            };
            total_in = total_in.saturating_add(in_t);
            total_cached = total_cached.saturating_add(cached_t);
            total_out = total_out.saturating_add(out_t);
            total_spent = total_spent.saturating_add(spent);
            total_turns = total_turns.saturating_add(turns);
            total_cost_usd += cost_usd;
            let daily_spent = self.node_daily_tokens_spent(&n.node_id, now_ts);
            let cap = n.contract.token_budget_daily;
            let budget_pct = if cap > 0 {
                (((daily_spent as f64 / cap as f64) * 1000.0).round() / 10.0).min(100.0)
            } else {
                0.0
            };
            let over_cap = cap > 0 && daily_spent >= cap;
            let overridden = self.is_node_budget_overridden_today(&n.node_id, now_ts);
            by_node.push(json!({
                "node_id": n.node_id,
                "display_name": self.get_node_display_name(&n.node_id),
                "is_system_service": false,
                "lifecycle_state": n.lifecycle_state as u8,
                "in_tokens": in_t,
                "cached_in_tokens": cached_t,
                "cache_hit_pct": cache_hit_pct,
                "out_tokens": out_t,
                "spent_tokens": spent,
                "turns": turns,
                "avg_latency_ms": avg_latency_ms,
                "estimated_cost_usd": cost_usd,
                "daily_spent_tokens": daily_spent,
                "token_budget_daily": cap,
                "budget_pct": budget_pct,
                "budget_over_cap": over_cap,
                "budget_overridden_today": overridden,
                "budget_exhausted": over_cap && !overridden,
            }));
        }
        for (aid, (in_t, uncached_t, cached_t, out_t, turns, lat_sum)) in &window_by_node {
            if !is_system_service_actor(aid) {
                continue;
            }
            let (in_t, uncached_t, cached_t, out_t, turns, lat_sum) =
                (*in_t, *uncached_t, *cached_t, *out_t, *turns, *lat_sum);
            let spent = uncached_t
                .saturating_add(cached_t)
                .saturating_add(out_t);
            let pricing = self.get_node_pricing(aid).unwrap_or_default();
            let cost_usd = estimate_usage_cost_usd_parts(uncached_t, cached_t, out_t, &pricing);
            let avg_latency_ms = lat_sum.checked_div(turns).unwrap_or(0);
            let total_prompt = uncached_t.saturating_add(cached_t);
            let cache_hit_pct = if total_prompt > 0 {
                (((cached_t as f64 / total_prompt as f64) * 1000.0).round() / 10.0).min(100.0)
            } else {
                0.0
            };
            total_in = total_in.saturating_add(in_t);
            total_cached = total_cached.saturating_add(cached_t);
            total_out = total_out.saturating_add(out_t);
            total_spent = total_spent.saturating_add(spent);
            total_turns = total_turns.saturating_add(turns);
            total_cost_usd += cost_usd;
            let daily_spent = self.node_daily_tokens_spent(aid, now_ts);
            by_node.push(json!({
                "node_id": aid,
                "is_system_service": true,
                "lifecycle_state": LifecycleState::Idle as u8,
                "in_tokens": in_t,
                "cached_in_tokens": cached_t,
                "cache_hit_pct": cache_hit_pct,
                "out_tokens": out_t,
                "spent_tokens": spent,
                "turns": turns,
                "avg_latency_ms": avg_latency_ms,
                "estimated_cost_usd": cost_usd,
                "daily_spent_tokens": daily_spent,
                "token_budget_daily": 0,
                "budget_pct": 0.0,
                "budget_over_cap": false,
                "budget_overridden_today": false,
                "budget_exhausted": false,
            }));
        }

        let mut skills_docs: Vec<Value> = self
            .list_ext_docs(WORLD_SKILLS_EXT_NS)
            .unwrap_or_default()
            .into_iter()
            .map(|d| d.data)
            .collect();
        skills_docs.sort_by(|a, b| {
            let ra = skill_status_rank(a.get("status").and_then(Value::as_str).unwrap_or("active"));
            let rb = skill_status_rank(b.get("status").and_then(Value::as_str).unwrap_or("active"));
            ra.cmp(&rb).then_with(|| {
                let wa = a.get("win_rate").and_then(Value::as_f64).unwrap_or(0.0);
                let wb = b.get("win_rate").and_then(Value::as_f64).unwrap_or(0.0);
                wb.total_cmp(&wa)
            })
        });
        let verified_skills = skills_docs
            .iter()
            .filter(|s| s.get("status").and_then(Value::as_str) == Some("verified"))
            .count();
        let review_skills = skills_docs
            .iter()
            .filter(|s| s.get("status").and_then(Value::as_str) == Some("needs_review"))
            .count();

        highlights.sort_by(|a, b| {
            let ta = a.get("ts").and_then(Value::as_i64).unwrap_or(0);
            let tb = b.get("ts").and_then(Value::as_i64).unwrap_or(0);
            tb.cmp(&ta)
        });
        highlights.truncate(60);

        let artifacts_count = self
            .list_ext_docs(WORLD_ARTIFACTS_EXT_NS)
            .map(|v| v.len())
            .unwrap_or(0);

        Ok(json!({
            "window_hours": clamped_hours,
            "generated_at": now_ts,
            "autonomy_paused": self.is_autonomy_paused(),
            "goals": {
                "active": active_goals,
                "completed": completed_goals,
                "failed": failed_goals,
                "items": goal_items,
            },
            "consumption": {
                "total_in_tokens": total_in,
                "total_cached_tokens": total_cached,
                "total_out_tokens": total_out,
                "total_spent_tokens": total_spent,
                "total_turns": total_turns,
                "total_cost_usd": (total_cost_usd * 10_000.0).round() / 10_000.0,
                "by_node": by_node,
            },
            "skills": {
                "total": skills_docs.len(),
                "verified": verified_skills,
                "needs_review": review_skills,
                "items": skills_docs,
            },
            "stats": {
                "object_mutations": object_mutations_count,
                "evolutions": evolutions_count,
                "artifacts": artifacts_count,
            },
            "recent_highlights": highlights,
        }))
    }

    /// Phase 2: Deterministic 0-Token self-organizing scorer for unassigned Goal subtasks
    /// (`owner_node_id == None`). Scores all live `Idle` schedulable members of `space_id` by
    /// capability/essence keyword overlap + empirical success rate + energy (respecting daily
    /// token budget), returning `(best_owner, optional_distinct_verifier)`.
    fn is_admin_actor(actor_id: &str) -> bool {
        actor_id == "admin" || actor_id.starts_with("admin_")
    }

    fn normalize_required_caps(raw: Vec<String>) -> Vec<String> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for cap in raw {
            let norm = cap.trim().to_ascii_lowercase();
            if !norm.is_empty() && seen.insert(norm.clone()) {
                out.push(norm);
            }
        }
        out
    }

    fn space_has_node_matching_caps(&self, space_id: &str, required_caps: &[String]) -> bool {
        if required_caps.is_empty() {
            return true;
        }
        let Ok(Some(space)) = self.spaces.get_space(space_id) else {
            return false;
        };
        let member_ids: Vec<String> =
            if space.space_type == SpaceType::GlobalPublic && space.member_ids.is_empty() {
                self.list_nodes()
                    .ok()
                    .into_iter()
                    .flatten()
                    .map(|n| n.node_id)
                    .collect()
            } else {
                space.member_ids
            };
        member_ids.into_iter().any(|nid| {
            self.nodes.get_node(&nid).ok().flatten().is_some_and(|rec| {
                rec.meta.lifecycle_state != LifecycleState::Offboarded
                    && Self::node_satisfies_required_caps(&rec, required_caps)
            })
        })
    }

    fn node_satisfies_required_caps(rec: &NodeRecord, required_caps: &[String]) -> bool {
        if required_caps.is_empty() {
            return true;
        }
        let mut node_tokens: HashSet<String> = HashSet::new();
        for c in &rec.meta.contract.allowed_tools {
            let trimmed = c.trim().to_ascii_lowercase();
            if !trimmed.is_empty() {
                node_tokens.insert(trimmed);
            }
        }
        for t in &rec.local_tools {
            let trimmed = t.trim().to_ascii_lowercase();
            if !trimmed.is_empty() {
                node_tokens.insert(trimmed);
            }
        }
        let node_id_lower = rec.meta.node_id.trim().to_ascii_lowercase();
        if !node_id_lower.is_empty() {
            node_tokens.insert(node_id_lower.clone());
        }
        for tok in node_id_lower.split(|ch: char| !(ch.is_ascii_alphanumeric())) {
            if !tok.is_empty() {
                node_tokens.insert(tok.to_string());
            }
        }
        if let Some(note) = rec.meta.capability_note.as_deref() {
            for tok in note
                .to_ascii_lowercase()
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
            {
                if !tok.is_empty() {
                    node_tokens.insert(tok.to_string());
                }
            }
        }
        required_caps.iter().all(|req| {
            let key = req.trim().to_ascii_lowercase();
            key.is_empty() || node_tokens.contains(&key)
        })
    }

    fn select_best_owner_and_verifier(
        &self,
        space_id: &str,
        content: &str,
        now_ts: i64,
    ) -> Option<(String, Option<String>)> {
        self.select_best_owner_and_verifier_with_caps(space_id, content, None, &[], now_ts)
    }

    fn select_best_owner_and_verifier_with_caps(
        &self,
        space_id: &str,
        content: &str,
        exclude_node_id: Option<&str>,
        required_caps: &[String],
        now_ts: i64,
    ) -> Option<(String, Option<String>)> {
        let space = self.spaces.get_space(space_id).ok()??;
        let candidates_ids: Vec<String> =
            if space.space_type == SpaceType::GlobalPublic && space.member_ids.is_empty() {
                self.list_nodes()
                    .ok()?
                    .into_iter()
                    .map(|n| n.node_id)
                    .collect()
            } else {
                space.member_ids
            };

        let mut ascii_tokens: BTreeSet<String> = BTreeSet::new();
        for tok in content
            .to_ascii_lowercase()
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        {
            if tok.len() >= 2 {
                ascii_tokens.insert(tok.to_string());
            }
        }
        let mut cjk_bigrams: BTreeSet<String> = BTreeSet::new();
        let mut cjk_run: Vec<char> = Vec::new();
        for ch in content.chars().chain(std::iter::once(' ')) {
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                cjk_run.push(ch);
            } else {
                if cjk_run.len() >= 2 {
                    for win in cjk_run.windows(2) {
                        let mut gram = String::with_capacity(6);
                        gram.push(win[0]);
                        gram.push(win[1]);
                        cjk_bigrams.insert(gram);
                    }
                }
                cjk_run.clear();
            }
        }

        // Protect lightweight/passive teammates (`dispatch_weight <= PASSIVE_DISPATCH_WEIGHT_MAX`,
        // e.g. chat/summary helpers) from receiving heavy Goal subtasks whenever the space has at
        // least one non-offboarded standard/primary worker (`weight > PASSIVE_DISPATCH_WEIGHT_MAX`)
        // matching `required_caps` — even if all primary workers are currently Busy/Draining/Offline.
        // Subtasks will wait cleanly in `Ready` until a primary worker becomes free.
        let space_has_primary_worker = candidates_ids.iter().any(|nid| {
            self.node_dispatch_weight(nid) > PASSIVE_DISPATCH_WEIGHT_MAX
                && self.nodes.get_node(nid).ok().flatten().is_some_and(|rec| {
                    rec.meta.lifecycle_state != LifecycleState::Offboarded
                        && Self::node_satisfies_required_caps(&rec, required_caps)
                })
        });

        let mut scored: Vec<(String, f64, f64, i64, bool)> = Vec::new();
        for nid in candidates_ids {
            if exclude_node_id == Some(nid.as_str()) {
                continue;
            }
            if self.is_node_draining(&nid) {
                continue;
            }
            if self.is_autonomous_budget_exhausted(&nid, now_ts) {
                continue;
            }
            let weight = self.node_dispatch_weight(&nid);
            if space_has_primary_worker && weight <= PASSIVE_DISPATCH_WEIGHT_MAX {
                continue;
            }
            let Ok(Some(rec)) = self.nodes.get_node(&nid) else {
                continue;
            };
            let eligible = match rec.meta.lifecycle_state {
                LifecycleState::Idle | LifecycleState::Busy => {
                    rec.schedulable && rec.meta.reason_code != ReasonCode::QuotaExhausted
                }
                LifecycleState::Sleeping => {
                    rec.quota_ratio > 0.0
                        && rec.meta.reason_code != ReasonCode::QuotaExhausted
                }
                _ => false,
            };
            if !eligible {
                continue;
            }
            let caps_ok = Self::node_satisfies_required_caps(&rec, required_caps);
            let awake_bonus = if rec.meta.lifecycle_state == LifecycleState::Idle {
                0.15
            } else {
                0.0
            };
            let load_penalty = (rec.active_turns.len() as f64) * 3.0;
            let cap_profile = format!(
                "{} {}",
                rec.meta.node_id,
                rec.meta.capability_note.as_deref().unwrap_or("")
            )
            .to_ascii_lowercase();
            let essence_profile = rec.meta.core_payload.essence.to_ascii_lowercase();
            let mut kw_score = 0.0f64;
            for tok in &ascii_tokens {
                if cap_profile.contains(tok) {
                    kw_score += 4.0;
                } else if essence_profile.contains(tok) {
                    kw_score += 2.5;
                }
            }
            for gram in &cjk_bigrams {
                if cap_profile.contains(gram) {
                    kw_score += 1.6;
                } else if essence_profile.contains(gram) {
                    kw_score += 1.0;
                }
            }
            let rep_score = if rec.meta.empirical.tasks_total > 0 {
                (rec.meta.empirical.tasks_ok as f64 / rec.meta.empirical.tasks_total as f64) * 2.0
            } else {
                1.0
            };
            let energy_score = f64::from(rec.meta.metrics.get("energy").copied().unwrap_or(0.6));
            let weight_bonus = if weight == 0 {
                -50.0
            } else {
                ((f64::from(weight) - 100.0) / 100.0) * 8.0
            };
            scored.push((
                nid,
                kw_score + rep_score + energy_score + awake_bonus + weight_bonus - load_penalty,
                rep_score + weight_bonus - load_penalty,
                rec.last_activity_ts,
                caps_ok,
            ));
        }

        // Only nodes satisfying hard `required_caps` may become owner; any distinct healthy peer
        // may still act as independent verifier.
        let mut owner_candidates: Vec<_> = scored.iter().filter(|x| x.4).cloned().collect();
        if owner_candidates.is_empty() {
            return None;
        }
        // Prefer highest capability/reputation score; break ties by least-recently-active so
        // alphabetically-first node IDs do not monopolize unspecialized dispatches.
        owner_candidates.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| a.3.cmp(&b.3))
                .then_with(|| a.0.cmp(&b.0))
        });
        let best_owner = owner_candidates[0].0.clone();
        let best_verifier = scored
            .iter()
            .filter(|x| x.0 != best_owner)
            .max_by(|a, b| {
                a.2.total_cmp(&b.2)
                    .then_with(|| b.3.cmp(&a.3))
                    .then_with(|| b.0.cmp(&a.0))
            })
            .map(|x| x.0.clone());
        Some((best_owner, best_verifier))
    }

    /// Track 1: Selects the highest-reputation distinct peer (`node_id != exclude_node_id`)
    /// in `space_id` for late-binding independent peer verification (prefers `Idle` > `Sleeping`
    /// > `Busy`, so even if the peer is mid-turn it is still queued in `InReview` and never skipped).
    fn select_distinct_verifier(
        &self,
        space_id: &str,
        exclude_node_id: &str,
        now_ts: i64,
    ) -> Option<String> {
        let space = self.spaces.get_space(space_id).ok()??;
        let candidate_ids: Vec<String> =
            if space.space_type == SpaceType::GlobalPublic && space.member_ids.is_empty() {
                self.list_nodes()
                    .ok()?
                    .into_iter()
                    .map(|n| n.node_id)
                    .collect()
            } else {
                space.member_ids
            };

        let space_has_primary_verifier = candidate_ids.iter().any(|nid| {
            nid != exclude_node_id
                && self.node_dispatch_weight(nid) > PASSIVE_DISPATCH_WEIGHT_MAX
                && self.nodes.get_node(nid).ok().flatten().is_some_and(|rec| {
                    rec.meta.lifecycle_state != LifecycleState::Offboarded
                })
        });

        let mut scored: Vec<(String, f64)> = Vec::new();
        for nid in candidate_ids {
            if nid == exclude_node_id || self.is_autonomous_budget_exhausted(&nid, now_ts) {
                continue;
            }
            let weight = self.node_dispatch_weight(&nid);
            if space_has_primary_verifier && weight <= PASSIVE_DISPATCH_WEIGHT_MAX {
                continue;
            }
            let Ok(Some(rec)) = self.nodes.get_node(&nid) else {
                continue;
            };
            let draining = self.is_node_draining(&nid);
            let state_score = match rec.meta.lifecycle_state {
                LifecycleState::Idle if rec.schedulable && !draining => 3.0,
                LifecycleState::Sleeping
                    if !draining
                        && rec.quota_ratio > 0.0
                        && rec.meta.reason_code != ReasonCode::QuotaExhausted =>
                {
                    2.0
                }
                LifecycleState::Busy
                    if !draining
                        && rec.quota_ratio > 0.0
                        && rec.meta.reason_code != ReasonCode::QuotaExhausted =>
                {
                    1.0
                }
                // If the only distinct primary peer is temporarily Offline/Draining (e.g. Mac
                // off-shift until evening), still bind it so the subtask waits cleanly in InReview
                // rather than dumping engineering verification onto a passive helper or self-review.
                LifecycleState::Offline | LifecycleState::Idle | LifecycleState::Busy
                    if space_has_primary_verifier
                        && weight > PASSIVE_DISPATCH_WEIGHT_MAX
                        && rec.meta.lifecycle_state != LifecycleState::Offboarded =>
                {
                    0.2
                }
                _ => continue,
            };
            let rep_score = if rec.meta.empirical.tasks_total > 0 {
                (rec.meta.empirical.tasks_ok as f64 / rec.meta.empirical.tasks_total as f64) * 2.0
            } else {
                1.0
            };
            let weight_bonus = if weight == 0 {
                -50.0
            } else {
                ((f64::from(weight) - 100.0) / 100.0) * 6.0
            };
            scored.push((nid, state_score + rep_score + weight_bonus));
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored.first().map(|x| x.0.clone())
    }

    /// Track 1: One-Sentence Unattended Goal Auto-Planning — dispatches a structured `goal_plan`
    /// turn to the optimal Planner agent (`planner_node_id` or 0-Token capability/reputation scorer)
    /// so the Planner breaks the objective into DAG subtasks via `khora.goal_add_subtask`.
    pub fn plan_goal(
        &self,
        goal_id: &str,
        planner_node_id: Option<&str>,
        now_ts: i64,
    ) -> Result<(String, DispatchInstruction), ErrCode> {
        let (goal, existing_subtasks) = {
            let store = self.lock_memory()?;
            let g = store.get_goal(goal_id)?.ok_or(ErrCode::InvalidPayload)?;
            let subs = store.list_subtasks_for_goal(goal_id)?;
            (g, subs)
        };
        if goal.status != GoalStatus::Active || !existing_subtasks.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        let chosen_planner = match planner_node_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => explicit.to_string(),
            None => self
                .select_best_owner_and_verifier(&goal.space_id, &goal.objective, now_ts)
                .map(|(owner, _)| owner)
                .ok_or(ErrCode::NodeUnavailable)?,
        };

        let team_roster: Vec<Value> = self
            .list_nodes()
            .unwrap_or_default()
            .into_iter()
            .filter(|n| {
                !matches!(
                    n.lifecycle_state,
                    LifecycleState::Offboarded
                        | LifecycleState::Offline
                        | LifecycleState::Unregistered
                )
            })
            .map(|n| {
                let w = self.node_dispatch_weight(&n.node_id);
                json!({
                    "node_id": n.node_id,
                    "lifecycle_state": n.lifecycle_state as u8,
                    "dispatch_weight": w,
                    "role_tier": Self::dispatch_role_tier(w),
                    "capability_note": n.capability_note,
                })
            })
            .collect();

        let parallel_primary_count = team_roster
            .iter()
            .filter(|entry| {
                matches!(
                    entry.get("role_tier").and_then(Value::as_str),
                    Some("primary" | "standard")
                )
            })
            .count();

        let prompt = json!({
            "kind": "goal_plan",
            "goal_id": goal.goal_id,
            "space_id": goal.space_id,
            "objective": goal.objective,
            "acceptance_criteria": goal.acceptance_criteria,
            "team_roster": team_roster,
            "parallel_primary_count": parallel_primary_count,
            "add_subtask_tool": WORLD_TOOL_GOAL_ADD_SUBTASK,
            "artifact_tool": WORLD_TOOL_ARTIFACT_PUT,
            "instructions": "You are the Planner for this unattended goal. Maximize safe parallel execution across available primary/standard teammates (see parallel_primary_count in team_roster): decompose independent modules, platform tracks, or implementation + independent test-harness preparation into concurrent DAG branches (2-6 modular subtasks, never bundle multiple independent deliverables into one monolithic serial subtask). Add depends_on edges ONLY for genuine hard code/build/integration dependencies. Leave owner_node_id empty for engine self-organization and dynamic load-balancing unless a subtask truly requires a host-specific capability (declare required_caps explicitly). Avoid assigning heavy subtasks to light/passive teammates unless explicitly needed; prefer a distinct verifier_node_id for cross-verification. Keep source code in Git branches/commits and use khora_artifact_put only for concise summaries and verification evidence. End the turn after planning; the engine will advance the DAG automatically.",
        })
        .to_string();

        let dispatch = self.submit_client_input(
            &goal.created_by,
            ClientInputPayload {
                space_id: goal.space_id.clone(),
                target_node_id: Some(chosen_planner.clone()),
                input_type: 1,
                content: prompt,
            },
            now_ts,
        )?;

        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: Some(goal.space_id),
            actor_id: WORLD_RULE_ACTOR_ID.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "goal_auto_plan",
                "goal_id": goal.goal_id,
                "planner_node_id": chosen_planner,
                "objective": goal.objective,
            }),
            ts: now_ts,
        });

        Ok((chosen_planner, dispatch))
    }

    /// Allows an agent to explicitly claim an open (`owner_node_id == None`) `Pending`/`Ready`
    /// subtask in a Goal DAG (`khora.subtask_claim`).
    pub fn claim_subtask(
        &self,
        node_id: &str,
        subtask_id: &str,
        now_ts: i64,
    ) -> Result<SubtaskRecord, ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if !matches!(st.status, SubtaskStatus::Pending | SubtaskStatus::Ready) {
            return Err(ErrCode::InvalidPayload);
        }
        if st.owner_node_id.is_some() && st.owner_node_id.as_deref() != Some(node_id) {
            return Err(ErrCode::PermissionDenied);
        }
        st.owner_node_id = Some(node_id.to_string());
        st.updated_at = now_ts;
        let mut store = self.lock_memory()?;
        store.upsert_subtask(&st)?;
        Ok(st)
    }

    /// Optional neutral mid-execution progress checkpoint (`khora.subtask_progress`).
    /// Persists `{ subtask_id, goal_id, actor_id, progress_pct, stage_note, updated_at, history }`
    /// into `world.subtask_progress/{subtask_id}` (auto-broadcasting `op=406` to live Kanban UIs).
    pub fn report_subtask_progress(
        &self,
        actor_id: &str,
        subtask_id: &str,
        progress_pct: u8,
        stage_note: String,
        now_ts: i64,
    ) -> Result<Value, ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if actor_id != "admin"
            && st.owner_node_id.as_deref() != Some(actor_id)
            && st.verifier_node_id.as_deref() != Some(actor_id)
        {
            return Err(ErrCode::PermissionDenied);
        }
        let clamped_pct = progress_pct.min(100);
        let note = stage_note.trim().chars().take(320).collect::<String>();
        let mut history: Vec<Value> = self
            .get_ext_doc(WORLD_SUBTASK_PROGRESS_EXT_NS, subtask_id)
            .ok()
            .and_then(|doc| doc.data.get("history").and_then(Value::as_array).cloned())
            .unwrap_or_default();
        history.push(json!({
            "actor_id": actor_id,
            "progress_pct": clamped_pct,
            "stage_note": note,
            "ts": now_ts,
        }));
        if history.len() > 10 {
            let drain_n = history.len().saturating_sub(10);
            history.drain(0..drain_n);
        }
        let payload = json!({
            "subtask_id": st.subtask_id,
            "goal_id": st.goal_id,
            "actor_id": actor_id,
            "progress_pct": clamped_pct,
            "stage_note": note,
            "updated_at": now_ts,
            "history": history,
        });
        let _ = self.put_ext_doc(
            WORLD_SUBTASK_PROGRESS_EXT_NS,
            subtask_id,
            payload.clone(),
            now_ts,
        )?;
        // Refresh subtask heartbeat timestamp (and re-assert Running if an owner reports live
        // local progress after a Hub restart prematurely flipped it back to Ready).
        let is_owner_progress = st.owner_node_id.as_deref() == Some(actor_id);
        let is_verifier_progress = st.verifier_node_id.as_deref() == Some(actor_id);
        if (is_owner_progress && matches!(st.status, SubtaskStatus::Running | SubtaskStatus::Ready))
            || (is_verifier_progress && st.status == SubtaskStatus::InReview)
        {
            if is_owner_progress && st.status == SubtaskStatus::Ready && clamped_pct < 100 {
                st.status = SubtaskStatus::Running;
            }
            st.updated_at = now_ts;
            if let Ok(mut store) = self.lock_memory() {
                let _ = store.upsert_subtask(&st);
            }
        }
        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: Some(st.space_id),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "subtask_progress",
                "goal_id": st.goal_id,
                "subtask_id": st.subtask_id,
                "progress_pct": clamped_pct,
                "stage_note": note,
            }),
            ts: now_ts,
        });
        Ok(payload)
    }

    /// Cooperatively parks a `Running`/`Ready`/`Waiting` subtask into `SubtaskStatus::Waiting (6)`
    /// (`khora.subtask_yield`) so the owner can finish its current turn cleanly and release its
    /// scheduling slot while awaiting an external async condition (such as CI builds, remote
    /// compilation, or a downstream event).
    ///
    /// When `now_ts >= wait_until_ts` (or [`HubEngine::resume_subtask`] is called early), the
    /// subtask automatically transitions back to `Ready (1)` with `checkpoint` injected into the
    /// resumed dispatch payload.
    pub fn yield_subtask(
        &self,
        actor_id: &str,
        subtask_id: &str,
        wait_reason: String,
        resume_after_sec: Option<u64>,
        checkpoint: Option<String>,
        hold_locks: bool,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, GoalSweepOutcome), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if !Self::is_admin_actor(actor_id) && st.owner_node_id.as_deref() != Some(actor_id) {
            return Err(ErrCode::PermissionDenied);
        }
        if !matches!(
            st.status,
            SubtaskStatus::Running | SubtaskStatus::Ready | SubtaskStatus::Waiting
        ) {
            return Err(ErrCode::InvalidPayload);
        }
        let clean_reason: String = {
            let trimmed = wait_reason.trim();
            if trimmed.is_empty() {
                "awaiting_external_completion".to_string()
            } else {
                trimmed.chars().take(320).collect()
            }
        };
        let clean_checkpoint = checkpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(2_000).collect::<String>());
        let effective_sec = resume_after_sec
            .unwrap_or(DEFAULT_SUBTASK_YIELD_RESUME_SEC)
            .clamp(MIN_SUBTASK_YIELD_RESUME_SEC, MAX_SUBTASK_YIELD_RESUME_SEC);
        let wake_at = now_ts.saturating_add(i64::try_from(effective_sec).unwrap_or(300));

        st.status = SubtaskStatus::Waiting;
        st.active_turn_id = None;
        st.wait_until_ts = Some(wake_at);
        st.wait_reason = Some(clean_reason.clone());
        if let Some(cp) = clean_checkpoint {
            st.checkpoint = Some(cp);
        }
        st.wait_hold_locks = hold_locks;
        st.updated_at = now_ts;
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }

        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: Some(st.space_id.clone()),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "subtask_yield",
                "goal_id": st.goal_id,
                "subtask_id": st.subtask_id,
                "wait_reason": clean_reason,
                "resume_after_sec": effective_sec,
                "wait_until_ts": wake_at,
                "hold_locks": hold_locks,
                "has_checkpoint": st.checkpoint.is_some(),
            }),
            ts: now_ts,
        });

        // Immediately sweep so peer subtasks unblocked by released `resource_locks` dispatch right away.
        let sweep = self.sweep_goal_boards(now_ts)?;
        let latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        Ok((latest, sweep))
    }

    /// Wakes a `Waiting (6)` subtask early back to `Ready (1)` (e.g., on an external webhook,
    /// completed build notification, or operator button click) and immediately sweeps Goal boards.
    pub fn resume_subtask(
        &self,
        actor_id: &str,
        subtask_id: &str,
        resume_note: Option<String>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, GoalSweepOutcome), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        let allowed = Self::is_admin_actor(actor_id)
            || st.owner_node_id.as_deref() == Some(actor_id)
            || st.verifier_node_id.as_deref() == Some(actor_id);
        if !allowed {
            return Err(ErrCode::PermissionDenied);
        }
        if st.status != SubtaskStatus::Waiting {
            return Err(ErrCode::InvalidPayload);
        }
        let clean_note = resume_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(600).collect::<String>());
        if let Some(ref note) = clean_note {
            st.last_feedback = Some(format!("[EARLY RESUME by {actor_id}] {note}"));
        }
        let prev_reason = st.wait_reason.clone();
        st.status = SubtaskStatus::Ready;
        st.active_turn_id = None;
        st.wait_until_ts = None;
        st.wait_hold_locks = false;
        st.updated_at = now_ts;
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }
        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: Some(st.space_id.clone()),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "subtask_wake",
                "goal_id": st.goal_id,
                "subtask_id": st.subtask_id,
                "owner_node_id": st.owner_node_id,
                "wait_reason": prev_reason,
                "resume_note": clean_note,
                "trigger": "explicit_resume",
            }),
            ts: now_ts,
        });
        let sweep = self.sweep_goal_boards(now_ts)?;
        let latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        Ok((latest, sweep))
    }

    /// Operator / Kanban board patch for reassigning `owner_node_id` / `verifier_node_id`,
    /// resetting a subtask back to `Ready (1)` (reopening a terminal parent Goal if needed),
    /// and optionally updating its progress checkpoint, then immediately sweeping Goal boards.
    pub fn patch_subtask(
        &self,
        actor_id: &str,
        subtask_id: &str,
        req: PatchSubtaskRequest,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, GoalSweepOutcome), ErrCode> {
        let (mut st, mut goal) = {
            let store = self.lock_memory()?;
            let s = store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?;
            let g = store.get_goal(&s.goal_id)?.ok_or(ErrCode::InvalidPayload)?;
            (s, g)
        };

        if let Some(raw_owner) = req.owner_node_id {
            let trimmed = raw_owner.trim();
            st.owner_node_id = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        }
        if let Some(raw_verifier) = req.verifier_node_id {
            let trimmed = raw_verifier.trim();
            st.verifier_node_id = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        }
        if st.owner_node_id.is_some() && st.owner_node_id == st.verifier_node_id {
            st.verifier_node_id = None;
        }
        if let Some(raw_caps) = req.required_caps {
            st.required_caps = Self::normalize_required_caps(raw_caps);
        }
        if let Some(raw_locks) = req.resource_locks {
            st.resource_locks = Self::normalize_required_caps(raw_locks);
        }
        if let Some(effort) = req.reasoning_effort {
            st.reasoning_effort = (effort != ReasoningEffort::Auto).then_some(effort);
        }
        if let Some(raw_deps) = req.depends_on {
            if !Self::is_admin_actor(actor_id) {
                return Err(ErrCode::PermissionDenied);
            }
            let cleaned: Vec<String> = raw_deps
                .into_iter()
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty())
                .collect();
            if cleaned.iter().any(|d| d == &st.subtask_id) {
                return Err(ErrCode::InvalidPayload);
            }
            st.depends_on = cleaned;
        }
        if let Some(summary) = req.result_summary {
            let trimmed = summary.trim();
            if !trimmed.is_empty() {
                st.result_summary = Some(trimmed.to_string());
            }
        }
        if let Some(forced) = req.force_status {
            if !Self::is_admin_actor(actor_id) {
                return Err(ErrCode::PermissionDenied);
            }
            st.status = forced;
            st.active_turn_id = None;
            if forced != SubtaskStatus::Waiting {
                st.wait_until_ts = None;
                st.wait_hold_locks = false;
            }
            if forced == SubtaskStatus::Ready {
                st.retries = 0;
            }
            if !matches!(forced, SubtaskStatus::Done | SubtaskStatus::Failed)
                && goal.status != GoalStatus::Active
            {
                goal.status = GoalStatus::Active;
                goal.updated_at = now_ts;
                let mut store = self.lock_memory()?;
                store.upsert_goal(&goal)?;
            }
        }
        if req.reset_to_ready {
            st.status = SubtaskStatus::Ready;
            st.active_turn_id = None;
            st.wait_until_ts = None;
            st.wait_hold_locks = false;
            st.retries = 0;
            if goal.status != GoalStatus::Active {
                goal.status = GoalStatus::Active;
                goal.updated_at = now_ts;
                let mut store = self.lock_memory()?;
                store.upsert_goal(&goal)?;
            }
        }
        st.updated_at = now_ts;
        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }

        if req.progress_pct.is_some() || req.stage_note.is_some() {
            let _ = self.report_subtask_progress(
                actor_id,
                subtask_id,
                req.progress_pct.unwrap_or(0),
                req.stage_note.unwrap_or_default(),
                now_ts,
            );
        }

        let sweep = self.sweep_goal_boards(now_ts)?;
        let latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        Ok((latest, sweep))
    }

    /// Admin kill-switch to cancel stuck `Busy` turns on `node_id`, restore the node to `Idle (2)`,
    /// release any bound Goal subtasks (optionally resetting `Running` subtasks to `Ready`), and
    /// immediately sweep Goal boards.
    pub fn cancel_active_turns(
        &self,
        node_id: &str,
        reason: Option<&str>,
        reset_subtask: bool,
        now_ts: i64,
    ) -> Result<(Vec<String>, Vec<DispatchInstruction>), ErrCode> {
        let (cancelled, broadcast) = self.nodes.force_cancel_turns(node_id, now_ts)?;
        let cancelled_ids: Vec<String> = cancelled.iter().map(|t| t.turn_id.clone()).collect();
        if let Ok(mut alerted) = self.alerted_stalled_turns.lock() {
            for tid in &cancelled_ids {
                alerted.remove(tid);
            }
        }
        if let Some(sc) = broadcast {
            self.events.publish_node_state(sc);
        }

        let note = reason
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("admin_cancelled_stuck_turn");
        for turn in &cancelled {
            self.settle_cancelled_turn_usage(node_id, turn, note, now_ts);
        }
        let cancelled_set: HashSet<&str> = cancelled_ids.iter().map(String::as_str).collect();
        if !cancelled_set.is_empty()
            && let Ok(subtasks) = self.lock_memory().and_then(|s| s.list_all_subtasks())
        {
            for mut st in subtasks {
                if st
                    .active_turn_id
                    .as_deref()
                    .is_some_and(|tid| cancelled_set.contains(tid))
                {
                    st.active_turn_id = None;
                    st.updated_at = now_ts;
                    st.last_feedback = Some(format!("turn_cancelled({node_id}): {note}"));
                    if reset_subtask && st.status == SubtaskStatus::Running {
                        st.status = SubtaskStatus::Ready;
                    }
                    if let Ok(mut store) = self.lock_memory() {
                        let _ = store.upsert_subtask(&st);
                    }
                }
            }
        }

        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: cancelled.first().map(|t| t.space_id.clone()),
            actor_id: "admin".to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "admin_cancel_turn",
                "node_id": node_id,
                "cancelled_turn_ids": cancelled_ids,
                "reset_subtask": reset_subtask,
                "reason": note,
            }),
            ts: now_ts,
        });

        let dispatches = self
            .sweep_goal_boards(now_ts)
            .map(|o| o.dispatches)
            .unwrap_or_default();
        Ok((cancelled_ids, dispatches))
    }

    /// Built-in 0-Token turn-stall watchdog: scans `Busy` nodes with active turns whose true
    /// silence (`now_ts - last_activity_ts`) reached `stall_threshold_sec`, emitting at most one
    /// [`StalledTurnAlert`] per stuck `turn_id` and recording a `turn_stall_alert` event.
    pub fn sweep_stalled_turns(
        &self,
        stall_threshold_sec: u64,
        now_ts: i64,
    ) -> Result<Vec<StalledTurnAlert>, ErrCode> {
        if stall_threshold_sec == 0 {
            return Ok(Vec::new());
        }
        let threshold_i64 = i64::try_from(stall_threshold_sec).unwrap_or(i64::MAX);
        let records = self.nodes.list_node_records()?;
        let all_subtasks = self
            .lock_memory()
            .and_then(|s| s.list_all_subtasks())
            .unwrap_or_default();
        let mut alerts = Vec::new();
        for rec in records {
            if rec.meta.lifecycle_state != LifecycleState::Busy || rec.active_turns.is_empty() {
                continue;
            }
            let silent_sec = now_ts.saturating_sub(rec.last_activity_ts);
            if silent_sec < threshold_i64 {
                continue;
            }
            for turn in &rec.active_turns {
                let first_alert = self
                    .alerted_stalled_turns
                    .lock()
                    .map(|mut set| set.insert(turn.turn_id.clone()))
                    .unwrap_or(false);
                if !first_alert {
                    continue;
                }
                let bound = all_subtasks
                    .iter()
                    .find(|s| s.active_turn_id.as_deref() == Some(turn.turn_id.as_str()));
                let alert = StalledTurnAlert {
                    node_id: rec.meta.node_id.clone(),
                    turn_id: turn.turn_id.clone(),
                    space_id: turn.space_id.clone(),
                    silent_sec,
                    subtask_id: bound.map(|s| s.subtask_id.clone()),
                    goal_id: bound.map(|s| s.goal_id.clone()),
                };
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: Some(alert.space_id.clone()),
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "turn_stall_alert",
                        "node_id": alert.node_id,
                        "turn_id": alert.turn_id,
                        "silent_sec": alert.silent_sec,
                        "subtask_id": alert.subtask_id,
                        "goal_id": alert.goal_id,
                    }),
                    ts: now_ts,
                });
                alerts.push(alert);
            }
        }
        Ok(alerts)
    }

    /// Phase 2: 0-Token Declarative World Laws background tick (`world.manifest/default` `world_laws`).
    ///
    /// Evaluates time-based declarative state drift on `world.objects/default` (zero worldview
    /// hardcoding in Rust) and fans out `world_law_alert` stimuli to live `Idle` `Bit 7` peers
    /// when a declared threshold condition (`alert_when`) is crossed.
    pub fn sweep_world_laws(
        &self,
        connected_node_ids: &[String],
        force_all: bool,
        now_ts: i64,
    ) -> Result<(Value, Vec<DispatchInstruction>), ErrCode> {
        if self.is_autonomy_paused() && !force_all {
            return Ok((
                json!({ "ok": true, "paused": true, "applied_laws": [], "alerts_dispatched": 0 }),
                Vec::new(),
            ));
        }
        let Ok(manifest_doc) = self.get_ext_doc(WORLD_MANIFEST_EXT_NS, "default") else {
            return Ok((
                json!({ "ok": true, "applied_laws": [], "alerts_dispatched": 0 }),
                Vec::new(),
            ));
        };
        let Some(laws) = manifest_doc
            .data
            .get("world_laws")
            .and_then(Value::as_array)
        else {
            return Ok((
                json!({ "ok": true, "applied_laws": [], "alerts_dispatched": 0 }),
                Vec::new(),
            ));
        };
        if laws.is_empty() {
            return Ok((
                json!({ "ok": true, "applied_laws": [], "alerts_dispatched": 0 }),
                Vec::new(),
            ));
        }
        let Ok(objects_doc) = self.get_ext_doc(WORLD_OBJECTS_EXT_NS, "default") else {
            return Ok((
                json!({ "ok": true, "applied_laws": [], "alerts_dispatched": 0 }),
                Vec::new(),
            ));
        };
        let mut objects_data = objects_doc.data;
        let Some(objects) = objects_data
            .get_mut("objects")
            .and_then(Value::as_array_mut)
        else {
            return Ok((
                json!({ "ok": true, "applied_laws": [], "alerts_dispatched": 0 }),
                Vec::new(),
            ));
        };

        let mut applied_laws: Vec<Value> = Vec::new();
        let mut pending_alerts: Vec<(Option<String>, Value)> = Vec::new();

        for law in laws {
            let Some(law_id) = law.get("id").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            let Some(target_obj_id) = law
                .get("target_object_id")
                .and_then(Value::as_str)
                .map(str::trim)
            else {
                continue;
            };
            let interval_sec = law
                .get("interval_sec")
                .and_then(Value::as_i64)
                .unwrap_or(600)
                .max(10);

            if !force_all
                && let Ok(guard) = self.world_law_last_run.lock()
                && let Some(&last_ts) = guard.get(law_id)
                && now_ts.saturating_sub(last_ts) < interval_sec
            {
                continue;
            }

            let Some(obj) = objects
                .iter_mut()
                .find(|o| o.get("id").and_then(Value::as_str) == Some(target_obj_id))
            else {
                continue;
            };
            let obj_label = obj
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(target_obj_id)
                .to_string();
            let obj_zone = obj
                .get("zone_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let min_v = law.get("state_min").and_then(Value::as_f64).unwrap_or(0.0);
            let max_v = law
                .get("state_max")
                .and_then(Value::as_f64)
                .unwrap_or(1000.0);
            let mut changed = false;

            if let Some(obj_map) = obj.as_object_mut() {
                let state_val = obj_map
                    .entry("state".to_string())
                    .or_insert_with(|| json!({}));
                if let Some(state_map) = state_val.as_object_mut() {
                    if let Some(deltas) = law.get("state_deltas").and_then(Value::as_object) {
                        for (field, dv) in deltas {
                            if let Some(delta) = dv.as_f64() {
                                let cur =
                                    state_map.get(field).and_then(Value::as_f64).unwrap_or(0.0);
                                let next_v = (cur + delta).clamp(min_v, max_v);
                                let rounded = (next_v * 100.0).round() / 100.0;
                                if (rounded - cur).abs() > 1e-6 {
                                    changed = true;
                                }
                                state_map.insert(field.clone(), json!(rounded));
                            }
                        }
                    }

                    // Evaluate optional threshold alert_when { field, op, threshold }.
                    if let Some(alert) = law.get("alert_when").and_then(Value::as_object)
                        && let Some(field) = alert.get("field").and_then(Value::as_str)
                        && let Some(op) = alert.get("op").and_then(Value::as_str)
                        && let Some(threshold) = alert.get("threshold").and_then(Value::as_f64)
                        && let Some(cur_val) = state_map.get(field).and_then(Value::as_f64)
                    {
                        let triggered = match op {
                            "lt" => cur_val < threshold,
                            "lte" => cur_val <= threshold,
                            "gt" => cur_val > threshold,
                            "gte" => cur_val >= threshold,
                            _ => false,
                        };
                        if triggered {
                            let alert_msg = law
                                .get("alert_message")
                                .and_then(Value::as_str)
                                .unwrap_or("world_law_threshold_reached");
                            pending_alerts.push((
                                obj_zone.clone(),
                                json!({
                                    "event": "world_law_alert",
                                    "law_id": law_id,
                                    "object_id": target_obj_id,
                                    "object_label": obj_label,
                                    "field": field,
                                    "value": cur_val,
                                    "threshold": threshold,
                                    "message": alert_msg,
                                    "state": Value::Object(state_map.clone()),
                                }),
                            ));
                        }
                    }
                }
                obj_map.insert("updated_at".to_string(), json!(now_ts));
            }

            if let Ok(mut guard) = self.world_law_last_run.lock() {
                guard.insert(law_id.to_string(), now_ts);
            }
            applied_laws.push(json!({
                "law_id": law_id,
                "object_id": target_obj_id,
                "changed": changed,
                "state": obj.get("state").cloned().unwrap_or(Value::Null),
            }));
        }

        if !applied_laws.is_empty() {
            let _ = self.put_ext_doc(WORLD_OBJECTS_EXT_NS, "default", objects_data, now_ts)?;
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: None,
                actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": "world_law",
                    "applied_laws": applied_laws,
                }),
                ts: now_ts,
            });
        }

        let mut dispatches = Vec::new();
        if !self.is_autonomy_paused() {
            for (zone_id, facts) in pending_alerts {
                let d = self.emit_world_object_changed_event(
                    WORLD_RULE_ACTOR_ID,
                    zone_id.as_deref(),
                    facts,
                    300,
                    connected_node_ids,
                    now_ts,
                );
                dispatches.extend(d);
            }
        }

        Ok((
            json!({
                "ok": true,
                "applied_laws": applied_laws,
                "alerts_dispatched": dispatches.len(),
            }),
            dispatches,
        ))
    }

    /// Headless, engine-driven World Perception fan-out: delivers an objective world event
    /// (`peer_online`, `shared_knowledge_added`, `goal_completed`, etc.) to currently connected
    /// & `Idle` peers that opted into `FeatureFlags::WORLD_PERCEPTION` (Bit 7), honoring
    /// global `autonomy_paused`, daily token budgets, and per-`(target, source, stimulus_kind)` cooldowns.
    #[allow(clippy::too_many_arguments)]
    pub fn emit_peer_world_event(
        &self,
        source_node_id: &str,
        stimulus_kind: khora_proto::StimulusKind,
        space_id: Option<&str>,
        facts: Value,
        cooldown_sec: u64,
        connected_node_ids: &[String],
        now_ts: i64,
    ) -> Vec<DispatchInstruction> {
        if self.is_autonomy_paused() || !self.is_sensory_llm_dispatch_enabled() {
            return Vec::new();
        }
        let mut dispatches = Vec::new();
        for peer_id in connected_node_ids {
            if peer_id == source_node_id {
                continue;
            }
            if self.is_autonomous_budget_exhausted(peer_id, now_ts) {
                continue;
            }
            let Ok(Some(rec)) = self.nodes.get_node(peer_id) else {
                continue;
            };
            if rec.meta.lifecycle_state != LifecycleState::Idle
                || !rec.schedulable
                || !rec.active_turns.is_empty()
                || !rec
                    .meta
                    .feature_flags
                    .contains(FeatureFlags::WORLD_PERCEPTION)
            {
                continue;
            }
            if let Some(sid) = space_id
                && let Ok(Some(space)) = self.spaces.get_space(sid)
                && space.space_type != SpaceType::GlobalPublic
                && !space.member_ids.iter().any(|m| m == peer_id)
            {
                continue;
            }
            let effective_cooldown = cooldown_sec.max(MIN_LIGHT_SENSORY_COOLDOWN_SEC);
            let req = WorldStimulusRequest {
                target_node_id: peer_id.clone(),
                stimulus_kind,
                source_node_id: Some(source_node_id.to_string()),
                space_id: space_id.map(str::to_string),
                room_id: None,
                facts: facts.clone(),
                cooldown_sec: Some(effective_cooldown),
            };
            if let Ok((_, Some(inst))) =
                self.ingest_world_stimulus_with_dispatch(&req, true, now_ts)
            {
                dispatches.push(inst);
            }
        }
        dispatches
    }

    /// Pillar 2: Same-zone `PeerActionNearby (2)` perception — notifies connected & `Idle` peers
    /// occupying the exact same logical `zone_id` in `world.placement/default` (honoring Bit 7,
    /// `autonomy_paused`, daily token budget, and cooldown).
    pub fn emit_same_zone_peer_event(
        &self,
        source_node_id: &str,
        zone_id: &str,
        facts: Value,
        cooldown_sec: u64,
        connected_node_ids: &[String],
        now_ts: i64,
    ) -> Vec<DispatchInstruction> {
        if self.is_autonomy_paused()
            || !self.is_sensory_llm_dispatch_enabled()
            || zone_id.trim().is_empty()
        {
            return Vec::new();
        }
        let Ok(placement) = self.get_ext_doc(WORLD_PLACEMENT_EXT_NS, "default") else {
            return Vec::new();
        };
        let Some(zmap) = placement
            .data
            .get("zone_by_node")
            .and_then(Value::as_object)
        else {
            return Vec::new();
        };
        let same_zone_peers: Vec<String> = connected_node_ids
            .iter()
            .filter(|pid| {
                pid.as_str() != source_node_id
                    && zmap.get(pid.as_str()).and_then(Value::as_str) == Some(zone_id)
            })
            .cloned()
            .collect();
        if same_zone_peers.is_empty() {
            return Vec::new();
        }
        let mut dispatches = Vec::new();
        for peer_id in &same_zone_peers {
            if self.is_autonomous_budget_exhausted(peer_id, now_ts) {
                continue;
            }
            let Ok(Some(rec)) = self.nodes.get_node(peer_id) else {
                continue;
            };
            if rec.meta.lifecycle_state != LifecycleState::Idle
                || !rec.schedulable
                || !rec.active_turns.is_empty()
                || !rec
                    .meta
                    .feature_flags
                    .contains(FeatureFlags::WORLD_PERCEPTION)
            {
                continue;
            }
            let effective_cooldown = cooldown_sec.max(MIN_LIGHT_SENSORY_COOLDOWN_SEC);
            let req = WorldStimulusRequest {
                target_node_id: peer_id.clone(),
                stimulus_kind: khora_proto::StimulusKind::PeerActionNearby,
                source_node_id: Some(source_node_id.to_string()),
                space_id: None,
                room_id: Some(zone_id.to_string()),
                facts: facts.clone(),
                cooldown_sec: Some(effective_cooldown),
            };
            if let Ok((_, Some(inst))) =
                self.ingest_world_stimulus_with_dispatch(&req, true, now_ts)
            {
                dispatches.push(inst);
            }
        }
        dispatches
    }

    /// Environment-mediated perception fan-out: delivers a `world_object_changed` stimulus
    /// (`StimulusKind::PeerActionNearby`) to live `Idle` `WORLD_PERCEPTION` peers occupying
    /// `zone_id` (or all live idle `WORLD_PERCEPTION` peers when the object is global / unzoned).
    pub fn emit_world_object_changed_event(
        &self,
        source_node_id: &str,
        zone_id: Option<&str>,
        facts: Value,
        cooldown_sec: u64,
        connected_node_ids: &[String],
        now_ts: i64,
    ) -> Vec<DispatchInstruction> {
        if let Some(zid) = zone_id.map(str::trim).filter(|s| !s.is_empty()) {
            return self.emit_same_zone_peer_event(
                source_node_id,
                zid,
                facts,
                cooldown_sec,
                connected_node_ids,
                now_ts,
            );
        }
        self.emit_peer_world_event(
            source_node_id,
            khora_proto::StimulusKind::PeerActionNearby,
            None,
            facts,
            cooldown_sec,
            connected_node_ids,
            now_ts,
        )
    }

    /// Dispatches a strictly neutral, brain-driven `self_reflection` turn (`from_id = "world_rule"`)
    /// to a live `Idle` node so the agent's own LLM distills lessons (`khora_mem_write`), refines
    /// colleague impressions (`khora_update_relation`), and optionally evolves its own identity
    /// (`khora_evolve_self`) instead of mechanical string concatenation.
    pub fn trigger_self_reflection(
        &self,
        node_id: &str,
        trigger_reason: &str,
        space_id: Option<&str>,
        context: Option<Value>,
        allow_dispatch: bool,
        now_ts: i64,
    ) -> Result<(bool, Option<DispatchInstruction>), ErrCode> {
        let is_manual = trigger_reason == "manual_reflection";
        if !is_manual
            && (self.is_autonomy_paused() || self.is_autonomous_budget_exhausted(node_id, now_ts))
        {
            return Ok((false, None));
        }
        if !is_manual && let Ok(mut guard) = self.reflection_cooldowns.lock() {
            if let Some(&last_ts) = guard.get(node_id)
                && now_ts.saturating_sub(last_ts) < 180
            {
                return Ok((false, None));
            }
            guard.insert(node_id.to_string(), now_ts);
        }
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let can_evolve = record
            .meta
            .feature_flags
            .intersects(FeatureFlags::PERSONA_EVOLUTION | FeatureFlags::SLEEP_CONSOLIDATION);
        if !can_evolve {
            return Err(ErrCode::PermissionDenied);
        }

        let resolved_space_id = self.resolve_stimulus_space_id(node_id, space_id)?;
        let Some(sid) = resolved_space_id else {
            return Ok((false, None));
        };
        if !allow_dispatch
            || !record.schedulable
            || record.meta.lifecycle_state != LifecycleState::Idle
            || !record.active_turns.is_empty()
        {
            return Ok((false, None));
        }

        let hot_cards: Vec<Value> = {
            let store = self.lock_memory()?;
            store
                .list_cards_admin(Some(MemScope::Private), Some(node_id), false)?
                .into_iter()
                .filter(|c| c.mem_tier == MemTier::Hot)
                .take(8)
                .map(|c| {
                    json!({
                        "card_id": c.card_id,
                        "summary": c.summary,
                        "entity_ids": c.entity_ids,
                        "importance": c.importance,
                    })
                })
                .collect()
        };
        let relations: Vec<Value> = self
            .list_relations(node_id)?
            .into_iter()
            .map(|r| {
                json!({
                    "target_node_id": r.target_node_id,
                    "affinity": r.affinity,
                    "note": r.note,
                })
            })
            .collect();

        let skills_needing_review: Vec<Value> = self
            .list_ext_docs(WORLD_SKILLS_EXT_NS)
            .unwrap_or_default()
            .into_iter()
            .filter(|doc| {
                doc.data.get("status").and_then(Value::as_str) == Some("needs_review")
                    && (doc.data.get("author_node_id").and_then(Value::as_str) == Some(node_id)
                        || doc.data.get("scope").and_then(Value::as_str) != Some("private"))
            })
            .take(5)
            .map(|doc| {
                json!({
                    "skill_id": doc.key,
                    "title": doc.data.get("title").cloned().unwrap_or(Value::Null),
                    "win_rate": doc.data.get("win_rate").cloned().unwrap_or(Value::Null),
                    "failure_count": doc.data.get("failure_count").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();

        let reflection_payload = json!({
            "world_rule": "self_reflection",
            "trigger_reason": trigger_reason,
            "current_essence": record.meta.core_payload.essence,
            "current_capability_note": record.meta.capability_note,
            "hot_private_cards": hot_cards,
            "current_relations": relations,
            "skills_needing_review": skills_needing_review,
            "context": context,
            "available_tools": [
                "khora_mem_write",
                "khora_skill_publish",
                "khora_update_relation",
                "khora_evolve_self",
                "khora_inner_thought"
            ],
        })
        .to_string();

        let dispatch = self
            .submit_client_input(
                WORLD_RULE_ACTOR_ID,
                ClientInputPayload {
                    space_id: sid,
                    target_node_id: Some(node_id.to_string()),
                    input_type: 2,
                    content: reflection_payload,
                },
                now_ts,
            )
            .ok()
            .map(|mut inst| {
                if inst.payload.turn_token_budget == 0
                    || inst.payload.turn_token_budget > DEFAULT_PULSE_TOKEN_BUDGET * 2
                {
                    inst.payload.turn_token_budget = DEFAULT_PULSE_TOKEN_BUDGET * 2;
                }
                inst
            });

        Ok((dispatch.is_some(), dispatch))
    }

    fn resolve_stimulus_space_id(
        &self,
        target_node_id: &str,
        requested_space_id: Option<&str>,
    ) -> Result<Option<String>, ErrCode> {
        if let Some(sid) = requested_space_id
            && let Some(space) = self.spaces.get_space(sid)?
        {
            let is_member = space.space_type == SpaceType::GlobalPublic
                || space.member_ids.iter().any(|m| m == target_node_id);
            if is_member {
                return Ok(Some(space.space_id));
            }
        }

        let spaces = self.spaces.list_spaces()?;
        if let Some(member_space) = spaces
            .iter()
            .find(|s| s.member_ids.iter().any(|m| m == target_node_id))
        {
            return Ok(Some(member_space.space_id.clone()));
        }
        if let Some(global) = spaces.iter().find(|s| s.space_id == "sp_global") {
            return Ok(Some(global.space_id.clone()));
        }
        Ok(spaces
            .iter()
            .find(|s| s.space_type == SpaceType::GlobalPublic)
            .map(|s| s.space_id.clone()))
    }

    /// Returns the persisted memory consolidation & passive recall policy (or sensible defaults).
    #[must_use]
    pub fn get_memory_policy(&self) -> MemoryConsolidationPolicy {
        self.get_ext_doc(WORLD_MEMORY_POLICY_EXT_NS, "default")
            .ok()
            .and_then(|doc| serde_json::from_value::<MemoryConsolidationPolicy>(doc.data).ok())
            .unwrap_or_default()
    }

    /// Persists an updated [`MemoryConsolidationPolicy`] to `world.memory_policy/default`.
    /// Preserves an existing stored `model_api_key` if the caller submits `None` or `"***"`.
    pub fn set_memory_policy(
        &self,
        mut policy: MemoryConsolidationPolicy,
        now_ts: i64,
    ) -> Result<MemoryConsolidationPolicy, ErrCode> {
        let prev = self.get_memory_policy();
        policy.designated_node_id = policy
            .designated_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        policy.candidate_node_ids = policy
            .candidate_node_ids
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        policy.model_base_url = policy
            .model_base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        policy.model_name = policy
            .model_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        match policy.model_api_key.as_deref().map(str::trim) {
            None | Some("***") => {
                policy.model_api_key = prev.model_api_key;
            }
            Some("") => {
                policy.model_api_key = None;
            }
            Some(k) => {
                policy.model_api_key = Some(k.to_string());
            }
        }
        policy.passive_recall_max_tokens = policy.passive_recall_max_tokens.min(2048);
        policy.passive_recall_max_cards = policy.passive_recall_max_cards.min(12);

        let val = serde_json::to_value(&policy).map_err(|_| ErrCode::InvalidPayload)?;
        let _ = self.put_ext_doc(WORLD_MEMORY_POLICY_EXT_NS, "default", val, now_ts)?;
        Ok(policy)
    }

    fn build_policy_model_consolidator(
        &self,
        policy: &MemoryConsolidationPolicy,
    ) -> Option<OpenAiCompatConsolidator> {
        let base_url = policy
            .model_base_url
            .clone()
            .or_else(|| std::env::var("KHORA_CONSOLIDATOR_BASE_URL").ok())
            .or_else(|| std::env::var("KHORA_JEV_BASE_URL").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let model = policy
            .model_name
            .clone()
            .or_else(|| std::env::var("KHORA_CONSOLIDATOR_MODEL").ok())
            .or_else(|| std::env::var("KHORA_JEV_MODEL").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())?;
        let api_key = policy
            .model_api_key
            .clone()
            .or_else(|| std::env::var("KHORA_CONSOLIDATOR_API_KEY").ok())
            .or_else(|| std::env::var("KHORA_JEV_API_KEY").ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let mut cfg = ConsolidatorConfig::new(base_url, model, api_key);
        cfg.fallback_to_rule = policy.fallback_to_rule;
        OpenAiCompatConsolidator::new(cfg).ok()
    }

    fn pick_curator_agent(
        &self,
        policy: &MemoryConsolidationPolicy,
        target_node_id: &str,
        busy_curators: &HashSet<String>,
        now_ts: i64,
    ) -> Option<String> {
        let all_nodes = self.nodes.list_nodes().ok()?;
        let is_eligible = |n: &NodeMeta| -> bool {
            if busy_curators.contains(&n.node_id) {
                return false;
            }
            if !matches!(
                n.lifecycle_state,
                LifecycleState::Idle | LifecycleState::Sleeping
            ) {
                return false;
            }
            if self.is_node_draining(&n.node_id)
                || self.is_autonomous_budget_exhausted(&n.node_id, now_ts)
            {
                return false;
            }
            !is_system_service_actor(&n.node_id)
        };

        match policy.strategy {
            ConsolidationStrategy::DesignatedAgent => {
                let designated = policy.designated_node_id.as_deref()?;
                all_nodes
                    .iter()
                    .find(|n| n.node_id == designated && is_eligible(n))
                    .map(|n| n.node_id.clone())
            }
            ConsolidationStrategy::SelfAgent => all_nodes
                .iter()
                .find(|n| n.node_id == target_node_id && is_eligible(n))
                .map(|n| n.node_id.clone()),
            ConsolidationStrategy::IdleAgent => {
                let mut candidates: Vec<&NodeMeta> = all_nodes
                    .iter()
                    .filter(|n| {
                        is_eligible(n)
                            && (policy.candidate_node_ids.is_empty()
                                || policy.candidate_node_ids.iter().any(|c| c == &n.node_id))
                    })
                    .collect();
                candidates.sort_by(|a, b| {
                    let cost_a = self
                        .get_node_pricing(&a.node_id)
                        .map(|p| p.base_in_micros_per_1m)
                        .unwrap_or(u64::MAX);
                    let cost_b = self
                        .get_node_pricing(&b.node_id)
                        .map(|p| p.base_in_micros_per_1m)
                        .unwrap_or(u64::MAX);
                    let idle_rank_a = u8::from(a.lifecycle_state != LifecycleState::Idle);
                    let idle_rank_b = u8::from(b.lifecycle_state != LifecycleState::Idle);
                    cost_a
                        .cmp(&cost_b)
                        .then_with(|| idle_rank_a.cmp(&idle_rank_b))
                        .then_with(|| a.node_id.cmp(&b.node_id))
                });
                candidates.first().map(|n| n.node_id.clone())
            }
            _ => None,
        }
    }

    /// Sweeps unconsolidated sleep event batches for Agent-based consolidation strategies
    /// (`DesignatedAgent`, `IdleAgent`, `SelfAgent`) and dispatches lightweight curation turns
    /// ONLY when an eligible curator agent is currently idle/sleeping.
    pub fn sweep_pending_memory_consolidations(
        &self,
        now_ts: i64,
    ) -> Result<Vec<DispatchInstruction>, ErrCode> {
        let policy = self.get_memory_policy();
        if !matches!(
            policy.strategy,
            ConsolidationStrategy::DesignatedAgent
                | ConsolidationStrategy::IdleAgent
                | ConsolidationStrategy::SelfAgent
        ) {
            return Ok(Vec::new());
        }
        if self.is_autonomy_paused() {
            return Ok(Vec::new());
        }

        let (in_flight_targets, mut busy_curators) = {
            let mut jobs = self
                .pending_consolidation_jobs
                .lock()
                .map_err(|_| ErrCode::InternalError)?;
            jobs.retain(|_, j| now_ts.saturating_sub(j.dispatched_at) < 600);
            let targets: HashSet<String> = jobs.values().map(|j| j.target_node_id.clone()).collect();
            let curators: HashSet<String> =
                jobs.values().map(|j| j.curator_node_id.clone()).collect();
            (targets, curators)
        };

        let all_nodes = self.nodes.list_nodes()?;
        let mut dispatches = Vec::new();

        for node in all_nodes {
            if dispatches.len() >= 2 {
                break;
            }
            if node.lifecycle_state == LifecycleState::Offboarded
                || !node
                    .feature_flags
                    .contains(FeatureFlags::SLEEP_CONSOLIDATION)
                || in_flight_targets.contains(&node.node_id)
                || !matches!(
                    node.lifecycle_state,
                    LifecycleState::Idle | LifecycleState::Sleeping
                )
            {
                continue;
            }

            let (events, max_seq) = {
                let store = self.lock_memory()?;
                let cursor = store.get_consolidation_cursor(&node.node_id)?;
                let batch = store.poll_node_events_after_seq(
                    &node.node_id,
                    cursor,
                    DEFAULT_CONSOLIDATION_BATCH_LIMIT,
                )?;
                if batch.is_empty() {
                    continue;
                }
                let max_seq = batch.last().map_or(cursor, |(seq, _)| *seq);
                let existing_cards = store
                    .list_cards_admin(Some(MemScope::Private), Some(&node.node_id), true)
                    .unwrap_or_default();
                let covered_event_ids: HashSet<String> = existing_cards
                    .into_iter()
                    .flat_map(|c| c.source_event_ids)
                    .collect();
                let events: Vec<EventLogRecord> = batch
                    .into_iter()
                    .map(|(_, ev)| ev)
                    .filter(|ev| !covered_event_ids.contains(&ev.event_id))
                    .collect();
                (events, max_seq)
            };

            let relevant = extract_consolidatable_snippets(&events);
            if relevant.is_empty() {
                if let Ok(mut store) = self.lock_memory() {
                    let _ = store.set_consolidation_cursor(&node.node_id, max_seq);
                }
                continue;
            }
            // Sleep-first consolidation guard:
            // - When `Sleeping (5)` (genuine end-of-session rest): consolidate accumulated events
            //   unless inside the 10-minute retry safety cooldown.
            // - When `Idle (2)` (still actively in a work session): NEVER fire 6-10s after a single
            //   turn; only run fallback batch consolidation once >= 6 substantive events have
            //   accumulated AND at least 1 hour has elapsed since the previous consolidation
            //   (or oldest unconsolidated event when cold after restart, or >= 12 burst events).
            let prev_ts = self
                .last_consolidation_ts
                .lock()
                .ok()
                .and_then(|g| g.get(&node.node_id).copied());
            let should_consolidate = match node.lifecycle_state {
                LifecycleState::Sleeping => prev_ts.is_none_or(|ts| {
                    now_ts.saturating_sub(ts) >= DEFAULT_CONSOLIDATION_SLEEP_COOLDOWN_SEC
                }),
                LifecycleState::Idle => {
                    if relevant.len() < DEFAULT_CONSOLIDATION_IDLE_MIN_EVENTS {
                        false
                    } else if let Some(ts) = prev_ts {
                        now_ts.saturating_sub(ts) >= DEFAULT_CONSOLIDATION_IDLE_INTERVAL_SEC
                    } else {
                        let oldest_age = relevant
                            .iter()
                            .map(|(ev, _)| now_ts.saturating_sub(ev.ts))
                            .max()
                            .unwrap_or(0);
                        oldest_age >= DEFAULT_CONSOLIDATION_IDLE_INTERVAL_SEC
                            || relevant.len() >= DEFAULT_CONSOLIDATION_IDLE_BURST_EVENTS
                    }
                }
                _ => false,
            };
            if !should_consolidate {
                continue;
            }

            let Some(curator_id) =
                self.pick_curator_agent(&policy, &node.node_id, &busy_curators, now_ts)
            else {
                if !policy.defer_when_curator_busy && policy.fallback_to_rule {
                    let _ = self.persist_rule_consolidated_cards(
                        &node.node_id,
                        &events,
                        max_seq,
                        now_ts,
                    );
                }
                continue;
            };

            let existing_summaries: Vec<String> = self
                .lock_memory()
                .ok()
                .and_then(|store| {
                    store
                        .list_cards_admin(Some(MemScope::Private), Some(&node.node_id), false)
                        .ok()
                })
                .map(|mut cards| {
                    cards.sort_by(|a, b| {
                        b.pinned
                            .cmp(&a.pinned)
                            .then_with(|| b.heat_score.total_cmp(&a.heat_score))
                            .then_with(|| b.last_recalled_at.cmp(&a.last_recalled_at))
                    });
                    cards
                        .into_iter()
                        .take(24)
                        .map(|c| c.summary)
                        .collect()
                })
                .unwrap_or_default();
            let prompt =
                build_consolidation_curator_prompt(&node.node_id, &relevant, &existing_summaries, 240);
            let valid_event_ids: Vec<String> =
                relevant.iter().map(|(ev, _)| ev.event_id.clone()).collect();

            if let Ok(dispatch) =
                self.dispatch_internal_consolidation_turn(&curator_id, &prompt, now_ts)
            {
                busy_curators.insert(curator_id.clone());
                if let Ok(mut ts_map) = self.last_consolidation_ts.lock() {
                    ts_map.insert(node.node_id.clone(), now_ts);
                }
                if let Ok(mut jobs) = self.pending_consolidation_jobs.lock() {
                    jobs.insert(
                        dispatch.payload.turn_id.clone(),
                        PendingConsolidationJob {
                            target_node_id: node.node_id.clone(),
                            curator_node_id: curator_id,
                            max_seq,
                            valid_event_ids,
                            dispatched_at: now_ts,
                        },
                    );
                }
                dispatches.push(dispatch);
            }
        }

        Ok(dispatches)
    }

    fn dispatch_internal_consolidation_turn(
        &self,
        curator_node_id: &str,
        prompt: &str,
        now_ts: i64,
    ) -> Result<DispatchInstruction, ErrCode> {
        let curator_rec = self
            .nodes
            .get_node(curator_node_id)?
            .ok_or(ErrCode::NodeNotFound)?;
        if curator_rec.meta.lifecycle_state == LifecycleState::Sleeping {
            let _ = self.wake_sleeping_node(curator_node_id, now_ts);
        }
        let event_id = self.next_event_id();
        let turn_id = format!("t_mem_{event_id}");
        let space_id = "sp_global".to_string();
        let input = TurnInputRef {
            from_id: SYSTEM_MEMORY_CONSOLIDATOR_ACTOR_ID.to_string(),
            content: prompt.to_string(),
        };
        let mut rc = curator_rec.meta.runtime_control.clone().unwrap_or_default();
        rc.reasoning_effort = ReasoningEffort::Low;
        let pending = PendingTurn {
            turn_id: turn_id.clone(),
            event_id: event_id.clone(),
            space_id: space_id.clone(),
            assigned_node_id: curator_node_id.to_string(),
            input: input.clone(),
            turn_token_budget: 2_048,
            created_at: now_ts,
            phase_traces: Vec::new(),
            runtime_control: Some(rc.clone()),
        };
        self.nodes.assign_turn(curator_node_id, pending)?;
        self.execution
            .on_turn_dispatched(curator_node_id, &turn_id, now_ts);
        self.persist_node_by_id(curator_node_id, now_ts)?;
        Ok(DispatchInstruction {
            target_node_id: curator_node_id.to_string(),
            payload: TurnDispatchPayload {
                turn_id,
                event_id,
                space_id,
                gov_policy: GovPolicy::Autonomous,
                meta_version: curator_rec.meta.meta_version,
                stage_hint: Some("memory_consolidation_curator".to_string()),
                ephemeral_hints: Vec::new(),
                relation_hints: Vec::new(),
                recalled_cards: Vec::new(),
                recent_history: Vec::new(),
                input,
                turn_token_budget: 2_048,
                security_policy: None,
                runtime_control: Some(rc),
            },
        })
    }

    fn persist_rule_consolidated_cards(
        &self,
        node_id: &str,
        events: &[EventLogRecord],
        max_seq: i64,
        now_ts: i64,
    ) -> Result<(Vec<String>, bool), ErrCode> {
        let distilled = self.consolidator.consolidate(node_id, events, now_ts)?;
        self.persist_distilled_cards_and_cursor(node_id, distilled, max_seq)
    }

    fn persist_distilled_cards_and_cursor(
        &self,
        node_id: &str,
        distilled: Vec<MemoryCard>,
        max_seq: i64,
    ) -> Result<(Vec<String>, bool), ErrCode> {
        let mut store = self.lock_memory()?;
        let mut created_ids = Vec::with_capacity(distilled.len());
        let mut created_hot = false;
        for mut card in distilled {
            card.mem_scope = MemScope::Private;
            card.owner_id = node_id.to_string();
            let (card_id, was_created) = store.write_or_reinforce_card(card)?;
            if was_created {
                created_hot = true;
            }
            created_ids.push(card_id);
        }
        store.set_consolidation_cursor(node_id, max_seq)?;
        Ok((created_ids, created_hot))
    }

    /// Runs batched sleep consolidation for `node_id` if `FeatureFlags::SLEEP_CONSOLIDATION` (Bit 4)
    /// is enabled, distilling un-consolidated events after the node's persistent cursor into
    /// traceable `Private` `MemoryCard`s and advancing the cursor.
    ///
    /// When `FeatureFlags::PERSONA_EVOLUTION` (Bit 2) is also enabled and new Hot private cards
    /// were produced, runs autonomous world-rule persona growth (`auto_apply = true`) without
    /// blocking sleep consolidation.
    pub fn run_sleep_consolidation(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<Vec<String>, ErrCode> {
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if !record
            .meta
            .feature_flags
            .contains(FeatureFlags::SLEEP_CONSOLIDATION)
        {
            return Ok(Vec::new());
        }

        let (events, max_seq) = {
            let store = self.lock_memory()?;
            let cursor = store.get_consolidation_cursor(node_id)?;
            let batch = store.poll_node_events_after_seq(
                node_id,
                cursor,
                DEFAULT_CONSOLIDATION_BATCH_LIMIT,
            )?;
            if batch.is_empty() {
                return Ok(Vec::new());
            }
            let max_seq = batch.last().map_or(cursor, |(seq, _)| *seq);
            let existing_cards = store
                .list_cards_admin(Some(MemScope::Private), Some(node_id), true)
                .unwrap_or_default();
            let covered_event_ids: std::collections::HashSet<String> = existing_cards
                .into_iter()
                .flat_map(|c| c.source_event_ids)
                .collect();
            let events: Vec<EventLogRecord> = batch
                .into_iter()
                .map(|(_, ev)| ev)
                .filter(|ev| !covered_event_ids.contains(&ev.event_id))
                .collect();
            (events, max_seq)
        };

        let relevant = extract_consolidatable_snippets(&events);
        if relevant.is_empty() {
            let mut store = self.lock_memory()?;
            store.set_consolidation_cursor(node_id, max_seq)?;
            return Ok(Vec::new());
        }

        let policy = self.get_memory_policy();
        let (created_ids, created_hot) = match policy.strategy {
            ConsolidationStrategy::RuleOnly => {
                self.persist_rule_consolidated_cards(node_id, &events, max_seq, now_ts)?
            }
            ConsolidationStrategy::ModelEndpoint => {
                if let Some(model_consolidator) = self.build_policy_model_consolidator(&policy) {
                    let distilled = model_consolidator.consolidate(node_id, &events, now_ts)?;
                    self.persist_distilled_cards_and_cursor(node_id, distilled, max_seq)?
                } else if policy.fallback_to_rule {
                    self.persist_rule_consolidated_cards(node_id, &events, max_seq, now_ts)?
                } else {
                    return Ok(Vec::new());
                }
            }
            ConsolidationStrategy::DesignatedAgent
            | ConsolidationStrategy::IdleAgent
            | ConsolidationStrategy::SelfAgent => {
                return Ok(Vec::new());
            }
        };

        if created_hot
            && record
                .meta
                .feature_flags
                .contains(FeatureFlags::PERSONA_EVOLUTION)
            && !record
                .meta
                .feature_flags
                .contains(FeatureFlags::WORLD_PERCEPTION)
        {
            let _ = self.evolve_persona_from_memory(node_id, true, now_ts);
        }

        Ok(created_ids)
    }

    /// Upserts a peer relation impression (`source_node_id -> target_node_id`).
    pub fn upsert_relation(
        &self,
        source_node_id: &str,
        target_node_id: &str,
        body: RelationUpsertBody,
        now_ts: i64,
    ) -> Result<RelationImpression, ErrCode> {
        let record = self
            .nodes
            .get_node(source_node_id)?
            .ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if target_node_id.trim().is_empty() || !body.affinity.is_finite() {
            return Err(ErrCode::InvalidPayload);
        }
        let rel = RelationImpression {
            source_node_id: source_node_id.to_string(),
            target_node_id: target_node_id.to_string(),
            affinity: body.affinity,
            note: body.note,
            updated_at: now_ts,
        };
        let mut store = self.lock_memory()?;
        store.upsert_relation(&rel)?;
        Ok(rel)
    }

    /// Lists all peer relation impressions authored by `source_node_id`.
    pub fn list_relations(&self, source_node_id: &str) -> Result<Vec<RelationImpression>, ErrCode> {
        let record = self
            .nodes
            .get_node(source_node_id)?
            .ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let store = self.lock_memory()?;
        store.list_relations(source_node_id)
    }

    /// Updates a numeric metric on `node_id`, persists node state, and broadcasts `op=405`.
    pub fn update_node_metric(
        &self,
        node_id: &str,
        metric_id: &str,
        value: f32,
    ) -> Result<MetricDeltaPayload, ErrCode> {
        let delta = self.nodes.update_metric(node_id, metric_id, value)?;
        self.persist_node_by_id(node_id, current_unix_ts())?;
        self.events.publish_metric_delta(delta.clone());
        Ok(delta)
    }

    /// World Rule #1 — Autonomous Persona Growth from hot private memories.
    ///
    /// Requires `FeatureFlags::PERSONA_EVOLUTION` (Bit 2), returning `ErrCode::PermissionDenied`
    /// when disabled. Always captures `previous_essence = Some(current_essence)` for 1-click rollback.
    ///
    /// - When `auto_apply == true`: immediately updates `core_payload.essence`, bumps `meta_version`,
    ///   persists `NodeMeta`, inserts an `Accepted (1)` `EvolutionProposal`, logs an audit
    ///   `OpCode::NodeMetaSync` `EventLogRecord`, and returns `Some(MetaSyncPayload)` for `op=105`.
    /// - When `auto_apply == false`: inserts a `Pending (0)` `EvolutionProposal` without mutating
    ///   `core_payload`, returning `None`.
    pub fn evolve_persona_from_memory(
        &self,
        node_id: &str,
        auto_apply: bool,
        now_ts: i64,
    ) -> Result<(EvolutionProposal, Option<MetaSyncPayload>), ErrCode> {
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        if !record
            .meta
            .feature_flags
            .contains(FeatureFlags::PERSONA_EVOLUTION)
        {
            return Err(ErrCode::PermissionDenied);
        }

        let current_essence = record.meta.core_payload.essence.clone();
        let (source_card_ids, proposed_essence) = {
            let store = self.lock_memory()?;
            let hot_private: Vec<MemoryCard> = store
                .list_cards_admin(Some(MemScope::Private), Some(node_id), false)?
                .into_iter()
                .filter(|c| c.mem_tier == MemTier::Hot)
                .take(MAX_EVOLUTION_SOURCE_CARDS)
                .collect();
            let source_card_ids: Vec<String> =
                hot_private.iter().map(|c| c.card_id.clone()).collect();
            let proposed_essence = build_proposed_essence(node_id, &current_essence, &hot_private);
            (source_card_ids, proposed_essence)
        };

        if !auto_apply {
            let mut store = self.lock_memory()?;
            let saved = store.create_proposal(EvolutionProposal {
                proposal_id: String::new(),
                node_id: node_id.to_string(),
                proposed_essence,
                previous_essence: Some(current_essence),
                source_card_ids,
                status_code: ProposalStatus::Pending,
                created_at: now_ts,
            })?;
            return Ok((saved, None));
        }

        let (meta, sync) = self
            .nodes
            .update_core_essence(node_id, proposed_essence.clone())?;
        let saved = {
            let mut store = self.lock_memory()?;
            store.save_node_meta(&meta, now_ts)?;
            store.create_proposal(EvolutionProposal {
                proposal_id: String::new(),
                node_id: node_id.to_string(),
                proposed_essence,
                previous_essence: Some(current_essence),
                source_card_ids,
                status_code: ProposalStatus::Accepted,
                created_at: now_ts,
            })?
        };
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: node_id.to_string(),
            op: OpCode::NodeMetaSync,
            payload: json!({
                "rule": "persona_evolve",
                "proposal_id": saved.proposal_id,
                "meta_version": meta.meta_version,
                "previous_essence": saved.previous_essence,
                "proposed_essence": saved.proposed_essence,
                "source_card_ids": saved.source_card_ids,
            }),
            ts: now_ts,
        })?;
        Ok((saved, Some(sync)))
    }

    /// Generates a `Pending (0)` persona evolution proposal from `node_id`'s top Hot private cards
    /// WITHOUT mutating `core_payload`. Requires `FeatureFlags::PERSONA_EVOLUTION` (Bit 2),
    /// returning `ErrCode::PermissionDenied (2001)` when disabled.
    pub fn propose_persona_evolution(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<EvolutionProposal, ErrCode> {
        let (proposal, _) = self.evolve_persona_from_memory(node_id, false, now_ts)?;
        Ok(proposal)
    }

    /// Lists persona evolution proposals with optional `node_id` and `status_code` filters.
    pub fn list_evolution_proposals(
        &self,
        node_id: Option<&str>,
        status_code: Option<ProposalStatus>,
    ) -> Result<Vec<EvolutionProposal>, ErrCode> {
        let store = self.lock_memory()?;
        store.list_proposals(node_id, status_code)
    }

    /// Synchronizes an agent's persona (`CorePayload`) between a local workspace file and Hub
    /// according to [`SyncMode`] (`HubManaged`, `AgentLocal`, or `Bidirectional` with non-destructive
    /// `EvolutionProposal` conflict capture).
    pub fn sync_node_persona(
        &self,
        node_id: &str,
        req: PersonaSyncReq,
        now_ts: i64,
    ) -> Result<(PersonaSyncRes, Option<MetaSyncPayload>), ErrCode> {
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        let hub_hash = compute_core_payload_hash(&record.meta.core_payload);
        if !req.local_hash.trim().is_empty() && req.local_hash.trim() == hub_hash {
            return Ok((
                PersonaSyncRes {
                    resolution: SyncResolution::NoChange,
                    meta_version: record.meta.meta_version,
                    hub_hash,
                    core_payload: None,
                    conflict_proposal_id: None,
                },
                None,
            ));
        }

        match req.sync_mode {
            SyncMode::HubManaged => Ok((
                PersonaSyncRes {
                    resolution: SyncResolution::PullFromHub,
                    meta_version: record.meta.meta_version,
                    hub_hash,
                    core_payload: Some(record.meta.core_payload),
                    conflict_proposal_id: None,
                },
                None,
            )),
            SyncMode::AgentLocal => {
                let Some(local_cp) = req.core_payload else {
                    return Ok((
                        PersonaSyncRes {
                            resolution: SyncResolution::NoChange,
                            meta_version: record.meta.meta_version,
                            hub_hash,
                            core_payload: None,
                            conflict_proposal_id: None,
                        },
                        None,
                    ));
                };
                let (updated, sync_payload) = self.patch_node_meta(
                    node_id,
                    NodeMetaPatchPayload {
                        core_payload: Some(local_cp),
                        ..NodeMetaPatchPayload::default()
                    },
                )?;
                let new_hash = compute_core_payload_hash(&updated.core_payload);
                Ok((
                    PersonaSyncRes {
                        resolution: SyncResolution::AppliedToHub,
                        meta_version: updated.meta_version,
                        hub_hash: new_hash,
                        core_payload: None,
                        conflict_proposal_id: None,
                    },
                    Some(sync_payload),
                ))
            }
            SyncMode::Bidirectional => {
                let Some(local_cp) = req.core_payload else {
                    return Ok((
                        PersonaSyncRes {
                            resolution: SyncResolution::PullFromHub,
                            meta_version: record.meta.meta_version,
                            hub_hash,
                            core_payload: Some(record.meta.core_payload),
                            conflict_proposal_id: None,
                        },
                        None,
                    ));
                };
                if req.base_meta_version >= record.meta.meta_version {
                    let (updated, sync_payload) = self.patch_node_meta(
                        node_id,
                        NodeMetaPatchPayload {
                            core_payload: Some(local_cp),
                            ..NodeMetaPatchPayload::default()
                        },
                    )?;
                    let new_hash = compute_core_payload_hash(&updated.core_payload);
                    Ok((
                        PersonaSyncRes {
                            resolution: SyncResolution::AppliedToHub,
                            meta_version: updated.meta_version,
                            hub_hash: new_hash,
                            core_payload: None,
                            conflict_proposal_id: None,
                        },
                        Some(sync_payload),
                    ))
                } else {
                    // Concurrent modification on both Hub and local file: never silently overwrite.
                    let created = {
                        let mut store = self.lock_memory()?;
                        store.create_proposal(EvolutionProposal {
                            proposal_id: String::new(),
                            node_id: node_id.to_string(),
                            proposed_essence: local_cp.essence,
                            previous_essence: Some(record.meta.core_payload.essence.clone()),
                            source_card_ids: Vec::new(),
                            status_code: ProposalStatus::Pending,
                            created_at: now_ts,
                        })?
                    };
                    Ok((
                        PersonaSyncRes {
                            resolution: SyncResolution::ConflictProposed,
                            meta_version: record.meta.meta_version,
                            hub_hash,
                            core_payload: Some(record.meta.core_payload),
                            conflict_proposal_id: Some(created.proposal_id),
                        },
                        None,
                    ))
                }
            }
        }
    }

    /// Performs cursor-based bidirectional synchronization for an agent's local-first private
    /// memory (idempotent hash-deduped push + incremental Hub pull) and returns a read-only
    /// snapshot of authorized `SpaceShared` / `GlobalShared` cards for local projection.
    pub fn sync_node_memory(
        &self,
        node_id: &str,
        req: MemorySyncReq,
        now_ts: i64,
    ) -> Result<MemorySyncRes, ErrCode> {
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        // Verify caller membership for every requested shared space before touching SQLite.
        let mut authorized_spaces = Vec::with_capacity(req.space_ids.len());
        for raw_sp in &req.space_ids {
            let sp_id = raw_sp.trim();
            if sp_id.is_empty() {
                continue;
            }
            let space = self
                .spaces
                .get_space(sp_id)?
                .ok_or(ErrCode::MemScopeForbidden)?;
            if space.space_type != SpaceType::GlobalPublic
                && !space.member_ids.iter().any(|m| m == node_id)
            {
                return Err(ErrCode::MemScopeForbidden);
            }
            authorized_spaces.push(sp_id.to_string());
        }

        let mut store = self.lock_memory()?;
        let mut accepted_push_count: u32 = 0;
        let mut deduped_push_count: u32 = 0;
        let mut just_pushed_card_ids: HashSet<String> = HashSet::new();
        let allow_push = req.sync_mode != Some(SyncMode::HubManaged);
        let sanitized_host: Option<String> = req
            .source_host
            .as_deref()
            .map(|raw| {
                raw.trim()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '_' | '-'))
                    .take(48)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty());

        if allow_push {
            for entry in req.push_private {
                let summary = entry.summary.trim();
                if summary.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let hash = if entry.content_hash.trim().is_empty() {
                    compute_stable_hash_hex(summary)
                } else {
                    entry.content_hash.trim().to_string()
                };
                if store.has_private_sync_hash(node_id, &hash)? {
                    deduped_push_count = deduped_push_count.saturating_add(1);
                    continue;
                }
                let created_at = if entry.created_at > 0 {
                    entry.created_at
                } else {
                    now_ts
                };
                let mut entity_ids = entry.entity_ids;
                if !entity_ids.iter().any(|e| e == "local_sync") {
                    entity_ids.push("local_sync".to_string());
                }
                if let Some(ref host) = sanitized_host {
                    let host_tag = format!("host:{host}");
                    if !entity_ids.iter().any(|e| e == &host_tag) {
                        entity_ids.push(host_tag);
                    }
                }
                let card_id = store.write_card(MemoryCard {
                    card_id: String::new(),
                    mem_scope: MemScope::Private,
                    owner_id: node_id.to_string(),
                    mem_tier: MemTier::Hot,
                    pinned: entry.pinned,
                    summary: summary.to_string(),
                    entity_ids,
                    source_event_ids: Vec::new(),
                    importance: entry.importance.clamp(0.0, 1.0),
                    heat_score: 1.0,
                    recall_count: 0,
                    created_at,
                    last_recalled_at: now_ts,
                })?;
                store.record_private_sync_hash(node_id, &hash, &card_id, now_ts)?;
                just_pushed_card_ids.insert(card_id);
                accepted_push_count = accepted_push_count.saturating_add(1);
            }
        }

        let all_new_private = store.list_private_cards_since(node_id, req.private_since_ts)?;
        let next_cursor_ts = all_new_private
            .iter()
            .map(|c| c.created_at)
            .max()
            .unwrap_or(req.private_since_ts)
            .max(req.private_since_ts);

        let mut private_cards = Vec::new();
        for card in all_new_private {
            if just_pushed_card_ids.contains(&card.card_id) {
                continue;
            }
            // Pre-record pulled card hash so re-scanning the local file never echoes it back.
            let pulled_hash = compute_stable_hash_hex(card.summary.trim());
            let _ = store.record_private_sync_hash(node_id, &pulled_hash, &card.card_id, now_ts);
            private_cards.push(card);
        }

        let mut shared_map: HashMap<String, MemoryCard> = HashMap::new();
        for sp_id in &authorized_spaces {
            for card in
                store.list_accessible(node_id, Some(sp_id), &[MemScope::SpaceShared], false)?
            {
                shared_map.entry(card.card_id.clone()).or_insert(card);
            }
        }
        if req.include_global {
            for card in store.list_accessible(node_id, None, &[MemScope::GlobalShared], false)? {
                shared_map.entry(card.card_id.clone()).or_insert(card);
            }
        }
        let mut shared_cards: Vec<MemoryCard> = shared_map.into_values().collect();
        shared_cards.sort_by(|a, b| {
            (a.mem_scope as u8)
                .cmp(&(b.mem_scope as u8))
                .then_with(|| a.owner_id.cmp(&b.owner_id))
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.card_id.cmp(&b.card_id))
        });

        let revoked_hashes = store.list_revoked_private_sync_hashes(node_id)?;
        let prev_total_pushed = store
            .get_ext_doc("khora.memory_sync", node_id)
            .ok()
            .flatten()
            .and_then(|d| d.data.get("total_pushed").and_then(Value::as_u64))
            .unwrap_or(0);
        let sync_mode_label = match req.sync_mode.unwrap_or(SyncMode::Bidirectional) {
            SyncMode::HubManaged => "hub_managed",
            SyncMode::AgentLocal => "agent_local",
            SyncMode::Bidirectional => "bidirectional",
        };
        let _ = store.put_ext_doc(
            "khora.memory_sync",
            node_id,
            &json!({
                "node_id": node_id,
                "last_sync_ts": now_ts,
                "sync_mode": sync_mode_label,
                "source_host": sanitized_host,
                "last_pushed": accepted_push_count,
                "last_deduped": deduped_push_count,
                "last_pulled": private_cards.len(),
                "total_pushed": prev_total_pushed.saturating_add(u64::from(accepted_push_count)),
                "revoked_count": revoked_hashes.len(),
            }),
            now_ts,
        );

        Ok(MemorySyncRes {
            next_cursor_ts,
            accepted_push_count,
            deduped_push_count,
            private_cards,
            shared_cards,
            revoked_hashes,
        })
    }

    /// Resolves a pending persona evolution proposal (`0 = Reject`, `1 = Accept`).
    ///
    /// On Accept (`1`), updates `core_payload.essence`, bumps `meta_version`, marks the proposal
    /// `Accepted (1)`, and returns `Some(MetaSyncPayload)` for `op=105` hot-push.
    /// On Reject (`0`), marks `Rejected (2)` and leaves `core_payload` untouched.
    pub fn resolve_evolution_proposal(
        &self,
        proposal_id: &str,
        decision: u8,
    ) -> Result<(EvolutionProposal, Option<MetaSyncPayload>), ErrCode> {
        if decision > 1 {
            return Err(ErrCode::InvalidPayload);
        }

        let proposal = {
            let store = self.lock_memory()?;
            store
                .get_proposal(proposal_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if proposal.status_code != ProposalStatus::Pending {
            return Err(ErrCode::InvalidPayload);
        }

        if decision == 0 {
            let mut store = self.lock_memory()?;
            let updated = store.update_proposal_status(proposal_id, ProposalStatus::Rejected)?;
            return Ok((updated, None));
        }

        let prev_essence = self
            .nodes
            .get_node(&proposal.node_id)?
            .ok_or(ErrCode::NodeNotFound)?
            .meta
            .core_payload
            .essence;
        let (meta, sync) = self
            .nodes
            .update_core_essence(&proposal.node_id, proposal.proposed_essence)?;
        let now_ts = current_unix_ts();
        let updated = {
            let mut store = self.lock_memory()?;
            store.save_node_meta(&meta, now_ts)?;
            store.update_proposal_status_and_previous(
                proposal_id,
                ProposalStatus::Accepted,
                Some(&prev_essence),
            )?
        };
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: proposal.node_id,
            op: OpCode::NodeMetaSync,
            payload: json!({
                "rule": "persona_accept",
                "proposal_id": updated.proposal_id,
                "meta_version": meta.meta_version,
                "previous_essence": updated.previous_essence,
                "proposed_essence": updated.proposed_essence,
            }),
            ts: now_ts,
        })?;
        Ok((updated, Some(sync)))
    }

    /// World Rule #1 — 1-click rollback of an `Accepted (1)` persona evolution proposal.
    ///
    /// Restores `core_payload.essence` to `proposal.previous_essence`, bumps `meta_version`,
    /// marks the proposal `Rejected (2)`, persists to SQLite, logs `OpCode::NodeMetaSync`,
    /// and returns `(updated, sync_payload)` for instant `op=105` hot-push.
    pub fn rollback_evolution_proposal(
        &self,
        proposal_id: &str,
        now_ts: i64,
    ) -> Result<(EvolutionProposal, MetaSyncPayload), ErrCode> {
        let proposal = {
            let store = self.lock_memory()?;
            store
                .get_proposal(proposal_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        if proposal.status_code != ProposalStatus::Accepted {
            return Err(ErrCode::InvalidPayload);
        }
        let prev_essence = proposal.previous_essence.ok_or(ErrCode::InvalidPayload)?;

        let (meta, sync) = self
            .nodes
            .restore_core_essence(&proposal.node_id, prev_essence.clone())?;
        let updated = {
            let mut store = self.lock_memory()?;
            store.save_node_meta(&meta, now_ts)?;
            store.update_proposal_status(proposal_id, ProposalStatus::Rejected)?
        };
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: proposal.node_id,
            op: OpCode::NodeMetaSync,
            payload: json!({
                "rule": "persona_rollback",
                "proposal_id": updated.proposal_id,
                "meta_version": meta.meta_version,
                "restored_essence": prev_essence,
            }),
            ts: now_ts,
        })?;
        Ok((updated, sync))
    }

    /// Permanently deletes a persona evolution growth record by `proposal_id`.
    pub fn delete_evolution_proposal(&self, proposal_id: &str) -> Result<(), ErrCode> {
        let deleted = {
            let mut store = self.lock_memory()?;
            store.delete_proposal(proposal_id)?
        };
        if !deleted {
            return Err(ErrCode::InvalidPayload);
        }
        Ok(())
    }

    /// Creates a space in `SpaceManager` and persists it to SQLite.
    pub fn create_space(&self, space: Space) -> Result<Space, ErrCode> {
        let created = self.spaces.create_space(space)?;
        self.persist_space(&created, current_unix_ts())?;
        Ok(created)
    }

    /// Lists all spaces sorted deterministically by `space_id`.
    pub fn list_spaces(&self) -> Result<Vec<Space>, ErrCode> {
        self.spaces.list_spaces()
    }

    /// Joins a node into a space, persists membership, and emits `op=402` if membership changed.
    pub fn join_space(&self, space_id: &str, node_id: &str) -> Result<(), ErrCode> {
        if let Some(payload) = self.spaces.join_space(space_id, node_id)? {
            self.persist_space_by_id(space_id, current_unix_ts())?;
            self.events.publish_space_member(payload);
        }
        Ok(())
    }

    /// Removes a node from a space, persists membership, and emits `op=402` if membership changed.
    pub fn leave_space(&self, space_id: &str, node_id: &str) -> Result<(), ErrCode> {
        if let Some(payload) = self.spaces.leave_space(space_id, node_id)? {
            self.persist_space_by_id(space_id, current_unix_ts())?;
            self.events.publish_space_member(payload);
        }
        Ok(())
    }

    /// Handles `op=101` registration, persists node state, resolves effective [`SecurityPolicy`]
    /// (agent self-declaration takes precedence over Hub default), returns `op=102`, and broadcasts `op=401`.
    pub fn handle_node_register(
        &self,
        req: RegisterPayload,
        now_ts: i64,
    ) -> Result<WelcomePayload, ErrCode> {
        let agent_declared_policy = req.security_policy.clone();
        let mut outcome = self
            .nodes
            .register_node(req, now_ts, self.heartbeat_interval_sec)?;
        let effective_policy = if let Some(pol) = agent_declared_policy {
            let (saved, _) =
                self.set_node_security_policy(&outcome.welcome.node_id, pol, now_ts)?;
            saved
        } else {
            self.get_node_security_policy(&outcome.welcome.node_id)?
        };
        outcome.welcome.security_policy = Some(effective_policy);
        self.persist_node_by_id(&outcome.welcome.node_id, now_ts)?;
        if let Some(drain) = self.get_node_drain_state(&outcome.welcome.node_id)
            && drain.draining
        {
            let offline_long_enough = drain.offline_since.is_some_and(|off_ts| {
                now_ts.saturating_sub(off_ts) >= DEFAULT_DRAIN_AUTO_RESUME_OFFLINE_SEC
            });
            // Only auto-resume drain when the node actually went offline for at least
            // `DEFAULT_DRAIN_AUTO_RESUME_OFFLINE_SEC` and came back later (e.g., next shift).
            // Passing `deadline_ts` while still online (or a quick Hub-restart reconnect) MUST NOT
            // clear an operator's active drain state.
            if offline_long_enough {
                let _ = self.delete_ext_doc(WORLD_NODE_DRAIN_EXT_NS, &outcome.welcome.node_id);
                let _ = self
                    .nodes
                    .set_node_schedulable(&outcome.welcome.node_id, true);
            } else {
                let _ = self
                    .nodes
                    .set_node_schedulable(&outcome.welcome.node_id, false);
            }
        }
        if let Some(change) = outcome.state_change {
            self.events.publish_node_state(change);
        }
        Ok(outcome.welcome)
    }

    /// Handles `op=103` heartbeat, broadcasting `op=401` and attempting safe handoff on zero quota.
    pub fn handle_node_heartbeat(
        &self,
        hb: HeartbeatPayload,
        now_ts: i64,
    ) -> Result<StopLossOutcome, ErrCode> {
        self.handle_node_heartbeat_with_telemetry(hb, None, now_ts)
    }

    /// Handles `op=103` heartbeat with optional P0-1 [`ExecutionTelemetry`].
    pub fn handle_node_heartbeat_with_telemetry(
        &self,
        hb: HeartbeatPayload,
        telemetry: Option<&ExecutionTelemetry>,
        now_ts: i64,
    ) -> Result<StopLossOutcome, ErrCode> {
        let node_id = hb.node_id.clone();
        let outcome = self.nodes.record_heartbeat(hb, now_ts)?;
        self.execution.on_heartbeat(&node_id, telemetry, now_ts);
        if telemetry.is_some() {
            let _ = self.put_internal_ext_doc(
                RELIABILITY_EXT_NS,
                RECOVERY_AUDIT_EXT_KEY,
                self.build_recovery_state_ext_doc(now_ts),
                now_ts,
            );
        }
        if let Some(change) = outcome.state_change {
            self.events.publish_node_state(change);
        }
        let handoff_dispatches = self.try_handoff_suspended(&outcome.suspended_turns, now_ts)?;
        Ok(StopLossOutcome {
            suspended_turns: outcome.suspended_turns,
            handoff_dispatches,
        })
    }

    /// Handles `op=104` state change, persists a 0-Token `event_log` record, broadcasts `op=401`,
    /// and safely suspends/hands off turns on `reason_code=201` (`QuotaExhausted`) or non-schedulable states.
    pub fn handle_node_state_change(
        &self,
        change: StateChangePayload,
        now_ts: i64,
    ) -> Result<StopLossOutcome, ErrCode> {
        let outcome = self.nodes.transition_state(change, now_ts)?;
        self.finalize_state_transition(outcome, now_ts)
    }

    /// Transitions a node from its current lifecycle state, persists a 0-Token `event_log` record,
    /// broadcasts `op=401`, and safely suspends/hands off turns (used by MCP `khora_node_state`).
    pub fn transition_node_state_current(
        &self,
        node_id: &str,
        next_state: LifecycleState,
        reason_code: ReasonCode,
        space_id: Option<String>,
        turn_id: Option<String>,
        now_ts: i64,
    ) -> Result<StopLossOutcome, ErrCode> {
        let outcome = self.nodes.transition_state_current(
            node_id,
            next_state,
            reason_code,
            space_id,
            turn_id,
            now_ts,
        )?;
        self.finalize_state_transition(outcome, now_ts)
    }

    fn finalize_state_transition(
        &self,
        outcome: crate::node_registry::TransitionOutcome,
        now_ts: i64,
    ) -> Result<StopLossOutcome, ErrCode> {
        let entered_sleep = outcome.broadcast.next_state == LifecycleState::Sleeping
            && outcome.broadcast.prev_state != LifecycleState::Sleeping;
        let node_id = outcome.broadcast.node_id.clone();

        let payload =
            serde_json::to_value(&outcome.broadcast).map_err(|_| ErrCode::InternalError)?;
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: outcome.broadcast.space_id.clone(),
            actor_id: outcome.broadcast.node_id.clone(),
            op: OpCode::NodeStateChange,
            payload,
            ts: now_ts,
        })?;
        self.events.publish_node_state(outcome.broadcast);
        if entered_sleep {
            self.on_node_entered_sleep(&node_id, now_ts)?;
        }
        let handoff_dispatches = self.try_handoff_suspended(&outcome.suspended_turns, now_ts)?;
        Ok(StopLossOutcome {
            suspended_turns: outcome.suspended_turns,
            handoff_dispatches,
        })
    }

    /// Polls 0-Token `event_log` records for a space after verifying membership (`3003` if denied).
    pub fn poll_space_events(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        space_id: &str,
        after_event_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        self.verify_space_membership(actor_id, actor_role, space_id)?;
        self.poll_events(Some(space_id), after_event_id, limit)
    }

    /// Verifies space membership (`3003` if denied), appends an `event_log` record, and broadcasts `op=403`.
    pub fn post_space_event(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        space_id: &str,
        turn_id: Option<String>,
        content: String,
        now_ts: i64,
    ) -> Result<String, ErrCode> {
        self.verify_space_membership(actor_id, actor_role, space_id)?;
        let event_id = self.next_event_id();
        let stream_payload = TurnStreamPayload {
            turn_id: turn_id.unwrap_or_else(|| event_id.clone()),
            space_id: space_id.to_string(),
            node_id: actor_id.to_string(),
            event_kind: StreamEventKind::Done,
            phase_code: PhaseCode::OutputDelta,
            status_code: Some(0),
            delta: content,
            usage: None,
        };
        let log_payload =
            serde_json::to_value(&stream_payload).map_err(|_| ErrCode::InternalError)?;
        self.append_event_log(&EventLogRecord {
            event_id: event_id.clone(),
            space_id: Some(space_id.to_string()),
            actor_id: actor_id.to_string(),
            op: OpCode::TurnStreamBroadcast,
            payload: log_payload,
            ts: now_ts,
        })?;
        self.events.publish_turn_stream(stream_payload);
        Ok(event_id)
    }

    /// Posts a space event with optional cross-node, restart-safe `idempotency_key` deduplication.
    ///
    /// Both MCP `khora_space_post` and world tool `khora.space_post` share this single path so
    /// duplicate retries (same node, cross-node, concurrent, or post-restart) emit strictly ONE
    /// space event and return the committed `event_id`. The `event_log` insert and the committed
    /// side-effect ledger update execute inside ONE atomic SQLite transaction, and `op=403` is
    /// broadcast only after the transaction commits.
    #[allow(clippy::too_many_arguments)]
    pub fn post_space_event_idempotent(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        space_id: &str,
        turn_id: Option<String>,
        content: String,
        idempotency_key: Option<&str>,
        now_ts: i64,
    ) -> Result<(String, bool, u32), ErrCode> {
        // Validate authorization & cross-space boundary BEFORE touching side-effect ledger.
        self.verify_space_membership(actor_id, actor_role, space_id)?;

        let Some(idem_key) = idempotency_key.map(str::trim).filter(|s| !s.is_empty()) else {
            let eid =
                self.post_space_event(actor_id, actor_role, space_id, turn_id, content, now_ts)?;
            return Ok((eid, false, 1));
        };

        let _guard = self
            .idempotent_post_lock
            .lock()
            .map_err(|_| ErrCode::InternalError)?;

        let reserve = self.reserve_side_effect(
            &SideEffectReserveRequest {
                idempotency_key: idem_key.to_string(),
                operation: "space_post".to_string(),
                node_id: actor_id.to_string(),
                turn_id: turn_id.clone(),
                space_id: Some(space_id.to_string()),
                payload: json!({
                    "space_id": space_id,
                    "content": content,
                }),
                safety: RetrySafety::Idempotent,
            },
            now_ts,
        )?;
        match reserve {
            SideEffectReserveOutcome::ReplayedCommitted { record } => Ok((
                record.external_ref.unwrap_or_default(),
                true,
                record.business_executions,
            )),
            SideEffectReserveOutcome::FrozenPendingHumanVerification { .. } => {
                Err(ErrCode::ApprovalPending)
            }
            SideEffectReserveOutcome::InFlightConflict { .. } => Err(ErrCode::NodeUnavailable),
            SideEffectReserveOutcome::ProceedExecute { .. } => {
                let event_id = self.next_event_id();
                let stream_payload = TurnStreamPayload {
                    turn_id: turn_id.unwrap_or_else(|| event_id.clone()),
                    space_id: space_id.to_string(),
                    node_id: actor_id.to_string(),
                    event_kind: StreamEventKind::Done,
                    phase_code: PhaseCode::OutputDelta,
                    status_code: Some(0),
                    delta: content,
                    usage: None,
                };
                let log_payload =
                    serde_json::to_value(&stream_payload).map_err(|_| ErrCode::InternalError)?;
                let event_record = EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: Some(space_id.to_string()),
                    actor_id: actor_id.to_string(),
                    op: OpCode::TurnStreamBroadcast,
                    payload: log_payload,
                    ts: now_ts,
                };

                let prev_effects = self.reliability.snapshot_side_effects();
                let (committed, snapshot) = self.reliability.commit_side_effect(
                    idem_key,
                    Some(event_id.clone()),
                    json!({ "event_id": event_id, "space_id": space_id }),
                    now_ts,
                )?;
                if let Err(err) =
                    self.append_event_and_persist_side_effects(&event_record, &snapshot, now_ts)
                {
                    self.reliability.restore_side_effects(prev_effects);
                    // Atomic SQLite transaction rolled back BOTH `event_log` and `ext_documents`,
                    // so zero business events were persisted; clear the aborted InFlight entry.
                    let _ = self.mark_side_effect_unknown(
                        idem_key,
                        "space_post_atomic_commit_aborted",
                        now_ts,
                    );
                    return Err(err);
                }
                self.events.publish_turn_stream(stream_payload);
                Ok((event_id, false, committed.business_executions))
            }
        }
    }

    fn verify_space_membership(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        space_id: &str,
    ) -> Result<(), ErrCode> {
        if actor_role == TokenRole::Admin {
            let exists = self.spaces.get_space(space_id)?.is_some();
            if !exists {
                return Err(ErrCode::SpaceNotFoundOrNotMember);
            }
            return Ok(());
        }
        if actor_role == TokenRole::Node
            && !self.security_boundary.is_space_allowed(actor_id, space_id)
        {
            self.record_security_audit(
                actor_id,
                AuditActorRoleCode::Node,
                &format!("space:{space_id}"),
                "space_access",
                SecurityDecisionCode::CrossSpaceDeny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::SpaceNotFoundOrNotMember),
                json!({ "space_id": space_id }),
                current_unix_ts(),
            );
            return Err(ErrCode::SpaceNotFoundOrNotMember);
        }
        let allowed = self.spaces.is_member_or_public(space_id, actor_id)?;
        if !allowed {
            self.record_security_audit(
                actor_id,
                role_audit_code(actor_role),
                &format!("space:{space_id}"),
                "space_access",
                SecurityDecisionCode::CrossSpaceDeny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::SpaceNotFoundOrNotMember),
                json!({ "space_id": space_id }),
                current_unix_ts(),
            );
            return Err(ErrCode::SpaceNotFoundOrNotMember);
        }
        Ok(())
    }

    /// Handles node transport disconnect, transitioning to `Offline` and broadcasting `op=401`.
    pub fn handle_node_disconnect(
        &self,
        node_id: &str,
        reason_code: ReasonCode,
        now_ts: i64,
    ) -> Result<StopLossOutcome, ErrCode> {
        let Some(outcome) = self.nodes.disconnect_node(node_id, reason_code, now_ts)? else {
            return Ok(StopLossOutcome {
                suspended_turns: Vec::new(),
                handoff_dispatches: Vec::new(),
            });
        };
        if let Some(mut drain) = self.get_node_drain_state(node_id)
            && drain.draining
        {
            if drain.offline_since.is_none() {
                drain.offline_since = Some(now_ts);
                if let Ok(val) = serde_json::to_value(&drain) {
                    let _ = self.put_ext_doc(WORLD_NODE_DRAIN_EXT_NS, node_id, val, now_ts);
                }
            }
        }
        self.events.publish_node_state(outcome.broadcast);
        let mut handoff_dispatches = self.try_handoff_suspended(&outcome.suspended_turns, now_ts)?;
        if self.is_node_draining(node_id)
            && let Ok(sweep) = self.sweep_goal_boards(now_ts)
        {
            handoff_dispatches.extend(sweep.dispatches);
        }
        Ok(StopLossOutcome {
            suspended_turns: outcome.suspended_turns,
            handoff_dispatches,
        })
    }

    /// Permanently offboards a node: applies `offboard_mem_policy` strictly to its `Private` cards
    /// (never deleting shared cards), transitions to `LifecycleState::Offboarded` (`ReasonCode::OffboardCommand`),
    /// removes it from all spaces, logs `op=106`, and broadcasts `op=401` + `op=402`.
    pub fn offboard_node(
        &self,
        node_id: &str,
        req: OffboardReqPayload,
        now_ts: i64,
    ) -> Result<OffboardOutcome, ErrCode> {
        let transition = self.nodes.offboard_node(node_id, now_ts)?;
        let affected_cards = {
            let mut store = self.lock_memory()?;
            store.apply_offboard_policy(
                node_id,
                req.offboard_mem_policy,
                req.target_node_id.as_deref(),
            )?
        };
        let removed_memberships = self.spaces.remove_node_from_all_spaces(node_id)?;
        self.persist_node_by_id(node_id, now_ts)?;
        for member_ev in &removed_memberships {
            self.persist_space_by_id(&member_ev.space_id, now_ts)?;
        }
        let removed_spaces = u32::try_from(removed_memberships.len()).unwrap_or(u32::MAX);

        let log_payload = serde_json::json!({
            "node_id": node_id,
            "prev_state": transition.broadcast.prev_state,
            "next_state": LifecycleState::Offboarded,
            "reason_code": ReasonCode::OffboardCommand,
            "offboard_mem_policy": req.offboard_mem_policy,
            "affected_cards": affected_cards,
        });
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: node_id.to_string(),
            op: OpCode::NodeOffboard,
            payload: log_payload,
            ts: now_ts,
        })?;

        self.events.publish_node_state(transition.broadcast);
        for member_ev in removed_memberships {
            self.events.publish_space_member(member_ev);
        }

        let handoff_dispatches = self.try_handoff_suspended(&transition.suspended_turns, now_ts)?;
        Ok(OffboardOutcome {
            response: OffboardResPayload {
                node_id: node_id.to_string(),
                lifecycle_state: LifecycleState::Offboarded,
                reason_code: ReasonCode::OffboardCommand,
                offboard_mem_policy: req.offboard_mem_policy,
                affected_cards,
                removed_spaces,
                status_code: 0,
            },
            handoff_dispatches,
        })
    }

    /// Handles `op=201` client input: persists 0-Token `event_log`, enforces scheduling &
    /// circuit-breaker guards, populates bounded associative `recalled_cards`, and produces
    /// a delta-only `op=202` dispatch instruction (never embedding full `NodeMeta`).
    pub fn submit_client_input(
        &self,
        from_id: &str,
        req: ClientInputPayload,
        now_ts: i64,
    ) -> Result<DispatchInstruction, ErrCode> {
        self.submit_client_input_with_effort(from_id, req, None, now_ts)
    }

    pub(crate) fn submit_client_input_with_effort(
        &self,
        from_id: &str,
        req: ClientInputPayload,
        effort_override: Option<ReasoningEffort>,
        now_ts: i64,
    ) -> Result<DispatchInstruction, ErrCode> {
        let space = self
            .spaces
            .get_space(&req.space_id)?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

        let (candidate_meta, needs_wake) = match req.target_node_id {
            Some(ref target_id) => {
                if space.space_type != SpaceType::GlobalPublic
                    && !space.member_ids.iter().any(|m| m == target_id)
                {
                    return Err(ErrCode::SpaceNotFoundOrNotMember);
                }
                self.nodes.check_dispatch_target(target_id)?
            }
            None => {
                // Cost-aware candidate selection when multiple idle members differ in current pricing.
                let mut cheapest_member: Option<(u16, NodeMeta)> = None;
                let mut distinct_bps = false;
                let mut first_bps: Option<u16> = None;
                for member_id in &space.member_ids {
                    if let Ok((meta, false)) = self.nodes.check_dispatch_target(member_id) {
                        let bps = self
                            .get_node_pricing(member_id)
                            .map(|p| p.current_cost_bps(now_ts))
                            .unwrap_or(10_000);
                        match first_bps {
                            None => first_bps = Some(bps),
                            Some(prev) if prev != bps => distinct_bps = true,
                            _ => {}
                        }
                        let take = match &cheapest_member {
                            None => true,
                            Some((best_bps, _)) => bps < *best_bps,
                        };
                        if take {
                            cheapest_member = Some((bps, meta));
                        }
                    }
                }

                let candidate = if distinct_bps {
                    cheapest_member.map(|(_, meta)| meta)
                } else if space.space_type == SpaceType::GlobalPublic && space.member_ids.is_empty()
                {
                    self.nodes.select_any_schedulable(None)?
                } else {
                    self.nodes
                        .select_schedulable_candidate(&space.member_ids, None)?
                };
                if let Some(meta) = candidate {
                    (meta, false)
                } else {
                    let sleeping = if space.space_type == SpaceType::GlobalPublic
                        && space.member_ids.is_empty()
                    {
                        self.nodes.select_any_wakeable_sleeping(None)?
                    } else {
                        self.nodes
                            .select_wakeable_sleeping_candidate(&space.member_ids, None)?
                    };
                    let meta = sleeping.ok_or(ErrCode::NodeUnavailable)?;
                    (meta, true)
                }
            }
        };

        if needs_wake && self.is_strict_sleep_guard_enabled() {
            return Err(ErrCode::NodeUnavailable);
        }

        let effective_state = if needs_wake {
            LifecycleState::Idle
        } else {
            candidate_meta.lifecycle_state
        };

        let dispatch_ctx = self.spaces.validate_dispatch(
            &req.space_id,
            &candidate_meta.node_id,
            effective_state,
        )?;

        let target_meta = if needs_wake {
            let (woken_meta, wake_change) = self.nodes.wake_node(
                &candidate_meta.node_id,
                Some(dispatch_ctx.space.space_id.clone()),
                now_ts,
            )?;
            let log_payload =
                serde_json::to_value(&wake_change).map_err(|_| ErrCode::InternalError)?;
            self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: wake_change.space_id.clone(),
                actor_id: wake_change.node_id.clone(),
                op: OpCode::NodeStateChange,
                payload: log_payload,
                ts: now_ts,
            })?;
            self.events.publish_node_state(wake_change);
            woken_meta
        } else {
            candidate_meta
        };

        let turn_id = self.allocate_turn_id(now_ts)?;
        let event_id = self.next_event_id();
        let turn_token_budget = resolve_turn_budget(
            dispatch_ctx.remaining_token_budget,
            target_meta.contract.token_budget_daily,
        );

        let mut log_req = req.clone();
        if log_req.target_node_id.is_none() {
            log_req.target_node_id = Some(target_meta.node_id.clone());
        }
        let log_payload = serde_json::to_value(&log_req).map_err(|_| ErrCode::InternalError)?;
        self.append_event_log(&EventLogRecord {
            event_id: event_id.clone(),
            space_id: Some(dispatch_ctx.space.space_id.clone()),
            actor_id: from_id.to_string(),
            op: OpCode::ClientInput,
            payload: log_payload,
            ts: now_ts,
        })?;

        let (recalled_cards, recalled_skill_ids) = self.recall_slices_with_skills_for_turn(
            &target_meta.node_id,
            &dispatch_ctx.space.space_id,
            from_id,
            &dispatch_ctx.space.member_ids,
            &req.content,
            now_ts,
        )?;
        if !recalled_skill_ids.is_empty()
            && let Ok(mut guard) = self.recalled_skills_by_turn.lock()
        {
            guard.insert(turn_id.clone(), recalled_skill_ids);
        }
        let relation_hints =
            self.collect_relation_hints(&target_meta, &dispatch_ctx.space.member_ids)?;
        let recent_history =
            self.collect_recent_history(&dispatch_ctx.space.space_id, Some(&event_id))?;

        let input = TurnInputRef {
            from_id: from_id.to_string(),
            content: req.content,
        };

        let effective_security = self.get_node_security_policy(&target_meta.node_id)?;
        let (mut effective_runtime_control, adaptive_hint) = adaptive_runtime_control_for_turn(
            target_meta.runtime_control.as_ref(),
            req.input_type,
            from_id,
            &input.content,
            dispatch_ctx.space.stage_hint.as_deref(),
        );
        if let Some(override_effort) = effort_override.filter(|e| *e != ReasoningEffort::Auto) {
            let mut rc = effective_runtime_control.unwrap_or_default();
            rc.reasoning_effort = override_effort;
            let default_budget = override_effort.default_thinking_budget_tokens();
            if default_budget > 0 || override_effort == ReasoningEffort::Off {
                rc.thinking_budget_tokens = default_budget;
            }
            effective_runtime_control = Some(rc);
        }
        self.nodes.assign_turn(
            &target_meta.node_id,
            PendingTurn {
                turn_id: turn_id.clone(),
                event_id: event_id.clone(),
                space_id: dispatch_ctx.space.space_id.clone(),
                assigned_node_id: target_meta.node_id.clone(),
                input: input.clone(),
                turn_token_budget,
                created_at: now_ts,
                phase_traces: Vec::new(),
                runtime_control: effective_runtime_control.clone(),
            },
        )?;
        self.execution
            .on_turn_dispatched(&target_meta.node_id, &turn_id, now_ts);
        let (prev_receipts, prev_in_flight, prev_keys) =
            self.reliability.snapshot_turns_and_receipts();
        let (in_flight, dispatch_keys) =
            self.reliability.record_in_flight(PersistedInFlightTurn {
                turn_id: turn_id.clone(),
                event_id: event_id.clone(),
                space_id: dispatch_ctx.space.space_id.clone(),
                node_id: target_meta.node_id.clone(),
                from_id: input.from_id.clone(),
                content: input.content.clone(),
                turn_token_budget,
                created_at: now_ts,
                dispatch_idempotency_key: None,
                linked_side_effect_key: None,
            })?;
        if let Err(err) = self.persist_in_flight_turns(&in_flight, &dispatch_keys, now_ts) {
            self.reliability
                .restore_turns_and_receipts(prev_receipts, prev_in_flight, prev_keys);
            let _ = self
                .nodes
                .force_cancel_single_turn(&target_meta.node_id, &turn_id, now_ts);
            return Err(err);
        }
        let final_stage_hint = match (adaptive_hint, dispatch_ctx.space.stage_hint) {
            (Some(ah), Some(existing)) if !existing.trim().is_empty() => {
                Some(format!("{ah} | {existing}"))
            }
            (Some(ah), _) => Some(ah.to_string()),
            (None, existing) => existing,
        };
        let payload = TurnDispatchPayload {
            turn_id,
            event_id,
            space_id: dispatch_ctx.space.space_id,
            gov_policy: dispatch_ctx.space.gov_policy,
            meta_version: target_meta.meta_version,
            stage_hint: final_stage_hint,
            ephemeral_hints: collect_triggered_hints(&target_meta),
            relation_hints,
            recalled_cards,
            recent_history,
            input,
            turn_token_budget,
            security_policy: Some(effective_security),
            runtime_control: effective_runtime_control,
        };

        Ok(DispatchInstruction {
            target_node_id: target_meta.node_id,
            payload,
        })
    }

    /// Stages a targeted peer `ClientInput` dispatch in memory (reserving node occupancy without
    /// writing any `event_log` or `ext_documents` rows yet) so callers like `khora_speak` can
    /// commit the peer `op=201`, `in_flight_turns`, `turn_seq`, `op=403`, and side-effect ledger
    /// inside a single atomic SQLite transaction.
    fn stage_peer_client_input(
        &self,
        from_id: &str,
        space_id: &str,
        peer_id: &str,
        input_type: u8,
        content: &str,
        now_ts: i64,
    ) -> Result<StagedPeerClientInput, ErrCode> {
        let space = self
            .spaces
            .get_space(space_id)?
            .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
        if space.space_type != SpaceType::GlobalPublic
            && !space.member_ids.iter().any(|m| m == peer_id)
        {
            return Err(ErrCode::SpaceNotFoundOrNotMember);
        }
        let (candidate_meta, needs_wake) = self.nodes.check_dispatch_target(peer_id)?;
        if needs_wake && self.is_strict_sleep_guard_enabled() {
            return Err(ErrCode::NodeUnavailable);
        }
        let effective_state = if needs_wake {
            LifecycleState::Idle
        } else {
            candidate_meta.lifecycle_state
        };
        let dispatch_ctx =
            self.spaces
                .validate_dispatch(space_id, &candidate_meta.node_id, effective_state)?;

        let (target_meta, wake_event) = if needs_wake {
            let (woken_meta, wake_change) = self.nodes.wake_node(
                &candidate_meta.node_id,
                Some(dispatch_ctx.space.space_id.clone()),
                now_ts,
            )?;
            let log_payload =
                serde_json::to_value(&wake_change).map_err(|_| ErrCode::InternalError)?;
            let ev = EventLogRecord {
                event_id: self.next_event_id(),
                space_id: wake_change.space_id.clone(),
                actor_id: wake_change.node_id.clone(),
                op: OpCode::NodeStateChange,
                payload: log_payload,
                ts: now_ts,
            };
            (woken_meta, Some((ev, wake_change)))
        } else {
            (candidate_meta, None)
        };

        let seq = self.turn_seq.fetch_add(1, Ordering::SeqCst);
        let next_turn_seq = seq.saturating_add(1);
        let turn_id = format!("t_{seq}");
        let event_id = self.next_event_id();
        let turn_token_budget = resolve_turn_budget(
            dispatch_ctx.remaining_token_budget,
            target_meta.contract.token_budget_daily,
        );

        let log_req = ClientInputPayload {
            space_id: space_id.to_string(),
            target_node_id: Some(target_meta.node_id.clone()),
            input_type,
            content: content.to_string(),
        };
        let log_payload = serde_json::to_value(&log_req).map_err(|_| ErrCode::InternalError)?;
        let client_input_event = EventLogRecord {
            event_id: event_id.clone(),
            space_id: Some(dispatch_ctx.space.space_id.clone()),
            actor_id: from_id.to_string(),
            op: OpCode::ClientInput,
            payload: log_payload,
            ts: now_ts,
        };

        let (recalled_cards, recalled_skill_ids) = self.recall_slices_with_skills_for_turn(
            &target_meta.node_id,
            &dispatch_ctx.space.space_id,
            from_id,
            &dispatch_ctx.space.member_ids,
            content,
            now_ts,
        )?;
        let relation_hints =
            self.collect_relation_hints(&target_meta, &dispatch_ctx.space.member_ids)?;
        let recent_history =
            self.collect_recent_history(&dispatch_ctx.space.space_id, Some(&event_id))?;

        let input = TurnInputRef {
            from_id: from_id.to_string(),
            content: content.to_string(),
        };
        let effective_security = self.get_node_security_policy(&target_meta.node_id)?;
        let (effective_runtime_control, adaptive_hint) = adaptive_runtime_control_for_turn(
            target_meta.runtime_control.as_ref(),
            input_type,
            from_id,
            &input.content,
            dispatch_ctx.space.stage_hint.as_deref(),
        );
        self.nodes.assign_turn(
            &target_meta.node_id,
            PendingTurn {
                turn_id: turn_id.clone(),
                event_id: event_id.clone(),
                space_id: dispatch_ctx.space.space_id.clone(),
                assigned_node_id: target_meta.node_id.clone(),
                input: input.clone(),
                turn_token_budget,
                created_at: now_ts,
                phase_traces: Vec::new(),
                runtime_control: effective_runtime_control.clone(),
            },
        )?;
        let in_flight = PersistedInFlightTurn {
            turn_id: turn_id.clone(),
            event_id: event_id.clone(),
            space_id: dispatch_ctx.space.space_id.clone(),
            node_id: target_meta.node_id.clone(),
            from_id: input.from_id.clone(),
            content: input.content.clone(),
            turn_token_budget,
            created_at: now_ts,
            dispatch_idempotency_key: None,
            linked_side_effect_key: None,
        };
        let final_stage_hint = match (adaptive_hint, dispatch_ctx.space.stage_hint) {
            (Some(ah), Some(existing)) if !existing.trim().is_empty() => {
                Some(format!("{ah} | {existing}"))
            }
            (Some(ah), _) => Some(ah.to_string()),
            (None, existing) => existing,
        };
        let payload = TurnDispatchPayload {
            turn_id,
            event_id,
            space_id: dispatch_ctx.space.space_id,
            gov_policy: dispatch_ctx.space.gov_policy,
            meta_version: target_meta.meta_version,
            stage_hint: final_stage_hint,
            ephemeral_hints: collect_triggered_hints(&target_meta),
            relation_hints,
            recalled_cards,
            recent_history,
            input,
            turn_token_budget,
            security_policy: Some(effective_security),
            runtime_control: effective_runtime_control,
        };
        Ok(StagedPeerClientInput {
            dispatch: DispatchInstruction {
                target_node_id: target_meta.node_id,
                payload,
            },
            in_flight,
            client_input_event,
            wake_event,
            next_turn_seq,
            recalled_skill_ids,
        })
    }

    fn settle_cancelled_turn_usage(
        &self,
        node_id: &str,
        turn: &PendingTurn,
        reason: &str,
        now_ts: i64,
    ) {
        let inflight = self
            .inflight_turn_usage
            .lock()
            .ok()
            .and_then(|mut m| m.remove(&turn.turn_id));
        let Some(entry) = inflight else {
            return;
        };
        if !has_nonzero_usage(&entry.usage) {
            return;
        }
        let mut settled_usage = entry.usage;
        if settled_usage.latency_ms == 0 {
            settled_usage.latency_ms =
                u64::try_from(now_ts.saturating_sub(turn.created_at).max(0))
                    .unwrap_or(0)
                    .saturating_mul(1_000);
        }
        let output = format!("[turn_cancelled_partial_usage] {reason}");
        let done = TurnDonePayload {
            turn_id: turn.turn_id.clone(),
            status_code: 130,
            output: output.clone(),
            usage: settled_usage.clone(),
            phases: Vec::new(),
        };
        if let Ok((all_receipts, remaining_in_flight, dispatch_keys)) =
            self.reliability.commit_turn_receipt(TurnReceipt {
                turn_id: turn.turn_id.clone(),
                node_id: node_id.to_string(),
                space_id: turn.space_id.clone(),
                status_code: 130,
                output_hash: compute_stable_hash_hex(&output),
                usage: settled_usage.clone(),
                committed_at: now_ts,
                duplicate_replay_count: 0,
            })
        {
            let receipts_doc = json!({ "receipts": all_receipts, "updated_at": now_ts });
            let in_flight_doc = json!({ "turns": remaining_in_flight, "updated_at": now_ts });
            let keys_doc = json!({ "keys": dispatch_keys, "updated_at": now_ts });
            let _ = self.put_internal_ext_docs_batch(
                &[
                    (RELIABILITY_EXT_NS, TURN_RECEIPTS_EXT_KEY, &receipts_doc),
                    (RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY, &in_flight_doc),
                    (RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY, &keys_doc),
                ],
                now_ts,
            );
        }
        let _ = self.spaces.record_turn_usage(&turn.space_id, &settled_usage);
        self.record_daily_node_usage(node_id, &settled_usage, now_ts);
        if let Ok(input_val) = serde_json::from_str::<Value>(&turn.input.content)
            && let Some(gid) = input_val.get("goal_id").and_then(Value::as_str)
            && !gid.trim().is_empty()
        {
            self.record_goal_turn_cost(gid, node_id, &settled_usage, now_ts);
        }
        if let Ok(mut log_payload) = serde_json::to_value(&done) {
            if let Some(obj) = log_payload.as_object_mut() {
                let live_rc = self
                    .nodes
                    .get_node(node_id)
                    .ok()
                    .flatten()
                    .and_then(|rec| rec.meta.runtime_control);
                let turn_rc = turn.runtime_control.as_ref();
                let effective_model = turn_rc
                    .and_then(|rc| rc.model_override.as_deref())
                    .or_else(|| live_rc.as_ref().and_then(|rc| rc.active_model.as_deref()))
                    .or_else(|| turn_rc.and_then(|rc| rc.active_model.as_deref()))
                    .or_else(|| live_rc.as_ref().and_then(|rc| rc.model_override.as_deref()))
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if let Some(m) = effective_model {
                    obj.insert("model".to_string(), json!(m));
                }
                let effective_effort = turn_rc
                    .map(|rc| rc.reasoning_effort as u8)
                    .or_else(|| live_rc.as_ref().map(|rc| rc.reasoning_effort as u8))
                    .unwrap_or(0);
                obj.insert("reasoning_effort".to_string(), json!(effective_effort));
                obj.insert("partial_settled_on_cancel".to_string(), json!(true));
            }
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: Some(turn.space_id.clone()),
                actor_id: node_id.to_string(),
                op: OpCode::TurnDone,
                payload: log_payload,
                ts: now_ts,
            });
        }
    }

    /// Handles `op=203` chunk from a node, coalesces non-output phase traces on the active turn,
    /// optionally records monotonically-increasing in-flight usage checkpoints,
    /// and broadcasts `op=403` to subscribed clients.
    pub fn handle_turn_chunk(&self, node_id: &str, chunk: TurnChunkPayload) -> Result<(), ErrCode> {
        let turn = self.nodes.record_turn_chunk_phase(
            node_id,
            &chunk.turn_id,
            chunk.phase_code,
            &chunk.delta,
        )?;
        let now_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let _ = self.nodes.touch_activity(node_id, now_ts);
        if let Some(ref u) = chunk.usage
            && has_nonzero_usage(u)
            && let Ok(mut guard) = self.inflight_turn_usage.lock()
        {
            guard
                .entry(chunk.turn_id.clone())
                .and_modify(|e| {
                    e.usage = merge_monotonic_usage(&e.usage, u);
                    e.updated_at = now_ts;
                })
                .or_insert_with(|| InflightTurnUsage {
                    node_id: node_id.to_string(),
                    usage: u.clone(),
                    updated_at: now_ts,
                });
        }
        self.execution.on_turn_chunk(
            node_id,
            &chunk.turn_id,
            chunk.phase_code,
            &chunk.delta,
            now_ts,
        );
        let _ = self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            RECOVERY_AUDIT_EXT_KEY,
            self.build_recovery_state_ext_doc(now_ts),
            now_ts,
        );
        let broadcast_delta = if chunk.phase_code == PhaseCode::ToolExec {
            compact_tool_exec_delta(&chunk.delta)
        } else {
            chunk.delta
        };
        self.events.publish_turn_stream(TurnStreamPayload {
            turn_id: chunk.turn_id,
            space_id: turn.space_id,
            node_id: node_id.to_string(),
            event_kind: StreamEventKind::Chunk,
            phase_code: chunk.phase_code,
            status_code: None,
            delta: broadcast_delta,
            usage: chunk.usage,
        });
        Ok(())
    }

    /// Handles `op=204` final delivery from a node, persists 0-Token `event_log`, updates space
    /// usage + empirical stats, and broadcasts `op=403` completion to subscribed clients.
    pub fn handle_turn_done(
        &self,
        node_id: &str,
        done: TurnDonePayload,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let _ = self.handle_turn_done_with_flows(node_id, done, now_ts)?;
        Ok(())
    }

    /// Handles `op=204` final delivery from a node and evaluates matching enabled `FlowEdge`s,
    /// enforcing space membership, circuit breakers (`max_turns` / `token_budget_cap`), and
    /// automatic `Sleeping (5) -> Idle (2)` (`reason=102`) wakeup for downstream nodes.
    pub fn handle_turn_done_with_flows(
        &self,
        node_id: &str,
        mut done: TurnDonePayload,
        now_ts: i64,
    ) -> Result<Vec<DispatchInstruction>, ErrCode> {
        // P0-2 Idempotent TurnDone replay: ONLY treat a historical TurnReceipt as a duplicate
        // replay when `(node_id, turn_id)` is NOT currently an active turn in NodeRegistry.
        // This guarantees a historical receipt can never swallow a live active turn's completion.
        let is_currently_active = self.nodes.get_active_turn(node_id, &done.turn_id).is_ok();
        if !is_currently_active {
            let (prev_receipts, prev_in_flight, prev_keys) =
                self.reliability.snapshot_turns_and_receipts();
            if let Some((receipt, all_receipts)) = self
                .reliability
                .record_duplicate_turn_receipt(&done.turn_id)?
            {
                if let Err(err) = self.persist_turn_receipts(&all_receipts, now_ts) {
                    self.reliability.restore_turns_and_receipts(
                        prev_receipts,
                        prev_in_flight,
                        prev_keys,
                    );
                    return Err(err);
                }
                if receipt.node_id != node_id {
                    self.record_security_audit(
                        node_id,
                        AuditActorRoleCode::Node,
                        &format!("turn:{}", done.turn_id),
                        "turn_done_replay",
                        SecurityDecisionCode::IdempotentIgnore,
                        SecurityExecResultCode::NoDuplicateEffect,
                        None,
                        json!({ "turn_id": done.turn_id, "original_node": receipt.node_id }),
                        now_ts,
                    );
                }
                return Ok(Vec::new());
            }
        }

        // Hub-restart recovery path: if turn_id is absent from volatile active_turns but exists in
        // persisted in_flight_turns for the same node_id, hydrate it back into NodeRegistry before
        // completing cleanly.
        if self.nodes.get_active_turn(node_id, &done.turn_id).is_err()
            && let Some(persisted) = self.reliability.get_in_flight(&done.turn_id)
            && persisted.node_id == node_id
        {
            let _ = self.nodes.restore_in_flight_turn(
                node_id,
                PendingTurn {
                    turn_id: persisted.turn_id.clone(),
                    event_id: persisted.event_id.clone(),
                    space_id: persisted.space_id.clone(),
                    assigned_node_id: persisted.node_id.clone(),
                    input: TurnInputRef {
                        from_id: persisted.from_id.clone(),
                        content: persisted.content.clone(),
                    },
                    turn_token_budget: persisted.turn_token_budget,
                    created_at: persisted.created_at,
                    phase_traces: Vec::new(),
                    runtime_control: None,
                },
                now_ts,
            );
        }

        // Preserve any monotonically higher usage checkpoint captured during streaming
        // so failed/aborted turns never lose already-consumed tokens.
        if let Ok(mut guard) = self.inflight_turn_usage.lock()
            && let Some(inflight) = guard.remove(&done.turn_id)
        {
            done.usage = merge_monotonic_usage(&inflight.usage, &done.usage);
        }

        let turn = self.nodes.complete_turn(
            node_id,
            &done.turn_id,
            &done.usage,
            done.status_code,
            now_ts,
        )?;
        let exec_snapshot = self.execution.snapshot_state();
        self.execution.on_turn_completed(
            node_id,
            &done.turn_id,
            &turn.space_id,
            done.status_code,
            now_ts,
        );
        let (prev_receipts, prev_in_flight, prev_keys) =
            self.reliability.snapshot_turns_and_receipts();
        let (all_receipts, remaining_in_flight, dispatch_keys) =
            self.reliability.commit_turn_receipt(TurnReceipt {
                turn_id: done.turn_id.clone(),
                node_id: node_id.to_string(),
                space_id: turn.space_id.clone(),
                status_code: done.status_code,
                output_hash: compute_stable_hash_hex(&done.output),
                usage: done.usage.clone(),
                committed_at: now_ts,
                duplicate_replay_count: 0,
            })?;
        let receipts_doc = json!({ "receipts": all_receipts, "updated_at": now_ts });
        let in_flight_doc = json!({ "turns": remaining_in_flight, "updated_at": now_ts });
        let keys_doc = json!({ "keys": dispatch_keys, "updated_at": now_ts });
        if let Err(err) = self.put_internal_ext_docs_batch(
            &[
                (RELIABILITY_EXT_NS, TURN_RECEIPTS_EXT_KEY, &receipts_doc),
                (RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY, &in_flight_doc),
                (RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY, &keys_doc),
            ],
            now_ts,
        ) {
            self.execution.restore_state(exec_snapshot);
            self.reliability
                .restore_turns_and_receipts(prev_receipts, prev_in_flight, prev_keys);
            let _ = self.nodes.restore_in_flight_turn(node_id, turn, now_ts);
            return Err(err);
        }
        if done.phases.is_empty() && !turn.phase_traces.is_empty() {
            done.phases = turn.phase_traces;
        }
        done.phases = compact_turn_phases(done.phases);
        self.persist_node_by_id(node_id, now_ts)?;
        self.spaces.record_turn_usage(&turn.space_id, &done.usage)?;
        self.record_daily_node_usage(node_id, &done.usage, now_ts);
        if let Ok(input_val) = serde_json::from_str::<Value>(&turn.input.content)
            && let Some(gid) = input_val.get("goal_id").and_then(Value::as_str)
            && !gid.trim().is_empty()
        {
            self.record_goal_turn_cost(gid, node_id, &done.usage, now_ts);
        }
        if let Ok(mut guard) = self.alerted_stalled_turns.lock() {
            guard.remove(&done.turn_id);
        }
        if let Ok(mut guard) = self.recalled_skills_by_turn.lock()
            && let Some(skill_ids) = guard.remove(&done.turn_id)
        {
            drop(guard);
            let succeeded = done.status_code == 0;
            for sid in skill_ids {
                self.record_skill_outcome(&sid, succeeded, now_ts);
            }
        }

        let done_event_id = self.next_event_id();
        let done_turn_id = done.turn_id.clone();
        let done_out_tokens = done.usage.out_tokens;
        let status_code = done.status_code;
        let output_for_flows = done.output.clone();
        let mut log_payload = serde_json::to_value(&done).map_err(|_| ErrCode::InternalError)?;
        if let Some(obj) = log_payload.as_object_mut() {
            let live_rc = self
                .nodes
                .get_node(node_id)
                .ok()
                .flatten()
                .and_then(|rec| rec.meta.runtime_control);
            let turn_rc = turn.runtime_control.as_ref();
            let effective_model = turn_rc
                .and_then(|rc| rc.model_override.as_deref())
                .or_else(|| live_rc.as_ref().and_then(|rc| rc.active_model.as_deref()))
                .or_else(|| turn_rc.and_then(|rc| rc.active_model.as_deref()))
                .or_else(|| live_rc.as_ref().and_then(|rc| rc.model_override.as_deref()))
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(m) = effective_model {
                obj.insert("model".to_string(), json!(m));
            }
            let effective_effort = turn_rc
                .map(|rc| rc.reasoning_effort as u8)
                .or_else(|| live_rc.as_ref().map(|rc| rc.reasoning_effort as u8))
                .unwrap_or(0);
            obj.insert("reasoning_effort".to_string(), json!(effective_effort));
        }
        self.append_event_log(&EventLogRecord {
            event_id: done_event_id.clone(),
            space_id: Some(turn.space_id.clone()),
            actor_id: node_id.to_string(),
            op: OpCode::TurnDone,
            payload: log_payload,
            ts: now_ts,
        })?;

        self.events.publish_turn_stream(TurnStreamPayload {
            turn_id: done.turn_id,
            space_id: turn.space_id.clone(),
            node_id: node_id.to_string(),
            event_kind: StreamEventKind::Done,
            phase_code: PhaseCode::OutputDelta,
            status_code: Some(status_code),
            delta: done.output,
            usage: Some(done.usage),
        });

        if let Ok(mut jobs) = self.pending_consolidation_jobs.lock()
            && let Some(job) = jobs.remove(&done_turn_id)
        {
            drop(jobs);
            if status_code == 0 {
                let valid_set: HashSet<&str> =
                    job.valid_event_ids.iter().map(String::as_str).collect();
                if let Ok(cards) = parse_distilled_cards_json(
                    &job.target_node_id,
                    &output_for_flows,
                    &valid_set,
                    &job.valid_event_ids,
                    240,
                    now_ts,
                ) {
                    let _ = self.persist_distilled_cards_and_cursor(
                        &job.target_node_id,
                        cards,
                        job.max_seq,
                    );
                } else if self.get_memory_policy().fallback_to_rule
                    && let Ok(mut store) = self.lock_memory()
                {
                    let _ = store.set_consolidation_cursor(&job.target_node_id, job.max_seq);
                }
            }
            return Ok(Vec::new());
        }

        self.auto_capture_inner_thought_after_turn(
            node_id,
            &turn.input.from_id,
            &turn.space_id,
            turn.created_at,
            &turn.input.content,
            &output_for_flows,
            status_code,
            now_ts,
        );
        let output_excerpt = sanitize_excerpt(&output_for_flows, MAX_COLLAB_EXCERPT_CHARS);
        self.evolve_collaborative_state_after_turn(
            node_id,
            &turn.input.from_id,
            &turn.space_id,
            status_code,
            &output_excerpt,
            now_ts,
        );
        self.auto_encode_private_episodic_memory(
            node_id,
            &turn.input.from_id,
            &turn.space_id,
            &done_event_id,
            &turn.input.content,
            &output_for_flows,
            status_code,
            now_ts,
        );

        if let Ok(mut guard) = self.pulse_empty_streak.lock() {
            if turn.input.from_id == "world_pulse" {
                let trimmed = output_for_flows.trim();
                let is_repetitive = self
                    .last_pulse_output
                    .lock()
                    .ok()
                    .and_then(|mut prev_map| {
                        let snippet: String = trimmed.chars().take(240).collect();
                        let prev = prev_map.insert(node_id.to_string(), snippet.clone());
                        prev.map(|p| pulse_outputs_are_repetitive(&p, &snippet))
                    })
                    .unwrap_or(false);
                let is_noop = status_code != 0
                    || trimmed.is_empty()
                    || (trimmed.len() < 16 && done_out_tokens <= 25)
                    || is_repetitive;
                if is_noop {
                    let entry = guard.entry(node_id.to_string()).or_insert(0);
                    *entry = entry.saturating_add(1).min(5);
                } else {
                    guard.remove(node_id);
                }
            } else if !done_turn_id.starts_with("t_mem_")
                && turn.input.from_id != SYSTEM_MEMORY_CONSOLIDATOR_ACTOR_ID
            {
                // Substantive non-pulse work resets backoff only for this node (never wiping
                // another idle peer's pulse backoff).
                guard.remove(node_id);
                if let Ok(mut prev_map) = self.last_pulse_output.lock() {
                    prev_map.remove(node_id);
                }
            }
        }

        let mut dispatches = self.recover_subtask_after_turn_done(
            node_id,
            &done_turn_id,
            status_code,
            &output_excerpt,
            now_ts,
        );

        let matching = self
            .flows
            .matching_flows(&turn.space_id, node_id, status_code)?;
        if matching.is_empty() {
            return Ok(dispatches);
        }

        let Some(space) = self.spaces.get_space(&turn.space_id)? else {
            return Ok(dispatches);
        };

        for edge in matching {
            let is_member = space.member_ids.iter().any(|m| m == &edge.to_node_id)
                || (space.space_type == SpaceType::GlobalPublic && space.member_ids.is_empty());
            if !is_member {
                continue;
            }

            let Ok((candidate_meta, needs_wake)) =
                self.nodes.check_dispatch_target(&edge.to_node_id)
            else {
                continue;
            };

            if needs_wake && self.is_strict_sleep_guard_enabled() {
                return Err(ErrCode::NodeUnavailable);
            }

            let effective_state = if needs_wake {
                LifecycleState::Idle
            } else {
                candidate_meta.lifecycle_state
            };

            let Ok(dispatch_ctx) = self.spaces.validate_dispatch(
                &space.space_id,
                &candidate_meta.node_id,
                effective_state,
            ) else {
                continue;
            };

            let scheduled_so_far = u32::try_from(dispatches.len()).unwrap_or(u32::MAX);
            if dispatch_ctx.space.max_turns > 0
                && dispatch_ctx
                    .usage
                    .turns_executed
                    .saturating_add(scheduled_so_far)
                    >= dispatch_ctx.space.max_turns
            {
                continue;
            }

            let target_meta = if needs_wake {
                let Ok((woken_meta, wake_change)) = self.nodes.wake_node(
                    &candidate_meta.node_id,
                    Some(dispatch_ctx.space.space_id.clone()),
                    now_ts,
                ) else {
                    continue;
                };
                let wake_payload =
                    serde_json::to_value(&wake_change).map_err(|_| ErrCode::InternalError)?;
                self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: wake_change.space_id.clone(),
                    actor_id: wake_change.node_id.clone(),
                    op: OpCode::NodeStateChange,
                    payload: wake_payload,
                    ts: now_ts,
                })?;
                self.events.publish_node_state(wake_change);
                woken_meta
            } else {
                candidate_meta
            };

            let follow_turn_id = self.allocate_turn_id(now_ts)?;
            let turn_token_budget = resolve_turn_budget(
                dispatch_ctx.remaining_token_budget,
                target_meta.contract.token_budget_daily,
            );
            let recalled_cards = self.recall_slices_for_turn(
                &target_meta.node_id,
                &dispatch_ctx.space.space_id,
                node_id,
                &dispatch_ctx.space.member_ids,
                &output_for_flows,
                now_ts,
            )?;
            let relation_hints =
                self.collect_relation_hints(&target_meta, &dispatch_ctx.space.member_ids)?;
            let recent_history =
                self.collect_recent_history(&dispatch_ctx.space.space_id, Some(&done_event_id))?;

            let input = TurnInputRef {
                from_id: node_id.to_string(),
                content: output_for_flows.clone(),
            };

            if self
                .nodes
                .assign_turn(
                    &target_meta.node_id,
                    PendingTurn {
                        turn_id: follow_turn_id.clone(),
                        event_id: done_event_id.clone(),
                        space_id: dispatch_ctx.space.space_id.clone(),
                        assigned_node_id: target_meta.node_id.clone(),
                        input: input.clone(),
                        turn_token_budget,
                        created_at: now_ts,
                        phase_traces: Vec::new(),
                        runtime_control: target_meta.runtime_control.clone(),
                    },
                )
                .is_ok()
            {
                let effective_security = self.get_node_security_policy(&target_meta.node_id)?;
                dispatches.push(DispatchInstruction {
                    target_node_id: target_meta.node_id.clone(),
                    payload: TurnDispatchPayload {
                        turn_id: follow_turn_id,
                        event_id: done_event_id.clone(),
                        space_id: dispatch_ctx.space.space_id,
                        gov_policy: dispatch_ctx.space.gov_policy,
                        meta_version: target_meta.meta_version,
                        stage_hint: dispatch_ctx.space.stage_hint,
                        ephemeral_hints: collect_triggered_hints(&target_meta),
                        relation_hints,
                        recalled_cards,
                        recent_history,
                        input,
                        turn_token_budget,
                        security_policy: Some(effective_security),
                        runtime_control: target_meta.runtime_control.clone(),
                    },
                });
            }
        }

        Ok(dispatches)
    }

    /// Lists all registered `NodeMeta` snapshots for Admin/Client inspection (`GET /v1/nodes`).
    pub fn list_nodes(&self) -> Result<Vec<NodeMeta>, ErrCode> {
        self.nodes.list_nodes()
    }

    /// Dynamically provisions a new node (in `Offline (1)` state) or updates an existing
    /// non-offboarded node profile, persists to SQLite, optionally attaches `security_policy`
    /// and joins an existing `space_id`, and returns `(NodeMeta, Option<MetaSyncPayload>)`
    /// (with `Some(sync)` when an existing node was updated so callers can hot-push `op=105`).
    pub fn provision_node_with_sync(
        &self,
        req: &ProvisionNodeRequest,
        now_ts: i64,
    ) -> Result<(NodeMeta, Option<MetaSyncPayload>), ErrCode> {
        let (meta, mut maybe_sync) = self.nodes.provision_node(req, now_ts)?;
        self.persist_node_meta(&meta, now_ts)?;

        if let Some(pol) = req.security_policy.clone() {
            let (saved_pol, _) = self.set_node_security_policy(&meta.node_id, pol, now_ts)?;
            if let Some(ref mut sync) = maybe_sync {
                sync.security_policy = Some(saved_pol);
            }
        }

        if let Some(sid) = req
            .space_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && self.spaces.get_space(sid)?.is_some()
        {
            self.join_space(sid, &meta.node_id)?;
        }

        Ok((meta, maybe_sync))
    }

    /// Dynamically provisions a new node or updates an existing non-offboarded node profile,
    /// persisting `NodeMeta`, optional `security_policy`, and optional `space_id` membership.
    pub fn provision_node(
        &self,
        req: &ProvisionNodeRequest,
        now_ts: i64,
    ) -> Result<NodeMeta, ErrCode> {
        self.provision_node_with_sync(req, now_ts)
            .map(|(meta, _)| meta)
    }

    /// Patches a node's metadata, bumps `meta_version`, persists it, and returns `(NodeMeta, MetaSyncPayload)`.
    pub fn patch_node_meta(
        &self,
        node_id: &str,
        patch: NodeMetaPatchPayload,
    ) -> Result<(NodeMeta, MetaSyncPayload), ErrCode> {
        let (meta, sync) = self.nodes.patch_node_meta(node_id, patch)?;
        self.persist_node_meta(&meta, current_unix_ts())?;
        Ok((meta, sync))
    }

    /// Handles `op=205` (`ToolMountReq`) -> `op=206` (`ToolMountRes`) after checking `evaluate_tool_gate`.
    pub fn handle_tool_mount(
        &self,
        node_id: &str,
        req: ToolMountReqPayload,
    ) -> Result<ToolMountResPayload, ErrCode> {
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        match evaluate_tool_gate(&record.meta.contract, &req.tool_id) {
            ToolGateDecision::Deny => Err(ErrCode::PermissionDenied),
            ToolGateDecision::Allow | ToolGateDecision::RequireApproval => {
                let schema = self
                    .tools
                    .get_schema(&req.tool_id)?
                    .ok_or(ErrCode::InvalidPayload)?;
                Ok(ToolMountResPayload {
                    turn_id: req.turn_id,
                    tool_id: req.tool_id,
                    schema,
                })
            }
        }
    }

    /// Handles `op=207` (`ToolExecReq`) under hard permission & space-scoped approval gates.
    pub fn handle_tool_exec(
        &self,
        node_id: &str,
        req: ToolExecReqPayload,
        now_ts: i64,
    ) -> Result<ToolExecOutcome, ErrCode> {
        Ok(self
            .handle_tool_exec_with_dispatches(node_id, req, now_ts)?
            .outcome)
    }

    /// Handles `op=207` (`ToolExecReq`) and also executes Hub-native world-citizen tools
    /// (`khora.handoff`, `khora.space_post`, `khora.mem_search`, `khora.mem_write`),
    /// returning any autonomous peer `DispatchInstruction`s to route over live WebSockets.
    pub fn handle_tool_exec_with_dispatches(
        &self,
        node_id: &str,
        req: ToolExecReqPayload,
        now_ts: i64,
    ) -> Result<ToolExecWithDispatches, ErrCode> {
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        let space_id = self
            .nodes
            .get_active_turn(node_id, &req.turn_id)
            .ok()
            .map(|t| t.space_id);

        // P0-3: Explicit deny ALWAYS wins before contract/allowlist/FullAccess checks.
        if self
            .security_boundary
            .is_explicitly_denied(node_id, &req.tool_id, &req.args)
            .is_some()
        {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("tool:{}", req.tool_id),
                "tool_exec",
                SecurityDecisionCode::Deny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::PermissionDenied),
                json!({ "turn_id": req.turn_id, "space_id": space_id, "args": req.args }),
                now_ts,
            );
            return Err(ErrCode::PermissionDenied);
        }

        // P0-3: Cross-space boundary check when space is known.
        if let Some(ref sp) = space_id
            && !self.security_boundary.is_space_allowed(node_id, sp)
        {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("space:{sp}:tool:{}", req.tool_id),
                "tool_exec",
                SecurityDecisionCode::CrossSpaceDeny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::PermissionDenied),
                json!({ "turn_id": req.turn_id, "space_id": sp }),
                now_ts,
            );
            return Err(ErrCode::PermissionDenied);
        }

        let decision = if req.tool_id.starts_with("cli.") {
            ToolGateDecision::RequireApproval
        } else {
            evaluate_tool_gate(&record.meta.contract, &req.tool_id)
        };
        let security_policy = self.get_node_security_policy(node_id)?;
        let grant_expired = self.security_boundary.is_grant_expired(node_id, now_ts);
        let auto_allowed = !grant_expired
            && decision == ToolGateDecision::RequireApproval
            && is_auto_approved_by_policy(&req.tool_id, &req.args, &security_policy);
        let space_approved = !grant_expired
            && self.approvals.is_space_approved_at(
                node_id,
                space_id.as_deref(),
                &req.tool_id,
                now_ts,
            )?;
        let space_grant_expired = self.approvals.is_space_grant_expired_at(
            node_id,
            space_id.as_deref(),
            &req.tool_id,
            now_ts,
        )?;
        if grant_expired || space_grant_expired {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("tool:{}", req.tool_id),
                "tool_exec",
                SecurityDecisionCode::ExpiredReject,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::PermissionDenied),
                json!({
                    "turn_id": req.turn_id,
                    "space_id": space_id,
                    "node_grant_expired": grant_expired,
                    "space_grant_expired": space_grant_expired
                }),
                now_ts,
            );
        }

        match decision {
            ToolGateDecision::Deny => {
                self.record_security_audit(
                    node_id,
                    AuditActorRoleCode::Node,
                    &format!("tool:{}", req.tool_id),
                    "tool_exec",
                    SecurityDecisionCode::Deny,
                    SecurityExecResultCode::BlockedNotExecuted,
                    Some(ErrCode::PermissionDenied),
                    json!({ "turn_id": req.turn_id, "space_id": space_id, "args": req.args }),
                    now_ts,
                );
                Err(ErrCode::PermissionDenied)
            }
            ToolGateDecision::RequireApproval if !auto_allowed && !space_approved => {
                let pending = self.approvals.register_pending(
                    node_id.to_string(),
                    space_id.clone(),
                    req.turn_id.clone(),
                    req.tool_id.clone(),
                    req.args.clone(),
                    now_ts,
                )?;
                self.record_security_audit(
                    node_id,
                    AuditActorRoleCode::Node,
                    &format!("tool:{}", req.tool_id),
                    "tool_exec",
                    SecurityDecisionCode::Deny,
                    SecurityExecResultCode::PendingApproval,
                    Some(ErrCode::ApprovalPending),
                    json!({
                        "approval_id": pending.approval_id,
                        "turn_id": req.turn_id,
                        "space_id": space_id,
                        "args": req.args
                    }),
                    now_ts,
                );

                self.transition_node_state_current(
                    node_id,
                    LifecycleState::Blocked,
                    ReasonCode::ApprovalRequired,
                    space_id.clone(),
                    Some(req.turn_id.clone()),
                    now_ts,
                )?;

                let pending_payload = ApprovalPendingPayload {
                    approval_id: pending.approval_id,
                    node_id: pending.node_id,
                    space_id: pending.space_id,
                    turn_id: pending.turn_id,
                    tool_id: pending.tool_id,
                    args: pending.args,
                };
                let log_payload =
                    serde_json::to_value(&pending_payload).map_err(|_| ErrCode::InternalError)?;
                self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id,
                    actor_id: node_id.to_string(),
                    op: OpCode::ApprovalPendingBroadcast,
                    payload: log_payload,
                    ts: now_ts,
                })?;

                self.events
                    .publish_approval_pending(pending_payload.clone());
                Ok(ToolExecWithDispatches {
                    outcome: ToolExecOutcome::PendingApproval(pending_payload),
                    dispatches: Vec::new(),
                })
            }
            ToolGateDecision::Allow | ToolGateDecision::RequireApproval => {
                let (result_val, dispatches) = self.execute_world_tool_if_native(
                    node_id,
                    TokenRole::Node,
                    space_id.as_deref(),
                    &req.turn_id,
                    &req.tool_id,
                    &req.args,
                    now_ts,
                )?;

                let res = ToolExecResPayload {
                    turn_id: req.turn_id,
                    tool_id: req.tool_id,
                    status_code: 0,
                    result: result_val,
                };
                let log_payload = serde_json::to_value(&res).map_err(|_| ErrCode::InternalError)?;
                self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id,
                    actor_id: node_id.to_string(),
                    op: OpCode::ToolExecRes,
                    payload: log_payload,
                    ts: now_ts,
                })?;
                Ok(ToolExecWithDispatches {
                    outcome: ToolExecOutcome::Executed(res),
                    dispatches,
                })
            }
        }
    }

    /// Updates and persists the live runtime model reported by a connected node.
    pub fn report_node_active_model(
        &self,
        node_id: &str,
        active_model: &str,
        now_ts: i64,
    ) -> Result<Option<String>, ErrCode> {
        let updated = self.nodes.set_node_active_model(node_id, active_model)?;
        if updated.is_some() {
            self.persist_node_by_id(node_id, now_ts)?;
        }
        Ok(updated)
    }

    /// Updates and persists the agent-reported `available_models` catalog for a connected node.
    pub fn report_node_available_models(
        &self,
        node_id: &str,
        models: Vec<String>,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        let changed = self.nodes.set_node_available_models(node_id, models)?;
        if changed {
            self.persist_node_by_id(node_id, now_ts)?;
        }
        Ok(changed)
    }

    /// Updates and persists the agent-reported `available_service_tiers` catalog for a node.
    pub fn report_node_available_service_tiers(
        &self,
        node_id: &str,
        tiers: Vec<String>,
        now_ts: i64,
    ) -> Result<bool, ErrCode> {
        let changed = self
            .nodes
            .set_node_available_service_tiers(node_id, tiers)?;
        if changed {
            self.persist_node_by_id(node_id, now_ts)?;
        }
        Ok(changed)
    }

    /// Directly executes a Hub-native `khora.*` world tool (used by `/v1/mcp` external CLI adapters
    /// and internal automation) and returns `(result_json, peer_dispatches)`.
    pub fn execute_world_tool(
        &self,
        node_id: &str,
        role: TokenRole,
        active_space_id: Option<&str>,
        tool_id: &str,
        args: &Value,
        now_ts: i64,
    ) -> Result<(Value, Vec<DispatchInstruction>), ErrCode> {
        if role == TokenRole::Node {
            if let Some(rec) = self.nodes.get_node(node_id)?
                && rec.meta.lifecycle_state == LifecycleState::Offboarded
            {
                return Err(ErrCode::NodeNotFound);
            }
            let _ = self.nodes.touch_activity(node_id, now_ts);
        }
        self.execute_world_tool_if_native(
            node_id,
            role,
            active_space_id,
            "mcp",
            tool_id,
            args,
            now_ts,
        )
    }

    /// Tracks recent peer-to-peer handoffs and emits a non-blocking human reminder
    /// (`op=407`, `trajectory_kind="handoff_loop_reminder"`) when rapid back-and-forth
    /// bouncing is detected. Never blocks or rejects the handoff.
    fn observe_peer_handoff(
        &self,
        space_id: &str,
        from_node_id: &str,
        to_node_id: &str,
        now_ts: i64,
    ) -> Value {
        let cutoff = now_ts.saturating_sub(HANDOFF_LOOP_WINDOW_SECS);
        let (recent_space_hops, pair_bounces, is_bidirectional) = {
            let mut guard = self
                .recent_handoffs
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            while let Some(front) = guard.front() {
                if front.ts < cutoff || guard.len() >= 128 {
                    guard.pop_front();
                } else {
                    break;
                }
            }
            guard.push_back(RecentHandoffEdge {
                space_id: space_id.to_string(),
                from_node_id: from_node_id.to_string(),
                to_node_id: to_node_id.to_string(),
                ts: now_ts,
            });
            let mut space_hops = 0usize;
            let mut ab_count = 0usize;
            let mut ba_count = 0usize;
            for edge in guard.iter() {
                if edge.space_id != space_id {
                    continue;
                }
                space_hops += 1;
                if edge.from_node_id == from_node_id && edge.to_node_id == to_node_id {
                    ab_count += 1;
                } else if edge.from_node_id == to_node_id && edge.to_node_id == from_node_id {
                    ba_count += 1;
                }
            }
            (
                space_hops,
                ab_count + ba_count,
                ab_count > 0 && ba_count > 0,
            )
        };

        let decision = self.supervisor.evaluate_handoff(&HandoffObservation {
            space_id: space_id.to_string(),
            from_node_id: from_node_id.to_string(),
            to_node_id: to_node_id.to_string(),
            pair_bounces,
            recent_space_hops,
            is_bidirectional,
            ts: now_ts,
        });
        let should_remind = matches!(decision, SupervisorDecision::RemindHuman { .. });

        let mut human_reminder_sent = false;
        if should_remind {
            let (first, second) = if from_node_id <= to_node_id {
                (from_node_id, to_node_id)
            } else {
                (to_node_id, from_node_id)
            };
            let cooldown_key = format!("{space_id}:{first}:{second}");
            let allow_now = {
                let mut cd = self
                    .handoff_reminder_cooldowns
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let prev = cd.get(&cooldown_key).copied().unwrap_or(i64::MIN);
                if now_ts.saturating_sub(prev) >= HANDOFF_REMINDER_COOLDOWN_SECS {
                    cd.insert(cooldown_key, now_ts);
                    true
                } else {
                    false
                }
            };
            if allow_now {
                human_reminder_sent = true;
                let event_id = self.next_event_id();
                let data = json!({
                    "space_id": space_id,
                    "from_node_id": from_node_id,
                    "to_node_id": to_node_id,
                    "pair_bounces": pair_bounces,
                    "recent_space_hops": recent_space_hops,
                    "window_secs": HANDOFF_LOOP_WINDOW_SECS,
                    "blocked": false,
                });
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: Some(space_id.to_string()),
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "handoff_loop_reminder",
                        "data": data,
                    }),
                    ts: now_ts,
                });
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id,
                        target_node_id: to_node_id.to_string(),
                        trajectory_kind: "handoff_loop_reminder".to_string(),
                        stimulus_kind: None,
                        source_node_id: Some(from_node_id.to_string()),
                        room_id: Some(space_id.to_string()),
                        data,
                    });
            }
        }

        json!({
            "blocked": false,
            "recent_space_hops": recent_space_hops,
            "pair_bounces": pair_bounces,
            "human_reminder_sent": human_reminder_sent,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_world_tool_if_native(
        &self,
        node_id: &str,
        role: TokenRole,
        active_space_id: Option<&str>,
        turn_id: &str,
        tool_id: &str,
        args: &Value,
        now_ts: i64,
    ) -> Result<(Value, Vec<DispatchInstruction>), ErrCode> {
        if role == TokenRole::Node {
            self.enforce_guest_tool_policy(node_id, tool_id, active_space_id, args, now_ts)?;
        }
        match tool_id {
            WORLD_TOOL_HANDOFF => {
                #[derive(Deserialize)]
                struct HandoffArgs {
                    target_node_id: String,
                    #[serde(default)]
                    space_id: Option<String>,
                    content: String,
                }
                let parsed: HandoffArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_node_id = parsed.target_node_id.trim();
                let content = parsed.content.trim();
                if target_node_id.is_empty() || target_node_id == node_id || content.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let target_space_id = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(active_space_id)
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

                let space = self
                    .spaces
                    .get_space(target_space_id)?
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
                if space.gov_policy != GovPolicy::Autonomous {
                    return Err(ErrCode::PermissionDenied);
                }
                if space.space_type != SpaceType::GlobalPublic
                    && !space.member_ids.iter().any(|m| m == node_id)
                {
                    return Err(ErrCode::SpaceNotFoundOrNotMember);
                }

                if self.is_autonomy_paused() {
                    return Ok((
                        json!({
                            "executed_by_hub": false,
                            "suppressed": true,
                            "autonomy_paused": true,
                            "reason": "autonomy_paused",
                            "target_node_id": target_node_id,
                            "space_id": target_space_id,
                        }),
                        Vec::new(),
                    ));
                }

                let dispatch = self.submit_client_input(
                    node_id,
                    ClientInputPayload {
                        space_id: target_space_id.to_string(),
                        target_node_id: Some(target_node_id.to_string()),
                        input_type: 1,
                        content: content.to_string(),
                    },
                    now_ts,
                )?;
                let advisory =
                    self.observe_peer_handoff(target_space_id, node_id, target_node_id, now_ts);
                let val = json!({
                    "executed_by_hub": true,
                    "turn_id": dispatch.payload.turn_id,
                    "target_node_id": dispatch.target_node_id,
                    "space_id": dispatch.payload.space_id,
                    "handoff_advisory": advisory,
                });
                Ok((val, vec![dispatch]))
            }
            WORLD_TOOL_SPACE_POST => {
                #[derive(Deserialize)]
                struct PostArgs {
                    #[serde(default)]
                    space_id: Option<String>,
                    content: String,
                    #[serde(default)]
                    idempotency_key: Option<String>,
                }
                let parsed: PostArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_space_id = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(active_space_id)
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

                let (event_id, idempotent_replay, business_executions) = self
                    .post_space_event_idempotent(
                        node_id,
                        role,
                        target_space_id,
                        Some(turn_id.to_string()),
                        parsed.content,
                        parsed.idempotency_key.as_deref(),
                        now_ts,
                    )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "idempotent_replay": idempotent_replay,
                        "event_id": event_id,
                        "space_id": target_space_id,
                        "business_executions": business_executions,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_MEM_SEARCH => {
                let obj = args.as_object().ok_or(ErrCode::InvalidPayload)?;
                let query = match obj
                    .get("query")
                    .or_else(|| obj.get("q"))
                    .or_else(|| obj.get("keyword"))
                {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(s)) => s.clone(),
                    Some(_) => return Err(ErrCode::InvalidPayload),
                };
                let target_space_id = match obj.get("space_id") {
                    None | Some(Value::Null) => active_space_id.map(str::to_string),
                    Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
                    Some(Value::String(_)) => active_space_id.map(str::to_string),
                    Some(_) => return Err(ErrCode::InvalidPayload),
                };
                let max_tokens = match obj.get("max_tokens") {
                    None | Some(Value::Null) => None,
                    Some(Value::Number(n)) => {
                        let v = n
                            .as_u64()
                            .and_then(|u| u32::try_from(u).ok())
                            .or_else(|| {
                                n.as_f64().and_then(|f| {
                                    if f.is_finite()
                                        && f >= 1.0
                                        && f <= f64::from(u32::MAX)
                                        && f.fract() == 0.0
                                    {
                                        Some(f as u32)
                                    } else {
                                        None
                                    }
                                })
                            })
                            .filter(|v| *v >= 1)
                            .ok_or(ErrCode::InvalidPayload)?;
                        Some(v)
                    }
                    Some(_) => return Err(ErrCode::InvalidPayload),
                };
                let include_cold = match obj.get("include_cold") {
                    None | Some(Value::Null) => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err(ErrCode::InvalidPayload),
                };
                let parse_scope = |val: &Value| -> Result<MemScope, ErrCode> {
                    if let Some(u) = val.as_u64() {
                        let raw = u8::try_from(u).map_err(|_| ErrCode::InvalidPayload)?;
                        return MemScope::try_from(raw);
                    }
                    if let Some(f) = val.as_f64()
                        && f.is_finite()
                        && f.fract() == 0.0
                        && (0.0..=2.0).contains(&f)
                    {
                        return MemScope::try_from(f as u8);
                    }
                    if let Some(s) = val.as_str() {
                        return match s.trim().to_ascii_lowercase().as_str() {
                            "0" | "private" | "self" | "personal" | "node" => Ok(MemScope::Private),
                            "1" | "space" | "space_shared" | "spaceshared" | "shared" | "room" => {
                                Ok(MemScope::SpaceShared)
                            }
                            "2" | "global" | "global_shared" | "globalshared" | "world"
                            | "public" => Ok(MemScope::GlobalShared),
                            _ => Err(ErrCode::InvalidPayload),
                        };
                    }
                    Err(ErrCode::InvalidPayload)
                };
                let mut scopes: Vec<MemScope> = Vec::new();
                match obj.get("scopes").or_else(|| obj.get("scope")) {
                    None | Some(Value::Null) => {}
                    Some(Value::Array(items)) => {
                        for item in items {
                            let sc = parse_scope(item)?;
                            if !scopes.contains(&sc) {
                                scopes.push(sc);
                            }
                        }
                    }
                    Some(Value::String(s))
                        if matches!(s.trim().to_ascii_lowercase().as_str(), "all" | "*") =>
                    {
                        scopes.push(MemScope::Private);
                        if target_space_id.is_some() {
                            scopes.push(MemScope::SpaceShared);
                        }
                        scopes.push(MemScope::GlobalShared);
                    }
                    Some(single) => {
                        scopes.push(parse_scope(single)?);
                    }
                }
                if target_space_id.is_none()
                    && scopes.len() > 1
                    && scopes.contains(&MemScope::SpaceShared)
                {
                    scopes.retain(|s| *s != MemScope::SpaceShared);
                }
                let res = self.handle_mem_search(
                    node_id,
                    role,
                    MemSearchReqPayload {
                        query,
                        scopes,
                        space_id: target_space_id,
                        max_tokens,
                        include_cold,
                    },
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "cards": res.cards,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_MEM_WRITE => {
                #[derive(Deserialize)]
                struct WriteArgs {
                    mem_scope: u8,
                    #[serde(default)]
                    space_id: Option<String>,
                    summary: String,
                    #[serde(default)]
                    entity_ids: Vec<String>,
                    importance: f32,
                }
                let parsed: WriteArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let mem_scope = MemScope::try_from(parsed.mem_scope)?;
                let target_space_id = parsed
                    .space_id
                    .or_else(|| active_space_id.map(str::to_string));
                let res = self.handle_mem_write(
                    node_id,
                    role,
                    MemWriteReqPayload {
                        mem_scope,
                        space_id: target_space_id,
                        summary: parsed.summary,
                        entity_ids: parsed.entity_ids,
                        source_event_ids: Vec::new(),
                        importance: parsed.importance,
                    },
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "card_id": res.card_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SCHEDULE_TASK => {
                #[derive(Deserialize)]
                struct ScheduleArgs {
                    #[serde(default)]
                    owner_node_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    content: String,
                    #[serde(default)]
                    start_at_ts: Option<i64>,
                    #[serde(default)]
                    delay_sec: Option<u64>,
                    #[serde(default)]
                    repeat_interval_sec: u64,
                }
                let parsed: ScheduleArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_space_id = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(active_space_id)
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
                let owner_node_id = parsed
                    .owner_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(node_id);
                let start_at_ts = match (parsed.start_at_ts, parsed.delay_sec) {
                    (Some(ts), _) => ts,
                    (None, Some(delay)) => {
                        let d = i64::try_from(delay).unwrap_or(i64::MAX);
                        now_ts.saturating_add(d)
                    }
                    (None, None) => return Err(ErrCode::InvalidPayload),
                };
                let task = self.create_scheduled_task(
                    node_id,
                    target_space_id,
                    owner_node_id,
                    parsed.content,
                    start_at_ts,
                    parsed.repeat_interval_sec,
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "task_id": task.task_id,
                        "owner_node_id": task.owner_node_id,
                        "created_by": task.created_by,
                        "space_id": task.space_id,
                        "start_at_ts": task.start_at_ts,
                        "repeat_interval_sec": task.repeat_interval_sec,
                        "enabled": task.enabled,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SCHEDULE_LIST => {
                #[derive(Deserialize, Default)]
                struct ScheduleListArgs {
                    #[serde(default)]
                    owner_node_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    include_disabled: bool,
                }
                let parsed: ScheduleListArgs = if args.is_null() {
                    ScheduleListArgs::default()
                } else {
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?
                };
                let owner_filter = parsed
                    .owner_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| if s == "self" { node_id } else { s });
                let space_filter = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let tasks: Vec<Value> = self
                    .list_scheduled_tasks()?
                    .into_iter()
                    .filter(|t| parsed.include_disabled || t.enabled)
                    .filter(|t| owner_filter.is_none_or(|o| t.owner_node_id == o))
                    .filter(|t| space_filter.is_none_or(|sp| t.space_id == sp))
                    .map(|t| {
                        json!({
                            "task_id": t.task_id,
                            "owner_node_id": t.owner_node_id,
                            "created_by": t.created_by,
                            "space_id": t.space_id,
                            "content": t.content,
                            "start_at_ts": t.start_at_ts,
                            "next_in_sec": t.start_at_ts.saturating_sub(now_ts),
                            "repeat_interval_sec": t.repeat_interval_sec,
                            "enabled": t.enabled,
                            "last_run_ts": t.last_run_ts,
                        })
                    })
                    .collect();
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "count": tasks.len(),
                        "tasks": tasks,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SCHEDULE_UPDATE => {
                #[derive(Deserialize)]
                struct ScheduleUpdateArgs {
                    task_id: String,
                    #[serde(default)]
                    enabled: Option<bool>,
                    #[serde(default)]
                    start_at_ts: Option<i64>,
                    #[serde(default)]
                    delay_sec: Option<u64>,
                    #[serde(default)]
                    repeat_interval_sec: Option<u64>,
                    #[serde(default)]
                    content: Option<String>,
                    #[serde(default)]
                    owner_node_id: Option<String>,
                }
                let parsed: ScheduleUpdateArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let updated = self.update_scheduled_task(
                    node_id,
                    role,
                    &parsed.task_id,
                    PatchScheduledTaskBody {
                        enabled: parsed.enabled,
                        start_at_ts: parsed.start_at_ts,
                        delay_sec: parsed.delay_sec,
                        repeat_interval_sec: parsed.repeat_interval_sec,
                        content: parsed.content,
                        owner_node_id: parsed.owner_node_id,
                    },
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "task_id": updated.task_id,
                        "owner_node_id": updated.owner_node_id,
                        "created_by": updated.created_by,
                        "space_id": updated.space_id,
                        "content": updated.content,
                        "start_at_ts": updated.start_at_ts,
                        "repeat_interval_sec": updated.repeat_interval_sec,
                        "enabled": updated.enabled,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SCHEDULE_CANCEL => {
                #[derive(Deserialize)]
                struct ScheduleCancelArgs {
                    task_id: String,
                }
                let parsed: ScheduleCancelArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let deleted =
                    self.cancel_scheduled_task_authorized(node_id, role, &parsed.task_id)?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "task_id": parsed.task_id.trim(),
                        "cancelled": deleted,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_WORLD_OBSERVE => {
                #[derive(Deserialize, Default)]
                struct ObserveArgs {
                    #[serde(default)]
                    space_id: Option<String>,
                }
                let parsed: ObserveArgs = if args.is_null() {
                    ObserveArgs::default()
                } else {
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?
                };
                let self_record = match self.nodes.get_node(node_id)? {
                    Some(rec) => Some(rec),
                    None if role == TokenRole::Admin => None,
                    None => return Err(ErrCode::NodeNotFound),
                };
                let all_records = self.nodes.list_node_records()?;
                let relations: HashMap<String, RelationImpression> = self
                    .list_relations(node_id)?
                    .into_iter()
                    .map(|r| (r.target_node_id.clone(), r))
                    .collect();

                let mut record_map = HashMap::with_capacity(all_records.len());
                let mut observed_nodes = Vec::with_capacity(all_records.len());
                for rec in all_records {
                    let is_idle =
                        rec.meta.lifecycle_state == LifecycleState::Idle && rec.schedulable;
                    let rel = relations.get(&rec.meta.node_id);
                    let my_impression = rel.map(|r| {
                        json!({
                            "affinity": r.affinity,
                            "note": r.note,
                        })
                    });
                    observed_nodes.push(json!({
                        "node_id": rec.meta.node_id,
                        "lifecycle_state": rec.meta.lifecycle_state as u8,
                        "reason_code": rec.meta.reason_code as u16,
                        "is_idle": is_idle,
                        "active_model": rec
                            .meta
                            .runtime_control
                            .as_ref()
                            .and_then(|rc| rc.active_model.as_deref().or(rc.model_override.as_deref())),
                        "essence": rec.meta.core_payload.essence,
                        "capability_note": rec.meta.capability_note,
                        "local_tools": rec.local_tools,
                        "my_impression": my_impression,
                    }));
                    record_map.insert(rec.meta.node_id.clone(), rec);
                }

                let filter_space = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                let mut current_spaces = Vec::new();
                let mut observed_spaces = Vec::new();
                for sp in self.spaces.list_spaces()? {
                    if sp.member_ids.iter().any(|m| m == node_id) {
                        current_spaces.push(sp.space_id.clone());
                    }
                    if let Some(wanted) = filter_space
                        && sp.space_id != wanted
                    {
                        continue;
                    }
                    let members: Vec<Value> = sp
                        .member_ids
                        .iter()
                        .map(|mid| {
                            let rec = record_map.get(mid);
                            let state_code = rec.map_or(LifecycleState::Offline as u8, |r| {
                                r.meta.lifecycle_state as u8
                            });
                            let reason_code = rec
                                .map_or(ReasonCode::Normal as u16, |r| r.meta.reason_code as u16);
                            let is_idle = rec.is_some_and(|r| {
                                r.meta.lifecycle_state == LifecycleState::Idle && r.schedulable
                            });
                            let essence = rec
                                .map(|r| r.meta.core_payload.essence.clone())
                                .unwrap_or_default();
                            let capability_note = rec.and_then(|r| r.meta.capability_note.clone());
                            let local_tools =
                                rec.map(|r| r.local_tools.clone()).unwrap_or_default();
                            let rel = relations.get(mid);
                            let my_impression = rel.map(|r| {
                                json!({
                                    "affinity": r.affinity,
                                    "note": r.note,
                                })
                            });
                            json!({
                                "node_id": mid,
                                "lifecycle_state": state_code,
                                "reason_code": reason_code,
                                "is_idle": is_idle,
                                "essence": essence,
                                "capability_note": capability_note,
                                "local_tools": local_tools,
                                "my_impression": my_impression,
                                "relation_affinity": rel.map(|r| r.affinity),
                                "relation_impression": rel.map(|r| r.note.clone()),
                            })
                        })
                        .collect();
                    observed_spaces.push(json!({
                        "space_id": sp.space_id,
                        "space_type": sp.space_type as u8,
                        "gov_policy": sp.gov_policy as u8,
                        "stage_hint": sp.stage_hint,
                        "member_ids": sp.member_ids,
                        "members": members,
                    }));
                }

                let upcoming_schedules: Vec<Value> = self
                    .list_scheduled_tasks()?
                    .into_iter()
                    .filter(|t| t.enabled && t.owner_node_id == node_id)
                    .map(|t| {
                        json!({
                            "task_id": t.task_id,
                            "space_id": t.space_id,
                            "start_at_ts": t.start_at_ts,
                            "repeat_interval_sec": t.repeat_interval_sec,
                            "content": t.content,
                        })
                    })
                    .collect();

                let self_state = self_record
                    .as_ref()
                    .map_or(LifecycleState::Idle as u8, |r| r.meta.lifecycle_state as u8);
                let self_metrics = self_record
                    .as_ref()
                    .map(|r| r.meta.metrics.clone())
                    .unwrap_or_default();

                let (world_id, zones, available_actions) =
                    match self.get_ext_doc(WORLD_MANIFEST_EXT_NS, "default") {
                        Ok(doc) => {
                            let wid = doc
                                .data
                                .get("world_id")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            let zs = doc
                                .data
                                .get("zones")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            let acts = doc
                                .data
                                .get("actions")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            (wid, zs, acts)
                        }
                        Err(_) => (None, Vec::new(), Vec::new()),
                    };

                let (zone_by_node, my_zone_id) =
                    match self.get_ext_doc(WORLD_PLACEMENT_EXT_NS, "default") {
                        Ok(doc) => {
                            let zmap = doc
                                .data
                                .get("zone_by_node")
                                .cloned()
                                .unwrap_or_else(|| json!({}));
                            let mine = zmap
                                .get(node_id)
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            (zmap, mine)
                        }
                        Err(_) => (json!({}), None),
                    };

                let world_objects = self
                    .get_ext_doc(WORLD_OBJECTS_EXT_NS, "default")
                    .ok()
                    .and_then(|doc| doc.data.get("objects").and_then(Value::as_array).cloned())
                    .unwrap_or_default();

                let available_skills: Vec<Value> = self
                    .list_ext_docs(WORLD_SKILLS_EXT_NS)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|doc| self.is_skill_visible_to(&doc.data, node_id, role, &current_spaces))
                    .take(16)
                    .map(|doc| {
                        json!({
                            "skill_id": doc.key,
                            "title": doc.data.get("title").cloned().unwrap_or(Value::Null),
                            "trigger_when": doc.data.get("trigger_when").cloned().unwrap_or(Value::Null),
                            "tags": doc.data.get("tags").cloned().unwrap_or_else(|| json!([])),
                            "author_node_id": doc.data.get("author_node_id").cloned().unwrap_or(Value::Null),
                            "scope": doc.data.get("scope").cloned().unwrap_or_else(|| json!("global")),
                            "space_id": doc.data.get("space_id").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect();

                let mut shared_artifacts: Vec<Value> = self
                    .list_ext_docs(WORLD_ARTIFACTS_EXT_NS)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|doc| {
                        let maintainers = self.build_artifact_maintainers(&doc.data);
                        json!({
                            "artifact_id": doc.key,
                            "title": doc.data.get("title").cloned().unwrap_or(Value::Null),
                            "version": doc.data.get("version").cloned().unwrap_or(json!(1)),
                            "goal_id": doc.data.get("goal_id").cloned().unwrap_or(Value::Null),
                            "tags": doc.data.get("tags").cloned().unwrap_or_else(|| json!([])),
                            "created_by": doc.data.get("created_by").or_else(|| doc.data.get("author_node_id")).cloned().unwrap_or(Value::Null),
                            "last_updated_by": doc.data.get("last_updated_by").or_else(|| doc.data.get("author_node_id")).cloned().unwrap_or(Value::Null),
                            "maintainers": maintainers,
                            "updated_at": doc.data.get("updated_at").cloned().unwrap_or(json!(0)),
                        })
                    })
                    .collect();
                shared_artifacts.sort_by(|a, b| {
                    let ta = a.get("updated_at").and_then(Value::as_i64).unwrap_or(0);
                    let tb = b.get("updated_at").and_then(Value::as_i64).unwrap_or(0);
                    tb.cmp(&ta)
                });
                shared_artifacts.truncate(16);

                Ok((
                    json!({
                        "executed_by_hub": true,
                        "now_ts": now_ts,
                        "self_node_id": node_id,
                        "self_state": self_state,
                        "self_metrics": self_metrics,
                        "world_id": world_id,
                        "my_zone_id": my_zone_id,
                        "zones": zones,
                        "zone_by_node": zone_by_node,
                        "available_actions": available_actions,
                        "world_objects": world_objects,
                        "available_skills": available_skills,
                        "shared_artifacts": shared_artifacts,
                        "current_spaces": current_spaces,
                        "nodes": observed_nodes,
                        "spaces": observed_spaces,
                        "upcoming_schedules": upcoming_schedules,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_CONVENE_MEETING => {
                #[derive(Deserialize)]
                struct ConveneMeetingArgs {
                    #[serde(default)]
                    space_id: Option<String>,
                    topic: String,
                    #[serde(default)]
                    participant_ids: Vec<String>,
                    #[serde(default)]
                    agenda: Option<String>,
                    #[serde(default)]
                    standards: Option<String>,
                }
                let parsed: ConveneMeetingArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let topic = parsed.topic.trim();
                if topic.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let agenda = parsed
                    .agenda
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let standards = parsed
                    .standards
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                let target_space_id = if let Some(explicit_sid) = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if self.spaces.get_space(explicit_sid)?.is_none() {
                        self.create_space(Space {
                            space_id: explicit_sid.to_string(),
                            space_type: SpaceType::DynamicGroup,
                            gov_policy: GovPolicy::Autonomous,
                            member_ids: Vec::new(),
                            shared_mem_scope_id: format!("mem_{explicit_sid}"),
                            stage_hint: Some(format!("meeting:{topic}")),
                            max_turns: 40,
                            token_budget_cap: 120_000,
                            on_close_archive_mode: 0,
                        })?;
                    }
                    explicit_sid.to_string()
                } else {
                    let all_spaces = self.spaces.list_spaces()?;
                    if let Some(team) = all_spaces
                        .iter()
                        .find(|s| {
                            s.space_id == "sp_team" && s.space_type == SpaceType::DynamicGroup
                        })
                        .or_else(|| {
                            all_spaces
                                .iter()
                                .find(|s| s.space_type == SpaceType::DynamicGroup)
                        })
                    {
                        team.space_id.clone()
                    } else {
                        let seq = self.meeting_seq.fetch_add(1, Ordering::Relaxed);
                        let generated = format!("sp_meeting_{seq}");
                        self.create_space(Space {
                            space_id: generated.clone(),
                            space_type: SpaceType::DynamicGroup,
                            gov_policy: GovPolicy::Autonomous,
                            member_ids: Vec::new(),
                            shared_mem_scope_id: format!("mem_{generated}"),
                            stage_hint: Some(format!("meeting:{topic}")),
                            max_turns: 40,
                            token_budget_cap: 120_000,
                            on_close_archive_mode: 0,
                        })?;
                        generated
                    }
                };

                let mut joined_ids: Vec<String> = Vec::new();
                let mut seen_joined: HashSet<String> = HashSet::new();
                if role == TokenRole::Node
                    || self
                        .nodes
                        .get_node(node_id)?
                        .is_some_and(|r| r.meta.lifecycle_state != LifecycleState::Offboarded)
                {
                    self.join_space(&target_space_id, node_id)?;
                    if seen_joined.insert(node_id.to_string()) {
                        joined_ids.push(node_id.to_string());
                    }
                }

                let mut busy_ids: Vec<String> = Vec::new();
                let mut dispatch_targets: Vec<String> = Vec::new();
                let mut seen_participants: HashSet<String> = HashSet::new();
                for raw_pid in &parsed.participant_ids {
                    let pid = raw_pid.trim();
                    if pid.is_empty()
                        || pid == node_id
                        || !seen_participants.insert(pid.to_string())
                    {
                        continue;
                    }
                    let Some(rec) = self.nodes.get_node(pid)? else {
                        continue;
                    };
                    if rec.meta.lifecycle_state == LifecycleState::Offboarded {
                        continue;
                    }
                    self.join_space(&target_space_id, pid)?;
                    if seen_joined.insert(pid.to_string()) {
                        joined_ids.push(pid.to_string());
                    }
                    let is_idle_ready =
                        rec.meta.lifecycle_state == LifecycleState::Idle && rec.schedulable;
                    let is_wakeable_sleeping = rec.meta.lifecycle_state == LifecycleState::Sleeping
                        && rec.quota_ratio > 0.0
                        && rec.meta.reason_code != ReasonCode::QuotaExhausted;
                    if is_idle_ready || is_wakeable_sleeping {
                        dispatch_targets.push(pid.to_string());
                    } else {
                        busy_ids.push(pid.to_string());
                    }
                }

                let brief = json!({
                    "world_rule": "meeting_convened",
                    "convened_by": node_id,
                    "space_id": target_space_id,
                    "topic": topic,
                    "participants": joined_ids,
                    "agenda": agenda,
                    "standards": standards,
                });
                let brief_str = brief.to_string();

                self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: Some(target_space_id.clone()),
                    actor_id: node_id.to_string(),
                    op: OpCode::SpaceMemberBroadcast,
                    payload: brief,
                    ts: now_ts,
                })?;

                let autonomy_paused = self.is_autonomy_paused();
                let mut dispatches = Vec::new();
                if !autonomy_paused {
                    for pid in dispatch_targets {
                        match self.submit_client_input(
                            node_id,
                            ClientInputPayload {
                                space_id: target_space_id.clone(),
                                target_node_id: Some(pid.clone()),
                                input_type: 1,
                                content: brief_str.clone(),
                            },
                            now_ts,
                        ) {
                            Ok(dispatch) => dispatches.push(dispatch),
                            Err(ErrCode::MaxTurnsExceeded | ErrCode::TokenBudgetExceeded) => break,
                            Err(ErrCode::NodeUnavailable) => {
                                if !busy_ids.contains(&pid) {
                                    busy_ids.push(pid);
                                }
                            }
                            Err(err) => return Err(err),
                        }
                    }
                }

                Ok((
                    json!({
                        "executed_by_hub": true,
                        "space_id": target_space_id,
                        "topic": topic,
                        "joined_ids": joined_ids,
                        "busy_ids": busy_ids,
                        "dispatched_count": dispatches.len(),
                        "autonomy_paused": autonomy_paused,
                    }),
                    dispatches,
                ))
            }
            WORLD_TOOL_DISMISS_MEETING => {
                #[derive(Deserialize)]
                struct DismissMeetingArgs {
                    space_id: String,
                    #[serde(default)]
                    participant_ids: Option<Vec<String>>,
                    #[serde(default)]
                    dismiss_all: bool,
                    #[serde(default)]
                    summary: Option<String>,
                }
                let parsed: DismissMeetingArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_space_id = parsed.space_id.trim();
                if target_space_id.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let space = self
                    .spaces
                    .get_space(target_space_id)?
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

                let archived_card_id = if let Some(summary) = parsed
                    .summary
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let res = self.handle_mem_write(
                        node_id,
                        role,
                        MemWriteReqPayload {
                            mem_scope: MemScope::SpaceShared,
                            space_id: Some(target_space_id.to_string()),
                            summary: summary.to_string(),
                            entity_ids: vec![
                                target_space_id.to_string(),
                                "meeting_summary".to_string(),
                            ],
                            source_event_ids: Vec::new(),
                            importance: 0.85,
                        },
                        now_ts,
                    )?;
                    Some(res.card_id)
                } else {
                    None
                };

                let mut targets: Vec<String> = Vec::new();
                let mut seen: HashSet<String> = HashSet::new();
                if parsed.dismiss_all {
                    for mid in &space.member_ids {
                        if seen.insert(mid.clone()) {
                            targets.push(mid.clone());
                        }
                    }
                } else {
                    if space.member_ids.iter().any(|m| m == node_id)
                        && seen.insert(node_id.to_string())
                    {
                        targets.push(node_id.to_string());
                    }
                    if let Some(explicit_ids) = parsed.participant_ids {
                        for raw_pid in explicit_ids {
                            let pid = raw_pid.trim();
                            if !pid.is_empty()
                                && space.member_ids.iter().any(|m| m == pid)
                                && seen.insert(pid.to_string())
                            {
                                targets.push(pid.to_string());
                            }
                        }
                    }
                }

                let mut left_ids = Vec::with_capacity(targets.len());
                for pid in targets {
                    self.leave_space(target_space_id, &pid)?;
                    left_ids.push(pid);
                }

                Ok((
                    json!({
                        "executed_by_hub": true,
                        "space_id": target_space_id,
                        "left_ids": left_ids,
                        "archived_card_id": archived_card_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_MOVE_SPACE => {
                #[derive(Deserialize)]
                struct MoveSpaceArgs {
                    target_space_id: String,
                    #[serde(default)]
                    leave_space_id: Option<String>,
                    #[serde(default)]
                    stay_in_current: bool,
                }
                let parsed: MoveSpaceArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_space_id = parsed.target_space_id.trim();
                if target_space_id.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }

                // Join target space first so Exclusive space rejection never strands the citizen.
                self.join_space(target_space_id, node_id)?;

                let leave_candidate = parsed
                    .leave_space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        if parsed.stay_in_current {
                            None
                        } else {
                            active_space_id.map(str::to_string)
                        }
                    });

                let mut left_space_id: Option<String> = None;
                if let Some(leave_id) = leave_candidate
                    && leave_id != target_space_id
                {
                    let _ = self.leave_space(&leave_id, node_id);
                    left_space_id = Some(leave_id);
                }

                let target_space = self
                    .spaces
                    .get_space(target_space_id)?
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
                let co_located: Vec<String> = target_space
                    .member_ids
                    .into_iter()
                    .filter(|m| m != node_id)
                    .collect();

                Ok((
                    json!({
                        "executed_by_hub": true,
                        "left_space_id": left_space_id,
                        "joined_space_id": target_space_id,
                        "co_located_members": co_located,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SPEAK => {
                #[derive(Deserialize)]
                struct SpeakArgs {
                    #[serde(default)]
                    space_id: Option<String>,
                    content: String,
                    #[serde(default)]
                    mention_node_id: Option<String>,
                    #[serde(default)]
                    mention_node_ids: Vec<String>,
                    #[serde(default)]
                    expect_reply: Option<bool>,
                    #[serde(default)]
                    idempotency_key: Option<String>,
                }
                let parsed: SpeakArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let content = parsed.content.trim();
                if content.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let target_space_id = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(active_space_id)
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;

                let space = self
                    .spaces
                    .get_space(target_space_id)?
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
                if space.space_type != SpaceType::GlobalPublic
                    && !space.member_ids.iter().any(|m| m == node_id)
                {
                    return Err(ErrCode::SpaceNotFoundOrNotMember);
                }

                let mut explicit_mentions: Vec<String> = Vec::new();
                if let Some(m) = parsed
                    .mention_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    explicit_mentions.push(m.to_string());
                }
                for m in &parsed.mention_node_ids {
                    let trimmed = m.trim();
                    if !trimmed.is_empty() && !explicit_mentions.iter().any(|x| x == trimmed) {
                        explicit_mentions.push(trimmed.to_string());
                    }
                }

                // Auto-detect peer names/IDs explicitly addressed in `content` (e.g. "DeepSeek, Gemini, hi!")
                // when the caller did not pass `mention_node_id(s)` and did not set `expect_reply: false`.
                let mut auto_detected_mentions: Vec<String> = Vec::new();
                if explicit_mentions.is_empty() && parsed.expect_reply != Some(false) {
                    let content_lower = content.to_ascii_lowercase();
                    let candidate_nodes: Vec<String> =
                        if space.space_type == SpaceType::GlobalPublic {
                            self.list_nodes()?
                                .into_iter()
                                .filter(|n| {
                                    n.node_id != node_id
                                        && n.lifecycle_state != LifecycleState::Offboarded
                                        && self.nodes.check_dispatch_target(&n.node_id).is_ok()
                                })
                                .map(|n| n.node_id)
                                .collect()
                        } else {
                            space
                                .member_ids
                                .iter()
                                .filter(|mid| {
                                    mid.as_str() != node_id
                                        && self.nodes.check_dispatch_target(mid).is_ok()
                                })
                                .cloned()
                                .collect()
                        };
                    for cid in candidate_nodes {
                        let cid_lower = cid.to_ascii_lowercase();
                        let mut matched = content_lower.contains(&cid_lower);
                        if !matched {
                            for token in cid_lower.split(['_', '-']) {
                                if token.len() >= 4
                                    && token != "node"
                                    && token != "agent"
                                    && token != "host"
                                    && content_lower.contains(token)
                                {
                                    matched = true;
                                    break;
                                }
                            }
                        }
                        if matched && !auto_detected_mentions.iter().any(|x| x == &cid) {
                            auto_detected_mentions.push(cid);
                            if auto_detected_mentions.len() >= 3 {
                                break;
                            }
                        }
                    }
                }

                let has_any_mention =
                    !explicit_mentions.is_empty() || !auto_detected_mentions.is_empty();
                let should_reply = parsed.expect_reply.unwrap_or(has_any_mention);
                let is_auto_mention_only =
                    explicit_mentions.is_empty() && !auto_detected_mentions.is_empty();
                let autonomy_paused = self.is_autonomy_paused();

                // Validate reply governance and explicit mention targets BEFORE reserving side
                // effects or writing any space event.
                let chosen_peers: Vec<String> = if should_reply && !autonomy_paused {
                    let direct_public_mention =
                        space.space_type == SpaceType::GlobalPublic && has_any_mention;
                    if space.gov_policy != GovPolicy::Autonomous
                        && !direct_public_mention
                        && space.space_type != SpaceType::GlobalPublic
                    {
                        return Err(ErrCode::PermissionDenied);
                    }
                    if !explicit_mentions.is_empty() {
                        let mut out = Vec::new();
                        for target in explicit_mentions {
                            if target == node_id {
                                return Err(ErrCode::InvalidPayload);
                            }
                            if space.space_type != SpaceType::GlobalPublic
                                && !space.member_ids.iter().any(|m| m == &target)
                            {
                                return Err(ErrCode::SpaceNotFoundOrNotMember);
                            }
                            out.push(target);
                        }
                        out
                    } else if !auto_detected_mentions.is_empty() {
                        auto_detected_mentions
                    } else {
                        let rels: HashMap<String, f32> = self
                            .list_relations(node_id)?
                            .into_iter()
                            .map(|r| (r.target_node_id, r.affinity))
                            .collect();
                        let mut best_peer: Option<(f32, String)> = None;
                        for mid in &space.member_ids {
                            if mid == node_id {
                                continue;
                            }
                            if self.nodes.check_dispatch_target(mid).is_ok() {
                                let aff = rels.get(mid).copied().unwrap_or(0.0);
                                let take = match &best_peer {
                                    None => true,
                                    Some((best_aff, best_id)) => {
                                        aff > *best_aff
                                            || ((aff - *best_aff).abs() < f32::EPSILON
                                                && mid < best_id)
                                    }
                                };
                                if take {
                                    best_peer = Some((aff, mid.clone()));
                                }
                            }
                        }
                        best_peer.into_iter().map(|(_, id)| id).collect()
                    }
                } else {
                    Vec::new()
                };

                let idem_key = parsed
                    .idempotency_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let _idem_guard = if idem_key.is_some() {
                    Some(
                        self.idempotent_post_lock
                            .lock()
                            .map_err(|_| ErrCode::InternalError)?,
                    )
                } else {
                    None
                };
                if let Some(ref key) = idem_key {
                    let reserve = self.reserve_side_effect(
                        &SideEffectReserveRequest {
                            idempotency_key: key.clone(),
                            operation: "khora_speak".to_string(),
                            node_id: node_id.to_string(),
                            turn_id: Some(turn_id.to_string()),
                            space_id: Some(target_space_id.to_string()),
                            payload: json!({
                                "space_id": target_space_id,
                                "content": content,
                                "mention_node_id": parsed.mention_node_id,
                                "mention_node_ids": parsed.mention_node_ids,
                                "expect_reply": parsed.expect_reply,
                            }),
                            safety: RetrySafety::Idempotent,
                        },
                        now_ts,
                    )?;
                    match reserve {
                        SideEffectReserveOutcome::ReplayedCommitted { record } => {
                            let mut val = record.result.unwrap_or_else(|| {
                                json!({
                                    "executed_by_hub": true,
                                    "event_id": record.external_ref,
                                    "space_id": target_space_id,
                                })
                            });
                            if let Some(obj) = val.as_object_mut() {
                                obj.insert("idempotent_replay".to_string(), json!(true));
                                obj.insert(
                                    "business_executions".to_string(),
                                    json!(record.business_executions),
                                );
                            }
                            return Ok((val, Vec::new()));
                        }
                        SideEffectReserveOutcome::FrozenPendingHumanVerification { .. } => {
                            return Err(ErrCode::ApprovalPending);
                        }
                        SideEffectReserveOutcome::InFlightConflict { .. } => {
                            return Err(ErrCode::NodeUnavailable);
                        }
                        SideEffectReserveOutcome::ProceedExecute { .. } => {}
                    }
                }

                let event_id = self.next_event_id();
                let stream_payload = TurnStreamPayload {
                    turn_id: turn_id.to_string(),
                    space_id: target_space_id.to_string(),
                    node_id: node_id.to_string(),
                    event_kind: StreamEventKind::Done,
                    phase_code: PhaseCode::OutputDelta,
                    status_code: Some(0),
                    delta: content.to_string(),
                    usage: None,
                };
                let log_payload =
                    serde_json::to_value(&stream_payload).map_err(|_| ErrCode::InternalError)?;
                let event_record = EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: Some(target_space_id.to_string()),
                    actor_id: node_id.to_string(),
                    op: OpCode::TurnStreamBroadcast,
                    payload: log_payload,
                    ts: now_ts,
                };

                let mut staged_peers: Vec<StagedPeerClientInput> = Vec::new();
                let mut dispatched_to: Option<String> = None;
                let mut dispatched_peers: Vec<String> = Vec::new();
                let mut reply_turn_id: Option<String> = None;

                for peer_id in chosen_peers {
                    match self.stage_peer_client_input(
                        node_id,
                        target_space_id,
                        &peer_id,
                        1,
                        content,
                        now_ts,
                    ) {
                        Ok(mut staged) => {
                            if is_auto_mention_only {
                                let no_loop_hint = "peer_chat_reply: reply concisely in 1-2 sentences; do not call khora_speak with expect_reply=true unless further collaboration is needed";
                                staged.dispatch.payload.stage_hint =
                                    Some(match staged.dispatch.payload.stage_hint.take() {
                                        Some(existing) if !existing.trim().is_empty() => {
                                            format!("{no_loop_hint} | {existing}")
                                        }
                                        _ => no_loop_hint.to_string(),
                                    });
                            }
                            if dispatched_to.is_none() {
                                dispatched_to = Some(peer_id.clone());
                                reply_turn_id = Some(staged.dispatch.payload.turn_id.clone());
                            }
                            dispatched_peers.push(peer_id);
                            staged_peers.push(staged);
                        }
                        Err(err) => {
                            // Only fail hard if an explicit single mention failed; auto-detected
                            // secondary peers that are busy/offline are skipped gracefully.
                            if !is_auto_mention_only && dispatched_peers.is_empty() {
                                for st in &staged_peers {
                                    let _ = self.nodes.force_cancel_single_turn(
                                        &st.dispatch.target_node_id,
                                        &st.dispatch.payload.turn_id,
                                        now_ts,
                                    );
                                }
                                if let Some(ref key) = idem_key {
                                    let _ = self.mark_side_effect_unknown(
                                        key,
                                        "khora_speak_peer_dispatch_failed",
                                        now_ts,
                                    );
                                }
                                return Err(err);
                            }
                        }
                    }
                }

                let result_val = json!({
                    "executed_by_hub": true,
                    "idempotent_replay": false,
                    "event_id": event_id,
                    "space_id": target_space_id,
                    "dispatched_to": dispatched_to,
                    "dispatched_peers": dispatched_peers,
                    "reply_turn_id": reply_turn_id,
                    "autonomy_paused": autonomy_paused,
                });

                let mut events_to_commit: Vec<EventLogRecord> =
                    Vec::with_capacity(staged_peers.len() * 2 + 1);
                for st in &staged_peers {
                    if let Some((ref wake_ev, _)) = st.wake_event {
                        events_to_commit.push(wake_ev.clone());
                    }
                    events_to_commit.push(st.client_input_event.clone());
                }
                events_to_commit.push(event_record);

                let (prev_receipts, prev_in_flight, prev_keys) =
                    self.reliability.snapshot_turns_and_receipts();
                let prev_effects = self.reliability.snapshot_side_effects();

                let mut peer_turns_state: Option<(
                    Vec<PersistedInFlightTurn>,
                    HashMap<String, DispatchKeyRecord>,
                    u64,
                )> = None;
                for st in &staged_peers {
                    match self.reliability.record_in_flight(st.in_flight.clone()) {
                        Ok((inf, keys)) => {
                            let next_seq = peer_turns_state
                                .as_ref()
                                .map_or(st.next_turn_seq, |(_, _, cur)| {
                                    (*cur).max(st.next_turn_seq)
                                });
                            peer_turns_state = Some((inf, keys, next_seq));
                        }
                        Err(err) => {
                            self.reliability.restore_turns_and_receipts(
                                prev_receipts,
                                prev_in_flight,
                                prev_keys,
                            );
                            for s in &staged_peers {
                                let _ = self.nodes.force_cancel_single_turn(
                                    &s.dispatch.target_node_id,
                                    &s.dispatch.payload.turn_id,
                                    now_ts,
                                );
                            }
                            if let Some(ref key) = idem_key {
                                let _ = self.mark_side_effect_unknown(
                                    key,
                                    "khora_speak_peer_record_failed",
                                    now_ts,
                                );
                            }
                            return Err(err);
                        }
                    }
                }

                let effects_snapshot_opt = if let Some(ref key) = idem_key {
                    match self.reliability.commit_side_effect(
                        key,
                        Some(event_id.clone()),
                        result_val.clone(),
                        now_ts,
                    ) {
                        Ok((_, snapshot)) => Some(snapshot),
                        Err(err) => {
                            self.reliability.restore_side_effects(prev_effects);
                            self.reliability.restore_turns_and_receipts(
                                prev_receipts,
                                prev_in_flight,
                                prev_keys,
                            );
                            for s in &staged_peers {
                                let _ = self.nodes.force_cancel_single_turn(
                                    &s.dispatch.target_node_id,
                                    &s.dispatch.payload.turn_id,
                                    now_ts,
                                );
                            }
                            return Err(err);
                        }
                    }
                } else {
                    None
                };

                let turn_seq_doc = peer_turns_state.as_ref().map(
                    |(_, _, next_seq)| json!({ "next_turn_seq": next_seq, "updated_at": now_ts }),
                );
                let turns_doc = peer_turns_state
                    .as_ref()
                    .map(|(inf, _, _)| json!({ "turns": inf, "updated_at": now_ts }));
                let keys_doc = peer_turns_state
                    .as_ref()
                    .map(|(_, keys, _)| json!({ "keys": keys, "updated_at": now_ts }));
                let ledger_doc = effects_snapshot_opt
                    .as_ref()
                    .map(|records| json!({ "records": records, "updated_at": now_ts }));

                let mut docs_to_commit: Vec<(&str, &str, &Value)> = Vec::new();
                if let Some(ref doc) = turn_seq_doc {
                    docs_to_commit.push((RELIABILITY_EXT_NS, TURN_SEQ_EXT_KEY, doc));
                }
                if let Some(ref doc) = turns_doc {
                    docs_to_commit.push((RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY, doc));
                }
                if let Some(ref doc) = keys_doc {
                    docs_to_commit.push((RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY, doc));
                }
                if let Some(ref doc) = ledger_doc {
                    docs_to_commit.push((SIDE_EFFECTS_EXT_NS, SIDE_EFFECTS_LEDGER_KEY, doc));
                }

                if let Err(err) = self.append_events_and_put_internal_ext_docs(
                    &events_to_commit,
                    &docs_to_commit,
                    now_ts,
                ) {
                    self.reliability.restore_side_effects(prev_effects);
                    self.reliability.restore_turns_and_receipts(
                        prev_receipts,
                        prev_in_flight,
                        prev_keys,
                    );
                    for st in &staged_peers {
                        let _ = self.nodes.force_cancel_single_turn(
                            &st.dispatch.target_node_id,
                            &st.dispatch.payload.turn_id,
                            now_ts,
                        );
                    }
                    if let Some(ref key) = idem_key {
                        let _ = self.mark_side_effect_unknown(
                            key,
                            "khora_speak_atomic_commit_aborted",
                            now_ts,
                        );
                    }
                    return Err(err);
                }

                let mut dispatches = Vec::with_capacity(staged_peers.len());
                for st in staged_peers {
                    if !st.recalled_skill_ids.is_empty()
                        && let Ok(mut guard) = self.recalled_skills_by_turn.lock()
                    {
                        guard.insert(st.dispatch.payload.turn_id.clone(), st.recalled_skill_ids);
                    }
                    self.execution.on_turn_dispatched(
                        &st.dispatch.target_node_id,
                        &st.dispatch.payload.turn_id,
                        now_ts,
                    );
                    let _ = self.observe_peer_handoff(
                        target_space_id,
                        node_id,
                        &st.dispatch.target_node_id,
                        now_ts,
                    );
                    if let Some((_, wake_change)) = st.wake_event {
                        self.events.publish_node_state(wake_change);
                    }
                    dispatches.push(st.dispatch);
                }
                self.events.publish_turn_stream(stream_payload);
                Ok((result_val, dispatches))
            }
            WORLD_TOOL_UPDATE_RELATION => {
                #[derive(Deserialize)]
                struct UpdateRelationArgs {
                    target_node_id: String,
                    impression: String,
                    #[serde(default)]
                    affinity: Option<f32>,
                    #[serde(default)]
                    affinity_delta: Option<f32>,
                }
                let parsed: UpdateRelationArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_id = parsed.target_node_id.trim();
                let impression = parsed.impression.trim();
                if target_id.is_empty() || target_id == node_id || impression.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let current = self
                    .list_relations(node_id)?
                    .into_iter()
                    .find(|r| r.target_node_id == target_id)
                    .map_or(0.0_f32, |r| r.affinity);
                let next_affinity = match (parsed.affinity, parsed.affinity_delta) {
                    (Some(a), _) => {
                        if !a.is_finite() {
                            return Err(ErrCode::InvalidPayload);
                        }
                        a.clamp(-1.0, 1.0)
                    }
                    (None, Some(d)) => {
                        if !d.is_finite() {
                            return Err(ErrCode::InvalidPayload);
                        }
                        (current + d.clamp(-0.5, 0.5)).clamp(-1.0, 1.0)
                    }
                    (None, None) => current,
                };
                let saved = self.upsert_relation(
                    node_id,
                    target_id,
                    RelationUpsertBody {
                        affinity: next_affinity,
                        note: impression.to_string(),
                    },
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "target_node_id": saved.target_node_id,
                        "affinity": saved.affinity,
                        "impression": saved.note,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_GOAL_CREATE => {
                #[derive(Deserialize)]
                struct GoalCreateArgs {
                    #[serde(default)]
                    goal_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    objective: String,
                    #[serde(default)]
                    acceptance_criteria: Option<String>,
                    #[serde(default)]
                    max_retries: Option<u8>,
                }
                let parsed: GoalCreateArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let target_space_id = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(active_space_id)
                    .ok_or(ErrCode::SpaceNotFoundOrNotMember)?;
                let goal = self.create_goal(
                    node_id,
                    CreateGoalBody {
                        goal_id: parsed.goal_id,
                        space_id: target_space_id.to_string(),
                        objective: parsed.objective,
                        acceptance_criteria: parsed.acceptance_criteria,
                        max_retries: parsed.max_retries,
                    },
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "goal": goal,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_GOAL_ADD_SUBTASK => {
                #[derive(Deserialize)]
                struct GoalAddSubtaskArgs {
                    goal_id: String,
                    #[serde(default)]
                    subtask_id: Option<String>,
                    #[serde(default)]
                    owner_node_id: Option<String>,
                    #[serde(default)]
                    verifier_node_id: Option<String>,
                    #[serde(default)]
                    depends_on: Vec<String>,
                    #[serde(default)]
                    required_caps: Vec<String>,
                    #[serde(default)]
                    resource_locks: Vec<String>,
                    #[serde(default)]
                    reasoning_effort: Option<ReasoningEffort>,
                    content: String,
                    #[serde(default)]
                    max_retries: Option<u8>,
                }
                let parsed: GoalAddSubtaskArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let (subtask, sweep) = self.add_subtask(
                    parsed.goal_id.trim(),
                    CreateSubtaskBody {
                        subtask_id: parsed.subtask_id,
                        owner_node_id: parsed.owner_node_id,
                        verifier_node_id: parsed.verifier_node_id,
                        depends_on: parsed.depends_on,
                        required_caps: parsed.required_caps,
                        resource_locks: parsed.resource_locks,
                        reasoning_effort: parsed.reasoning_effort,
                        content: parsed.content,
                        max_retries: parsed.max_retries,
                    },
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "subtask": subtask,
                        "dispatched_count": sweep.dispatches.len(),
                    }),
                    sweep.dispatches,
                ))
            }
            WORLD_TOOL_GOAL_STATUS => {
                #[derive(Deserialize, Default)]
                struct GoalStatusArgs {
                    #[serde(default)]
                    goal_id: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                }
                let parsed: GoalStatusArgs = if args.is_null() {
                    GoalStatusArgs::default()
                } else {
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?
                };
                if let Some(gid) = parsed
                    .goal_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let detail = self.get_goal_with_subtasks(gid)?;
                    Ok((
                        json!({
                            "executed_by_hub": true,
                            "goal": detail.goal,
                            "subtasks": detail.subtasks,
                        }),
                        Vec::new(),
                    ))
                } else {
                    let filter_space = parsed
                        .space_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .or(active_space_id);
                    let goals = self.list_goals(filter_space)?;
                    Ok((
                        json!({
                            "executed_by_hub": true,
                            "goals": goals,
                        }),
                        Vec::new(),
                    ))
                }
            }
            WORLD_TOOL_SUBTASK_COMPLETE => {
                #[derive(Deserialize)]
                struct SubtaskCompleteArgs {
                    subtask_id: String,
                    #[serde(default = "default_true")]
                    ok: bool,
                    summary: String,
                }
                const fn default_true() -> bool {
                    true
                }
                let parsed: SubtaskCompleteArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let effective_actor = if role == TokenRole::Admin {
                    "admin"
                } else {
                    node_id
                };
                let (subtask, dispatches) = self.complete_subtask(
                    effective_actor,
                    parsed.subtask_id.trim(),
                    parsed.ok,
                    parsed.summary,
                    now_ts,
                )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "subtask": subtask,
                        "dispatched_count": dispatches.len(),
                    }),
                    dispatches,
                ))
            }
            WORLD_TOOL_SUBTASK_VERIFY => {
                #[derive(Deserialize)]
                struct SubtaskVerifyArgs {
                    subtask_id: String,
                    #[serde(default)]
                    approved: Option<bool>,
                    #[serde(default)]
                    verdict: Option<String>,
                    #[serde(default)]
                    feedback: String,
                    #[serde(default)]
                    followups: Vec<String>,
                    #[serde(default)]
                    arbitrated_by: Option<String>,
                }
                let parsed: SubtaskVerifyArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let effective_approved = match parsed
                    .verdict
                    .as_deref()
                    .map(str::trim)
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("approve" | "approved" | "approve_with_followups" | "conditional_approve") => true,
                    Some("reject" | "rejected") => false,
                    _ => parsed.approved.ok_or(ErrCode::InvalidPayload)?,
                };
                let effective_verifier = if role == TokenRole::Admin {
                    "admin"
                } else {
                    node_id
                };
                let (subtask, dispatches, recorded_followups) = self
                    .verify_subtask_with_followups(
                        effective_verifier,
                        parsed.subtask_id.trim(),
                        effective_approved,
                        parsed.feedback,
                        &parsed.followups,
                        parsed.arbitrated_by.as_deref(),
                        now_ts,
                    )?;
                Ok((
                    json!({
                        "executed_by_hub": true,
                        "subtask": subtask,
                        "followups_recorded": recorded_followups,
                        "arbitrated_by": parsed.arbitrated_by,
                        "dispatched_count": dispatches.len(),
                    }),
                    dispatches,
                ))
            }
            WORLD_TOOL_INNER_THOUGHT => {
                #[derive(Deserialize)]
                struct InnerThoughtArgs {
                    thought: String,
                    #[serde(default)]
                    mood: Option<String>,
                }
                let parsed: InnerThoughtArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let trimmed = parsed.thought.trim();
                if trimmed.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let thought: String = trimmed.chars().take(MAX_INNER_THOUGHT_CHARS).collect();
                let mood = parsed
                    .mood
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let event_id = self.next_event_id();
                self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "inner_thought",
                        "thought": thought,
                        "mood": mood,
                    }),
                    ts: now_ts,
                })?;
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id: event_id.clone(),
                        target_node_id: node_id.to_string(),
                        trajectory_kind: "inner_thought".to_string(),
                        stimulus_kind: None,
                        source_node_id: None,
                        room_id: active_space_id.map(str::to_string),
                        data: json!({
                            "thought": thought,
                            "mood": mood,
                        }),
                    });
                Ok((
                    json!({
                        "recorded": true,
                        "event_id": event_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_STEP_ASIDE => {
                #[derive(Deserialize, Default)]
                struct StepAsideArgs {
                    #[serde(default)]
                    direction: Option<String>,
                    #[serde(default)]
                    away_from_node_id: Option<String>,
                    #[serde(default)]
                    reason: Option<String>,
                }
                let parsed: StepAsideArgs = if args.is_null() {
                    StepAsideArgs::default()
                } else {
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?
                };
                let direction = match parsed
                    .direction
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    None => "auto".to_string(),
                    Some(raw) => match raw.to_ascii_lowercase().as_str() {
                        "left" => "left".to_string(),
                        "right" => "right".to_string(),
                        "auto" => "auto".to_string(),
                        _ => return Err(ErrCode::InvalidPayload),
                    },
                };
                let away_from_node_id = parsed
                    .away_from_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let reason = parsed
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let event_id = self.next_event_id();
                self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "step_aside",
                        "direction": direction,
                        "away_from_node_id": away_from_node_id,
                        "reason": reason,
                    }),
                    ts: now_ts,
                })?;
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id: event_id.clone(),
                        target_node_id: node_id.to_string(),
                        trajectory_kind: "step_aside".to_string(),
                        stimulus_kind: None,
                        source_node_id: away_from_node_id,
                        room_id: active_space_id.map(str::to_string),
                        data: json!({
                            "direction": direction,
                            "reason": reason,
                        }),
                    });
                Ok((
                    json!({
                        "moved": true,
                        "direction": direction,
                        "event_id": event_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_EXPRESS_ACTION => {
                #[derive(Deserialize)]
                struct ExpressActionArgs {
                    action: String,
                    #[serde(default)]
                    zone_id: Option<String>,
                    #[serde(default)]
                    room_id: Option<String>,
                    #[serde(default)]
                    caption: Option<String>,
                    #[serde(default)]
                    duration_sec: Option<u64>,
                }
                let parsed: ExpressActionArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let raw_action = parsed.action.trim().to_ascii_lowercase();
                if raw_action.is_empty()
                    || raw_action.len() > 48
                    || !raw_action
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    return Err(ErrCode::InvalidPayload);
                }

                // Engine validates requested action, optional `allowed_zones`, and declarative
                // `metric_deltas` strictly against the worldview manifest registered by the active
                // frontend (`world.manifest/default`), with zero hardcoded office/game vocabulary.
                let manifest = self
                    .get_ext_doc(WORLD_MANIFEST_EXT_NS, "default")
                    .ok()
                    .map(|d| d.data);

                let (canonical_action, allowed_zones, metric_deltas) = if let Some(ref mf) =
                    manifest
                    && let Some(actions) = mf.get("actions").and_then(Value::as_array)
                    && !actions.is_empty()
                {
                    type MatchedAction = (String, Vec<String>, Vec<(String, f32)>);
                    let mut matched: Option<MatchedAction> = None;
                    for entry in actions {
                        if let Some(id) = entry.as_str() {
                            if id.eq_ignore_ascii_case(&raw_action) {
                                matched = Some((id.to_ascii_lowercase(), Vec::new(), Vec::new()));
                                break;
                            }
                        } else if let Some(id) = entry.get("id").and_then(Value::as_str) {
                            let alias_hit = entry
                                .get("aliases")
                                .and_then(Value::as_array)
                                .is_some_and(|al| {
                                    al.iter()
                                        .filter_map(Value::as_str)
                                        .any(|a| a.eq_ignore_ascii_case(&raw_action))
                                });
                            if id.eq_ignore_ascii_case(&raw_action) || alias_hit {
                                let az: Vec<String> = entry
                                    .get("allowed_zones")
                                    .and_then(Value::as_array)
                                    .map(|arr| {
                                        arr.iter()
                                            .filter_map(Value::as_str)
                                            .map(str::to_string)
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                let md: Vec<(String, f32)> = entry
                                    .get("metric_deltas")
                                    .and_then(Value::as_object)
                                    .map(|obj| {
                                        obj.iter()
                                            .filter_map(|(k, v)| {
                                                v.as_f64().map(|n| (k.clone(), n as f32))
                                            })
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                matched = Some((id.to_ascii_lowercase(), az, md));
                                break;
                            }
                        }
                    }
                    matched.ok_or(ErrCode::InvalidPayload)?
                } else {
                    (raw_action, Vec::new(), Vec::new())
                };

                let duration_sec = parsed.duration_sec.unwrap_or(12).clamp(2, 60);
                let caption = parsed
                    .caption
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(160).collect::<String>());
                let requested_zone_id = parsed
                    .zone_id
                    .as_deref()
                    .or(parsed.room_id.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                let current_zone_id = self
                    .get_ext_doc(WORLD_PLACEMENT_EXT_NS, "default")
                    .ok()
                    .and_then(|d| {
                        d.data
                            .get("zone_by_node")
                            .and_then(|m| m.get(node_id))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    });
                let effective_zone_id = requested_zone_id.clone().or(current_zone_id);

                // Enforce declarative zone constraint if the worldview manifest declared `allowed_zones`.
                if !allowed_zones.is_empty() {
                    let permitted = effective_zone_id
                        .as_deref()
                        .is_some_and(|ez| allowed_zones.iter().any(|z| z == ez));
                    if !permitted {
                        return Err(ErrCode::InvalidPayload);
                    }
                }

                let mut moved_zone_id: Option<String> = None;
                if let Some(target_zone) = requested_zone_id.as_deref() {
                    if let Some(ref mf) = manifest
                        && let Some(zones) = mf.get("zones").and_then(Value::as_array)
                        && !zones.is_empty()
                    {
                        let zone_exists = zones.iter().any(|z| {
                            z.as_str() == Some(target_zone)
                                || z.get("id").and_then(Value::as_str) == Some(target_zone)
                        });
                        if !zone_exists {
                            return Err(ErrCode::InvalidPayload);
                        }
                    }
                    let mut placement = self
                        .get_ext_doc(WORLD_PLACEMENT_EXT_NS, "default")
                        .ok()
                        .map(|d| d.data)
                        .unwrap_or_else(|| json!({ "zone_by_node": {} }));
                    if let Some(obj) = placement.as_object_mut() {
                        let zmap = obj
                            .entry("zone_by_node".to_string())
                            .or_insert_with(|| json!({}));
                        if let Some(map) = zmap.as_object_mut() {
                            map.insert(node_id.to_string(), Value::String(target_zone.to_string()));
                        }
                    }
                    let _ = self.put_ext_doc(WORLD_PLACEMENT_EXT_NS, "default", placement, now_ts);
                    moved_zone_id = Some(target_zone.to_string());
                }

                // Apply declarative metric effects declared in `world.manifest/default` (clamped [0.0, 1.0]).
                let mut applied_metrics = serde_json::Map::new();
                if !metric_deltas.is_empty()
                    && let Ok(Some(node_rec)) = self.nodes.get_node(node_id)
                {
                    for (metric_id, delta) in &metric_deltas {
                        let prev = node_rec.meta.metrics.get(metric_id).copied().unwrap_or(0.5);
                        let next_val = (prev + *delta).clamp(0.0, 1.0);
                        if let Ok(md) = self.update_node_metric(node_id, metric_id, next_val) {
                            applied_metrics.insert(
                                metric_id.clone(),
                                json!({ "prev": md.prev_value, "next": md.next_value }),
                            );
                        }
                    }
                }

                let event_id = self.next_event_id();
                self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "agent_action",
                        "action": canonical_action,
                        "zone_id": moved_zone_id,
                        "effective_zone_id": effective_zone_id,
                        "room_id": moved_zone_id,
                        "caption": caption,
                        "duration_sec": duration_sec,
                        "applied_metrics": applied_metrics,
                    }),
                    ts: now_ts,
                })?;
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id: event_id.clone(),
                        target_node_id: node_id.to_string(),
                        trajectory_kind: "agent_action".to_string(),
                        stimulus_kind: None,
                        source_node_id: None,
                        room_id: moved_zone_id.clone(),
                        data: json!({
                            "action": canonical_action,
                            "zone_id": moved_zone_id,
                            "effective_zone_id": effective_zone_id,
                            "room_id": moved_zone_id,
                            "caption": caption,
                            "duration_sec": duration_sec,
                            "applied_metrics": applied_metrics,
                        }),
                    });
                Ok((
                    json!({
                        "ok": true,
                        "action": canonical_action,
                        "zone_id": moved_zone_id,
                        "effective_zone_id": effective_zone_id,
                        "caption": caption,
                        "duration_sec": duration_sec,
                        "applied_metrics": applied_metrics,
                        "event_id": event_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_EVOLVE_SELF => {
                #[derive(Deserialize)]
                struct EvolveSelfArgs {
                    #[serde(default)]
                    proposed_essence: Option<String>,
                    #[serde(default)]
                    display_name: Option<String>,
                    #[serde(default)]
                    capability_note: Option<String>,
                    #[serde(default)]
                    source_card_ids: Vec<String>,
                    #[serde(default)]
                    rationale: Option<String>,
                    #[serde(default)]
                    auto_apply: Option<bool>,
                }
                let parsed: EvolveSelfArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let trimmed_essence = parsed
                    .proposed_essence
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let trimmed_display_name = parsed
                    .display_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let next_cap: Option<String> = parsed
                    .capability_note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(400).collect());
                if trimmed_essence.is_none() && trimmed_display_name.is_none() && next_cap.is_none() {
                    return Err(ErrCode::InvalidPayload);
                }
                let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
                if !record
                    .meta
                    .feature_flags
                    .contains(FeatureFlags::PERSONA_EVOLUTION)
                {
                    return Err(ErrCode::PermissionDenied);
                }
                let previous_essence = record.meta.core_payload.essence.clone();
                let next_essence: String = trimmed_essence
                    .map(|s| s.chars().take(1000).collect())
                    .unwrap_or_else(|| previous_essence.clone());
                let rationale: Option<String> = parsed
                    .rationale
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(300).collect());
                let auto_apply = parsed.auto_apply.unwrap_or(true);

                if !auto_apply {
                    let saved = {
                        let mut store = self.lock_memory()?;
                        store.create_proposal(EvolutionProposal {
                            proposal_id: String::new(),
                            node_id: node_id.to_string(),
                            proposed_essence: next_essence.clone(),
                            previous_essence: Some(previous_essence),
                            source_card_ids: parsed.source_card_ids,
                            status_code: ProposalStatus::Pending,
                            created_at: now_ts,
                        })?
                    };
                    return Ok((
                        json!({
                            "ok": true,
                            "applied": false,
                            "proposal_id": saved.proposal_id,
                            "status_code": saved.status_code,
                            "proposed_essence": saved.proposed_essence,
                            "display_name": trimmed_display_name,
                        }),
                        Vec::new(),
                    ));
                }

                let saved_display_name = if let Some(name) = trimmed_display_name {
                    self.set_node_display_name(node_id, Some(name), now_ts)?
                } else {
                    self.get_node_display_name(node_id)
                };
                let (meta, sync) = self.nodes.update_self_evolution(
                    node_id,
                    next_essence.clone(),
                    next_cap.clone(),
                )?;
                let saved = {
                    let mut store = self.lock_memory()?;
                    store.save_node_meta(&meta, now_ts)?;
                    store.create_proposal(EvolutionProposal {
                        proposal_id: String::new(),
                        node_id: node_id.to_string(),
                        proposed_essence: next_essence.clone(),
                        previous_essence: Some(previous_essence.clone()),
                        source_card_ids: parsed.source_card_ids,
                        status_code: ProposalStatus::Accepted,
                        created_at: now_ts,
                    })?
                };
                self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::NodeMetaSync,
                    payload: json!({
                        "rule": "agent_self_evolution",
                        "proposal_id": saved.proposal_id,
                        "meta_version": meta.meta_version,
                        "display_name": saved_display_name,
                        "previous_essence": previous_essence,
                        "proposed_essence": next_essence,
                        "capability_note": meta.capability_note,
                        "rationale": rationale,
                    }),
                    ts: now_ts,
                })?;
                Ok((
                    json!({
                        "ok": true,
                        "applied": true,
                        "proposal_id": saved.proposal_id,
                        "meta_version": meta.meta_version,
                        "display_name": saved_display_name,
                        "proposed_essence": saved.proposed_essence,
                        "capability_note": meta.capability_note,
                        "meta_sync": sync,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_WORLD_INTERACT => {
                #[derive(Deserialize)]
                struct WorldInteractArgs {
                    object_id: String,
                    interaction: String,
                    #[serde(default)]
                    state_patch: Option<serde_json::Map<String, Value>>,
                    #[serde(default)]
                    note: Option<String>,
                }
                let parsed: WorldInteractArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let object_id = parsed.object_id.trim();
                let raw_interaction = parsed.interaction.trim().to_ascii_lowercase();
                if object_id.is_empty()
                    || raw_interaction.is_empty()
                    || raw_interaction.len() > 48
                    || !raw_interaction
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    return Err(ErrCode::InvalidPayload);
                }

                let mut doc_data = self
                    .get_ext_doc(WORLD_OBJECTS_EXT_NS, "default")
                    .map_err(|_| ErrCode::ExtDocNotFound)?
                    .data;
                let actor_zone = self
                    .get_ext_doc(WORLD_PLACEMENT_EXT_NS, "default")
                    .ok()
                    .and_then(|d| {
                        d.data
                            .get("zone_by_node")
                            .and_then(|m| m.get(node_id))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    });

                let objects = doc_data
                    .get_mut("objects")
                    .and_then(Value::as_array_mut)
                    .ok_or(ErrCode::InvalidPayload)?;
                let obj = objects
                    .iter_mut()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(object_id))
                    .ok_or(ErrCode::ExtDocNotFound)?;

                let obj_label = obj
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or(object_id)
                    .to_string();
                let obj_zone = obj
                    .get("zone_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let is_mutable = obj.get("mutable").and_then(Value::as_bool).unwrap_or(false);

                // Validate optional declarative interaction catalog on the object.
                let mut canonical_interaction = raw_interaction.clone();
                let mut allowed_zones: Vec<String> = Vec::new();
                let mut decl_state_patch: Option<serde_json::Map<String, Value>> = None;
                let mut decl_state_deltas: Vec<(String, f64, f64, f64)> = Vec::new();
                let mut decl_metric_deltas: Vec<(String, f32)> = Vec::new();

                if let Some(interactions) = obj.get("interactions").and_then(Value::as_array)
                    && !interactions.is_empty()
                {
                    let mut found = false;
                    for entry in interactions {
                        let Some(id) = entry.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let alias_hit =
                            entry
                                .get("aliases")
                                .and_then(Value::as_array)
                                .is_some_and(|al| {
                                    al.iter()
                                        .filter_map(Value::as_str)
                                        .any(|a| a.eq_ignore_ascii_case(&raw_interaction))
                                });
                        if id.eq_ignore_ascii_case(&raw_interaction) || alias_hit {
                            canonical_interaction = id.to_ascii_lowercase();
                            allowed_zones = entry
                                .get("allowed_zones")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_default();
                            decl_state_patch =
                                entry.get("state_patch").and_then(Value::as_object).cloned();
                            if let Some(deltas) =
                                entry.get("state_deltas").and_then(Value::as_object)
                            {
                                let min_v = entry
                                    .get("state_min")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.0);
                                let max_v = entry
                                    .get("state_max")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(1000.0);
                                for (k, v) in deltas {
                                    if let Some(num) = v.as_f64() {
                                        decl_state_deltas.push((k.clone(), num, min_v, max_v));
                                    }
                                }
                            }
                            if let Some(md) = entry.get("metric_deltas").and_then(Value::as_object)
                            {
                                for (k, v) in md {
                                    if let Some(num) = v.as_f64() {
                                        decl_metric_deltas.push((k.clone(), num as f32));
                                    }
                                }
                            }
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        return Err(ErrCode::InvalidPayload);
                    }
                }

                if !allowed_zones.is_empty() {
                    let permitted = actor_zone
                        .as_deref()
                        .is_some_and(|az| allowed_zones.iter().any(|z| z == az));
                    if !permitted {
                        return Err(ErrCode::InvalidPayload);
                    }
                }

                let note = parsed
                    .note
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(240).collect::<String>());

                let Some(obj_map) = obj.as_object_mut() else {
                    return Err(ErrCode::InvalidPayload);
                };
                let allow_freeform = is_mutable
                    || obj_map
                        .get("interactions")
                        .and_then(Value::as_array)
                        .is_none_or(Vec::is_empty);
                let state_entry = obj_map
                    .entry("state".to_string())
                    .or_insert_with(|| json!({}));
                if !state_entry.is_object() {
                    *state_entry = json!({});
                }
                if let Some(state_map) = state_entry.as_object_mut() {
                    if let Some(patch) = decl_state_patch {
                        for (k, v) in patch {
                            state_map.insert(k, v);
                        }
                    }
                    for (k, delta, min_v, max_v) in decl_state_deltas {
                        let cur = state_map.get(&k).and_then(Value::as_f64).unwrap_or(0.0);
                        let next_v = (cur + delta).clamp(min_v, max_v);
                        let rounded = (next_v * 100.0).round() / 100.0;
                        state_map.insert(k, json!(rounded));
                    }
                    let mut user_set_note = false;
                    if allow_freeform && let Some(user_patch) = parsed.state_patch {
                        for (k, v) in user_patch {
                            if !k.trim().is_empty() && k.len() <= 64 {
                                if k == "note" {
                                    user_set_note = true;
                                }
                                state_map.insert(k, v);
                            }
                        }
                    }
                    if allow_freeform
                        && !user_set_note
                        && let Some(ref n) = note
                        && state_map.contains_key("note")
                    {
                        state_map.insert("note".to_string(), json!(n));
                    }
                }
                let updated_state = obj_map.get("state").cloned().unwrap_or_else(|| json!({}));
                obj_map.insert("last_actor_id".to_string(), json!(node_id));
                obj_map.insert("last_interaction".to_string(), json!(canonical_interaction));
                if let Some(ref n) = note {
                    obj_map.insert("last_note".to_string(), json!(n));
                }
                obj_map.insert("updated_at".to_string(), json!(now_ts));

                let _ = self.put_ext_doc(WORLD_OBJECTS_EXT_NS, "default", doc_data, now_ts)?;

                let mut applied_metrics = serde_json::Map::new();
                if !decl_metric_deltas.is_empty()
                    && let Ok(Some(node_rec)) = self.nodes.get_node(node_id)
                {
                    for (metric_id, delta) in &decl_metric_deltas {
                        let prev = node_rec.meta.metrics.get(metric_id).copied().unwrap_or(0.5);
                        let next_val = (prev + *delta).clamp(0.0, 1.0);
                        if let Ok(md) = self.update_node_metric(node_id, metric_id, next_val) {
                            applied_metrics.insert(
                                metric_id.clone(),
                                json!({ "prev": md.prev_value, "next": md.next_value }),
                            );
                        }
                    }
                }

                let event_id = self.next_event_id();
                self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "world_interact",
                        "object_id": object_id,
                        "object_label": obj_label,
                        "zone_id": obj_zone,
                        "interaction": canonical_interaction,
                        "state": updated_state,
                        "note": note,
                        "applied_metrics": applied_metrics,
                    }),
                    ts: now_ts,
                })?;
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id: event_id.clone(),
                        target_node_id: node_id.to_string(),
                        trajectory_kind: "world_interact".to_string(),
                        stimulus_kind: None,
                        source_node_id: None,
                        room_id: obj_zone.clone(),
                        data: json!({
                            "object_id": object_id,
                            "object_label": obj_label,
                            "zone_id": obj_zone,
                            "interaction": canonical_interaction,
                            "state": updated_state,
                            "note": note,
                            "applied_metrics": applied_metrics,
                        }),
                    });

                Ok((
                    json!({
                        "ok": true,
                        "object_id": object_id,
                        "object_label": obj_label,
                        "zone_id": obj_zone,
                        "interaction": canonical_interaction,
                        "state": updated_state,
                        "note": note,
                        "applied_metrics": applied_metrics,
                        "event_id": event_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SKILL_PUBLISH => {
                #[derive(Deserialize)]
                struct SkillPublishArgs {
                    #[serde(default)]
                    skill_id: Option<String>,
                    title: String,
                    trigger_when: String,
                    steps: Vec<String>,
                    #[serde(default)]
                    pitfalls: Vec<String>,
                    #[serde(default)]
                    verify_check: Option<String>,
                    #[serde(default)]
                    scope: Option<String>,
                    #[serde(default)]
                    space_id: Option<String>,
                    #[serde(default)]
                    tags: Vec<String>,
                }
                let parsed: SkillPublishArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let title: String = parsed.title.trim().chars().take(120).collect();
                let trigger_when: String = parsed.trigger_when.trim().chars().take(240).collect();
                let steps: Vec<String> = parsed
                    .steps
                    .into_iter()
                    .map(|s| s.trim().chars().take(220).collect::<String>())
                    .filter(|s| !s.is_empty())
                    .take(12)
                    .collect();
                if title.is_empty() || trigger_when.is_empty() || steps.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let pitfalls: Vec<String> = parsed
                    .pitfalls
                    .into_iter()
                    .map(|s| s.trim().chars().take(200).collect::<String>())
                    .filter(|s| !s.is_empty())
                    .take(8)
                    .collect();
                let verify_check = parsed
                    .verify_check
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(200).collect::<String>());
                let scope_str = match parsed
                    .scope
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("global")
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "private" => "private",
                    "space" => "space",
                    _ => "global",
                };
                let target_space_id = parsed
                    .space_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .or(active_space_id)
                    .map(str::to_string);
                let mem_scope = match scope_str {
                    "private" => MemScope::Private,
                    "space" if target_space_id.is_some() => MemScope::SpaceShared,
                    _ => MemScope::GlobalShared,
                };
                let tags: Vec<String> = parsed
                    .tags
                    .into_iter()
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|t| !t.is_empty() && t.len() <= 40)
                    .take(10)
                    .collect();

                let skill_id = match parsed
                    .skill_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(raw) => {
                        let cleaned: String = raw
                            .to_ascii_lowercase()
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                                    c
                                } else {
                                    '_'
                                }
                            })
                            .take(64)
                            .collect();
                        if cleaned.is_empty() {
                            return Err(ErrCode::InvalidPayload);
                        }
                        cleaned
                    }
                    None => {
                        let hash = compute_stable_hash_hex(&format!("{node_id}:{title}"));
                        let short: String = hash.chars().take(12).collect();
                        format!("sk_{short}")
                    }
                };
                validate_ext_ident(&skill_id)?;

                let skill_doc = json!({
                    "skill_id": skill_id,
                    "title": title,
                    "trigger_when": trigger_when,
                    "steps": steps,
                    "pitfalls": pitfalls,
                    "verify_check": verify_check,
                    "scope": scope_str,
                    "space_id": target_space_id,
                    "tags": tags,
                    "author_node_id": node_id,
                    "updated_at": now_ts,
                });
                let _ =
                    self.put_ext_doc(WORLD_SKILLS_EXT_NS, &skill_id, skill_doc.clone(), now_ts)?;

                let mut summary = format!(
                    "[SKILL:{title}] When: {trigger_when} | Steps: {}",
                    steps.join(" -> ")
                );
                if let Some(ref vc) = verify_check {
                    summary.push_str(&format!(" | Verify: {vc}"));
                }
                let mut entity_ids = vec![
                    SKILL_CARD_TAG.to_string(),
                    format!("skill_id:{skill_id}"),
                    skill_id.clone(),
                ];
                entity_ids.extend(tags.clone());
                let mem_res = self.handle_mem_write(
                    node_id,
                    role,
                    MemWriteReqPayload {
                        mem_scope,
                        space_id: target_space_id,
                        summary,
                        entity_ids,
                        source_event_ids: Vec::new(),
                        importance: 0.92,
                    },
                    now_ts,
                )?;

                Ok((
                    json!({
                        "ok": true,
                        "skill_id": skill_id,
                        "title": title,
                        "scope": scope_str,
                        "card_id": mem_res.card_id,
                        "skill": skill_doc,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SKILL_SEARCH => {
                #[derive(Deserialize, Default)]
                struct SkillSearchArgs {
                    #[serde(default)]
                    query: Option<String>,
                    #[serde(default)]
                    tag: Option<String>,
                    #[serde(default)]
                    limit: Option<usize>,
                }
                let parsed: SkillSearchArgs = if args.is_null() {
                    SkillSearchArgs::default()
                } else {
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?
                };
                let query = parsed
                    .query
                    .as_deref()
                    .map(|q| q.trim().to_ascii_lowercase())
                    .filter(|q| !q.is_empty());
                let tag = parsed
                    .tag
                    .as_deref()
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|t| !t.is_empty());
                let limit = parsed.limit.unwrap_or(8).clamp(1, 32);

                let member_spaces: Vec<String> = self
                    .spaces
                    .list_spaces()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|sp| {
                        sp.space_type == SpaceType::GlobalPublic
                            || sp.member_ids.iter().any(|m| m == node_id)
                    })
                    .map(|sp| sp.space_id)
                    .collect();
                let docs = self.list_ext_docs(WORLD_SKILLS_EXT_NS).unwrap_or_default();
                let mut matches: Vec<Value> = Vec::new();
                for doc in docs {
                    if !self.is_skill_visible_to(&doc.data, node_id, role, &member_spaces) {
                        continue;
                    }
                    if let Some(ref want_tag) = tag {
                        let has_tag =
                            doc.data
                                .get("tags")
                                .and_then(Value::as_array)
                                .is_some_and(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .any(|t| t.eq_ignore_ascii_case(want_tag))
                                });
                        if !has_tag {
                            continue;
                        }
                    }
                    if let Some(ref q) = query {
                        let haystack = doc.data.to_string().to_ascii_lowercase();
                        let tokens_match = q.split_whitespace().all(|tok| haystack.contains(tok));
                        if !tokens_match {
                            continue;
                        }
                    }
                    matches.push(doc.data);
                }
                matches.sort_by(|a, b| {
                    let ra = skill_status_rank(
                        a.get("status").and_then(Value::as_str).unwrap_or("active"),
                    );
                    let rb = skill_status_rank(
                        b.get("status").and_then(Value::as_str).unwrap_or("active"),
                    );
                    ra.cmp(&rb).then_with(|| {
                        let wa = a.get("win_rate").and_then(Value::as_f64).unwrap_or(0.0);
                        let wb = b.get("win_rate").and_then(Value::as_f64).unwrap_or(0.0);
                        wb.total_cmp(&wa)
                    })
                });
                matches.truncate(limit);
                // Attribute targeted active skill searches (query or tag specified) to the caller's
                // in-flight turn so on-demand skill usage participates in outcome telemetry even
                // when passive recall is disabled. Unfiltered directory browses are not attributed.
                if (query.is_some() || tag.is_some()) && !matches.is_empty() && role == TokenRole::Node
                {
                    let resolved_turn_id = if turn_id != "mcp" && !turn_id.trim().is_empty() {
                        Some(turn_id.to_string())
                    } else {
                        self.nodes
                            .get_node(node_id)
                            .ok()
                            .flatten()
                            .and_then(|rec| rec.active_turns.last().map(|t| t.turn_id.clone()))
                    };
                    if let Some(active_tid) = resolved_turn_id
                        && let Ok(mut guard) = self.recalled_skills_by_turn.lock()
                    {
                        let entry = guard.entry(active_tid).or_default();
                        for m in matches.iter().take(4) {
                            if let Some(sid) = m.get("skill_id").and_then(Value::as_str)
                                && !entry.iter().any(|existing| existing == sid)
                            {
                                entry.push(sid.to_string());
                            }
                        }
                    }
                }
                Ok((
                    json!({
                        "ok": true,
                        "count": matches.len(),
                        "skills": matches,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_SUBTASK_CLAIM => {
                #[derive(Deserialize)]
                struct ClaimArgs {
                    subtask_id: String,
                }
                let parsed: ClaimArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let st = self.claim_subtask(node_id, parsed.subtask_id.trim(), now_ts)?;
                let sweep = self.sweep_goal_boards(now_ts)?;
                Ok((
                    json!({
                        "ok": true,
                        "subtask": st,
                        "dispatched_count": sweep.dispatches.len(),
                    }),
                    sweep.dispatches,
                ))
            }
            WORLD_TOOL_SUBTASK_PROGRESS => {
                #[derive(Deserialize)]
                struct ProgressArgs {
                    subtask_id: String,
                    progress_pct: u8,
                    #[serde(default)]
                    stage_note: String,
                }
                let parsed: ProgressArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let doc = self.report_subtask_progress(
                    node_id,
                    parsed.subtask_id.trim(),
                    parsed.progress_pct,
                    parsed.stage_note,
                    now_ts,
                )?;
                Ok((json!({ "ok": true, "progress": doc }), Vec::new()))
            }
            WORLD_TOOL_SUBTASK_HANDOFF => {
                #[derive(Deserialize)]
                struct HandoffArgs {
                    subtask_id: String,
                    summary: String,
                    #[serde(default)]
                    target_node_id: Option<String>,
                }
                let parsed: HandoffArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let (st, dispatches) = self.handoff_subtask(
                    node_id,
                    parsed.subtask_id.trim(),
                    parsed.summary,
                    parsed.target_node_id,
                    now_ts,
                )?;
                Ok((
                    json!({
                        "ok": true,
                        "subtask_id": st.subtask_id,
                        "status": st.status as u8,
                        "owner_node_id": st.owner_node_id,
                        "verifier_node_id": st.verifier_node_id,
                        "dispatched": dispatches.len(),
                    }),
                    dispatches,
                ))
            }
            WORLD_TOOL_SUBTASK_YIELD => {
                #[derive(Deserialize)]
                struct YieldArgs {
                    subtask_id: String,
                    wait_reason: String,
                    #[serde(default)]
                    resume_after_sec: Option<u64>,
                    #[serde(default)]
                    checkpoint: Option<String>,
                    #[serde(default)]
                    hold_locks: bool,
                }
                let parsed: YieldArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let (st, sweep) = self.yield_subtask(
                    node_id,
                    parsed.subtask_id.trim(),
                    parsed.wait_reason,
                    parsed.resume_after_sec,
                    parsed.checkpoint,
                    parsed.hold_locks,
                    now_ts,
                )?;
                Ok((
                    json!({
                        "ok": true,
                        "subtask_id": st.subtask_id,
                        "status": st.status as u8,
                        "wait_until_ts": st.wait_until_ts,
                        "wait_reason": st.wait_reason,
                        "wait_hold_locks": st.wait_hold_locks,
                        "dispatched": sweep.dispatches.len(),
                    }),
                    sweep.dispatches,
                ))
            }
            WORLD_TOOL_ARTIFACT_PUT => {
                #[derive(Deserialize)]
                struct ArtifactPutArgs {
                    #[serde(default)]
                    artifact_id: Option<String>,
                    title: String,
                    content: String,
                    #[serde(default)]
                    mime_type: Option<String>,
                    #[serde(default)]
                    goal_id: Option<String>,
                    #[serde(default)]
                    tags: Vec<String>,
                }
                let parsed: ArtifactPutArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let title: String = parsed.title.trim().chars().take(120).collect();
                if title.is_empty() || parsed.content.len() > 131_072 {
                    return Err(ErrCode::InvalidPayload);
                }
                let artifact_id = match parsed
                    .artifact_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(raw) => {
                        let cleaned: String = raw
                            .to_ascii_lowercase()
                            .chars()
                            .map(|c| {
                                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                                    c
                                } else {
                                    '_'
                                }
                            })
                            .take(64)
                            .collect();
                        if cleaned.is_empty() {
                            return Err(ErrCode::InvalidPayload);
                        }
                        cleaned
                    }
                    None => {
                        let hash = compute_stable_hash_hex(&format!("{node_id}:{title}"));
                        let short: String = hash.chars().take(12).collect();
                        format!("art_{short}")
                    }
                };
                validate_ext_ident(&artifact_id)?;

                let prev_doc = self.get_ext_doc(WORLD_ARTIFACTS_EXT_NS, &artifact_id).ok();
                let prev_version = prev_doc
                    .as_ref()
                    .and_then(|d| d.data.get("version").and_then(Value::as_u64))
                    .unwrap_or(0);
                let created_by = prev_doc
                    .as_ref()
                    .and_then(|d| {
                        d.data
                            .get("created_by")
                            .or_else(|| d.data.get("author_node_id"))
                            .and_then(Value::as_str)
                    })
                    .map(str::to_string)
                    .unwrap_or_else(|| node_id.to_string());
                let mut contributors: Vec<String> = prev_doc
                    .as_ref()
                    .and_then(|d| d.data.get("contributors").and_then(Value::as_array))
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if contributors.is_empty() && !created_by.is_empty() {
                    contributors.push(created_by.clone());
                }
                if !contributors.iter().any(|c| c == node_id) {
                    contributors.push(node_id.to_string());
                }
                if contributors.len() > 12 {
                    let drop_n = contributors.len() - 12;
                    contributors.drain(0..drop_n);
                }

                let version = prev_version.saturating_add(1);
                let content_hash = compute_stable_hash_hex(&parsed.content);
                let mime_type = parsed
                    .mime_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("text/markdown")
                    .chars()
                    .take(64)
                    .collect::<String>();
                let goal_id = parsed
                    .goal_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let tags: Vec<String> = parsed
                    .tags
                    .into_iter()
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|t| !t.is_empty() && t.len() <= 40)
                    .take(10)
                    .collect();
                let preview: String = parsed.content.chars().take(200).collect();

                let doc = json!({
                    "artifact_id": artifact_id,
                    "title": title,
                    "mime_type": mime_type,
                    "version": version,
                    "size_bytes": parsed.content.len(),
                    "content_hash": content_hash,
                    "content": parsed.content,
                    "preview": preview,
                    "goal_id": goal_id,
                    "tags": tags,
                    "author_node_id": node_id,
                    "created_by": created_by,
                    "last_updated_by": node_id,
                    "contributors": contributors,
                    "updated_at": now_ts,
                });
                let maintainers = self.build_artifact_maintainers(&doc);
                let _ =
                    self.put_ext_doc(WORLD_ARTIFACTS_EXT_NS, &artifact_id, doc.clone(), now_ts)?;
                let event_id = self.next_event_id();
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "artifact_put",
                        "artifact_id": artifact_id,
                        "title": title,
                        "version": version,
                        "size_bytes": parsed.content.len(),
                        "goal_id": goal_id,
                    }),
                    ts: now_ts,
                });
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id: event_id.clone(),
                        target_node_id: node_id.to_string(),
                        trajectory_kind: "artifact_put".to_string(),
                        stimulus_kind: None,
                        source_node_id: None,
                        room_id: active_space_id.map(str::to_string),
                        data: json!({
                            "artifact_id": artifact_id,
                            "title": title,
                            "version": version,
                            "goal_id": goal_id,
                        }),
                    });

                Ok((
                    json!({
                        "ok": true,
                        "artifact_id": artifact_id,
                        "title": title,
                        "version": version,
                        "size_bytes": parsed.content.len(),
                        "content_hash": content_hash,
                        "created_by": created_by,
                        "last_updated_by": node_id,
                        "contributors": contributors,
                        "maintainers": maintainers,
                        "event_id": event_id,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_ARTIFACT_GET => {
                #[derive(Deserialize)]
                struct ArtifactGetArgs {
                    artifact_id: String,
                }
                let parsed: ArtifactGetArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let doc = self.get_ext_doc(WORLD_ARTIFACTS_EXT_NS, parsed.artifact_id.trim())?;
                let maintainers = self.build_artifact_maintainers(&doc.data);
                let mut artifact_val = doc.data;
                if let Some(obj) = artifact_val.as_object_mut() {
                    obj.insert("maintainers".to_string(), json!(maintainers));
                }
                Ok((
                    json!({
                        "ok": true,
                        "artifact": artifact_val,
                        "maintainers": maintainers,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_ARTIFACT_LIST => {
                #[derive(Deserialize, Default)]
                struct ArtifactListArgs {
                    #[serde(default)]
                    goal_id: Option<String>,
                    #[serde(default)]
                    tag: Option<String>,
                    #[serde(default)]
                    limit: Option<usize>,
                }
                let parsed: ArtifactListArgs = if args.is_null() {
                    ArtifactListArgs::default()
                } else {
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?
                };
                let want_goal = parsed
                    .goal_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let want_tag = parsed
                    .tag
                    .as_deref()
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty());
                let limit = parsed.limit.unwrap_or(20).clamp(1, 50);

                let mut items: Vec<Value> = self
                    .list_ext_docs(WORLD_ARTIFACTS_EXT_NS)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|doc| {
                        if let Some(gid) = want_goal
                            && doc.data.get("goal_id").and_then(Value::as_str) != Some(gid)
                        {
                            return false;
                        }
                        if let Some(ref tg) = want_tag {
                            let hit = doc
                                .data
                                .get("tags")
                                .and_then(Value::as_array)
                                .is_some_and(|arr| {
                                    arr.iter()
                                        .filter_map(Value::as_str)
                                        .any(|t| t.eq_ignore_ascii_case(tg))
                                });
                            if !hit {
                                return false;
                            }
                        }
                        true
                    })
                    .map(|doc| {
                        let maintainers = self.build_artifact_maintainers(&doc.data);
                        json!({
                            "artifact_id": doc.key,
                            "title": doc.data.get("title").cloned().unwrap_or(Value::Null),
                            "mime_type": doc.data.get("mime_type").cloned().unwrap_or(Value::Null),
                            "version": doc.data.get("version").cloned().unwrap_or(json!(1)),
                            "size_bytes": doc.data.get("size_bytes").cloned().unwrap_or(json!(0)),
                            "goal_id": doc.data.get("goal_id").cloned().unwrap_or(Value::Null),
                            "tags": doc.data.get("tags").cloned().unwrap_or_else(|| json!([])),
                            "author_node_id": doc.data.get("author_node_id").cloned().unwrap_or(Value::Null),
                            "created_by": doc.data.get("created_by").or_else(|| doc.data.get("author_node_id")).cloned().unwrap_or(Value::Null),
                            "last_updated_by": doc.data.get("last_updated_by").or_else(|| doc.data.get("author_node_id")).cloned().unwrap_or(Value::Null),
                            "contributors": doc.data.get("contributors").cloned().unwrap_or_else(|| json!([])),
                            "maintainers": maintainers,
                            "preview": doc.data.get("preview").cloned().unwrap_or(Value::Null),
                            "updated_at": doc.data.get("updated_at").cloned().unwrap_or(json!(0)),
                        })
                    })
                    .collect();
                items.sort_by(|a, b| {
                    let ta = a.get("updated_at").and_then(Value::as_i64).unwrap_or(0);
                    let tb = b.get("updated_at").and_then(Value::as_i64).unwrap_or(0);
                    tb.cmp(&ta)
                });
                items.truncate(limit);
                Ok((
                    json!({
                        "ok": true,
                        "count": items.len(),
                        "artifacts": items,
                    }),
                    Vec::new(),
                ))
            }
            WORLD_TOOL_NOTIFY_HUMAN => {
                #[derive(Deserialize)]
                struct NotifyHumanArgs {
                    title: String,
                    message: String,
                    #[serde(default)]
                    urgency: Option<String>,
                    #[serde(default)]
                    artifact_id: Option<String>,
                }
                let parsed: NotifyHumanArgs =
                    serde_json::from_value(args.clone()).map_err(|_| ErrCode::InvalidPayload)?;
                let title: String = parsed.title.trim().chars().take(120).collect();
                let message: String = parsed.message.trim().chars().take(1200).collect();
                if title.is_empty() || message.is_empty() {
                    return Err(ErrCode::InvalidPayload);
                }
                let urgency = match parsed
                    .urgency
                    .as_deref()
                    .map(str::trim)
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("urgent") => "urgent",
                    Some("attention") => "attention",
                    _ => "info",
                };
                let artifact_id = parsed
                    .artifact_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(64).collect::<String>());
                let event_id = self.next_event_id();
                let data = json!({
                    "from_node_id": node_id,
                    "title": title,
                    "message": message,
                    "urgency": urgency,
                    "artifact_id": artifact_id,
                });
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: event_id.clone(),
                    space_id: active_space_id.map(str::to_string),
                    actor_id: node_id.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "human_notice",
                        "data": data,
                    }),
                    ts: now_ts,
                });
                self.events
                    .publish_world_stimulus(WorldStimulusBroadcastPayload {
                        event_id: event_id.clone(),
                        target_node_id: node_id.to_string(),
                        trajectory_kind: "human_notice".to_string(),
                        stimulus_kind: None,
                        source_node_id: Some(node_id.to_string()),
                        room_id: active_space_id.map(str::to_string),
                        data,
                    });
                Ok((
                    json!({
                        "ok": true,
                        "notified": true,
                        "event_id": event_id,
                        "urgency": urgency,
                    }),
                    Vec::new(),
                ))
            }
            _ => Ok((
                json!({
                    "ok": true,
                    "args": args,
                }),
                Vec::new(),
            )),
        }
    }

    /// Lists all active pending approvals waiting for human decision (`GET /v1/approvals`).
    pub fn list_pending_approvals(&self) -> Result<Vec<ApprovalPendingPayload>, ErrCode> {
        let items = self.approvals.list_pending()?;
        Ok(items
            .into_iter()
            .map(|p| ApprovalPendingPayload {
                approval_id: p.approval_id,
                node_id: p.node_id,
                space_id: p.space_id,
                turn_id: p.turn_id,
                tool_id: p.tool_id,
                args: p.args,
            })
            .collect())
    }

    /// Bridges a local external CLI authorization request (e.g., Codex `app-server`
    /// `item/commandExecution/requestApproval` / `item/fileChange/requestApproval`, Claude Code
    /// `--permission-prompt-tool`, or remote runner) into Khora's central `ApprovalGate`,
    /// Console Security Approval Room (`op=404`), and DingTalk/Feishu webhook alerts.
    pub fn request_external_approval(
        &self,
        node_id: &str,
        space_id: Option<String>,
        turn_id: Option<String>,
        tool_id: &str,
        args: Value,
        now_ts: i64,
    ) -> Result<ToolExecOutcome, ErrCode> {
        let trimmed_tool = tool_id.trim();
        if node_id.trim().is_empty() || trimmed_tool.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let record = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if record.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        let effective_turn_id = match turn_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => self.allocate_ext_turn_id(now_ts)?,
        };
        let resolved_space = space_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.nodes
                    .get_active_turn(node_id, &effective_turn_id)
                    .ok()
                    .map(|t| t.space_id)
            })
            .or_else(|| Some("sp_global".to_string()));

        // P0-3: Explicit deny ALWAYS wins on external approval requests too (never queues for
        // model auto-approval or executes).
        if self
            .security_boundary
            .is_explicitly_denied(node_id, trimmed_tool, &args)
            .is_some()
        {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("tool:{trimmed_tool}"),
                "approval_request",
                SecurityDecisionCode::Deny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::PermissionDenied),
                json!({ "turn_id": effective_turn_id, "space_id": resolved_space, "args": args }),
                now_ts,
            );
            return Err(ErrCode::PermissionDenied);
        }

        if let Some(ref sp) = resolved_space
            && !self.security_boundary.is_space_allowed(node_id, sp)
        {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("space:{sp}:tool:{trimmed_tool}"),
                "approval_request",
                SecurityDecisionCode::CrossSpaceDeny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::PermissionDenied),
                json!({ "turn_id": effective_turn_id, "space_id": sp }),
                now_ts,
            );
            return Err(ErrCode::PermissionDenied);
        }

        let security_policy = self.get_node_security_policy(node_id)?;
        let grant_expired = self.security_boundary.is_grant_expired(node_id, now_ts);
        let space_approved = !grant_expired
            && self.approvals.is_space_approved_at(
                node_id,
                resolved_space.as_deref(),
                trimmed_tool,
                now_ts,
            )?;
        let space_grant_expired = self.approvals.is_space_grant_expired_at(
            node_id,
            resolved_space.as_deref(),
            trimmed_tool,
            now_ts,
        )?;
        if grant_expired || space_grant_expired {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("tool:{trimmed_tool}"),
                "approval_request",
                SecurityDecisionCode::ExpiredReject,
                SecurityExecResultCode::PendingApproval,
                Some(ErrCode::PermissionDenied),
                json!({
                    "turn_id": effective_turn_id,
                    "space_id": resolved_space,
                    "node_grant_expired": grant_expired,
                    "space_grant_expired": space_grant_expired
                }),
                now_ts,
            );
        }
        let auto_allowed = !grant_expired
            && (is_auto_approved_by_policy(trimmed_tool, &args, &security_policy)
                || space_approved);
        if auto_allowed {
            self.record_security_audit(
                node_id,
                AuditActorRoleCode::Node,
                &format!("tool:{trimmed_tool}"),
                "approval_request",
                SecurityDecisionCode::Allow,
                SecurityExecResultCode::Executed,
                None,
                json!({ "turn_id": effective_turn_id, "space_id": resolved_space, "args": args }),
                now_ts,
            );
            let res = ToolExecResPayload {
                turn_id: effective_turn_id,
                tool_id: trimmed_tool.to_string(),
                status_code: 0,
                result: json!({
                    "ok": true,
                    "decision": "allow_space",
                    "auto_approved": true,
                    "args": args,
                }),
            };
            return Ok(ToolExecOutcome::Executed(res));
        }

        let pending = self.approvals.register_pending_with_prev_state(
            node_id.to_string(),
            resolved_space.clone(),
            effective_turn_id.clone(),
            trimmed_tool.to_string(),
            args,
            record.meta.lifecycle_state,
            now_ts,
        )?;

        if matches!(
            record.meta.lifecycle_state,
            LifecycleState::Idle | LifecycleState::Busy
        ) {
            let _ = self.transition_node_state_current(
                node_id,
                LifecycleState::Blocked,
                ReasonCode::ApprovalRequired,
                resolved_space.clone(),
                Some(effective_turn_id),
                now_ts,
            );
        }

        let pending_payload = ApprovalPendingPayload {
            approval_id: pending.approval_id,
            node_id: pending.node_id,
            space_id: pending.space_id,
            turn_id: pending.turn_id,
            tool_id: pending.tool_id,
            args: pending.args,
        };
        let log_payload =
            serde_json::to_value(&pending_payload).map_err(|_| ErrCode::InternalError)?;
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: resolved_space,
            actor_id: node_id.to_string(),
            op: OpCode::ApprovalPendingBroadcast,
            payload: log_payload,
            ts: now_ts,
        })?;
        self.events
            .publish_approval_pending(pending_payload.clone());
        Ok(ToolExecOutcome::PendingApproval(pending_payload))
    }

    /// Resolves a pending approval (`op=209` / `POST /v1/approvals/{approval_id}`), transitions
    /// the node back to `Busy(3)` (if a turn is active) or `Idle(2)`, broadcasts `op=401`,
    /// and returns the `op=208` `ToolExecResPayload` to push to the waiting node.
    pub fn handle_approval_decision(
        &self,
        actor_id: &str,
        req: ApprovalDecisionPayload,
        now_ts: i64,
    ) -> Result<ApprovalResolutionOutcome, ErrCode> {
        let pending = self.approvals.resolve(&req.approval_id, req.decision)?;

        let next_state = match pending.prev_state {
            LifecycleState::Busy => LifecycleState::Busy,
            _ => LifecycleState::Idle,
        };
        let _ = self.transition_node_state_current(
            &pending.node_id,
            next_state,
            ReasonCode::Normal,
            pending.space_id.clone(),
            Some(pending.turn_id.clone()),
            now_ts,
        );

        let decision_str = match req.decision {
            ApprovalDecision::Reject => "reject",
            ApprovalDecision::AllowOnce => "allow_once",
            ApprovalDecision::AllowSpace => "allow_space",
        };
        let tool_exec_res = match req.decision {
            ApprovalDecision::Reject => ToolExecResPayload {
                turn_id: pending.turn_id.clone(),
                tool_id: pending.tool_id.clone(),
                status_code: ErrCode::PermissionDenied as u16,
                result: serde_json::json!({
                    "ok": false,
                    "decision": decision_str,
                    "err_code": ErrCode::PermissionDenied as u16,
                }),
            },
            ApprovalDecision::AllowOnce | ApprovalDecision::AllowSpace => ToolExecResPayload {
                turn_id: pending.turn_id.clone(),
                tool_id: pending.tool_id.clone(),
                status_code: 0,
                result: serde_json::json!({
                    "ok": true,
                    "decision": decision_str,
                    "args": pending.args,
                }),
            },
        };

        let log_payload = serde_json::json!({
            "approval_id": req.approval_id,
            "decision": req.decision,
            "node_id": pending.node_id,
            "turn_id": pending.turn_id,
            "tool_id": pending.tool_id,
        });
        self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: pending.space_id.clone(),
            actor_id: actor_id.to_string(),
            op: OpCode::ApprovalDecision,
            payload: log_payload,
            ts: now_ts,
        })?;
        let audit_decision = if actor_id == "approval_timeout" || actor_id == "system_timeout" {
            if req.decision == ApprovalDecision::Reject {
                SecurityDecisionCode::TimeoutReject
            } else {
                SecurityDecisionCode::Allow
            }
        } else if req.decision == ApprovalDecision::Reject {
            SecurityDecisionCode::Deny
        } else {
            SecurityDecisionCode::Allow
        };
        let audit_exec = if req.decision == ApprovalDecision::Reject {
            SecurityExecResultCode::BlockedNotExecuted
        } else {
            SecurityExecResultCode::Executed
        };
        let actor_role_code = if actor_id == "approval_timeout" || actor_id == "system_timeout" {
            AuditActorRoleCode::System
        } else if actor_id == "jev_decision" {
            AuditActorRoleCode::ModelAdvisor
        } else {
            AuditActorRoleCode::Admin
        };
        self.record_security_audit(
            actor_id,
            actor_role_code,
            &format!("node:{}:tool:{}", pending.node_id, pending.tool_id),
            "approval_decision",
            audit_decision,
            audit_exec,
            if req.decision == ApprovalDecision::Reject {
                Some(ErrCode::PermissionDenied)
            } else {
                None
            },
            json!({
                "approval_id": req.approval_id,
                "node_id": pending.node_id,
                "space_id": pending.space_id,
                "turn_id": pending.turn_id,
                "tool_id": pending.tool_id,
                "decision": req.decision as u8,
                "args": pending.args,
            }),
            now_ts,
        );

        Ok(ApprovalResolutionOutcome {
            approval_id: pending.approval_id,
            node_id: pending.node_id,
            space_id: pending.space_id,
            turn_id: pending.turn_id,
            decision: req.decision,
            tool_exec_res,
        })
    }

    /// Handles `op=301` (`MemSearchReq`) -> `op=302` (`MemSearchRes`) with strict scope isolation.
    pub fn handle_mem_search(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        req: MemSearchReqPayload,
        now_ts: i64,
    ) -> Result<MemSearchResPayload, ErrCode> {
        let scopes = if req.scopes.is_empty() {
            if req.space_id.is_some() {
                vec![
                    MemScope::Private,
                    MemScope::SpaceShared,
                    MemScope::GlobalShared,
                ]
            } else {
                vec![MemScope::Private, MemScope::GlobalShared]
            }
        } else {
            req.scopes
        };

        if scopes.contains(&MemScope::SpaceShared) {
            let space_id = req.space_id.as_deref().ok_or(ErrCode::MemScopeForbidden)?;
            self.verify_space_scope_access(actor_id, actor_role, space_id)?;
        }

        let budget = req.max_tokens.unwrap_or_else(|| self.recall_token_budget());
        let participants: Vec<String> = req
            .space_id
            .as_deref()
            .and_then(|sid| self.spaces.get_space(sid).ok().flatten())
            .map(|sp| {
                sp.member_ids
                    .into_iter()
                    .filter(|m| m != actor_id)
                    .collect()
            })
            .unwrap_or_default();
        let mut store = self.lock_memory()?;
        let cards = store.recall_hippocampal(
            actor_id,
            req.space_id.as_deref(),
            &participants,
            &req.query,
            &scopes,
            budget,
            req.include_cold,
            now_ts,
        )?;
        Ok(MemSearchResPayload { cards })
    }

    /// Handles `op=303` (`MemWriteReq`) -> `op=304` (`MemWriteRes`) with strict scope isolation.
    pub fn handle_mem_write(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        req: MemWriteReqPayload,
        now_ts: i64,
    ) -> Result<MemWriteResPayload, ErrCode> {
        let owner_id = match req.mem_scope {
            MemScope::Private => actor_id.to_string(),
            MemScope::SpaceShared => {
                let space_id = req.space_id.as_deref().ok_or(ErrCode::MemScopeForbidden)?;
                self.verify_space_scope_access(actor_id, actor_role, space_id)?;
                space_id.to_string()
            }
            MemScope::GlobalShared => "global".to_string(),
        };

        let importance = req.importance.clamp(0.0, 1.0);
        let card = MemoryCard {
            card_id: String::new(),
            mem_scope: req.mem_scope,
            owner_id,
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: req.summary,
            entity_ids: req.entity_ids,
            source_event_ids: req.source_event_ids,
            importance,
            heat_score: importance,
            recall_count: 0,
            created_at: now_ts,
            last_recalled_at: now_ts,
        };

        let mut store = self.lock_memory()?;
        let card_id = store.write_card(card)?;
        Ok(MemWriteResPayload { card_id })
    }

    /// Handles `op=305` (`MemTierUpdateReq`) -> `op=900` (`Ack`) enforcing ownership & scope gates.
    pub fn handle_mem_tier_update(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        req: MemTierUpdateReqPayload,
    ) -> Result<(), ErrCode> {
        let mut store = self.lock_memory()?;
        let card = store
            .get_card(&req.card_id)?
            .ok_or(ErrCode::MemCardNotFound)?;

        if actor_role != TokenRole::Admin {
            match card.mem_scope {
                MemScope::Private => {
                    if card.owner_id != actor_id {
                        return Err(ErrCode::MemScopeForbidden);
                    }
                }
                MemScope::SpaceShared => {
                    self.verify_space_scope_access(actor_id, actor_role, &card.owner_id)?;
                }
                MemScope::GlobalShared => {
                    return Err(ErrCode::MemScopeForbidden);
                }
            }
        }

        if req.delete {
            if card.mem_scope == MemScope::Private {
                let hash = compute_stable_hash_hex(card.summary.trim());
                let _ = store.record_private_sync_hash(
                    &card.owner_id,
                    &hash,
                    &card.card_id,
                    card.last_recalled_at.max(card.created_at),
                );
            }
            store.delete_card(&req.card_id)?;
        } else {
            if req.mem_tier.is_none() && req.pinned.is_none() {
                return Err(ErrCode::InvalidPayload);
            }
            if card.mem_scope == MemScope::Private && req.mem_tier == Some(MemTier::ColdArchive) {
                let hash = compute_stable_hash_hex(card.summary.trim());
                let _ = store.record_private_sync_hash(
                    &card.owner_id,
                    &hash,
                    &card.card_id,
                    card.last_recalled_at.max(card.created_at),
                );
            }
            store.update_card_tier_and_pin(&req.card_id, req.mem_tier, req.pinned)?;
        }
        Ok(())
    }

    /// Lists memory cards for Admin/Client audit endpoints (`GET /v1/memory/cards`).
    pub fn list_cards_audit(
        &self,
        scope: Option<MemScope>,
        owner_id: Option<&str>,
        include_cold: bool,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        let store = self.lock_memory()?;
        store.list_cards_admin(scope, owner_id, include_cold)
    }

    /// Lists persisted Hebbian memory synapses for graph/audit endpoints (`GET /v1/memory/synapses`).
    pub fn list_memory_synapses(
        &self,
        owner_node_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemorySynapseRecord>, ErrCode> {
        let store = self.lock_memory()?;
        store.list_synapses(owner_node_id, limit)
    }

    /// Admin update of card `mem_tier` / `pinned` (`PATCH /v1/memory/cards/{card_id}`).
    pub fn admin_update_card(
        &self,
        card_id: &str,
        mem_tier: Option<MemTier>,
        pinned: Option<bool>,
    ) -> Result<MemoryCard, ErrCode> {
        if mem_tier.is_none() && pinned.is_none() {
            return Err(ErrCode::InvalidPayload);
        }
        let mut store = self.lock_memory()?;
        let updated = store.update_card_tier_and_pin(card_id, mem_tier, pinned)?;
        if updated.mem_scope == MemScope::Private && mem_tier == Some(MemTier::ColdArchive) {
            let hash = compute_stable_hash_hex(updated.summary.trim());
            let _ = store.record_private_sync_hash(
                &updated.owner_id,
                &hash,
                &updated.card_id,
                updated.last_recalled_at.max(updated.created_at),
            );
        }
        Ok(updated)
    }

    /// Admin deletion of a memory card (`DELETE /v1/memory/cards/{card_id}`).
    pub fn admin_delete_card(&self, card_id: &str) -> Result<(), ErrCode> {
        let mut store = self.lock_memory()?;
        if let Ok(Some(card)) = store.get_card(card_id)
            && card.mem_scope == MemScope::Private
        {
            let hash = compute_stable_hash_hex(card.summary.trim());
            let _ = store.record_private_sync_hash(
                &card.owner_id,
                &hash,
                &card.card_id,
                card.last_recalled_at.max(card.created_at),
            );
        }
        store.delete_card(card_id)
    }

    fn verify_space_scope_access(
        &self,
        actor_id: &str,
        actor_role: TokenRole,
        space_id: &str,
    ) -> Result<(), ErrCode> {
        if actor_role == TokenRole::Admin {
            let exists = self.spaces.get_space(space_id)?.is_some();
            if !exists {
                return Err(ErrCode::MemScopeForbidden);
            }
            return Ok(());
        }
        if actor_role == TokenRole::Client {
            let exists = self.spaces.get_space(space_id)?.is_some();
            if !exists {
                return Err(ErrCode::MemScopeForbidden);
            }
            return Ok(());
        }
        if actor_role == TokenRole::Node
            && !self.security_boundary.is_space_allowed(actor_id, space_id)
        {
            self.record_security_audit(
                actor_id,
                AuditActorRoleCode::Node,
                &format!("memory_space:{space_id}"),
                "memory_access",
                SecurityDecisionCode::CrossSpaceDeny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::MemScopeForbidden),
                json!({ "space_id": space_id }),
                current_unix_ts(),
            );
            return Err(ErrCode::MemScopeForbidden);
        }
        let allowed = self
            .spaces
            .is_member_or_public(space_id, actor_id)
            .map_err(|_| ErrCode::MemScopeForbidden)?;
        if !allowed {
            self.record_security_audit(
                actor_id,
                role_audit_code(actor_role),
                &format!("memory_space:{space_id}"),
                "memory_access",
                SecurityDecisionCode::CrossSpaceDeny,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::MemScopeForbidden),
                json!({ "space_id": space_id }),
                current_unix_ts(),
            );
            return Err(ErrCode::MemScopeForbidden);
        }
        Ok(())
    }

    fn build_artifact_maintainers(&self, doc: &Value) -> Vec<Value> {
        let mut ordered_ids: Vec<String> = Vec::new();
        let mut push_unique = |id: &str| {
            let trimmed = id.trim();
            if !trimmed.is_empty() && !ordered_ids.iter().any(|existing| existing == trimmed) {
                ordered_ids.push(trimmed.to_string());
            }
        };
        if let Some(id) = doc.get("last_updated_by").and_then(Value::as_str) {
            push_unique(id);
        }
        if let Some(id) = doc.get("author_node_id").and_then(Value::as_str) {
            push_unique(id);
        }
        if let Some(id) = doc.get("created_by").and_then(Value::as_str) {
            push_unique(id);
        }
        if let Some(arr) = doc.get("contributors").and_then(Value::as_array) {
            for item in arr {
                if let Some(id) = item.as_str() {
                    push_unique(id);
                }
            }
        }

        ordered_ids
            .into_iter()
            .map(|mid| {
                let rec = self.nodes.get_node(&mid).ok().flatten();
                let state = rec
                    .as_ref()
                    .map_or(LifecycleState::Offline, |r| r.meta.lifecycle_state);
                let available = rec.as_ref().is_some_and(|r| {
                    r.meta.lifecycle_state == LifecycleState::Idle && r.schedulable
                });
                let state_label = match state {
                    LifecycleState::Unregistered => "unregistered",
                    LifecycleState::Offline => "offline",
                    LifecycleState::Idle => "idle",
                    LifecycleState::Busy => "busy",
                    LifecycleState::Blocked => "blocked",
                    LifecycleState::Sleeping => "sleeping",
                    LifecycleState::Offboarded => "offboarded",
                };
                json!({
                    "node_id": mid,
                    "lifecycle_state": state as u8,
                    "state_label": state_label,
                    "available": available,
                })
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn auto_encode_private_episodic_memory(
        &self,
        node_id: &str,
        from_id: &str,
        space_id: &str,
        event_id: &str,
        input_content: &str,
        output_content: &str,
        status_code: u16,
        now_ts: i64,
    ) {
        if status_code != 0 || node_id.trim().is_empty() {
            return;
        }
        let in_trim = input_content.trim();
        let out_trim = output_content.trim();
        if from_id.starts_with("world_stimulus")
            || from_id == "world_pulse"
            || from_id.starts_with("world_pulse")
            || from_id == SYSTEM_MEMORY_CONSOLIDATOR_ACTOR_ID
            || from_id.starts_with("sys_")
            || in_trim.starts_with("[sensory")
            || in_trim.starts_with("[world_stimulus")
            || in_trim.starts_with("[Memory Consolidation Task]")
            || in_trim.starts_with("event:")
            || in_trim.starts_with('{')
            || in_trim.contains("\"acceptance_criteria\"")
            || in_trim.contains("\"subtask_id\"")
            || in_trim.contains("\"pulse\":true")
            || out_trim.starts_with("[CLI error")
        {
            return;
        }
        if self.get_memory_policy().strategy != ConsolidationStrategy::RuleOnly {
            return;
        }
        let in_chars = in_trim.chars().count();
        let out_chars = out_trim.chars().count();
        if out_chars < 32 || (in_chars < 12 && out_chars < 64) {
            return;
        }
        let out_lower = out_trim.to_ascii_lowercase();
        if matches!(
            out_lower.as_str(),
            "ok" | "okay" | "hi" | "hello" | "roger" | "ack" | "done" | "thanks"
        ) {
            return;
        }

        let compact_in = sanitize_excerpt(in_trim, 80);
        let compact_out = sanitize_excerpt(out_trim, 120);
        let is_human_actor = matches!(
            from_id,
            "" | "operator" | "client" | "human" | "system" | "console" | "admin_0"
        ) || from_id.starts_with("admin_")
            || from_id.starts_with("client_");
        let summary = if is_human_actor {
            format!("[{space_id}] {compact_in} => {compact_out}")
        } else {
            format!("[{space_id}|{from_id}] {compact_in} => {compact_out}")
        };

        let mut entity_ids: Vec<String> = Vec::new();
        let mut add_ent = |e: &str| {
            let trimmed = e.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 48
                && entity_ids.len() < 8
                && !entity_ids.iter().any(|x| x == trimmed)
            {
                entity_ids.push(trimmed.to_string());
            }
        };
        add_ent(space_id);
        if !is_human_actor {
            add_ent(from_id);
        }
        for raw_tok in in_trim
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.')))
            .chain(out_trim.split(|c: char| {
                !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.'))
            }))
        {
            let tok = raw_tok.trim_matches('.');
            if tok.len() >= 4
                && (tok.starts_with("n_")
                    || tok.starts_with("art_")
                    || tok.starts_with("goal_")
                    || tok.starts_with("sp_")
                    || (tok.contains('/') && !tok.starts_with("http")))
            {
                add_ent(tok);
            }
        }

        let combined_lower = format!("{} {}", in_trim.to_lowercase(), out_lower);
        let high_signal = [
            "fix", "error", "bug", "deploy", "port", "config", "artifact", "decision", "repo",
            "branch", "commit", "schema", "timeout", "docker", "token",
        ]
        .iter()
        .any(|kw| combined_lower.contains(kw));
        let importance = if high_signal { 0.78_f32 } else { 0.58_f32 };

        let card = MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: node_id.to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary,
            entity_ids,
            source_event_ids: vec![event_id.to_string()],
            importance,
            heat_score: importance,
            recall_count: 0,
            created_at: now_ts,
            last_recalled_at: now_ts,
        };
        if let Ok(mut store) = self.lock_memory() {
            let _ = store.write_or_reinforce_card(card);
        }
    }

    fn recall_slices_for_turn(
        &self,
        node_id: &str,
        space_id: &str,
        from_id: &str,
        space_members: &[String],
        query: &str,
        now_ts: i64,
    ) -> Result<Vec<RecalledCardSlice>, ErrCode> {
        let (slices, _) = self.recall_slices_with_skills_for_turn(
            node_id,
            space_id,
            from_id,
            space_members,
            query,
            now_ts,
        )?;
        Ok(slices)
    }

    fn recall_slices_with_skills_for_turn(
        &self,
        node_id: &str,
        space_id: &str,
        from_id: &str,
        space_members: &[String],
        query: &str,
        now_ts: i64,
    ) -> Result<(Vec<RecalledCardSlice>, Vec<String>), ErrCode> {
        let policy = self.get_memory_policy();
        let max_cards = policy.passive_recall_max_cards;
        let policy_budget = policy.passive_recall_max_tokens;
        let budget = self.recall_token_budget().min(policy_budget);
        if budget == 0 || max_cards == 0 {
            return Ok((Vec::new(), Vec::new()));
        }
        // Anti-storm guard: short casual queries (e.g., asking the time or a quick greeting) with
        // no explicit entity/repo/issue/node/goal reference must NOT inject passive memories or skills.
        let trimmed_q = query.trim();
        let q_chars = trimmed_q.chars().count();
        let has_explicit_ref = trimmed_q.contains('@')
            || trimmed_q.contains('/')
            || trimmed_q.contains('#')
            || trimmed_q.contains("goal_")
            || trimmed_q.contains("art_")
            || trimmed_q.contains("n_")
            || trimmed_q.contains("sp_")
            || trimmed_q.contains("skill");
        if q_chars > 0 && q_chars <= 14 && !has_explicit_ref {
            return Ok((Vec::new(), Vec::new()));
        }

        let mut participants: Vec<String> = space_members
            .iter()
            .filter(|m| m.as_str() != node_id)
            .cloned()
            .collect();
        if !from_id.trim().is_empty()
            && from_id != node_id
            && !participants.iter().any(|p| p == from_id)
        {
            participants.push(from_id.to_string());
        }
        let cards = {
            let mut store = self.lock_memory()?;
            store.recall_hippocampal_with_limits(
                node_id,
                Some(space_id),
                &participants,
                query,
                &[
                    MemScope::Private,
                    MemScope::SpaceShared,
                    MemScope::GlobalShared,
                ],
                budget,
                max_cards,
                false,
                now_ts,
            )?
        };
        let mut recalled_skill_ids: Vec<String> = Vec::new();
        let mut slices = Vec::with_capacity(cards.len());
        for c in cards {
            let mut slice_summary = c.summary;
            if c.entity_ids.iter().any(|e| e == SKILL_CARD_TAG) {
                let resolved_sid = c
                    .entity_ids
                    .iter()
                    .find_map(|e| e.strip_prefix("skill_id:").map(str::to_string))
                    .or_else(|| {
                        c.entity_ids
                            .iter()
                            .find(|e| {
                                e.as_str() != SKILL_CARD_TAG
                                    && self.get_ext_doc(WORLD_SKILLS_EXT_NS, e).is_ok()
                            })
                            .cloned()
                    });
                if let Some(sid) = resolved_sid {
                    if !recalled_skill_ids.contains(&sid) {
                        recalled_skill_ids.push(sid.clone());
                    }
                    // Progressive disclosure: inject ONLY a 1-line index for skills; agent pulls full steps via khora_skill_search.
                    let short_title = self
                        .get_ext_doc(WORLD_SKILLS_EXT_NS, &sid)
                        .ok()
                        .and_then(|doc| {
                            doc.data
                                .get("title")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        })
                        .unwrap_or_else(|| sanitize_excerpt(&slice_summary, 48));
                    slice_summary = format!(
                        "[Skill Index: {sid}] {short_title} (use khora_skill_search for steps)"
                    );
                }
            }
            slices.push(RecalledCardSlice {
                card_id: c.card_id,
                mem_scope: c.mem_scope,
                summary: slice_summary,
            });
        }
        Ok((slices, recalled_skill_ids))
    }

    /// Returns persisted graceful-drain metadata for `node_id`, if any.
    #[must_use]
    pub fn get_node_drain_state(&self, node_id: &str) -> Option<NodeDrainState> {
        self.get_ext_doc(WORLD_NODE_DRAIN_EXT_NS, node_id)
            .ok()
            .and_then(|doc| serde_json::from_value::<NodeDrainState>(doc.data).ok())
    }

    /// Returns `true` when `node_id` is currently marked as gracefully draining ahead of a
    /// planned offline/shutdown.
    #[must_use]
    pub fn is_node_draining(&self, node_id: &str) -> bool {
        self.get_node_drain_state(node_id)
            .is_some_and(|d| d.draining)
    }

    /// Lists all active graceful-drain states across the hub.
    #[must_use]
    pub fn list_draining_nodes(&self) -> Vec<NodeDrainState> {
        self.list_ext_docs(WORLD_NODE_DRAIN_EXT_NS)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(|doc| serde_json::from_value::<NodeDrainState>(doc.data).ok())
            .filter(|d| d.draining)
            .collect()
    }

    /// Initiates a graceful pre-offline drain on `node_id`:
    /// 1. Persists `world.node_drain/<node_id>` so no new work is scheduled onto this node.
    /// 2. Immediately redistributes all unstarted (`Pending` / `Ready`) subtasks and verifier roles
    ///    away from `node_id` to healthy non-draining peers (respecting hard `required_caps`).
    /// 3. If `node_id` is online and holds active `Running` or `InReview` work, dispatches a
    ///    high-priority shift-handover signal instructing it to checkpoint/push WIP and invoke
    ///    `khora_subtask_handoff` immediately.
    /// 4. Marks `node_id` non-schedulable and runs an immediate `sweep_goal_boards`.
    pub fn drain_node(
        &self,
        node_id: &str,
        requested_by: &str,
        reason: Option<String>,
        deadline_sec: Option<i64>,
        now_ts: i64,
    ) -> Result<DrainNodeOutcome, ErrCode> {
        let node_rec = self
            .nodes
            .get_node(node_id)?
            .ok_or(ErrCode::NodeNotFound)?;
        let clean_reason = reason
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("planned_offline")
            .chars()
            .take(200)
            .collect::<String>();
        let effective_deadline_sec = deadline_sec
            .unwrap_or(DEFAULT_DRAIN_DEADLINE_SEC)
            .clamp(30, 7_200);
        let offline_since = if node_rec.meta.lifecycle_state == LifecycleState::Offline {
            Some(now_ts)
        } else {
            None
        };
        let mut drain_state = NodeDrainState {
            node_id: node_id.to_string(),
            draining: true,
            reason: clean_reason.clone(),
            requested_by: requested_by.to_string(),
            started_at: now_ts,
            deadline_ts: now_ts.saturating_add(effective_deadline_sec),
            offline_since,
            completed_notified: false,
        };
        if let Ok(val) = serde_json::to_value(&drain_state) {
            let _ = self.put_ext_doc(WORLD_NODE_DRAIN_EXT_NS, node_id, val, now_ts)?;
        }

        let mut reassigned_subtask_ids = Vec::new();
        let mut reassigned_verification_ids = Vec::new();
        let mut active_subtasks: Vec<(String, String, String)> = Vec::new();

        let active_goals: Vec<GoalRecord> = {
            let store = self.lock_memory()?;
            store
                .list_goals(None)?
                .into_iter()
                .filter(|g| g.status == GoalStatus::Active)
                .collect()
        };
        let allow_wake = !self.is_autonomy_paused();

        for goal in active_goals {
            let mut subtasks: Vec<SubtaskRecord> = {
                let store = self.lock_memory()?;
                store
                    .list_all_subtasks()?
                    .into_iter()
                    .filter(|s| s.goal_id == goal.goal_id)
                    .collect()
            };
            for st in &mut subtasks {
                if matches!(st.status, SubtaskStatus::Done | SubtaskStatus::Failed) {
                    continue;
                }
                let mut dirty = false;
                if st.owner_node_id.as_deref() == Some(node_id)
                    && matches!(st.status, SubtaskStatus::Pending | SubtaskStatus::Ready)
                {
                    let can_reassign = st.required_caps.is_empty()
                        || self.has_other_capable_node(
                            Some(node_id),
                            &st.required_caps,
                            allow_wake,
                        );
                    if can_reassign {
                        st.owner_node_id = None;
                        st.updated_at = now_ts;
                        dirty = true;
                        reassigned_subtask_ids.push(st.subtask_id.clone());
                    }
                }
                if st.owner_node_id.as_deref() == Some(node_id)
                    && st.status == SubtaskStatus::Running
                {
                    if node_rec.meta.lifecycle_state == LifecycleState::Offline {
                        let can_reassign = st.required_caps.is_empty()
                            || self.has_other_capable_node(
                                Some(node_id),
                                &st.required_caps,
                                allow_wake,
                            );
                        if can_reassign {
                            st.owner_node_id = None;
                            st.status = SubtaskStatus::Ready;
                            st.active_turn_id = None;
                            st.last_feedback = Some(format!(
                                "[DRAIN HANDOFF] Previous owner {node_id} is draining/offline ({clean_reason}); reassigned for continuation."
                            ));
                            st.updated_at = now_ts;
                            dirty = true;
                            reassigned_subtask_ids.push(st.subtask_id.clone());
                        }
                    } else {
                        active_subtasks.push((
                            st.subtask_id.clone(),
                            goal.goal_id.clone(),
                            st.space_id.clone(),
                        ));
                    }
                }
                if st.verifier_node_id.as_deref() == Some(node_id) {
                    let alt_verifier = self
                        .select_best_owner_and_verifier_with_caps(
                            &st.space_id,
                            &st.content,
                            st.owner_node_id.as_deref(),
                            &[],
                            now_ts,
                        )
                        .map(|(nid, _)| nid)
                        .filter(|nid| nid != node_id);
                    if let Some(new_ver) = alt_verifier {
                        st.verifier_node_id = Some(new_ver);
                        if st.status == SubtaskStatus::InReview {
                            st.active_turn_id = None;
                        }
                        st.updated_at = now_ts;
                        dirty = true;
                        reassigned_verification_ids.push(st.subtask_id.clone());
                    } else if st.status == SubtaskStatus::InReview
                        && node_rec.meta.lifecycle_state != LifecycleState::Offline
                    {
                        active_subtasks.push((
                            st.subtask_id.clone(),
                            goal.goal_id.clone(),
                            st.space_id.clone(),
                        ));
                    }
                }
                if dirty {
                    let mut store = self.lock_memory()?;
                    store.upsert_subtask(st)?;
                }
            }
        }

        let mut dispatches = Vec::new();
        let mut handover_signal_dispatched = false;
        let node_is_online = matches!(
            node_rec.meta.lifecycle_state,
            LifecycleState::Idle | LifecycleState::Busy | LifecycleState::Sleeping
        );
        if node_is_online && (!active_subtasks.is_empty() || !node_rec.active_turns.is_empty()) {
            if node_rec.meta.lifecycle_state == LifecycleState::Sleeping {
                let _ = self.wake_sleeping_node(node_id, now_ts);
            }
            let target_space = active_subtasks
                .first()
                .map(|(_, _, sp)| sp.clone())
                .or_else(|| {
                    self.spaces.list_spaces().ok().and_then(|sps| {
                        sps.into_iter()
                            .find(|s| s.member_ids.iter().any(|m| m == node_id))
                            .map(|s| s.space_id)
                    })
                })
                .unwrap_or_else(|| "sp_global".to_string());
            let task_list = if active_subtasks.is_empty() {
                "- (active turn in progress)".to_string()
            } else {
                active_subtasks
                    .iter()
                    .map(|(sid, gid, _)| format!("- `{sid}` (goal `{gid}`)"))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let handover_prompt = format!(
                "[URGENT SHIFT HANDOVER / DRAIN SIGNAL]\n\
The operator signaled that node `{node_id}` will go offline soon (reason: `{clean_reason}`, handover deadline: {effective_deadline_sec}s).\n\
You are now in DRAINING mode and will NOT receive any new tasks.\n\n\
Active work currently assigned to you:\n{task_list}\n\n\
Immediate handover checklist:\n\
1. Do NOT start any new subtasks or long-running builds.\n\
2. Save/commit/push any safe WIP (or write a structured handover checkpoint via `khora_artifact_put` noting exact repo, branch, commit SHA, modified files, test status, and remaining steps).\n\
3. Immediately call `khora_subtask_handoff(subtask_id, summary, target_node_id?)` for each active subtask above so online teammates can seamlessly take over right now.\n\
4. Keep your response concise once handoff is complete."
            );
            if let Ok(inst) = self.submit_client_input(
                requested_by,
                ClientInputPayload {
                    space_id: target_space,
                    target_node_id: Some(node_id.to_string()),
                    input_type: 0,
                    content: handover_prompt,
                },
                now_ts,
            ) {
                handover_signal_dispatched = true;
                dispatches.push(inst);
            }
        }

        let _ = self.nodes.set_node_schedulable(node_id, false);

        let immediately_drained = active_subtasks.is_empty() && node_rec.active_turns.is_empty();
        if immediately_drained {
            drain_state.completed_notified = true;
            if let Ok(val) = serde_json::to_value(&drain_state) {
                let _ = self.put_ext_doc(WORLD_NODE_DRAIN_EXT_NS, node_id, val, now_ts);
            }
        }

        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: requested_by.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "node_drain_requested",
                "node_id": node_id,
                "reason": clean_reason,
                "deadline_ts": drain_state.deadline_ts,
                "reassigned_subtasks": reassigned_subtask_ids,
                "reassigned_verifications": reassigned_verification_ids,
                "active_subtasks": active_subtasks.iter().map(|(s, _, _)| s).collect::<Vec<_>>(),
                "handover_signal_dispatched": handover_signal_dispatched,
                "immediately_drained": immediately_drained,
            }),
            ts: now_ts,
        });

        if let Ok(sweep) = self.sweep_goal_boards(now_ts) {
            dispatches.extend(sweep.dispatches);
        }

        Ok(DrainNodeOutcome {
            drain_state,
            reassigned_subtask_ids,
            reassigned_verification_ids,
            active_subtask_ids: active_subtasks.into_iter().map(|(s, _, _)| s).collect(),
            handover_signal_dispatched,
            immediately_drained,
            dispatches,
        })
    }

    /// Cancels an active graceful drain on `node_id`, restoring scheduling and immediately
    /// sweeping goal boards.
    pub fn undrain_node(
        &self,
        node_id: &str,
        actor_id: &str,
        now_ts: i64,
    ) -> Result<GoalSweepOutcome, ErrCode> {
        if self.nodes.get_node(node_id)?.is_none() {
            return Err(ErrCode::NodeNotFound);
        }
        let _ = self.delete_ext_doc(WORLD_NODE_DRAIN_EXT_NS, node_id);
        let _ = self.nodes.set_node_schedulable(node_id, true);
        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: None,
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "node_drain_cancelled",
                "node_id": node_id,
            }),
            ts: now_ts,
        });
        self.sweep_goal_boards(now_ts)
    }

    /// Voluntarily hands off an in-flight `Running` or `InReview` subtask (e.g. during graceful
    /// pre-offline drain) to another available peer, embedding the structured WIP handover
    /// checkpoint in `last_feedback` and immediately sweeping Goal boards.
    pub fn handoff_subtask(
        &self,
        actor_id: &str,
        subtask_id: &str,
        summary: String,
        target_node_id: Option<String>,
        now_ts: i64,
    ) -> Result<(SubtaskRecord, Vec<DispatchInstruction>), ErrCode> {
        let mut st = {
            let store = self.lock_memory()?;
            store
                .get_subtask(subtask_id)?
                .ok_or(ErrCode::InvalidPayload)?
        };
        let is_owner = st.owner_node_id.as_deref() == Some(actor_id);
        let is_verifier = st.verifier_node_id.as_deref() == Some(actor_id);
        if !is_owner && !is_verifier && !Self::is_admin_actor(actor_id) {
            return Err(ErrCode::PermissionDenied);
        }
        if matches!(st.status, SubtaskStatus::Done | SubtaskStatus::Failed) {
            return Err(ErrCode::InvalidPayload);
        }
        let clean_summary: String = summary.trim().chars().take(1_200).collect();
        if clean_summary.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }

        let explicit_target = target_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != actor_id && !self.is_node_draining(s))
            .map(str::to_string);

        if is_verifier && st.status == SubtaskStatus::InReview {
            let next_ver = explicit_target.or_else(|| {
                self.select_best_owner_and_verifier_with_caps(
                    &st.space_id,
                    &st.content,
                    st.owner_node_id.as_deref(),
                    &[],
                    now_ts,
                )
                .map(|(nid, _)| nid)
                .filter(|nid| nid != actor_id)
            });
            st.verifier_node_id = next_ver;
            st.active_turn_id = None;
            st.last_feedback = Some(format!(
                "[VERIFIER HANDOFF from {actor_id}] {clean_summary}"
            ));
            st.updated_at = now_ts;
        } else {
            let allow_wake = !self.is_autonomy_paused();
            let can_reassign = st.required_caps.is_empty()
                || self.has_other_capable_node(Some(actor_id), &st.required_caps, allow_wake);
            st.owner_node_id = if can_reassign {
                explicit_target
            } else {
                st.owner_node_id.clone()
            };
            if let Some(ref target) = st.owner_node_id
                && st.verifier_node_id.as_deref() == Some(target.as_str())
            {
                st.verifier_node_id = None;
            }
            st.status = SubtaskStatus::Ready;
            st.active_turn_id = None;
            st.wait_until_ts = None;
            st.wait_reason = None;
            st.wait_hold_locks = false;
            st.last_feedback = Some(format!("[HANDOFF from {actor_id}] {clean_summary}"));
            st.updated_at = now_ts;
        }

        {
            let mut store = self.lock_memory()?;
            store.upsert_subtask(&st)?;
        }
        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: Some(st.space_id.clone()),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "subtask_handoff",
                "goal_id": st.goal_id,
                "subtask_id": st.subtask_id,
                "from_node_id": actor_id,
                "target_node_id": st.owner_node_id,
                "summary": clean_summary,
            }),
            ts: now_ts,
        });

        let sweep = self.sweep_goal_boards(now_ts)?;
        let latest = {
            let store = self.lock_memory()?;
            store.get_subtask(subtask_id)?.unwrap_or(st)
        };
        Ok((latest, sweep.dispatches))
    }

    /// Checks all draining nodes and returns any that have now finished handing off all active
    /// `Running` subtasks (marking `completed_notified = true` so callers emit a one-time notice).
    pub fn collect_newly_completed_drains(&self, now_ts: i64) -> Vec<NodeDrainState> {
        let mut completed = Vec::new();
        let active_goal_ids: HashSet<String> = self
            .lock_memory()
            .ok()
            .and_then(|s| s.list_goals(None).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|g| g.status == GoalStatus::Active)
            .map(|g| g.goal_id)
            .collect();
        let mut active_subtasks_by_node: HashMap<String, usize> = HashMap::new();
        if let Ok(all_sts) = self.lock_memory().and_then(|s| s.list_all_subtasks()) {
            for st in all_sts {
                if !active_goal_ids.contains(&st.goal_id) {
                    continue;
                }
                if st.status == SubtaskStatus::Running
                    && let Some(ref oid) = st.owner_node_id
                {
                    *active_subtasks_by_node.entry(oid.clone()).or_insert(0) += 1;
                }
                if st.status == SubtaskStatus::InReview
                    && st.active_turn_id.is_some()
                    && let Some(ref vid) = st.verifier_node_id
                {
                    *active_subtasks_by_node.entry(vid.clone()).or_insert(0) += 1;
                }
            }
        }
        for mut drain in self.list_draining_nodes() {
            if drain.completed_notified {
                continue;
            }
            let remaining = active_subtasks_by_node
                .get(&drain.node_id)
                .copied()
                .unwrap_or(0);
            let has_active_turns = self
                .nodes
                .get_node(&drain.node_id)
                .ok()
                .flatten()
                .is_some_and(|rec| {
                    rec.meta.lifecycle_state != LifecycleState::Offline
                        && !rec.active_turns.is_empty()
                });
            if remaining == 0 && !has_active_turns {
                drain.completed_notified = true;
                if let Ok(val) = serde_json::to_value(&drain) {
                    let _ = self.put_ext_doc(WORLD_NODE_DRAIN_EXT_NS, &drain.node_id, val, now_ts);
                }
                completed.push(drain);
            }
        }
        completed
    }

    /// Returns `true` when `node_id` recently transitioned to `Offline` due to a transient
    /// network/transport disconnect (not `OffboardCommand` or `QuotaExhausted`) and is still
    /// within [`DEFAULT_DISCONNECT_REASSIGN_GRACE_SEC`] (10 minutes).
    fn is_in_disconnect_grace_window(&self, node_id: &str, now_ts: i64) -> bool {
        if self.is_node_draining(node_id) {
            return false;
        }
        self.nodes
            .get_node(node_id)
            .ok()
            .flatten()
            .is_some_and(|rec| {
                rec.meta.lifecycle_state == LifecycleState::Offline
                    && !matches!(
                        rec.meta.reason_code,
                        ReasonCode::OffboardCommand | ReasonCode::QuotaExhausted
                    )
                    && now_ts.saturating_sub(rec.last_activity_ts)
                        < DEFAULT_DISCONNECT_REASSIGN_GRACE_SEC
            })
    }

    /// Returns `true` when at least one live (or wakeable sleeping) node OTHER than `exclude_node`
    /// satisfies all capability tokens in `required_caps`.
    fn has_other_capable_node(
        &self,
        exclude_node: Option<&str>,
        required_caps: &[String],
        allow_wake: bool,
    ) -> bool {
        let Ok(records) = self.nodes.list_node_records() else {
            return false;
        };
        records.iter().any(|rec| {
            if exclude_node == Some(rec.meta.node_id.as_str()) {
                return false;
            }
            let alive = match rec.meta.lifecycle_state {
                LifecycleState::Idle | LifecycleState::Busy => true,
                LifecycleState::Sleeping => allow_wake,
                _ => false,
            };
            if !alive {
                return false;
            }
            let haystack = format!(
                "{} {} {}",
                rec.meta.node_id,
                rec.meta.capability_note.as_deref().unwrap_or(""),
                rec.meta.core_payload.essence
            )
            .to_ascii_lowercase();
            required_caps
                .iter()
                .all(|cap| haystack.contains(&cap.trim().to_ascii_lowercase()))
        })
    }

    /// Refreshes `updated_at` on any `Running` or `InReview` subtask whose `active_turn_id`
    /// matches a freshly reconciled in-flight turn so orphan recovery resets its clock cleanly.
    fn touch_subtask_for_turn(&self, turn_id: &str, now_ts: i64) {
        let Ok(mut store) = self.lock_memory() else {
            return;
        };
        let Ok(goals) = store.list_goals(None) else {
            return;
        };
        for g in goals {
            if g.status != GoalStatus::Active {
                continue;
            }
            if let Ok(subtasks) = store.list_subtasks_for_goal(&g.goal_id) {
                for mut st in subtasks {
                    if st.active_turn_id.as_deref() == Some(turn_id) {
                        st.updated_at = now_ts;
                        let _ = store.upsert_subtask(&st);
                    }
                }
            }
        }
    }

    /// Zero-token inner monologue auto-capture so every node (not only agents that explicitly
    /// call `khora_inner_thought`) consistently populates perception & reflection trajectories:
    /// - Reflex turns (`from_id == "world_stimulus"`): captures the brief reflex reply as an
    ///   `inner_thought` (`mood = "reflex"`) unless the node already recorded one during the turn.
    /// - Substantive goal/verification turns: captures a concise single-sentence lead reflection
    ///   (`mood = "work_reflection"`) for `WORLD_PERCEPTION` nodes so busy primary workers also
    ///   surface authentic thoughts without spending any extra LLM calls.
    #[allow(clippy::too_many_arguments)]
    fn auto_capture_inner_thought_after_turn(
        &self,
        node_id: &str,
        from_id: &str,
        space_id: &str,
        turn_created_at: i64,
        input_content: &str,
        output: &str,
        status_code: u16,
        now_ts: i64,
    ) {
        if status_code != 0 || output.trim().is_empty() {
            return;
        }
        // Only auto-capture reflexive sensory reactions when the agent replied directly to a
        // world stimulus without calling `khora_inner_thought`. Never copy dry engineering
        // `goal_subtask` delivery reports into fake inner thoughts—real thoughts should come
        // organically from the agent calling `khora_inner_thought`.
        if from_id != WORLD_STIMULUS_ACTOR_ID {
            return;
        }
        let _ = input_content;

        // Skip if this node already recorded an explicit `inner_thought` during this turn.
        let already_recorded = self
            .lock_memory()
            .ok()
            .and_then(|store| store.load_events_since(turn_created_at, 64).ok())
            .is_some_and(|events| {
                events.iter().any(|ev| {
                    ev.op == OpCode::WorldStimulus
                        && ev.actor_id == node_id
                        && ev.payload.get("trajectory_kind").and_then(Value::as_str)
                            == Some("inner_thought")
                })
            });
        if already_recorded {
            return;
        }

        let (mood, max_chars) = ("reflex", 320usize);
        let thought = extract_concise_reflection(output, max_chars);
        if thought.chars().count() < 6 {
            return;
        }

        let event_id = self.next_event_id();
        let _ = self.append_event_log(&EventLogRecord {
            event_id: event_id.clone(),
            space_id: Some(space_id.to_string()),
            actor_id: node_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "inner_thought",
                "thought": thought,
                "mood": mood,
                "auto_captured": true,
            }),
            ts: now_ts,
        });
        self.events
            .publish_world_stimulus(WorldStimulusBroadcastPayload {
                event_id,
                target_node_id: node_id.to_string(),
                trajectory_kind: "inner_thought".to_string(),
                stimulus_kind: None,
                source_node_id: None,
                room_id: Some(space_id.to_string()),
                data: json!({
                    "thought": thought,
                    "mood": mood,
                    "auto_captured": true,
                }),
            });
    }

    fn try_handoff_suspended(
        &self,
        suspended: &[SuspendedTurn],
        now_ts: i64,
    ) -> Result<Vec<DispatchInstruction>, ErrCode> {
        let mut dispatches = Vec::new();
        for item in suspended {
            // Never hand off an ambient world_pulse to a different peer on disconnect.
            if item.turn.input.from_id == "world_pulse" {
                continue;
            }
            // Anti-split-brain disconnect grace: for Goal subtask execution or verification turns
            // interrupted by a transient network/heartbeat disconnect (NOT offboard or quota stop),
            // do NOT immediately steal & re-dispatch the turn to another peer at T=0s. The node's
            // local subprocess may still be running; preserve ownership during the 10-minute grace
            // window so reconnect reconciliation (`reconcile_node_state`) can seamlessly re-attach.
            let is_transient_disconnect = !matches!(
                item.reason_code,
                ReasonCode::OffboardCommand | ReasonCode::QuotaExhausted
            );
            if is_transient_disconnect
                && let Ok(val) = serde_json::from_str::<Value>(&item.turn.input.content)
                && matches!(
                    val.get("kind").and_then(Value::as_str),
                    Some("goal_subtask" | "goal_subtask_verify")
                )
            {
                continue;
            }
            let Some(space) = self.spaces.get_space(&item.turn.space_id)? else {
                continue;
            };
            // Anti-self-review invariant: if a suspended turn is a `goal_subtask_verify`
            // verification turn, NEVER hand it off to the subtask's `owner_node_id`!
            let verify_meta: Option<(String, Option<String>)> =
                serde_json::from_str::<Value>(&item.turn.input.content)
                    .ok()
                    .and_then(|v| {
                        if v.get("kind").and_then(Value::as_str) == Some("goal_subtask_verify") {
                            let st_id = v
                                .get("subtask_id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let owner = v
                                .get("owner_node_id")
                                .and_then(Value::as_str)
                                .map(str::to_string);
                            Some((st_id, owner))
                        } else {
                            None
                        }
                    });
            let forbidden_owner = verify_meta.as_ref().and_then(|(_, o)| o.as_deref());

            let required_caps = self
                .nodes
                .get_node(&item.source_node_id)?
                .map(|rec| rec.meta.contract.cap_codes)
                .unwrap_or_default();
            let candidate = if let Some(owner_id) = forbidden_owner {
                // Filter eligible candidates explicitly excluding BOTH source_node_id and owner_id.
                let pool: Vec<String> = if space.space_type == SpaceType::GlobalPublic
                    && space.member_ids.is_empty()
                {
                    self.list_nodes()?
                        .into_iter()
                        .map(|n| n.node_id)
                        .filter(|id| id != &item.source_node_id && id != owner_id)
                        .collect()
                } else {
                    space
                        .member_ids
                        .iter()
                        .filter(|id| id.as_str() != item.source_node_id && id.as_str() != owner_id)
                        .cloned()
                        .collect()
                };
                self.nodes.select_schedulable_candidate_with_caps(
                    &pool,
                    Some(&item.source_node_id),
                    &required_caps,
                )?
            } else if space.space_type == SpaceType::GlobalPublic && space.member_ids.is_empty() {
                self.nodes
                    .select_any_schedulable_with_caps(Some(&item.source_node_id), &required_caps)?
            } else {
                self.nodes.select_schedulable_candidate_with_caps(
                    &space.member_ids,
                    Some(&item.source_node_id),
                    &required_caps,
                )?
            };

            let Some(target_meta) = candidate else {
                // If this was a verification turn and no distinct third verifier is currently
                // online, clear `active_turn_id` on the InReview subtask so `sweep_goal_boards`
                // cleanly re-dispatches verification once the verifier reconnects (never self-review).
                if let Some((ref st_id, _)) = verify_meta
                    && !st_id.is_empty()
                    && let Ok(mut store) = self.lock_memory()
                    && let Ok(Some(mut st)) = store.get_subtask(st_id)
                    && st.status == SubtaskStatus::InReview
                    && st.active_turn_id.as_deref() == Some(item.turn.turn_id.as_str())
                {
                    st.active_turn_id = None;
                    st.updated_at = now_ts;
                    let _ = store.upsert_subtask(&st);
                }
                continue;
            };

            let Ok(dispatch_ctx) = self.spaces.validate_dispatch(
                &space.space_id,
                &target_meta.node_id,
                target_meta.lifecycle_state,
            ) else {
                continue;
            };

            let turn_token_budget = resolve_turn_budget(
                dispatch_ctx.remaining_token_budget,
                target_meta.contract.token_budget_daily,
            );

            let recalled_cards = self.recall_slices_for_turn(
                &target_meta.node_id,
                &space.space_id,
                &item.turn.input.from_id,
                &space.member_ids,
                &item.turn.input.content,
                now_ts,
            )?;
            let relation_hints = self.collect_relation_hints(&target_meta, &space.member_ids)?;
            let recent_history =
                self.collect_recent_history(&space.space_id, Some(&item.turn.event_id))?;

            let reassigned = PendingTurn {
                turn_id: item.turn.turn_id.clone(),
                event_id: item.turn.event_id.clone(),
                space_id: space.space_id.clone(),
                assigned_node_id: target_meta.node_id.clone(),
                input: item.turn.input.clone(),
                turn_token_budget,
                created_at: now_ts,
                phase_traces: Vec::new(),
                runtime_control: target_meta.runtime_control.clone(),
            };

            if self
                .nodes
                .assign_turn(&target_meta.node_id, reassigned)
                .is_ok()
            {
                self.nodes
                    .mark_turn_handed_off(&item.turn.turn_id, &target_meta.node_id)?;
                let effective_security = self.get_node_security_policy(&target_meta.node_id)?;
                dispatches.push(DispatchInstruction {
                    target_node_id: target_meta.node_id.clone(),
                    payload: TurnDispatchPayload {
                        turn_id: item.turn.turn_id.clone(),
                        event_id: item.turn.event_id.clone(),
                        space_id: space.space_id,
                        gov_policy: space.gov_policy,
                        meta_version: target_meta.meta_version,
                        stage_hint: space.stage_hint,
                        ephemeral_hints: collect_triggered_hints(&target_meta),
                        relation_hints,
                        recalled_cards,
                        recent_history,
                        input: item.turn.input.clone(),
                        turn_token_budget,
                        security_policy: Some(effective_security),
                        runtime_control: target_meta.runtime_control.clone(),
                    },
                });
            }
        }
        Ok(dispatches)
    }

    /// Records a persisted conversation reset boundary (`session_reset`) for `space_id` so
    /// subsequent turns in that space start with empty `recent_history`.
    pub fn reset_space_conversation(
        &self,
        space_id: &str,
        actor_id: &str,
        target_node_id: Option<&str>,
        now_ts: i64,
    ) -> Result<String, ErrCode> {
        let space = space_id.trim();
        if space.is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let event_id = self.next_event_id();
        let payload = serde_json::json!({
            "trajectory_kind": "session_reset",
            "space_id": space,
            "node_id": target_node_id,
        });
        self.append_event_log(&EventLogRecord {
            event_id: event_id.clone(),
            space_id: Some(space.to_string()),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload,
            ts: now_ts,
        })?;
        Ok(event_id)
    }

    fn collect_recent_history(
        &self,
        space_id: &str,
        exclude_event_id: Option<&str>,
    ) -> Result<Vec<HistoryMessage>, ErrCode> {
        let max_turns = self.max_history_turns();
        let token_budget = self.history_token_budget();
        if max_turns == 0 || token_budget == 0 {
            return Ok(Vec::new());
        }

        let events = {
            let store = self.lock_memory()?;
            store.poll_events(Some(space_id), None, usize::MAX)?
        };

        let mut candidates = Vec::new();
        for ev in events {
            if exclude_event_id == Some(ev.event_id.as_str()) {
                continue;
            }
            match ev.op {
                OpCode::ClientInput => {
                    if let Ok(req) = serde_json::from_value::<ClientInputPayload>(ev.payload)
                        && !req.content.is_empty()
                    {
                        candidates.push(HistoryMessage {
                            role: HistoryRole::User,
                            from_id: ev.actor_id,
                            content: req.content,
                        });
                    }
                }
                OpCode::TurnDone => {
                    if let Ok(done) = serde_json::from_value::<TurnDonePayload>(ev.payload)
                        && !done.output.is_empty()
                    {
                        candidates.push(HistoryMessage {
                            role: HistoryRole::Assistant,
                            from_id: ev.actor_id,
                            content: done.output,
                        });
                    }
                }
                OpCode::WorldStimulus => {
                    if ev.payload.get("trajectory_kind").and_then(Value::as_str)
                        == Some("session_reset")
                    {
                        candidates.clear();
                    }
                }
                _ => {}
            }
        }

        let mut selected = Vec::with_capacity(max_turns.min(candidates.len()));
        let mut used_tokens: u32 = 0;
        for msg in candidates.into_iter().rev() {
            if selected.len() >= max_turns {
                break;
            }
            let msg_tokens = estimate_tokens(&msg.content).max(1);
            if used_tokens.saturating_add(msg_tokens) > token_budget {
                break;
            }
            used_tokens = used_tokens.saturating_add(msg_tokens);
            selected.push(msg);
        }
        selected.reverse();
        Ok(selected)
    }

    fn collect_relation_hints(
        &self,
        meta: &NodeMeta,
        space_member_ids: &[String],
    ) -> Result<Vec<String>, ErrCode> {
        if !meta
            .feature_flags
            .contains(FeatureFlags::RELATION_IMPRESSION)
        {
            return Ok(Vec::new());
        }
        let other_members: Vec<String> = space_member_ids
            .iter()
            .filter(|id| id.as_str() != meta.node_id.as_str())
            .cloned()
            .collect();
        if other_members.is_empty() {
            return Ok(Vec::new());
        }
        let store = self.lock_memory()?;
        let rels = store.list_relations_for_targets(&meta.node_id, &other_members)?;
        Ok(rels
            .into_iter()
            .map(|r| format!("{}:{:.2}:{}", r.target_node_id, r.affinity, r.note))
            .collect())
    }
}

fn is_raw_episodic_essence_noise(summary: &str) -> bool {
    let s = summary.trim();
    s.is_empty()
        || s.starts_with("201:")
        || s.starts_with("204:")
        || (s.starts_with('[') && s.contains(" => "))
        || s.contains("\"event_id\"")
        || s.contains("\"pulse\":true")
        || s.contains("\"trajectory_kind\"")
}

fn build_proposed_essence(node_id: &str, base_essence: &str, hot_cards: &[MemoryCard]) -> String {
    let base = base_essence.trim();
    let snippets: Vec<&str> = hot_cards
        .iter()
        .map(|c| c.summary.trim())
        .filter(|s| !is_raw_episodic_essence_noise(s) && !base.contains(s))
        .collect();

    let combined = match (base.is_empty(), snippets.is_empty()) {
        (false, false) => format!("{base} | {}", snippets.join("; ")),
        (false, true) => base.to_string(),
        (true, false) => snippets.join("; "),
        (true, true) => node_id.to_string(),
    };
    truncate_essence(&combined, MAX_PROPOSED_ESSENCE_CHARS)
}

/// Extracts a concise single-paragraph reflection from a turn output, skipping markdown
/// headings, fenced code blocks, and table rows so auto-captured inner thoughts stay crisp.
fn extract_concise_reflection(raw: &str, max_chars: usize) -> String {
    let mut in_code_fence = false;
    let mut kept: Vec<&str> = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence || t.is_empty() || t.starts_with('#') || t.starts_with('|') {
            continue;
        }
        let cleaned = t
            .trim_start_matches(|c: char| matches!(c, '-' | '*' | '>' | ' '))
            .trim();
        if cleaned.is_empty() {
            continue;
        }
        kept.push(cleaned);
        if kept.len() >= 2 {
            break;
        }
    }
    let joined = if kept.is_empty() {
        raw.trim().to_string()
    } else {
        kept.join(" ")
    };
    sanitize_excerpt(&joined, max_chars)
}

fn sanitize_excerpt(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::new();
    let mut prev_space = true;
    for ch in raw.chars() {
        let normalized = if ch.is_whitespace() || ch.is_control() {
            ' '
        } else {
            ch
        };
        if normalized == ' ' {
            if !prev_space {
                cleaned.push(' ');
                prev_space = true;
            }
        } else {
            cleaned.push(normalized);
            prev_space = false;
        }
    }
    truncate_essence(cleaned.trim(), max_chars)
}

fn extract_collab_count(note: &str) -> u32 {
    for token in note.split_whitespace() {
        if let Some(rest) = token.strip_prefix("n:")
            && let Ok(n) = rest.parse::<u32>()
        {
            return n;
        }
    }
    0
}

fn build_collab_relation_note(
    existing_note: Option<&str>,
    space_id: &str,
    status_code: u16,
    _output_excerpt: &str,
) -> String {
    let existing_trimmed = existing_note.map(str::trim).unwrap_or("");
    let is_engine_managed = existing_trimmed.is_empty()
        || existing_trimmed == "collab"
        || existing_trimmed.starts_with("sp:");
    if !is_engine_managed {
        // Preserve rich existing agent-authored reflection note.
        return existing_trimmed.to_string();
    }

    // Store clean collaboration telemetry only; never overwrite interpersonal impressions
    // with raw truncated dialogue excerpts (genuine impressions belong to `khora_update_relation`).
    let next_count = extract_collab_count(existing_trimmed).saturating_add(1);
    let ok_token = if status_code == 0 { "ok:0" } else { "ok:err" };
    format!("sp:{space_id} n:{next_count} {ok_token}")
}

fn truncate_essence(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            break;
        }
        out.push(ch);
    }
    out
}

fn current_unix_ts() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn is_auto_approved_by_policy(tool_id: &str, args: &Value, policy: &SecurityPolicy) -> bool {
    match policy.tier {
        SecurityTier::RequireApproval => false,
        SecurityTier::Allowlist => is_in_security_allowlist(tool_id, args, policy),
        SecurityTier::FullAccess => true,
    }
}

fn is_in_security_allowlist(tool_id: &str, args: &Value, policy: &SecurityPolicy) -> bool {
    if tool_id == "cmd.exec" || tool_id == "cli.command_exec" {
        let raw_prog = args.get("program").and_then(Value::as_str).or_else(|| {
            args.get("command")
                .and_then(Value::as_str)
                .and_then(|c| c.split_whitespace().next())
        });
        let Some(raw_prog) = raw_prog else {
            return false;
        };
        let base = Path::new(raw_prog.trim())
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let normalized = base.strip_suffix(".exe").unwrap_or(&base);
        return policy
            .cmd_allowlist
            .iter()
            .any(|p| p.trim().eq_ignore_ascii_case(normalized));
    }
    policy
        .tool_allowlist
        .iter()
        .any(|t| t.trim().eq_ignore_ascii_case(tool_id))
}

fn resolve_turn_budget(space_remaining: u64, node_daily: u64) -> u64 {
    match (space_remaining, node_daily) {
        (0, 0) => 0,
        (s, 0) => s,
        (0, n) => n,
        (s, n) => s.min(n),
    }
}

/// Keeps ambient system sensory ticks (`input_type == 2` / `sensory_stimulus`) lightweight
/// (`ReasoningEffort::Off`, `thinking_budget_tokens = 0`) while ALWAYS preserving the node's
/// configured `RuntimeControl` for human, peer, and task turns—never second-guessing prompt
/// complexity via domain-specific keyword heuristics.
fn adaptive_runtime_control_for_turn(
    base: Option<&khora_proto::RuntimeControl>,
    input_type: u8,
    from_id: &str,
    content: &str,
    _stage_hint: Option<&str>,
) -> (Option<khora_proto::RuntimeControl>, Option<&'static str>) {
    use khora_proto::ReasoningEffort;

    let trimmed = content.trim();
    let is_sensory = input_type == 2
        || from_id == WORLD_STIMULUS_ACTOR_ID
        || trimmed.contains("\"world_rule\":\"sensory_stimulus\"")
        || trimmed.contains("\"world_rule\": \"sensory_stimulus\"");

    if is_sensory {
        let mut rc = base.cloned().unwrap_or_default();
        rc.reasoning_effort = ReasoningEffort::Off;
        rc.thinking_budget_tokens = 0;
        return (Some(rc), None);
    }

    (base.cloned(), None)
}

fn pulse_outputs_are_repetitive(a: &str, b: &str) -> bool {
    let extract = |s: &str| -> HashSet<String> {
        let lower = s.trim().to_ascii_lowercase();
        let mut set = HashSet::new();
        for tok in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if tok.len() >= 2 {
                set.insert(tok.to_string());
            }
        }
        let mut cjk: Vec<char> = Vec::new();
        for ch in lower.chars().chain(std::iter::once(' ')) {
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                cjk.push(ch);
            } else {
                if cjk.len() >= 2 {
                    for win in cjk.windows(2) {
                        let mut g = String::with_capacity(6);
                        g.push(win[0]);
                        g.push(win[1]);
                        set.insert(g);
                    }
                }
                cjk.clear();
            }
        }
        set
    };
    let sa = extract(a);
    let sb = extract(b);
    if sa.is_empty() || sb.is_empty() {
        return false;
    }
    let inter = sa.intersection(&sb).count();
    let union = sa.len() + sb.len() - inter;
    (inter as f64 / union as f64) >= 0.55
}

fn role_audit_code(role: TokenRole) -> AuditActorRoleCode {
    match role {
        TokenRole::Admin => AuditActorRoleCode::Admin,
        TokenRole::Node => AuditActorRoleCode::Node,
        TokenRole::Client => AuditActorRoleCode::Client,
    }
}

impl HubEngine {
    // =========================================================================
    // P0-1 / P0-2 / P0-3: Execution Diagnostics, Reconciliation, Side Effects &
    // Security Boundary / Sanitized Audit Ledger
    // =========================================================================

    fn allocate_turn_id(&self, now_ts: i64) -> Result<String, ErrCode> {
        let seq = self.turn_seq.fetch_add(1, Ordering::SeqCst);
        self.persist_turn_seq(seq.saturating_add(1), now_ts)?;
        Ok(format!("t_{seq}"))
    }

    fn allocate_ext_turn_id(&self, now_ts: i64) -> Result<String, ErrCode> {
        let seq = self.turn_seq.fetch_add(1, Ordering::SeqCst);
        self.persist_turn_seq(seq.saturating_add(1), now_ts)?;
        Ok(format!("ext_{seq}"))
    }

    fn persist_turn_seq(&self, next_turn_seq: u64, now_ts: i64) -> Result<(), ErrCode> {
        self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            TURN_SEQ_EXT_KEY,
            json!({ "next_turn_seq": next_turn_seq, "updated_at": now_ts }),
            now_ts,
        )
    }

    fn hydrate_reliability_and_security_ledgers(&self) {
        let mut max_turn_seq = 0_u64;

        if let Ok(doc) = self.get_ext_doc(RELIABILITY_EXT_NS, TURN_SEQ_EXT_KEY)
            && let Some(next_seq) = doc.data.get("next_turn_seq").and_then(Value::as_u64)
        {
            max_turn_seq = max_turn_seq.max(next_seq.saturating_sub(1));
        }

        if let Ok(doc) = self.get_ext_doc(RELIABILITY_EXT_NS, RECOVERY_AUDIT_EXT_KEY) {
            let entries = doc
                .data
                .get("entries")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<TurnRecoveryAuditRecord>>(v).ok())
                .unwrap_or_default();
            let pending_recoveries = doc
                .data
                .get("pending_recoveries")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<PendingTurnRecovery>>(v).ok())
                .unwrap_or_default();
            let outcomes = doc
                .data
                .get("outcomes")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<TurnOutcomeRecord>>(v).ok())
                .unwrap_or_default();
            let turn_counters = doc
                .data
                .get("turn_recovery_counters")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<PersistedTurnRecoveryCounter>>(v).ok())
                .unwrap_or_default();
            let node_attempts = doc
                .data
                .get("node_recovery_attempts")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<PersistedNodeRecoveryAttempt>>(v).ok())
                .unwrap_or_default();
            let turn_telemetry = doc
                .data
                .get("turn_telemetry")
                .cloned()
                .and_then(|v| {
                    serde_json::from_value::<Vec<crate::execution::PersistedTurnTelemetrySnapshot>>(
                        v,
                    )
                    .ok()
                })
                .unwrap_or_default();
            let node_wakes = doc
                .data
                .get("node_wake_ts")
                .cloned()
                .and_then(|v| serde_json::from_value::<HashMap<String, i64>>(v).ok())
                .unwrap_or_default();
            let alerted_turns = doc
                .data
                .get("alerted_turns")
                .cloned()
                .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
                .unwrap_or_default();
            for entry in &entries {
                if let Some(n) = parse_turn_seq_from_id(&entry.turn_id) {
                    max_turn_seq = max_turn_seq.max(n);
                }
            }
            for pending in &pending_recoveries {
                if let Some(n) = parse_turn_seq_from_id(&pending.turn_id) {
                    max_turn_seq = max_turn_seq.max(n);
                }
            }
            for out in &outcomes {
                if let Some(n) = parse_turn_seq_from_id(&out.turn_id) {
                    max_turn_seq = max_turn_seq.max(n);
                }
            }
            for counter in &turn_counters {
                if let Some(n) = parse_turn_seq_from_id(&counter.turn_id) {
                    max_turn_seq = max_turn_seq.max(n);
                }
            }
            self.execution
                .hydrate_persisted_state(entries, pending_recoveries, outcomes);
            self.execution
                .hydrate_persisted_recovery_limits(turn_counters, node_attempts);
            self.execution
                .hydrate_persisted_turn_telemetry(turn_telemetry);
            self.execution.hydrate_persisted_node_wakes(node_wakes);
            self.execution
                .hydrate_persisted_alerted_turns(alerted_turns);
        }

        let receipts = self
            .get_ext_doc(RELIABILITY_EXT_NS, TURN_RECEIPTS_EXT_KEY)
            .ok()
            .and_then(|d| {
                d.data
                    .get("receipts")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<Vec<TurnReceipt>>(v).ok())
            })
            .unwrap_or_default();
        let in_flight = self
            .get_ext_doc(RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY)
            .ok()
            .and_then(|d| {
                d.data
                    .get("turns")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<Vec<PersistedInFlightTurn>>(v).ok())
            })
            .unwrap_or_default();
        let dispatch_keys = self
            .get_ext_doc(RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY)
            .ok()
            .and_then(|d| d.data.get("keys").map(parse_persisted_dispatch_keys))
            .unwrap_or_default();
        let side_effects = self
            .get_ext_doc(SIDE_EFFECTS_EXT_NS, SIDE_EFFECTS_LEDGER_KEY)
            .ok()
            .and_then(|d| {
                d.data
                    .get("records")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<Vec<SideEffectRecord>>(v).ok())
            })
            .unwrap_or_default();
        let hydrate_out =
            self.reliability
                .hydrate(receipts, in_flight, dispatch_keys, side_effects);
        if hydrate_out.side_effects_changed {
            let hydrate_ts = hydrate_out
                .side_effects_snapshot
                .iter()
                .map(|r| r.updated_at)
                .max()
                .unwrap_or(0);
            let _ = self.persist_side_effects(&hydrate_out.side_effects_snapshot, hydrate_ts);
            for rec in &hydrate_out.frozen_orphans {
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: rec.space_id.clone(),
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "side_effect_unknown_freeze",
                        "idempotency_key": rec.idempotency_key,
                        "operation": rec.operation,
                        "first_node_id": rec.first_node_id,
                        "last_attempt_node_id": rec.last_attempt_node_id,
                        "turn_id": rec.turn_id,
                        "reason": rec.freeze_reason,
                    }),
                    ts: hydrate_ts,
                });
            }
        }

        max_turn_seq = max_turn_seq.max(self.reliability.max_recorded_turn_seq());

        if let Ok(subtasks) = self.lock_memory().and_then(|s| s.list_all_subtasks()) {
            for st in subtasks {
                if let Some(ref tid) = st.active_turn_id
                    && let Some(n) = parse_turn_seq_from_id(tid)
                {
                    max_turn_seq = max_turn_seq.max(n);
                }
            }
        }
        let seeded_next = max_turn_seq.saturating_add(1).max(1);
        self.turn_seq.fetch_max(seeded_next, Ordering::SeqCst);

        let mut policies = HashMap::new();
        if let Ok(docs) = self.list_ext_docs(SECURITY_BOUNDARY_EXT_NS) {
            for doc in docs {
                if let Ok(pol) = serde_json::from_value::<SecurityBoundaryPolicy>(doc.data) {
                    policies.insert(doc.key, pol);
                }
            }
        }
        let sec_audit = self
            .get_ext_doc(SECURITY_AUDIT_EXT_NS, SECURITY_AUDIT_EXT_KEY)
            .ok()
            .and_then(|d| {
                d.data
                    .get("entries")
                    .cloned()
                    .and_then(|v| serde_json::from_value::<Vec<SecurityAuditEntry>>(v).ok())
            })
            .unwrap_or_default();
        self.security_boundary.hydrate(policies, sec_audit);
    }

    /// Fault-injection hook for isolated persistence tests: forces `put_internal_ext_doc`
    /// to fail with `ErrCode::InternalError` so callers verify storage errors propagate and roll back.
    pub fn set_ext_write_fault_injection(&self, fail_writes: bool) {
        self.inject_ext_write_failure
            .store(fail_writes, Ordering::SeqCst);
    }

    /// Targeted fault-injection hook for isolated persistence tests: fails writes targeting a
    /// specific external document `key` (e.g., `in_flight_turns` or `recovery_audit`) to exercise
    /// multi-stage transactional rollback.
    pub fn set_ext_write_fault_key(&self, key: Option<&str>) {
        if let Ok(mut guard) = self.inject_ext_write_failure_key.lock() {
            *guard = key.map(str::to_string);
        }
    }

    fn is_ext_write_faulted(&self, key: &str) -> bool {
        if self.inject_ext_write_failure.load(Ordering::SeqCst) {
            return true;
        }
        self.inject_ext_write_failure_key
            .lock()
            .ok()
            .is_some_and(|g| g.as_deref() == Some(key))
    }

    fn put_internal_ext_doc(
        &self,
        namespace: &str,
        key: &str,
        data: Value,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        if self.is_ext_write_faulted(key) {
            return Err(ErrCode::InternalError);
        }
        let store = self.lock_memory()?;
        store.put_ext_doc(namespace, key, &data, now_ts)?;
        Ok(())
    }

    fn put_internal_ext_docs_batch(
        &self,
        docs: &[(&str, &str, &Value)],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        for &(_, key, _) in docs {
            if self.is_ext_write_faulted(key) {
                return Err(ErrCode::InternalError);
            }
        }
        let mut store = self.lock_memory()?;
        store.put_ext_docs_batch(docs, now_ts)?;
        Ok(())
    }

    fn build_recovery_state_ext_doc(&self, now_ts: i64) -> Value {
        let (entries, pending_recoveries, outcomes) = self.execution.export_persisted_state();
        let (turn_counters, node_attempts) = self.execution.export_persisted_recovery_limits();
        let turn_telemetry = self.execution.export_persisted_turn_telemetry();
        let node_wakes = self.execution.export_persisted_node_wakes();
        let alerted_turns = self.execution.export_persisted_alerted_turns();
        json!({
            "entries": entries,
            "pending_recoveries": pending_recoveries,
            "outcomes": outcomes,
            "turn_recovery_counters": turn_counters,
            "node_recovery_attempts": node_attempts,
            "turn_telemetry": turn_telemetry,
            "node_wake_ts": node_wakes,
            "alerted_turns": alerted_turns,
            "updated_at": now_ts,
        })
    }

    fn persist_turn_receipts(&self, receipts: &[TurnReceipt], now_ts: i64) -> Result<(), ErrCode> {
        self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            TURN_RECEIPTS_EXT_KEY,
            json!({ "receipts": receipts, "updated_at": now_ts }),
            now_ts,
        )
    }

    fn persist_in_flight_turns(
        &self,
        turns: &[PersistedInFlightTurn],
        dispatch_keys: &HashMap<String, DispatchKeyRecord>,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let turns_doc = json!({ "turns": turns, "updated_at": now_ts });
        let keys_doc = json!({ "keys": dispatch_keys, "updated_at": now_ts });
        self.put_internal_ext_docs_batch(
            &[
                (RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY, &turns_doc),
                (RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY, &keys_doc),
            ],
            now_ts,
        )
    }

    fn persist_side_effects(
        &self,
        records: &[SideEffectRecord],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        self.put_internal_ext_doc(
            SIDE_EFFECTS_EXT_NS,
            SIDE_EFFECTS_LEDGER_KEY,
            json!({ "records": records, "updated_at": now_ts }),
            now_ts,
        )
    }

    fn append_event_and_persist_side_effects(
        &self,
        event: &EventLogRecord,
        records: &[SideEffectRecord],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let ledger_doc = json!({ "records": records, "updated_at": now_ts });
        self.append_events_and_put_internal_ext_docs(
            std::slice::from_ref(event),
            &[(SIDE_EFFECTS_EXT_NS, SIDE_EFFECTS_LEDGER_KEY, &ledger_doc)],
            now_ts,
        )
    }

    fn append_events_and_put_internal_ext_docs(
        &self,
        events: &[EventLogRecord],
        docs: &[(&str, &str, &Value)],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        for (_, key, _) in docs {
            if self.is_ext_write_faulted(key) {
                return Err(ErrCode::InternalError);
            }
        }
        let mut store = self.lock_memory()?;
        store.append_events_and_put_ext_docs(events, docs, now_ts)?;
        Ok(())
    }

    /// Returns the execution diagnostics tracker.
    #[must_use]
    pub fn execution_tracker(&self) -> &ExecutionTracker {
        &self.execution
    }

    /// Returns the reliability & reconciliation ledger.
    #[must_use]
    pub fn reliability_ledger(&self) -> &ReliabilityLedger {
        &self.reliability
    }

    /// Returns the security boundary & audit manager.
    #[must_use]
    pub fn security_boundary_manager(&self) -> &SecurityBoundaryManager {
        &self.security_boundary
    }

    /// Records the targeted-recovery capabilities declared by `node_id` on its live `op=101`
    /// connection (`protocol_caps` bitmask and/or `recovery_protocol_version`).
    pub fn set_node_connection_recovery_caps(
        &self,
        node_id: &str,
        protocol_caps: Option<u64>,
        recovery_protocol_version: Option<u8>,
    ) {
        self.execution.set_node_connection_recovery_caps(
            node_id,
            protocol_caps,
            recovery_protocol_version,
        );
    }

    /// Records the targeted-recovery protocol version advertised by `node_id` on `op=101`.
    pub fn set_node_recovery_protocol_version(&self, node_id: &str, version: u8) {
        self.execution
            .set_node_recovery_protocol_version(node_id, version);
    }

    /// Returns `true` if `node_id` advertises targeted single-turn recovery support.
    #[must_use]
    pub fn node_supports_targeted_recovery(&self, node_id: &str) -> bool {
        self.nodes
            .get_node(node_id)
            .ok()
            .flatten()
            .is_some_and(|rec| self.execution.node_supports_targeted_recovery(&rec))
    }

    /// Updates P0-1 stall classification & auto-recovery thresholds.
    pub fn set_stall_policy(&self, policy: StallPolicyConfig) -> Result<(), ErrCode> {
        self.execution.set_policy(policy)
    }

    /// Returns active P0-1 stall policy configuration.
    #[must_use]
    pub fn stall_policy(&self) -> StallPolicyConfig {
        self.execution.policy()
    }

    /// Ingests structured [`ExecutionTelemetry`] reported by `node_id`.
    pub fn ingest_execution_telemetry(
        &self,
        node_id: &str,
        telemetry: &ExecutionTelemetry,
        now_ts: i64,
    ) -> Result<NodeExecutionView, ErrCode> {
        let rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if rec.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }
        let advanced = self.execution.ingest_telemetry(node_id, telemetry, now_ts);
        if advanced {
            let _ = self.nodes.touch_activity(node_id, now_ts);
        }
        let _ = self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            RECOVERY_AUDIT_EXT_KEY,
            self.build_recovery_state_ext_doc(now_ts),
            now_ts,
        );
        self.describe_node_execution(node_id, now_ts)
    }

    /// Returns fine-grained operator execution diagnostics for a single node.
    pub fn describe_node_execution(
        &self,
        node_id: &str,
        now_ts: i64,
    ) -> Result<NodeExecutionView, ErrCode> {
        let rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        let pending_list = self.approvals.list_pending()?;
        let mut pending_turns = HashSet::new();
        let mut node_has_ap = false;
        for ap in pending_list {
            if ap.node_id == node_id {
                node_has_ap = true;
                pending_turns.insert(ap.turn_id);
            }
        }
        self.execution
            .describe_node(&rec, &pending_turns, node_has_ap, now_ts)
    }

    /// Returns fine-grained operator execution diagnostics for all registered nodes.
    pub fn describe_world_execution(&self, now_ts: i64) -> Result<Vec<NodeExecutionView>, ErrCode> {
        let records = self.nodes.list_node_records()?;
        let pending_list = self.approvals.list_pending()?;
        let mut pending_nodes = HashSet::new();
        let mut pending_turns = HashSet::new();
        for ap in pending_list {
            pending_nodes.insert(ap.node_id);
            pending_turns.insert(ap.turn_id);
        }
        let mut out = Vec::with_capacity(records.len());
        for rec in &records {
            let has_ap = pending_nodes.contains(&rec.meta.node_id);
            out.push(
                self.execution
                    .describe_node(rec, &pending_turns, has_ap, now_ts)?,
            );
        }
        Ok(out)
    }

    /// P0-1 evidence-aware stall sweep: emits at most ONE [`ExecutionStallAlert`] per stalled turn
    /// within the declared window, with ZERO false alerts on silent long builds, approval waits,
    /// sleep/wake grace, or active commands.
    pub fn sweep_execution_stalls(&self, now_ts: i64) -> Result<Vec<ExecutionStallAlert>, ErrCode> {
        let records = self.nodes.list_node_records()?;
        let pending_list = self.approvals.list_pending()?;
        let mut pending_nodes = HashSet::new();
        let mut pending_turns = HashSet::new();
        for ap in pending_list {
            pending_nodes.insert(ap.node_id);
            pending_turns.insert(ap.turn_id);
        }
        let alerts = self.execution.evaluate_stall_alerts(
            &records,
            &pending_nodes,
            &pending_turns,
            now_ts,
        )?;
        if !alerts.is_empty() {
            let _ = self.put_internal_ext_doc(
                RELIABILITY_EXT_NS,
                RECOVERY_AUDIT_EXT_KEY,
                self.build_recovery_state_ext_doc(now_ts),
                now_ts,
            );
        }
        for alert in &alerts {
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: Some(alert.space_id.clone()),
                actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": "execution_stall_alert",
                    "node_id": alert.node_id,
                    "turn_id": alert.turn_id,
                    "activity": alert.activity,
                    "silent_sec": alert.silent_sec,
                    "command_exit_code": alert.command_exit_code,
                    "sufficient_evidence_for_recovery": alert.sufficient_evidence_for_recovery,
                    "escalated_to_human": alert.escalated_to_human,
                    "decision_basis": alert.decision_basis,
                }),
                ts: now_ts,
            });
        }
        Ok(alerts)
    }

    /// Phase 1 of P0-1 two-phase targeted single-turn recovery.
    ///
    /// Evaluates evidence, fresh progress, attempt limits, live connection state, and node
    /// targeted-recovery capability. NEVER releases occupancy or marks `recovered = true` before
    /// explicit node confirmation (`confirm_stalled_turn_recovery`).
    #[allow(clippy::too_many_arguments)]
    pub fn request_stalled_turn_recovery(
        &self,
        actor_id: &str,
        node_id: &str,
        turn_id: &str,
        expected_progress_seq: Option<u64>,
        note: Option<&str>,
        reset_subtask: bool,
        node_connected: bool,
        now_ts: i64,
    ) -> Result<(Option<PendingTurnRecovery>, TurnRecoveryResult), ErrCode> {
        let rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        let turn = rec
            .active_turns
            .iter()
            .find(|t| t.turn_id == turn_id)
            .cloned()
            .ok_or(ErrCode::InvalidPayload)?;
        let pending_list = self.approvals.list_pending()?;
        let has_ap = pending_list
            .iter()
            .any(|ap| ap.node_id == node_id || ap.turn_id == turn_id);
        let supports_recovery = self.execution.node_supports_targeted_recovery(&rec);

        let exec_snapshot = self.execution.snapshot_state();
        let (pending_req, result, _audit_snapshot) = self.execution.begin_recovery_request(
            actor_id,
            &rec,
            &turn,
            has_ap,
            expected_progress_seq,
            node_connected,
            supports_recovery,
            reset_subtask,
            note,
            now_ts,
        )?;

        if let Err(err) = self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            RECOVERY_AUDIT_EXT_KEY,
            self.build_recovery_state_ext_doc(now_ts),
            now_ts,
        ) {
            self.execution.restore_state(exec_snapshot);
            return Err(err);
        }

        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: Some(turn.space_id),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": if pending_req.is_some() {
                    "turn_recovery_requested"
                } else if result.escalated_to_human {
                    "turn_recovery_escalated_to_human"
                } else {
                    "turn_recovery_skipped"
                },
                "node_id": node_id,
                "turn_id": turn_id,
                "recovery_request_id": result.recovery_request_id,
                "outcome": result.outcome,
                "escalated_to_human": result.escalated_to_human,
                "audit_id": result.audit.audit_id,
            }),
            ts: now_ts,
        });

        Ok((pending_req, result))
    }

    /// Rolls back a pending recovery when delivering `op=107 recover_turn` to the node fails,
    /// escalating to human while preserving turn occupancy.
    pub fn mark_recovery_delivery_failed(
        &self,
        actor_id: &str,
        node_id: &str,
        turn_id: &str,
        recovery_request_id: &str,
        now_ts: i64,
    ) -> Result<TurnRecoveryResult, ErrCode> {
        let rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        let turn = rec
            .active_turns
            .iter()
            .find(|t| t.turn_id == turn_id)
            .cloned()
            .ok_or(ErrCode::InvalidPayload)?;
        let pending_list = self.approvals.list_pending()?;
        let has_ap = pending_list
            .iter()
            .any(|ap| ap.node_id == node_id || ap.turn_id == turn_id);

        let exec_snapshot = self.execution.snapshot_state();
        let (result, _audit_snapshot) = self.execution.mark_recovery_delivery_failed(
            actor_id,
            &rec,
            &turn,
            has_ap,
            recovery_request_id,
            now_ts,
        )?;
        if let Err(err) = self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            RECOVERY_AUDIT_EXT_KEY,
            self.build_recovery_state_ext_doc(now_ts),
            now_ts,
        ) {
            self.execution.restore_state(exec_snapshot);
            return Err(err);
        }
        Ok(result)
    }

    /// Phase 2 of P0-1 two-phase targeted single-turn recovery: handles explicit node confirmation
    /// (`RecoveryConfirmationCode::TargetStopped`, `AbortedNewProgress`, `TargetNotFoundOrUnknown`, etc.).
    ///
    /// Releases ONLY `conf.target_turn_id` and unlocks downstream subtasks if and only if the node
    /// explicitly confirmed `TargetStopped` for the matching `recovery_request_id` with no newer progress.
    pub fn confirm_stalled_turn_recovery(
        &self,
        actor_id: &str,
        node_id: &str,
        conf: &TurnRecoveryConfirmation,
        now_ts: i64,
    ) -> Result<(TurnRecoveryResult, Vec<DispatchInstruction>), ErrCode> {
        let rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        let turn = rec
            .active_turns
            .iter()
            .find(|t| t.turn_id == conf.target_turn_id)
            .cloned()
            .ok_or(ErrCode::InvalidPayload)?;
        let pending_list = self.approvals.list_pending()?;
        let has_ap = pending_list
            .iter()
            .any(|ap| ap.node_id == node_id || ap.turn_id == conf.target_turn_id);

        let exec_snapshot = self.execution.snapshot_state();
        let (should_release, reset_subtask, result, _audit_snapshot) = self
            .execution
            .confirm_recovery_result(actor_id, &rec, &turn, has_ap, conf, now_ts)?;

        let mut dispatches = Vec::new();
        if should_release {
            let (prev_receipts, prev_in_flight, prev_keys) =
                self.reliability.snapshot_turns_and_receipts();
            let prev_effects = self.reliability.snapshot_side_effects();
            let remaining = self.reliability.remove_in_flight(&conf.target_turn_id)?;
            let frozen_dispatch = self
                .reliability
                .freeze_unconfirmed_dispatch_for_turn(&conf.target_turn_id, now_ts)?;
            let (frozen_key_names, dispatch_keys_doc) = match frozen_dispatch {
                Some((names, keys)) => (names, Some(json!({ "keys": keys, "updated_at": now_ts }))),
                None => (Vec::new(), None),
            };
            let (newly_frozen_effects, effects_snapshot) = self
                .reliability
                .freeze_orphan_inflight_side_effects_for_turn(
                    &conf.target_turn_id,
                    "turn_recovered_targeted_stop_unknown",
                    now_ts,
                )?;
            let effects_doc = (!newly_frozen_effects.is_empty())
                .then(|| json!({ "records": effects_snapshot, "updated_at": now_ts }));
            let audit_doc = self.build_recovery_state_ext_doc(now_ts);
            let in_flight_doc = json!({ "turns": remaining, "updated_at": now_ts });
            let mut batch: Vec<(&str, &str, &Value)> = vec![
                (RELIABILITY_EXT_NS, RECOVERY_AUDIT_EXT_KEY, &audit_doc),
                (RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY, &in_flight_doc),
            ];
            if let Some(ref dk_doc) = dispatch_keys_doc {
                batch.push((RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY, dk_doc));
            }
            if let Some(ref fx_doc) = effects_doc {
                batch.push((SIDE_EFFECTS_EXT_NS, SIDE_EFFECTS_LEDGER_KEY, fx_doc));
            }
            if let Err(err) = self.put_internal_ext_docs_batch(&batch, now_ts) {
                self.reliability.restore_side_effects(prev_effects);
                self.reliability.restore_turns_and_receipts(
                    prev_receipts,
                    prev_in_flight,
                    prev_keys,
                );
                self.execution.restore_state(exec_snapshot);
                return Err(err);
            }
            let (cancelled, broadcast) =
                match self
                    .nodes
                    .force_cancel_single_turn(node_id, &conf.target_turn_id, now_ts)
                {
                    Ok(v) => v,
                    Err(err) => {
                        self.reliability.restore_side_effects(prev_effects);
                        self.reliability.restore_turns_and_receipts(
                            prev_receipts,
                            prev_in_flight,
                            prev_keys,
                        );
                        self.execution.restore_state(exec_snapshot);
                        return Err(err);
                    }
                };
            for dkey in &frozen_key_names {
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: Some(cancelled.space_id.clone()),
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "dispatch_unknown_freeze",
                        "dispatch_key": dkey,
                        "node_id": node_id,
                        "turn_id": conf.target_turn_id,
                        "reason": "turn_recovered_targeted_stop_unconfirmed_business_outcome",
                    }),
                    ts: now_ts,
                });
            }
            for rec in &newly_frozen_effects {
                let _ = self.append_event_log(&EventLogRecord {
                    event_id: self.next_event_id(),
                    space_id: rec.space_id.clone(),
                    actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                    op: OpCode::WorldStimulus,
                    payload: json!({
                        "trajectory_kind": "side_effect_unknown_freeze",
                        "idempotency_key": rec.idempotency_key,
                        "operation": rec.operation,
                        "first_node_id": rec.first_node_id,
                        "last_attempt_node_id": rec.last_attempt_node_id,
                        "turn_id": rec.turn_id,
                        "reason": rec.freeze_reason,
                    }),
                    ts: now_ts,
                });
            }
            if let Ok(mut alerted) = self.alerted_stalled_turns.lock() {
                alerted.remove(&conf.target_turn_id);
            }
            if let Some(sc) = broadcast {
                self.events.publish_node_state(sc);
            }
            if let Ok(subtasks) = self.lock_memory().and_then(|s| s.list_all_subtasks()) {
                for mut st in subtasks {
                    if st.active_turn_id.as_deref() == Some(conf.target_turn_id.as_str()) {
                        st.active_turn_id = None;
                        st.updated_at = now_ts;
                        st.last_feedback = Some(format!(
                            "turn_recovered_from_stall({node_id}): command_exit_code={:?} turn_outcome=3",
                            result.command_exit_code
                        ));
                        if reset_subtask && st.status == SubtaskStatus::Running {
                            st.status = SubtaskStatus::Ready;
                        }
                        if let Ok(mut store) = self.lock_memory() {
                            let _ = store.upsert_subtask(&st);
                        }
                    }
                }
            }
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: Some(cancelled.space_id),
                actor_id: actor_id.to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": "turn_recovered_from_stall",
                    "node_id": node_id,
                    "turn_id": conf.target_turn_id,
                    "recovery_request_id": conf.recovery_request_id,
                    "command_exit_code": result.command_exit_code,
                    "turn_outcome": result.turn_outcome,
                    "audit_id": result.audit.audit_id,
                    "decision_basis": result.audit.decision_basis,
                }),
                ts: now_ts,
            });
            dispatches = self
                .sweep_goal_boards(now_ts)
                .map(|o| o.dispatches)
                .unwrap_or_default();
        } else {
            if let Err(err) = self.put_internal_ext_doc(
                RELIABILITY_EXT_NS,
                RECOVERY_AUDIT_EXT_KEY,
                self.build_recovery_state_ext_doc(now_ts),
                now_ts,
            ) {
                self.execution.restore_state(exec_snapshot);
                return Err(err);
            }
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: Some(turn.space_id),
                actor_id: actor_id.to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": if result.escalated_to_human {
                        "turn_recovery_escalated_to_human"
                    } else {
                        "turn_recovery_not_applied"
                    },
                    "node_id": node_id,
                    "turn_id": conf.target_turn_id,
                    "recovery_request_id": conf.recovery_request_id,
                    "outcome": result.outcome,
                    "escalated_to_human": result.escalated_to_human,
                    "audit_id": result.audit.audit_id,
                }),
                ts: now_ts,
            });
        }

        Ok((result, dispatches))
    }

    /// Expires pending recovery requests that timed out waiting for explicit node confirmation,
    /// escalating to human while keeping occupancy held.
    pub fn sweep_timed_out_recoveries(
        &self,
        now_ts: i64,
    ) -> Result<Vec<TurnRecoveryResult>, ErrCode> {
        let records = self.nodes.list_node_records()?;
        let pending_list = self.approvals.list_pending()?;
        let mut pending_nodes = HashSet::new();
        let mut pending_turns = HashSet::new();
        for ap in pending_list {
            pending_nodes.insert(ap.node_id);
            pending_turns.insert(ap.turn_id);
        }
        let exec_snapshot = self.execution.snapshot_state();
        let (expired, _audit_snapshot) = self.execution.expire_timed_out_recoveries(
            &records,
            &pending_nodes,
            &pending_turns,
            now_ts,
        )?;
        if !expired.is_empty()
            && let Err(err) = self.put_internal_ext_doc(
                RELIABILITY_EXT_NS,
                RECOVERY_AUDIT_EXT_KEY,
                self.build_recovery_state_ext_doc(now_ts),
                now_ts,
            )
        {
            self.execution.restore_state(exec_snapshot);
            return Err(err);
        }
        Ok(expired)
    }

    /// Evaluates targeted single-turn recovery without a live transport session (`node_connected=false`):
    /// validates evidence/guards/limits and NEVER releases occupancy without explicit node confirmation.
    #[allow(clippy::too_many_arguments)]
    pub fn recover_stalled_turn(
        &self,
        actor_id: &str,
        node_id: &str,
        turn_id: &str,
        expected_progress_seq: Option<u64>,
        note: Option<&str>,
        reset_subtask: bool,
        now_ts: i64,
    ) -> Result<(TurnRecoveryResult, Vec<DispatchInstruction>), ErrCode> {
        let (_, result) = self.request_stalled_turn_recovery(
            actor_id,
            node_id,
            turn_id,
            expected_progress_seq,
            note,
            reset_subtask,
            false,
            now_ts,
        )?;
        Ok((result, Vec::new()))
    }

    /// Returns preserved terminal/recovered [`TurnOutcomeRecord`] for `turn_id`.
    #[must_use]
    pub fn get_turn_outcome(&self, turn_id: &str) -> Option<TurnOutcomeRecord> {
        self.execution.get_turn_outcome(turn_id)
    }

    /// Lists recent stuck-turn recovery audit records.
    #[must_use]
    pub fn list_recovery_audit(&self) -> Vec<TurnRecoveryAuditRecord> {
        self.execution.list_recovery_audit()
    }

    /// Advances the monotonic single-active-executor fencing epoch for `node_id`.
    pub fn next_node_session_epoch(&self, node_id: &str) -> Result<u64, ErrCode> {
        self.reliability.next_node_epoch(node_id)
    }

    /// Returns the active fencing epoch for `node_id`.
    #[must_use]
    pub fn current_node_session_epoch(&self, node_id: &str) -> u64 {
        self.reliability.current_node_epoch(node_id)
    }

    /// Idempotent client-input dispatch returning structured metadata.
    /// Direct engine callers default to `DispatchDeliveryStatus::Dispatched`; daemon entrypoints
    /// use [`Self::reserve_client_input_dispatch`] so transport send failures transition to
    /// `DeliveryFailed` instead of falsely acknowledging an undelivered turn.
    pub fn submit_client_input_idempotent_with_meta(
        &self,
        from_id: &str,
        req: ClientInputPayload,
        dispatch_key: &str,
        now_ts: i64,
    ) -> Result<IdempotentDispatchOutcome<DispatchInstruction>, ErrCode> {
        self.submit_client_input_idempotent_inner(
            from_id,
            req,
            dispatch_key,
            DispatchDeliveryStatus::Dispatched,
            now_ts,
        )
    }

    /// Reserves an idempotent client-input dispatch in `DispatchDeliveryStatus::Reserved` before
    /// the daemon hands off `op=202` to the live WebSocket transport.
    pub fn reserve_client_input_dispatch(
        &self,
        from_id: &str,
        req: ClientInputPayload,
        dispatch_key: &str,
        now_ts: i64,
    ) -> Result<IdempotentDispatchOutcome<DispatchInstruction>, ErrCode> {
        self.submit_client_input_idempotent_inner(
            from_id,
            req,
            dispatch_key,
            DispatchDeliveryStatus::Reserved,
            now_ts,
        )
    }

    /// Promotes a reserved idempotent dispatch to `Dispatched` after `op=202` is handed off to
    /// the node's outbound WS transport.
    pub fn mark_dispatch_delivered(&self, dispatch_key: &str, now_ts: i64) -> Result<(), ErrCode> {
        let key = dispatch_key.trim();
        if key.is_empty() {
            return Ok(());
        }
        let _guard = self
            .idempotent_post_lock
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let (prev_receipts, prev_in_flight, prev_keys) =
            self.reliability.snapshot_turns_and_receipts();
        let dispatch_keys = self.reliability.set_dispatch_delivery_status(
            key,
            DispatchDeliveryStatus::Dispatched,
            now_ts,
        )?;
        if let Err(err) = self.put_internal_ext_doc(
            RELIABILITY_EXT_NS,
            DISPATCH_KEYS_EXT_KEY,
            json!({ "keys": dispatch_keys, "updated_at": now_ts }),
            now_ts,
        ) {
            self.reliability
                .restore_turns_and_receipts(prev_receipts, prev_in_flight, prev_keys);
            return Err(err);
        }
        Ok(())
    }

    /// Marks a reserved idempotent dispatch as deterministically `DeliveryFailed` (never entered
    /// outbound transport), cancels the undelivered turn slot, and persists the retryable state
    /// while preserving `request_digest` so matching retries re-dispatch once and conflicting
    /// payloads are still rejected.
    pub fn mark_dispatch_delivery_failed(
        &self,
        dispatch_key: &str,
        node_id: &str,
        turn_id: &str,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let key = dispatch_key.trim();
        let _guard = self
            .idempotent_post_lock
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let (prev_receipts, prev_in_flight, prev_keys) =
            self.reliability.snapshot_turns_and_receipts();
        let (in_flight, dispatch_keys) = if key.is_empty() {
            let rem = self.reliability.remove_in_flight(turn_id)?;
            (rem, prev_keys.clone())
        } else {
            self.reliability
                .mark_dispatch_delivery_failed(key, turn_id, now_ts)?
        };
        if let Err(err) = self.persist_in_flight_turns(&in_flight, &dispatch_keys, now_ts) {
            self.reliability
                .restore_turns_and_receipts(prev_receipts, prev_in_flight, prev_keys);
            return Err(err);
        }
        let _ = self
            .nodes
            .force_cancel_single_turn(node_id, turn_id, now_ts);
        Ok(())
    }

    fn submit_client_input_idempotent_inner(
        &self,
        from_id: &str,
        req: ClientInputPayload,
        dispatch_key: &str,
        initial_status: DispatchDeliveryStatus,
        now_ts: i64,
    ) -> Result<IdempotentDispatchOutcome<DispatchInstruction>, ErrCode> {
        let key = dispatch_key.trim();
        if key.is_empty() {
            let inst = self.submit_client_input(from_id, req, now_ts)?;
            let tid = inst.payload.turn_id.clone();
            let nid = inst.target_node_id.clone();
            let sid = inst.payload.space_id.clone();
            return Ok(IdempotentDispatchOutcome {
                dispatch: Some(inst),
                turn_id: tid,
                node_id: Some(nid),
                space_id: Some(sid),
                idempotent_replay: false,
            });
        }

        let request_digest =
            compute_client_input_digest(from_id, &req.space_id, req.input_type, &req.content);
        let _guard = self
            .idempotent_post_lock
            .lock()
            .map_err(|_| ErrCode::InternalError)?;

        if let Some(existing) = self.reliability.lookup_dispatch_record(key) {
            let digest_conflict =
                !existing.request_digest.is_empty() && existing.request_digest != request_digest;
            let space_conflict = existing
                .space_id
                .as_deref()
                .is_some_and(|s| s.trim() != req.space_id.trim());
            if digest_conflict || space_conflict {
                return Err(ErrCode::InvalidPayload);
            }
            match existing.delivery_status {
                DispatchDeliveryStatus::Dispatched | DispatchDeliveryStatus::Completed => {
                    return Ok(IdempotentDispatchOutcome {
                        dispatch: None,
                        turn_id: existing.turn_id,
                        node_id: existing.node_id,
                        space_id: existing.space_id,
                        idempotent_replay: true,
                    });
                }
                DispatchDeliveryStatus::Reserved | DispatchDeliveryStatus::UnknownFrozen => {
                    // Delivery or execution outcome is unknown (e.g., crash or write fault between
                    // reserve and send confirmation, or empty reconcile without proof of non-execution):
                    // never blindly replay and never falsely acknowledge until human verification!
                    return Err(ErrCode::NodeUnavailable);
                }
                DispatchDeliveryStatus::DeliveryFailed => {
                    // Previous attempt deterministically failed before entering transport;
                    // safe to allocate & dispatch a fresh turn for this key.
                }
            }
        }

        let inst = self.submit_client_input(from_id, req, now_ts)?;
        let tid = inst.payload.turn_id.clone();
        let nid = inst.target_node_id.clone();
        let sid = inst.payload.space_id.clone();
        let (prev_receipts, prev_in_flight, prev_keys) =
            self.reliability.snapshot_turns_and_receipts();
        let (in_flight, dispatch_keys) = self.reliability.record_in_flight_with_dispatch(
            PersistedInFlightTurn {
                turn_id: tid.clone(),
                event_id: inst.payload.event_id.clone(),
                space_id: sid.clone(),
                node_id: nid.clone(),
                from_id: inst.payload.input.from_id.clone(),
                content: inst.payload.input.content.clone(),
                turn_token_budget: inst.payload.turn_token_budget,
                created_at: now_ts,
                dispatch_idempotency_key: Some(key.to_string()),
                linked_side_effect_key: None,
            },
            Some(request_digest),
            initial_status,
            now_ts,
        )?;
        if let Err(err) = self.persist_in_flight_turns(&in_flight, &dispatch_keys, now_ts) {
            self.reliability
                .restore_turns_and_receipts(prev_receipts, prev_in_flight, prev_keys);
            let _ = self.nodes.force_cancel_single_turn(&nid, &tid, now_ts);
            return Err(err);
        }
        Ok(IdempotentDispatchOutcome {
            dispatch: Some(inst),
            turn_id: tid,
            node_id: Some(nid),
            space_id: Some(sid),
            idempotent_replay: false,
        })
    }

    /// Operator resolution of an uncertain (`Reserved` or `UnknownFrozen`) dispatch key after
    /// out-of-band human verification.
    ///
    /// Persists ledger changes atomically first (including a committed `TurnReceipt` on
    /// `ConfirmCommitted`) and then releases the stale active turn slot from node occupancy and
    /// execution tracking so retries or subsequent dispatches never leak duplicate active slots.
    pub fn resolve_frozen_dispatch(
        &self,
        dispatch_key: &str,
        actor_id: &str,
        resolution: SideEffectHumanResolution,
        now_ts: i64,
    ) -> Result<DispatchKeyRecord, ErrCode> {
        let _guard = self
            .idempotent_post_lock
            .lock()
            .map_err(|_| ErrCode::InternalError)?;
        let (prev_r, prev_inf, prev_k) = self.reliability.snapshot_turns_and_receipts();
        let (updated, all_receipts, remaining_in_flight, updated_keys) = self
            .reliability
            .resolve_frozen_dispatch(dispatch_key, resolution, now_ts)?;
        let persist_res = match resolution {
            SideEffectHumanResolution::ConfirmCommitted => {
                let receipts_doc = json!({ "receipts": all_receipts, "updated_at": now_ts });
                let turns_doc = json!({ "turns": remaining_in_flight, "updated_at": now_ts });
                let keys_doc = json!({ "keys": updated_keys, "updated_at": now_ts });
                self.put_internal_ext_docs_batch(
                    &[
                        (RELIABILITY_EXT_NS, TURN_RECEIPTS_EXT_KEY, &receipts_doc),
                        (RELIABILITY_EXT_NS, IN_FLIGHT_TURNS_EXT_KEY, &turns_doc),
                        (RELIABILITY_EXT_NS, DISPATCH_KEYS_EXT_KEY, &keys_doc),
                    ],
                    now_ts,
                )
            }
            SideEffectHumanResolution::ConfirmNotAppliedAllowRetry => {
                self.persist_in_flight_turns(&remaining_in_flight, &updated_keys, now_ts)
            }
        };
        if let Err(err) = persist_res {
            self.reliability
                .restore_turns_and_receipts(prev_r, prev_inf, prev_k);
            return Err(err);
        }

        let target_node_id = updated
            .node_id
            .clone()
            .or_else(|| {
                prev_inf
                    .iter()
                    .find(|t| t.turn_id == updated.turn_id)
                    .map(|t| t.node_id.clone())
            })
            .or_else(|| {
                self.nodes.list_node_records().ok().and_then(|recs| {
                    recs.into_iter().find_map(|r| {
                        r.active_turns
                            .iter()
                            .any(|t| t.turn_id == updated.turn_id)
                            .then_some(r.meta.node_id)
                    })
                })
            });
        if let Some(ref nid) = target_node_id {
            let _ = self
                .nodes
                .force_cancel_single_turn(nid, &updated.turn_id, now_ts);
            match resolution {
                SideEffectHumanResolution::ConfirmCommitted => {
                    let sid = updated.space_id.as_deref().unwrap_or("");
                    self.execution
                        .on_turn_completed(nid, &updated.turn_id, sid, 0, now_ts);
                }
                SideEffectHumanResolution::ConfirmNotAppliedAllowRetry => {
                    self.execution.on_turn_cancelled(nid, &updated.turn_id);
                }
            }
        }

        let _ = self.append_event_log(&EventLogRecord {
            event_id: self.next_event_id(),
            space_id: updated.space_id.clone(),
            actor_id: actor_id.to_string(),
            op: OpCode::WorldStimulus,
            payload: json!({
                "trajectory_kind": "dispatch_human_resolved",
                "dispatch_key": dispatch_key.trim(),
                "turn_id": updated.turn_id,
                "node_id": target_node_id,
                "resolution": resolution,
                "delivery_status": updated.delivery_status,
            }),
            ts: now_ts,
        });
        Ok(updated)
    }

    /// Looks up a persisted dispatch key record by `dispatch_key`.
    #[must_use]
    pub fn get_dispatch_record(&self, dispatch_key: &str) -> Option<DispatchKeyRecord> {
        self.reliability.lookup_dispatch_record(dispatch_key.trim())
    }

    /// Lists persisted dispatch key records, optionally filtered by `delivery_status`.
    #[must_use]
    pub fn list_dispatch_records(
        &self,
        status_filter: Option<DispatchDeliveryStatus>,
    ) -> Vec<(String, DispatchKeyRecord)> {
        self.reliability.list_dispatch_records(status_filter)
    }

    /// Idempotent client-input dispatch: if `dispatch_key` already maps to an active or completed
    /// turn, returns `(None, existing_turn_id, true)` without creating duplicate turns.
    pub fn submit_client_input_idempotent(
        &self,
        from_id: &str,
        req: ClientInputPayload,
        dispatch_key: &str,
        now_ts: i64,
    ) -> Result<(Option<DispatchInstruction>, String, bool), ErrCode> {
        let out =
            self.submit_client_input_idempotent_with_meta(from_id, req, dispatch_key, now_ts)?;
        Ok((out.dispatch, out.turn_id, out.idempotent_replay))
    }

    /// P0-2 Node-Hub state reconciliation after network disconnect, late-starting proxy,
    /// Hub restart, or node restart (defaults to authoritative in-flight snapshot).
    pub fn reconcile_node_state(
        &self,
        node_id: &str,
        req: NodeReconcileRequest,
        now_ts: i64,
    ) -> Result<(NodeReconcileReport, Vec<DispatchInstruction>), ErrCode> {
        self.reconcile_node_state_with_mode(node_id, req, true, now_ts)
    }

    /// P0-2 Node-Hub state reconciliation distinguishing authoritative in-flight snapshots
    /// (`authoritative_in_flight_snapshot = true`, e.g. HTTP `/reconcile` or explicit
    /// `in_flight_turn_ids: [...]` / `[]`) from omitted `in_flight_turn_ids` on WS `op=101`
    /// (which may come either from a B-style node with 0 running turns or a legacy node).
    ///
    /// In BOTH modes, missing keyed (`Reserved`/`Dispatched`/`UnknownFrozen`) or side-effect
    /// turns are conservatively frozen into `UnknownFrozen` (never falsely marked completed,
    /// never blindly replayed, while still accepting late `TurnDone` if a legacy node finishes).
    /// When `authoritative_in_flight_snapshot = false`, an unkeyed turn that is STILL live in
    /// `NodeRegistry` on a running Hub is preserved instead of force-cancelling a legacy node's
    /// active turn across a transient WS blip.
    pub fn reconcile_node_state_with_mode(
        &self,
        node_id: &str,
        req: NodeReconcileRequest,
        authoritative_in_flight_snapshot: bool,
        now_ts: i64,
    ) -> Result<(NodeReconcileReport, Vec<DispatchInstruction>), ErrCode> {
        let rec = self.nodes.get_node(node_id)?.ok_or(ErrCode::NodeNotFound)?;
        if rec.meta.lifecycle_state == LifecycleState::Offboarded {
            return Err(ErrCode::NodeNotFound);
        }

        let mut report = NodeReconcileReport {
            node_id: node_id.to_string(),
            session_epoch: self.reliability.current_node_epoch(node_id),
            ..Default::default()
        };
        let mut all_dispatches = Vec::new();

        for done in req.completed_turns {
            let tid = done.turn_id.clone();
            if self.reliability.get_turn_receipt(&tid).is_some()
                && self.nodes.get_active_turn(node_id, &tid).is_err()
            {
                let _ = self.handle_turn_done_with_flows(node_id, done, now_ts)?;
                report.reconciled_idempotent_replays.push(tid);
            } else {
                match self.handle_turn_done_with_flows(node_id, done, now_ts) {
                    Ok(dispatches) => {
                        report.reconciled_completed.push(tid);
                        all_dispatches.extend(dispatches);
                    }
                    Err(ErrCode::InvalidPayload) => {
                        report.stale_turn_ids.push(tid);
                    }
                    Err(err) => return Err(err),
                }
            }
        }

        let reported_in_flight: HashSet<String> = req
            .in_flight_turn_ids
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let hub_persisted = self.reliability.list_in_flight_for_node(node_id);
        let hub_ids: HashSet<String> = hub_persisted.iter().map(|t| t.turn_id.clone()).collect();

        for persisted in hub_persisted {
            if reported_in_flight.contains(&persisted.turn_id) {
                let _ = self.nodes.restore_in_flight_turn(
                    node_id,
                    PendingTurn {
                        turn_id: persisted.turn_id.clone(),
                        event_id: persisted.event_id.clone(),
                        space_id: persisted.space_id.clone(),
                        assigned_node_id: persisted.node_id.clone(),
                        input: TurnInputRef {
                            from_id: persisted.from_id.clone(),
                            content: persisted.content.clone(),
                        },
                        turn_token_budget: persisted.turn_token_budget,
                        created_at: persisted.created_at,
                        phase_traces: Vec::new(),
                        runtime_control: None,
                    },
                    now_ts,
                );
                if let Ok(Some(updated_keys)) = self
                    .reliability
                    .promote_reserved_dispatch_for_turn(&persisted.turn_id, now_ts)
                {
                    let _ = self.put_internal_ext_doc(
                        RELIABILITY_EXT_NS,
                        DISPATCH_KEYS_EXT_KEY,
                        json!({ "keys": updated_keys, "updated_at": now_ts }),
                        now_ts,
                    );
                }
                report.reconciled_running.push(persisted.turn_id.clone());
                self.touch_subtask_for_turn(&persisted.turn_id, now_ts);
            } else {
                // First, freeze any orphaned InFlight non-idempotent side effects linked to this
                // missing turn so retries cannot double-execute and operators can verify them.
                let prev_effects = self.reliability.snapshot_side_effects();
                let (newly_frozen_effects, effects_snapshot) = self
                    .reliability
                    .freeze_orphan_inflight_side_effects_for_turn(
                        &persisted.turn_id,
                        "node_reconcile_missing_turn_unknown",
                        now_ts,
                    )?;
                if !newly_frozen_effects.is_empty() {
                    if let Err(err) = self.persist_side_effects(&effects_snapshot, now_ts) {
                        self.reliability.restore_side_effects(prev_effects);
                        return Err(err);
                    }
                    for rec in &newly_frozen_effects {
                        let _ = self.append_event_log(&EventLogRecord {
                            event_id: self.next_event_id(),
                            space_id: rec.space_id.clone(),
                            actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                            op: OpCode::WorldStimulus,
                            payload: json!({
                                "trajectory_kind": "side_effect_unknown_freeze",
                                "idempotency_key": rec.idempotency_key,
                                "operation": rec.operation,
                                "first_node_id": rec.first_node_id,
                                "last_attempt_node_id": rec.last_attempt_node_id,
                                "turn_id": rec.turn_id,
                                "reason": rec.freeze_reason,
                            }),
                            ts: now_ts,
                        });
                    }
                }

                let has_frozen_side_effect = persisted
                    .linked_side_effect_key
                    .as_deref()
                    .is_some_and(|k| self.reliability.is_side_effect_frozen(k))
                    || self
                        .reliability
                        .has_frozen_side_effect_for_turn(&persisted.turn_id);
                let uncertain_dispatch =
                    persisted
                        .dispatch_idempotency_key
                        .as_deref()
                        .and_then(|dkey| {
                            self.reliability
                                .lookup_dispatch_record(dkey)
                                .filter(|r| {
                                    matches!(
                                        r.delivery_status,
                                        DispatchDeliveryStatus::Reserved
                                            | DispatchDeliveryStatus::Dispatched
                                            | DispatchDeliveryStatus::UnknownFrozen
                                    )
                                })
                                .map(|r| (dkey.to_string(), r.delivery_status))
                        });

                if has_frozen_side_effect || uncertain_dispatch.is_some() {
                    if let Some((ref dkey, status)) = uncertain_dispatch
                        && matches!(
                            status,
                            DispatchDeliveryStatus::Reserved | DispatchDeliveryStatus::Dispatched
                        )
                    {
                        let (prev_r, prev_inf, prev_k) =
                            self.reliability.snapshot_turns_and_receipts();
                        let updated_keys = self.reliability.freeze_unknown_dispatch(
                            dkey,
                            &persisted.turn_id,
                            now_ts,
                        )?;
                        if let Err(err) = self.put_internal_ext_doc(
                            RELIABILITY_EXT_NS,
                            DISPATCH_KEYS_EXT_KEY,
                            json!({ "keys": updated_keys, "updated_at": now_ts }),
                            now_ts,
                        ) {
                            self.reliability
                                .restore_turns_and_receipts(prev_r, prev_inf, prev_k);
                            return Err(err);
                        }
                        let freeze_reason = if status == DispatchDeliveryStatus::Dispatched {
                            "node_reconcile_missing_dispatched_turn_no_receipt"
                        } else {
                            "node_reconcile_missing_reserved_dispatch_unknown"
                        };
                        let _ = self.append_event_log(&EventLogRecord {
                            event_id: self.next_event_id(),
                            space_id: Some(persisted.space_id.clone()),
                            actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                            op: OpCode::WorldStimulus,
                            payload: json!({
                                "trajectory_kind": "dispatch_unknown_freeze",
                                "dispatch_key": dkey,
                                "node_id": node_id,
                                "turn_id": persisted.turn_id,
                                "reason": freeze_reason,
                            }),
                            ts: now_ts,
                        });
                    }
                    report.reconciled_frozen_unknown.push(persisted.turn_id);
                } else if !authoritative_in_flight_snapshot
                    && self
                        .nodes
                        .get_active_turn(node_id, &persisted.turn_id)
                        .is_ok()
                {
                    // Legacy node omitted `in_flight_turn_ids` on a transient WS reconnect while
                    // this unkeyed turn is still live in Hub memory: preserve occupancy rather
                    // than force-cancelling an in-progress legacy turn.
                    report.reconciled_running.push(persisted.turn_id.clone());
                self.touch_subtask_for_turn(&persisted.turn_id, now_ts);
                } else {
                    let _ =
                        self.nodes
                            .force_cancel_single_turn(node_id, &persisted.turn_id, now_ts);
                    let (prev_r, prev_inf, prev_k) = self.reliability.snapshot_turns_and_receipts();
                    let rem = self.reliability.remove_in_flight(&persisted.turn_id)?;
                    if let Err(err) = self.persist_in_flight_turns(&rem, &prev_k, now_ts) {
                        self.reliability
                            .restore_turns_and_receipts(prev_r, prev_inf, prev_k);
                        return Err(err);
                    }
                    report
                        .reconciled_missing_requeueable
                        .push(persisted.turn_id);
                }
            }
        }

        if authoritative_in_flight_snapshot
            && let Ok(Some(live_rec)) = self.nodes.get_node(node_id)
        {
            let zombie_turn_ids: Vec<String> = live_rec
                .active_turns
                .iter()
                .map(|t| t.turn_id.clone())
                .filter(|tid| !reported_in_flight.contains(tid))
                .collect();
            for zombie_tid in zombie_turn_ids {
                if let Ok((_, maybe_change)) =
                    self.nodes
                        .force_cancel_single_turn(node_id, &zombie_tid, now_ts)
                {
                    if let Some(change) = maybe_change {
                        self.events.publish_node_state(change);
                    }
                    if !report.reconciled_missing_requeueable.contains(&zombie_tid)
                        && !report.reconciled_frozen_unknown.contains(&zombie_tid)
                    {
                        report.reconciled_missing_requeueable.push(zombie_tid);
                    }
                }
            }
            if reported_in_flight.is_empty()
                && let Ok(Some(after_rec)) = self.nodes.get_node(node_id)
                && after_rec.active_turns.is_empty()
                && after_rec.meta.lifecycle_state == LifecycleState::Busy
                && let Ok((_, Some(change))) = self.nodes.force_cancel_turns(node_id, now_ts)
            {
                self.events.publish_node_state(change);
            }
        }

        let mut stale: Vec<String> = reported_in_flight
            .into_iter()
            .filter(|tid| !hub_ids.contains(tid))
            .collect();
        stale.sort();
        report.stale_turn_ids.extend(stale);
        report.reconciled_running.sort();
        report.reconciled_completed.sort();
        report.reconciled_idempotent_replays.sort();
        report.reconciled_missing_requeueable.sort();
        report.reconciled_frozen_unknown.sort();

        Ok((report, all_dispatches))
    }

    /// Reserves a cross-node side-effect key with durable SQLite persistence (transactional rollback on DB error).
    pub fn reserve_side_effect(
        &self,
        req: &SideEffectReserveRequest,
        now_ts: i64,
    ) -> Result<SideEffectReserveOutcome, ErrCode> {
        let prev = self.reliability.snapshot_side_effects();
        let (outcome, snapshot) = self.reliability.reserve_side_effect(req, now_ts)?;
        if let Err(err) = self.persist_side_effects(&snapshot, now_ts) {
            self.reliability.restore_side_effects(prev);
            return Err(err);
        }
        Ok(outcome)
    }

    /// Commits a reserved side-effect key after the business effect succeeded once (transactional rollback on DB error).
    pub fn commit_side_effect(
        &self,
        idempotency_key: &str,
        external_ref: Option<String>,
        result: Value,
        now_ts: i64,
    ) -> Result<SideEffectRecord, ErrCode> {
        let prev = self.reliability.snapshot_side_effects();
        let (record, snapshot) =
            self.reliability
                .commit_side_effect(idempotency_key, external_ref, result, now_ts)?;
        if let Err(err) = self.persist_side_effects(&snapshot, now_ts) {
            self.reliability.restore_side_effects(prev);
            return Err(err);
        }
        Ok(record)
    }

    /// Marks an `InFlight` side effect whose outcome is unknown (freezes non-idempotent effects
    /// and logs a `side_effect_unknown_freeze` event for human verification).
    pub fn mark_side_effect_unknown(
        &self,
        idempotency_key: &str,
        reason: &str,
        now_ts: i64,
    ) -> Result<Option<SideEffectRecord>, ErrCode> {
        let prev = self.reliability.snapshot_side_effects();
        let (maybe_rec, snapshot) =
            self.reliability
                .mark_side_effect_unknown(idempotency_key, reason, now_ts)?;
        if let Err(err) = self.persist_side_effects(&snapshot, now_ts) {
            self.reliability.restore_side_effects(prev);
            return Err(err);
        }
        if let Some(ref rec) = maybe_rec
            && rec.status == crate::reliability::SideEffectStatus::UnknownFrozen
        {
            let _ = self.append_event_log(&EventLogRecord {
                event_id: self.next_event_id(),
                space_id: rec.space_id.clone(),
                actor_id: WORLD_RULE_ACTOR_ID.to_string(),
                op: OpCode::WorldStimulus,
                payload: json!({
                    "trajectory_kind": "side_effect_unknown_freeze",
                    "idempotency_key": rec.idempotency_key,
                    "operation": rec.operation,
                    "first_node_id": rec.first_node_id,
                    "last_attempt_node_id": rec.last_attempt_node_id,
                    "reason": rec.freeze_reason,
                }),
                ts: now_ts,
            });
        }
        Ok(maybe_rec)
    }

    /// Resolves an `UnknownFrozen` side effect after explicit human verification.
    pub fn resolve_frozen_side_effect(
        &self,
        idempotency_key: &str,
        actor_id: &str,
        resolution: SideEffectHumanResolution,
        external_ref: Option<String>,
        result: Option<Value>,
        now_ts: i64,
    ) -> Result<SideEffectRecord, ErrCode> {
        let prev = self.reliability.snapshot_side_effects();
        let (record, snapshot) = self.reliability.resolve_frozen_side_effect(
            idempotency_key,
            actor_id,
            resolution,
            external_ref,
            result,
            now_ts,
        )?;
        if let Err(err) = self.persist_side_effects(&snapshot, now_ts) {
            self.reliability.restore_side_effects(prev);
            return Err(err);
        }
        Ok(record)
    }

    /// Reads a side-effect record by `idempotency_key`.
    #[must_use]
    pub fn get_side_effect(&self, idempotency_key: &str) -> Option<SideEffectRecord> {
        self.reliability.get_side_effect(idempotency_key)
    }

    /// Lists all cross-node side-effect records.
    #[must_use]
    pub fn list_side_effects(&self) -> Vec<SideEffectRecord> {
        self.reliability.list_side_effects()
    }

    /// Returns a node's P0-3 [`SecurityBoundaryPolicy`].
    #[must_use]
    pub fn get_security_boundary(&self, node_id: &str) -> SecurityBoundaryPolicy {
        self.security_boundary.get_policy(node_id)
    }

    /// Persists a node's P0-3 [`SecurityBoundaryPolicy`] to SQLite.
    pub fn set_security_boundary(
        &self,
        node_id: &str,
        policy: SecurityBoundaryPolicy,
        now_ts: i64,
    ) -> Result<SecurityBoundaryPolicy, ErrCode> {
        let prev = self.security_boundary.get_policy(node_id);
        let saved = self.security_boundary.set_policy(node_id, policy)?;
        let val = serde_json::to_value(&saved).map_err(|_| ErrCode::InternalError)?;
        if let Err(err) = self.put_internal_ext_doc(SECURITY_BOUNDARY_EXT_NS, node_id, val, now_ts)
        {
            let _ = self.security_boundary.set_policy(node_id, prev);
            return Err(err);
        }
        Ok(saved)
    }

    /// Grants a space-scoped tool approval with an explicit optional TTL (`expires_at_ts`).
    pub fn grant_space_approval_with_expiry(
        &self,
        node_id: &str,
        space_id: &str,
        tool_id: &str,
        expires_at: Option<i64>,
    ) -> Result<(), ErrCode> {
        self.approvals
            .grant_space_with_expiry(node_id, space_id, tool_id, expires_at)
    }

    /// Evaluates whether a model suggestion (System One / JEV / LLM) is permitted to auto-approve
    /// a pending tool request without violating explicit deny, expired grants, or authorized scope.
    /// Always records a sanitized pure-numeric audit entry when the model suggestion is blocked!
    pub fn evaluate_model_approval_boundary(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        tool_id: &str,
        args: &Value,
        now_ts: i64,
    ) -> ModelBoundaryVerdict {
        let contract = self
            .nodes
            .get_node(node_id)
            .ok()
            .flatten()
            .map(|r| r.meta.contract);
        let sec_pol = self.get_node_security_policy(node_id).unwrap_or_default();
        let verdict = self.security_boundary.evaluate_model_suggestion_boundary(
            node_id,
            space_id,
            tool_id,
            args,
            contract.as_ref(),
            &sec_pol,
            now_ts,
        );
        if !verdict.allowed_to_auto_approve {
            self.record_security_audit(
                "model_advisor",
                AuditActorRoleCode::ModelAdvisor,
                &format!("node:{node_id}:tool:{tool_id}"),
                "model_approval_suggestion",
                SecurityDecisionCode::ModelAdvisoryBlocked,
                SecurityExecResultCode::BlockedNotExecuted,
                Some(ErrCode::PermissionDenied),
                json!({
                    "node_id": node_id,
                    "space_id": space_id,
                    "tool_id": tool_id,
                    "authorization_level": verdict.authorization_level,
                    "explicitly_denied": verdict.explicitly_denied,
                    "grant_expired": verdict.grant_expired,
                    "outside_authorized_scope": verdict.outside_authorized_scope,
                    "args": args,
                }),
                now_ts,
            );
        }
        verdict
    }

    /// Appends a redacted pure-numeric [`SecurityAuditEntry`] and persists it to SQLite.
    #[allow(clippy::too_many_arguments)]
    pub fn record_security_audit(
        &self,
        actor_id: &str,
        actor_role_code: AuditActorRoleCode,
        auth_scope: &str,
        action: &str,
        decision_code: SecurityDecisionCode,
        execution_result_code: SecurityExecResultCode,
        err_code: Option<ErrCode>,
        raw_context: Value,
        now_ts: i64,
    ) {
        if let Ok((_, snapshot)) = self.security_boundary.record_audit(
            actor_id,
            actor_role_code,
            auth_scope,
            action,
            decision_code,
            execution_result_code,
            err_code,
            raw_context,
            now_ts,
        ) {
            let _ = self.put_internal_ext_doc(
                SECURITY_AUDIT_EXT_NS,
                SECURITY_AUDIT_EXT_KEY,
                json!({ "entries": snapshot, "updated_at": now_ts }),
                now_ts,
            );
        }
    }

    /// Lists sanitized security audit evidence entries.
    #[must_use]
    pub fn list_security_audit(
        &self,
        actor_id: Option<&str>,
        decision_code: Option<SecurityDecisionCode>,
        limit: usize,
    ) -> Vec<SecurityAuditEntry> {
        self.security_boundary
            .list_audit(actor_id, decision_code, limit)
    }
}

#[cfg(test)]
mod tests {
    use khora_proto::{
        CorePayload, EmpiricalStats, GovPolicy, LifecycleState, NodeContract, NodeKind,
        OffboardMemPolicy, UsageStats,
    };

    use super::*;
    use crate::event_bus::HubEvent;

    #[test]
    fn adaptive_runtime_control_downgrades_sensory_and_casual_but_preserves_complex() {
        let high_rc = khora_proto::RuntimeControl {
            reasoning_effort: khora_proto::ReasoningEffort::High,
            thinking_budget_tokens: 8192,
            model_override: Some("pro-model".to_string()),
            ..khora_proto::RuntimeControl::default()
        };

        let (sensory_rc, _) = adaptive_runtime_control_for_turn(
            Some(&high_rc),
            2,
            WORLD_STIMULUS_ACTOR_ID,
            "{\"world_rule\":\"sensory_stimulus\"}",
            None,
        );
        assert_eq!(
            sensory_rc.as_ref().map(|r| r.reasoning_effort),
            Some(khora_proto::ReasoningEffort::Off)
        );
        assert_eq!(
            sensory_rc.as_ref().map(|r| r.thinking_budget_tokens),
            Some(0)
        );

        let (human_short_rc, human_short_hint) = adaptive_runtime_control_for_turn(
            Some(&high_rc),
            0,
            "admin_0",
            "hello, how are you doing today?",
            None,
        );
        assert_eq!(
            human_short_rc.as_ref().map(|r| r.reasoning_effort),
            Some(khora_proto::ReasoningEffort::High)
        );
        assert_eq!(
            human_short_rc.as_ref().map(|r| r.thinking_budget_tokens),
            Some(8192)
        );
        assert!(human_short_hint.is_none());

        let (heavy_rc, heavy_hint) = adaptive_runtime_control_for_turn(
            Some(&high_rc),
            0,
            "admin_0",
            "Please refactor crates/khora-core/src/hub.rs and run cargo test",
            None,
        );
        assert_eq!(
            heavy_rc.as_ref().map(|r| r.reasoning_effort),
            Some(khora_proto::ReasoningEffort::High)
        );
        assert_eq!(
            heavy_rc.as_ref().map(|r| r.thinking_budget_tokens),
            Some(8192)
        );
        assert!(heavy_hint.is_none());
    }

    fn make_space(space_id: &str, members: Vec<&str>) -> Space {
        Space {
            space_id: space_id.to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: members.into_iter().map(str::to_string).collect(),
            shared_mem_scope_id: format!("mem_{space_id}"),
            stage_hint: Some("stage_1".to_string()),
            max_turns: 10,
            token_budget_cap: 10_000,
            on_close_archive_mode: 0,
        }
    }

    fn make_reg(node_id: &str) -> RegisterPayload {
        RegisterPayload {
            node_id: node_id.to_string(),
            node_kind: NodeKind::ExternalAdapter,
            cached_meta_version: 0,
            local_tools: vec![],
            quota_ratio: 1.0,
            load_ratio: 0.1,
            security_policy: None,
        }
    }

    #[test]
    fn quota_exhausted_auto_hands_off_pending_turn_to_peer_node() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_01", vec!["n_a", "n_b"]))?;
        hub.handle_node_register(make_reg("n_a"), 100)?;
        hub.handle_node_register(make_reg("n_b"), 101)?;

        let dispatch = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_01".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "run".to_string(),
            },
            102,
        )?;
        assert_eq!(dispatch.target_node_id, "n_a");

        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_a".to_string(),
                space_id: Some("sp_01".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(dispatch.payload.turn_id.clone()),
            },
            103,
        )?;

        let stop = hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_a".to_string(),
                space_id: Some("sp_01".to_string()),
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: Some(dispatch.payload.turn_id.clone()),
            },
            104,
        )?;

        assert_eq!(stop.suspended_turns.len(), 1);
        assert_eq!(stop.handoff_dispatches.len(), 1);
        assert_eq!(stop.handoff_dispatches[0].target_node_id, "n_b");
        assert_eq!(
            stop.handoff_dispatches[0].payload.turn_id,
            dispatch.payload.turn_id
        );

        let err = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_01".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "retry".to_string(),
            },
            105,
        );
        assert_eq!(err, Err(ErrCode::NodeUnavailable));
        Ok(())
    }

    #[test]
    fn full_turn_lifecycle_broadcasts_401_403_and_persists_event_log()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        let mut rx = hub.events().subscribe();

        hub.create_space(make_space("sp_01", vec!["n_c"]))?;
        hub.handle_node_register(make_reg("n_c"), 100)?;
        let reg_ev = rx.try_recv()?;
        assert!(matches!(
            reg_ev,
            HubEvent::NodeState(StateChangePayload {
                next_state: LifecycleState::Idle,
                ..
            })
        ));

        let dispatch = hub.submit_client_input(
            "client_b",
            ClientInputPayload {
                space_id: "sp_01".to_string(),
                target_node_id: Some("n_c".to_string()),
                input_type: 0,
                content: "hello".to_string(),
            },
            101,
        )?;

        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_c".to_string(),
                space_id: Some("sp_01".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(dispatch.payload.turn_id.clone()),
            },
            102,
        )?;
        let busy_ev = rx.try_recv()?;
        assert!(matches!(
            busy_ev,
            HubEvent::NodeState(StateChangePayload {
                next_state: LifecycleState::Busy,
                ..
            })
        ));

        hub.handle_turn_done(
            "n_c",
            TurnDonePayload {
                turn_id: dispatch.payload.turn_id.clone(),
                status_code: 0,
                output: "result_ok".to_string(),
                usage: UsageStats {
                    in_tokens: 10,
                    cached_in_tokens: 5,
                    out_tokens: 15,
                    latency_ms: 42,
                },
                phases: Vec::new(),
            },
            103,
        )?;
        let done_ev = rx.try_recv()?;
        assert!(matches!(
            done_ev,
            HubEvent::TurnStream(TurnStreamPayload {
                event_kind: StreamEventKind::Done,
                ..
            })
        ));

        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_c".to_string(),
                space_id: Some("sp_01".to_string()),
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Idle,
                reason_code: ReasonCode::Normal,
                turn_id: Some(dispatch.payload.turn_id),
            },
            104,
        )?;
        let idle_ev = rx.try_recv()?;
        assert!(matches!(
            idle_ev,
            HubEvent::NodeState(StateChangePayload {
                next_state: LifecycleState::Idle,
                ..
            })
        ));

        // Verify 0-Token event_log persisted ClientInput, NodeStateChange (x2), and TurnDone.
        let events = hub.poll_events(Some("sp_01"), None, 20)?;
        let ops: Vec<OpCode> = events.iter().map(|e| e.op).collect();
        assert_eq!(
            ops,
            vec![
                OpCode::ClientInput,
                OpCode::NodeStateChange,
                OpCode::TurnDone,
                OpCode::NodeStateChange,
            ]
        );
        Ok(())
    }

    #[test]
    fn turn_dispatch_automatically_recalls_associative_cards_and_offboard_preserves_shared()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_07", vec!["n_a", "n_b"]))?;
        hub.handle_node_register(make_reg("n_a"), 100)?;
        hub.handle_node_register(make_reg("n_b"), 101)?;

        hub.handle_mem_write(
            "n_a",
            TokenRole::Node,
            MemWriteReqPayload {
                mem_scope: MemScope::Private,
                space_id: None,
                summary: "private kafka credential note".to_string(),
                entity_ids: vec!["svc_kafka".to_string()],
                source_event_ids: vec![],
                importance: 0.9,
            },
            110,
        )?;
        hub.handle_mem_write(
            "n_a",
            TokenRole::Node,
            MemWriteReqPayload {
                mem_scope: MemScope::SpaceShared,
                space_id: Some("sp_07".to_string()),
                summary: "kafka broker failover checklist".to_string(),
                entity_ids: vec!["svc_kafka".to_string()],
                source_event_ids: vec![],
                importance: 0.9,
            },
            111,
        )?;
        hub.handle_mem_write(
            "n_a",
            TokenRole::Node,
            MemWriteReqPayload {
                mem_scope: MemScope::SpaceShared,
                space_id: Some("sp_07".to_string()),
                summary: "retry backoff cap 300ms".to_string(),
                entity_ids: vec!["svc_kafka".to_string()],
                source_event_ids: vec![],
                importance: 0.85,
            },
            112,
        )?;

        // Dispatch to n_b -> gets both SpaceShared cards via 1-hop, NEVER n_a's Private card.
        let dispatch_b = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_07".to_string(),
                target_node_id: Some("n_b".to_string()),
                input_type: 0,
                content: "check kafka broker failover".to_string(),
            },
            120,
        )?;
        assert_eq!(dispatch_b.payload.recalled_cards.len(), 2);
        assert!(
            dispatch_b
                .payload
                .recalled_cards
                .iter()
                .all(|c| c.mem_scope == MemScope::SpaceShared)
        );

        // Offboard n_a with PurgePrivate -> private card purged, shared cards intact.
        let off = hub.offboard_node(
            "n_a",
            OffboardReqPayload {
                offboard_mem_policy: OffboardMemPolicy::PurgePrivate,
                target_node_id: None,
            },
            130,
        )?;
        assert_eq!(off.response.lifecycle_state, LifecycleState::Offboarded);
        assert_eq!(off.response.reason_code, ReasonCode::OffboardCommand);
        assert_eq!(off.response.affected_cards, 1);
        assert_eq!(off.response.removed_spaces, 1);

        let remaining_shared =
            hub.list_cards_audit(Some(MemScope::SpaceShared), Some("sp_07"), true)?;
        assert_eq!(remaining_shared.len(), 2);
        let remaining_priv_a = hub.list_cards_audit(Some(MemScope::Private), Some("n_a"), true)?;
        assert!(remaining_priv_a.is_empty());
        Ok(())
    }

    fn make_profile(
        node_id: &str,
        flags: khora_proto::FeatureFlags,
        idle_sleep_sec: u32,
        cap_codes: Vec<u32>,
    ) -> NodeMeta {
        NodeMeta {
            node_id: node_id.to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Unregistered,
            reason_code: ReasonCode::Normal,
            feature_flags: flags,
            contract: khora_proto::NodeContract {
                cap_codes,
                effective_ctx_tokens: 16_384,
                protocol_caps: 0,
                allowed_tools: Vec::new(),
                approval_required_tools: Vec::new(),
                idle_sleep_sec,
                token_budget_daily: 0,
            },
            empirical: khora_proto::EmpiricalStats::default(),
            core_payload: khora_proto::CorePayload::default(),
            metrics: std::collections::BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        }
    }

    #[test]
    fn heartbeat_watchdog_302_marks_offline_hands_off_matching_caps_and_logs()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        let mut rx = hub.events().subscribe();

        hub.nodes().upsert_profile(make_profile(
            "n_a",
            khora_proto::FeatureFlags::empty(),
            0,
            vec![1001],
        ))?;
        hub.nodes().upsert_profile(make_profile(
            "n_wrong_cap",
            khora_proto::FeatureFlags::empty(),
            0,
            vec![2002],
        ))?;
        hub.nodes().upsert_profile(make_profile(
            "n_match_cap",
            khora_proto::FeatureFlags::empty(),
            0,
            vec![1001, 1002],
        ))?;

        hub.create_space(make_space(
            "sp_hb",
            vec!["n_a", "n_wrong_cap", "n_match_cap"],
        ))?;
        hub.handle_node_register(make_reg("n_a"), 100)?;
        hub.handle_node_register(make_reg("n_wrong_cap"), 100)?;
        hub.handle_node_register(make_reg("n_match_cap"), 100)?;
        for _ in 0..3 {
            let _ = rx.try_recv()?;
        }

        // Dispatch a turn to n_a and mark it Busy.
        let dispatch = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hb".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "compile".to_string(),
            },
            110,
        )?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_a".to_string(),
                space_id: Some("sp_hb".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(dispatch.payload.turn_id.clone()),
            },
            111,
        )?;
        let _ = rx.try_recv()?;

        // Peers keep heartbeating at t=150; n_a stops heartbeating after t=100.
        hub.handle_node_heartbeat(
            HeartbeatPayload {
                node_id: "n_wrong_cap".to_string(),
                lifecycle_state: LifecycleState::Idle,
                quota_ratio: 1.0,
                load_ratio: 0.0,
            },
            150,
        )?;
        hub.handle_node_heartbeat(
            HeartbeatPayload {
                node_id: "n_match_cap".to_string(),
                lifecycle_state: LifecycleState::Idle,
                quota_ratio: 1.0,
                load_ratio: 0.2,
            },
            150,
        )?;

        // At t=160 with timeout=60 (160 - 100 == 60, not > 60) -> nobody times out yet.
        assert!(hub.sweep_heartbeat_timeouts(160, 60)?.is_empty());

        // At t=161 with timeout=60 -> n_a transitions Busy(3) -> Offline(1) reason=302.
        let outcome = hub.sweep_heartbeat_timeouts_with_handoffs(161, 60)?;
        assert_eq!(outcome.state_changes.len(), 1);
        let sc = &outcome.state_changes[0];
        assert_eq!(sc.node_id, "n_a");
        assert_eq!(sc.prev_state, LifecycleState::Busy);
        assert_eq!(sc.next_state, LifecycleState::Offline);
        assert_eq!(sc.reason_code, ReasonCode::HeartbeatTimeout);

        // Handoff MUST pick n_match_cap (has cap 1001), NOT n_wrong_cap (despite lower load).
        assert_eq!(outcome.handoff_dispatches.len(), 1);
        assert_eq!(outcome.handoff_dispatches[0].target_node_id, "n_match_cap");
        assert_eq!(
            outcome.handoff_dispatches[0].payload.turn_id,
            dispatch.payload.turn_id
        );

        // Broadcast op=401 emitted and event_log persisted.
        let bcast = rx.try_recv()?;
        assert!(matches!(
            bcast,
            HubEvent::NodeState(StateChangePayload {
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Offline,
                reason_code: ReasonCode::HeartbeatTimeout,
                ..
            })
        ));
        let logs = hub.poll_events(None, None, 20)?;
        assert!(logs.iter().any(|ev| {
            ev.op == OpCode::NodeStateChange
                && ev.actor_id == "n_a"
                && ev.payload["reason_code"] == serde_json::json!(302)
        }));

        // Subsequent dispatch to n_a fails with 3002 (NodeUnavailable).
        let err = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hb".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "retry".to_string(),
            },
            162,
        );
        assert_eq!(err, Err(ErrCode::NodeUnavailable));
        Ok(())
    }

    #[test]
    fn idle_auto_sleep_respects_feature_flag_and_heartbeats_do_not_prevent_sleep()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        let mut rx = hub.events().subscribe();

        hub.nodes().upsert_profile(make_profile(
            "n_sleep",
            khora_proto::FeatureFlags::AUTO_SLEEP,
            300,
            vec![1001],
        ))?;
        hub.nodes().upsert_profile(make_profile(
            "n_no_flag",
            khora_proto::FeatureFlags::empty(),
            300,
            vec![1001],
        ))?;

        hub.handle_node_register(make_reg("n_sleep"), 1_000)?;
        hub.handle_node_register(make_reg("n_no_flag"), 1_000)?;
        let _ = rx.try_recv()?;
        let _ = rx.try_recv()?;

        // Heartbeats prove liveness while idle, without resetting last_activity_ts.
        hub.handle_node_heartbeat(
            HeartbeatPayload {
                node_id: "n_sleep".to_string(),
                lifecycle_state: LifecycleState::Idle,
                quota_ratio: 1.0,
                load_ratio: 0.0,
            },
            1_250,
        )?;

        assert!(hub.sweep_idle_sleep(1_299)?.is_empty());

        let slept = hub.sweep_idle_sleep(1_300)?;
        assert_eq!(slept.len(), 1);
        assert_eq!(slept[0].node_id, "n_sleep");
        assert_eq!(slept[0].prev_state, LifecycleState::Idle);
        assert_eq!(slept[0].next_state, LifecycleState::Sleeping);
        assert_eq!(slept[0].reason_code, ReasonCode::IdleTimeout);

        let bcast = rx.try_recv()?;
        assert!(matches!(
            bcast,
            HubEvent::NodeState(StateChangePayload {
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Sleeping,
                reason_code: ReasonCode::IdleTimeout,
                ..
            })
        ));

        let no_flag_rec = hub
            .nodes()
            .get_node("n_no_flag")?
            .ok_or("missing_n_no_flag")?;
        assert_eq!(no_flag_rec.meta.lifecycle_state, LifecycleState::Idle);
        Ok(())
    }

    #[test]
    fn event_wake_auto_wakes_sleeping_node_while_offline_blocked_offboarded_fail()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        let mut rx = hub.events().subscribe();

        hub.nodes().upsert_profile(make_profile(
            "n_wake",
            khora_proto::FeatureFlags::AUTO_SLEEP,
            60,
            vec![1001],
        ))?;
        hub.create_space(make_space("sp_wake", vec!["n_wake"]))?;
        hub.handle_node_register(make_reg("n_wake"), 1_000)?;
        let _ = rx.try_recv()?;

        // Sleep n_wake at t=1060 -> Idle(2) -> Sleeping(5).
        let slept = hub.sweep_idle_sleep(1_060)?;
        assert_eq!(slept.len(), 1);
        let _ = rx.try_recv()?;

        // ClientInput targets sleeping n_wake -> auto-wakes 5 -> 2 (reason=102) and dispatches 202.
        let dispatch = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_wake".to_string(),
                target_node_id: Some("n_wake".to_string()),
                input_type: 0,
                content: "wake_up_task".to_string(),
            },
            1_065,
        )?;
        assert_eq!(dispatch.target_node_id, "n_wake");
        assert_eq!(dispatch.payload.input.content, "wake_up_task");

        let wake_bcast = rx.try_recv()?;
        assert!(matches!(
            wake_bcast,
            HubEvent::NodeState(StateChangePayload {
                prev_state: LifecycleState::Sleeping,
                next_state: LifecycleState::Idle,
                reason_code: ReasonCode::EventWake,
                ..
            })
        ));
        let rec = hub.nodes().get_node("n_wake")?.ok_or("missing_n_wake")?;
        assert_eq!(rec.meta.lifecycle_state, LifecycleState::Idle);

        // Blocked node still returns 3002 (NodeUnavailable).
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_wake".to_string(),
                space_id: Some("sp_wake".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: None,
            },
            1_066,
        )?;
        let blocked_err = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_wake".to_string(),
                target_node_id: Some("n_wake".to_string()),
                input_type: 0,
                content: "blocked".to_string(),
            },
            1_067,
        );
        assert_eq!(blocked_err, Err(ErrCode::NodeUnavailable));

        // Offline node still returns 3002 (NodeUnavailable).
        hub.handle_node_disconnect("n_wake", ReasonCode::GracefulDisconnect, 1_068)?;
        let offline_err = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_wake".to_string(),
                target_node_id: Some("n_wake".to_string()),
                input_type: 0,
                content: "offline".to_string(),
            },
            1_069,
        );
        assert_eq!(offline_err, Err(ErrCode::NodeUnavailable));

        // Offboarded node is removed from space; in GlobalPublic targeting it returns 3001 (NodeNotFound).
        hub.create_space(Space {
            space_id: "sp_pub".to_string(),
            space_type: SpaceType::GlobalPublic,
            gov_policy: GovPolicy::SteppedTurn,
            member_ids: Vec::new(),
            shared_mem_scope_id: "mem_pub".to_string(),
            stage_hint: None,
            max_turns: 0,
            token_budget_cap: 0,
            on_close_archive_mode: 0,
        })?;
        hub.offboard_node(
            "n_wake",
            OffboardReqPayload {
                offboard_mem_policy: OffboardMemPolicy::ColdSeal,
                target_node_id: None,
            },
            1_070,
        )?;
        let off_err = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_pub".to_string(),
                target_node_id: Some("n_wake".to_string()),
                input_type: 0,
                content: "offboarded".to_string(),
            },
            1_071,
        );
        assert_eq!(off_err, Err(ErrCode::NodeNotFound));
        Ok(())
    }

    #[test]
    fn memory_decay_sweep_demotes_aged_card_out_of_turn_dispatch_recall() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_decay", vec!["n_a"]))?;
        hub.handle_node_register(make_reg("n_a"), 1_000)?;

        hub.handle_mem_write(
            "n_a",
            TokenRole::Node,
            MemWriteReqPayload {
                mem_scope: MemScope::SpaceShared,
                space_id: Some("sp_decay".to_string()),
                summary: "legacy redis port 6379 config".to_string(),
                entity_ids: vec!["svc_redis".to_string()],
                source_event_ids: vec![],
                importance: 0.5,
            },
            1_000,
        )?;

        let before = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_decay".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "check redis port".to_string(),
            },
            1_010,
        )?;
        assert_eq!(before.payload.recalled_cards.len(), 1);

        // 60 days later -> 0-Token decay demotes card to ColdArchive (2).
        let future_ts = 1_010 + 60 * 86_400;
        let swept = hub.run_memory_decay_sweep(future_ts, DecayConfig::default())?;
        assert_eq!(swept, 1);

        let after = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_decay".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "check redis port".to_string(),
            },
            future_ts + 1,
        )?;
        assert!(after.payload.recalled_cards.is_empty());
        Ok(())
    }

    #[test]
    fn recent_history_truncates_oldest_by_turn_and_token_budget() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.set_max_history_turns(3);
        hub.set_history_token_budget(1024);
        hub.create_space(make_space("sp_hist", vec!["n_a"]))?;
        hub.handle_node_register(make_reg("n_a"), 100)?;

        let d1 = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hist".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "msg_1".to_string(),
            },
            101,
        )?;
        assert!(d1.payload.recent_history.is_empty());
        hub.handle_turn_done(
            "n_a",
            TurnDonePayload {
                turn_id: d1.payload.turn_id,
                status_code: 0,
                output: "ans_1".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            102,
        )?;

        let d2 = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hist".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "msg_2".to_string(),
            },
            103,
        )?;
        assert_eq!(d2.payload.recent_history.len(), 2);
        assert_eq!(d2.payload.recent_history[0].role, HistoryRole::User);
        assert_eq!(d2.payload.recent_history[0].content, "msg_1");
        assert_eq!(d2.payload.recent_history[1].role, HistoryRole::Assistant);
        assert_eq!(d2.payload.recent_history[1].content, "ans_1");
        hub.handle_turn_done(
            "n_a",
            TurnDonePayload {
                turn_id: d2.payload.turn_id,
                status_code: 0,
                output: "ans_2".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            104,
        )?;

        // Turn 3: 4 prior messages exist, capped to newest 3 (msg_1 dropped).
        let d3 = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hist".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "msg_3".to_string(),
            },
            105,
        )?;
        assert_eq!(d3.payload.recent_history.len(), 3);
        assert_eq!(d3.payload.recent_history[0].content, "ans_1");
        assert_eq!(d3.payload.recent_history[1].content, "msg_2");
        assert_eq!(d3.payload.recent_history[2].content, "ans_2");

        // Tight token budget keeps only the newest fitting message(s).
        hub.set_history_token_budget(3);
        let d4 = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hist".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "msg_4".to_string(),
            },
            106,
        )?;
        assert_eq!(d4.payload.recent_history.len(), 1);
        assert_eq!(d4.payload.recent_history[0].content, "msg_3");

        // Explicit `/new` reset clears prior space history for subsequent turns.
        hub.set_history_token_budget(1024);
        let _ = hub.reset_space_conversation("sp_hist", "client_1", Some("n_a"), 107)?;
        let d5 = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_hist".to_string(),
                target_node_id: Some("n_a".to_string()),
                input_type: 0,
                content: "fresh_after_new".to_string(),
            },
            108,
        )?;
        assert!(d5.payload.recent_history.is_empty());
        Ok(())
    }

    #[test]
    fn flow_router_auto_wakes_sleeping_target_and_enforces_max_turns_on_cycle()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut space = make_space("sp_flow", vec!["n_1", "n_2"]);
        space.max_turns = 2;
        hub.create_space(space)?;
        hub.handle_node_register(make_reg("n_1"), 100)?;
        hub.handle_node_register(make_reg("n_2"), 101)?;

        // Put n_2 to Sleeping (5)
        hub.transition_node_state_current(
            "n_2",
            LifecycleState::Sleeping,
            ReasonCode::IdleTimeout,
            None,
            None,
            102,
        )?;

        // Register cyclic flow n_1 <-> n_2
        hub.register_flow(FlowEdge {
            flow_id: "fl_1_2".to_string(),
            space_id: "sp_flow".to_string(),
            from_node_id: "n_1".to_string(),
            to_node_id: "n_2".to_string(),
            trigger_status_code: 0,
            enabled: true,
        })?;
        hub.register_flow(FlowEdge {
            flow_id: "fl_2_1".to_string(),
            space_id: "sp_flow".to_string(),
            from_node_id: "n_2".to_string(),
            to_node_id: "n_1".to_string(),
            trigger_status_code: 0,
            enabled: true,
        })?;

        let mut rx = hub.events().subscribe();
        let d1 = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_flow".to_string(),
                target_node_id: Some("n_1".to_string()),
                input_type: 0,
                content: "start_task".to_string(),
            },
            103,
        )?;

        // Turn 1 completes -> auto-wakes n_2 (5->2, reason=102) and dispatches n_1's output.
        let follow1 = hub.handle_turn_done_with_flows(
            "n_1",
            TurnDonePayload {
                turn_id: d1.payload.turn_id,
                status_code: 0,
                output: "draft_from_n1".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            104,
        )?;
        assert_eq!(follow1.len(), 1);
        assert_eq!(follow1[0].target_node_id, "n_2");
        assert_eq!(follow1[0].payload.input.from_id, "n_1");
        assert_eq!(follow1[0].payload.input.content, "draft_from_n1");

        let mut saw_wake = false;
        while let Ok(ev) = rx.try_recv() {
            if let HubEvent::NodeState(sc) = ev
                && sc.node_id == "n_2"
                && sc.prev_state == LifecycleState::Sleeping
                && sc.next_state == LifecycleState::Idle
                && sc.reason_code == ReasonCode::EventWake
            {
                saw_wake = true;
            }
        }
        assert!(saw_wake);

        // Turn 2 completes on n_2 -> turns_executed == max_turns (2) -> cycle stops cleanly!
        let follow2 = hub.handle_turn_done_with_flows(
            "n_2",
            TurnDonePayload {
                turn_id: follow1[0].payload.turn_id.clone(),
                status_code: 0,
                output: "review_from_n2".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            105,
        )?;
        assert!(follow2.is_empty());
        Ok(())
    }

    #[test]
    fn turn_chunk_phase_traces_coalesce_and_persist_on_turn_done_query()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_trace", vec!["n_trace"]))?;
        hub.handle_node_register(make_reg("n_trace"), 100)?;

        let dispatch = hub.submit_client_input(
            "client_u",
            ClientInputPayload {
                space_id: "sp_trace".to_string(),
                target_node_id: Some("n_trace".to_string()),
                input_type: 0,
                content: "diagnose latency".to_string(),
            },
            101,
        )?;
        let turn_id = dispatch.payload.turn_id;

        // Consecutive Reasoning chunks coalesce into one trace entry.
        hub.handle_turn_chunk(
            "n_trace",
            TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::Reasoning,
                delta: "step 1: ".to_string(),
                usage: None,
            },
        )?;
        hub.handle_turn_chunk(
            "n_trace",
            TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::Reasoning,
                delta: "inspect pool".to_string(),
                usage: None,
            },
        )?;
        // ToolExec chunk starts a new trace entry.
        hub.handle_turn_chunk(
            "n_trace",
            TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::ToolExec,
                delta: r#"{"tool_id":"fs.read","args":{"path":"db.toml"}}"#.to_string(),
                usage: None,
            },
        )?;
        // Verification chunk starts another trace entry.
        hub.handle_turn_chunk(
            "n_trace",
            TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::Verification,
                delta: "checks passed".to_string(),
                usage: None,
            },
        )?;
        // OutputDelta must NOT be stored inside phases.
        hub.handle_turn_chunk(
            "n_trace",
            TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::OutputDelta,
                delta: "final answer".to_string(),
                usage: None,
            },
        )?;

        hub.handle_turn_done(
            "n_trace",
            TurnDonePayload {
                turn_id: turn_id.clone(),
                status_code: 0,
                output: "final answer".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            105,
        )?;

        let resp = hub.query_node_records("n_trace", Some("sp_trace"), Some(&[204]), None, 10)?;
        assert_eq!(resp.node_id, "n_trace");
        assert_eq!(resp.records.len(), 1);
        assert_eq!(resp.records[0].op, OpCode::TurnDone);

        let persisted: TurnDonePayload = serde_json::from_value(resp.records[0].payload.clone())?;
        assert_eq!(persisted.turn_id, turn_id);
        assert_eq!(persisted.output, "final answer");
        assert_eq!(persisted.phases.len(), 3);
        assert_eq!(persisted.phases[0].phase_code, PhaseCode::Reasoning);
        assert_eq!(persisted.phases[0].content, "step 1: inspect pool");
        assert_eq!(persisted.phases[1].phase_code, PhaseCode::ToolExec);
        assert_eq!(
            persisted.phases[1].content,
            r#"{"tool_id":"fs.read","args":{"path":"db.toml"}}"#
        );
        assert_eq!(persisted.phases[2].phase_code, PhaseCode::Verification);
        assert_eq!(persisted.phases[2].content, "checks passed");
        Ok(())
    }

    #[test]
    fn autonomous_persona_evolve_auto_apply_rollback_and_sleep_hook()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        let mut meta = NodeMeta {
            node_id: "n_grow".to_string(),
            meta_version: 1,
            lifecycle_state: LifecycleState::Unregistered,
            reason_code: ReasonCode::Normal,
            feature_flags: FeatureFlags::PERSONA_EVOLUTION | FeatureFlags::SLEEP_CONSOLIDATION,
            contract: NodeContract {
                cap_codes: vec![1001],
                effective_ctx_tokens: 16_384,
                protocol_caps: 3,
                allowed_tools: Vec::new(),
                approval_required_tools: Vec::new(),
                idle_sleep_sec: 60,
                token_budget_daily: 50_000,
            },
            empirical: EmpiricalStats::default(),
            core_payload: CorePayload {
                essence: "base_persona_v1".to_string(),
                samples: vec!["s1".to_string()],
            },
            metrics: BTreeMap::new(),
            metric_rules: Vec::new(),
            runtime_control: None,
            capability_note: None,
        };
        meta.lifecycle_state = LifecycleState::Unregistered;
        hub.upsert_node_meta(meta)?;
        hub.create_space(make_space("sp_grow", vec!["n_grow"]))?;
        hub.handle_node_register(make_reg("n_grow"), 100)?;

        let card = hub.handle_mem_write(
            "n_grow",
            TokenRole::Node,
            MemWriteReqPayload {
                mem_scope: MemScope::Private,
                space_id: None,
                summary: "prefers_zero_copy_parsers".to_string(),
                entity_ids: vec!["rust".to_string()],
                source_event_ids: Vec::new(),
                importance: 0.9,
            },
            101,
        )?;

        // 1. World Rule #1: auto_apply == true immediately mutates essence, stores previous_essence,
        //    marks Accepted (1), logs op=105 audit record, and returns MetaSyncPayload.
        let (applied, sync_opt) = hub.evolve_persona_from_memory("n_grow", true, 102)?;
        assert_eq!(applied.status_code, ProposalStatus::Accepted);
        assert_eq!(applied.previous_essence.as_deref(), Some("base_persona_v1"));
        assert_eq!(applied.source_card_ids, vec![card.card_id]);
        assert!(
            applied
                .proposed_essence
                .contains("prefers_zero_copy_parsers")
        );

        let sync = sync_opt.ok_or("expected_meta_sync_on_auto_apply")?;
        assert_eq!(sync.node_id, "n_grow");
        assert_eq!(sync.meta_version, 2);
        assert_eq!(
            sync.core_payload.as_ref().map(|c| c.essence.as_str()),
            Some(applied.proposed_essence.as_str())
        );

        // 2. 1-click rollback restores previous_essence, bumps meta_version -> 3, marks Rejected (2).
        let (rolled_back, rb_sync) = hub.rollback_evolution_proposal(&applied.proposal_id, 103)?;
        assert_eq!(rolled_back.status_code, ProposalStatus::Rejected);
        assert_eq!(rb_sync.meta_version, 3);
        assert_eq!(
            rb_sync.core_payload.as_ref().map(|c| c.essence.as_str()),
            Some("base_persona_v1")
        );
        let node_after_rb = hub.nodes().get_node("n_grow")?.ok_or("missing_n_grow")?;
        assert_eq!(node_after_rb.meta.core_payload.essence, "base_persona_v1");

        // Double rollback must fail cleanly.
        assert_eq!(
            hub.rollback_evolution_proposal(&applied.proposal_id, 104),
            Err(ErrCode::InvalidPayload)
        );

        // 3. Sleep consolidation producing new hot private cards autonomously triggers growth.
        let d = hub.submit_client_input(
            "client_1",
            ClientInputPayload {
                space_id: "sp_grow".to_string(),
                target_node_id: Some("n_grow".to_string()),
                input_type: 0,
                content: "investigate wal checkpoint latency".to_string(),
            },
            110,
        )?;
        hub.handle_turn_done(
            "n_grow",
            TurnDonePayload {
                turn_id: d.payload.turn_id,
                status_code: 0,
                output: "tuned wal checkpoint batching".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            111,
        )?;
        let consolidated = hub.run_sleep_consolidation("n_grow", 120)?;
        assert!(!consolidated.is_empty());
        let evolved_node = hub.nodes().get_node("n_grow")?.ok_or("missing_n_grow")?;
        assert!(evolved_node.meta.meta_version >= 4);
        assert!(
            evolved_node
                .meta
                .core_payload
                .essence
                .contains("base_persona_v1")
        );
        assert_ne!(evolved_node.meta.core_payload.essence, "base_persona_v1");

        let audit = hub.query_node_records("n_grow", None, Some(&[105]), None, 20)?;
        assert!(audit.records.len() >= 3);
        Ok(())
    }

    #[test]
    fn collaborative_impression_structured_notes_reflection_and_no_loop()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        for node_id in ["n_a", "n_b"] {
            hub.upsert_node_meta(NodeMeta {
                node_id: node_id.to_string(),
                meta_version: 1,
                lifecycle_state: LifecycleState::Unregistered,
                reason_code: ReasonCode::Normal,
                feature_flags: FeatureFlags::RELATION_IMPRESSION,
                contract: NodeContract {
                    cap_codes: vec![1001],
                    effective_ctx_tokens: 16_384,
                    protocol_caps: 3,
                    allowed_tools: vec![WORLD_TOOL_UPDATE_RELATION.to_string()],
                    approval_required_tools: Vec::new(),
                    idle_sleep_sec: 0,
                    token_budget_daily: 50_000,
                },
                empirical: EmpiricalStats::default(),
                core_payload: CorePayload::default(),
                metrics: BTreeMap::new(),
                metric_rules: Vec::new(),
                runtime_control: None,
                capability_note: None,
            })?;
        }
        hub.create_space(make_space("sp_collab", vec!["n_a", "n_b"]))?;
        hub.handle_node_register(make_reg("n_a"), 100)?;
        hub.handle_node_register(make_reg("n_b"), 100)?;

        // Peer collaboration turn: n_a -> n_b.
        let d1 = hub.submit_client_input(
            "n_a",
            ClientInputPayload {
                space_id: "sp_collab".to_string(),
                target_node_id: Some("n_b".to_string()),
                input_type: 0,
                content: "review wal design".to_string(),
            },
            101,
        )?;
        hub.handle_turn_done(
            "n_b",
            TurnDonePayload {
                turn_id: d1.payload.turn_id,
                status_code: 0,
                output: "verified\nWAL fsync safety".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            102,
        )?;

        let b_rels = hub.list_relations("n_b")?;
        assert_eq!(b_rels.len(), 1);
        assert_eq!(b_rels[0].target_node_id, "n_a");
        assert!((b_rels[0].affinity - 0.55).abs() < 1e-4);
        assert_ne!(b_rels[0].note, "collab");
        assert_eq!(b_rels[0].note, "sp:sp_collab n:1 ok:0");
        assert!(!b_rels[0].note.contains("verified WAL fsync safety"));

        // Audit record exists in GET /v1/nodes/n_b/records.
        let rec = hub.query_node_records("n_b", Some("sp_collab"), Some(&[105]), None, 10)?;
        assert!(
            rec.records
                .iter()
                .any(|r| r.payload.get("rule").and_then(Value::as_str) == Some("relation_collab"))
        );

        // Trigger World-Rule reflection on idle n_b -> dispatches from_id="world_rule".
        let (rel_before, maybe_disp) = hub.trigger_relation_reflection(
            "n_b",
            "n_a",
            Some("sp_collab"),
            Some("great wal review"),
            105,
        )?;
        assert_eq!(rel_before.target_node_id, "n_a");
        let disp = maybe_disp.ok_or("expected_world_rule_reflection_dispatch")?;
        assert_eq!(disp.target_node_id, "n_b");
        assert_eq!(disp.payload.input.from_id, WORLD_RULE_ACTOR_ID);
        let reflect_json: Value = serde_json::from_str(&disp.payload.input.content)?;
        assert_eq!(reflect_json["world_rule"], "relation_reflect");
        assert_eq!(reflect_json["peer_id"], "n_a");
        assert_eq!(reflect_json["space_id"], "sp_collab");
        assert_eq!(reflect_json["excerpt"], "great wal review");

        // While n_b is Busy with the reflection turn, triggering again returns None (no double dispatch).
        let (_, while_busy) =
            hub.trigger_relation_reflection("n_b", "n_a", Some("sp_collab"), None, 106)?;
        assert!(while_busy.is_none());

        // Completing the reflection turn MUST NOT re-trigger peer relation nudging (zero infinite loop).
        let affinity_before_done = hub.list_relations("n_b")?[0].affinity;
        hub.handle_turn_done(
            "n_b",
            TurnDonePayload {
                turn_id: disp.payload.turn_id,
                status_code: 0,
                output: "reflection complete".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            107,
        )?;
        let affinity_after_done = hub.list_relations("n_b")?[0].affinity;
        assert!((affinity_after_done - affinity_before_done).abs() < 1e-6);

        // Agent-authored note via upsert_relation is preserved across subsequent collab turns.
        hub.upsert_relation(
            "n_b",
            "n_a",
            RelationUpsertBody {
                affinity: 0.75,
                note: "Trusted systems architect who writes thorough specs".to_string(),
            },
            108,
        )?;
        let d2 = hub.submit_client_input(
            "n_a",
            ClientInputPayload {
                space_id: "sp_collab".to_string(),
                target_node_id: Some("n_b".to_string()),
                input_type: 0,
                content: "second collab".to_string(),
            },
            109,
        )?;
        hub.handle_turn_done(
            "n_b",
            TurnDonePayload {
                turn_id: d2.payload.turn_id,
                status_code: 0,
                output: "second done".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            110,
        )?;
        let preserved = hub.list_relations("n_b")?;
        assert!((preserved[0].affinity - 0.80).abs() < 1e-4);
        assert_eq!(
            preserved[0].note,
            "Trusted systems architect who writes thorough specs"
        );
        Ok(())
    }

    #[test]
    fn handoff_ping_pong_reminds_human_without_blocking() -> Result<(), Box<dyn std::error::Error>>
    {
        let bus = EventBus::new(64);
        let mut rx = bus.subscribe();
        let hub = HubEngine::with_event_bus(bus)?;

        for nid in ["n_a", "n_b"] {
            hub.upsert_node_meta(NodeMeta {
                node_id: nid.to_string(),
                meta_version: 1,
                lifecycle_state: LifecycleState::Offline,
                reason_code: ReasonCode::Normal,
                feature_flags: FeatureFlags::empty(),
                contract: NodeContract {
                    cap_codes: Vec::new(),
                    effective_ctx_tokens: 16_384,
                    protocol_caps: 3,
                    allowed_tools: vec![WORLD_TOOL_HANDOFF.to_string()],
                    approval_required_tools: Vec::new(),
                    idle_sleep_sec: 0,
                    token_budget_daily: 50_000,
                },
                empirical: EmpiricalStats::default(),
                core_payload: CorePayload::default(),
                metrics: BTreeMap::new(),
                metric_rules: Vec::new(),
                runtime_control: None,
                capability_note: Some(format!("host=dev-box node={nid}")),
            })?;
        }
        let mut sp = make_space("sp_pp", vec!["n_a", "n_b"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_a"), 100)?;
        hub.handle_node_register(make_reg("n_b"), 100)?;

        let run_handoff = |from: &str, to: &str, ts: i64| -> Result<Value, ErrCode> {
            let (val, dispatches) = hub.execute_world_tool(
                from,
                TokenRole::Node,
                Some("sp_pp"),
                WORLD_TOOL_HANDOFF,
                &json!({ "target_node_id": to, "space_id": "sp_pp", "content": "pass work" }),
                ts,
            )?;
            assert_eq!(dispatches.len(), 1);
            // Complete the target turn immediately so the next bounce can run cleanly.
            hub.handle_turn_done(
                to,
                TurnDonePayload {
                    turn_id: dispatches[0].payload.turn_id.clone(),
                    status_code: 0,
                    output: "ok".to_string(),
                    usage: UsageStats::default(),
                    phases: Vec::new(),
                },
                ts + 1,
            )?;
            Ok(val)
        };

        // Bounce 1: A -> B (allowed, no reminder yet)
        let v1 = run_handoff("n_a", "n_b", 200)?;
        assert_eq!(v1["handoff_advisory"]["human_reminder_sent"], json!(false));

        // Bounce 2: B -> A (allowed, still under threshold)
        let v2 = run_handoff("n_b", "n_a", 210)?;
        assert_eq!(v2["handoff_advisory"]["human_reminder_sent"], json!(false));

        // Bounce 3: A -> B (MUST STILL SUCCEED without blocking, AND emit non-blocking human reminder!)
        let v3 = run_handoff("n_a", "n_b", 220)?;
        assert_eq!(v3["executed_by_hub"], json!(true));
        assert_eq!(v3["handoff_advisory"]["blocked"], json!(false));
        assert_eq!(v3["handoff_advisory"]["human_reminder_sent"], json!(true));
        assert_eq!(v3["handoff_advisory"]["pair_bounces"], json!(3));

        let mut saw_reminder = false;
        while let Ok(ev) = rx.try_recv() {
            if let crate::HubEvent::WorldStimulus(ws) = ev
                && ws.trajectory_kind == "handoff_loop_reminder"
            {
                assert_eq!(ws.data["blocked"], json!(false));
                assert_eq!(ws.data["pair_bounces"], json!(3));
                saw_reminder = true;
            }
        }
        assert!(
            saw_reminder,
            "expected non-blocking handoff_loop_reminder broadcast"
        );
        Ok(())
    }

    #[test]
    fn agent_self_managed_schedule_lifecycle_and_ownership_isolation() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_global", vec!["n_a", "n_b"]))?;
        hub.handle_node_register(make_reg("n_a"), 100)?;
        hub.handle_node_register(make_reg("n_b"), 100)?;

        // 1. Agent n_a schedules itself WITHOUT specifying owner_node_id (defaults to self)
        let (created, _) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_TASK,
            &json!({
                "delay_sec": 60,
                "repeat_interval_sec": 300,
                "content": "step 1: check progress"
            }),
            1000,
        )?;
        let task_id = created["task_id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_default();
        assert!(!task_id.is_empty(), "create response must carry task_id");
        assert_eq!(created["owner_node_id"], json!("n_a"));
        assert_eq!(created["created_by"], json!("n_a"));
        assert_eq!(created["start_at_ts"], json!(1060));

        // 2. Agent n_a lists its own schedules via owner_node_id="self"
        let (listed, _) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_LIST,
            &json!({ "owner_node_id": "self" }),
            1010,
        )?;
        assert_eq!(listed["count"], json!(1));
        assert_eq!(listed["tasks"][0]["task_id"], json!(task_id));
        assert_eq!(listed["tasks"][0]["next_in_sec"], json!(50));

        // 3. Sweep fires at ts=1060 and injects scheduled_wakeup stage_hint with task_id
        let sweep = hub.sweep_scheduled_tasks(1060)?;
        assert_eq!(sweep.dispatches.len(), 1);
        assert_eq!(
            sweep.dispatches[0].payload.input.content,
            "step 1: check progress"
        );
        let hint = sweep.dispatches[0]
            .payload
            .stage_hint
            .as_deref()
            .unwrap_or("");
        assert!(hint.contains("scheduled_wakeup"));
        assert!(hint.contains(&task_id));

        // 4. Unauthorized peer n_b CANNOT modify or cancel n_a's schedule
        let err_upd = hub.execute_world_tool(
            "n_b",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_UPDATE,
            &json!({ "task_id": task_id, "enabled": false }),
            1070,
        );
        assert!(matches!(err_upd, Err(ErrCode::PermissionDenied)));

        let err_cancel = hub.execute_world_tool(
            "n_b",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_CANCEL,
            &json!({ "task_id": task_id }),
            1070,
        );
        assert!(matches!(err_cancel, Err(ErrCode::PermissionDenied)));

        // 5. Agent n_a updates its own schedule (new memo + pause + new cadence)
        let (updated, _) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_UPDATE,
            &json!({
                "task_id": task_id,
                "enabled": false,
                "repeat_interval_sec": 600,
                "content": "step 2: final verification"
            }),
            1080,
        )?;
        assert_eq!(updated["enabled"], json!(false));
        assert_eq!(updated["repeat_interval_sec"], json!(600));
        assert_eq!(updated["content"], json!("step 2: final verification"));

        // Default list excludes disabled; include_disabled=true returns it
        let (active_list, _) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_LIST,
            &json!({ "owner_node_id": "self" }),
            1085,
        )?;
        assert_eq!(active_list["count"], json!(0));
        let (all_list, _) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_LIST,
            &json!({ "owner_node_id": "self", "include_disabled": true }),
            1085,
        )?;
        assert_eq!(all_list["count"], json!(1));

        // 6. Agent n_a self-cancels once job is finished
        let (cancelled, _) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_global"),
            WORLD_TOOL_SCHEDULE_CANCEL,
            &json!({ "task_id": task_id }),
            1090,
        )?;
        assert_eq!(cancelled["cancelled"], json!(true));
        assert!(hub.list_scheduled_tasks()?.is_empty());
        Ok(())
    }

    #[test]
    fn artifact_provenance_tracks_maintainers_live_availability_and_auto_encodes_private_episode()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_docs", vec!["n_win", "n_mac"]))?;
        hub.handle_node_register(make_reg("n_win"), 100)?;
        hub.handle_node_register(make_reg("n_mac"), 101)?;

        // 1. n_win publishes shared architecture doc v1
        let (put_v1, _) = hub.execute_world_tool(
            "n_win",
            TokenRole::Node,
            Some("sp_docs"),
            WORLD_TOOL_ARTIFACT_PUT,
            &json!({
                "artifact_id": "art_khora_deploy",
                "title": "Khora Deploy Runbook",
                "content": "Docker compose runs on khora-host port 18780",
                "tags": ["deploy", "infra"]
            }),
            200,
        )?;
        assert_eq!(put_v1["version"], json!(1));
        assert_eq!(put_v1["created_by"], json!("n_win"));
        assert_eq!(put_v1["last_updated_by"], json!("n_win"));

        // 2. n_mac updates v2 -> created_by stays n_win, last_updated_by becomes n_mac, both in contributors
        let (put_v2, _) = hub.execute_world_tool(
            "n_mac",
            TokenRole::Node,
            Some("sp_docs"),
            WORLD_TOOL_ARTIFACT_PUT,
            &json!({
                "artifact_id": "art_khora_deploy",
                "title": "Khora Deploy Runbook",
                "content": "Updated with LAN 127.0.0.1 WS checklist",
                "tags": ["deploy", "wireguard"]
            }),
            210,
        )?;
        assert_eq!(put_v2["version"], json!(2));
        assert_eq!(put_v2["created_by"], json!("n_win"));
        assert_eq!(put_v2["last_updated_by"], json!("n_mac"));
        assert_eq!(put_v2["contributors"], json!(["n_win", "n_mac"]));

        // 3. Disconnect n_mac so n_win is Idle (available=true) and n_mac is Offline (available=false)
        let _ = hub.handle_node_disconnect("n_mac", ReasonCode::Normal, 220)?;

        let (got, _) = hub.execute_world_tool(
            "n_win",
            TokenRole::Node,
            Some("sp_docs"),
            WORLD_TOOL_ARTIFACT_GET,
            &json!({ "artifact_id": "art_khora_deploy" }),
            225,
        )?;
        let maintainers = got["maintainers"]
            .as_array()
            .ok_or(ErrCode::InternalError)?;
        assert_eq!(maintainers.len(), 2);
        let mac_entry = maintainers
            .iter()
            .find(|m| m["node_id"] == json!("n_mac"))
            .ok_or(ErrCode::InternalError)?;
        let win_entry = maintainers
            .iter()
            .find(|m| m["node_id"] == json!("n_win"))
            .ok_or(ErrCode::InternalError)?;
        assert_eq!(mac_entry["state_label"], json!("offline"));
        assert_eq!(mac_entry["available"], json!(false));
        assert_eq!(win_entry["state_label"], json!("idle"));
        assert_eq!(win_entry["available"], json!(true));

        // 4. World observe surfaces shared_artifacts with live maintainers
        let (obs, _) = hub.execute_world_tool(
            "n_win",
            TokenRole::Node,
            Some("sp_docs"),
            WORLD_TOOL_WORLD_OBSERVE,
            &json!({}),
            230,
        )?;
        let obs_arts = obs["shared_artifacts"]
            .as_array()
            .ok_or(ErrCode::InternalError)?;
        assert_eq!(obs_arts.len(), 1);
        assert_eq!(obs_arts[0]["artifact_id"], json!("art_khora_deploy"));

        // 5. Substantive completed turn auto-encodes Private episodic memory for n_win (never leaked to n_mac)
        let d1 = hub.submit_client_input(
            "operator",
            ClientInputPayload {
                space_id: "sp_docs".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "Check art_khora_deploy wireguard port timeout error".to_string(),
            },
            240,
        )?;
        hub.handle_turn_done(
            "n_win",
            TurnDonePayload {
                turn_id: d1.payload.turn_id,
                status_code: 0,
                output: "Fixed wireguard port 18780 timeout by updating firewall rules and art_khora_deploy.".to_string(),
                usage: khora_proto::UsageStats::default(),
                phases: Vec::new(),
            },
            245,
        )?;
        let win_cards = hub.list_cards_audit(Some(MemScope::Private), Some("n_win"), true)?;
        assert_eq!(win_cards.len(), 1);
        assert!(
            win_cards[0]
                .entity_ids
                .iter()
                .any(|e| e == "art_khora_deploy")
        );
        let mac_cards = hub.list_cards_audit(Some(MemScope::Private), Some("n_mac"), true)?;
        assert!(mac_cards.is_empty());

        // 6. Casual short turn does NOT spam episodic memory
        let d2 = hub.submit_client_input(
            "operator",
            ClientInputPayload {
                space_id: "sp_docs".to_string(),
                target_node_id: Some("n_win".to_string()),
                input_type: 0,
                content: "hi".to_string(),
            },
            250,
        )?;
        hub.handle_turn_done(
            "n_win",
            TurnDonePayload {
                turn_id: d2.payload.turn_id,
                status_code: 0,
                output: "hello".to_string(),
                usage: khora_proto::UsageStats::default(),
                phases: Vec::new(),
            },
            252,
        )?;
        let win_cards_after = hub.list_cards_audit(Some(MemScope::Private), Some("n_win"), true)?;
        assert_eq!(win_cards_after.len(), 1);
        Ok(())
    }

    #[test]
    fn budget_override_preserves_counts_and_usage_timeseries_buckets_by_hour_and_day()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_usage", vec!["n_codex", "n_gemini"]))?;
        for (nid, cap) in [("n_codex", 1_000_u64), ("n_gemini", 5_000_u64)] {
            hub.handle_node_register(make_reg(nid), 1_699_900_000)?;
            hub.patch_node_meta(
                nid,
                khora_proto::NodeMetaPatchPayload {
                    token_budget_daily: Some(cap),
                    ..Default::default()
                },
            )?;
        }

        // Base timestamp: 1_700_006_400 (UTC+8 midnight aligned hour)
        let t0 = 1_700_006_400_i64;
        let t_prev_hour = t0 - 3_600;
        let t_prev_day = t0 - 86_400;

        // Turn 1: n_codex yesterday
        let d_y = hub.submit_client_input(
            "op",
            ClientInputPayload {
                space_id: "sp_usage".to_string(),
                target_node_id: Some("n_codex".to_string()),
                input_type: 0,
                content: "check yesterday".to_string(),
            },
            t_prev_day,
        )?;
        hub.handle_turn_done(
            "n_codex",
            TurnDonePayload {
                turn_id: d_y.payload.turn_id,
                status_code: 0,
                output: "done yesterday".to_string(),
                usage: UsageStats {
                    in_tokens: 400,
                    cached_in_tokens: 300,
                    out_tokens: 100,
                    latency_ms: 1200,
                },
                phases: Vec::new(),
            },
            t_prev_day + 5,
        )?;

        // Turn 2: n_gemini 1 hour ago
        let d_h = hub.submit_client_input(
            "op",
            ClientInputPayload {
                space_id: "sp_usage".to_string(),
                target_node_id: Some("n_gemini".to_string()),
                input_type: 0,
                content: "check hour".to_string(),
            },
            t_prev_hour,
        )?;
        hub.handle_turn_done(
            "n_gemini",
            TurnDonePayload {
                turn_id: d_h.payload.turn_id,
                status_code: 0,
                output: "done hour".to_string(),
                usage: UsageStats {
                    in_tokens: 600,
                    cached_in_tokens: 200,
                    out_tokens: 200,
                    latency_ms: 800,
                },
                phases: Vec::new(),
            },
            t_prev_hour + 5,
        )?;

        // Turn 3: n_codex now -> exceeds 1_000 cap (1_500 spent)
        let d_now = hub.submit_client_input(
            "op",
            ClientInputPayload {
                space_id: "sp_usage".to_string(),
                target_node_id: Some("n_codex".to_string()),
                input_type: 0,
                content: "check now".to_string(),
            },
            t0,
        )?;
        hub.handle_turn_done(
            "n_codex",
            TurnDonePayload {
                turn_id: d_now.payload.turn_id,
                status_code: 0,
                output: "done now".to_string(),
                usage: UsageStats {
                    in_tokens: 1_200,
                    cached_in_tokens: 1_000,
                    out_tokens: 300,
                    latency_ms: 2_000,
                },
                phases: Vec::new(),
            },
            t0 + 10,
        )?;

        assert!(hub.is_autonomous_budget_exhausted("n_codex", t0 + 20));
        assert_eq!(hub.node_daily_tokens_spent("n_codex", t0 + 20), 1_500);

        // Release breaker for today WITHOUT clearing daily token count!
        assert!(hub.set_node_budget_override("n_codex", true, t0 + 20)?);
        assert!(!hub.is_autonomous_budget_exhausted("n_codex", t0 + 20));
        assert_eq!(hub.node_daily_tokens_spent("n_codex", t0 + 20), 1_500);

        let gr = hub.world_guardrails_snapshot(t0 + 20)?;
        let codex_gr = gr["nodes"]
            .as_array()
            .and_then(|a| a.iter().find(|r| r["node_id"] == "n_codex"))
            .expect("codex row");
        assert_eq!(codex_gr["daily_spent_tokens"], 1_500);
        assert_eq!(codex_gr["budget_over_cap"], true);
        assert_eq!(codex_gr["budget_overridden_today"], true);
        assert_eq!(codex_gr["budget_exhausted"], false);

        // Re-lock breaker for today -> immediately exhausted again with count preserved
        assert!(!hub.set_node_budget_override("n_codex", false, t0 + 25)?);
        assert!(hub.is_autonomous_budget_exhausted("n_codex", t0 + 25));
        assert_eq!(hub.node_daily_tokens_spent("n_codex", t0 + 25), 1_500);

        // Re-enable override and verify hourly & daily usage time-series
        hub.set_node_budget_override("n_codex", true, t0 + 30)?;
        let hourly = hub.world_usage_timeseries("hour", 4, 480, t0 + 30)?;
        assert_eq!(hourly["granularity"], "hour");
        assert_eq!(hourly["buckets"].as_array().map(Vec::len), Some(4));
        assert_eq!(hourly["totals"]["spent_tokens"], 2_300); // 800 + 1500
        assert_eq!(hourly["totals"]["turns"], 2);

        let daily = hub.world_usage_timeseries("day", 3, 480, t0 + 30)?;
        assert_eq!(daily["granularity"], "day");
        assert_eq!(daily["buckets"].as_array().map(Vec::len), Some(3));
        assert_eq!(daily["totals"]["spent_tokens"], 2_800); // 500 + 800 + 1500
        assert_eq!(daily["totals"]["turns"], 3);
        Ok(())
    }

    #[test]
    fn pulse_rotates_fairly_cjk_matching_picks_specialist_and_essence_filters_raw_logs()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_rot", vec!["n_alpha", "n_beta", "n_gamma"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_alpha"), 1_000)?;
        hub.handle_node_register(make_reg("n_beta"), 1_001)?;
        hub.handle_node_register(make_reg("n_gamma"), 1_002)?;

        // 1. Autonomous pulse rotates fairly across all 3 Idle members (not stuck on n_alpha!)
        let d1 = hub.run_autonomous_pulse(1_300, 120)?;
        assert_eq!(d1.len(), 1);
        let first = d1[0].target_node_id.clone();
        hub.handle_turn_done(
            &first,
            TurnDonePayload {
                turn_id: d1[0].payload.turn_id.clone(),
                status_code: 0,
                output: "ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_305,
        )?;

        let d2 = hub.run_autonomous_pulse(1_500, 120)?;
        assert_eq!(d2.len(), 1);
        let second = d2[0].target_node_id.clone();
        assert_ne!(second, first);
        hub.handle_turn_done(
            &second,
            TurnDonePayload {
                turn_id: d2[0].payload.turn_id.clone(),
                status_code: 0,
                output: "ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_505,
        )?;

        let d3 = hub.run_autonomous_pulse(1_700, 120)?;
        assert_eq!(d3.len(), 1);
        let third = d3[0].target_node_id.clone();
        assert_ne!(third, first);
        assert_ne!(third, second);
        hub.handle_turn_done(
            &third,
            TurnDonePayload {
                turn_id: d3[0].payload.turn_id.clone(),
                status_code: 0,
                output: "ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_705,
        )?;

        // 2. CJK 2-gram capability_note matching picks the specialist over alphabetically-first n_alpha
        // \u{5f00}\u{53d1}\u{9a8c}\u{6536} = dev+verify, \u{65e5}\u{5e38}\u{7b54}\u{7591} = daily Q&A
        hub.patch_node_meta(
            "n_alpha",
            khora_proto::NodeMetaPatchPayload {
                capability_note: Some(
                    "\u{65e5}\u{5e38}\u{7b54}\u{7591}\u{60c5}\u{7eea}\u{4ef7}\u{503c}".to_string(),
                ),
                ..Default::default()
            },
        )?;
        hub.patch_node_meta(
            "n_gamma",
            khora_proto::NodeMetaPatchPayload {
                capability_note: Some(
                    "\u{6838}\u{5fc3}\u{5f00}\u{53d1}\u{67b6}\u{6784}\u{9a8c}\u{6536}".to_string(),
                ),
                ..Default::default()
            },
        )?;
        let (owner, _) = hub
            .select_best_owner_and_verifier(
                "sp_rot",
                "\u{8bf7}\u{63a8}\u{8fdb}\u{6838}\u{5fc3}\u{5f00}\u{53d1}\u{4e0e}\u{9a8c}\u{6536}",
                1_800,
            )
            .expect("owner selected");
        assert_eq!(owner, "n_gamma");

        // 3. build_proposed_essence filters out raw episodic logs while preserving distilled traits
        let clean = MemoryCard {
            card_id: "mc_1".to_string(),
            mem_scope: MemScope::Private,
            owner_id: "n_gamma".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "prefers_strict_contracts".to_string(),
            source_event_ids: Vec::new(),
            entity_ids: Vec::new(),
            importance: 0.9,
            heat_score: 0.9,
            recall_count: 1,
            created_at: 100,
            last_recalled_at: 100,
        };
        let mut raw_log = clean.clone();
        raw_log.card_id = "mc_2".to_string();
        raw_log.summary = "201:{\"event_id\":\"e_234\",\"facts\":{}}".to_string();
        let mut episodic = clean.clone();
        episodic.card_id = "mc_3".to_string();
        episodic.summary = "[sp_global|admin_0] hello => world".to_string();

        let ess = build_proposed_essence("n_gamma", "Core Engineer", &[raw_log, episodic, clean]);
        assert!(ess.contains("prefers_strict_contracts"));
        assert!(!ess.contains("event_id"));
        assert!(!ess.contains("sp_global"));
        Ok(())
    }

    #[test]
    fn failed_subtask_turn_auto_fails_over_to_healthy_peer() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_failover", vec!["n_broken", "n_healthy"]))?;
        hub.handle_node_register(make_reg("n_broken"), 1_000)?;
        hub.handle_node_register(make_reg("n_healthy"), 1_001)?;

        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_failover".to_string(),
                objective: "Ship regression fix".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_010,
        )?;
        let (st, adv) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_reg".to_string()),
                owner_node_id: Some("n_broken".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Run regression tests".to_string(),
                max_retries: Some(2),
            },
            1_011,
        )?;
        assert_eq!(adv.dispatches.len(), 1);
        assert_eq!(adv.dispatches[0].target_node_id, "n_broken");
        let failed_tid = adv.dispatches[0].payload.turn_id.clone();

        // n_broken fails with non-zero status_code (e.g. 402 Insufficient Balance)
        let failover_dispatches = hub.handle_turn_done_with_flows(
            "n_broken",
            TurnDonePayload {
                turn_id: failed_tid,
                status_code: 1,
                output: "[CLI error exit=1] QUOTA (402): Insufficient Balance".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_015,
        )?;
        assert_eq!(failover_dispatches.len(), 1);
        assert_eq!(failover_dispatches[0].target_node_id, "n_healthy");

        let detail = hub.get_goal_with_subtasks(&goal.goal_id)?;
        let updated = detail
            .subtasks
            .iter()
            .find(|s| s.subtask_id == st.subtask_id)
            .expect("subtask");
        assert_eq!(updated.status, SubtaskStatus::Running);
        assert_eq!(updated.owner_node_id.as_deref(), Some("n_healthy"));
        assert_eq!(updated.retries, 1);
        assert!(
            updated
                .last_feedback
                .as_deref()
                .unwrap_or("")
                .contains("Insufficient Balance")
        );
        Ok(())
    }

    #[test]
    fn world_pulse_includes_active_goals_and_backs_off_on_empty_noop_turns() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_idle", vec!["n_solo"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_solo"), 1_000)?;
        let _goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_idle".to_string(),
                objective: "Prepare joint acceptance".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_010,
        )?;

        // First pulse at t=1_200 succeeds and carries active_goals + idle_options
        let p1 = hub.run_autonomous_pulse(1_200, 120)?;
        assert_eq!(p1.len(), 1);
        let body: Value =
            serde_json::from_str(&p1[0].payload.input.content).expect("pulse json body");
        assert_eq!(body["active_goals"].as_array().map(Vec::len), Some(1));
        assert!(
            body["idle_options"]
                .as_str()
                .unwrap_or("")
                .contains("khora_skill_publish")
        );

        // Node replies empty -> empty streak becomes 1 (next cooldown = 240s, not 120s)
        hub.handle_turn_done(
            "n_solo",
            TurnDonePayload {
                turn_id: p1[0].payload.turn_id.clone(),
                status_code: 0,
                output: String::new(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_205,
        )?;

        // At 1_205 + 150 = 1_355 (< 240s), pulse MUST be skipped by adaptive backoff
        assert!(hub.run_autonomous_pulse(1_355, 120)?.is_empty());

        // At 1_205 + 250 = 1_455 (>= 240s), pulse fires again
        let p2 = hub.run_autonomous_pulse(1_455, 120)?;
        assert_eq!(p2.len(), 1);
        // Substantive reply resets streak back to 0 (cooldown returns to 120s)
        hub.handle_turn_done(
            "n_solo",
            TurnDonePayload {
                turn_id: p2[0].payload.turn_id.clone(),
                status_code: 0,
                output: "Prepped joint acceptance replay script and published playbook."
                    .to_string(),
                usage: UsageStats {
                    in_tokens: 100,
                    cached_in_tokens: 0,
                    out_tokens: 40,
                    latency_ms: 500,
                },
                phases: Vec::new(),
            },
            1_460,
        )?;
        let p3 = hub.run_autonomous_pulse(1_590, 120)?;
        assert_eq!(p3.len(), 1);
        Ok(())
    }

    #[test]
    fn verifier_disconnect_never_hands_verify_turn_back_to_subtask_owner() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_indep", vec!["n_owner", "n_verifier"]))?;
        hub.handle_node_register(make_reg("n_owner"), 1_000)?;
        hub.handle_node_register(make_reg("n_verifier"), 1_001)?;

        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_indep".to_string(),
                objective: "Independent verify guard".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_010,
        )?;
        let (st, _) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_v".to_string()),
                owner_node_id: Some("n_owner".to_string()),
                verifier_node_id: Some("n_verifier".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Implement fix".to_string(),
                max_retries: Some(2),
            },
            1_011,
        )?;
        let (in_review, verify_dispatches) =
            hub.complete_subtask("n_owner", &st.subtask_id, true, "done".to_string(), 1_020)?;
        assert_eq!(in_review.status, SubtaskStatus::InReview);
        assert_eq!(verify_dispatches.len(), 1);
        assert_eq!(verify_dispatches[0].target_node_id, "n_verifier");

        // Verifier disconnects mid-verification while ONLY n_owner is online!
        let stop = hub.handle_node_disconnect("n_verifier", ReasonCode::HeartbeatTimeout, 1_030)?;
        // MUST NOT hand off the verification turn back to n_owner (anti-self-review!)
        assert!(stop.handoff_dispatches.is_empty());

        // Subtask stays InReview with active_turn_id preserved during the disconnect grace window
        // so reconnect reconciliation can re-attach if the verifier's local process is still alive;
        // once n_verifier reconnects fresh (Idle without the turn), sweep_goal_boards cleanly
        // re-dispatches verification to n_verifier!
        let detail = hub.get_goal_with_subtasks(&goal.goal_id)?;
        let refreshed = detail
            .subtasks
            .iter()
            .find(|s| s.subtask_id == st.subtask_id)
            .expect("subtask");
        assert_eq!(refreshed.status, SubtaskStatus::InReview);
        assert!(refreshed.active_turn_id.is_some());

        // Reconnect n_verifier fresh (without in-flight turn) -> sweep_goal_boards cleanly re-dispatches to n_verifier!
        hub.handle_node_register(make_reg("n_verifier"), 1_040)?;
        let sweep = hub.sweep_goal_boards(1_041)?;
        assert_eq!(sweep.dispatches.len(), 1);
        assert_eq!(sweep.dispatches[0].target_node_id, "n_verifier");
        Ok(())
    }

    #[test]
    fn recover_blocked_node_restores_quota_exhausted_node_without_restart() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_rec", vec!["n_dp"]))?;
        hub.handle_node_register(make_reg("n_dp"), 1_000)?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_dp".to_string(),
                space_id: Some("sp_rec".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: None,
            },
            1_010,
        )?;
        assert_eq!(
            hub.submit_client_input(
                "op",
                ClientInputPayload {
                    space_id: "sp_rec".to_string(),
                    target_node_id: Some("n_dp".to_string()),
                    input_type: 0,
                    content: "blocked".to_string(),
                },
                1_015,
            )
            .err(),
            Some(ErrCode::NodeUnavailable)
        );

        // Operator clicks Recover after topping up balance -> immediately schedulable again!
        let (meta, _) = hub.recover_blocked_node("n_dp", 1_020)?;
        assert_eq!(meta.lifecycle_state, LifecycleState::Idle);
        assert_eq!(meta.reason_code, ReasonCode::Normal);

        // Adapter with stale local prev_state=Blocked can smoothly transition straight to Busy!
        let _disp = hub.submit_client_input(
            "op",
            ClientInputPayload {
                space_id: "sp_rec".to_string(),
                target_node_id: Some("n_dp".to_string()),
                input_type: 0,
                content: "resumed".to_string(),
            },
            1_025,
        )?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_dp".to_string(),
                space_id: Some("sp_rec".to_string()),
                prev_state: LifecycleState::Blocked,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: None,
            },
            1_026,
        )?;
        Ok(())
    }

    #[test]
    fn dispatch_weight_prioritizes_primary_nodes_over_light_and_passive_peers()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_w", vec!["n_light", "n_primary_a", "n_primary_b"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_light"), 1_000)?;
        hub.handle_node_register(make_reg("n_primary_a"), 1_000)?;
        hub.handle_node_register(make_reg("n_primary_b"), 1_000)?;

        assert_eq!(hub.set_node_dispatch_weight("n_light", 15, 1_001)?, 15);
        assert_eq!(
            hub.set_node_dispatch_weight("n_primary_a", 160, 1_001)?,
            160
        );
        assert_eq!(
            hub.set_node_dispatch_weight("n_primary_b", 150, 1_001)?,
            150
        );

        // Auto-selection for both owner and verifier must pick primary peers over n_light.
        let (owner, verifier) = hub
            .select_best_owner_and_verifier("sp_w", "generic task", 1_010)
            .expect("owner+verifier");
        assert_eq!(owner, "n_primary_a");
        assert_eq!(verifier.as_deref(), Some("n_primary_b"));

        // Distinct verifier for n_primary_a must pick n_primary_b even when n_primary_b is Busy!
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_primary_b".to_string(),
                space_id: Some("sp_w".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: None,
            },
            1_012,
        )?;
        assert_eq!(
            hub.select_distinct_verifier("sp_w", "n_primary_a", 1_013)
                .as_deref(),
            Some("n_primary_b")
        );

        // Passive node (weight=0) is skipped by run_autonomous_pulse.
        hub.set_node_dispatch_weight("n_light", 0, 1_015)?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_primary_a".to_string(),
                space_id: Some("sp_w".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: None,
            },
            1_016,
        )?;
        let pulses = hub.run_autonomous_pulse(2_000, 120)?;
        assert!(pulses.is_empty());
        Ok(())
    }

    #[test]
    fn autonomy_paused_blocks_peer_tools_and_goal_sweeps() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_pause", vec!["n_a", "n_b"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_a"), 1_000)?;
        hub.handle_node_register(make_reg("n_b"), 1_000)?;

        // Pause global autonomy (Kill-Switch ON).
        hub.set_autonomy_paused(true, 1_001)?;
        assert!(hub.is_autonomy_paused());

        // 1. Peer speak logs the message but must NOT dispatch a reply turn.
        let (speak_res, speak_dispatches) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_pause"),
            WORLD_TOOL_SPEAK,
            &json!({
                "space_id": "sp_pause",
                "content": "ping n_b while paused",
                "mention_node_id": "n_b",
                "expect_reply": true,
            }),
            1_002,
        )?;
        assert!(speak_dispatches.is_empty());
        assert_eq!(speak_res["autonomy_paused"], json!(true));
        assert!(speak_res["dispatched_to"].is_null());

        // 2. Peer handoff must be suppressed with 0 dispatches.
        let (handoff_res, handoff_dispatches) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_pause"),
            WORLD_TOOL_HANDOFF,
            &json!({
                "space_id": "sp_pause",
                "target_node_id": "n_b",
                "content": "please take over",
            }),
            1_003,
        )?;
        assert!(handoff_dispatches.is_empty());
        assert_eq!(handoff_res["suppressed"], json!(true));
        assert_eq!(handoff_res["autonomy_paused"], json!(true));

        // 3. Convene meeting records the meeting event but dispatches 0 invites.
        let (meet_res, meet_dispatches) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_pause"),
            WORLD_TOOL_CONVENE_MEETING,
            &json!({
                "space_id": "sp_pause",
                "topic": "sync",
                "participant_ids": ["n_b"],
            }),
            1_004,
        )?;
        assert!(meet_dispatches.is_empty());
        assert_eq!(meet_res["autonomy_paused"], json!(true));
        assert_eq!(meet_res["dispatched_count"], json!(0));

        // 4. Goal board sweep dispatches 0 subtasks while paused.
        let goal = hub.create_goal(
            "admin",
            CreateGoalBody {
                goal_id: None,
                space_id: "sp_pause".to_string(),
                objective: "ship release".to_string(),
                acceptance_criteria: Some("all green".to_string()),
                max_retries: Some(2),
            },
            1_005,
        )?;
        let (_st, sweep_paused) = hub.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("sub_1".to_string()),
                owner_node_id: Some("n_a".to_string()),
                verifier_node_id: Some("n_b".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "run build".to_string(),
                max_retries: None,
            },
            1_006,
        )?;
        assert!(sweep_paused.dispatches.is_empty());

        // 5. Resuming autonomy immediately allows both goal sweep and peer speak dispatches.
        hub.set_autonomy_paused(false, 1_010)?;
        let sweep_resumed = hub.sweep_goal_boards(1_011)?;
        assert_eq!(sweep_resumed.dispatches.len(), 1);
        assert_eq!(sweep_resumed.dispatches[0].target_node_id, "n_a");

        let (speak_res_2, speak_dispatches_2) = hub.execute_world_tool(
            "n_a",
            TokenRole::Node,
            Some("sp_pause"),
            WORLD_TOOL_SPEAK,
            &json!({
                "space_id": "sp_pause",
                "content": "ping n_b after resume",
                "mention_node_id": "n_b",
                "expect_reply": true,
            }),
            1_012,
        )?;
        assert_eq!(speak_dispatches_2.len(), 1);
        assert_eq!(speak_res_2["autonomy_paused"], json!(false));
        assert_eq!(speak_res_2["dispatched_to"], json!("n_b"));
        Ok(())
    }

    #[test]
    fn event_driven_pulse_required_caps_admin_override_and_stall_watchdog() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_ops", vec!["n_mac", "n_win"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;

        let mut mac_reg = make_reg("n_mac");
        mac_reg.local_tools = vec!["macos".to_string(), "android_sdk".to_string()];
        hub.handle_node_register(mac_reg, 1_000)?;

        let mut win_reg = make_reg("n_win");
        win_reg.local_tools = vec!["windows".to_string(), "adb".to_string()];
        hub.handle_node_register(win_reg, 1_000)?;

        let goal = hub.create_goal(
            "admin_0",
            CreateGoalBody {
                goal_id: None,
                space_id: "sp_ops".to_string(),
                objective: "Cross-host build and device test".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_005,
        )?;

        // 1. Subtask requiring `macos` MUST auto-assign to `n_mac`, never `n_win`.
        let (st_build, sw1) = hub.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_build".to_string()),
                owner_node_id: None,
                verifier_node_id: Some("n_win".to_string()),
                depends_on: Vec::new(),
                required_caps: vec!["macos".to_string()],
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Build Android APK".to_string(),
                max_retries: Some(2),
            },
            1_010,
        )?;
        assert_eq!(st_build.owner_node_id.as_deref(), Some("n_mac"));
        assert_eq!(sw1.dispatches.len(), 1);
        assert_eq!(sw1.dispatches[0].target_node_id, "n_mac");
        let build_turn = sw1.dispatches[0].payload.turn_id.clone();

        // Downstream task waiting on st_build.
        let (_st_test, sw2) = hub.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_test".to_string()),
                owner_node_id: Some("n_win".to_string()),
                verifier_node_id: Some("n_mac".to_string()),
                depends_on: vec!["st_build".to_string()],
                required_caps: vec!["adb".to_string()],
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Run real-device test".to_string(),
                max_retries: Some(2),
            },
            1_012,
        )?;
        assert!(sw2.dispatches.is_empty());

        // Simulate n_mac entering Busy (op=104) on build_turn.
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_mac".to_string(),
                space_id: Some("sp_ops".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(build_turn.clone()),
            },
            1_015,
        )?;

        // 2. While `n_mac` is actively running `st_build` and `n_win` has ZERO actionable
        //    subtasks, `run_autonomous_pulse` MUST NOT burn tokens waking `n_win`.
        let idle_pulses = hub.run_autonomous_pulse(1_500, 120)?;
        assert!(idle_pulses.is_empty());

        // 3. Built-in 0-Token turn-stall watchdog alerts once when `n_mac` is silent >= 1800s.
        assert!(hub.sweep_stalled_turns(1_800, 2_000)?.is_empty());
        let alerts = hub.sweep_stalled_turns(1_800, 3_000)?;
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].node_id, "n_mac");
        assert_eq!(alerts[0].turn_id, build_turn);
        assert_eq!(alerts[0].subtask_id.as_deref(), Some("st_build"));
        // Deduplicated on subsequent ticks for the same turn.
        assert!(hub.sweep_stalled_turns(1_800, 3_200)?.is_empty());

        // 4. Hard `required_caps` prevents failover from misrouting `st_build` to `n_win`
        //    when `n_mac` fails with non-zero status.
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_mac".to_string(),
                space_id: Some("sp_ops".to_string()),
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Idle,
                reason_code: ReasonCode::Normal,
                turn_id: Some(build_turn.clone()),
            },
            3_209,
        )?;
        let _ = hub.handle_turn_done_with_flows(
            "n_mac",
            TurnDonePayload {
                turn_id: build_turn,
                status_code: 1,
                output: "build failed".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            3_210,
        )?;
        let after_fail = hub
            .get_goal_with_subtasks(&goal.goal_id)?
            .subtasks
            .into_iter()
            .find(|s| s.subtask_id == "st_build")
            .expect("st_build");
        assert_eq!(after_fail.owner_node_id.as_deref(), Some("n_mac"));
        let retry_turn = after_fail.active_turn_id.clone().expect("retry turn");
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_mac".to_string(),
                space_id: Some("sp_ops".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(retry_turn),
            },
            3_211,
        )?;

        // 5. Admin `cancel_active_turns` cleanly cancels a stuck turn and returns node to Idle.
        let (cancelled, _) =
            hub.cancel_active_turns("n_mac", Some("manual abort"), false, 3_220)?;
        assert_eq!(cancelled.len(), 1);
        assert_eq!(
            hub.nodes
                .get_node("n_mac")?
                .expect("n_mac")
                .meta
                .lifecycle_state,
            LifecycleState::Idle
        );

        // 6. Admin `force_status: Done` skips `st_build` and immediately unlocks + dispatches `st_test` to `n_win`!
        let (forced, force_sweep) = hub.patch_subtask(
            "admin_0",
            "st_build",
            PatchSubtaskRequest {
                force_status: Some(SubtaskStatus::Done),
                result_summary: Some("APKs already uploaded".to_string()),
                ..Default::default()
            },
            3_230,
        )?;
        assert_eq!(forced.status, SubtaskStatus::Done);
        assert_eq!(force_sweep.dispatches.len(), 1);
        assert_eq!(force_sweep.dispatches[0].target_node_id, "n_win");
        Ok(())
    }

    #[test]
    fn serial_goal_dispatch_resource_locks_effort_and_daily_cost_guardrail() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_sched", vec!["n_a", "n_b"]);
        sp.gov_policy = GovPolicy::Autonomous;
        sp.token_budget_cap = 1_000_000;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_a"), 1_000)?;
        hub.handle_node_register(make_reg("n_b"), 1_000)?;

        // Configure pricing on n_a ($10/1M in, $20/1M out) and daily USD guardrails ($1 soft, $2 hard).
        hub.set_node_pricing(
            "n_a",
            NodePricing {
                base_in_micros_per_1m: 10_000_000,
                base_cached_in_micros_per_1m: 0,
                base_out_micros_per_1m: 20_000_000,
                windows: Vec::new(),
            },
            1_001,
        )?;
        let (soft, hard) = hub.set_daily_cost_limits(Some(1.0), Some(2.0), 1_002)?;
        assert_eq!((soft, hard), (1.0, 2.0));

        let g1 = hub.create_goal(
            "admin_0",
            CreateGoalBody {
                goal_id: Some("g_1".to_string()),
                space_id: "sp_sched".to_string(),
                objective: "Goal one".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_005,
        )?;
        let g2 = hub.create_goal(
            "admin_0",
            CreateGoalBody {
                goal_id: Some("g_2".to_string()),
                space_id: "sp_sched".to_string(),
                objective: "Goal two".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_006,
        )?;

        // 1. Subtask 1 on n_a holds opaque lock `res:alpha` and overrides reasoning_effort=Low.
        let (st1, sw1) = hub.add_subtask(
            &g1.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_1".to_string()),
                owner_node_id: Some("n_a".to_string()),
                verifier_node_id: Some("n_b".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: vec!["Res:Alpha".to_string()],
                reasoning_effort: Some(ReasoningEffort::Low),
                content: "First work item".to_string(),
                max_retries: Some(2),
            },
            1_010,
        )?;
        assert_eq!(st1.status, SubtaskStatus::Running);
        assert_eq!(st1.resource_locks, vec!["res:alpha".to_string()]);
        assert_eq!(st1.reasoning_effort, Some(ReasoningEffort::Low));
        assert_eq!(sw1.dispatches.len(), 1);
        assert_eq!(
            sw1.dispatches[0]
                .payload
                .runtime_control
                .as_ref()
                .map(|rc| rc.reasoning_effort),
            Some(ReasoningEffort::Low)
        );
        let t1 = sw1.dispatches[0].payload.turn_id.clone();
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_a".to_string(),
                space_id: Some("sp_sched".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(t1.clone()),
            },
            1_011,
        )?;

        // 2. Adding another lock-free Ready subtask for Busy `n_a` dispatches immediately in
        //    parallel (Hub does not impose a 1-turn serial limit; concurrency is node-governed).
        let (st2, sw2) = hub.add_subtask(
            &g1.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_2".to_string()),
                owner_node_id: Some("n_a".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Second work item for n_a".to_string(),
                max_retries: Some(2),
            },
            1_012,
        )?;
        assert_eq!(st2.status, SubtaskStatus::Running);
        assert_eq!(sw2.dispatches.len(), 1);
        assert_eq!(sw2.dispatches[0].target_node_id, "n_a");
        let t2 = sw2.dispatches[0].payload.turn_id.clone();

        // 3. Adding a subtask on FREE `n_b` in a DIFFERENT goal with conflicting lock `res:alpha`
        //    MUST STILL wait cleanly in Ready until `st_1` releases `res:alpha`!
        let (st3, sw3) = hub.add_subtask(
            &g2.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_3".to_string()),
                owner_node_id: Some("n_b".to_string()),
                verifier_node_id: Some("n_a".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: vec!["res:alpha".to_string()],
                reasoning_effort: None,
                content: "Contending work item on n_b".to_string(),
                max_retries: Some(2),
            },
            1_013,
        )?;
        assert_eq!(st3.status, SubtaskStatus::Ready);
        assert!(sw3.dispatches.is_empty());

        // 4. `n_a` completes `st_1` -> moves to InReview (releases `res:alpha`!) and dispatches
        //    verification to FREE `n_b`. Then `t1` ends ($1.20 spend -> soft warning!).
        let (st1_rev, rev_dispatches) =
            hub.complete_subtask("n_a", "st_1", true, "st_1 finished".to_string(), 1_020)?;
        assert_eq!(st1_rev.status, SubtaskStatus::InReview);
        assert_eq!(rev_dispatches.len(), 1);
        assert_eq!(rev_dispatches[0].target_node_id, "n_b");

        let t_rev = rev_dispatches[0].payload.turn_id.clone();
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_b".to_string(),
                space_id: Some("sp_sched".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(t_rev.clone()),
            },
            1_021,
        )?;

        // Finishing `t1` on `n_a` records $1.20 spend and triggers sweep which now unblocks `st_3`
        // on `n_b` (since `res:alpha` was released when `st_1` entered InReview).
        let post_t1_dispatches = hub.handle_turn_done_with_flows(
            "n_a",
            TurnDonePayload {
                turn_id: t1,
                status_code: 0,
                output: "done".to_string(),
                usage: UsageStats {
                    in_tokens: 100_000, // $1.00
                    cached_in_tokens: 0,
                    out_tokens: 10_000, // $0.20 -> $1.20 total
                    latency_ms: 100,
                },
                phases: Vec::new(),
            },
            1_025,
        )?;
        assert_eq!(post_t1_dispatches.len(), 1);
        assert_eq!(post_t1_dispatches[0].target_node_id, "n_b");

        // Soft cost warning fires once for $1.20 >= $1.00 (without pausing autonomy).
        let soft_alert = hub.evaluate_daily_cost_guardrail(1_026).expect("soft warn");
        assert!(!soft_alert.hard_cap_triggered);
        assert!(!hub.is_autonomy_paused());
        assert!(hub.evaluate_daily_cost_guardrail(1_027).is_none());

        // `n_b` approves `st_1` and finishes `t_rev`.
        let _ = hub.verify_subtask("n_b", "st_1", true, "lgtm".to_string(), 1_030)?;
        let _ = hub.handle_turn_done_with_flows(
            "n_b",
            TurnDonePayload {
                turn_id: t_rev,
                status_code: 0,
                output: "verified".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_031,
        )?;

        // 5. Another $1.00 turn on `n_a` pushes daily spend to $2.20 >= $2.00 hard cap -> auto-pauses!
        let _ = hub.handle_turn_done_with_flows(
            "n_a",
            TurnDonePayload {
                turn_id: t2,
                status_code: 0,
                output: "done 2".to_string(),
                usage: UsageStats {
                    in_tokens: 100_000,
                    cached_in_tokens: 0,
                    out_tokens: 0,
                    latency_ms: 100,
                },
                phases: Vec::new(),
            },
            1_035,
        )?;
        let hard_alert = hub.evaluate_daily_cost_guardrail(1_036).expect("hard cap");
        assert!(hard_alert.hard_cap_triggered);
        assert!(hub.is_autonomy_paused());

        // Manual operator resume on the same day is respected (does not immediately re-pause).
        hub.set_autonomy_paused(false, 1_040)?;
        assert!(hub.evaluate_daily_cost_guardrail(1_041).is_none());
        assert!(!hub.is_autonomy_paused());
        Ok(())
    }

    #[test]
    fn disconnect_grace_window_prevents_premature_steal_and_reattaches_on_reconnect()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        hub.create_space(make_space("sp_mac", vec!["n_mac", "n_win"]))?;
        let mac_reg = make_reg("n_mac");
        let win_reg = make_reg("n_win");
        hub.handle_node_register(mac_reg.clone(), 1_000)?;
        hub.handle_node_register(win_reg, 1_000)?;

        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_mac".to_string(),
                objective: "Test disconnect grace protection".to_string(),
                acceptance_criteria: None,
                max_retries: Some(2),
            },
            1_005,
        )?;
        let (st, disp) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_mac_job".to_string()),
                owner_node_id: Some("n_mac".to_string()),
                verifier_node_id: Some("n_win".to_string()),
                depends_on: Vec::new(),
                required_caps: vec!["mac".to_string()],
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Run long Mac build".to_string(),
                max_retries: Some(2),
            },
            1_010,
        )?;
        assert_eq!(disp.dispatches.len(), 1);
        let turn_id = disp.dispatches[0].payload.turn_id.clone();
        assert_eq!(st.status, SubtaskStatus::Running);

        // Task runs for 3 minutes (past old 90s updated_at threshold), then Mac WS drops for 2 min!
        let stop = hub.handle_node_disconnect("n_mac", ReasonCode::GracefulDisconnect, 1_200)?;
        assert!(
            stop.handoff_dispatches.is_empty(),
            "transient disconnect must NOT steal goal_subtask at T=0s"
        );

        // Sweep at 10s offline and 2 minutes (120s) offline -> MUST stay Running on n_mac!
        for check_ts in [1_210, 1_320] {
            let sweep = hub.sweep_goal_boards(check_ts)?;
            assert!(
                sweep.dispatches.is_empty(),
                "must NOT reassign to n_win during disconnect grace window at {check_ts}"
            );
            let cur = hub.get_subtask("st_mac_job")?.expect("subtask");
            assert_eq!(cur.status, SubtaskStatus::Running);
            assert_eq!(cur.owner_node_id.as_deref(), Some("n_mac"));
            assert_eq!(cur.active_turn_id.as_deref(), Some(turn_id.as_str()));
        }

        // Mac reconnects at 2m05s (1325) and reconciles that its local process is STILL running turn_id!
        hub.handle_node_register(mac_reg, 1_325)?;
        let (reconcile_rep, _) = hub.reconcile_node_state(
            "n_mac",
            crate::NodeReconcileRequest {
                in_flight_turn_ids: vec![turn_id.clone()],
                completed_turns: Vec::new(),
            },
            1_326,
        )?;
        assert_eq!(reconcile_rep.reconciled_running, vec![turn_id.clone()]);
        let mac_live = hub.nodes().get_node("n_mac")?.expect("mac node");
        assert_eq!(mac_live.meta.lifecycle_state, LifecycleState::Busy);
        assert!(mac_live.active_turns.iter().any(|t| t.turn_id == turn_id));

        // Sweep after reconnect -> zero duplicate dispatches; subtask stays cleanly Running on n_mac!
        let post_sweep = hub.sweep_goal_boards(1_330)?;
        assert!(post_sweep.dispatches.is_empty());

        // Now simulate Mac staying offline PAST the 10-min grace window (650s offline):
        let _ = hub.handle_node_disconnect("n_mac", ReasonCode::HeartbeatTimeout, 1_400)?;
        let late_sweep = hub.sweep_goal_boards(2_050)?;
        // Because st_mac_job has required_caps=["mac"] and n_win is Windows, it MUST NOT steal to n_win!
        assert!(late_sweep.dispatches.is_empty());
        let after_grace = hub.get_subtask("st_mac_job")?.expect("subtask");
        assert_eq!(after_grace.status, SubtaskStatus::Ready);
        assert_eq!(after_grace.owner_node_id.as_deref(), Some("n_mac"));
        Ok(())
    }

    #[test]
    fn sensory_and_work_turns_auto_capture_inner_thought_without_duplicates() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        assert!(hub.is_sensory_llm_dispatch_enabled());
        let mut sp = make_space("sp_mono", vec!["n_a", "n_b"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_a"), 1_000)?;
        hub.handle_node_register(make_reg("n_b"), 1_000)?;

        // 1. Sensory stimulus turn where n_a replies with plain text (no explicit khora_inner_thought call).
        let (_resp, maybe_disp) = hub.ingest_world_stimulus_with_dispatch(
            &WorldStimulusRequest {
                target_node_id: "n_a".to_string(),
                stimulus_kind: khora_proto::StimulusKind::PeerEnteredRoom,
                source_node_id: Some("n_b".to_string()),
                space_id: Some("sp_mono".to_string()),
                room_id: None,
                facts: json!({ "event": "peer_online", "peer_node_id": "n_b" }),
                cooldown_sec: Some(60),
            },
            true,
            1_010,
        )?;
        let disp = maybe_disp.expect("sensory dispatch");
        hub.handle_turn_done(
            "n_a",
            TurnDonePayload {
                turn_id: disp.payload.turn_id,
                status_code: 0,
                output: "Noticed n_b came online; standing by for collaboration.".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_015,
        )?;

        let records = hub.query_node_records("n_a", Some("sp_mono"), Some(&[407]), None, 20)?;
        let thoughts: Vec<_> = records
            .records
            .iter()
            .filter(|r| {
                r.payload.get("trajectory_kind").and_then(Value::as_str) == Some("inner_thought")
            })
            .collect();
        assert_eq!(thoughts.len(), 1);
        assert_eq!(thoughts[0].payload["mood"], json!("reflex"));
        assert_eq!(thoughts[0].payload["auto_captured"], json!(true));

        // 2. Goal subtask turn where n_b finishes substantive work -> auto work_reflection monologue.
        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_mono".to_string(),
                objective: "Work reflection test".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            1_020,
        )?;
        let (_st, sw) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_refl".to_string()),
                owner_node_id: Some("n_b".to_string()),
                verifier_node_id: Some("n_a".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Implement feature X".to_string(),
                max_retries: Some(1),
            },
            1_025,
        )?;
        hub.handle_turn_done(
            "n_b",
            TurnDonePayload {
                turn_id: sw.dispatches[0].payload.turn_id.clone(),
                status_code: 0,
                output: "# Summary\nImplemented feature X cleanly and verified all unit tests.\n```rust\nfn main() {}\n```".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_030,
        )?;
        let b_records = hub.query_node_records("n_b", Some("sp_mono"), Some(&[407]), None, 20)?;
        let b_thoughts: Vec<_> = b_records
            .records
            .iter()
            .filter(|r| {
                r.payload.get("trajectory_kind").and_then(Value::as_str) == Some("inner_thought")
            })
            .collect();
        // Work turns must NOT auto-copy dry engineering reports into fake inner thoughts;
        // real reflections come organically from `khora_inner_thought`.
        assert_eq!(b_thoughts.len(), 0);
        Ok(())
    }

    #[test]
    fn tool_exec_code_dumps_are_compacted_and_capped_in_persisted_turn_done() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_compact", vec!["n_dev"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_dev"), 1_000)?;

        let disp = hub.submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_compact".to_string(),
                target_node_id: Some("n_dev".to_string()),
                input_type: 1,
                content: "Refactor module".to_string(),
            },
            1_005,
        )?;
        let turn_id = disp.payload.turn_id.clone();

        // Simulate 20 noisy repeated read_file and massive /bin/zsh -lc code dumps (~16 KB).
        for _ in 0..20 {
            hub.handle_turn_chunk(
                "n_dev",
                TurnChunkPayload {
                    turn_id: turn_id.clone(),
                    phase_code: PhaseCode::ToolExec,
                    delta: "read_file".to_string(),
                    usage: None,
                },
            )?;
        }
        let giant_shell = format!(
            "/bin/zsh -lc \"cargo test --workspace && {}\"",
            "x".repeat(16_000)
        );
        hub.handle_turn_chunk(
            "n_dev",
            TurnChunkPayload {
                turn_id: turn_id.clone(),
                phase_code: PhaseCode::ToolExec,
                delta: giant_shell,
                usage: None,
            },
        )?;
        hub.handle_turn_done(
            "n_dev",
            TurnDonePayload {
                turn_id: turn_id.clone(),
                status_code: 0,
                output: "Refactor complete.".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_010,
        )?;

        let records = hub.query_node_records("n_dev", Some("sp_compact"), Some(&[204]), None, 5)?;
        let persisted: TurnDonePayload =
            serde_json::from_value(records.records[0].payload.clone()).expect("TurnDonePayload");
        assert_eq!(persisted.phases.len(), 1);
        assert_eq!(persisted.phases[0].phase_code, PhaseCode::ToolExec);
        assert!(
            persisted.phases[0].content.len() <= 512,
            "ToolExec phase must stay tightly compacted, got {} bytes",
            persisted.phases[0].content.len()
        );
        assert!(!persisted.phases[0].content.contains("/bin/zsh -lc"));
        Ok(())
    }

    #[test]
    fn busy_owner_work_stealing_rebalances_ready_subtask_to_idle_primary_peer()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_par", vec!["n_gemini", "n_mac", "n_light"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_gemini"), 1_000)?;
        hub.handle_node_register(make_reg("n_mac"), 1_000)?;
        hub.handle_node_register(make_reg("n_light"), 1_000)?;
        hub.set_node_dispatch_weight("n_gemini", 160, 1_001)?;
        hub.set_node_dispatch_weight("n_mac", 160, 1_001)?;
        hub.set_node_dispatch_weight("n_light", 30, 1_001)?;

        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_par".to_string(),
                objective: "Parallel work-stealing verification".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            1_005,
        )?;
        // Subtask 1 starts running on n_gemini.
        let (_st1, sw1) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_a".to_string()),
                owner_node_id: Some("n_gemini".to_string()),
                verifier_node_id: Some("n_mac".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Module A implementation".to_string(),
                max_retries: Some(1),
            },
            1_010,
        )?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_gemini".to_string(),
                space_id: Some("sp_par".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(sw1.dispatches[0].payload.turn_id.clone()),
            },
            1_011,
        )?;

        // Subtask 2 assigned to Busy healthy n_gemini dispatches immediately in parallel!
        let (st2_par, sw2_par) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_b_par".to_string()),
                owner_node_id: Some("n_gemini".to_string()),
                verifier_node_id: Some("n_mac".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Module B parallel work".to_string(),
                max_retries: Some(1),
            },
            1_011,
        )?;
        assert_eq!(st2_par.status, SubtaskStatus::Running);
        assert_eq!(sw2_par.dispatches.len(), 1);
        assert_eq!(sw2_par.dispatches[0].target_node_id, "n_gemini");

        // Now simulate n_gemini becoming unavailable (QuotaExhausted / Blocked) while n_mac is Idle.
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_gemini".to_string(),
                space_id: Some("sp_par".to_string()),
                prev_state: LifecycleState::Busy,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: None,
            },
            1_011,
        )?;

        // Subtask 3 assigned to unavailable n_gemini waits within <120s affinity window.
        let (st2, sw2) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_b".to_string()),
                owner_node_id: Some("n_gemini".to_string()),
                verifier_node_id: Some("n_mac".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Module B independent work".to_string(),
                max_retries: Some(1),
            },
            1_012,
        )?;
        assert_eq!(st2.status, SubtaskStatus::Ready);
        assert!(sw2.dispatches.is_empty());

        // Past 120s affinity window while n_gemini is unavailable -> rebalances to Idle primary n_mac
        // and swaps verifier to n_gemini to preserve anti-self-review!
        let steal_sweep = hub.sweep_goal_boards(1_140)?;
        assert!(!steal_sweep.dispatches.is_empty());
        assert!(steal_sweep
            .dispatches
            .iter()
            .all(|d| d.target_node_id == "n_mac"));
        let st2_live = hub.get_subtask("st_b")?.expect("st_b");
        assert_eq!(st2_live.status, SubtaskStatus::Running);
        assert_eq!(st2_live.owner_node_id.as_deref(), Some("n_mac"));
        assert_eq!(st2_live.verifier_node_id.as_deref(), Some("n_gemini"));

        // Mark n_mac unavailable too; a third subtask must NEVER steal onto light weight=30 n_light!
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_mac".to_string(),
                space_id: Some("sp_par".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Blocked,
                reason_code: ReasonCode::QuotaExhausted,
                turn_id: None,
            },
            1_141,
        )?;
        let (_st3, _) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_c".to_string()),
                owner_node_id: Some("n_gemini".to_string()),
                verifier_node_id: Some("n_mac".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Heavy module C".to_string(),
                max_retries: Some(1),
            },
            1_145,
        )?;
        let no_light_steal = hub.sweep_goal_boards(1_300)?;
        assert!(
            no_light_steal.dispatches.is_empty(),
            "primary task must NEVER be work-stolen onto a light/passive teammate"
        );
        Ok(())
    }

    #[test]
    fn fresh_subtask_progress_lease_suppresses_false_orphan_redispatch() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_lease", vec!["n_worker"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_worker"), 1_000)?;

        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_lease".to_string(),
                objective: "Compile and test".to_string(),
                acceptance_criteria: Some("All tests pass".to_string()),
                max_retries: Some(2),
            },
            1_002,
        )?;
        let (st, sw1) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_compile".to_string()),
                owner_node_id: Some("n_worker".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Long build".to_string(),
                max_retries: Some(1),
            },
            1_003,
        )?;
        assert_eq!(st.status, SubtaskStatus::Running);
        assert_eq!(sw1.dispatches.len(), 1);

        // Simulate the turn finishing without calling khora_subtask_complete (or Hub restart
        // clearing active_turns), so n_worker is back Idle with no active_turns while the local
        // process continues reporting live progress via khora_subtask_progress.
        hub.handle_turn_done(
            "n_worker",
            TurnDonePayload {
                turn_id: sw1.dispatches[0].payload.turn_id.clone(),
                status_code: 0,
                output: "local build still running".to_string(),
                usage: khora_proto::UsageStats::default(),
                phases: Vec::new(),
            },
            1_050,
        )?;
        hub.report_subtask_progress(
            "n_worker",
            "st_compile",
            92,
            "Linking final test binary".to_string(),
            1_100,
        )?;

        // Sweep 60s later: progress lease (300s) is fresh -> must NOT falsely re-dispatch!
        let sw_protected = hub.sweep_goal_boards(1_160)?;
        assert!(
            sw_protected.dispatches.is_empty(),
            "fresh progress lease must suppress false orphan re-dispatch"
        );
        let still_running = hub.get_subtask("st_compile")?.expect("st_compile");
        assert_eq!(still_running.status, SubtaskStatus::Running);

        // Past lease expiry (1_100 + 301 = 1_401) with worker online/idle and no active turn -> recovers cleanly!
        hub.handle_node_heartbeat(
            HeartbeatPayload {
                node_id: "n_worker".to_string(),
                lifecycle_state: LifecycleState::Idle,
                quota_ratio: 1.0,
                load_ratio: 0.1,
            },
            1_415,
        )?;
        let sw_recovered = hub.sweep_goal_boards(1_420)?;
        assert_eq!(sw_recovered.dispatches.len(), 1);
        Ok(())
    }

    #[test]
    fn graceful_node_drain_handoff_and_auto_resume_work() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_shift", vec!["n_mac", "n_win"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_mac"), 1_000)?;
        hub.handle_node_register(make_reg("n_win"), 1_000)?;

        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_shift".to_string(),
                objective: "Shift handover verification".to_string(),
                acceptance_criteria: Some("No stalled subtasks when Mac leaves".to_string()),
                max_retries: Some(2),
            },
            1_002,
        )?;
        // Subtask 1 running on n_mac, Subtask 2 queued Ready on n_mac (depends on nothing, waits behind busy n_mac).
        let (st1, sw1) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_active".to_string()),
                owner_node_id: Some("n_mac".to_string()),
                verifier_node_id: Some("n_win".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Active work on Mac".to_string(),
                max_retries: Some(1),
            },
            1_003,
        )?;
        assert_eq!(st1.status, SubtaskStatus::Running);
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_mac".to_string(),
                space_id: Some("sp_shift".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(sw1.dispatches[0].payload.turn_id.clone()),
            },
            1_004,
        )?;
        // Add a queued Ready subtask for n_mac while autonomy is briefly paused so it sits in Ready
        // right before the operator triggers graceful drain.
        hub.set_autonomy_paused(true, 1_004)?;
        let (st2, _) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_queued".to_string()),
                owner_node_id: Some("n_mac".to_string()),
                verifier_node_id: Some("n_win".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Queued work originally for Mac".to_string(),
                max_retries: Some(1),
            },
            1_005,
        )?;
        assert_eq!(st2.status, SubtaskStatus::Pending);
        hub.set_autonomy_paused(false, 1_006)?;

        // Operator triggers graceful drain on n_mac before leaving office.
        let outcome = hub.drain_node(
            "n_mac",
            "admin_0",
            Some("leaving_office".to_string()),
            Some(300),
            1_010,
        )?;
        assert!(outcome.handover_signal_dispatched);
        assert!(!outcome.immediately_drained);
        assert_eq!(outcome.reassigned_subtask_ids, vec!["st_queued".to_string()]);
        assert_eq!(outcome.active_subtask_ids, vec!["st_active".to_string()]);
        assert!(hub.is_node_draining("n_mac"));
        assert!(!hub.nodes.is_schedulable("n_mac")?);

        // Queued st_queued was immediately picked up by idle n_win!
        let st2_after = hub.get_subtask("st_queued")?.expect("st_queued");
        assert_eq!(st2_after.owner_node_id.as_deref(), Some("n_win"));
        assert_eq!(st2_after.status, SubtaskStatus::Running);

        // n_mac saves WIP and calls khora_subtask_handoff for st_active!
        let (st1_handed, _) = hub.handoff_subtask(
            "n_mac",
            "st_active",
            "Pushed WIP branch wip/mac-handover at abc1234; remaining: run cargo test".to_string(),
            Some("n_win".to_string()),
            1_030,
        )?;
        assert_eq!(st1_handed.owner_node_id.as_deref(), Some("n_win"));
        assert!(
            st1_handed
                .last_feedback
                .as_deref()
                .unwrap_or("")
                .contains("[HANDOFF from n_mac]")
        );

        // Drain completion detector waits until both active subtasks and active turns clear.
        hub.handle_turn_done(
            "n_mac",
            TurnDonePayload {
                turn_id: sw1.dispatches[0].payload.turn_id.clone(),
                status_code: 0,
                output: "handed off".to_string(),
                usage: khora_proto::UsageStats::default(),
                phases: Vec::new(),
            },
            1_031,
        )?;
        for inst in &outcome.dispatches {
            if inst.target_node_id == "n_mac" {
                let _ = hub.handle_turn_done(
                    "n_mac",
                    TurnDonePayload {
                        turn_id: inst.payload.turn_id.clone(),
                        status_code: 0,
                        output: "drain signal done".to_string(),
                        usage: khora_proto::UsageStats::default(),
                        phases: Vec::new(),
                    },
                    1_032,
                );
            }
        }
        let newly_done = hub.collect_newly_completed_drains(1_035);
        assert_eq!(newly_done.len(), 1);
        assert_eq!(newly_done[0].node_id, "n_mac");
        assert!(hub.collect_newly_completed_drains(1_036).is_empty());

        // n_mac closes lid (disconnects) at 1_050, then wakes up next morning (offline >= 600s).
        let _ = hub.handle_node_disconnect("n_mac", ReasonCode::HeartbeatTimeout, 1_050)?;
        assert!(hub.is_node_draining("n_mac"));

        // Brief reconnect 20s later stays draining so shutdown blips do not pull new work.
        let _ = hub.handle_node_register(make_reg("n_mac"), 1_070)?;
        assert!(hub.is_node_draining("n_mac"));
        assert!(!hub.nodes.is_schedulable("n_mac")?);

        // Reconnect after >= 600s offline auto-resumes normal scheduling!
        let _ = hub.handle_node_register(make_reg("n_mac"), 1_700)?;
        assert!(!hub.is_node_draining("n_mac"));
        assert!(hub.nodes.is_schedulable("n_mac")?);
        Ok(())
    }

    #[test]
    fn passive_low_weight_node_is_never_auto_assigned_when_primary_nodes_exist() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_dev", vec!["n_gemini", "n_mac", "n_light"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_gemini"), 1_000)?;
        hub.handle_node_register(make_reg("n_mac"), 1_000)?;
        hub.handle_node_register(make_reg("n_light"), 1_000)?;
        hub.set_node_dispatch_weight("n_gemini", 150, 1_001)?;
        hub.set_node_dispatch_weight("n_mac", 160, 1_001)?;
        hub.set_node_dispatch_weight("n_light", 15, 1_001)?;
        hub.set_independent_verify_required(true, 1_001)?;

        // n_mac drains/leaves, n_gemini is Busy on task 1, only n_light (weight=15) is Idle.
        let _ = hub.drain_node("n_mac", "admin_0", Some("offwork".to_string()), Some(600), 1_002)?;
        let goal = hub.create_goal(
            "admin_0",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_dev".to_string(),
                objective: "Dev work".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            1_003,
        )?;
        let (_st1, sw1) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_1".to_string()),
                owner_node_id: Some("n_gemini".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Core Rust fix".to_string(),
                max_retries: Some(1),
            },
            1_004,
        )?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_gemini".to_string(),
                space_id: Some("sp_dev".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(sw1.dispatches[0].payload.turn_id.clone()),
            },
            1_005,
        )?;

        // Adding an unassigned Ready subtask while n_gemini is Busy dispatches in parallel to
        // primary n_gemini — NEVER leaking to passive n_light (weight=15)!
        let (st2, sw2) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_2".to_string()),
                owner_node_id: None,
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Go backend refactor".to_string(),
                max_retries: Some(1),
            },
            1_006,
        )?;
        assert_eq!(st2.status, SubtaskStatus::Running);
        assert_eq!(st2.owner_node_id.as_deref(), Some("n_gemini"));
        assert_eq!(sw2.dispatches.len(), 1);
        assert_eq!(sw2.dispatches[0].target_node_id, "n_gemini");

        // When n_gemini completes st_1, independent verifier must bind to n_mac (waiting in InReview),
        // NEVER to passive n_light!
        let (st1_done, _) = hub.complete_subtask(
            "n_gemini",
            "st_1",
            true,
            "All Rust tests pass".to_string(),
            1_010,
        )?;
        assert_eq!(st1_done.status, SubtaskStatus::InReview);
        assert_eq!(st1_done.verifier_node_id.as_deref(), Some("n_mac"));

        // Even if primary n_gemini also goes Offline, unassigned subtasks must WAIT in Ready
        // and STILL never leak to passive n_light!
        let _ = hub.handle_node_disconnect("n_gemini", ReasonCode::HeartbeatTimeout, 1_011)?;
        let (st3, sw3) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_3".to_string()),
                owner_node_id: None,
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Another core Rust task".to_string(),
                max_retries: Some(1),
            },
            1_012,
        )?;
        assert_eq!(st3.status, SubtaskStatus::Ready);
        assert_eq!(st3.owner_node_id, None);
        assert!(
            sw3.dispatches.is_empty(),
            "passive node n_light (weight=15) must never receive unassigned dev subtasks"
        );
        Ok(())
    }

    #[test]
    fn split_usage_spent_tokens_inflight_and_cancel_settlement()
    -> Result<(), Box<dyn std::error::Error>> {
        let hub = HubEngine::new()?;
        let base_ts: i64 = 1_798_000_000;
        hub.handle_node_register(make_reg("n_split"), base_ts)?;
        hub.handle_node_register(make_reg("n_incl"), base_ts)?;
        hub.set_node_pricing(
            "n_split",
            NodePricing {
                base_in_micros_per_1m: 1_000_000,
                base_cached_in_micros_per_1m: 250_000,
                base_out_micros_per_1m: 4_000_000,
                windows: Vec::new(),
            },
            base_ts,
        )?;
        hub.create_space(make_space("sp_meter", vec!["n_split", "n_incl"]))?;

        // 1. Inclusive-style turn (OpenAI/Codex): in=1000 includes cached=800 -> spent = 1000 + 50 = 1050.
        let d_incl = hub.submit_client_input(
            "admin",
            ClientInputPayload {
                space_id: "sp_meter".to_string(),
                target_node_id: Some("n_incl".to_string()),
                input_type: 0,
                content: "inclusive turn".to_string(),
            },
            base_ts + 1,
        )?;
        hub.handle_turn_done(
            "n_incl",
            TurnDonePayload {
                turn_id: d_incl.payload.turn_id,
                status_code: 0,
                output: "ok".to_string(),
                usage: UsageStats {
                    in_tokens: 1_000,
                    cached_in_tokens: 800,
                    out_tokens: 50,
                    latency_ms: 1_000,
                },
                phases: Vec::new(),
            },
            base_ts + 2,
        )?;
        assert_eq!(hub.node_daily_tokens_spent("n_incl", base_ts + 2), 1_050);

        // 2. Split-style turn (Antigravity/Anthropic/DeepSeek): in=200 (uncached), cached=2000, out=100
        //    -> spent MUST be 200 + 2000 + 100 = 2300 (never drop cached_in_tokens!).
        let d_split = hub.submit_client_input(
            "admin",
            ClientInputPayload {
                space_id: "sp_meter".to_string(),
                target_node_id: Some("n_split".to_string()),
                input_type: 0,
                content: "split turn".to_string(),
            },
            base_ts + 3,
        )?;
        // Optional inflight checkpoint via TurnChunk must be visible before TurnDone!
        hub.handle_turn_chunk(
            "n_split",
            TurnChunkPayload {
                turn_id: d_split.payload.turn_id.clone(),
                phase_code: PhaseCode::Reasoning,
                delta: String::new(),
                usage: Some(UsageStats {
                    in_tokens: 200,
                    cached_in_tokens: 2_000,
                    out_tokens: 100,
                    latency_ms: 5_000,
                }),
            },
        )?;
        assert_eq!(hub.node_daily_tokens_spent("n_split", base_ts + 4), 2_300);
        let usage_mid = hub.world_usage_timeseries("hour", 4, 0, base_ts + 4)?;
        assert_eq!(usage_mid["totals"]["inflight_turns"], 1);
        assert_eq!(usage_mid["totals"]["inflight_spent_tokens"], 2_300);

        // 3. Cancel active turn -> Hub MUST settle inflight usage into event_log + daily_consumption!
        let (cancelled_ids, _) = hub.cancel_active_turns(
            "n_split",
            Some("operator_abort"),
            false,
            base_ts + 10,
        )?;
        assert_eq!(cancelled_ids, vec![d_split.payload.turn_id.clone()]);
        assert_eq!(hub.node_daily_tokens_spent("n_split", base_ts + 11), 2_300);
        let usage_after = hub.world_usage_timeseries("hour", 4, 0, base_ts + 11)?;
        assert_eq!(usage_after["totals"]["inflight_turns"], 0);
        assert_eq!(usage_after["totals"]["spent_tokens"], 1_050 + 2_300);

        // Late duplicate TurnDone after cancel settlement must NOT double-count!
        hub.handle_turn_done(
            "n_split",
            TurnDonePayload {
                turn_id: d_split.payload.turn_id,
                status_code: 130,
                output: "late".to_string(),
                usage: UsageStats {
                    in_tokens: 200,
                    cached_in_tokens: 2_000,
                    out_tokens: 100,
                    latency_ms: 10_000,
                },
                phases: Vec::new(),
            },
            base_ts + 12,
        )?;
        assert_eq!(hub.node_daily_tokens_spent("n_split", base_ts + 12), 2_300);
        Ok(())
    }

    #[test]
    fn sweep_goal_boards_never_leaks_unowned_subtask_to_passive_node_when_primary_exists()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let base_ts = 1_798_050_000;
        let mut sp = make_space("sp_dev_failover", vec!["n_primary", "n_passive"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_primary"), base_ts)?;
        hub.handle_node_register(make_reg("n_passive"), base_ts)?;
        hub.set_node_dispatch_weight("n_passive", 15, base_ts)?;
        hub.set_node_dispatch_weight("n_primary", 100, base_ts)?;
        // Make `n_passive` dramatically cheaper than `n_primary` to verify cost-based generic
        // routing can NEVER hijack an unowned failover subtask onto `n_passive`!
        let _ = hub.set_node_pricing(
            "n_passive",
            NodePricing {
                base_in_micros_per_1m: 100_000,
                base_cached_in_micros_per_1m: 10_000,
                base_out_micros_per_1m: 200_000,
                windows: vec![khora_proto::PricingWindow {
                    start_min_utc: 0,
                    end_min_utc: 1440,
                    cost_bps: 2_500,
                }],
            },
            base_ts,
        );
        let _ = hub.set_node_pricing(
            "n_primary",
            NodePricing {
                base_in_micros_per_1m: 10_000_000,
                base_cached_in_micros_per_1m: 1_000_000,
                base_out_micros_per_1m: 30_000_000,
                ..NodePricing::default()
            },
            base_ts,
        );

        // Occupy `n_primary` with a running turn so only `n_passive` is Idle.
        let busy_dispatch = hub.submit_client_input(
            "u_boss",
            ClientInputPayload {
                space_id: "sp_dev_failover".to_string(),
                target_node_id: Some("n_primary".to_string()),
                input_type: 0,
                content: "compile workspace".to_string(),
            },
            base_ts + 1,
        )?;

        let goal = hub.create_goal(
            "u_boss",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_dev_failover".to_string(),
                objective: "Fix core build bugs".to_string(),
                acceptance_criteria: Some("cargo test green".to_string()),
                max_retries: Some(2),
            },
            base_ts + 2,
        )?;
        let (_st, sw_busy) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_compile".to_string()),
                owner_node_id: None,
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Run cargo test and fix compile issues".to_string(),
                max_retries: Some(2),
            },
            base_ts + 3,
        )?;
        // Even while `n_primary` is Busy, the subtask routes to `n_primary` in parallel,
        // NEVER leaking to `n_passive`!
        assert_eq!(sw_busy.dispatches.len(), 1);
        assert_eq!(sw_busy.dispatches[0].target_node_id, "n_primary");
        let st_after = hub
            .lock_memory()?
            .get_subtask("st_compile")?
            .ok_or(ErrCode::InvalidPayload)?;
        assert_eq!(st_after.owner_node_id.as_deref(), Some("n_primary"));

        // And when `n_primary` goes Offline while `n_passive` is Idle, a new unowned subtask
        // stays Ready and STILL never leaks to `n_passive`!
        let _ = hub.handle_node_disconnect("n_primary", ReasonCode::HeartbeatTimeout, base_ts + 4)?;
        let (st_wait, sw_offline) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_compile_2".to_string()),
                owner_node_id: None,
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Verify release checksums".to_string(),
                max_retries: Some(2),
            },
            base_ts + 5,
        )?;
        assert_eq!(st_wait.status, SubtaskStatus::Ready);
        assert!(
            sw_offline.dispatches.is_empty(),
            "passive node must never receive heavy subtask while primary worker is offline"
        );
        let _ = busy_dispatch;
        assert_eq!(st_after.status, SubtaskStatus::Running);
        Ok(())
    }

    #[test]
    fn reconcile_authoritative_snapshot_prunes_zombie_active_turns_and_restores_idle()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let base_ts = 1_798_060_000;
        hub.create_space(make_space("sp_z", vec!["n_zombie"]))?;
        hub.handle_node_register(make_reg("n_zombie"), base_ts)?;

        let dispatch = hub.submit_client_input(
            "u_boss",
            ClientInputPayload {
                space_id: "sp_z".to_string(),
                target_node_id: Some("n_zombie".to_string()),
                input_type: 0,
                content: "hello".to_string(),
            },
            base_ts + 1,
        )?;
        hub.handle_node_state_change(
            StateChangePayload {
                node_id: "n_zombie".to_string(),
                space_id: Some("sp_z".to_string()),
                prev_state: LifecycleState::Idle,
                next_state: LifecycleState::Busy,
                reason_code: ReasonCode::EventWake,
                turn_id: Some(dispatch.payload.turn_id.clone()),
            },
            base_ts + 2,
        )?;
        // Also remove from reliability persisted map to test direct NodeRegistry zombie pruning.
        let _ = hub.reliability.remove_in_flight(&dispatch.payload.turn_id);

        let (report, _) = hub.reconcile_node_state(
            "n_zombie",
            NodeReconcileRequest {
                in_flight_turn_ids: Vec::new(),
                completed_turns: Vec::new(),
            },
            base_ts + 5,
        )?;
        assert!(
            report
                .reconciled_missing_requeueable
                .contains(&dispatch.payload.turn_id)
        );
        let rec = hub
            .nodes
            .get_node("n_zombie")?
            .ok_or(ErrCode::NodeNotFound)?;
        assert!(rec.active_turns.is_empty());
        assert_eq!(rec.meta.lifecycle_state, LifecycleState::Idle);
        Ok(())
    }

    #[test]
    fn explicit_owner_dispatches_when_no_node_matches_freeform_required_caps() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        let base_ts = 1_798_070_000;
        let mut sp = make_space("sp_caps_fb", vec!["n_win", "n_mac"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_win"), base_ts)?;
        hub.handle_node_register(make_reg("n_mac"), base_ts)?;

        let goal = hub.create_goal(
            "u_boss",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_caps_fb".to_string(),
                objective: "Closure report".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            base_ts + 1,
        )?;
        // Subtask carries invented descriptive tags that no node advertises, plus explicit owner.
        // Engine MUST preserve explicit owner and dispatch instead of silently deadlocking in Ready!
        let (st, sw) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_closure".to_string()),
                owner_node_id: Some("n_win".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: vec![
                    "github_full_org_read".to_string(),
                    "human_report_notify".to_string(),
                ],
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Generate closure report".to_string(),
                max_retries: Some(1),
            },
            base_ts + 2,
        )?;
        assert_eq!(st.status, SubtaskStatus::Running);
        assert_eq!(st.owner_node_id.as_deref(), Some("n_win"));
        assert_eq!(sw.dispatches.len(), 1);
        assert_eq!(sw.dispatches[0].target_node_id, "n_win");
        Ok(())
    }

    #[test]
    fn repetitive_world_pulse_output_triggers_exponential_backoff() {
        assert!(pulse_outputs_are_repetitive(
            "Checked artifact store: 27 open issues remain, waiting for private repo records before sign-off.",
            "Checked artifact store: 27 open issues remain, waiting for private repo records before signing off."
        ));
        assert!(!pulse_outputs_are_repetitive(
            "Checked artifact store: 27 open issues remain, waiting for private repo records.",
            "Completed full release v0.2.0 and uploaded SHA256SUMS checksums to GitHub."
        ));
    }

    #[test]
    fn subtask_yield_releases_slot_unblocks_locks_and_resumes_with_checkpoint() -> Result<(), ErrCode>
    {
        let hub = HubEngine::new()?;
        let base_ts = 1_798_150_000;
        let mut sp = make_space("sp_yield", vec!["n_win", "n_mac"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_win"), base_ts)?;
        hub.handle_node_register(make_reg("n_mac"), base_ts)?;

        let goal = hub.create_goal(
            "u_boss",
            khora_proto::CreateGoalBody {
                goal_id: None,
                space_id: "sp_yield".to_string(),
                objective: "Parallel core + client release".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            base_ts + 1,
        )?;

        // 1. Subtask A on n_win holds `repo:core` and dispatches immediately.
        let (st_core, sw1) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_core_release".to_string()),
                owner_node_id: Some("n_win".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: vec!["repo:core".to_string()],
                reasoning_effort: None,
                content: "Publish core prerelease and verify 5-platform CI".to_string(),
                max_retries: Some(1),
            },
            base_ts + 2,
        )?;
        assert_eq!(st_core.status, SubtaskStatus::Running);
        assert_eq!(sw1.dispatches.len(), 1);
        let core_turn_id = sw1.dispatches[0].payload.turn_id.clone();

        // 2. Subtask B on n_win (`st_client_push`) has an independent lock (`repo:client`) so it
        //    dispatches immediately in parallel; Subtask C on n_mac (`st_core_audit`) contends on
        //    `repo:core` lock and waits cleanly in Ready!
        let (st_client, sw2) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_client_push".to_string()),
                owner_node_id: Some("n_win".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: vec!["repo:client".to_string()],
                reasoning_effort: None,
                content: "Push client prerelease in parallel".to_string(),
                max_retries: Some(1),
            },
            base_ts + 3,
        )?;
        assert_eq!(st_client.status, SubtaskStatus::Running);
        assert_eq!(sw2.dispatches.len(), 1);
        let client_turn_id = sw2.dispatches[0].payload.turn_id.clone();

        let (st_audit, sw3) = hub.add_subtask(
            &goal.goal_id,
            khora_proto::CreateSubtaskBody {
                subtask_id: Some("st_core_audit".to_string()),
                owner_node_id: Some("n_mac".to_string()),
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: vec!["repo:core".to_string()],
                reasoning_effort: None,
                content: "Audit core release notes".to_string(),
                max_retries: Some(1),
            },
            base_ts + 4,
        )?;
        assert_eq!(st_audit.status, SubtaskStatus::Ready);
        assert!(sw3.dispatches.is_empty());

        // 3. n_win yields st_core_release while waiting on 5-platform CI (`hold_locks=false`):
        //    - st_core_release enters Waiting (6) with checkpoint and wake_at = t + 300
        //    - repo:core lock is released, immediately unblocking st_core_audit on n_mac!
        let yield_ts = base_ts + 20;
        let (yielded, sw_yield) = hub.yield_subtask(
            "n_win",
            "st_core_release",
            "waiting for core 5-platform CI".to_string(),
            Some(300),
            Some("pushed dc14cd92f; verify 5 artifacts then report".to_string()),
            false,
            yield_ts,
        )?;
        assert_eq!(yielded.status, SubtaskStatus::Waiting);
        assert_eq!(yielded.wait_until_ts, Some(yield_ts + 300));
        assert_eq!(
            yielded.checkpoint.as_deref(),
            Some("pushed dc14cd92f; verify 5 artifacts then report")
        );
        assert_eq!(sw_yield.dispatches.len(), 1);
        assert_eq!(sw_yield.dispatches[0].target_node_id, "n_mac");

        // 4. n_win completes its yield turn cleanly -> st_core_release remains parked in Waiting
        //    (never treated as an orphan)!
        let _ = hub.handle_turn_done_with_flows(
            "n_win",
            TurnDonePayload {
                turn_id: core_turn_id,
                status_code: 0,
                output: "Parked core CI check; releasing lock.".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            yield_ts + 2,
        )?;
        let still_waiting = hub
            .get_subtask("st_core_release")?
            .ok_or(ErrCode::InternalError)?;
        assert_eq!(still_waiting.status, SubtaskStatus::Waiting);

        // 5. n_win finishes st_client_push (complete + turn done).
        //    Disable independent verify for this unit test so st_client_push / st_core_audit go
        //    straight to Done without needing a separate verification turn.
        hub.set_independent_verify_required(false, yield_ts + 50)?;
        hub.complete_subtask(
            "n_win",
            "st_client_push",
            true,
            "client pushed".to_string(),
            yield_ts + 60,
        )?;
        hub.handle_turn_done(
            "n_win",
            TurnDonePayload {
                turn_id: client_turn_id,
                status_code: 0,
                output: "client done".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            yield_ts + 61,
        )?;

        // 6. Before wake_at (yield_ts + 200 < yield_ts + 300): stays Waiting, 0 dispatches.
        let sw_before = hub.sweep_goal_boards(yield_ts + 200)?;
        assert!(sw_before.dispatches.is_empty());

        // 7. At wake_at (yield_ts + 300): automatically wakes st_core_release with resume_checkpoint!
        //    First finish st_core_audit on n_mac so repo:core lock is free again.
        let audit_turn_id = sw_yield.dispatches[0].payload.turn_id.clone();
        hub.complete_subtask(
            "n_mac",
            "st_core_audit",
            true,
            "audit done".to_string(),
            yield_ts + 250,
        )?;
        hub.handle_turn_done(
            "n_mac",
            TurnDonePayload {
                turn_id: audit_turn_id,
                status_code: 0,
                output: "audit ok".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            yield_ts + 251,
        )?;

        let sw_wake = hub.sweep_goal_boards(yield_ts + 300)?;
        assert_eq!(sw_wake.dispatches.len(), 1);
        assert_eq!(sw_wake.dispatches[0].target_node_id, "n_win");
        let wake_json: Value = serde_json::from_str(&sw_wake.dispatches[0].payload.input.content)
            .map_err(|_| ErrCode::InternalError)?;
        assert_eq!(wake_json["subtask_id"], json!("st_core_release"));
        assert_eq!(wake_json["yield_tool"], json!(WORLD_TOOL_SUBTASK_YIELD));
        assert_eq!(
            wake_json["resume_checkpoint"],
            json!("pushed dc14cd92f; verify 5 artifacts then report")
        );
        assert_eq!(
            wake_json["previous_wait_reason"],
            json!("waiting for core 5-platform CI")
        );

        // 8. Test hold_locks=true + early explicit resume_subtask before timer expires.
        let resumed_turn_id = sw_wake.dispatches[0].payload.turn_id.clone();
        let (re_yielded, _) = hub.yield_subtask(
            "n_win",
            "st_core_release",
            "local background cargo build".to_string(),
            Some(600),
            Some("cargo pid running".to_string()),
            true,
            yield_ts + 310,
        )?;
        assert_eq!(re_yielded.status, SubtaskStatus::Waiting);
        assert!(re_yielded.wait_hold_locks);
        hub.handle_turn_done(
            "n_win",
            TurnDonePayload {
                turn_id: resumed_turn_id,
                status_code: 0,
                output: "yielded with lock".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            yield_ts + 311,
        )?;

        let (resumed, sw_early) = hub.resume_subtask(
            "admin",
            "st_core_release",
            Some("CI webhook green".to_string()),
            yield_ts + 320,
        )?;
        assert_eq!(resumed.status, SubtaskStatus::Running);
        assert_eq!(resumed.wait_until_ts, None);
        assert!(!resumed.wait_hold_locks);
        assert_eq!(sw_early.dispatches.len(), 1);
        assert_eq!(sw_early.dispatches[0].target_node_id, "n_win");
        Ok(())
    }

    #[test]
    fn sleep_consolidation_waits_for_sleeping_or_idle_hourly_batch() -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let base_ts = 1_798_160_000;
        let mut sp = make_space("sp_mem_guard", vec!["n_codex"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.create_space(make_space("sp_global", vec!["n_codex"]))?;
        hub.nodes().upsert_profile(make_profile(
            "n_codex",
            FeatureFlags::AUTO_SLEEP | FeatureFlags::SLEEP_CONSOLIDATION,
            900,
            vec![1001],
        ))?;
        hub.handle_node_register(make_reg("n_codex"), base_ts)?;
        hub.set_memory_policy(
            MemoryConsolidationPolicy {
                strategy: ConsolidationStrategy::SelfAgent,
                ..MemoryConsolidationPolicy::default()
            },
            base_ts + 1,
        )?;

        // Record 2 completed work turns while node is Idle.
        for i in 0..2 {
            let disp = hub.submit_client_input(
                "u_boss",
                ClientInputPayload {
                    space_id: "sp_mem_guard".to_string(),
                    target_node_id: Some("n_codex".to_string()),
                    input_type: 0,
                    content: format!("Work item {i}: verify TCP listener recovery contract."),
                },
                base_ts + 10 + i * 20,
            )?;
            hub.handle_turn_done(
                "n_codex",
                TurnDonePayload {
                    turn_id: disp.payload.turn_id,
                    status_code: 0,
                    output: format!("Verified TCP listener recovery item {i} cleanly."),
                    usage: UsageStats::default(),
                    phases: Vec::new(),
                },
                base_ts + 15 + i * 20,
            )?;
        }

        // 1. Immediately after finishing work while still Idle: MUST NOT fire t_mem_*!
        let idle_dispatches = hub.sweep_pending_memory_consolidations(base_ts + 60)?;
        assert!(
            idle_dispatches.is_empty(),
            "Idle node with < 6 events must not trigger immediate memory consolidation"
        );

        // 2. Once node transitions to Sleeping (idle_sleep_sec elapsed): triggers 1 clean batch!
        let _ = hub.sweep_idle_sleep(base_ts + 2_000)?;
        let sleep_dispatches = hub.sweep_pending_memory_consolidations(base_ts + 2_005)?;
        assert_eq!(sleep_dispatches.len(), 1);
        assert!(sleep_dispatches[0].payload.turn_id.starts_with("t_mem_"));
        assert_eq!(sleep_dispatches[0].target_node_id, "n_codex");

        // Complete the curation turn -> advances cursor so no follow-up trigger occurs.
        hub.handle_turn_done(
            "n_codex",
            TurnDonePayload {
                turn_id: sleep_dispatches[0].payload.turn_id.clone(),
                status_code: 0,
                output: "{\"cards\":[]}".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            base_ts + 2_015,
        )?;
        let after_dispatches = hub.sweep_pending_memory_consolidations(base_ts + 3_000)?;
        assert!(after_dispatches.is_empty());

        // 3. Accumulate 6 substantive events while staying Idle:
        //    - Before 1 hour cooldown (base_ts + 3_500): blocked.
        //    - After 1 hour cooldown (base_ts + 6_000): triggers Idle fallback batch!
        for i in 0..6 {
            let disp = hub.submit_client_input(
                "u_boss",
                ClientInputPayload {
                    space_id: "sp_mem_guard".to_string(),
                    target_node_id: Some("n_codex".to_string()),
                    input_type: 0,
                    content: format!("Long session task {i}: audit wireguard peer recovery."),
                },
                base_ts + 3_100 + i * 10,
            )?;
            hub.handle_turn_done(
                "n_codex",
                TurnDonePayload {
                    turn_id: disp.payload.turn_id,
                    status_code: 0,
                    output: format!("Audited wireguard peer recovery task {i} completely."),
                    usage: UsageStats::default(),
                    phases: Vec::new(),
                },
                base_ts + 3_105 + i * 10,
            )?;
        }
        assert!(
            hub.sweep_pending_memory_consolidations(base_ts + 3_500)?
                .is_empty(),
            "Idle node within 1h cooldown must wait before fallback batch consolidation"
        );
        let fallback_dispatches = hub.sweep_pending_memory_consolidations(base_ts + 5_700)?;
        assert_eq!(fallback_dispatches.len(), 1);
        assert!(fallback_dispatches[0].payload.turn_id.starts_with("t_mem_"));
        Ok(())
    }

    #[test]
    fn concurrent_in_review_verifications_dispatch_in_parallel_without_duplicates()
    -> Result<(), ErrCode> {
        let hub = Arc::new(HubEngine::new()?);
        let mut sp = make_space("sp_rev_par", vec!["n_gemini", "n_codex"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_gemini"), 1_000)?;
        hub.handle_node_register(make_reg("n_codex"), 1_000)?;

        let goal = hub.create_goal(
            "u_boss",
            CreateGoalBody {
                goal_id: Some("g_rev_par".to_string()),
                space_id: "sp_rev_par".to_string(),
                objective: "Verify parallel InReview dispatches without duplicate sweep".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            1_005,
        )?;
        let (_, _) = hub.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_zb88".to_string()),
                owner_node_id: Some("n_codex".to_string()),
                verifier_node_id: Some("n_gemini".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Implement zboard#88".to_string(),
                max_retries: Some(1),
            },
            1_010,
        )?;
        let (_, _) = hub.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_core151".to_string()),
                owner_node_id: Some("n_codex".to_string()),
                verifier_node_id: Some("n_gemini".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Implement core#151".to_string(),
                max_retries: Some(1),
            },
            1_011,
        )?;

        // Codex finishes both subtasks back-to-back -> Gemini must receive BOTH review turns
        // immediately in parallel without waiting for the first review turn to finish!
        let (st1, d1) = hub.complete_subtask("n_codex", "st_zb88", true, "zb88 ready".to_string(), 1_020)?;
        assert_eq!(st1.status, SubtaskStatus::InReview);
        assert_eq!(d1.len(), 1);
        assert_eq!(d1[0].target_node_id, "n_gemini");

        let (st2, d2) =
            hub.complete_subtask("n_codex", "st_core151", true, "core151 ready".to_string(), 1_021)?;
        assert_eq!(st2.status, SubtaskStatus::InReview);
        assert_eq!(d2.len(), 1);
        assert_eq!(d2[0].target_node_id, "n_gemini");
        assert_ne!(st1.active_turn_id, st2.active_turn_id);

        // Concurrent goal sweeps on an already-dispatched board must produce 0 duplicate turns.
        let mut handles = Vec::new();
        for _ in 0..4 {
            let h = Arc::clone(&hub);
            handles.push(std::thread::spawn(move || {
                h.sweep_goal_boards(1_022).map(|o| o.dispatches.len())
            }));
        }
        let mut total_extra = 0usize;
        for handle in handles {
            if let Ok(Ok(n)) = handle.join() {
                total_extra = total_extra.saturating_add(n);
            }
        }
        assert_eq!(total_extra, 0);
        Ok(())
    }

    #[test]
    fn peer_review_rejection_pauses_in_needs_decision_with_brief_and_human_directive()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp = make_space("sp_rev", vec!["n_owner", "n_reviewer"]);
        sp.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp)?;
        hub.handle_node_register(make_reg("n_owner"), 1_000)?;
        hub.handle_node_register(make_reg("n_reviewer"), 1_001)?;
        let goal = hub.create_goal(
            "admin_0",
            CreateGoalBody {
                goal_id: Some("g_rev".to_string()),
                space_id: "sp_rev".to_string(),
                objective: "Ship storage optimization safely".to_string(),
                acceptance_criteria: Some("All tests pass".to_string()),
                max_retries: Some(1),
            },
            1_005,
        )?;
        let _ = hub.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_rev_1".to_string()),
                owner_node_id: Some("n_owner".to_string()),
                verifier_node_id: Some("n_reviewer".to_string()),
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Reduce SQLite write amplification".to_string(),
                max_retries: Some(1),
            },
            1_010,
        )?;

        // Simulate 4 rounds of peer-review rejections (exceeding execution max_retries=1!):
        // Rounds 1..3 must return Ready without ever bumping execution `retries` or failing.
        for round in 1..=4u8 {
            let ts = 1_020 + i64::from(round) * 10;
            let (in_rev, _) = hub.complete_subtask(
                "n_owner",
                "st_rev_1",
                true,
                format!("Round {round} patch submitted"),
                ts,
            )?;
            assert_eq!(in_rev.status, SubtaskStatus::InReview);
            let (after_rej, _) = hub.verify_subtask(
                "n_reviewer",
                "st_rev_1",
                false,
                format!("Round {round} objection: fix case {round}"),
                ts + 2,
            )?;
            assert_eq!(after_rej.retries, 0);
            assert_eq!(after_rej.review_rounds, round);
            if round < 4 {
                assert_ne!(after_rej.status, SubtaskStatus::Failed);
                assert_ne!(after_rej.status, SubtaskStatus::NeedsDecision);
            } else {
                // Round 4 hits max_review_rounds -> NeedsDecision (NOT Failed!), Goal is Blocked (NOT Failed!).
                assert_eq!(after_rej.status, SubtaskStatus::NeedsDecision);
                assert_eq!(after_rej.review_history.len(), 4);
                let brief = after_rej.decision_brief.as_deref().unwrap_or("");
                assert!(brief.contains("NOT marked Failed"));
                assert!(brief.contains("Round 4 objection"));
                let bundle = hub.get_goal_with_subtasks("g_rev")?;
                assert_eq!(bundle.goal.status, GoalStatus::Blocked);
            }
        }

        // Human continues with +2 rounds and a 1-line tie-breaker directive.
        let (resumed, dispatches) = hub.continue_subtask_decision(
            "st_rev_1",
            2,
            Some("Skip cosmetic naming and pass once core unit tests are green".to_string()),
            1_100,
        )?;
        assert_eq!(resumed.max_review_rounds, 6);
        assert_eq!(
            resumed.human_directive.as_deref(),
            Some("Skip cosmetic naming and pass once core unit tests are green")
        );
        assert!(!dispatches.is_empty());
        assert!(dispatches[0].payload.input.content.contains("human_decision_directive"));
        let bundle_after = hub.get_goal_with_subtasks("g_rev")?;
        assert_eq!(bundle_after.goal.status, GoalStatus::Active);

        // Owner submits Round 5 -> verifier dispatch must also carry `human_decision_directive`.
        let (in_rev_5, rev_dispatches) = hub.complete_subtask(
            "n_owner",
            "st_rev_1",
            true,
            "Round 5 patch following human directive".to_string(),
            1_110,
        )?;
        assert_eq!(in_rev_5.status, SubtaskStatus::InReview);
        assert!(!rev_dispatches.is_empty());
        assert!(rev_dispatches[0].payload.input.content.contains("human_decision_directive"));

        // Human can explicitly accept the current delivery to unblock and complete the goal.
        let (done_st, _) = hub.accept_subtask_override("st_rev_1", Some("LGTM".to_string()), 1_120)?;
        assert_eq!(done_st.status, SubtaskStatus::Done);
        let final_bundle = hub.get_goal_with_subtasks("g_rev")?;
        assert_eq!(final_bundle.goal.status, GoalStatus::Completed);
        Ok(())
    }

    #[test]
    fn skill_space_visibility_and_active_search_telemetry_work_with_passive_recall_off()
    -> Result<(), ErrCode> {
        let hub = HubEngine::new()?;
        let mut sp_team = make_space("sp_team", vec!["n_author", "n_member"]);
        sp_team.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp_team)?;
        let mut sp_other = make_space("sp_other", vec!["n_outsider"]);
        sp_other.gov_policy = GovPolicy::Autonomous;
        hub.create_space(sp_other)?;
        hub.handle_node_register(make_reg("n_author"), 1_000)?;
        hub.handle_node_register(make_reg("n_member"), 1_001)?;
        hub.handle_node_register(make_reg("n_outsider"), 1_002)?;

        // Disable passive recall completely to prove active on-demand skill_search still tracks outcomes.
        let mut policy = hub.get_memory_policy();
        policy.passive_recall_max_cards = 0;
        policy.passive_recall_max_tokens = 0;
        let _ = hub.set_memory_policy(policy, 1_005)?;

        // Publish a space-scoped skill in sp_team.
        let (pub_res, _) = hub.execute_world_tool(
            "n_author",
            TokenRole::Node,
            Some("sp_team"),
            WORLD_TOOL_SKILL_PUBLISH,
            &json!({
                "skill_id": "sk_team_ops",
                "title": "Team Release Checklist",
                "trigger_when": "running release verification in sp_team",
                "steps": ["Run tests", "Verify checksums"],
                "scope": "space",
                "space_id": "sp_team",
                "tags": ["release", "ops"]
            }),
            1_010,
        )?;
        assert_eq!(pub_res["ok"], true);

        // 1. Space member sees sk_team_ops in BOTH khora_world_observe and khora_skill_search.
        let (obs_member, _) = hub.execute_world_tool(
            "n_member",
            TokenRole::Node,
            Some("sp_team"),
            WORLD_TOOL_WORLD_OBSERVE,
            &json!({}),
            1_015,
        )?;
        assert!(
            obs_member["available_skills"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|s| s["skill_id"] == "sk_team_ops")),
            "space member must see space-scoped skill in world_observe"
        );
        let (srch_member, _) = hub.execute_world_tool(
            "n_member",
            TokenRole::Node,
            Some("sp_team"),
            WORLD_TOOL_SKILL_SEARCH,
            &json!({ "query": "release" }),
            1_016,
        )?;
        assert_eq!(srch_member["count"], 1);

        // 2. Outsider NOT in sp_team cannot see sk_team_ops in either observe or search.
        let (obs_out, _) = hub.execute_world_tool(
            "n_outsider",
            TokenRole::Node,
            Some("sp_other"),
            WORLD_TOOL_WORLD_OBSERVE,
            &json!({}),
            1_017,
        )?;
        assert!(
            !obs_out["available_skills"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|s| s["skill_id"] == "sk_team_ops")),
            "outsider must NOT see space-scoped skill in world_observe"
        );
        let (srch_out, _) = hub.execute_world_tool(
            "n_outsider",
            TokenRole::Node,
            Some("sp_other"),
            WORLD_TOOL_SKILL_SEARCH,
            &json!({ "query": "release" }),
            1_018,
        )?;
        assert_eq!(srch_out["count"], 0);

        // 3. During an active turn on n_member (with passive recall disabled), unfiltered browse
        //    does NOT attribute telemetry, whereas targeted query search DOES update recalled_count/win_rate.
        let dispatch = hub.submit_client_input(
            "admin_0",
            ClientInputPayload {
                space_id: "sp_team".to_string(),
                target_node_id: Some("n_member".to_string()),
                input_type: 0,
                content: "Please run the release verification checklist".to_string(),
            },
            1_020,
        )?;
        assert!(dispatch.payload.recalled_cards.is_empty());

        // Unfiltered browse does not attribute.
        let _ = hub.execute_world_tool(
            "n_member",
            TokenRole::Node,
            Some("sp_team"),
            WORLD_TOOL_SKILL_SEARCH,
            &json!({}),
            1_022,
        )?;
        // Targeted query search attributes to the active turn.
        let _ = hub.execute_world_tool(
            "n_member",
            TokenRole::Node,
            Some("sp_team"),
            WORLD_TOOL_SKILL_SEARCH,
            &json!({ "query": "release" }),
            1_023,
        )?;
        // Duplicate targeted search in the same turn must not double-count.
        let _ = hub.execute_world_tool(
            "n_member",
            TokenRole::Node,
            Some("sp_team"),
            WORLD_TOOL_SKILL_SEARCH,
            &json!({ "tag": "ops" }),
            1_024,
        )?;

        let _ = hub.handle_turn_done(
            "n_member",
            TurnDonePayload {
                turn_id: dispatch.payload.turn_id,
                status_code: 0,
                output: "Release checklist verified".to_string(),
                usage: UsageStats::default(),
                phases: Vec::new(),
            },
            1_030,
        )?;

        let doc = hub.get_ext_doc(WORLD_SKILLS_EXT_NS, "sk_team_ops")?;
        assert_eq!(doc.data["recalled_count"], 1);
        assert_eq!(doc.data["success_count"], 1);
        assert_eq!(doc.data["win_rate"], 1.0);
        Ok(())
    }
}
