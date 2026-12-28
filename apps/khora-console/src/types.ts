// Exact 1:1 TypeScript wire types mirroring `crates/khora-proto/src/`

export type LifecycleState = 0 | 1 | 2 | 3 | 4 | 5 | 6;
export type ReasonCode = 0 | 101 | 102 | 201 | 202 | 203 | 301 | 302 | 401 | 501;
export type SpaceType = 0 | 1 | 2;
export type GovPolicy = 0 | 1 | 2;
export type MemScope = 0 | 1 | 2;
export type MemTier = 0 | 1 | 2;
export type OffboardMemPolicy = 0 | 1 | 2;
export type PhaseCode = 0 | 1 | 2 | 3;
export type ApprovalDecision = 0 | 1 | 2;
export type StreamEventKind = 0 | 1;
export type ProposalStatus = 0 | 1 | 2;
export type SpaceMemberAction = 1 | 2;
export type SecurityTier = 0 | 1 | 2;
export type ApprovalTimeoutAction = 0 | 1;
export type SyncMode = 0 | 1 | 2;
export type SyncResolution = 0 | 1 | 2 | 3;
export type ReasoningEffort = 0 | 1 | 2 | 3 | 4 | 5;
export type NodeKind = 0 | 1 | 2; // 0=ApiShell (自有API), 1=ExternalAdapter (外部CLI), 2=AutomationScript (外部MCP/脚本)
export type StimulusKind = 0 | 1 | 2 | 3 | 4;

export interface WorldStimulusRequest {
  target_node_id: string;
  stimulus_kind: StimulusKind;
  source_node_id?: string | null;
  space_id?: string | null;
  room_id?: string | null;
  facts: Record<string, unknown>;
  cooldown_sec?: number;
}

export interface WorldStimulusResponse {
  event_id: string;
  target_node_id: string;
  stimulus_kind: StimulusKind;
  recorded: boolean;
  dispatched: boolean;
  cooldown_skipped: boolean;
}

export interface WorldStimulusBroadcastPayload {
  event_id: string;
  target_node_id: string;
  trajectory_kind:
    | 'stimulus'
    | 'inner_thought'
    | 'step_aside'
    | 'agent_action'
    | 'handoff_loop_reminder'
    | 'human_notice';
  stimulus_kind?: StimulusKind;
  source_node_id?: string | null;
  room_id?: string | null;
  data: Record<string, unknown>;
}

export interface ProvisionNodeRequest {
  node_id: string;
  node_kind?: NodeKind;
  essence?: string;
  capability_note?: string | null;
  space_id?: string | null;
  feature_flags?: number;
  allowed_tools?: string[];
  approval_required_tools?: string[];
  runtime_control?: RuntimeControl;
  security_policy?: SecurityPolicy;
  custom_token?: string | null;
}

export interface ProvisionNodeResponse {
  node: NodeMeta;
  node_token: string;
  ws_node_path: string;
  mcp_path: string;
}

export interface RuntimeControl {
  reasoning_effort: ReasoningEffort;
  thinking_budget_tokens: number; // 0 = auto by effort level
  model_override?: string | null; // empty/null = keep node default
  active_model?: string | null; // live model reported by the running agent/CLI
  available_models?: string[]; // optional model catalog reported by the agent/CLI
  service_tier?: string | null; // optional model service/speed tier (e.g. "fast", "flex", "priority")
  available_service_tiers?: string[]; // optional service tier catalog reported by the agent/CLI
  cli_extra_args?: string[]; // extra CLI flags passed through to external CLI
}

export interface SecurityPolicy {
  tier: SecurityTier;
  tool_allowlist: string[];
  cmd_allowlist: string[];
  approval_timeout_sec: number;
  approval_timeout_action: ApprovalTimeoutAction;
}

export interface PricingWindow {
  start_min_utc: number;
  end_min_utc: number;
  cost_bps: number;
}

export interface NodePricing {
  base_in_micros_per_1m: number;
  base_cached_in_micros_per_1m: number;
  base_out_micros_per_1m: number;
  windows: PricingWindow[];
}

export interface ScheduledTask {
  task_id: string;
  space_id: string;
  owner_node_id: string;
  created_by: string;
  content: string;
  start_at_ts: number;
  repeat_interval_sec: number;
  enabled: boolean;
  last_run_ts?: number | null;
  created_at: number;
}

export interface CreateScheduledTaskBody {
  space_id: string;
  owner_node_id: string;
  content: string;
  start_at_ts?: number;
  delay_sec?: number;
  repeat_interval_sec: number;
}

export interface PatchScheduledTaskBody {
  enabled?: boolean;
  start_at_ts?: number;
  delay_sec?: number;
  repeat_interval_sec?: number;
  content?: string;
  owner_node_id?: string;
}

export interface RelationImpression {
  source_node_id: string;
  target_node_id: string;
  affinity: number;
  note: string;
  updated_at: number;
}

