import type { ShelterDocument, ShelterRoomKind } from './shelterSchema';

export type WorldSkinId = 'khora-studio-building' | 'starship-bridge' | 'pixel-town';

export interface WorldActionManifestEntry {
  id: string;
  aliases?: string[];
  label: string;
  allowed_zones?: string[];
  metric_deltas?: Record<string, number>;
}

export interface WorldObjectInteractionSpec {
  id: string;
  aliases?: string[];
  label: string;
  allowed_zones?: string[];
  state_patch?: Record<string, unknown>;
  state_deltas?: Record<string, number>;
  state_min?: number;
  state_max?: number;
  metric_deltas?: Record<string, number>;
}

export interface WorldObjectTemplate {
  id: string;
  label: string;
  icon: string;
  zoneKind: ShelterRoomKind;
  mutable?: boolean;
  state: Record<string, unknown>;
  interactions?: WorldObjectInteractionSpec[];
}

export interface WorldObjectLiveItem {
  id: string;
  label: string;
  icon?: string;
  zone_id?: string | null;
  mutable?: boolean;
  state: Record<string, unknown>;
  interactions?: WorldObjectInteractionSpec[];
  last_actor_id?: string;
  last_interaction?: string;
  last_note?: string;
  updated_at?: number;
}

export interface WorldSkillPlaybook {
  skill_id: string;
  title: string;
  trigger_when: string;
  steps: string[];
  pitfalls?: string[];
  verify_check?: string | null;
  scope?: string;
  space_id?: string | null;
  tags?: string[];
  author_node_id?: string;
  created_by?: string;
  last_updated_by?: string;
  contributors?: string[];
  updated_at?: number;
  recalled_count?: number;
  success_count?: number;
  failure_count?: number;
  win_rate?: number;
  status?: 'verified' | 'active' | 'needs_review' | string;
}

export interface WorldDigestNodeConsumption {
  node_id: string;
  lifecycle_state: number;
  in_tokens: number;
  cached_in_tokens: number;
  cache_hit_pct: number;
  out_tokens: number;
  spent_tokens: number;
  turns: number;
  avg_latency_ms: number;
  estimated_cost_usd: number;
  daily_spent_tokens: number;
  token_budget_daily: number;
  budget_pct: number;
  budget_over_cap?: boolean;
  budget_overridden_today?: boolean;
  budget_exhausted: boolean;
}

export interface UsageBucketMetrics {
  in_tokens: number;
  uncached_in_tokens: number;
  cached_in_tokens: number;
  cache_hit_pct: number;
  out_tokens: number;
  spent_tokens: number;
  turns: number;
  avg_latency_ms: number;
  estimated_cost_usd: number;
}

export interface WorldUsageBucket {
  bucket_start_ts: number;
  bucket_end_ts: number;
  total: UsageBucketMetrics;
  by_node: Record<string, UsageBucketMetrics>;
}

export interface WorldUsageNodeSummary {
  node_id: string;
  is_system_service?: boolean;
  lifecycle_state: number;
  active_model?: string | null;
  available_models?: string[];
  model_override?: string | null;
  reasoning_effort?: number;
  window_in_tokens: number;
  window_uncached_in_tokens: number;
  window_cached_in_tokens: number;
  window_cache_hit_pct: number;
  window_out_tokens: number;
  window_spent_tokens: number;
  window_turns: number;
  window_avg_latency_ms: number;
  window_cost_usd: number;
  daily_in_tokens: number;
  daily_uncached_in_tokens: number;
  daily_cached_tokens: number;
  daily_out_tokens: number;
  daily_spent_tokens: number;
  daily_turns: number;
  daily_avg_latency_ms: number;
  daily_cost_usd: number;
  inflight_turns?: number;
  inflight_in_tokens?: number;
  inflight_uncached_in_tokens?: number;
  inflight_cached_in_tokens?: number;
  inflight_out_tokens?: number;
  inflight_spent_tokens?: number;
  inflight_cost_usd?: number;
  pricing_configured: boolean;
  pricing?: {
    base_in_micros_per_1m: number;
    base_cached_in_micros_per_1m: number;
    base_out_micros_per_1m: number;
  };
  token_budget_daily: number;
  budget_pct: number;
  budget_over_cap: boolean;
  budget_overridden_today: boolean;
  budget_exhausted: boolean;
  dispatch_weight?: number;
}

