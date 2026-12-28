import type {
  ApprovalDecision,
  ApprovalPendingPayload,
  CreateGoalBody,
  CreateScheduledTaskBody,
  CreateSubtaskBody,
  DistillMemoryOutcome,
  DistillMemoryReq,
  Envelope,
  EvolutionProposal,
  ExtDocument,
  FlowEdge,
  GoalRecord,
  GoalWithSubtasks,
  MemCardPatchPayload,
  MemScope,
  MemSearchResPayload,
  MemoryCard,
  MetricDeltaPayload,
  NodeMeta,
  NodeMetaPatchPayload,
  NodePricing,
  NodeRecordsResponse,
  OffboardReqPayload,
  OffboardResPayload,
  PatchScheduledTaskBody,
  ProtocolSpec,
  ProvisionNodeRequest,
  ProvisionNodeResponse,
  RelationImpression,
  RelationUpsertBody,
  ScheduledTask,
  SecurityPolicy,
  Space,
  SubtaskRecord,
  WorldStimulusRequest,
  WorldStimulusResponse,
} from './types';
import { ERR_CODE_DICT, lookupEntry } from './dictionary';

export interface MediaRecord {
  file_id: string;
  kind: 'image' | 'sticker' | 'file' | 'audio' | 'video' | string;
  filename: string;
  mime_type: string;
  size_bytes: number;
  sha256: string;
  uploaded_by: string;
  source_channel?: string | null;
  created_at: number;
  download_path: string;
}

export interface ParsedAttachment {
  file_id: string;
  kind: string;
  mime_type: string;
  size_bytes: number;
  filename: string;
  download_path: string;
}

export function formatAttachmentTag(rec: MediaRecord): string {
  const safeName = rec.filename.replace(/["\r\n\]]/g, '_');
  return `[khora_attachment file_id=${rec.file_id} kind=${rec.kind} mime=${rec.mime_type} size=${rec.size_bytes} name="${safeName}" path="${rec.download_path}"]`;
}

export function parseAttachmentTags(raw: string): {
  cleanText: string;
  attachments: ParsedAttachment[];
} {
  const attachments: ParsedAttachment[] = [];
  const re = /\[khora_attachment\s+([^\]]+)\]/g;
  const cleanText = (raw || '')
    .replace(re, (_m, body: string) => {
      const getField = (key: string): string => {
        const qm = body.match(new RegExp(`${key}="([^"]*)"`));
        if (qm) return qm[1];
        const bm = body.match(new RegExp(`${key}=([^\\s]+)`));
        return bm ? bm[1] : '';
      };
      const file_id = getField('file_id');
      if (file_id) {
        attachments.push({
          file_id,
          kind: getField('kind') || 'file',
          mime_type: getField('mime') || 'application/octet-stream',
          size_bytes: Number(getField('size') || '0') || 0,
          filename: getField('name') || `${file_id}.bin`,
          download_path: getField('path') || `/v1/files/${file_id}`,
        });
      }
      return '';
    })
    .replace(/\n{3,}/g, '\n\n')
    .trim();
  return { cleanText, attachments };
}

export type UpgradePolicy = 'off' | 'manual' | 'idle_auto';

export interface AdapterPolicy {
  upgrade_policy: UpgradePolicy;
  sync_mode?: number | null;
  sync_interval_sec?: number | null;
  include_global?: boolean | null;
  private_memory_paths?: string[];
  allow_source_build_fallback?: boolean | null;
}

export interface AdapterReleaseHint {
  version: string;
  target_triple: string;
  download_path?: string | null;
  sha256?: string | null;
  source_commit?: string | null;
}

export interface AdapterReleaseRecord {
  version: string;
  target_triple: string;
  filename: string;
  sha256: string;
  size_bytes: number;
  source_commit?: string | null;
  notes?: string | null;
  uploaded_by: string;
  uploaded_at: number;
  download_path: string;
}

export interface TargetReleaseCatalog {
  target_triple: string;
  latest_version: string;
  releases: AdapterReleaseRecord[];
}

export interface SourceReleaseAnnouncement {
  version: string;
  source_commit?: string | null;
  notes?: string | null;
  announced_by: string;
  announced_at: number;
}

export interface NodeUpgradeRecord {
  node_id: string;
  state: string;
  from_version?: string | null;
  to_version?: string | null;
  method?: string | null;
  command_id?: string | null;
  detail?: string | null;
  updated_at: number;
}

export interface NodeFleetReleaseView {
  node_id: string;
  connected: boolean;
  lifecycle_state: number;
  adapter_version: string;
  target_triple: string;
  upgrade_capable: boolean;
  source_repo_dir?: string | null;
  host_name?: string | null;
  last_seen_ts: number;
  policy: AdapterPolicy;
  latest_release?: AdapterReleaseHint | null;
  upgrade_available: boolean;
  upgrade_status?: NodeUpgradeRecord | null;
}

export interface AdapterManifestView {
  targets: TargetReleaseCatalog[];
  source_release?: SourceReleaseAnnouncement | null;
  nodes: NodeFleetReleaseView[];
}

export interface UpgradeDispatchOutcome {
  node_id: string;
  dispatched: boolean;
  command_id?: string | null;
  target_version?: string | null;
  method: string;
  reason: string;
}

export type ApprovalAutoMode = 'advisory_only' | 'auto_allow_low_risk' | 'auto_allow_all';

export interface AuthMeView {
  id: string;
  role: number;
  read_only_observer: boolean;
  is_guest: boolean;
  pass_id?: string | null;
  expires_at?: number | null;
}

export interface AccessPassView {
  pass_id: string;
  kind: 'observer' | 'guest';
  label: string;
  principal_id: string;
  token_hint: string;
  one_time_invite: boolean;
  invite_hint: string;
  claimed: boolean;
  claimed_at?: number | null;
  ttl_hours: number;
  issued_at: number;
  expires_at?: number | null;
  expired: boolean;
  revoked: boolean;
  status: string;
  allowed_space_id: string;
  max_turns_per_hour: number;
  turns_used_this_hour: number;
  max_daily_tokens: number;
  allowed_tools: string[];
}

export interface RenewalRequestView {
  renewal_id: string;
  pass_id: string;
  principal_id: string;
  label: string;
  requested_extend_hours: number;
  reason: string;
  contact?: string | null;
  status: string;
  created_at: number;
  resolved_at?: number | null;
  resolved_by?: string | null;
  approved_extend_hours?: number | null;
  note?: string | null;
}

export interface DecisionConfigView {
  enabled: boolean;
  endpoint_url: string;
  model: string;
  has_api_key: boolean;
  timeout_ms: number;
  min_confidence: number;
  enable_inbound_routing: boolean;
  enable_handoff_supervision: boolean;
  enable_approval_triage: boolean;
  enable_subtask_matching: boolean;
  enable_memory_admission: boolean;
  approval_auto_mode: ApprovalAutoMode;
}

export interface DecisionConfigPatch {
  enabled?: boolean;
  endpoint_url?: string;
  model?: string;
  api_key?: string;
  clear_api_key?: boolean;
  timeout_ms?: number;
  min_confidence?: number;
  enable_inbound_routing?: boolean;
  enable_handoff_supervision?: boolean;
  enable_approval_triage?: boolean;
  enable_subtask_matching?: boolean;
  enable_memory_admission?: boolean;
  approval_auto_mode?: ApprovalAutoMode;
}

export interface DecisionAuditEntry {
  id: string;
  ts: number;
  decision_point: string;
  model: string;
  latency_ms: number;
  used_jev: boolean;
  fallback_reason?: string | null;
  summary: string;
  answers?: Record<string, unknown> | null;
}

export interface DecisionTestOutcome {
  ok: boolean;
  endpoint_url: string;
  model: string;
  latency_ms: number;
  answers?: Record<string, unknown> | null;
  usage?: Record<string, unknown> | null;
  error?: string | null;
}

export class KhoraApiError extends Error {
  public readonly status: number;
  public readonly errCode?: number;

  constructor(status: number, errCode?: number, fallback?: string) {
    const label =
      errCode !== undefined
        ? `${lookupEntry(ERR_CODE_DICT, errCode).label} (${errCode})`
        : fallback || `HTTP ${status}`;
    super(label);
    this.status = status;
    this.errCode = errCode;
  }
}

export function normalizeBaseUrl(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, '');
  return trimmed || 'http://127.0.0.1:18790';
}