export interface RelationUpsertBody {
  affinity: number;
  note: string;
}

export interface Envelope<T = unknown> {
  v: number;
  op: number;
  seq: number;
  ref?: number;
  ts: number;
  p: T;
}

export interface NodeContract {
  cap_codes: number[];
  effective_ctx_tokens: number;
  protocol_caps: number;
  allowed_tools: string[];
  approval_required_tools: string[];
  idle_sleep_sec: number;
  token_budget_daily: number;
}

export interface EmpiricalStats {
  tasks_total: number;
  tasks_ok: number;
  schema_retry_rate: number;
  avg_latency_ms: number;
}

export interface CorePayload {
  essence: string;
  samples: string[];
}

export interface MetricRule {
  metric_id: string;
  op: number;
  threshold: number;
  ephemeral_hint: string;
}

export interface NodeMeta {
  node_id: string;
  meta_version: number;
  lifecycle_state: LifecycleState;
  reason_code: ReasonCode;
  feature_flags: number;
  contract: NodeContract;
  empirical: EmpiricalStats;
  core_payload: CorePayload;
  capability_note?: string | null;
  metrics: Record<string, number>;
  metric_rules: MetricRule[];
  runtime_control?: RuntimeControl;
}

export interface NodeMetaPatchPayload {
  core_payload?: CorePayload;
  capability_note?: string | null;
  feature_flags?: number;
  allowed_tools?: string[];
  approval_required_tools?: string[];
  runtime_control?: RuntimeControl;
  idle_sleep_sec?: number;
  token_budget_daily?: number;
  metric_rules?: MetricRule[];
}

export interface Space {
  space_id: string;
  space_type: SpaceType;
  gov_policy: GovPolicy;
  member_ids: string[];
  shared_mem_scope_id: string;
  stage_hint: string | null;
  max_turns: number;
  token_budget_cap: number;
  on_close_archive_mode: number;
}

export interface MemoryCard {
  card_id: string;
  mem_scope: MemScope;
  owner_id: string;
  mem_tier: MemTier;
  pinned: boolean;
  summary: string;
  entity_ids: string[];
  source_event_ids: string[];
  importance: number;
  heat_score: number;
  recall_count: number;
  created_at: number;
  last_recalled_at: number;
}

export interface MemSearchResPayload {
  cards: MemoryCard[];
}

export interface MemCardPatchPayload {
  mem_tier?: MemTier;
  pinned?: boolean;
}

export interface EvolutionProposal {
  proposal_id: string;
  node_id: string;
  proposed_essence: string;
  previous_essence?: string | null;
  source_card_ids: string[];
  status_code: ProposalStatus;
  created_at: number;
}

export interface FlowEdge {
  flow_id: string;
  space_id: string;
  from_node_id: string;
  to_node_id: string;
  trigger_status_code: number;
  enabled: boolean;
}

export interface UsageStats {
  in_tokens: number;
  cached_in_tokens: number;
  out_tokens: number;
  latency_ms: number;
}

export interface StateChangePayload {
  node_id: string;
  space_id?: string;
  prev_state: LifecycleState;
  next_state: LifecycleState;
  reason_code: ReasonCode;
  turn_id?: string;
}

export interface SpaceMemberPayload {
  space_id: string;
  space_type: SpaceType;
  node_id: string;
  action: SpaceMemberAction;
  member_count: number;
}

export interface TurnStreamPayload {
  turn_id: string;
  space_id: string;
  node_id: string;
  event_kind: StreamEventKind;
  phase_code: PhaseCode;
  status_code?: number;
  delta: string;
  usage?: UsageStats;
}

export interface ApprovalPendingPayload {
  approval_id: string;
  node_id: string;
  space_id?: string;
  turn_id: string;
  tool_id: string;
  args: unknown;
}

export interface MetricDeltaPayload {
  node_id: string;
  metric_id: string;
  prev_value: number;
  next_value: number;
}

export interface ExtDocument<T = unknown> {
  namespace: string;
  key: string;
  version: number;
  data: T;
  updated_at: number;
}

export interface ExtDocUpsertBody<T = unknown> {
  data: T;
}

export interface ExtDocDeltaPayload {
  namespace: string;
  key: string;
  version: number;
  deleted: boolean;
}

export interface OffboardReqPayload {
  offboard_mem_policy: OffboardMemPolicy;
  target_node_id?: string;
}

export interface OffboardResPayload {
  node_id: string;
  lifecycle_state: LifecycleState;
  reason_code: ReasonCode;
  offboard_mem_policy: OffboardMemPolicy;
  affected_cards: number;
  removed_spaces: number;
  status_code: number;
}