export interface WorldUsageTurnRecord {
  ts: number;
  node_id: string;
  turn_id: string;
  space_id?: string | null;
  model?: string | null;
  model_recorded?: boolean;
  reasoning_effort?: number | null;
  in_tokens: number;
  uncached_in_tokens: number;
  cached_in_tokens: number;
  out_tokens: number;
  spent_tokens: number;
  latency_ms: number;
  estimated_cost_usd: number;
  status_code: number;
  unmetered_failure?: boolean;
}

export interface WorldUsageTimeseries {
  granularity: 'hour' | 'day';
  count: number;
  step_sec: number;
  tz_offset_min: number;
  now_ts: number;
  utc_day: number;
  window_start_ts: number;
  window_end_ts: number;
  totals: UsageBucketMetrics & {
    inflight_turns?: number;
    inflight_spent_tokens?: number;
    inflight_cost_usd?: number;
    exhausted_nodes_count: number;
    overridden_nodes_count: number;
  };
  nodes: WorldUsageNodeSummary[];
  buckets: WorldUsageBucket[];
  recent_turns?: WorldUsageTurnRecord[];
}

export interface WorldDigestHighlight {
  kind: string;
  event_id: string;
  actor_id: string;
  ts: number;
  summary: string;
  params?: Record<string, unknown> | null;
  detail?: string | null;
}

const ASCII_HIGHLIGHT_TOKENS = new Set([
  'world_interact',
  'artifact_put',
  'self_organize_assign',
  'world_law',
  'world_law_tick',
  'late_bind_verifier',
  'goal_auto_plan',
  'persona_evolution',
  'turn_completed',
  'subtask_progress',
  'inner_thought',
]);

const DIGEST_HIGHLIGHT_KIND_LABELS: Record<string, string> = {
  turn_completed: '💬 对话与工作',
  subtask_progress: '📌 进度汇报',
  subtask_yield: '⏸️ 挂起等待',
  subtask_wake: '⏰ 唤醒续办',
  inner_thought: '💭 内心独白',
  world_interact: '物件交互',
  artifact_put: '产物交付',
  self_organize_assign: '自组织派单',
  world_law: '动力学法则',
  late_bind_verifier: '补派验收',
  goal_auto_plan: '目标拆解',
  persona_evolution: '人设演化',
};

export function formatDigestHighlightKindLabel(kind: string): string {
  return DIGEST_HIGHLIGHT_KIND_LABELS[kind] ?? kind;
}

function readParamString(
  params: Record<string, unknown> | null | undefined,
  key: string,
  fallback = '',
): string {
  const val = params?.[key];
  return typeof val === 'string' && val.length > 0 ? val : fallback;
}

function readParamNumber(
  params: Record<string, unknown> | null | undefined,
  key: string,
  fallback = 0,
): number {
  const val = params?.[key];
  return typeof val === 'number' && Number.isFinite(val) ? val : fallback;
}

/**
 * Presentation-layer Chinese renderer for Khora Digest `recent_highlights`.
 * Rust core emits pure ASCII machine tokens (`kind` / `summary`) + structured `params`
 * per ADR-002; Console owns localized display rendering with graceful fallback.
 */