export function toWsBaseUrl(httpBaseUrl: string): string {
  const normalized = normalizeBaseUrl(httpBaseUrl);
  if (normalized.startsWith('https://')) {
    return 'wss://' + normalized.slice('https://'.length);
  }
  if (normalized.startsWith('http://')) {
    return 'ws://' + normalized.slice('http://'.length);
  }
  return normalized;
}

export class KhoraRestClient {
  private readonly baseUrl: string;
  private readonly token: string;

  constructor(baseUrl: string, token: string) {
    this.baseUrl = normalizeBaseUrl(baseUrl);
    this.token = token.trim();
  }

  private async request<T>(path: string, init: RequestInit = {}, auth = true): Promise<T> {
    const headers: Record<string, string> = {};
    if (auth && this.token) {
      headers['Authorization'] = `Bearer ${this.token}`;
    }
    if (init.body !== undefined) {
      headers['Content-Type'] = 'application/json';
    }
    const resp = await fetch(`${this.baseUrl}${path}`, {
      ...init,
      headers: { ...headers, ...(init.headers as Record<string, string> | undefined) },
    });

    if (!resp.ok) {
      let errCode: number | undefined;
      try {
        const body = (await resp.json()) as { err_code?: number };
        if (typeof body.err_code === 'number') {
          errCode = body.err_code;
        }
      } catch {
        // ignore non-json body
      }
      throw new KhoraApiError(resp.status, errCode, resp.statusText);
    }
    if (resp.status === 204) {
      return undefined as T;
    }
    const text = await resp.text();
    if (!text) {
      return undefined as T;
    }
    return JSON.parse(text) as T;
  }

  async probeSpec(): Promise<ProtocolSpec> {
    return this.request<ProtocolSpec>('/v1/spec', { method: 'GET' }, false);
  }

  async listNodes(): Promise<NodeMeta[]> {
    return this.request<NodeMeta[]>('/v1/nodes', { method: 'GET' });
  }

  async provisionNode(req: ProvisionNodeRequest): Promise<ProvisionNodeResponse> {
    return this.request<ProvisionNodeResponse>('/v1/nodes/provision', {
      method: 'POST',
      body: JSON.stringify(req),
    });
  }

  async listNodeRecords(
    nodeId: string,
    opts?: {
      spaceId?: string;
      ops?: number[];
      beforeSeq?: number;
      limit?: number;
    },
  ): Promise<NodeRecordsResponse> {
    const qs = new URLSearchParams();
    if (opts?.spaceId) qs.set('space_id', opts.spaceId);
    if (opts?.ops && opts.ops.length > 0) qs.set('ops', opts.ops.join(','));
    if (opts?.beforeSeq !== undefined && Number.isFinite(opts.beforeSeq)) {
      qs.set('before_seq', String(opts.beforeSeq));
    }
    if (opts?.limit !== undefined && Number.isFinite(opts.limit)) {
      qs.set('limit', String(opts.limit));
    }
    const query = qs.toString();
    try {
      const res = await this.request<NodeRecordsResponse>(
        `/v1/nodes/${encodeURIComponent(nodeId)}/records${query ? `?${query}` : ''}`,
        { method: 'GET' },
      );
      if (!res || !Array.isArray(res.records)) {
        return { node_id: nodeId, records: [], has_more: false, next_before_seq: null };
      }
      return res;
    } catch (err) {
      if (err instanceof KhoraApiError && (err.status === 404 || err.status === 405 || err.status === 501)) {
        return { node_id: nodeId, records: [], has_more: false, next_before_seq: null };
      }
      throw err;
    }
  }

  async listSpaces(): Promise<Space[]> {
    return this.request<Space[]>('/v1/spaces', { method: 'GET' });
  }

  async createSpace(space: Space): Promise<Space> {
    return this.request<Space>('/v1/spaces', {
      method: 'POST',
      body: JSON.stringify(space),
    });
  }

  async joinSpace(spaceId: string, nodeId: string): Promise<void> {
    await this.request(
      `/v1/spaces/${encodeURIComponent(spaceId)}/members/${encodeURIComponent(nodeId)}`,
      { method: 'POST' },
    );
  }

  async leaveSpace(spaceId: string, nodeId: string): Promise<void> {
    await this.request(
      `/v1/spaces/${encodeURIComponent(spaceId)}/members/${encodeURIComponent(nodeId)}`,
      { method: 'DELETE' },
    );
  }

