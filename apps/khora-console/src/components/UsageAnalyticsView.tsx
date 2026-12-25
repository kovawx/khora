import React, { useCallback, useEffect, useMemo, useState } from 'react';
import type { AvatarBindingsMap } from '../avatarPresets';
import type { NodeMeta } from '../types';
import type {
  UsageBucketMetrics,
  WorldUsageBucket,
  WorldUsageNodeSummary,
  WorldUsageTimeseries,
} from '../worldSkins';

type Granularity = 'hour' | 'day';
type MetricKey = 'spent_tokens' | 'uncached_in_tokens' | 'out_tokens' | 'turns' | 'estimated_cost_usd';

interface UsageAnalyticsViewProps {
  mode: 'demo' | 'live';
  nodes: NodeMeta[];
  avatarBindings: AvatarBindingsMap;
  onFetchUsage: (params: { granularity: Granularity; count: number }) => Promise<WorldUsageTimeseries | null>;
  onSetBudgetOverride: (nodeId: string, bypassed: boolean) => Promise<void>;
  onUpdateDailyBudget: (nodeId: string, tokenBudgetDaily: number) => Promise<void>;
  onRecoverNode?: (nodeId: string) => Promise<void>;
  onUpdatePricing?: (
    nodeId: string,
    pricing: {
      base_in_micros_per_1m: number;
      base_cached_in_micros_per_1m: number;
      base_out_micros_per_1m: number;
    },
  ) => Promise<void>;
  onUpdateDispatchWeight?: (nodeId: string, weight: number) => Promise<void>;
  onUpdateRuntimeControl?: (
    nodeId: string,
    rc: { reasoning_effort: number; model_override: string | null; service_tier?: string | null },
  ) => Promise<void>;
  onOpenNodeInspector?: (nodeId: string) => void;
  refreshSeq?: number;
}

const HOUR_PRESETS = [
  { label: '近 12 小时', count: 12 },
  { label: '近 24 小时', count: 24 },
  { label: '近 48 小时', count: 48 },
  { label: '近 7 天 (168h)', count: 168 },
];

const DAY_PRESETS = [
  { label: '近 7 天', count: 7 },
  { label: '近 14 天', count: 14 },
  { label: '近 30 天', count: 30 },
];

const METRIC_OPTIONS: Array<{ key: MetricKey; label: string; short: string }> = [
  { key: 'spent_tokens', label: '总消耗 Token', short: '总 Token' },
  { key: 'uncached_in_tokens', label: '新增输入 (不含缓存)', short: '新增输入' },
  { key: 'out_tokens', label: '输出 Token', short: '输出' },
  { key: 'turns', label: '执行回合数', short: '回合数' },
  { key: 'estimated_cost_usd', label: '估算费用 ($)', short: '费用 ($)' },
];

const AGENT_PALETTE = [
  '#6366f1', // indigo
  '#10b981', // emerald
  '#f59e0b', // amber
  '#06b6d4', // cyan
  '#ec4899', // pink
  '#8b5cf6', // violet
  '#ef4444', // red
  '#14b8a6', // teal
];

function agentColor(nodeId: string, index: number): string {
  const lower = nodeId.toLowerCase();
  if (lower.startsWith('sys_') || lower.includes('decision_engine')) return '#8b5cf6';
  if (lower.includes('deepseek')) return '#6366f1';
  if (lower.includes('gemini')) return '#10b981';
  if (lower.includes('codex') || lower.includes('gpt')) return '#f59e0b';
  if (lower.includes('claude')) return '#ec4899';
  return AGENT_PALETTE[index % AGENT_PALETTE.length];
}

function formatCompactTokens(v: number): string {
  if (!Number.isFinite(v) || v <= 0) return '0';
  if (v >= 1_000_000) return `${(v / 1_000_000).toFixed(2)}M`;
  if (v >= 10_000) return `${(v / 1_000).toFixed(1)}k`;
  if (v >= 1_000) return `${(v / 1_000).toFixed(2)}k`;
  return Math.round(v).toLocaleString();
}

function formatMetricValue(metric: MetricKey, v: number): string {
  if (metric === 'estimated_cost_usd') {
    return v > 0 ? `$${v.toFixed(4)}` : '$0';
  }
  if (metric === 'turns') {
    return `${Math.round(v).toLocaleString()} 次`;
  }
  return `${Math.round(v).toLocaleString()} tok`;
}

function formatMetricAxis(metric: MetricKey, v: number): string {
  if (metric === 'estimated_cost_usd') {
    if (v <= 0) return '$0';
    return v >= 1 ? `$${v.toFixed(2)}` : `$${v.toFixed(3)}`;
  }
  if (metric === 'turns') {
    return `${Math.round(v)}`;
  }
  return formatCompactTokens(v);
}

function readMetric(m: UsageBucketMetrics | undefined, key: MetricKey): number {
  if (!m) return 0;
  return Number(m[key] ?? 0);
}

function readNodeWindowMetric(n: WorldUsageNodeSummary, key: MetricKey): number {
  switch (key) {
    case 'spent_tokens':
      return n.window_spent_tokens;
    case 'uncached_in_tokens':
      return n.window_uncached_in_tokens;
    case 'out_tokens':
      return n.window_out_tokens;
    case 'turns':
      return n.window_turns;
    case 'estimated_cost_usd':
      return n.window_cost_usd;
  }
}

function pad2(n: number): string {
  return String(n).padStart(2, '0');
}

function formatBucketLabel(tsSec: number, granularity: Granularity): string {
  const d = new Date(tsSec * 1000);
  const mm = pad2(d.getMonth() + 1);
  const dd = pad2(d.getDate());
  if (granularity === 'day') {
    return `${mm}/${dd}`;
  }
  const hh = pad2(d.getHours());
  return `${hh}:00`;
}

function formatBucketFull(tsSec: number, granularity: Granularity): string {
  const d = new Date(tsSec * 1000);
  const yyyy = d.getFullYear();
  const mm = pad2(d.getMonth() + 1);
  const dd = pad2(d.getDate());
  if (granularity === 'day') {
    return `${yyyy}-${mm}-${dd}`;
  }
  const hh = pad2(d.getHours());
  const endD = new Date((tsSec + 3600) * 1000);
  const endHh = pad2(endD.getHours());
  return `${mm}-${dd} ${hh}:00 ~ ${endHh}:00`;
}

const EFFORT_PRESETS = [
  { code: 0, label: '自动 Auto', short: 'Auto', tone: 'tone-slate' },
  { code: 1, label: '关闭 Off', short: 'Off', tone: 'tone-slate' },
  { code: 2, label: '低 Low', short: 'Low', tone: 'tone-cyan' },
  { code: 3, label: '中 Medium', short: 'Med', tone: 'tone-amber' },
  { code: 4, label: '高 High', short: 'High', tone: 'tone-indigo' },
  { code: 5, label: '极限 Max', short: 'Max', tone: 'tone-rose' },
];

function effortBadgeInfo(code: number | null | undefined): { label: string; tone: string } {
  if (code === null || code === undefined) {
    return { label: '历史未记', tone: 'tone-slate' };
  }
  const hit = EFFORT_PRESETS.find((e) => e.code === code);
  return hit ? { label: hit.label, tone: hit.tone } : { label: `档位 ${code}`, tone: 'tone-slate' };
}