export function formatDigestHighlightSummary(h: WorldDigestHighlight): string {
  const p = h.params;
  if (!p && h.summary && !ASCII_HIGHLIGHT_TOKENS.has(h.summary)) {
    return h.summary;
  }
  switch (h.kind) {
    case 'world_interact': {
      const actor = readParamString(p, 'actor_id', h.actor_id || '?');
      const label = readParamString(p, 'object_label', '共享物件');
      const interaction = readParamString(p, 'interaction', 'interact');
      return `${actor} 与「${label}」交互 (${interaction})`;
    }
    case 'artifact_put': {
      const actor = h.actor_id || '?';
      const title = readParamString(p, 'title', readParamString(p, 'artifact_id', 'artifact'));
      const ver = readParamNumber(p, 'version', 1);
      return `${actor} 交付了共享产物「${title}」(v${ver})`;
    }
    case 'self_organize_assign': {
      const owner = readParamString(p, 'owner_node_id', h.actor_id || '?');
      const stId = readParamString(p, 'subtask_id');
      return stId ? `引擎自组织派单：${owner} 认领子任务 ${stId}` : `引擎自组织派单：${owner} 认领子任务`;
    }
    case 'world_law': {
      const laws = readParamNumber(p, 'applied_laws', 0);
      return `世界动力学法则 Tick 推进了 ${laws} 条法则`;
    }
    case 'late_bind_verifier': {
      const verifier = readParamString(p, 'verifier_node_id', h.actor_id || '?');
      const owner = readParamString(p, 'owner_node_id', '?');
      const stId = readParamString(p, 'subtask_id');
      return stId
        ? `防自审守卫补派独立验收：${verifier} 复核 ${owner} 的 ${stId}`
        : `防自审守卫补派独立验收：${verifier} 复核 ${owner}`;
    }
    case 'goal_auto_plan': {
      const planner = readParamString(p, 'planner_node_id', h.actor_id || '?');
      return `一句话目标自动拆解：派发 ${planner} 规划 DAG`;
    }
    case 'persona_evolution': {
      const actor = readParamString(p, 'actor_id', h.actor_id || '?');
      const ver = readParamNumber(p, 'meta_version', 0);
      return `${actor} 完成了自主人设演化 (v${ver})`;
    }
    case 'turn_completed': {
      const actor = readParamString(p, 'actor_id', h.actor_id || '?');
      const sp = readParamString(p, 'space_id');
      return sp ? `${actor} 在 ${sp} 完成了一轮回复/执行` : `${actor} 完成了一轮回复/执行`;
    }
    case 'subtask_progress': {
      const actor = h.actor_id || '?';
      const stId = readParamString(p, 'subtask_id');
      return stId ? `${actor} 上报了 ${stId} 阶段进度` : `${actor} 上报了任务进展`;
    }
    case 'subtask_yield': {
      const actor = h.actor_id || '?';
      const stId = readParamString(p, 'subtask_id');
      const reason = readParamString(p, 'wait_reason');
      return stId
        ? `${actor} 挂起 ${stId} 让出调度${reason ? `（${reason}）` : ''}`
        : `${actor} 挂起任务等待外部完成`;
    }
    case 'subtask_wake': {
      const stId = readParamString(p, 'subtask_id');
      const owner = readParamString(p, 'owner_node_id', h.actor_id || '?');
      return stId ? `唤醒 ${owner} 续办子任务 ${stId}` : `唤醒 ${owner} 续办挂起任务`;
    }
    case 'inner_thought': {
      const actor = h.actor_id || '?';
      return `${actor} 记录了一条内心独白`;
    }
    default:
      return h.summary || h.kind;
  }
}

export interface WorldDigestSnapshot {
  window_hours: number;
  generated_at: number;
  autonomy_paused: boolean;
  goals: {
    active: number;
    completed: number;
    failed: number;
    items: Array<{
      goal_id: string;
      space_id: string;
      objective: string;
      acceptance_criteria?: string | null;
      status: number;
      subtask_total: number;
      subtask_done: number;
      updated_at: number;
    }>;
  };
  consumption: {
    total_in_tokens: number;
    total_cached_tokens: number;
    total_out_tokens: number;
    total_spent_tokens: number;
    total_turns: number;
    total_cost_usd: number;
    by_node: WorldDigestNodeConsumption[];
  };
  skills: {
    total: number;
    verified: number;
    needs_review: number;
    items: WorldSkillPlaybook[];
  };
  stats: {
    object_mutations: number;
    evolutions: number;
    artifacts?: number;
  };
  recent_highlights: WorldDigestHighlight[];
}

export interface WorldSkinVisualTheme {
  accent: string;
  roofBg: string;
  buildingBorder: string;
  slabBg: string;
  canvasTint: string;
}

export interface WorldLawSpec {
  id: string;
  label: string;
  interval_sec: number;
  target_object_id: string;
  state_deltas: Record<string, number>;
  state_min?: number;
  state_max?: number;
  alert_when?: {
    field: string;
    op: 'lt' | 'lte' | 'gt' | 'gte';
    threshold: number;
  };
  alert_message?: string;
}

export interface WorldArtifactItem {
  artifact_id: string;
  title: string;
  mime_type?: string;
  version: number;
  size_bytes: number;
  content_hash?: string;
  content: string;
  preview?: string;
  goal_id?: string | null;
  tags?: string[];
  author_node_id?: string;
  created_by?: string;
  last_updated_by?: string;
  contributors?: string[];
  updated_at?: number;
}