export interface ProtocolSpec {
  v: number;
  mcp_path: string;
  lifecycle_states: number[];
  reason_codes: number[];
  space_types: number[];
  gov_policies: number[];
  mem_scopes: number[];
  mem_tiers: number[];
  offboard_mem_policies: number[];
  node_kinds: number[];
  token_roles: number[];
  phase_codes: number[];
  approval_decisions: number[];
  security_tiers?: number[];
  approval_timeout_actions?: number[];
  sync_modes?: number[];
  sync_resolutions?: number[];
  goal_statuses?: number[];
  subtask_statuses?: number[];
  metric_ops: number[];
  space_member_actions: number[];
  stream_event_kinds: number[];
  op_codes: number[];
  err_codes: number[];
  feature_flags_mask: number;
}

export interface ChatPhaseSegment {
  phase_code: PhaseCode;
  text: string;
}

export interface TurnPhaseTrace {
  phase_code: PhaseCode; // 0=OutputDelta, 1=Reasoning(THINK), 2=ToolExec(TOOL), 3=Verification(VERIFY)
  content: string;
}

export interface NodeRecordItem {
  seq_id: number;
  event_id: string;
  space_id?: string | null;
  actor_id: string;
  op: number; // OpCode numeric (e.g. 104, 201, 204, 207, 208, 209, 404)
  payload: Record<string, unknown>;
  ts: number; // unix seconds
}

export interface NodeRecordsResponse {
  node_id: string;
  records: NodeRecordItem[]; // newest first (seq_id DESC)
  has_more: boolean;
  next_before_seq?: number | null;
}

export type ChatTriggerKind = 'operator' | 'peer' | 'goal' | 'schedule' | 'action' | 'system';

export interface ChatMessage {
  id: string;
  turn_id?: string;
  space_id: string;
  node_id: string;
  role: 'user' | 'assistant' | 'system';
  from_id?: string;
  target_node_id?: string;
  trigger_kind?: ChatTriggerKind;
  trigger_label?: string;
  trigger_excerpt?: string;
  content: string;
  phases?: ChatPhaseSegment[];
  streaming?: boolean;
  usage?: UsageStats;
  ts: number;
}

export interface ProtocolEventItem {
  id: string;
  ts: number;
  op: number;
  seq: number;
  summary: string;
  raw: Envelope;
}

export interface ActiveHandoff {
  fromNodeId: string;
  toNodeId: string;
  spaceId: string;
  ts: number;
}

export interface HudFeedItem {
  id: string;
  ts: number;
  op: number;
  text: string;
  tone: 'cyan' | 'emerald' | 'amber' | 'rose' | 'violet' | 'slate';
}

export type GoalStatus = 0 | 1 | 2 | 3;
export type SubtaskStatus = 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7;

export interface GoalRecord {
  goal_id: string;
  space_id: string;
  created_by: string;
  objective: string;
  acceptance_criteria?: string | null;
  status: GoalStatus;
  max_retries: number;
  distilled_card_id?: string | null;
  created_at: number;
  updated_at: number;
}

export interface SubtaskRecord {
  subtask_id: string;
  goal_id: string;
  space_id: string;
  owner_node_id?: string | null;
  verifier_node_id?: string | null;
  depends_on: string[];
  required_caps?: string[];
  resource_locks?: string[];
  reasoning_effort?: number;
  content: string;
  status: SubtaskStatus;
  retries: number;
  max_retries: number;
  active_turn_id?: string | null;
  last_feedback?: string | null;
  result_summary?: string | null;
  wait_until_ts?: number | null;
  wait_reason?: string | null;
  checkpoint?: string | null;
  wait_hold_locks?: boolean;
  review_rounds?: number;
  max_review_rounds?: number;
  review_history?: Array<{
    round: number;
    verifier_node_id: string;
    approved: boolean;
    owner_summary?: string | null;
    feedback: string;
    ts: number;
  }>;
  human_directive?: string | null;
  decision_brief?: string | null;
  created_at: number;
  updated_at: number;
}

export interface CreateGoalBody {
  goal_id?: string;
  space_id: string;
  objective: string;
  acceptance_criteria?: string;
  max_retries?: number;
}

export interface CreateSubtaskBody {
  subtask_id?: string;
  owner_node_id?: string;
  verifier_node_id?: string;
  depends_on?: string[];
  required_caps?: string[];
  resource_locks?: string[];
  reasoning_effort?: number;
  content: string;
  max_retries?: number;
}

export interface GoalWithSubtasks {
  goal: GoalRecord;
  subtasks: SubtaskRecord[];
}

export interface DistillMemoryReq {
  space_id?: string;
  node_id?: string;
  promote_global?: boolean;
}

export interface DistillMemoryOutcome {
  created_card_ids: string[];
  skipped_existing: number;
}

export type ConsoleMode = 'live' | 'demo';
export type BlueprintMode = 'run' | 'build';
export type DrawerKind = 'chat' | 'guardrails' | 'memory' | 'flows' | 'goals' | 'inspector' | null;