function formatTurnTime(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  return `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

function lifecycleLabel(state: number): { text: string; tone: string } {
  switch (state) {
    case 2:
      return { text: '待命中', tone: 'tone-emerald' };
    case 3:
      return { text: '执行中', tone: 'tone-cyan' };
    case 4:
      return { text: '受阻', tone: 'tone-rose' };
    case 5:
      return { text: '休眠中', tone: 'tone-amber' };
    default:
      return { text: '离线', tone: '' };
  }
}

export const UsageAnalyticsView: React.FC<UsageAnalyticsViewProps> = ({
  mode,
  nodes,
  avatarBindings,
  onFetchUsage,
  onSetBudgetOverride,
  onUpdateDailyBudget,
  onRecoverNode,
  onUpdatePricing,
  onUpdateDispatchWeight,
  onUpdateRuntimeControl,
  onOpenNodeInspector,
  refreshSeq = 0,
}) => {
  const [granularity, setGranularity] = useState<Granularity>('hour');
  const [hourCount, setHourCount] = useState<number>(24);
  const [dayCount, setDayCount] = useState<number>(14);
  const [metric, setMetric] = useState<MetricKey>('spent_tokens');
  const [selectedNodeId, setSelectedNodeId] = useState<string>('all');
  const [data, setData] = useState<WorldUsageTimeseries | null>(null);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);
  const [pinnedIdx, setPinnedIdx] = useState<number | null>(null);
  const [showEmptyRows, setShowEmptyRows] = useState<boolean>(false);
  const [hideZeroRetries, setHideZeroRetries] = useState<boolean>(true);
  const [busyNodeId, setBusyNodeId] = useState<string | null>(null);
  const [editingBudgetNode, setEditingBudgetNode] = useState<string | null>(null);
  const [budgetDraft, setBudgetDraft] = useState<string>('');
  const [editingPricingNode, setEditingPricingNode] = useState<string | null>(null);
  const [priceInDraft, setPriceInDraft] = useState<string>('');
  const [priceCachedDraft, setPriceCachedDraft] = useState<string>('');
  const [priceOutDraft, setPriceOutDraft] = useState<string>('');
  const [editingRuntimeNode, setEditingRuntimeNode] = useState<string | null>(null);
  const [effortDraft, setEffortDraft] = useState<number>(4);
  const [modelDraft, setModelDraft] = useState<string>('');
  const [serviceTierDraft, setServiceTierDraft] = useState<string>('');

  const activeCount = granularity === 'hour' ? hourCount : dayCount;

  const loadData = useCallback(async () => {
    if (mode !== 'live') {
      setData(null);
      setError(null);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const res = await onFetchUsage({ granularity, count: activeCount });
      if (res) {
        setData(res);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : '加载消耗监控数据失败');
    } finally {
      setLoading(false);
    }
  }, [mode, onFetchUsage, granularity, activeCount]);

  useEffect(() => {
    void loadData();
  }, [loadData, refreshSeq]);

  // Auto-refresh every 20s while this tab is mounted
  useEffect(() => {
    if (mode !== 'live') return;
    const timer = window.setInterval(() => {
      void loadData();
    }, 20_000);
    return () => window.clearInterval(timer);
  }, [mode, loadData]);

  // Clear pinned bucket index when switching granularity / count
  useEffect(() => {
    setPinnedIdx(null);
    setHoveredIdx(null);
  }, [granularity, activeCount]);

  const displayName = useCallback(
    (nodeId: string): string => {
      if (nodeId === 'sys_decision_engine') return '决策引擎 (JEV)';
      if (nodeId.startsWith('sys_')) return `引擎服务 (${nodeId})`;
      const binding = avatarBindings[nodeId];
      if (binding?.display_name?.trim()) return binding.display_name.trim();
      const meta = nodes.find((n) => n.node_id === nodeId);
      if (meta?.core_payload?.essence) {
        const first = meta.core_payload.essence.split(/[，,。\n]/)[0]?.trim();
        if (first && first.length <= 16) return `${first} (${nodeId})`;
      }
      return nodeId;
    },
    [avatarBindings, nodes],
  );

  const nodeSummaries: WorldUsageNodeSummary[] = useMemo(() => data?.nodes ?? [], [data]);
  const nodeColorMap = useMemo(() => {
    const map: Record<string, string> = {};
    nodeSummaries.forEach((n, idx) => {
      map[n.node_id] = agentColor(n.node_id, idx);
    });
    return map;
  }, [nodeSummaries]);

  const buckets: WorldUsageBucket[] = useMemo(() => data?.buckets ?? [], [data]);

  // Compute chart bar values & stacked segments
  const chartModel = useMemo(() => {
    const singleMode = selectedNodeId !== 'all';
    const isTokenBreakdown = singleMode && metric === 'spent_tokens';

    const cols = buckets.map((b) => {
      if (singleMode) {
        const m = b.by_node[selectedNodeId];
        if (isTokenBreakdown) {
          const uncached = m?.uncached_in_tokens ?? 0;
          const cached = m?.cached_in_tokens ?? 0;
          const out = m?.out_tokens ?? 0;
          // Note: OpenAI-style spent_tokens = in_tokens + out_tokens where in_tokens = uncached + cached
          const total = m?.spent_tokens ?? uncached + cached + out;
          const segments: Array<{ key: string; label: string; value: number; color: string }> = [];
          if (uncached > 0) {
            segments.push({ key: 'uncached', label: '新增输入', value: uncached, color: '#6366f1' });
          }
          if (cached > 0) {
            segments.push({ key: 'cached', label: '缓存命中', value: cached, color: '#06b6d4' });
          }
          if (out > 0) {
            segments.push({ key: 'out', label: '输出', value: out, color: '#f59e0b' });
          }
          const sumSeg = segments.reduce((acc, s) => acc + s.value, 0);
          return { bucket: b, total: Math.max(total, sumSeg), segments };
        }
        const val = readMetric(m, metric);
        return {
          bucket: b,
          total: val,
          segments:
            val > 0
              ? [
                  {
                    key: selectedNodeId,
                    label: displayName(selectedNodeId),
                    value: val,
                    color: nodeColorMap[selectedNodeId] ?? '#6366f1',
                  },
                ]
              : [],
        };
      }

      // All-agents stacked column
      const segments: Array<{ key: string; label: string; value: number; color: string }> = [];
      let total = 0;
      for (const ns of nodeSummaries) {
        const val = readMetric(b.by_node[ns.node_id], metric);
        if (val > 0) {
          segments.push({
            key: ns.node_id,
            label: displayName(ns.node_id),
            value: val,
            color: nodeColorMap[ns.node_id] ?? '#6366f1',
          });
          total += val;
        }
      }
      return { bucket: b, total, segments };
    });

    const maxVal = cols.reduce((acc, c) => Math.max(acc, c.total), 0);
    const yMax = maxVal > 0 ? maxVal * 1.15 : 100;
    return { cols, maxVal, yMax, isTokenBreakdown };
  }, [buckets, selectedNodeId, metric, nodeSummaries, nodeColorMap, displayName]);

  // Filtered window totals
  const filteredTotals = useMemo(() => {
    if (selectedNodeId === 'all') {
      return {
        spent_tokens: data?.totals.spent_tokens ?? 0,
        uncached_in_tokens: data?.totals.uncached_in_tokens ?? 0,
        cached_in_tokens: data?.totals.cached_in_tokens ?? 0,
        cache_hit_pct: data?.totals.cache_hit_pct ?? 0,
        out_tokens: data?.totals.out_tokens ?? 0,
        turns: data?.totals.turns ?? 0,
        avg_latency_ms: data?.totals.avg_latency_ms ?? 0,
        estimated_cost_usd: data?.totals.estimated_cost_usd ?? 0,
      };
    }
    const found = nodeSummaries.find((n) => n.node_id === selectedNodeId);
    return {
      spent_tokens: found?.window_spent_tokens ?? 0,
      uncached_in_tokens: found?.window_uncached_in_tokens ?? 0,
      cached_in_tokens: found?.window_cached_in_tokens ?? 0,
      cache_hit_pct: found?.window_cache_hit_pct ?? 0,
      out_tokens: found?.window_out_tokens ?? 0,
      turns: found?.window_turns ?? 0,
      avg_latency_ms: found?.window_avg_latency_ms ?? 0,
      estimated_cost_usd: found?.window_cost_usd ?? 0,
    };
  }, [data, nodeSummaries, selectedNodeId]);

  const exhaustedNodes = useMemo(
    () => nodeSummaries.filter((n) => n.budget_exhausted),
    [nodeSummaries],
  );
  const overriddenNodes = useMemo(
    () => nodeSummaries.filter((n) => n.budget_overridden_today),
    [nodeSummaries],
  );

  const handleToggleOverride = async (nodeId: string, bypassed: boolean) => {
    setBusyNodeId(nodeId);
    try {
      await onSetBudgetOverride(nodeId, bypassed);
      await loadData();
    } finally {
      setBusyNodeId(null);
    }
  };

  const handleReleaseAllExhausted = async () => {
    for (const n of exhaustedNodes) {
      setBusyNodeId(n.node_id);
      try {
        await onSetBudgetOverride(n.node_id, true);
      } finally {
        setBusyNodeId(null);
      }
    }
    await loadData();
  };

  const handleCommitBudget = async (nodeId: string, val: number) => {
    setBusyNodeId(nodeId);
    try {
      await onUpdateDailyBudget(nodeId, Math.max(0, Math.floor(val)));
      setEditingBudgetNode(null);
      await loadData();
    } finally {
      setBusyNodeId(null);
    }
  };

  const handleCommitPricing = async (
    nodeId: string,
    inUsdPer1M: number,
    cachedUsdPer1M: number,
    outUsdPer1M: number,
  ) => {
    if (!onUpdatePricing) return;
    setBusyNodeId(nodeId);
    try {
      await onUpdatePricing(nodeId, {
        base_in_micros_per_1m: Math.max(0, Math.round(inUsdPer1M * 1_000_000)),
        base_cached_in_micros_per_1m: Math.max(0, Math.round(cachedUsdPer1M * 1_000_000)),
        base_out_micros_per_1m: Math.max(0, Math.round(outUsdPer1M * 1_000_000)),
      });
      setEditingPricingNode(null);
      await loadData();
    } finally {
      setBusyNodeId(null);
    }
  };

  const handleRecover = async (nodeId: string) => {
    if (!onRecoverNode) return;
    setBusyNodeId(nodeId);
    try {
      await onRecoverNode(nodeId);
      await loadData();
    } finally {
      setBusyNodeId(null);
    }
  };

  const handleSetWeight = async (nodeId: string, weight: number) => {
    if (!onUpdateDispatchWeight) return;
    setBusyNodeId(nodeId);
    try {
      await onUpdateDispatchWeight(nodeId, weight);
      await loadData();
    } finally {
      setBusyNodeId(null);
    }
  };

  const handleCommitRuntimeControl = async (
    nodeId: string,
    effort: number,
    modelText: string,
    tierText: string,
  ) => {
    if (!onUpdateRuntimeControl) return;
    setBusyNodeId(nodeId);
    try {
      const trimmed = modelText.trim();
      const trimmedTier = tierText.trim().toLowerCase();
      await onUpdateRuntimeControl(nodeId, {
        reasoning_effort: effort,
        model_override: trimmed.length > 0 ? trimmed : null,
        service_tier:
          trimmedTier.length > 0 && trimmedTier !== 'default' && trimmedTier !== 'auto'
            ? trimmedTier
            : null,
      });
      setEditingRuntimeNode(null);
      await loadData();
    } finally {
      setBusyNodeId(null);
    }
  };

  const inspectIdx = hoveredIdx ?? pinnedIdx;
  const inspectedBucket = inspectIdx !== null ? buckets[inspectIdx] ?? null : null;

  // Build table rows (newest first)
  const tableRows = useMemo(() => {
    const list: Array<{
      bucket: WorldUsageBucket;
      idx: number;
      entries: Array<{ nodeId: string; m: UsageBucketMetrics }>;
    }> = [];
    for (let i = buckets.length - 1; i >= 0; i--) {
      const b = buckets[i];
      const entries = Object.entries(b.by_node)
        .filter(([nid]) => selectedNodeId === 'all' || nid === selectedNodeId)
        .map(([nodeId, m]) => ({ nodeId, m }))
        .sort((a, c) => c.m.spent_tokens - a.m.spent_tokens);
      if (entries.length === 0 && !showEmptyRows) continue;
      list.push({ bucket: b, idx: i, entries });
    }
    return list;
  }, [buckets, selectedNodeId, showEmptyRows]);

  const tzLabel = useMemo(() => {
    const mins = data?.tz_offset_min ?? -new Date().getTimezoneOffset();
    const sign = mins >= 0 ? '+' : '-';
    const abs = Math.abs(mins);
    const hh = Math.floor(abs / 60);
    const mm = abs % 60;
    return mm === 0 ? `UTC${sign}${hh}` : `UTC${sign}${hh}:${pad2(mm)}`;
  }, [data]);

  // SVG chart dimensions
  const chartW = 960;
  const chartH = 260;
  const padL = 62;
  const padR = 16;
  const padT = 18;
  const padB = 34;
  const plotW = chartW - padL - padR;
  const plotH = chartH - padT - padB;
  const colStep = buckets.length > 0 ? plotW / buckets.length : plotW;
  const barW = Math.max(3, Math.min(34, colStep * 0.68));
  const labelStride =
    buckets.length <= 16 ? 1 : buckets.length <= 32 ? 2 : buckets.length <= 56 ? 4 : 12;

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        paddingTop: 68,
        boxSizing: 'border-box',
        zIndex: 26,
        background: 'var(--bg-canvas)',
        overflowY: 'auto',
      }}
    >
      <div
        style={{
          maxWidth: 1320,
          margin: '0 auto',
          padding: '18px 24px 48px',
          display: 'flex',
          flexDirection: 'column',
          gap: 16,
        }}
      >
        {/* HEADER + PRIMARY CONTROLS */}
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'flex-start',
            flexWrap: 'wrap',
            gap: 12,
          }}
        >
          <div>
            <h2 style={{ margin: 0, fontSize: 20, fontWeight: 700, display: 'flex', alignItems: 'center', gap: 8 }}>
              <span>⚡ Agent 消耗监控</span>
              <span className="badge mono" style={{ fontSize: 11 }}>
                {tzLabel}
              </span>
              {exhaustedNodes.length > 0 && (
                <span className="badge tone-rose" style={{ fontSize: 11 }}>
                  {exhaustedNodes.length} 个 Agent 今日已熔断
                </span>
              )}
            </h2>
            <div style={{ fontSize: 12.5, color: 'var(--text-muted)', marginTop: 4 }}>
              直接聚合 SQLite 持久化回合遥测（按小时 / 按天追踪各 Agent 的 Token、缓存命中与费用；解除熔断严格保留全部计数）
            </div>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
            {/* Granularity Toggle */}
            <div className="segmented-pill">
              <button
                type="button"
                className={`seg-btn ${granularity === 'hour' ? 'active' : ''}`}
                onClick={() => setGranularity('hour')}
              >
                ⏱ 按小时
              </button>
              <button
                type="button"
                className={`seg-btn ${granularity === 'day' ? 'active' : ''}`}
                onClick={() => setGranularity('day')}
              >
                📅 按天
              </button>
            </div>

            {/* Range Presets */}
            <div className="segmented-pill">
              {(granularity === 'hour' ? HOUR_PRESETS : DAY_PRESETS).map((p) => (
                <button
                  key={p.count}
                  type="button"
                  className={`seg-btn ${activeCount === p.count ? 'active' : ''}`}
                  onClick={() =>
                    granularity === 'hour' ? setHourCount(p.count) : setDayCount(p.count)
                  }
                >
                  {p.label}
                </button>
              ))}
            </div>

            <button
              type="button"
              className="btn btn-sm"
              onClick={() => void loadData()}
              disabled={loading || mode !== 'live'}
            >
              {loading ? '刷新中...' : '🔄 刷新'}
            </button>
          </div>
        </div>

        {mode !== 'live' && (
          <section className="card" style={{ padding: 20 }}>
            <div style={{ fontSize: 13.5, color: 'var(--text-muted)' }}>
              当前处于本地沙箱模式。连接云端 Khora 引擎后，这里会实时展示各 Agent 按小时与按天的真实 Token / 费用曲线及熔断控制。
            </div>
          </section>
        )}

        {error && (
          <section
            className="card"
            style={{
              padding: '10px 14px',
              borderColor: 'rgba(225, 29, 72, 0.4)',
              background: 'rgba(225, 29, 72, 0.06)',
              color: '#e11d48',
              fontSize: 12.5,
            }}
          >
            加载失败：{error}
          </section>
        )}

        {mode === 'live' && (
          <>
            {/* KPI SUMMARY STRIP */}
            <div
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(auto-fit, minmax(240px, 1fr))',
                gap: 12,
              }}
            >
              <div className="card" style={{ padding: '14px 16px' }}>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                  窗口总消耗（{granularity === 'hour' ? `近 ${hourCount} 小时` : `近 ${dayCount} 天`}）
                </div>
                <div className="mono" style={{ fontSize: 24, fontWeight: 700, marginTop: 4 }}>
                  {formatCompactTokens(filteredTotals.spent_tokens)}
                  <span style={{ fontSize: 12, fontWeight: 500, color: 'var(--text-muted)', marginLeft: 6 }}>
                    tok
                  </span>
                </div>
                <div className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 6 }}>
                  新增 {formatCompactTokens(filteredTotals.uncached_in_tokens)} · 缓存{' '}
                  {formatCompactTokens(filteredTotals.cached_in_tokens)} ({filteredTotals.cache_hit_pct}%) · 输出{' '}
                  {formatCompactTokens(filteredTotals.out_tokens)}
                  {(data?.totals.inflight_spent_tokens ?? 0) > 0 && (
                    <span style={{ color: '#0284c7', marginLeft: 6, fontWeight: 600 }}>
                      · ⚡进行中 +{formatCompactTokens(data?.totals.inflight_spent_tokens ?? 0)}
                    </span>
                  )}
                </div>
              </div>

              <div className="card" style={{ padding: '14px 16px' }}>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>窗口活跃回合 & 均耗</div>
                <div className="mono" style={{ fontSize: 24, fontWeight: 700, marginTop: 4 }}>
                  {filteredTotals.turns.toLocaleString()}
                  <span style={{ fontSize: 12, fontWeight: 500, color: 'var(--text-muted)', marginLeft: 6 }}>
                    回合
                  </span>
                </div>
                <div className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 6 }}>
                  平均响应耗时：
                  {filteredTotals.avg_latency_ms > 0
                    ? `${(filteredTotals.avg_latency_ms / 1000).toFixed(1)}s`
                    : '—'}
                </div>
              </div>

              <div className="card" style={{ padding: '14px 16px' }}>
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>窗口估算费用（按已配置单价）</div>
                <div className="mono" style={{ fontSize: 24, fontWeight: 700, marginTop: 4 }}>
                  ${filteredTotals.estimated_cost_usd.toFixed(4)}
                </div>
                <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 6 }}>
                  {(data?.totals.inflight_cost_usd ?? 0) > 0 ? (
                    <span className="mono" style={{ color: '#0284c7', fontWeight: 600 }}>
                      ⚡ 进行中额外已耗 ${(data?.totals.inflight_cost_usd ?? 0).toFixed(4)}（{data?.totals.inflight_turns ?? 0} 个长回合）
                    </span>
                  ) : nodeSummaries.some((n) => !n.pricing_configured && n.window_spent_tokens > 0) ? (
                    '注：部分订阅/包月节点未设单价，费用按 $0 计'
                  ) : (
                    '所有活跃节点均已配置单价'
                  )}
                </div>
              </div>

              <div
                className="card"
                style={{
                  padding: '14px 16px',
                  borderColor:
                    exhaustedNodes.length > 0
                      ? 'rgba(225, 29, 72, 0.45)'
                      : overriddenNodes.length > 0
                        ? 'rgba(217, 119, 6, 0.45)'
                        : undefined,
                }}
              >
                <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>今日预算熔断状态</div>
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 8,
                    marginTop: 6,
                  }}
                >
                  <div style={{ fontSize: 17, fontWeight: 700 }}>
                    {exhaustedNodes.length > 0 ? (
                      <span style={{ color: '#e11d48' }}>⛔ {exhaustedNodes.length} 个已熔断</span>
                    ) : overriddenNodes.length > 0 ? (
                      <span style={{ color: '#d97706' }}>🔓 已解除 {overriddenNodes.length} 个</span>
                    ) : (
                      <span style={{ color: '#10b981' }}>✅ 全员正常</span>
                    )}
                  </div>
                  {exhaustedNodes.length > 0 && (
                    <button
                      type="button"
                      className="btn btn-sm btn-primary"
                      onClick={() => void handleReleaseAllExhausted()}
                      disabled={busyNodeId !== null}
                      title="仅解除今日自主派发熔断拦截，不清空任何今日消耗计数"
                    >
                      🔓 一键解除（留计数）
                    </button>
                  )}
                </div>
                <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 6 }}>
                  解除后今日不再拦截自主协作与脉冲，历史与今日计数完整保留，次日 UTC 0 点自动恢复规则
                </div>
              </div>
            </div>

            {/* MAIN TIME-SERIES CHART CARD */}
            <section className="card" style={{ padding: '16px 18px' }}>
              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  flexWrap: 'wrap',
                  gap: 10,
                  marginBottom: 12,
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <span style={{ fontSize: 13, fontWeight: 700, marginRight: 4 }}>
                    {granularity === 'hour' ? '各小时消耗分布' : '每日消耗趋势'}
                  </span>
                  {METRIC_OPTIONS.map((opt) => (
                    <button
                      key={opt.key}
                      type="button"
                      className={`btn btn-sm ${metric === opt.key ? 'btn-primary' : ''}`}
                      style={{ padding: '3px 9px', fontSize: 11.5 }}
                      onClick={() => setMetric(opt.key)}
                    >
                      {opt.short}
                    </button>
                  ))}
                </div>

                {/* Agent Filter Chips */}
                <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className={`btn btn-sm ${selectedNodeId === 'all' ? 'btn-primary' : ''}`}
                    style={{ padding: '3px 9px', fontSize: 11.5 }}
                    onClick={() => setSelectedNodeId('all')}
                  >
                    全部 Agent ({nodeSummaries.length})
                  </button>
                  {nodeSummaries.map((n) => {
                    const active = selectedNodeId === n.node_id;
                    const color = nodeColorMap[n.node_id] ?? '#6366f1';
                    return (
                      <button
                        key={n.node_id}
                        type="button"
                        className="btn btn-sm"
                        style={{
                          padding: '3px 9px',
                          fontSize: 11.5,
                          borderColor: active ? color : undefined,
                          background: active ? `${color}22` : undefined,
                          fontWeight: active ? 700 : 500,
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 5,
                        }}
                        onClick={() =>
                          setSelectedNodeId((prev) => (prev === n.node_id ? 'all' : n.node_id))
                        }
                      >
                        <span
                          style={{
                            width: 8,
                            height: 8,
                            borderRadius: '50%',
                            background: color,
                            display: 'inline-block',
                          }}
                        />
                        <span>{displayName(n.node_id)}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              {/* Legend */}
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  flexWrap: 'wrap',
                  gap: 8,
                  marginBottom: 8,
                  fontSize: 11.5,
                  color: 'var(--text-muted)',
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                  {chartModel.isTokenBreakdown ? (
                    <>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                        <span style={{ width: 10, height: 10, borderRadius: 2, background: '#6366f1' }} />
                        新增输入 (Uncached)
                      </span>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                        <span style={{ width: 10, height: 10, borderRadius: 2, background: '#06b6d4' }} />
                        缓存命中 (Cached)
                      </span>
                      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                        <span style={{ width: 10, height: 10, borderRadius: 2, background: '#f59e0b' }} />
                        输出 (Output)
                      </span>
                    </>
                  ) : (
                    nodeSummaries
                      .filter((n) => selectedNodeId === 'all' || n.node_id === selectedNodeId)
                      .map((n) => (
                        <span
                          key={n.node_id}
                          style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}
                        >
                          <span
                            style={{
                              width: 10,
                              height: 10,
                              borderRadius: 2,
                              background: nodeColorMap[n.node_id],
                            }}
                          />
                          {displayName(n.node_id)}
                        </span>
                      ))
                  )}
                </div>
                <span>悬停柱子查看明细 · 点击可锁定该时段</span>
              </div>

              {/* SVG Stacked Bar Chart */}
              <div style={{ width: '100%', overflowX: 'auto' }}>
                <svg
                  viewBox={`0 0 ${chartW} ${chartH}`}
                  style={{ width: '100%', height: 'auto', minWidth: 640, display: 'block' }}
                  onMouseLeave={() => setHoveredIdx(null)}
                >
                  {/* Horizontal Gridlines + Y-axis labels */}
                  {[0, 0.25, 0.5, 0.75, 1].map((ratio) => {
                    const y = padT + plotH * (1 - ratio);
                    const val = chartModel.yMax * ratio;
                    return (
                      <g key={ratio}>
                        <line
                          x1={padL}
                          x2={chartW - padR}
                          y1={y}
                          y2={y}
                          stroke="var(--border-subtle)"
                          strokeDasharray={ratio === 0 ? undefined : '3 3'}
                          strokeWidth={1}
                        />
                        <text
                          x={padL - 8}
                          y={y + 4}
                          textAnchor="end"
                          fill="var(--text-muted)"
                          fontSize={10.5}
                          className="mono"
                        >
                          {formatMetricAxis(metric, val)}
                        </text>
                      </g>
                    );
                  })}

                  {/* Bars */}
                  {chartModel.cols.map((col, idx) => {
                    const cx = padL + idx * colStep + colStep / 2;
                    const x = cx - barW / 2;
                    const isActive = hoveredIdx === idx || pinnedIdx === idx;
                    let yCursor = padT + plotH;

                    const d = new Date(col.bucket.bucket_start_ts * 1000);
                    const isDayBoundary = granularity === 'hour' && d.getHours() === 0;
                    const showLabel =
                      idx % labelStride === 0 || idx === chartModel.cols.length - 1 || isDayBoundary;

                    return (
                      <g
                        key={col.bucket.bucket_start_ts}
                        style={{ cursor: 'pointer' }}
                        onMouseEnter={() => setHoveredIdx(idx)}
                        onClick={() => setPinnedIdx((prev) => (prev === idx ? null : idx))}
                      >
                        {/* Full-column hit target & highlight */}
                        <rect
                          x={padL + idx * colStep}
                          y={padT}
                          width={colStep}
                          height={plotH}
                          fill={isActive ? 'rgba(99, 102, 241, 0.08)' : 'transparent'}
                        />
                        {isDayBoundary && idx > 0 && (
                          <line
                            x1={padL + idx * colStep}
                            x2={padL + idx * colStep}
                            y1={padT}
                            y2={padT + plotH}
                            stroke="var(--border-subtle)"
                            strokeDasharray="2 3"
                            strokeWidth={1}
                          />
                        )}

                        {col.segments.map((seg) => {
                          const h = Math.max(
                            seg.value > 0 ? 2 : 0,
                            (seg.value / chartModel.yMax) * plotH,
                          );
                          yCursor -= h;
                          return (
                            <rect
                              key={seg.key}
                              x={x}
                              y={Math.max(padT, yCursor)}
                              width={barW}
                              height={h}
                              rx={2}
                              fill={seg.color}
                              opacity={hoveredIdx !== null && hoveredIdx !== idx ? 0.65 : 0.95}
                            />
                          );
                        })}

                        {/* X-axis tick label */}
                        {showLabel && (
                          <text
                            x={cx}
                            y={padT + plotH + 16}
                            textAnchor="middle"
                            fill={isDayBoundary ? 'var(--text-primary)' : 'var(--text-muted)'}
                            fontWeight={isDayBoundary ? 700 : 400}
                            fontSize={10}
                            className="mono"
                          >
                            {isDayBoundary
                              ? `${pad2(d.getMonth() + 1)}/${pad2(d.getDate())}`
                              : formatBucketLabel(col.bucket.bucket_start_ts, granularity)}
                          </text>
                        )}
                      </g>
                    );
                  })}
                </svg>
              </div>

              {/* Hovered / Pinned Bucket Inspector Strip */}
              <div
                style={{
                  marginTop: 10,
                  padding: '10px 12px',
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                  minHeight: 46,
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  flexWrap: 'wrap',
                  gap: 10,
                }}
              >
                {inspectedBucket ? (
                  <>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                      <span className="badge mono" style={{ fontWeight: 700 }}>
                        {pinnedIdx !== null && hoveredIdx === null ? '📌 ' : ''}
                        {formatBucketFull(inspectedBucket.bucket_start_ts, granularity)}
                      </span>
                      <span className="mono" style={{ fontSize: 12, fontWeight: 600 }}>
                        合计 {inspectedBucket.total.spent_tokens.toLocaleString()} tok ·{' '}
                        {inspectedBucket.total.turns} 回合
                        {inspectedBucket.total.estimated_cost_usd > 0
                          ? ` · $${inspectedBucket.total.estimated_cost_usd.toFixed(4)}`
                          : ''}
                      </span>
                    </div>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                      {Object.entries(inspectedBucket.by_node)
                        .filter(([nid]) => selectedNodeId === 'all' || nid === selectedNodeId)
                        .sort((a, b) => b[1].spent_tokens - a[1].spent_tokens)
                        .map(([nid, m]) => (
                          <span
                            key={nid}
                            className="mono"
                            style={{
                              fontSize: 11.5,
                              display: 'inline-flex',
                              alignItems: 'center',
                              gap: 5,
                              padding: '2px 8px',
                              borderRadius: 999,
                              background: 'var(--bg-surface)',
                              border: '1px solid var(--border-subtle)',
                            }}
                          >
                            <span
                              style={{
                                width: 7,
                                height: 7,
                                borderRadius: '50%',
                                background: nodeColorMap[nid] ?? '#6366f1',
                              }}
                            />
                            <strong>{displayName(nid)}</strong>
                            <span>{formatCompactTokens(m.spent_tokens)}</span>
                            <span style={{ color: 'var(--text-muted)' }}>
                              (新增 {formatCompactTokens(m.uncached_in_tokens)} / 缓存 {m.cache_hit_pct}% /{' '}
                              {m.turns}轮)
                            </span>
                          </span>
                        ))}
                      {Object.keys(inspectedBucket.by_node).length === 0 && (
                        <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>该时段无消耗记录</span>
                      )}
                      {pinnedIdx !== null && (
                        <button
                          type="button"
                          className="btn btn-sm"
                          style={{ padding: '2px 8px', fontSize: 11 }}
                          onClick={() => setPinnedIdx(null)}
                        >
                          取消锁定
                        </button>
                      )}
                    </div>
                  </>
                ) : (
                  <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                    将鼠标移到上方柱状图的任意{granularity === 'hour' ? '小时' : '日期'}，可实时查看该时段每个 Agent 的新增 / 缓存 / 输出与费用详情。
                  </span>
                )}
              </div>
            </section>

            {/* PER-AGENT DAILY BUDGET & CIRCUIT-BREAKER CARDS */}
            <section className="card" style={{ padding: '16px 18px' }}>
              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  marginBottom: 12,
                  flexWrap: 'wrap',
                  gap: 8,
                }}
              >
                <div>
                  <div style={{ fontSize: 14, fontWeight: 700 }}>
                    🛡️ 各 Agent 今日消耗与熔断管理（计数永不清空）
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 2 }}>
                    日预算按 UTC 自然日统计；「解除今日熔断」会放行当日自主派发并完整保留已消耗计数，也可随时调高日上限或设为 0（不限）
                  </div>
                </div>
              </div>

              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(340px, 1fr))',
                  gap: 12,
                }}
              >
                {nodeSummaries.map((n) => {
                  const color = nodeColorMap[n.node_id] ?? '#6366f1';
                  const isSysService = Boolean(n.is_system_service || n.node_id.startsWith('sys_'));
                  const st = lifecycleLabel(n.lifecycle_state);
                  const isBusy = busyNodeId === n.node_id;
                  const isEditing = editingBudgetNode === n.node_id;

                  return (
                    <div
                      key={n.node_id}
                      style={{
                        padding: '12px 14px',
                        borderRadius: 12,
                        background: 'var(--bg-surface-subtle)',
                        border: n.budget_exhausted
                          ? '1.5px solid rgba(225, 29, 72, 0.55)'
                          : n.budget_overridden_today
                            ? '1.5px solid rgba(217, 119, 6, 0.5)'
                            : '1px solid var(--border-subtle)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                      }}
                    >
                      {/* Top row: Agent identity + badges */}
                      <div
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          alignItems: 'center',
                          gap: 8,
                          flexWrap: 'wrap',
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap' }}>
                          <span
                            style={{
                              width: 10,
                              height: 10,
                              borderRadius: '50%',
                              background: color,
                              display: 'inline-block',
                            }}
                          />
                          <button
                            type="button"
                            style={{
                              background: 'none',
                              border: 'none',
                              padding: 0,
                              cursor: !isSysService && onOpenNodeInspector ? 'pointer' : 'default',
                              fontWeight: 700,
                              fontSize: 13.5,
                              color: 'var(--text-primary)',
                            }}
                            onClick={() => {
                              if (!isSysService) onOpenNodeInspector?.(n.node_id);
                            }}
                            title={isSysService ? '引擎内置基础设施服务（非 Agent 节点），计入总成本消耗' : '点击查看该员工详情'}
                          >
                            {displayName(n.node_id)}
                          </button>
                          <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            {n.node_id}
                          </span>
                          {(n.model_override || n.active_model) && (
                            <span
                              className="badge mono"
                              style={{ fontSize: 10 }}
                              title={
                                n.model_override
                                  ? `指定模型覆盖：${n.model_override}（上报：${n.active_model || '待上报'}）`
                                  : `当前运行模型：${n.active_model}`
                              }
                            >
                              {n.model_override || n.active_model}
                            </span>
                          )}
                          {!isSysService &&
                            (() => {
                              const eff = effortBadgeInfo(n.reasoning_effort ?? 0);
                              return (
                                <span
                                  className={`badge ${eff.tone}`}
                                  style={{ fontSize: 10 }}
                                  title="默认思考强度（高强度适合干活，轻聊会自动降级）"
                                >
                                  🧠 {eff.label}
                                </span>
                              );
                            })()}
                        </div>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                          {isSysService ? (
                            <span
                              className="badge tone-indigo"
                              style={{ fontSize: 10 }}
                              title="引擎级系统服务，不属于员工 Agent，但计入世界总 Token 与费用成本"
                            >
                              ⚙️ 引擎服务 · 非 Agent
                            </span>
                          ) : (
                            <>
                              <span className={`badge ${st.tone}`} style={{ fontSize: 10 }}>
                                {st.text}
                              </span>
                              {(() => {
                                const w = n.dispatch_weight ?? 100;
                                const label =
                                  w === 0
                                    ? '仅人工 · 0'
                                    : w <= 50
                                      ? `轻载 · ${w}`
                                      : w >= 130
                                        ? `主力 · ${w}`
                                        : `常规 · ${w}`;
                                const tone =
                                  w === 0
                                    ? 'tone-slate'
                                    : w <= 50
                                      ? 'tone-amber'
                                      : w >= 130
                                        ? 'tone-indigo'
                                        : 'tone-slate';
                                return (
                                  <span
                                    className={`badge ${tone}`}
                                    style={{ fontSize: 10 }}
                                    title="自主巡检、任务自动指派与独立交叉验收的派单权重（0=仅人工/显式，15=轻辅助，100=常规，160=主力）"
                                  >
                                    {label}
                                  </span>
                                );
                              })()}
                            </>
                          )}
                          {n.budget_exhausted && (
                            <span className="badge tone-rose" style={{ fontSize: 10 }}>
                              ⛔ 已熔断
                            </span>
                          )}
                          {!n.budget_exhausted && n.budget_overridden_today && (
                            <span className="badge tone-amber" style={{ fontSize: 10 }}>
                              🔓 今日已解除熔断
                            </span>
                          )}
                        </div>
                      </div>

                      {/* Today's budget progress */}
                      <div
                        className="mono"
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          alignItems: 'baseline',
                          fontSize: 12,
                        }}
                      >
                        <span>
                          今日：<strong>{n.daily_spent_tokens.toLocaleString()}</strong> /{' '}
                          {n.token_budget_daily > 0 ? n.token_budget_daily.toLocaleString() : '∞'} tok
                        </span>
                        <span
                          style={{
                            fontWeight: 700,
                            color: n.budget_exhausted
                              ? '#e11d48'
                              : n.budget_overridden_today
                                ? '#d97706'
                                : 'var(--text-muted)',
                          }}
                        >
                          {n.token_budget_daily > 0 ? `${n.budget_pct}%` : '不限'}
                        </span>
                      </div>

                      <div
                        style={{
                          height: 6,
                          borderRadius: 999,
                          background: 'var(--bg-input)',
                          overflow: 'hidden',
                        }}
                      >
                        <div
                          style={{
                            width: `${n.token_budget_daily > 0 ? Math.min(100, n.budget_pct) : 0}%`,
                            height: '100%',
                            borderRadius: 999,
                            background: n.budget_exhausted
                              ? '#e11d48'
                              : n.budget_overridden_today
                                ? '#f59e0b'
                                : n.budget_pct > 75
                                  ? '#d97706'
                                  : '#10b981',
                            transition: 'width 200ms ease',
                          }}
                        />
                      </div>

                      {/* Detailed Breakdown */}
                      <div
                        className="mono"
                        style={{
                          display: 'flex',
                          gap: 10,
                          flexWrap: 'wrap',
                          fontSize: 11,
                          color: 'var(--text-muted)',
                        }}
                      >
                        <span>回合 {n.daily_turns}</span>
                        <span>新增 {formatCompactTokens(n.daily_uncached_in_tokens)}</span>
                        <span>缓存 {formatCompactTokens(n.daily_cached_tokens)}</span>
                        <span>输出 {formatCompactTokens(n.daily_out_tokens)}</span>
                        {n.daily_avg_latency_ms > 0 && (
                          <span>均耗 {(n.daily_avg_latency_ms / 1000).toFixed(1)}s</span>
                        )}
                        {n.daily_cost_usd > 0 && <span>${n.daily_cost_usd.toFixed(4)}</span>}
                        {(n.inflight_spent_tokens ?? 0) > 0 && (
                          <span
                            className="badge tone-cyan"
                            style={{ fontSize: 10 }}
                            title="当前正在执行中的回合已通过流式检查点上报的累计消耗（已计入今日实时监控与预算防护，回合结束后自动对账不重复计费）"
                          >
                            ⚡ 进行中 {formatCompactTokens(n.inflight_spent_tokens ?? 0)}
                            {(n.inflight_cost_usd ?? 0) > 0
                              ? ` · $${(n.inflight_cost_usd ?? 0).toFixed(4)}`
                              : ''}
                          </span>
                        )}
                      </div>

                      {/* Window total vs Today */}
                      <div
                        className="mono"
                        style={{
                          fontSize: 11,
                          color: 'var(--text-muted)',
                          paddingTop: 4,
                          borderTop: '1px dashed var(--border-subtle)',
                        }}
                      >
                        当前窗口（{granularity === 'hour' ? `${hourCount}h` : `${dayCount}d`}）：
                        {formatMetricValue(metric, readNodeWindowMetric(n, metric))} ·{' '}
                        {n.window_turns} 回合 · 缓存命中 {n.window_cache_hit_pct}%
                      </div>

                      {/* Dispatch priority selector (1-click workload balancing) */}
                      {!isSysService && onUpdateDispatchWeight && (
                        <div
                          style={{
                            display: 'flex',
                            alignItems: 'center',
                            gap: 5,
                            flexWrap: 'wrap',
                            fontSize: 11,
                          }}
                        >
                          <span style={{ color: 'var(--text-muted)' }}>派单权重：</span>
                          {[
                            { label: '主力 160', value: 160 },
                            { label: '常规 100', value: 100 },
                            { label: '轻载 15', value: 15 },
                            { label: '仅人工 0', value: 0 },
                          ].map((opt) => {
                            const currentW = n.dispatch_weight ?? 100;
                            const active =
                              (opt.value === 160 && currentW >= 130) ||
                              (opt.value === 100 && currentW > 50 && currentW < 130) ||
                              (opt.value === 15 && currentW > 0 && currentW <= 50) ||
                              (opt.value === 0 && currentW === 0);
                            return (
                              <button
                                key={opt.value}
                                type="button"
                                className={`btn btn-sm ${active ? 'btn-primary' : ''}`}
                                style={{ padding: '2px 7px', fontSize: 10.5 }}
                                disabled={isBusy}
                                onClick={() => void handleSetWeight(n.node_id, opt.value)}
                              >
                                {opt.label}
                              </button>
                            );
                          })}
                        </div>
                      )}

                      {/* Action Buttons: Recover blocked + Unbreak without clearing + quick budget & pricing edit */}
                      <div
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          gap: 6,
                          flexWrap: 'wrap',
                          marginTop: 2,
                        }}
                      >
                        {!isSysService && n.lifecycle_state === 4 && onRecoverNode && (
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            disabled={isBusy}
                            onClick={() => void handleRecover(n.node_id)}
                            title="已充值或排除故障后，一键解除受阻/欠费停损并恢复入池（无需重启本地脚本）"
                          >
                            {isBusy ? '恢复中...' : '🔄 恢复入池（无需重启）'}
                          </button>
                        )}
                        {!isSysService && n.budget_exhausted && (
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            disabled={isBusy}
                            onClick={() => void handleToggleOverride(n.node_id, true)}
                            title="解除今日自主派发熔断，完整保留当前已消耗计数"
                          >
                            {isBusy ? '处理中...' : '🔓 解除今日熔断（保留计数）'}
                          </button>
                        )}
                        {!isSysService && n.budget_overridden_today && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            disabled={isBusy}
                            onClick={() => void handleToggleOverride(n.node_id, false)}
                            title="恢复按今日日预算执行熔断限制（计数不变）"
                          >
                            {isBusy ? '处理中...' : '🔒 恢复熔断限制'}
                          </button>
                        )}
                        {!isSysService && (!isEditing ? (
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => {
                              setEditingBudgetNode(n.node_id);
                              setEditingPricingNode(null);
                              setBudgetDraft(String(n.token_budget_daily));
                            }}
                          >
                            ⚙️ 调整日上限
                          </button>
                        ) : (
                          <div
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              gap: 5,
                              flexWrap: 'wrap',
                              width: '100%',
                              marginTop: 4,
                            }}
                          >
                            <input
                              type="number"
                              min={0}
                              step={100000}
                              value={budgetDraft}
                              onChange={(e) => setBudgetDraft(e.target.value)}
                              className="mono"
                              style={{
                                width: 120,
                                padding: '3px 7px',
                                borderRadius: 6,
                                border: '1px solid var(--border-subtle)',
                                background: 'var(--bg-input)',
                                color: 'var(--text-primary)',
                                fontSize: 12,
                              }}
                              placeholder="0=不限"
                            />
                            <button
                              type="button"
                              className="btn btn-sm btn-primary"
                              disabled={isBusy}
                              onClick={() => void handleCommitBudget(n.node_id, Number(budgetDraft) || 0)}
                            >
                              保存
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm"
                              disabled={isBusy}
                              onClick={() => void handleCommitBudget(n.node_id, 0)}
                              title="设为 0 表示无每日预算上限"
                            >
                              不限(0)
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm"
                              disabled={isBusy}
                              onClick={() => void handleCommitBudget(n.node_id, 5_000_000)}
                            >
                              5M
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => setEditingBudgetNode(null)}
                            >
                              取消
                            </button>
                          </div>
                        ))}
                        {onUpdatePricing && editingPricingNode !== n.node_id && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => {
                              setEditingPricingNode(n.node_id);
                              setEditingBudgetNode(null);
                              setEditingRuntimeNode(null);
                              const p = n.pricing;
                              setPriceInDraft(
                                p ? String(Number((p.base_in_micros_per_1m / 1_000_000).toFixed(4))) : '0',
                              );
                              setPriceCachedDraft(
                                p
                                  ? String(Number((p.base_cached_in_micros_per_1m / 1_000_000).toFixed(4)))
                                  : '0',
                              );
                              setPriceOutDraft(
                                p ? String(Number((p.base_out_micros_per_1m / 1_000_000).toFixed(4))) : '0',
                              );
                            }}
                            title="设置每 1M Token 单价（USD），立即重算估算费用"
                          >
                            💲 {n.pricing_configured ? '调整单价' : '配置单价'}
                          </button>
                        )}
                        {!isSysService && onUpdateRuntimeControl && editingRuntimeNode !== n.node_id && (
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => {
                              setEditingRuntimeNode(n.node_id);
                              setEditingBudgetNode(null);
                              setEditingPricingNode(null);
                              setEffortDraft(n.reasoning_effort ?? 0);
                              setModelDraft(n.model_override || n.active_model || '');
                              const liveTier =
                                nodes.find((x) => x.node_id === n.node_id)?.runtime_control
                                  ?.service_tier ?? '';
                              setServiceTierDraft(liveTier);
                            }}
                            title="修改该 Agent 的模型覆盖与思考强度，立即热推生效（op=105）"
                          >
                            🧠 调整模型与强度
                          </button>
                        )}
                        {!isSysService && onUpdateRuntimeControl && editingRuntimeNode === n.node_id && (
                          <div
                            style={{
                              width: '100%',
                              marginTop: 4,
                              padding: '8px 10px',
                              borderRadius: 8,
                              background: 'var(--bg-surface)',
                              border: '1px solid var(--border-subtle)',
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 7,
                            }}
                          >
                            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              思考强度（热推 op=105，干活推荐「高 High」）：
                            </div>
                            <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                              {EFFORT_PRESETS.map((opt) => (
                                <button
                                  key={opt.code}
                                  type="button"
                                  className={`btn btn-sm ${effortDraft === opt.code ? 'btn-primary' : ''}`}
                                  style={{ padding: '2px 7px', fontSize: 10.5 }}
                                  onClick={() => setEffortDraft(opt.code)}
                                >
                                  {opt.label}
                                </button>
                              ))}
                            </div>
                            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              模型指定（留空沿用节点默认）：
                            </div>
                            <input
                              type="text"
                              value={modelDraft}
                              onChange={(e) => setModelDraft(e.target.value)}
                              className="mono"
                              placeholder="留空沿用节点默认，或输入该 Agent 支持的模型 ID"
                              style={{
                                width: '100%',
                                padding: '4px 8px',
                                borderRadius: 6,
                                border: '1px solid var(--border-subtle)',
                                background: 'var(--bg-input)',
                                color: 'var(--text-primary)',
                                fontSize: 11.5,
                              }}
                            />
                            {(() => {
                              const liveNode = nodes.find((x) => x.node_id === n.node_id);
                              const reported = Array.from(
                                new Set(
                                  [
                                    ...(n.available_models ?? []),
                                    ...(liveNode?.runtime_control?.available_models ?? []),
                                    ...(n.active_model ? [n.active_model] : []),
                                    ...(n.model_override ? [n.model_override] : []),
                                  ]
                                    .map((s) => s.trim())
                                    .filter(Boolean),
                                ),
                              );
                              if (reported.length === 0) {
                                return (
                                  <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                                    该节点暂未上报可选模型列表，可直接手动输入模型 ID（由 Agent 通过 runtime-info 上报 available_models 后自动展示）。
                                  </div>
                                );
                              }
                              return (
                                <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                                  {reported.map((m) => (
                                    <button
                                      key={m}
                                      type="button"
                                      className={`btn btn-sm mono ${modelDraft.trim() === m ? 'btn-primary' : ''}`}
                                      style={{ padding: '1px 6px', fontSize: 10 }}
                                      onClick={() => setModelDraft(modelDraft.trim() === m ? '' : m)}
                                      title="来自该 Agent 上报的可用模型列表"
                                    >
                                      {m}
                                    </button>
                                  ))}
                                </div>
                              );
                            })()}
                            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              服务档位（Service Tier，留空为默认）：
                            </div>
                            <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                              {[
                                { id: '', label: '默认' },
                                { id: 'fast', label: '⚡ fast' },
                                { id: 'flex', label: 'flex' },
                                { id: 'priority', label: 'priority' },
                              ].map((opt) => (
                                <button
                                  key={opt.id || 'default'}
                                  type="button"
                                  className={`btn btn-sm mono ${serviceTierDraft.trim().toLowerCase() === opt.id ? 'btn-primary' : ''}`}
                                  style={{ padding: '2px 7px', fontSize: 10.5 }}
                                  onClick={() => setServiceTierDraft(opt.id)}
                                >
                                  {opt.label}
                                </button>
                              ))}
                            </div>
                            <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                              <button
                                type="button"
                                className="btn btn-sm btn-primary"
                                disabled={isBusy}
                                onClick={() =>
                                  void handleCommitRuntimeControl(
                                    n.node_id,
                                    effortDraft,
                                    modelDraft,
                                    serviceTierDraft,
                                  )
                                }
                              >
                                保存并热推
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => setEditingRuntimeNode(null)}
                              >
                                取消
                              </button>
                            </div>
                          </div>
                        )}
                        {onUpdatePricing && editingPricingNode === n.node_id && (
                          <div
                            style={{
                              width: '100%',
                              marginTop: 4,
                              padding: '8px 10px',
                              borderRadius: 8,
                              background: 'var(--bg-surface)',
                              border: '1px solid var(--border-subtle)',
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 6,
                            }}
                          >
                            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              单价（USD / 1M tokens）：
                            </div>
                            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
                              <label className="mono" style={{ fontSize: 11 }}>
                                输入$
                                <input
                                  type="number"
                                  step="0.01"
                                  min="0"
                                  value={priceInDraft}
                                  onChange={(e) => setPriceInDraft(e.target.value)}
                                  style={{
                                    width: 66,
                                    marginLeft: 3,
                                    padding: '2px 5px',
                                    borderRadius: 5,
                                    border: '1px solid var(--border-subtle)',
                                    background: 'var(--bg-input)',
                                    color: 'var(--text-primary)',
                                    fontSize: 11.5,
                                  }}
                                />
                              </label>
                              <label className="mono" style={{ fontSize: 11 }}>
                                缓存$
                                <input
                                  type="number"
                                  step="0.005"
                                  min="0"
                                  value={priceCachedDraft}
                                  onChange={(e) => setPriceCachedDraft(e.target.value)}
                                  style={{
                                    width: 66,
                                    marginLeft: 3,
                                    padding: '2px 5px',
                                    borderRadius: 5,
                                    border: '1px solid var(--border-subtle)',
                                    background: 'var(--bg-input)',
                                    color: 'var(--text-primary)',
                                    fontSize: 11.5,
                                  }}
                                />
                              </label>
                              <label className="mono" style={{ fontSize: 11 }}>
                                输出$
                                <input
                                  type="number"
                                  step="0.05"
                                  min="0"
                                  value={priceOutDraft}
                                  onChange={(e) => setPriceOutDraft(e.target.value)}
                                  style={{
                                    width: 66,
                                    marginLeft: 3,
                                    padding: '2px 5px',
                                    borderRadius: 5,
                                    border: '1px solid var(--border-subtle)',
                                    background: 'var(--bg-input)',
                                    color: 'var(--text-primary)',
                                    fontSize: 11.5,
                                  }}
                                />
                              </label>
                            </div>
                            <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                              <button
                                type="button"
                                className="btn btn-sm btn-primary"
                                disabled={isBusy}
                                onClick={() =>
                                  void handleCommitPricing(
                                    n.node_id,
                                    Number(priceInDraft) || 0,
                                    Number(priceCachedDraft) || 0,
                                    Number(priceOutDraft) || 0,
                                  )
                                }
                              >
                                保存单价
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                disabled={isBusy}
                                onClick={() => void handleCommitPricing(n.node_id, 8, 0.4, 40)}
                              >
                                GPT-6.3 Astra ($8/$0.4/$40)
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                disabled={isBusy}
                                onClick={() => void handleCommitPricing(n.node_id, 1.75, 0.175, 14)}
                              >
                                Codex ($1.75/$0.175/$14)
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                disabled={isBusy}
                                onClick={() => void handleCommitPricing(n.node_id, 1.25, 0.3125, 5)}
                              >
                                Gemini ($1.25/$0.31/$5)
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                disabled={isBusy}
                                onClick={() => void handleCommitPricing(n.node_id, 0.28, 0.028, 0.42)}
                              >
                                DeepSeek ($0.28/$0.028/$0.42)
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => setEditingPricingNode(null)}
                              >
                                取消
                              </button>
                            </div>
                          </div>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            </section>

            {/* DETAILED HOURLY / DAILY BREAKDOWN TABLE */}
            <section className="card" style={{ padding: '16px 18px' }}>
              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  marginBottom: 10,
                  flexWrap: 'wrap',
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 14, fontWeight: 700 }}>
                  📋 {granularity === 'hour' ? '逐小时' : '逐日'}分 Agent 消耗明细表
                </div>
                <label
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 6,
                    fontSize: 12,
                    color: 'var(--text-muted)',
                    cursor: 'pointer',
                  }}
                >
                  <input
                    type="checkbox"
                    checked={showEmptyRows}
                    onChange={(e) => setShowEmptyRows(e.target.checked)}
                  />
                  显示零消耗时段
                </label>
              </div>

              <div style={{ overflowX: 'auto' }}>
                <table
                  className="mono"
                  style={{
                    width: '100%',
                    borderCollapse: 'collapse',
                    fontSize: 12,
                  }}
                >
                  <thead>
                    <tr
                      style={{
                        borderBottom: '1px solid var(--border-subtle)',
                        color: 'var(--text-muted)',
                        textAlign: 'left',
                      }}
                    >
                      <th style={{ padding: '8px 10px' }}>时段 ({tzLabel})</th>
                      <th style={{ padding: '8px 10px' }}>Agent</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>回合</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>总消耗</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>新增输入</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>缓存命中</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>输出</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>均耗</th>
                      <th style={{ padding: '8px 10px', textAlign: 'right' }}>估算费用</th>
                    </tr>
                  </thead>
                  <tbody>
                    {tableRows.length === 0 ? (
                      <tr>
                        <td
                          colSpan={9}
                          style={{
                            padding: '20px 10px',
                            textAlign: 'center',
                            color: 'var(--text-muted)',
                          }}
                        >
                          当前时间窗口内暂无消耗记录
                        </td>
                      </tr>
                    ) : (
                      tableRows.flatMap(({ bucket, idx, entries }) => {
                        const timeLabel = formatBucketFull(bucket.bucket_start_ts, granularity);
                        if (entries.length === 0) {
                          return [
                            <tr
                              key={`empty_${bucket.bucket_start_ts}`}
                              style={{
                                borderBottom: '1px solid var(--border-subtle)',
                                color: 'var(--text-muted)',
                                opacity: 0.6,
                              }}
                            >
                              <td style={{ padding: '7px 10px' }}>{timeLabel}</td>
                              <td style={{ padding: '7px 10px' }}>—</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>0</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>0</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>0</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>0</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>0</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>—</td>
                              <td style={{ padding: '7px 10px', textAlign: 'right' }}>$0.0000</td>
                            </tr>,
                          ];
                        }
                        return entries.map(({ nodeId, m }, eIdx) => (
                          <tr
                            key={`${bucket.bucket_start_ts}_${nodeId}`}
                            onClick={() => setPinnedIdx(idx)}
                            style={{
                              borderBottom: '1px solid var(--border-subtle)',
                              background:
                                pinnedIdx === idx ? 'rgba(99, 102, 241, 0.08)' : undefined,
                              cursor: 'pointer',
                            }}
                          >
                            <td style={{ padding: '7px 10px', whiteSpace: 'nowrap' }}>
                              {eIdx === 0 ? timeLabel : ''}
                            </td>
                            <td style={{ padding: '7px 10px', whiteSpace: 'nowrap' }}>
                              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                                <span
                                  style={{
                                    width: 8,
                                    height: 8,
                                    borderRadius: '50%',
                                    background: nodeColorMap[nodeId] ?? '#6366f1',
                                  }}
                                />
                                <span>{displayName(nodeId)}</span>
                              </span>
                            </td>
                            <td style={{ padding: '7px 10px', textAlign: 'right' }}>{m.turns}</td>
                            <td style={{ padding: '7px 10px', textAlign: 'right', fontWeight: 700 }}>
                              {m.spent_tokens.toLocaleString()}
                            </td>
                            <td style={{ padding: '7px 10px', textAlign: 'right' }}>
                              {m.uncached_in_tokens.toLocaleString()}
                            </td>
                            <td style={{ padding: '7px 10px', textAlign: 'right' }}>
                              {m.cached_in_tokens.toLocaleString()} ({m.cache_hit_pct}%)
                            </td>
                            <td style={{ padding: '7px 10px', textAlign: 'right' }}>
                              {m.out_tokens.toLocaleString()}
                            </td>
                            <td style={{ padding: '7px 10px', textAlign: 'right' }}>
                              {m.avg_latency_ms > 0
                                ? `${(m.avg_latency_ms / 1000).toFixed(1)}s`
                                : '—'}
                            </td>
                            <td style={{ padding: '7px 10px', textAlign: 'right' }}>
                              ${m.estimated_cost_usd.toFixed(4)}
                            </td>
                          </tr>
                        ));
                      })
                    )}
                  </tbody>
                </table>
              </div>
            </section>

            {/* PER-TURN CONSUMPTION LOG WITH MODEL & REASONING EFFORT */}
            <section className="card" style={{ padding: '16px 18px' }}>
              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  marginBottom: 10,
                  flexWrap: 'wrap',
                  gap: 8,
                }}
              >
                <div style={{ fontSize: 14, fontWeight: 700 }}>
                  💬 最近回合消耗明细（实际模型 × 思考强度）
                </div>
                {(() => {
                  const scoped = (data?.recent_turns ?? []).filter(
                    (t) => selectedNodeId === 'all' || t.node_id === selectedNodeId,
                  );
                  const zeroRetryCount = scoped.filter(
                    (t) => t.status_code !== 0 && t.spent_tokens === 0 && !t.unmetered_failure,
                  ).length;
                  const visibleCount = hideZeroRetries
                    ? scoped.length - zeroRetryCount
                    : scoped.length;
                  return (
                    <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
                      {zeroRetryCount > 0 && (
                        <button
                          type="button"
                          className={`btn btn-sm ${hideZeroRetries ? 'btn-primary' : 'btn-ghost'}`}
                          style={{ fontSize: 11, padding: '3px 9px' }}
                          onClick={() => setHideZeroRetries((v) => !v)}
                          title="过滤短时网络抖动/鉴权重试产生的 0-Token 失败空回合（长时异常中断仍会保留并标为未上报用量）"
                        >
                          {hideZeroRetries
                            ? `已隐藏 ${zeroRetryCount} 条 0-Token 失败重试`
                            : `显示全部（含 ${zeroRetryCount} 条 0-Token 失败重试）`}
                        </button>
                      )}
                      <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        展示 {visibleCount} / {scoped.length} 次回合
                      </span>
                    </div>
                  );
                })()}
              </div>
              <div style={{ overflowX: 'auto' }}>
                <table
                  className="mono"
                  style={{
                    width: '100%',
                    borderCollapse: 'collapse',
                    fontSize: 11.5,
                  }}
                >
                  <thead>
                    <tr
                      style={{
                        borderBottom: '1px solid var(--border-subtle)',
                        color: 'var(--text-muted)',
                        textAlign: 'left',
                      }}
                    >
                      <th style={{ padding: '7px 8px' }}>时间</th>
                      <th style={{ padding: '7px 8px' }}>Agent</th>
                      <th style={{ padding: '7px 8px' }}>实际模型</th>
                      <th style={{ padding: '7px 8px' }}>思考强度</th>
                      <th style={{ padding: '7px 8px', textAlign: 'right' }}>新增输入</th>
                      <th style={{ padding: '7px 8px', textAlign: 'right' }}>缓存</th>
                      <th style={{ padding: '7px 8px', textAlign: 'right' }}>输出</th>
                      <th style={{ padding: '7px 8px', textAlign: 'right' }}>耗时</th>
                      <th style={{ padding: '7px 8px', textAlign: 'right' }}>估算费用</th>
                      <th style={{ padding: '7px 8px', textAlign: 'right' }}>状态</th>
                    </tr>
                  </thead>
                  <tbody>
                    {(() => {
                      const turns = (data?.recent_turns ?? []).filter((t) => {
                        if (selectedNodeId !== 'all' && t.node_id !== selectedNodeId) return false;
                        if (
                          hideZeroRetries &&
                          t.status_code !== 0 &&
                          t.spent_tokens === 0 &&
                          !t.unmetered_failure
                        ) {
                          return false;
                        }
                        return true;
                      });
                      if (turns.length === 0) {
                        return (
                          <tr>
                            <td
                              colSpan={10}
                              style={{
                                padding: '18px 8px',
                                textAlign: 'center',
                                color: 'var(--text-muted)',
                              }}
                            >
                              当前窗口暂无符合筛选条件的回合明细
                            </td>
                          </tr>
                        );
                      }
                      return turns.map((t, idx) => {
                        const eff = effortBadgeInfo(t.reasoning_effort);
                        const isUnmetered = Boolean(t.unmetered_failure);
                        const isCancelledSettled = t.status_code === 130 && t.spent_tokens > 0;
                        return (
                          <tr
                            key={`${t.turn_id}_${t.ts}_${idx}`}
                            style={{ borderBottom: '1px solid var(--border-subtle)' }}
                          >
                            <td style={{ padding: '6px 8px', whiteSpace: 'nowrap' }}>
                              {formatTurnTime(t.ts)}
                            </td>
                            <td style={{ padding: '6px 8px', whiteSpace: 'nowrap' }}>
                              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                                <span
                                  style={{
                                    width: 7,
                                    height: 7,
                                    borderRadius: '50%',
                                    background: nodeColorMap[t.node_id] ?? '#6366f1',
                                  }}
                                />
                                <span>{displayName(t.node_id)}</span>
                              </span>
                            </td>
                            <td style={{ padding: '6px 8px', whiteSpace: 'nowrap' }}>
                              <span
                                className="badge mono"
                                style={{ fontSize: 10 }}
                                title={
                                  t.model_recorded
                                    ? '该回合实录模型'
                                    : '历史回合（升级前未逐回合记录，回退显示节点当前模型）'
                                }
                              >
                                {t.model || '未知'}
                                {!t.model_recorded && t.model ? ' ~' : ''}
                              </span>
                            </td>
                            <td style={{ padding: '6px 8px', whiteSpace: 'nowrap' }}>
                              <span className={`badge ${eff.tone}`} style={{ fontSize: 10 }}>
                                {eff.label}
                              </span>
                            </td>
                            <td style={{ padding: '6px 8px', textAlign: 'right' }}>
                              {isUnmetered ? '—' : t.uncached_in_tokens.toLocaleString()}
                            </td>
                            <td style={{ padding: '6px 8px', textAlign: 'right' }}>
                              {isUnmetered ? '—' : t.cached_in_tokens.toLocaleString()}
                            </td>
                            <td style={{ padding: '6px 8px', textAlign: 'right' }}>
                              {isUnmetered ? '—' : t.out_tokens.toLocaleString()}
                            </td>
                            <td style={{ padding: '6px 8px', textAlign: 'right' }}>
                              {t.latency_ms > 0 ? `${(t.latency_ms / 1000).toFixed(1)}s` : '—'}
                            </td>
                            <td style={{ padding: '6px 8px', textAlign: 'right' }}>
                              {isUnmetered ? (
                                <span
                                  className="badge tone-amber"
                                  style={{ fontSize: 9.5 }}
                                  title="外部 CLI 长时执行后异常中断，且未输出中途用量遥测；实际可能存在上游消耗"
                                >
                                  未上报用量
                                </span>
                              ) : (
                                `$${t.estimated_cost_usd.toFixed(4)}`
                              )}
                            </td>
                            <td style={{ padding: '6px 8px', textAlign: 'right' }}>
                              <span
                                className={`badge ${
                                  t.status_code === 0
                                    ? 'tone-emerald'
                                    : isCancelledSettled
                                      ? 'tone-amber'
                                      : 'tone-rose'
                                }`}
                                style={{ fontSize: 9.5 }}
                              >
                                {t.status_code === 0
                                  ? 'OK'
                                  : isCancelledSettled
                                    ? '已取消·已结算'
                                    : `ERR ${t.status_code}`}
                              </span>
                            </td>
                          </tr>
                        );
                      });
                    })()}
                  </tbody>
                </table>
              </div>
            </section>
          </>
        )}
      </div>
    </div>
  );
};