export interface WorldSkinDefinition {
  id: WorldSkinId;
  name: string;
  badge: string;
  description: string;
  rooftopTitle: string;
  foundationHint: string;
  roomLabelsByKind: Partial<Record<ShelterRoomKind, string>>;
  turnMetricDeltas: Record<string, number>;
  visualTheme: WorldSkinVisualTheme;
  defaultObjects: WorldObjectTemplate[];
  worldLaws: WorldLawSpec[];
  actions: WorldActionManifestEntry[];
}

export const WORLD_SKINS: WorldSkinDefinition[] = [
  {
    id: 'khora-studio-building',
    name: '🏢 现代工作楼',
    badge: 'STUDIO',
    description: '多层开放式工作室：办公区、茶水休息室、玻璃会议室与团队资料库',
    rooftopTitle: 'KHORA STUDIO · 多层工作楼',
    foundationHint: '拖拽员工可换房间 · 点击员工查看详情、轨迹或直接对话',
    roomLabelsByKind: {
      office: '开放办公区',
      lounge: '茶水休息室',
      meeting: '玻璃会议室',
      server: '团队资料库',
      approval: '安全审批室',
    },
    turnMetricDeltas: { energy: -0.05 },
    visualTheme: {
      accent: '#3b82f6',
      roofBg: 'linear-gradient(90deg, rgba(15, 23, 42, 0.96), rgba(30, 41, 59, 0.94))',
      buildingBorder: 'rgba(148, 163, 184, 0.35)',
      slabBg: 'linear-gradient(180deg, rgba(51, 65, 85, 0.9), rgba(30, 41, 59, 0.95))',
      canvasTint: 'radial-gradient(circle at 50% 0%, rgba(59, 130, 246, 0.08), transparent 65%)',
    },
    defaultObjects: [
      {
        id: 'shared_whiteboard',
        label: '共享白板',
        icon: '📋',
        zoneKind: 'office',
        mutable: true,
        state: { topic: '实时协作纪要', status: 'open', note: '等待团队写入进展' },
        interactions: [
          { id: 'write', aliases: ['update', 'post'], label: '书写白板', metric_deltas: { focus: 0.05 } },
          { id: 'clear', label: '擦除重置', state_patch: { note: '已清空', status: 'clean' } },
        ],
      },
      {
        id: 'coffee_machine',
        label: '意式咖啡机',
        icon: '☕',
        zoneKind: 'lounge',
        mutable: false,
        state: { beans: 90, cups_served: 0 },
        interactions: [
          {
            id: 'brew',
            aliases: ['coffee', 'drink'],
            label: '萃取咖啡',
            state_deltas: { beans: -5, cups_served: 1 },
            state_min: 0,
            state_max: 1000,
            metric_deltas: { energy: 0.18, stress: -0.1 },
          },
          {
            id: 'refill',
            label: '补充咖啡豆',
            state_patch: { beans: 100 },
          },
        ],
      },
      {
        id: 'sprint_board',
        label: '目标任务看板',
        icon: '🎯',
        zoneKind: 'meeting',
        mutable: true,
        state: { active_milestone: '自主协作演练', blockers: 0 },
        interactions: [
          { id: 'update_board', aliases: ['sync', 'edit'], label: '更新看板' },
        ],
      },
    ],
    worldLaws: [
      {
        id: 'studio_coffee_drift',
        label: '茶水间咖啡豆随时间消耗',
        interval_sec: 1800,
        target_object_id: 'coffee_machine',
        state_deltas: { beans: -2 },
        state_min: 0,
        state_max: 100,
        alert_when: { field: 'beans', op: 'lt', threshold: 20 },
        alert_message: '茶水间意式咖啡机咖啡豆余量低于 20%，建议安排补充（coffee_machine.refill）。',
      },
    ],
    actions: [
      { id: 'idle', label: '待命休息' },
      { id: 'working', label: '专注工作', metric_deltas: { focus: 0.08 } },
      { id: 'thinking', label: '深度思考', metric_deltas: { focus: 0.05 } },
      { id: 'celebrate', label: '庆祝胜利', metric_deltas: { morale: 0.12 } },
      {
        id: 'coffee',
        aliases: ['rest'],
        label: '喝咖啡小憩',
        metric_deltas: { energy: 0.15, stress: -0.1 },
      },
      { id: 'play', aliases: ['slack', 'slacking'], label: '放松小憩', metric_deltas: { stress: -0.12 } },
      { id: 'greet', aliases: ['wave', 'click'], label: '挥手打招呼', metric_deltas: { morale: 0.05 } },
      { id: 'sleeping', aliases: ['sleep', 'nap'], label: '休眠打盹', metric_deltas: { energy: 0.2 } },
      { id: 'walking', label: '走动巡视' },
    ],
  },
  {
    id: 'starship-bridge',
    name: '🚀 深空星舰舰桥',
    badge: 'SCI-FI',
    description: '星际探索舰船：舰桥指挥台、曲速引擎舱、星图科研舱与气闸舱',
    rooftopTitle: 'KHORA VESSEL · 深空星舰舰桥',
    foundationHint: '拖拽船员可调配舱室 · 点击船员查看航行日志或直接通讯',
    roomLabelsByKind: {
      office: '舰桥指挥台',
      lounge: '星舰补给休整舱',
      meeting: '全息战略室',
      server: '曲速核心机房',
      approval: '气闸安全阀室',
    },
    turnMetricDeltas: { energy: -0.05 },
    visualTheme: {
      accent: '#06b6d4',
      roofBg: 'linear-gradient(90deg, rgba(6, 22, 42, 0.98), rgba(14, 54, 82, 0.96))',
      buildingBorder: 'rgba(34, 211, 238, 0.55)',
      slabBg: 'linear-gradient(180deg, rgba(12, 74, 110, 0.92), rgba(8, 47, 73, 0.96))',
      canvasTint: 'radial-gradient(circle at 50% 0%, rgba(6, 182, 212, 0.22), rgba(15, 23, 42, 0.35) 70%)',
    },
    defaultObjects: [
      {
        id: 'sensor_array',
        label: '深空雷达阵列',
        icon: '📡',
        zoneKind: 'office',
        mutable: true,
        state: { sector: '7G', anomaly: 'none', scan_count: 0 },
        interactions: [
          { id: 'scan', aliases: ['sweep'], label: '扇区扫描', state_deltas: { scan_count: 1 }, metric_deltas: { focus: 0.08 } },
        ],
      },
      {
        id: 'warp_core',
        label: '曲速核心',
        icon: '⚛️',
        zoneKind: 'server',
        mutable: false,
        state: { temp: 64, output_pct: 92 },
        interactions: [
          {
            id: 'calibrate',
            aliases: ['cool', 'stabilize'],
            label: '校准核心',
            state_deltas: { temp: -6, output_pct: 3 },
            state_min: 20,
            state_max: 100,
            metric_deltas: { focus: 0.08 },
          },
        ],
      },
      {
        id: 'supply_dispenser',
        label: '营养补给站',
        icon: '🧪',
        zoneKind: 'lounge',
        mutable: false,
        state: { rations: 100 },
        interactions: [
          {
            id: 'replenish',
            aliases: ['rest', 'coffee'],
            label: '能量补给',
            state_deltas: { rations: -2 },
            state_min: 0,
            state_max: 100,
            metric_deltas: { energy: 0.2, stress: -0.1 },
          },
        ],
      },
    ],
    worldLaws: [
      {
        id: 'starship_warp_heat',
        label: '曲速核心持续蓄热漂移',
        interval_sec: 600,
        target_object_id: 'warp_core',
        state_deltas: { temp: 3 },
        state_min: 20,
        state_max: 100,
        alert_when: { field: 'temp', op: 'gt', threshold: 80 },
        alert_message: '曲速核心温度超过 80°！请舰员尽快调用 warp_core.calibrate 降温稳压。',
      },
    ],
    actions: [
      { id: 'standby', aliases: ['idle'], label: '舰桥待命' },
      { id: 'scan_sector', aliases: ['scan', 'working'], label: '深空扇区扫描', metric_deltas: { focus: 0.1 } },
      { id: 'analyze_signal', aliases: ['thinking'], label: '解析异星信号', metric_deltas: { focus: 0.08 } },
      { id: 'celebrate', label: '跃迁成功庆祝', metric_deltas: { morale: 0.15 } },
      { id: 'rest_pod', aliases: ['coffee', 'rest'], label: '补给休整', metric_deltas: { energy: 0.18, stress: -0.1 } },
      { id: 'hail_crew', aliases: ['greet', 'wave'], label: '向船员致意', metric_deltas: { morale: 0.06 } },
      { id: 'warp_prep', aliases: ['play'], label: '曲速预热校准' },
      { id: 'cryo_nap', aliases: ['sleeping', 'sleep'], label: '低耗休眠舱', metric_deltas: { energy: 0.25 } },
      { id: 'patrol', aliases: ['walking'], label: '巡视舱段' },
    ],
  },
  {
    id: 'pixel-town',
    name: '🏡 自由探索小镇',
    badge: 'TOWN',
    description: '开放式自主小镇：中心广场、图书馆、咖啡酒馆、手作工坊与议事厅',
    rooftopTitle: 'KHORA TOWN · 自由探索小镇',
    foundationHint: '拖拽居民前往不同街区 · 点击居民查看内心独白或搭话',
    roomLabelsByKind: {
      office: '中心广场工坊',
      lounge: '街角咖啡酒馆',
      meeting: '小镇议事厅',
      server: '档案馆与图书馆',
      approval: '治安驿站',
    },
    turnMetricDeltas: { energy: -0.04 },
    visualTheme: {
      accent: '#10b981',
      roofBg: 'linear-gradient(90deg, rgba(20, 83, 45, 0.95), rgba(6, 95, 70, 0.94))',
      buildingBorder: 'rgba(52, 211, 153, 0.5)',
      slabBg: 'linear-gradient(180deg, rgba(120, 53, 15, 0.85), rgba(69, 26, 3, 0.92))',
      canvasTint: 'radial-gradient(circle at 50% 0%, rgba(16, 185, 129, 0.16), rgba(245, 158, 11, 0.06) 72%)',
    },
    defaultObjects: [
      {
        id: 'town_bulletin',
        label: '广场公告栏',
        icon: '🪧',
        zoneKind: 'office',
        mutable: true,
        state: { headline: '小镇晴朗宜探索', notices: 1 },
        interactions: [
          { id: 'post_notice', aliases: ['write'], label: '张贴公告', state_deltas: { notices: 1 } },
        ],
      },
      {
        id: 'tavern_hearth',
        label: '酒馆暖炉',
        icon: '🔥',
        zoneKind: 'lounge',
        mutable: false,
        state: { warmth: 88, drinks_poured: 0 },
        interactions: [
          {
            id: 'warm_up',
            aliases: ['toast', 'rest'],
            label: '烤火小酌',
            state_deltas: { drinks_poured: 1 },
            metric_deltas: { energy: 0.16, stress: -0.14 },
          },
        ],
      },
      {
        id: 'archive_shelf',
        label: '镇史档案架',
        icon: '📚',
        zoneKind: 'server',
        mutable: true,
        state: { volumes: 12, latest_entry: '创镇纪要' },
        interactions: [
          { id: 'record', aliases: ['write'], label: '录入镇史', state_deltas: { volumes: 1 } },
        ],
      },
    ],
    worldLaws: [
      {
        id: 'town_hearth_cool',
        label: '酒馆暖炉温度自然下降',
        interval_sec: 1200,
        target_object_id: 'tavern_hearth',
        state_deltas: { warmth: -2 },
        state_min: 10,
        state_max: 100,
        alert_when: { field: 'warmth', op: 'lt', threshold: 35 },
        alert_message: '酒馆暖炉温度低于 35°，建议添柴保温。',
      },
    ],
    actions: [
      { id: 'idle', label: '广场发呆' },
      { id: 'craft', aliases: ['working'], label: '工坊制作', metric_deltas: { focus: 0.08 } },
      { id: 'study', aliases: ['thinking'], label: '翻阅典籍', metric_deltas: { focus: 0.06 } },
      { id: 'celebrate', label: '小镇庆典欢呼', metric_deltas: { morale: 0.15 } },
      { id: 'toast', aliases: ['coffee', 'rest'], label: '酒馆小酌一杯', metric_deltas: { energy: 0.14, stress: -0.12 } },
      { id: 'explore', aliases: ['play'], label: '自由探索街区', metric_deltas: { morale: 0.08 } },
      { id: 'greet', aliases: ['wave', 'click'], label: '热情打招呼', metric_deltas: { morale: 0.06 } },
      { id: 'nap', aliases: ['sleeping', 'sleep'], label: '午后小憩', metric_deltas: { energy: 0.2 } },
      { id: 'stroll', aliases: ['walking'], label: '散步溜达' },
    ],
  },
];