  async patchNodeMeta(nodeId: string, patch: NodeMetaPatchPayload): Promise<NodeMeta> {
    return this.request<NodeMeta>(`/v1/nodes/${encodeURIComponent(nodeId)}/meta`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    });
  }

  async offboardNode(nodeId: string, req: OffboardReqPayload): Promise<OffboardResPayload> {
    return this.request<OffboardResPayload>(`/v1/nodes/${encodeURIComponent(nodeId)}/offboard`, {
      method: 'POST',
      body: JSON.stringify(req),
    });
  }

  async updateNodeMetric(nodeId: string, metricId: string, value: number): Promise<MetricDeltaPayload> {
    return this.request<MetricDeltaPayload>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/metrics/${encodeURIComponent(metricId)}`,
      {
        method: 'POST',
        body: JSON.stringify({ value }),
      },
    );
  }

  async listMemoryCards(params?: {
    scope?: MemScope;
    ownerId?: string;
    includeCold?: boolean;
  }): Promise<MemoryCard[]> {
    const qs = new URLSearchParams();
    if (params?.scope !== undefined) qs.set('scope', String(params.scope));
    if (params?.ownerId) qs.set('owner_id', params.ownerId);
    if (params?.includeCold) qs.set('include_cold', 'true');
    const query = qs.toString();
    const res = await this.request<MemSearchResPayload>(
      `/v1/memory/cards${query ? `?${query}` : ''}`,
      { method: 'GET' },
    );
    return res.cards;
  }

  async patchMemoryCard(cardId: string, patch: MemCardPatchPayload): Promise<MemoryCard> {
    return this.request<MemoryCard>(`/v1/memory/cards/${encodeURIComponent(cardId)}`, {
      method: 'PATCH',
      body: JSON.stringify(patch),
    });
  }

  async deleteMemoryCard(cardId: string): Promise<void> {
    await this.request(`/v1/memory/cards/${encodeURIComponent(cardId)}`, {
      method: 'DELETE',
    });
  }

  async listProposals(): Promise<EvolutionProposal[]> {
    return this.request<EvolutionProposal[]>('/v1/evolution/proposals', { method: 'GET' });
  }

  async proposeEvolution(nodeId: string, autoApply = true): Promise<EvolutionProposal> {
    return this.request<EvolutionProposal>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/evolution/propose`,
      {
        method: 'POST',
        body: JSON.stringify({ auto_apply: autoApply }),
      },
    );
  }

  async resolveProposal(proposalId: string, decision: 0 | 1): Promise<EvolutionProposal> {
    return this.request<EvolutionProposal>(
      `/v1/evolution/proposals/${encodeURIComponent(proposalId)}`,
      {
        method: 'POST',
        body: JSON.stringify({ decision }),
      },
    );
  }

  async rollbackEvolutionProposal(proposalId: string): Promise<EvolutionProposal> {
    return this.request<EvolutionProposal>(
      `/v1/evolution/proposals/${encodeURIComponent(proposalId)}/rollback`,
      { method: 'POST' },
    );
  }

  async deleteProposal(proposalId: string): Promise<void> {
    await this.request(`/v1/evolution/proposals/${encodeURIComponent(proposalId)}`, {
      method: 'DELETE',
    });
  }

  async triggerNodeReflection(
    nodeId: string,
    triggerReason = 'manual_reflection',
    context?: Record<string, unknown>,
  ): Promise<{ ok: boolean; node_id: string; trigger_reason: string; dispatched: boolean }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/reflect`, {
      method: 'POST',
      body: JSON.stringify({
        trigger_reason: triggerReason,
        ...(context ? { context } : {}),
      }),
    });
  }

  async getWorldGuardrails(): Promise<{
    autonomy_paused: boolean;
    require_independent_verify?: boolean;
    strict_sleep_guard?: boolean;
    daily_cost_soft_usd?: number;
    daily_cost_hard_usd?: number;
    daily_cost_soft_exceeded?: boolean;
    daily_cost_hard_exceeded?: boolean;
    utc_day: number;
    total_in_tokens?: number;
    total_cached_tokens?: number;
    total_out_tokens?: number;
    total_spent_tokens?: number;
    total_turns?: number;
    total_cost_usd?: number;
    nodes: Array<{
      node_id: string;
      lifecycle_state: number;
      daily_in_tokens?: number;
      daily_uncached_in_tokens?: number;
      daily_cached_tokens?: number;
      daily_out_tokens?: number;
      daily_spent_tokens: number;
      daily_turns?: number;
      avg_latency_ms?: number;
      estimated_cost_usd?: number;
      pricing_configured?: boolean;
      token_budget_daily: number;
      budget_pct: number;
      budget_over_cap?: boolean;
      budget_overridden_today?: boolean;
      budget_exhausted: boolean;
      world_perception_enabled: boolean;
    }>;
    sensory_llm_dispatch?: boolean;
  }> {
    return this.request('/v1/world/guardrails', { method: 'GET' });
  }

  async setWorldGuardrails(patch: {
    autonomy_paused?: boolean;
    require_independent_verify?: boolean;
    sensory_llm_dispatch?: boolean;
    strict_sleep_guard?: boolean;
    daily_cost_soft_usd?: number;
    daily_cost_hard_usd?: number;
  }): Promise<{
    autonomy_paused: boolean;
    require_independent_verify?: boolean;
    sensory_llm_dispatch?: boolean;
    strict_sleep_guard?: boolean;
    daily_cost_soft_usd?: number;
    daily_cost_hard_usd?: number;
    daily_cost_soft_exceeded?: boolean;
    daily_cost_hard_exceeded?: boolean;
    utc_day: number;
    total_in_tokens?: number;
    total_cached_tokens?: number;
    total_out_tokens?: number;
    total_spent_tokens?: number;
    total_turns?: number;
    total_cost_usd?: number;
    nodes: Array<{
      node_id: string;
      lifecycle_state: number;
      daily_in_tokens?: number;
      daily_uncached_in_tokens?: number;
      daily_cached_tokens?: number;
      daily_out_tokens?: number;
      daily_spent_tokens: number;
      daily_turns?: number;
      avg_latency_ms?: number;
      estimated_cost_usd?: number;
      pricing_configured?: boolean;
      token_budget_daily: number;
      budget_pct: number;
      budget_over_cap?: boolean;
      budget_overridden_today?: boolean;
      budget_exhausted: boolean;
      world_perception_enabled: boolean;
    }>;
  }> {
    return this.request('/v1/world/guardrails', {
      method: 'POST',
      body: JSON.stringify(patch),
    });
  }

  async setNodeBudgetOverride(
    nodeId: string,
    bypassed = true,
  ): Promise<{
    ok: boolean;
    node_id: string;
    budget_overridden_today: boolean;
    guardrails: Awaited<ReturnType<KhoraRestClient['getWorldGuardrails']>>;
  }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/budget-override`, {
      method: 'POST',
      body: JSON.stringify({ bypassed }),
    });
  }

  async setNodeDispatchWeight(
    nodeId: string,
    dispatchWeight: number,
  ): Promise<{
    ok: boolean;
    node_id: string;
    dispatch_weight: number;
    guardrails: Awaited<ReturnType<KhoraRestClient['getWorldGuardrails']>>;
  }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/dispatch-weight`, {
      method: 'PUT',
      body: JSON.stringify({ dispatch_weight: Math.max(0, Math.min(200, Math.round(dispatchWeight))) }),
    });
  }

  async getWorldUsage(params: {
    granularity: 'hour' | 'day';
    count: number;
    tzOffsetMin?: number;
  }): Promise<import('./worldSkins').WorldUsageTimeseries> {
    const tz =
      typeof params.tzOffsetMin === 'number'
        ? params.tzOffsetMin
        : -new Date().getTimezoneOffset();
    const qs = new URLSearchParams({
      granularity: params.granularity,
      count: String(params.count),
      tz_offset_min: String(tz),
    });
    return this.request(`/v1/world/usage?${qs.toString()}`, {
      method: 'GET',
    });
  }

  async setAutonomyPaused(autonomyPaused: boolean) {
    return this.setWorldGuardrails({ autonomy_paused: autonomyPaused });
  }

  async listApprovals(): Promise<ApprovalPendingPayload[]> {
    return this.request<ApprovalPendingPayload[]>('/v1/approvals', { method: 'GET' });
  }

  async resolveApproval(approvalId: string, decision: ApprovalDecision): Promise<void> {
    await this.request(`/v1/approvals/${encodeURIComponent(approvalId)}`, {
      method: 'POST',
      body: JSON.stringify({ decision }),
    });
  }

  async listFlows(spaceId?: string): Promise<FlowEdge[]> {
    const qs = spaceId ? `?space_id=${encodeURIComponent(spaceId)}` : '';
    return this.request<FlowEdge[]>(`/v1/flows${qs}`, { method: 'GET' });
  }

  async createFlow(edge: FlowEdge): Promise<FlowEdge> {
    return this.request<FlowEdge>('/v1/flows', {
      method: 'POST',
      body: JSON.stringify(edge),
    });
  }

  async deleteFlow(flowId: string): Promise<void> {
    await this.request(`/v1/flows/${encodeURIComponent(flowId)}`, {
      method: 'DELETE',
    });
  }

  // Per-Node 3-Tier Security Policy (`/v1/nodes/{node_id}/security`)
  async getNodeSecurity(nodeId: string): Promise<SecurityPolicy> {
    return this.request<SecurityPolicy>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/security`,
      { method: 'GET' },
    );
  }

  async putNodeSecurity(nodeId: string, policy: SecurityPolicy): Promise<SecurityPolicy> {
    return this.request<SecurityPolicy>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/security`,
      {
        method: 'PUT',
        body: JSON.stringify(policy),
      },
    );
  }

  // Per-Node Pure Pricing Rate Card (`/v1/nodes/{node_id}/pricing`)
  async getNodePricing(nodeId: string): Promise<NodePricing> {
    return this.request<NodePricing>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/pricing`,
      { method: 'GET' },
    );
  }

  async putNodePricing(nodeId: string, pricing: NodePricing): Promise<NodePricing> {
    return this.request<NodePricing>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/pricing`,
      {
        method: 'PUT',
        body: JSON.stringify(pricing),
      },
    );
  }

  // World Clock Scheduled Tasks (`/v1/schedules`)
  async listScheduledTasks(): Promise<ScheduledTask[]> {
    return this.request<ScheduledTask[]>('/v1/schedules', { method: 'GET' });
  }

  async createScheduledTask(body: CreateScheduledTaskBody): Promise<ScheduledTask> {
    return this.request<ScheduledTask>('/v1/schedules', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async patchScheduledTask(taskId: string, body: PatchScheduledTaskBody): Promise<ScheduledTask> {
    return this.request<ScheduledTask>(`/v1/schedules/${encodeURIComponent(taskId)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    });
  }

  async cancelScheduledTask(taskId: string): Promise<void> {
    await this.request(`/v1/schedules/${encodeURIComponent(taskId)}`, {
      method: 'DELETE',
    });
  }

  async wakeNode(nodeId: string): Promise<NodeMeta> {
    return this.request<NodeMeta>(`/v1/nodes/${encodeURIComponent(nodeId)}/wake`, {
      method: 'POST',
    });
  }

  async recoverNode(nodeId: string): Promise<NodeMeta> {
    return this.request<NodeMeta>(`/v1/nodes/${encodeURIComponent(nodeId)}/recover`, {
      method: 'POST',
    });
  }

  async cancelNodeTurn(
    nodeId: string,
    body?: { reason?: string; reset_subtask?: boolean },
  ): Promise<{ ok: boolean; node_id: string; cancelled_turn_ids: string[]; dispatched_count: number }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/cancel-turn`, {
      method: 'POST',
      body: JSON.stringify(body ?? { reset_subtask: true }),
    });
  }

  async drainNode(
    nodeId: string,
    body?: { reason?: string; deadline_sec?: number },
  ): Promise<{
    ok: boolean;
    drain: { node_id: string; draining: boolean; reason: string; deadline_ts: number };
    reassigned_subtask_ids: string[];
    reassigned_verification_ids: string[];
    active_subtask_ids: string[];
    handover_signal_dispatched: boolean;
    immediately_drained: boolean;
    dispatched_count: number;
  }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/drain`, {
      method: 'POST',
      body: JSON.stringify(body ?? { reason: 'leaving_office' }),
    });
  }

  async undrainNode(
    nodeId: string,
  ): Promise<{ ok: boolean; node_id: string; dispatched_count: number }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/undrain`, {
      method: 'POST',
    });
  }

  async sendClientInputHttp(
    spaceId: string,
    targetNodeId: string | undefined,
    content: string,
    inputType = 0,
  ): Promise<{ turn_id?: string; node_id?: string; space_id?: string; status_code: number }> {
    return this.request('/v1/input', {
      method: 'POST',
      body: JSON.stringify({
        space_id: spaceId,
        ...(targetNodeId ? { target_node_id: targetNodeId } : {}),
        input_type: inputType,
        content,
      }),
    });
  }

  async startNewSession(
    spaceId?: string,
    nodeId?: string,
  ): Promise<{ ok: boolean; space_id: string; node_id?: string | null; reset_nodes: string[] }> {
    return this.request('/v1/sessions/new', {
      method: 'POST',
      body: JSON.stringify({
        ...(spaceId ? { space_id: spaceId } : {}),
        ...(nodeId ? { node_id: nodeId } : {}),
      }),
    });
  }

  // Unified Media & Attachment Capability (`/v1/files`)
  async uploadMediaFile(
    file: File | Blob,
    opts?: {
      filename?: string;
      kind?: 'image' | 'sticker' | 'file' | 'audio' | 'video';
      sourceChannel?: string;
    },
  ): Promise<MediaRecord> {
    const filename =
      opts?.filename || (file instanceof File ? file.name : '') || 'attachment.bin';
    const qs = new URLSearchParams();
    if (filename) qs.set('filename', filename);
    if (opts?.kind) qs.set('kind', opts.kind);
    if (opts?.sourceChannel) qs.set('source_channel', opts.sourceChannel);
    const url = `${this.baseUrl}/v1/files?${qs.toString()}`;
    const headers: Record<string, string> = {
      'Content-Type': file.type || 'application/octet-stream',
    };
    if (this.token) {
      headers.Authorization = `Bearer ${this.token}`;
    }
    const resp = await fetch(url, {
      method: 'POST',
      headers,
      body: file,
    });
    const text = await resp.text();
    if (!resp.ok) {
      throw new Error(`HTTP ${resp.status}: ${text.slice(0, 180)}`);
    }
    return JSON.parse(text) as MediaRecord;
  }

  async listMediaFiles(kind?: string, limit = 50): Promise<{ files: MediaRecord[] }> {
    const qs = new URLSearchParams();
    if (kind) qs.set('kind', kind);
    if (limit) qs.set('limit', String(limit));
    return this.request<{ files: MediaRecord[] }>(`/v1/files?${qs.toString()}`, {
      method: 'GET',
    });
  }

  buildMediaUrl(downloadPath: string): string {
    const cleanPath = downloadPath.startsWith('/') ? downloadPath : `/${downloadPath}`;
    const sep = cleanPath.includes('?') ? '&' : '?';
    return this.token
      ? `${this.baseUrl}${cleanPath}${sep}token=${encodeURIComponent(this.token)}`
      : `${this.baseUrl}${cleanPath}`;
  }

  // Peer Relation Impressions (`/v1/nodes/{node_id}/relations`)
  async listNodeRelations(nodeId: string): Promise<RelationImpression[]> {
    return this.request<RelationImpression[]>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/relations`,
      { method: 'GET' },
    );
  }

  async upsertNodeRelation(
    nodeId: string,
    targetNodeId: string,
    body: RelationUpsertBody,
  ): Promise<RelationImpression> {
    return this.request<RelationImpression>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/relations/${encodeURIComponent(targetNodeId)}`,
      {
        method: 'PUT',
        body: JSON.stringify(body),
      },
    );
  }

  async reflectNodeRelation(
    nodeId: string,
    targetNodeId: string,
    spaceId?: string,
    contextExcerpt?: string,
  ): Promise<{ relation: RelationImpression; dispatched: boolean }> {
    return this.request<{ relation: RelationImpression; dispatched: boolean }>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/relations/reflect`,
      {
        method: 'POST',
        body: JSON.stringify({
          target_node_id: targetNodeId,
          ...(spaceId ? { space_id: spaceId } : {}),
          ...(contextExcerpt ? { context_excerpt: contextExcerpt } : {}),
        }),
      },
    );
  }

  // Goal DAG Board (`/v1/goals`) & Long-Term Knowledge Distillation (`/v1/memory/distill`)
  async listGoals(spaceId?: string): Promise<GoalRecord[]> {
    const qs = spaceId ? `?space_id=${encodeURIComponent(spaceId)}` : '';
    return this.request<GoalRecord[]>(`/v1/goals${qs}`, { method: 'GET' });
  }

  async getGoalDetail(goalId: string): Promise<GoalWithSubtasks> {
    return this.request<GoalWithSubtasks>(`/v1/goals/${encodeURIComponent(goalId)}`, {
      method: 'GET',
    });
  }

  async createGoal(body: CreateGoalBody): Promise<GoalRecord> {
    return this.request<GoalRecord>('/v1/goals', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async createGoalSubtask(goalId: string, body: CreateSubtaskBody): Promise<SubtaskRecord> {
    return this.request<SubtaskRecord>(`/v1/goals/${encodeURIComponent(goalId)}/subtasks`, {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async advanceGoalBoard(goalId: string): Promise<GoalWithSubtasks> {
    return this.request<GoalWithSubtasks>(`/v1/goals/${encodeURIComponent(goalId)}/advance`, {
      method: 'POST',
    });
  }

  async distillKnowledge(req: DistillMemoryReq = {}): Promise<DistillMemoryOutcome> {
    return this.request<DistillMemoryOutcome>('/v1/memory/distill', {
      method: 'POST',
      body: JSON.stringify(req),
    });
  }

  async getMemorySyncStatus(): Promise<{
    nodes: Array<{
      node_id: string;
      last_sync_ts: number;
      sync_mode: string;
      source_host?: string | null;
      last_pushed: number;
      last_deduped: number;
      last_pulled: number;
      total_pushed: number;
      revoked_count: number;
    }>;
  }> {
    return this.request('/v1/memory/sync-status', { method: 'GET' });
  }

  // Generic Opaque External Document Store (`/v1/ext/{namespace}/{key}`)
  async getExtDoc<T = unknown>(namespace: string, key: string): Promise<ExtDocument<T>> {
    return this.request<ExtDocument<T>>(
      `/v1/ext/${encodeURIComponent(namespace)}/${encodeURIComponent(key)}`,
      { method: 'GET' },
    );
  }

  async putExtDoc<T = unknown>(
    namespace: string,
    key: string,
    data: T,
  ): Promise<ExtDocument<T>> {
    return this.request<ExtDocument<T>>(
      `/v1/ext/${encodeURIComponent(namespace)}/${encodeURIComponent(key)}`,
      {
        method: 'PUT',
        body: JSON.stringify({ data }),
      },
    );
  }

  async listExtDocs<T = unknown>(namespace: string): Promise<ExtDocument<T>[]> {
    return this.request<ExtDocument<T>[]>(
      `/v1/ext/${encodeURIComponent(namespace)}`,
      { method: 'GET' },
    );
  }

  async deleteExtDoc(namespace: string, key: string): Promise<void> {
    await this.request(
      `/v1/ext/${encodeURIComponent(namespace)}/${encodeURIComponent(key)}`,
      { method: 'DELETE' },
    );
  }

  // Objective 2D Spatial / World Stimulus Delivery (`/v1/world/stimulus`)
  async sendWorldStimulus(req: WorldStimulusRequest): Promise<WorldStimulusResponse | null> {
    try {
      return await this.request<WorldStimulusResponse>('/v1/world/stimulus', {
        method: 'POST',
        body: JSON.stringify(req),
      });
    } catch (err) {
      if (err instanceof KhoraApiError && (err.status === 404 || err.status === 405 || err.status === 501)) {
        return null;
      }
      return null;
    }
  }

  // Human/Client interaction with a declarative World Object (`/v1/world/objects/{id}/interact`)
  async interactWorldObject(
    objectId: string,
    body: {
      interaction: string;
      state_patch?: Record<string, unknown>;
      note?: string;
      actor_name?: string;
    },
  ): Promise<{ ok: boolean; object_id: string; state: Record<string, unknown>; note?: string | null }> {
    return this.request(`/v1/world/objects/${encodeURIComponent(objectId)}/interact`, {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  // 0-Token Causal World Digest & Local CLI Consumption Telemetry (`/v1/world/digest`)
  async getWorldDigest(hours = 24): Promise<import('./worldSkins').WorldDigestSnapshot> {
    return this.request(`/v1/world/digest?hours=${encodeURIComponent(String(hours))}`, {
      method: 'GET',
    });
  }

  // Trigger a declarative World Laws physics tick (`/v1/world/laws/tick`)
  async tickWorldLaws(
    force = true,
  ): Promise<{ ok: boolean; applied_laws: unknown[]; alerts_dispatched: number }> {
    return this.request('/v1/world/laws/tick', {
      method: 'POST',
      body: JSON.stringify({ force }),
    });
  }

  // One-sentence Goal auto-DAG planning (`/v1/goals/{goal_id}/plan`)
  async planGoal(
    goalId: string,
    plannerNodeId?: string,
  ): Promise<{ ok: boolean; goal_id: string; planner_node_id: string; turn_id: string }> {
    return this.request(`/v1/goals/${encodeURIComponent(goalId)}/plan`, {
      method: 'POST',
      body: JSON.stringify(plannerNodeId ? { planner_node_id: plannerNodeId } : {}),
    });
  }

  // Operator / Kanban subtask reassignment, reset-to-ready, and progress checkpoint (`/v1/subtasks/{id}`)
  async patchSubtask(
    subtaskId: string,
    body: {
      owner_node_id?: string;
      verifier_node_id?: string;
      reset_to_ready?: boolean;
      progress_pct?: number;
      stage_note?: string;
      force_status?: number;
      depends_on?: string[];
      required_caps?: string[];
      resource_locks?: string[];
      reasoning_effort?: number;
      result_summary?: string;
    },
  ): Promise<import('./types').SubtaskRecord> {
    return this.request(`/v1/subtasks/${encodeURIComponent(subtaskId)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    });
  }

  // Outbound Notification Webhooks (`/v1/world/webhooks`)
  async getWorldWebhooks(): Promise<{
    webhooks: Array<{
      id: string;
      label: string;
      url: string;
      format: string;
      events: string[];
      enabled: boolean;
      secret?: string;
    }>;
    console_url?: string;
    tz_offset_min?: number;
    templates?: Record<string, { title: string; body: string }>;
    labels?: Record<string, string>;
  }> {
    return this.request('/v1/world/webhooks', { method: 'GET' });
  }

  async putWorldWebhooks(
    webhooks: Array<{
      id: string;
      label: string;
      url: string;
      format: string;
      events: string[];
      enabled: boolean;
      secret?: string;
      bidirectional?: {
        enabled: boolean;
        client_id?: string;
        client_secret?: string;
        verification_token?: string | null;
        allowed_sender_ids?: string[];
        card_template_id?: string | null;
        streaming_enabled?: boolean;
      } | null;
    }>,
    render?: {
      console_url?: string;
      tz_offset_min?: number;
      templates?: Record<string, { title: string; body: string }>;
      labels?: Record<string, string>;
    },
  ): Promise<{
    webhooks: Array<{
      id: string;
      label: string;
      url: string;
      format: string;
      events: string[];
      enabled: boolean;
      secret?: string;
    }>;
  }> {
    return this.request('/v1/world/webhooks', {
      method: 'PUT',
      body: JSON.stringify({ webhooks, ...(render ?? {}) }),
    });
  }

  // Unified Pluggable Notification & Bidirectional IM Channels (`/v1/world/channels`)
  async getWorldChannels(): Promise<{
    providers: Array<{
      id: string;
      supports_outbound: boolean;
      supports_bidirectional: boolean;
      supports_streaming?: boolean;
      supports_media?: boolean;
      bidirectional_transport: string;
      client_id_hint?: string | null;
      client_secret_hint?: string | null;
      verification_token_hint?: string | null;
      card_template_hint?: string | null;
    }>;
    channels: Array<{
      id: string;
      label: string;
      url: string;
      format: string;
      events: string[];
      enabled: boolean;
      secret?: string;
      bidirectional?: {
        enabled: boolean;
        client_id?: string;
        client_secret?: string;
        has_client_secret?: boolean;
        verification_token?: string | null;
        allowed_sender_ids?: string[];
        card_template_id?: string | null;
        streaming_enabled?: boolean;
        last_chat_target?: string | null;
        last_chat_type?: string | null;
      } | null;
      status?: {
        channel_id: string;
        provider: string;
        enabled: boolean;
        connected: boolean;
        state: string;
        last_error?: string | null;
        last_connected_ts: number;
        messages_handled: number;
      } | null;
    }>;
    console_url?: string;
    tz_offset_min?: number;
    templates?: Record<string, { title: string; body: string }>;
    labels?: Record<string, string>;
    statuses?: Record<
      string,
      {
        channel_id: string;
        provider: string;
        enabled: boolean;
        connected: boolean;
        state: string;
        last_error?: string | null;
        last_connected_ts: number;
        messages_handled: number;
      }
    >;
  }> {
    return this.request('/v1/world/channels');
  }

  async putWorldChannels(body: {
    channels: Array<{
      id: string;
      label: string;
      url: string;
      format: string;
      events: string[];
      enabled: boolean;
      secret?: string;
      bidirectional?: {
        enabled: boolean;
        client_id?: string;
        client_secret?: string;
        verification_token?: string | null;
        allowed_sender_ids?: string[];
        card_template_id?: string | null;
        streaming_enabled?: boolean;
      } | null;
    }>;
    console_url?: string;
    tz_offset_min?: number;
    templates?: Record<string, { title: string; body: string }>;
    labels?: Record<string, string>;
  }): Promise<{
    providers: Array<{
      id: string;
      supports_outbound: boolean;
      supports_bidirectional: boolean;
      supports_streaming?: boolean;
      supports_media?: boolean;
      bidirectional_transport: string;
      client_id_hint?: string | null;
      client_secret_hint?: string | null;
      verification_token_hint?: string | null;
      card_template_hint?: string | null;
    }>;
    channels: Array<{
      id: string;
      label: string;
      url: string;
      format: string;
      events: string[];
      enabled: boolean;
      secret?: string;
      bidirectional?: {
        enabled: boolean;
        client_id?: string;
        has_client_secret?: boolean;
        verification_token?: string | null;
        allowed_sender_ids?: string[];
        card_template_id?: string | null;
        streaming_enabled?: boolean;
        last_chat_target?: string | null;
        last_chat_type?: string | null;
      } | null;
      status?: {
        channel_id: string;
        provider: string;
        enabled: boolean;
        connected: boolean;
        state: string;
        last_error?: string | null;
        last_connected_ts: number;
        messages_handled: number;
      } | null;
    }>;
    statuses?: Record<
      string,
      {
        channel_id: string;
        provider: string;
        enabled: boolean;
        connected: boolean;
        state: string;
        last_error?: string | null;
        last_connected_ts: number;
        messages_handled: number;
      }
    >;
  }> {
    return this.request('/v1/world/channels', {
      method: 'PUT',
      body: JSON.stringify(body),
    });
  }

  async postChannelInbound(body: {
    channel_id?: string;
    provider?: string;
    sender_id?: string;
    text: string;
    space_id?: string;
    target_node_id?: string;
  }): Promise<{
    ok: boolean;
    title: string;
    reply: string;
    command_kind: string;
  }> {
    return this.request('/v1/world/channels/inbound', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async getAdapterReleaseManifest(): Promise<AdapterManifestView> {
    return this.request<AdapterManifestView>('/v1/releases/adapter/manifest', {
      method: 'GET',
    });
  }

  async uploadAdapterRelease(
    file: Blob,
    opts: {
      version: string;
      target: string;
      filename?: string;
      source_commit?: string;
      notes?: string;
      auto_dispatch?: boolean;
    },
  ): Promise<{ ok: boolean; release: AdapterReleaseRecord; dispatches: UpgradeDispatchOutcome[] }> {
    const qs = new URLSearchParams();
    qs.set('version', opts.version.trim());
    qs.set('target', opts.target.trim());
    if (opts.filename?.trim()) qs.set('filename', opts.filename.trim());
    if (opts.source_commit?.trim()) qs.set('source_commit', opts.source_commit.trim());
    if (opts.notes?.trim()) qs.set('notes', opts.notes.trim());
    if (typeof opts.auto_dispatch === 'boolean') {
      qs.set('auto_dispatch', opts.auto_dispatch ? 'true' : 'false');
    }
    const resp = await fetch(`${this.baseUrl}/v1/releases/adapter?${qs.toString()}`, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${this.token}`,
        'Content-Type': 'application/octet-stream',
      },
      body: file,
    });
    if (!resp.ok) {
      const text = await resp.text().catch(() => '');
      throw new KhoraApiError(resp.status, 0, text || `HTTP ${resp.status}`);
    }
    return (await resp.json()) as {
      ok: boolean;
      release: AdapterReleaseRecord;
      dispatches: UpgradeDispatchOutcome[];
    };
  }

  async announceSourceRelease(body: {
    version: string;
    source_commit?: string;
    notes?: string;
    auto_dispatch?: boolean;
  }): Promise<{
    ok: boolean;
    source_release: SourceReleaseAnnouncement;
    dispatches: UpgradeDispatchOutcome[];
  }> {
    return this.request('/v1/releases/adapter/announce', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async getNodePolicy(nodeId: string): Promise<AdapterPolicy> {
    return this.request<AdapterPolicy>(`/v1/nodes/${encodeURIComponent(nodeId)}/policy`, {
      method: 'GET',
    });
  }

  async putNodePolicy(
    nodeId: string,
    policy: AdapterPolicy,
  ): Promise<{ ok: boolean; node_id: string; policy: AdapterPolicy; pushed_live: boolean }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/policy`, {
      method: 'PUT',
      body: JSON.stringify(policy),
    });
  }

  async triggerNodeUpgrade(nodeId: string, force = true): Promise<UpgradeDispatchOutcome> {
    return this.request<UpgradeDispatchOutcome>(
      `/v1/nodes/${encodeURIComponent(nodeId)}/upgrade`,
      {
        method: 'POST',
        body: JSON.stringify({ force }),
      },
    );
  }

  async triggerFleetUpgrade(
    force = true,
  ): Promise<{ ok: boolean; dispatches: UpgradeDispatchOutcome[] }> {
    return this.request('/v1/nodes/upgrade-all', {
      method: 'POST',
      body: JSON.stringify({ force }),
    });
  }

  async triggerNodeSyncNow(
    nodeId: string,
  ): Promise<{ ok: boolean; node_id: string; command_id: string }> {
    return this.request(`/v1/nodes/${encodeURIComponent(nodeId)}/sync-now`, {
      method: 'POST',
    });
  }

  async getWorldDecisionConfig(): Promise<DecisionConfigView> {
    return this.request<DecisionConfigView>('/v1/world/decision', {
      method: 'GET',
    });
  }

  async putWorldDecisionConfig(
    patch: DecisionConfigPatch,
  ): Promise<{ ok: boolean; config: DecisionConfigView }> {
    return this.request('/v1/world/decision', {
      method: 'PUT',
      body: JSON.stringify(patch),
    });
  }

  async testWorldDecision(override?: DecisionConfigPatch): Promise<DecisionTestOutcome> {
    return this.request<DecisionTestOutcome>('/v1/world/decision/test', {
      method: 'POST',
      body: JSON.stringify(override ?? {}),
    });
  }

  async getWorldDecisionAudit(): Promise<{ entries: DecisionAuditEntry[] }> {
    return this.request<{ entries: DecisionAuditEntry[] }>('/v1/world/decision/audit', {
      method: 'GET',
    });
  }

  async getAuthMe(): Promise<AuthMeView> {
    return this.request<AuthMeView>('/v1/auth/me', { method: 'GET' });
  }

  async listAccessPasses(): Promise<{ passes: AccessPassView[] }> {
    return this.request<{ passes: AccessPassView[] }>('/v1/access/passes', { method: 'GET' });
  }

  async createAccessPass(body: {
    kind: 'observer' | 'guest';
    label?: string;
    ttl_hours?: number;
    one_time_invite?: boolean;
    allowed_space_id?: string;
    max_turns_per_hour?: number;
    max_daily_tokens?: number;
  }): Promise<{
    ok: boolean;
    pass: AccessPassView;
    token?: string | null;
    invite_code?: string | null;
  }> {
    return this.request('/v1/access/passes', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async revokeAccessPass(passId: string): Promise<{ ok: boolean; pass: AccessPassView }> {
    return this.request(`/v1/access/passes/${encodeURIComponent(passId)}/revoke`, {
      method: 'POST',
    });
  }

  async deleteAccessPass(passId: string): Promise<{ ok: boolean; deleted: boolean; pass: AccessPassView }> {
    return this.request(`/v1/access/passes/${encodeURIComponent(passId)}`, {
      method: 'DELETE',
    });
  }

  async purgeInactiveAccessPasses(): Promise<{
    ok: boolean;
    report: { deleted_passes: number; deleted_renewals: number; purged_guest_nodes: number };
  }> {
    return this.request('/v1/access/passes/purge', {
      method: 'POST',
    });
  }

  async deleteGoal(goalId: string, force = false): Promise<{ ok: boolean; goal_id: string; deleted: boolean }> {
    const qs = force ? '?force=true' : '';
    return this.request(`/v1/goals/${encodeURIComponent(goalId)}${qs}`, {
      method: 'DELETE',
    });
  }

  async retryFailedSubtask(
    subtaskId: string,
    extraRetries = 1,
    note?: string,
  ): Promise<{ ok: boolean; dispatched: number }> {
    return this.request(`/v1/subtasks/${encodeURIComponent(subtaskId)}/retry`, {
      method: 'POST',
      body: JSON.stringify({ extra_retries: extraRetries, note }),
    });
  }

  async acceptSubtaskOverride(
    subtaskId: string,
    note?: string,
  ): Promise<{ ok: boolean; dispatched: number }> {
    return this.request(`/v1/subtasks/${encodeURIComponent(subtaskId)}/accept`, {
      method: 'POST',
      body: JSON.stringify({ note }),
    });
  }

  async continueSubtaskDecision(
    subtaskId: string,
    extraRounds = 2,
    directive?: string,
  ): Promise<{ ok: boolean; dispatched: number }> {
    return this.request(`/v1/subtasks/${encodeURIComponent(subtaskId)}/continue`, {
      method: 'POST',
      body: JSON.stringify({
        extra_rounds: extraRounds,
        directive: directive?.trim() ? directive.trim() : undefined,
      }),
    });
  }

  async dropSubtaskDecision(
    subtaskId: string,
    reason?: string,
  ): Promise<{ ok: boolean; dispatched: number }> {
    return this.request(`/v1/subtasks/${encodeURIComponent(subtaskId)}/drop`, {
      method: 'POST',
      body: JSON.stringify({ reason: reason?.trim() ? reason.trim() : undefined }),
    });
  }

  async getGoalBudget(goalId: string): Promise<{
    ok: boolean;
    budget: {
      goal_id: string;
      soft_usd: number;
      hard_usd: number;
      spent_usd: number;
      turns: number;
      soft_alerted: boolean;
      hard_paused: boolean;
    };
  }> {
    return this.request(`/v1/goals/${encodeURIComponent(goalId)}/budget`, { method: 'GET' });
  }

  async setGoalBudget(
    goalId: string,
    softUsd: number,
    hardUsd: number,
  ): Promise<{ ok: boolean; budget: Record<string, unknown> }> {
    return this.request(`/v1/goals/${encodeURIComponent(goalId)}/budget`, {
      method: 'PUT',
      body: JSON.stringify({ soft_usd: softUsd, hard_usd: hardUsd }),
    });
  }

  async getWorldStorage(): Promise<{
    ok: boolean;
    stats: {
      page_size: number;
      page_count: number;
      freelist_count: number;
      db_bytes: number;
      reclaimable_bytes: number;
      event_log_rows: number;
      event_log_bytes: number;
      memory_cards_rows: number;
      memory_synapses_rows: number;
      goals_rows: number;
      goal_subtasks_rows: number;
      ext_documents_rows: number;
      ext_documents_bytes: number;
      nodes_state_rows: number;
      evolution_proposals_rows: number;
      scheduled_tasks_rows: number;
      blob_files_count: number;
      blob_disk_bytes: number;
      top_ext_namespaces: Array<{ namespace: string; doc_count: number; total_bytes: number }>;
    };
    policy: {
      event_log_retention_days: number;
      event_log_max_rows: number;
      artifact_retention_days: number;
      resolved_proposal_retention_days: number;
      cold_memory_retention_days: number;
      inactive_pass_retention_days: number;
      event_payload_compact_days: number;
      offload_large_ext_docs: boolean;
      compact_wal: boolean;
    };
    last_report?: {
      ran_at: number;
      pruned_events: number;
      compacted_event_payloads: number;
      pruned_artifacts: number;
      pruned_proposals: number;
      pruned_cold_cards: number;
      pruned_orphan_synapses: number;
      pruned_orphan_sync_hashes: number;
      pruned_passes: number;
      pruned_renewals: number;
      purged_guest_nodes: number;
      offloaded_ext_docs: number;
      offloaded_ext_bytes: number;
      gc_orphan_blobs: number;
      vacuumed: boolean;
      db_bytes_before: number;
      db_bytes_after: number;
    } | null;
  }> {
    return this.request('/v1/world/storage', { method: 'GET' });
  }

  async updateWorldRetentionPolicy(policy: {
    event_log_retention_days: number;
    event_log_max_rows: number;
    artifact_retention_days: number;
    resolved_proposal_retention_days: number;
    cold_memory_retention_days: number;
    inactive_pass_retention_days: number;
    event_payload_compact_days: number;
    offload_large_ext_docs: boolean;
    compact_wal: boolean;
  }): Promise<{ ok: boolean; policy: Record<string, unknown> }> {
    return this.request('/v1/world/retention', {
      method: 'PUT',
      body: JSON.stringify(policy),
    });
  }

  async pruneWorldStorage(body: {
    vacuum?: boolean;
    purge_inactive_passes?: boolean;
  }): Promise<{
    ok: boolean;
    report: {
      ran_at: number;
      pruned_events: number;
      compacted_event_payloads: number;
      pruned_artifacts: number;
      pruned_proposals: number;
      pruned_cold_cards: number;
      pruned_orphan_synapses: number;
      pruned_orphan_sync_hashes: number;
      pruned_passes: number;
      pruned_renewals: number;
      purged_guest_nodes: number;
      offloaded_ext_docs: number;
      offloaded_ext_bytes: number;
      gc_orphan_blobs: number;
      vacuumed: boolean;
      db_bytes_before: number;
      db_bytes_after: number;
    };
  }> {
    return this.request('/v1/world/storage/prune', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async claimGuestInvite(body: {
    invite_code: string;
    display_name?: string;
    essence?: string;
  }): Promise<{
    ok: boolean;
    pass: AccessPassView;
    token: string;
    ws_node_path: string;
    mcp_path: string;
  }> {
    return this.request('/v1/access/claim', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async submitGuestRenewal(body: {
    token: string;
    requested_extend_hours?: number;
    reason?: string;
    contact?: string;
  }): Promise<{ ok: boolean; renewal: RenewalRequestView }> {
    return this.request('/v1/access/renew', {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async listAccessRenewals(): Promise<{ renewals: RenewalRequestView[] }> {
    return this.request<{ renewals: RenewalRequestView[] }>('/v1/access/renewals', {
      method: 'GET',
    });
  }

  async resolveAccessRenewal(
    renewalId: string,
    body: { approve: boolean; extend_hours?: number; note?: string },
  ): Promise<{ ok: boolean; renewal: RenewalRequestView; pass?: AccessPassView | null }> {
    return this.request(`/v1/access/renewals/${encodeURIComponent(renewalId)}`, {
      method: 'POST',
      body: JSON.stringify(body),
    });
  }

  async testWorldWebhooks(endpoint?: {
    id: string;
    label: string;
    url: string;
    format: string;
    events: string[];
    enabled: boolean;
    secret?: string;
  }): Promise<{
    ok: boolean;
    count: number;
    results: Array<{
      id: string;
      label: string;
      ok: boolean;
      status?: number;
      latency_ms: number;
      error?: string;
    }>;
  }> {
    return this.request('/v1/world/webhooks/test', {
      method: 'POST',
      body: JSON.stringify(endpoint ? { endpoint } : {}),
    });
  }
}

export class KhoraWsClient {
  private ws: WebSocket | null = null;
  private seq = 1;
  private closedManually = false;
  private reconnectTimer: number | null = null;
  private reconnectAttempt = 0;

  connect(
    baseUrl: string,
    token: string,
    handlers: {
      onOpen?: () => void;
      onClose?: (code: number, reason: string) => void;
      onError?: () => void;
      onEnvelope: (env: Envelope) => void;
    },
  ): void {
    this.disconnect();
    this.closedManually = false;
    this.reconnectAttempt = 0;

    const openSocket = () => {
      if (this.closedManually) return;
      const wsUrl = `${toWsBaseUrl(baseUrl)}/v1/ws/client?token=${encodeURIComponent(token.trim())}`;
      const socket = new WebSocket(wsUrl);
      this.ws = socket;
      let opened = false;

      socket.onopen = () => {
        if (this.ws !== socket) return;
        opened = true;
        this.reconnectAttempt = 0;
        handlers.onOpen?.();
      };
      socket.onmessage = (ev) => {
        if (this.ws !== socket) return;
        if (typeof ev.data !== 'string') return;
        try {
          const parsed = JSON.parse(ev.data) as Envelope;
          handlers.onEnvelope(parsed);
        } catch {
          // ignore malformed frame
        }
      };
      socket.onerror = () => {
        if (this.ws !== socket) return;
        handlers.onError?.();
      };
      socket.onclose = (ev) => {
        if (this.ws !== socket) return;
        this.ws = null;
        if (this.closedManually) return;
        if (opened || this.reconnectAttempt === 0) {
          handlers.onClose?.(ev.code, ev.reason);
        }
        // Auto-reconnect with bounded backoff (2s -> 4s -> 6s -> 10s) on external/VPN blips
        const delayMs = Math.min(10000, 2000 * Math.min(5, this.reconnectAttempt + 1));
        this.reconnectAttempt += 1;
        if (this.reconnectTimer !== null) {
          window.clearTimeout(this.reconnectTimer);
        }
        this.reconnectTimer = window.setTimeout(() => {
          this.reconnectTimer = null;
          openSocket();
        }, delayMs);
      };
    };

    openSocket();
  }

  isOpen(): boolean {
    return this.ws !== null && this.ws.readyState === WebSocket.OPEN;
  }

  sendEnvelope(op: number, payload: unknown): number | null {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
      return null;
    }
    const seq = this.seq++;
    const env: Envelope = {
      v: 1,
      op,
      seq,
      ts: Math.floor(Date.now() / 1000),
      p: payload,
    };
    this.ws.send(JSON.stringify(env));
    return seq;
  }

  sendClientInput(spaceId: string, targetNodeId: string | undefined, content: string): number | null {
    return this.sendEnvelope(201, {
      space_id: spaceId,
      ...(targetNodeId ? { target_node_id: targetNodeId } : {}),
      input_type: 0,
      content,
    });
  }

  sendApprovalDecision(approvalId: string, decision: ApprovalDecision): number | null {
    return this.sendEnvelope(209, {
      approval_id: approvalId,
      decision,
    });
  }

  sendMemWrite(payload: {
    mem_scope: MemScope;
    space_id?: string;
    summary: string;
    entity_ids?: string[];
    source_event_ids?: string[];
    importance?: number;
  }): number | null {
    return this.sendEnvelope(303, {
      mem_scope: payload.mem_scope,
      ...(payload.space_id ? { space_id: payload.space_id } : {}),
      summary: payload.summary,
      entity_ids: payload.entity_ids ?? [],
      source_event_ids: payload.source_event_ids ?? [],
      importance: payload.importance ?? 0.88,
    });
  }

  disconnect(): void {
    this.closedManually = true;
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      const old = this.ws;
      this.ws = null;
      old.onopen = null;
      old.onmessage = null;
      old.onerror = null;
      old.onclose = null;
      try {
        old.close();
      } catch {
        // ignore
      }
    }
  }
}
