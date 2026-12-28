use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::codes::{
    ApprovalDecision, ApprovalTimeoutAction, ErrCode, FeatureFlags, GoalStatus, GovPolicy,
    HistoryRole, LifecycleState, MemScope, MemTier, MetricOp, NodeKind, OffboardMemPolicy, OpCode,
    OrgRelCode, PROTOCOL_VERSION, PhaseCode, ProposalStatus, ReasonCode, ReasoningEffort,
    SecurityTier, SpaceMemberAction, SpaceType, StimulusKind, StreamEventKind, SubtaskStatus,
    SyncMode, SyncResolution, TokenRole,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeContract {
    pub cap_codes: Vec<u32>,
    pub effective_ctx_tokens: u32,
    pub protocol_caps: u64,
    pub allowed_tools: Vec<String>,
    pub approval_required_tools: Vec<String>,
    pub idle_sleep_sec: u32,
    pub token_budget_daily: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EmpiricalStats {
    pub tasks_total: u64,
    pub tasks_ok: u64,
    pub schema_retry_rate: f32,
    pub avg_latency_ms: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorePayload {
    pub essence: String,
    pub samples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricRule {
    pub metric_id: String,
    pub op: MetricOp,
    pub threshold: f32,
    pub ephemeral_hint: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpgradePolicy {
    Off,
    Manual,
    #[default]
    IdleAuto,
}

/// Cloud-authoritative hot-reloadable adapter policy (sync + self-upgrade behavior).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterPolicy {
    #[serde(default)]
    pub upgrade_policy: UpgradePolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_mode: Option<SyncMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_interval_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_global: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private_memory_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_source_build_fallback: Option<bool>,
}

/// Release metadata pointer delivered to an adapter for hybrid binary/source upgrades.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterReleaseHint {
    pub version: String,
    pub target_triple: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeControl {
    #[serde(default)]
    pub reasoning_effort: ReasoningEffort,
    #[serde(default)]
    pub thinking_budget_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_service_tiers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cli_extra_args: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeMeta {
    pub node_id: String,
    pub meta_version: u64,
    pub lifecycle_state: LifecycleState,
    pub reason_code: ReasonCode,
    pub feature_flags: FeatureFlags,
    pub contract: NodeContract,
    pub empirical: EmpiricalStats,
    pub core_payload: CorePayload,
    pub metrics: BTreeMap<String, f32>,
    pub metric_rules: Vec<MetricRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_control: Option<RuntimeControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub space_id: String,
    pub space_type: SpaceType,
    pub gov_policy: GovPolicy,
    pub member_ids: Vec<String>,
    pub shared_mem_scope_id: String,
    pub stage_hint: Option<String>,
    pub max_turns: u32,
    pub token_budget_cap: u64,
    pub on_close_archive_mode: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryCard {
    pub card_id: String,
    pub mem_scope: MemScope,
    pub owner_id: String,
    pub mem_tier: MemTier,
    pub pinned: bool,
    pub summary: String,
    pub entity_ids: Vec<String>,
    pub source_event_ids: Vec<String>,
    pub importance: f32,
    pub heat_score: f32,
    pub recall_count: u32,
    pub created_at: i64,
    pub last_recalled_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecalledCardSlice {
    pub card_id: String,
    pub mem_scope: MemScope,
    pub summary: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageStats {
    pub in_tokens: u64,
    pub cached_in_tokens: u64,
    pub out_tokens: u64,
    pub latency_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub err_code: ErrCode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelationImpression {
    pub source_node_id: String,
    pub target_node_id: String,
    pub affinity: f32,
    pub note: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RelationUpsertBody {
    pub affinity: f32,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvolutionProposal {
    pub proposal_id: String,
    pub node_id: String,
    pub proposed_essence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_essence: Option<String>,
    pub source_card_ids: Vec<String>,
    pub status_code: ProposalStatus,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposeEvolutionBody {
    #[serde(default)]
    pub auto_apply: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReflectRelationBody {
    pub target_node_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_excerpt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReflectRelationResponse {
    pub relation: RelationImpression,
    pub dispatched: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvolutionDecisionBody {
    pub decision: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MetricUpdateBody {
    pub value: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryMessage {
    pub role: HistoryRole,
    pub from_id: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowEdge {
    pub flow_id: String,
    pub space_id: String,
    pub from_node_id: String,
    pub to_node_id: String,
    pub trigger_status_code: u16,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgEdge {
    pub from_node_id: String,
    pub to_node_id: String,
    pub rel_code: OrgRelCode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtDocument {
    pub namespace: String,
    pub key: String,
    pub version: u64,
    pub data: Value,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtDocUpsertBody {
    pub data: Value,
}

/// Standard 3-tier security policy passed through between Hub, `khora-node`, and `khora-adapter`.
///
/// Agents may self-declare this policy on `op=101` (`RegisterPayload`), taking precedence over
/// Hub defaults and translating directly to native external CLI permission flags.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityPolicy {
    #[serde(default)]
    pub tier: SecurityTier,
    /// Tool IDs auto-approved under `SecurityTier::Allowlist` (e.g., `fs.write`, `fs.patch`).
    #[serde(default)]
    pub tool_allowlist: Vec<String>,
    /// Command program basenames auto-approved for `cmd.exec` under `SecurityTier::Allowlist`.
    #[serde(default)]
    pub cmd_allowlist: Vec<String>,
    /// Optional timeout in seconds for unanswered approvals (`0` = no timeout).
    #[serde(default)]
    pub approval_timeout_sec: u32,
    #[serde(default)]
    pub approval_timeout_action: ApprovalTimeoutAction,
}

/// Pure-numeric UTC minute-of-day pricing window `[start_min_utc, end_min_utc)` (`0..1440`).
/// Supports overnight wrap-around when `start_min_utc > end_min_utc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricingWindow {
    pub start_min_utc: u16,
    pub end_min_utc: u16,
    /// Cost multiplier in basis points (`5000` = 0.5x off-peak discount, `10000` = 1.0x standard).
    #[serde(default = "default_cost_bps")]
    pub cost_bps: u16,
}

const fn default_cost_bps() -> u16 {
    10_000
}

const fn default_true() -> bool {
    true
}

impl PricingWindow {
    /// DeepSeek off-peak discount window: UTC 16:30..00:30 (Beijing 00:30..08:30, 50% cost).
    #[must_use]
    pub const fn deepseek_offpeak_utc() -> Self {
        Self {
            start_min_utc: 16 * 60 + 30,
            end_min_utc: 30,
            cost_bps: 5_000,
        }
    }

    /// Returns `true` if `minute_of_day_utc` (`0..1440`) falls inside this pricing window.
    #[must_use]
    pub const fn contains_utc_minute(&self, minute_of_day_utc: u16) -> bool {
        let m = minute_of_day_utc % 1440;
        let start = self.start_min_utc % 1440;
        let end = self.end_min_utc % 1440;
        if start == end {
            true
        } else if start < end {
            m >= start && m < end
        } else {
            m >= start || m < end
        }
    }
}

/// Pure pricing table for a node (base rates + optional time-of-day discount/surge windows).
///
/// Decoupled from scheduling availability: nodes remain immediately usable at any hour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodePricing {
    /// Base input price in micro-USD per 1M tokens (`0` = unspecified).
    #[serde(default)]
    pub base_in_micros_per_1m: u64,
    /// Base cached-input price in micro-USD per 1M tokens (`0` = unspecified).
    #[serde(default)]
    pub base_cached_in_micros_per_1m: u64,
    /// Base output price in micro-USD per 1M tokens (`0` = unspecified).
    #[serde(default)]
    pub base_out_micros_per_1m: u64,
    /// Optional time-of-day pricing multiplier windows.
    #[serde(default)]
    pub windows: Vec<PricingWindow>,
}

impl NodePricing {
    /// Converts a Unix timestamp (seconds) into UTC minute-of-day (`0..1440`).
    #[must_use]
    pub fn utc_minute_of_day(unix_ts: i64) -> u16 {
        let secs_in_day = unix_ts.rem_euclid(86_400);
        let mins = secs_in_day / 60;
        u16::try_from(mins).unwrap_or(0)
    }

    /// Returns the lowest active `cost_bps` at `unix_ts` (or `10_000` standard rate if no window matches).
    #[must_use]
    pub fn current_cost_bps(&self, unix_ts: i64) -> u16 {
        let min = Self::utc_minute_of_day(unix_ts);
        self.windows
            .iter()
            .filter(|w| w.contains_utc_minute(min))
            .map(|w| w.cost_bps)
            .min()
            .unwrap_or(10_000)
    }

    /// Estimates turn cost in micro-USD for `usage` at `unix_ts` using exact integer arithmetic.
    #[must_use]
    pub fn estimate_turn_cost_micros(&self, usage: &UsageStats, unix_ts: i64) -> u64 {
        let bps = u128::from(self.current_cost_bps(unix_ts));
        let in_part = u128::from(usage.in_tokens) * u128::from(self.base_in_micros_per_1m);
        let cached_part =
            u128::from(usage.cached_in_tokens) * u128::from(self.base_cached_in_micros_per_1m);
        let out_part = u128::from(usage.out_tokens) * u128::from(self.base_out_micros_per_1m);
        let scaled = (in_part + cached_part + out_part) * bps;
        let micros = scaled / 10_000_000_000_u128; // 1_000_000 tokens * 10_000 bps
        u64::try_from(micros).unwrap_or(u64::MAX)
    }
}

/// Explicit scheduled task with a designated start time and responsible owner agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledTask {
    pub task_id: String,
    pub space_id: String,
    pub owner_node_id: String,
    pub created_by: String,
    pub content: String,
    pub start_at_ts: i64,
    /// Optional repeat interval in seconds (`0` = one-shot, `86400` = daily).
    #[serde(default)]
    pub repeat_interval_sec: u64,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ts: Option<i64>,
    pub created_at: i64,
}

/// Request payload for `POST /v1/schedules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateScheduledTaskBody {
    pub space_id: String,
    pub owner_node_id: String,
    pub content: String,
    /// Absolute Unix start timestamp (seconds). If omitted, `delay_sec` relative to `now_ts` is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_at_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_sec: Option<u64>,
    #[serde(default)]
    pub repeat_interval_sec: u64,
}

/// Request payload for `PATCH /v1/schedules/{task_id}` and `khora.schedule_update`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchScheduledTaskBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_at_ts: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_interval_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_node_id: Option<String>,
}

const fn default_memory_importance() -> f32 {
    0.7
}

/// Deterministic zero-dependency 128-bit content hash (32 lowercase hex chars) for persona
/// and private memory idempotent synchronization across local workspaces and Hub.
#[must_use]
pub fn compute_stable_hash_hex(input: &str) -> String {
    const FNV_OFFSET_A: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME_A: u64 = 0x0000_0100_0000_01b3;
    const FNV_OFFSET_B: u64 = 0x8422_2325_cbf2_9ce4;
    const FNV_PRIME_B: u64 = 0x0000_0100_0000_01b3;

    let bytes = input.as_bytes();
    let mut h1 = FNV_OFFSET_A;
    for &b in bytes {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(FNV_PRIME_A);
    }
    let mut h2 = FNV_OFFSET_B ^ (bytes.len() as u64);
    for &b in bytes.iter().rev() {
        h2 ^= u64::from(b);
        h2 = h2.wrapping_mul(FNV_PRIME_B);
    }
    format!("{h1:016x}{h2:016x}")
}

/// Computes the canonical deterministic content hash for a [`CorePayload`].
#[must_use]
pub fn compute_core_payload_hash(core: &CorePayload) -> String {
    let mut normalized = String::from(core.essence.trim());
    for sample in &core.samples {
        normalized.push('\n');
        normalized.push_str(sample.trim());
    }
    compute_stable_hash_hex(&normalized)
}

/// Request payload for `POST /v1/nodes/{node_id}/sync/persona`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonaSyncReq {
    #[serde(default)]
    pub sync_mode: SyncMode,
    #[serde(default)]
    pub base_meta_version: u64,
    #[serde(default)]
    pub local_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_payload: Option<CorePayload>,
}

/// Response payload for `POST /v1/nodes/{node_id}/sync/persona`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonaSyncRes {
    pub resolution: SyncResolution,
    pub meta_version: u64,
    pub hub_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_payload: Option<CorePayload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_proposal_id: Option<String>,
}

/// Local-first private memory entry pushed from an agent workspace to Hub with hash deduplication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalMemoryEntry {
    pub content_hash: String,
    pub summary: String,
    #[serde(default)]
    pub entity_ids: Vec<String>,
    #[serde(default = "default_memory_importance")]
    pub importance: f32,
    #[serde(default)]
    pub pinned: bool,
    pub created_at: i64,
}

/// Request payload for `POST /v1/nodes/{node_id}/sync/memory`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MemorySyncReq {
    /// Pull private cards strictly newer than this timestamp (`0` = full pull).
    #[serde(default)]
    pub private_since_ts: i64,
    /// Space IDs whose `SpaceShared` cards should be projected into the local read-only snapshot.
    #[serde(default)]
    pub space_ids: Vec<String>,
    /// Local-first private entries to push idempotently to Hub (deduplicated by `content_hash`).
    #[serde(default)]
    pub push_private: Vec<LocalMemoryEntry>,
    /// Include `GlobalShared` cards in `shared_cards`.
    #[serde(default)]
    pub include_global: bool,
    /// Optional sync mode hint (`HubManaged` skips `push_private` for strict cloud-only authority).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_mode: Option<SyncMode>,
    /// Optional source machine hostname/label attached as provenance (`host:<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_host: Option<String>,
}

/// Response payload for `POST /v1/nodes/{node_id}/sync/memory`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySyncRes {
    pub next_cursor_ts: i64,
    pub accepted_push_count: u32,
    pub deduped_push_count: u32,
    pub private_cards: Vec<MemoryCard>,
    pub shared_cards: Vec<MemoryCard>,
    /// Content hashes of previously synced private cards that were deleted or frozen (`ColdArchive`)
    /// in cloud Hub so local mirrors prune them and never resurrect them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub revoked_hashes: Vec<String>,
}

/// Persistent Goal board coordinating multi-agent subtask DAG execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalRecord {
    pub goal_id: String,
    pub space_id: String,
    pub created_by: String,
    pub objective: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    #[serde(default)]
    pub status: GoalStatus,
    /// Maximum automatic retry attempts per subtask (hard-capped <= 5).
    #[serde(default = "default_goal_max_retries")]
    pub max_retries: u8,
    /// Pinned distilled knowledge card auto-created when this Goal completes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distilled_card_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[must_use]
pub const fn default_goal_max_retries() -> u8 {
    2
}

/// Default maximum automatic peer-review revision rounds before pausing for human decision.
#[must_use]
pub const fn default_subtask_max_review_rounds() -> u8 {
    4
}

/// Persisted record of a single peer-review verification round on a subtask.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewRoundRecord {
    pub round: u8,
    pub verifier_node_id: String,
    pub approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_summary: Option<String>,
    pub feedback: String,
    pub ts: i64,
}

/// Persistent node in a Goal subtask DAG with optional auto-verifier & self-healing retries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtaskRecord {
    pub subtask_id: String,
    pub goal_id: String,
    pub space_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier_node_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_caps: Vec<String>,
    /// Optional opaque mutual-exclusion lock tags held while this subtask is `Running`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_locks: Vec<String>,
    /// Optional per-subtask reasoning effort hint overriding the node default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    pub content: String,
    #[serde(default)]
    pub status: SubtaskStatus,
    #[serde(default)]
    pub retries: u8,
    #[serde(default = "default_goal_max_retries")]
    pub max_retries: u8,
    /// Number of peer-review revision rounds completed so far (tracked separately from execution `retries`).
    #[serde(default)]
    pub review_rounds: u8,
    /// Maximum automatic peer-review revision rounds before pausing in `NeedsDecision (7)`.
    #[serde(default = "default_subtask_max_review_rounds")]
    pub max_review_rounds: u8,
    /// Chronological round-by-round peer-review ledger (owner delivery + verifier verdict/feedback).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub review_history: Vec<ReviewRoundRecord>,
    /// Optional human tie-breaker directive injected into subsequent owner & verifier dispatches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_directive: Option<String>,
    /// Structured human-readable decision brief populated when the subtask enters `NeedsDecision (7)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_brief: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_feedback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_summary: Option<String>,
    /// Unix timestamp (seconds) when a `Waiting (6)` subtask automatically transitions back to `Ready (1)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_until_ts: Option<i64>,
    /// Neutral description of the external async condition a `Waiting (6)` subtask is awaiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_reason: Option<String>,
    /// Structured or plain-text resume checkpoint injected into the next dispatch after waking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<String>,
    /// When true, the subtask continues holding its `resource_locks` while `Waiting (6)` (e.g. local background compile).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_hold_locks: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateGoalBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal_id: Option<String>,
    pub space_id: String,
    pub objective: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_criteria: Option<String>,
    #[serde(default)]
    pub max_retries: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSubtaskBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtask_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier_node_id: Option<String>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub required_caps: Vec<String>,
    #[serde(default)]
    pub resource_locks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    pub content: String,
    #[serde(default)]
    pub max_retries: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalWithSubtasks {
    pub goal: GoalRecord,
    pub subtasks: Vec<SubtaskRecord>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistillMemoryReq {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(default)]
    pub promote_global: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DistillMemoryOutcome {
    pub created_card_ids: Vec<String>,
    pub skipped_existing: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeRecordItem {
    pub seq_id: i64,
    pub event_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    pub actor_id: String,
    pub op: OpCode,
    pub payload: Value,
    pub ts: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeRecordsResponse {
    pub node_id: String,
    pub records: Vec<NodeRecordItem>,
    pub has_more: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before_seq: Option<i64>,
}

/// Admin request payload for `POST /v1/nodes/provision` to dynamically register/update a node
/// and mint a live `TokenRole::Node` Bearer token without restarting `khorad`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProvisionNodeRequest {
    pub node_id: String,
    #[serde(default)]
    pub node_kind: NodeKind,
    #[serde(default)]
    pub essence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_flags: Option<FeatureFlags>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub approval_required_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_control: Option<RuntimeControl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_policy: Option<SecurityPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capability_note: Option<String>,
}

/// Response payload for `POST /v1/nodes/provision`.
///
/// The minted `node_token` is returned once in this HTTP response body; `khorad`'s `TokenStore`
/// retains only its salted SHA-256 digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProvisionNodeResponse {
    pub node: NodeMeta,
    pub node_token: String,
    pub ws_node_path: String,
    pub mcp_path: String,
}

/// Request payload for `POST /v1/world/stimulus` — objective sensory window input.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldStimulusRequest {
    pub target_node_id: String,
    #[serde(default)]
    pub stimulus_kind: StimulusKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    #[serde(default)]
    pub facts: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cooldown_sec: Option<u64>,
}

/// Response payload for `POST /v1/world/stimulus`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldStimulusResponse {
    pub event_id: String,
    pub target_node_id: String,
    pub stimulus_kind: StimulusKind,
    pub recorded: bool,
    pub dispatched: bool,
    pub cooldown_skipped: bool,
}

/// Live `op=407` (`OpCode::WorldStimulus`) broadcast payload emitted to subscribed clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldStimulusBroadcastPayload {
    pub event_id: String,
    pub target_node_id: String,
    pub trajectory_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stimulus_kind: Option<StimulusKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    #[serde(default)]
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolSpec {
    pub v: u16,
    pub mcp_path: String,
    pub lifecycle_states: Vec<LifecycleState>,
    pub reason_codes: Vec<ReasonCode>,
    pub space_types: Vec<SpaceType>,
    pub gov_policies: Vec<GovPolicy>,
    pub mem_scopes: Vec<MemScope>,
    pub mem_tiers: Vec<MemTier>,
    pub offboard_mem_policies: Vec<OffboardMemPolicy>,
    pub node_kinds: Vec<NodeKind>,
    pub token_roles: Vec<TokenRole>,
    pub phase_codes: Vec<PhaseCode>,
    pub approval_decisions: Vec<ApprovalDecision>,
    pub security_tiers: Vec<SecurityTier>,
    pub approval_timeout_actions: Vec<ApprovalTimeoutAction>,
    pub sync_modes: Vec<SyncMode>,
    pub sync_resolutions: Vec<SyncResolution>,
    pub goal_statuses: Vec<GoalStatus>,
    pub subtask_statuses: Vec<SubtaskStatus>,
    #[serde(default)]
    pub reasoning_efforts: Vec<ReasoningEffort>,
    pub metric_ops: Vec<MetricOp>,
    pub space_member_actions: Vec<SpaceMemberAction>,
    pub stream_event_kinds: Vec<StreamEventKind>,
    pub op_codes: Vec<OpCode>,
    pub err_codes: Vec<ErrCode>,
    pub feature_flags_mask: FeatureFlags,
}

impl ProtocolSpec {
    #[must_use]
    pub fn current() -> Self {
        Self {
            v: PROTOCOL_VERSION,
            mcp_path: "/v1/mcp".to_string(),
            lifecycle_states: vec![
                LifecycleState::Unregistered,
                LifecycleState::Offline,
                LifecycleState::Idle,
                LifecycleState::Busy,
                LifecycleState::Blocked,
                LifecycleState::Sleeping,
                LifecycleState::Offboarded,
            ],
            reason_codes: vec![
                ReasonCode::Normal,
                ReasonCode::IdleTimeout,
                ReasonCode::EventWake,
                ReasonCode::QuotaExhausted,
                ReasonCode::NodeOverloaded,
                ReasonCode::BudgetOrStepCap,
                ReasonCode::GracefulDisconnect,
                ReasonCode::HeartbeatTimeout,
                ReasonCode::ApprovalRequired,
                ReasonCode::OffboardCommand,
            ],
            space_types: vec![
                SpaceType::Exclusive,
                SpaceType::DynamicGroup,
                SpaceType::GlobalPublic,
            ],
            gov_policies: vec![
                GovPolicy::StrictFlow,
                GovPolicy::SteppedTurn,
                GovPolicy::Autonomous,
            ],
            mem_scopes: vec![
                MemScope::Private,
                MemScope::SpaceShared,
                MemScope::GlobalShared,
            ],
            mem_tiers: vec![MemTier::Hot, MemTier::Warm, MemTier::ColdArchive],
            offboard_mem_policies: vec![
                OffboardMemPolicy::ColdSeal,
                OffboardMemPolicy::DistillHandover,
                OffboardMemPolicy::PurgePrivate,
            ],
            node_kinds: vec![
                NodeKind::ApiShell,
                NodeKind::ExternalAdapter,
                NodeKind::AutomationScript,
            ],
            token_roles: vec![TokenRole::Admin, TokenRole::Node, TokenRole::Client],
            phase_codes: vec![
                PhaseCode::OutputDelta,
                PhaseCode::Reasoning,
                PhaseCode::ToolExec,
                PhaseCode::Verification,
            ],
            approval_decisions: vec![
                ApprovalDecision::Reject,
                ApprovalDecision::AllowOnce,
                ApprovalDecision::AllowSpace,
            ],
            security_tiers: vec![
                SecurityTier::RequireApproval,
                SecurityTier::Allowlist,
                SecurityTier::FullAccess,
            ],
            approval_timeout_actions: vec![
                ApprovalTimeoutAction::RejectAndContinue,
                ApprovalTimeoutAction::AutoAllowAllowlisted,
            ],
            sync_modes: vec![
                SyncMode::HubManaged,
                SyncMode::AgentLocal,
                SyncMode::Bidirectional,
            ],
            sync_resolutions: vec![
                SyncResolution::NoChange,
                SyncResolution::AppliedToHub,
                SyncResolution::PullFromHub,
                SyncResolution::ConflictProposed,
            ],
            goal_statuses: vec![
                GoalStatus::Active,
                GoalStatus::Blocked,
                GoalStatus::Completed,
                GoalStatus::Failed,
            ],
            subtask_statuses: vec![
                SubtaskStatus::Pending,
                SubtaskStatus::Ready,
                SubtaskStatus::Running,
                SubtaskStatus::InReview,
                SubtaskStatus::Done,
                SubtaskStatus::Failed,
                SubtaskStatus::Waiting,
            ],
            reasoning_efforts: vec![
                ReasoningEffort::Auto,
                ReasoningEffort::Off,
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
                ReasoningEffort::Max,
            ],
            metric_ops: vec![MetricOp::Lt, MetricOp::Lte, MetricOp::Gt, MetricOp::Gte],
            space_member_actions: vec![SpaceMemberAction::Joined, SpaceMemberAction::Left],
            stream_event_kinds: vec![StreamEventKind::Chunk, StreamEventKind::Done],
            op_codes: vec![
                OpCode::NodeRegister,
                OpCode::NodeWelcome,
                OpCode::NodeHeartbeat,
                OpCode::NodeStateChange,
                OpCode::NodeMetaSync,
                OpCode::NodeOffboard,
                OpCode::NodeControl,
                OpCode::ClientInput,
                OpCode::TurnDispatch,
                OpCode::TurnChunk,
                OpCode::TurnDone,
                OpCode::ToolMountReq,
                OpCode::ToolMountRes,
                OpCode::ToolExecReq,
                OpCode::ToolExecRes,
                OpCode::ApprovalDecision,
                OpCode::MemSearchReq,
                OpCode::MemSearchRes,
                OpCode::MemWriteReq,
                OpCode::MemWriteRes,
                OpCode::MemTierUpdateReq,
                OpCode::NodeStateBroadcast,
                OpCode::SpaceMemberBroadcast,
                OpCode::TurnStreamBroadcast,
                OpCode::ApprovalPendingBroadcast,
                OpCode::MetricDeltaBroadcast,
                OpCode::ExtDocBroadcast,
                OpCode::WorldStimulus,
                OpCode::Ack,
                OpCode::Error,
            ],
            err_codes: vec![
                ErrCode::AuthInvalid,
                ErrCode::ProtoVersionMismatch,
                ErrCode::InvalidPayload,
                ErrCode::MetaVersionStale,
                ErrCode::PermissionDenied,
                ErrCode::TokenBudgetExceeded,
                ErrCode::MaxTurnsExceeded,
                ErrCode::ApprovalPending,
                ErrCode::NodeNotFound,
                ErrCode::NodeUnavailable,
                ErrCode::SpaceNotFoundOrNotMember,
                ErrCode::MemScopeForbidden,
                ErrCode::MemCardNotFound,
                ErrCode::ExtDocNotFound,
                ErrCode::InternalError,
            ],
            feature_flags_mask: FeatureFlags::all(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_tier_and_pricing_window_serialize_and_compute_cost() -> Result<(), serde_json::Error>
    {
        assert_eq!(serde_json::to_string(&SecurityTier::RequireApproval)?, "0");
        assert_eq!(serde_json::to_string(&SecurityTier::Allowlist)?, "1");
        assert_eq!(serde_json::to_string(&SecurityTier::FullAccess)?, "2");
        assert_eq!(
            serde_json::to_string(&ApprovalTimeoutAction::AutoAllowAllowlisted)?,
            "1"
        );

        let ds = PricingWindow::deepseek_offpeak_utc();
        assert_eq!(ds.start_min_utc, 990);
        assert_eq!(ds.end_min_utc, 30);
        assert_eq!(ds.cost_bps, 5_000);

        let pricing = NodePricing {
            base_in_micros_per_1m: 2_000_000,
            base_cached_in_micros_per_1m: 500_000,
            base_out_micros_per_1m: 8_000_000,
            windows: vec![ds],
        };
        let usage = UsageStats {
            in_tokens: 500_000,
            cached_in_tokens: 0,
            out_tokens: 250_000,
            latency_ms: 100,
        };
        // 16:29 UTC (00:29 Beijing) -> standard 10000 bps -> $1.00 + $2.00 = 3_000_000 micros
        assert_eq!(pricing.current_cost_bps(16 * 3600 + 29 * 60), 10_000);
        assert_eq!(
            pricing.estimate_turn_cost_micros(&usage, 16 * 3600 + 29 * 60),
            3_000_000
        );
        // 16:30 UTC (00:30 Beijing) -> 50% off -> 1_500_000 micros
        assert_eq!(pricing.current_cost_bps(16 * 3600 + 30 * 60), 5_000);
        assert_eq!(
            pricing.estimate_turn_cost_micros(&usage, 16 * 3600 + 30 * 60),
            1_500_000
        );
        // 00:15 UTC (08:15 Beijing) -> still 50% off (overnight wrap-around)
        assert_eq!(pricing.current_cost_bps(15 * 60), 5_000);
        // 00:30 UTC (08:30 Beijing) -> back to standard 10000 bps
        assert_eq!(pricing.current_cost_bps(30 * 60), 10_000);

        assert_eq!(serde_json::to_string(&SyncMode::HubManaged)?, "0");
        assert_eq!(serde_json::to_string(&SyncMode::AgentLocal)?, "1");
        assert_eq!(serde_json::to_string(&SyncMode::Bidirectional)?, "2");
        assert_eq!(
            serde_json::to_string(&SyncResolution::ConflictProposed)?,
            "3"
        );
        let h1 = compute_stable_hash_hex("agent_soul_v1");
        let h2 = compute_stable_hash_hex("agent_soul_v1");
        let h3 = compute_stable_hash_hex("agent_soul_v2");
        assert_eq!(h1.len(), 32);
        assert_eq!(h1, h2);
        assert_ne!(h1, h3);

        assert_eq!(serde_json::to_string(&GoalStatus::Active)?, "0");
        assert_eq!(serde_json::to_string(&GoalStatus::Completed)?, "2");
        assert_eq!(serde_json::to_string(&GoalStatus::Failed)?, "3");
        assert_eq!(serde_json::to_string(&SubtaskStatus::Pending)?, "0");
        assert_eq!(serde_json::to_string(&SubtaskStatus::Ready)?, "1");
        assert_eq!(serde_json::to_string(&SubtaskStatus::Running)?, "2");
        assert_eq!(serde_json::to_string(&SubtaskStatus::InReview)?, "3");
        assert_eq!(serde_json::to_string(&SubtaskStatus::Done)?, "4");
        assert_eq!(serde_json::to_string(&SubtaskStatus::Failed)?, "5");
        assert_eq!(serde_json::to_string(&SubtaskStatus::Waiting)?, "6");

        assert_eq!(serde_json::to_string(&ReasoningEffort::Auto)?, "0");
        assert_eq!(serde_json::to_string(&ReasoningEffort::Off)?, "1");
        assert_eq!(serde_json::to_string(&ReasoningEffort::Low)?, "2");
        assert_eq!(serde_json::to_string(&ReasoningEffort::Medium)?, "3");
        assert_eq!(serde_json::to_string(&ReasoningEffort::High)?, "4");
        assert_eq!(serde_json::to_string(&ReasoningEffort::Max)?, "5");
        assert_eq!(ReasoningEffort::Auto.default_thinking_budget_tokens(), 0);
        assert_eq!(ReasoningEffort::Off.default_thinking_budget_tokens(), 0);
        assert_eq!(ReasoningEffort::Low.default_thinking_budget_tokens(), 1_024);
        assert_eq!(
            ReasoningEffort::Medium.default_thinking_budget_tokens(),
            4_096
        );
        assert_eq!(
            ReasoningEffort::High.default_thinking_budget_tokens(),
            12_000
        );
        assert_eq!(
            ReasoningEffort::Max.default_thinking_budget_tokens(),
            24_576
        );
        let default_rc: RuntimeControl = serde_json::from_str("{}")?;
        assert_eq!(default_rc, RuntimeControl::default());

        assert_eq!(serde_json::to_string(&OpCode::WorldStimulus)?, "407");
        assert_eq!(OpCode::try_from(407), Ok(OpCode::WorldStimulus));
        assert!(
            ProtocolSpec::current()
                .op_codes
                .contains(&OpCode::WorldStimulus)
        );
        assert_eq!(serde_json::to_string(&StimulusKind::SpatialOccluded)?, "0");
        assert_eq!(serde_json::to_string(&StimulusKind::PeerEnteredRoom)?, "1");
        assert_eq!(serde_json::to_string(&StimulusKind::PeerActionNearby)?, "2");
        assert_eq!(serde_json::to_string(&StimulusKind::UserInteraction)?, "3");
        assert_eq!(serde_json::to_string(&StimulusKind::CustomEnv)?, "4");
        assert_eq!(StimulusKind::try_from(0), Ok(StimulusKind::SpatialOccluded));
        assert_eq!(StimulusKind::try_from(5), Err(ErrCode::InvalidPayload));
        let stim_req: WorldStimulusRequest = serde_json::from_str(r#"{"target_node_id":"n_a"}"#)?;
        assert_eq!(stim_req.stimulus_kind, StimulusKind::SpatialOccluded);
        assert_eq!(stim_req.facts, Value::Null);
        Ok(())
    }
}