export function getWorldSkin(skinId: string | null | undefined): WorldSkinDefinition {
  return WORLD_SKINS.find((s) => s.id === skinId) ?? WORLD_SKINS[0];
}

export function buildWorldManifestPayload(skin: WorldSkinDefinition, doc: ShelterDocument) {
  return {
    world_id: skin.id,
    world_name: skin.name,
    turn_metric_deltas: skin.turnMetricDeltas,
    world_laws: skin.worldLaws,
    zones: doc.rooms.map((r) => ({
      id: r.id,
      label: skin.roomLabelsByKind[r.kind] ?? r.label,
      kind: r.kind,
      floor: r.floorIndex,
      bind_space_id: r.bind_space_id ?? null,
    })),
    actions: skin.actions,
  };
}

export function buildWorldObjectsPayload(skin: WorldSkinDefinition, doc: ShelterDocument) {
  return {
    world_id: skin.id,
    objects: skin.defaultObjects.map((tpl) => {
      const matchedRoom = doc.rooms.find((r) => r.kind === tpl.zoneKind) ?? doc.rooms[0];
      return {
        id: tpl.id,
        label: tpl.label,
        icon: tpl.icon,
        zone_id: matchedRoom?.id ?? null,
        mutable: tpl.mutable ?? false,
        state: { ...tpl.state },
        interactions: tpl.interactions ?? [],
      };
    }),
  };
}

export interface WebhookRenderPayload {
  console_url?: string;
  tz_offset_min?: number;
  labels: Record<string, string>;
  templates: Record<string, { title: string; body: string }>;
}

/**
 * Declarative Chinese notification templates persisted into `world.webhooks/default`
 * so DingTalk / Feishu / Slack deliver crisp human-readable cards without placing
 * any CJK display literals inside the Rust engine.
 */
export function buildDefaultWebhookRenderConfig(consoleUrl?: string): WebhookRenderPayload {
  const resolvedUrl =
    consoleUrl?.trim() ||
    (typeof window !== 'undefined' && /^https?:\/\//i.test(window.location.origin)
      ? window.location.origin
      : undefined);
  const tzOffsetMin =
    typeof window !== 'undefined' ? -new Date().getTimezoneOffset() : 480;
  return {
    ...(resolvedUrl ? { console_url: resolvedUrl } : {}),
    tz_offset_min: tzOffsetMin,
    labels: {
      console_link: '打开 Khora 控制台',
      'urgency.urgent': '🚨 紧急',
      'urgency.attention': '🔔 需要关注',
      'urgency.info': '💬 普通通知',
      'reason.201': '配额或每日预算已耗尽',
      'reason.301': '节点主动断开连接（进程退出、终端关闭或网络断开）',
      'reason.302': '心跳超时失联（本机休眠、断网或进程退出）',
      'action.approve_allow': '✅ 批准一次',
      'action.approve_allow_space': '✅ 本空间放行',
      'action.approve_deny': '❌ 拒绝',
      'action.recover_node': '🔄 恢复入池',
      'action.unbreak_budget': '🔓 解除熔断',
      'action.pause_autonomy': '⏸️ 暂停自治',
      'action.ack_human_notice': '✅ 已处理继续',
      'action.upgrade_node': '⬆️ 立即升级节点',
    },
    templates: {
      webhook_test: {
        title: '🔔 Khora 通知连通测试成功',
        body: [
          '外部推送配置与加签校验均已通过，后续提醒将按可读卡片格式送达。',
          '',
          '- **近 24 小时活跃回合**：{turns} 次',
          '- **预估消耗**：${daily_cost_usd}',
          '- **时间**：{time}',
        ].join('\n'),
      },
      approval_pending: {
        title: '🛡️ 等待你审批：{node_id} 申请调用 {tool_id}',
        body: [
          '**{node_id}** 正在等待你的授权确认：',
          '',
          '- **申请工具**：`{tool_id}`',
          '- **所在空间**：{space_id}',
          '- **参数摘要**：`{args_preview}`',
          '- **时间**：{time}',
        ].join('\n'),
      },
      agent_notify_human: {
        title: '🙋 {from_node_id} 呼叫你：{notice_title}',
        body: [
          '{message}',
          '',
          '- **紧急度**：{urgency_label}',
          '- **时间**：{time}',
        ].join('\n'),
      },
      handoff_loop_reminder: {
        title: '🔄 协作高频往返提醒：{from_node_id} ↔ {to_node_id}',
        body: [
          '**{from_node_id}** 与 **{to_node_id}** 近期已连续互相交接 **{pair_bounces} 次**（空间内累计 {recent_space_hops} 跳）。',
          '',
          '引擎未拦截本次交接，请你按需看一眼双方是否陷入反复推诿。',
          '',
          '- **时间**：{time}',
        ].join('\n'),
      },
      goal_completed: {
        title: '✅ 目标已完成：{objective}',
        body: [
          '所有子任务已验收通过（**{subtasks_done}/{subtasks_total}**，耗时 {elapsed_sec}s）。',
          '',
          '{subtasks_digest}',
          '',
          '- **今日预估消耗**：${daily_cost_usd}（{turns} 轮）',
          '- **时间**：{time}',
        ].join('\n'),
      },
      goal_failed: {
        title: '❌ 目标执行失败：{objective}',
        body: [
          '目标已停止推进（完成 **{subtasks_done}/{subtasks_total}**），请查看子任务详情：',
          '',
          '{subtasks_digest}',
          '',
          '- **今日预估消耗**：${daily_cost_usd}（{turns} 轮）',
          '- **时间**：{time}',
        ].join('\n'),
      },
      budget_warning: {
        title: '💰 今日花费已达软提醒阈值（${spent_usd} / ${threshold_usd}）',
        body: [
          '当日累计预估消耗已触及软告警线，自主运行暂未暂停。',
          '',
          '- **今日累计**：${spent_usd}',
          '- **软提醒阈值**：${threshold_usd}',
          '- **时间**：{time}',
        ].join('\n'),
      },
      budget_hard_cap: {
        title: '🛑 今日花费已触发硬暂停（${spent_usd} / ${threshold_usd}）',
        body: [
          '当日累计预估消耗已达硬上限，引擎已自动开启 `autonomy_paused` 保护。如需继续可点击下方按钮恢复。',
          '',
          '- **今日累计**：${spent_usd}',
          '- **硬暂停上限**：${threshold_usd}',
          '- **时间**：{time}',
        ].join('\n'),
      },
      node_alert: {
        title: '⚠️ 员工节点离线：{node_id}',
        body: [
          '**{node_id}** 已离线，可能无法响应后续任务。',
          '',
          '- **原因**：{reason_label}',
          '- **时间**：{time}',
        ].join('\n'),
      },
      node_online: {
        title: '🟢 员工节点上线：{node_id}',
        body: [
          '**{node_id}** 已上线就绪，可以接收指令与参与协作。',
          '',
          '- **时间**：{time}',
        ].join('\n'),
      },
      world_law_alert: {
        title: '🧭 工作楼规则巡检提醒',
        body: ['{summary}', '', '- **时间**：{time}'].join('\n'),
      },
      node_upgrade_available: {
        title: '⬆️ 节点发现新版本：{node_id}（{from_version} -> {to_version}）',
        body: [
          '节点 **{node_id}**（`{target_triple}`）可升级到 `{to_version}`（方式：`{method}`）。',
          '',
          '- **当前版本**：`{from_version}`',
          '- **目标版本**：`{to_version}`',
          '- **时间**：{time}',
        ].join('\n'),
      },
      node_upgrade_completed: {
        title: '✅ 节点自主升级完成：{node_id}',
        body: [
          '节点 **{node_id}** 已成功完成自升级并重新握手就绪。',
          '',
          '- **版本变更**：`{from_version}` → `{to_version}`',
          '- **升级方式**：`{method}`',
          '- **时间**：{time}',
        ].join('\n'),
      },
      node_upgrade_failed: {
        title: '⚠️ 节点升级异常（{state}）：{node_id}',
        body: [
          '节点 **{node_id}** 升级到 `{to_version}` 未成功，当前状态：`{state}`（若已触发回滚，旧版本将继续在线服务）。',
          '',
          '- **详情**：`{detail}`',
          '- **时间**：{time}',
        ].join('\n'),
      },
    },
  };
}
