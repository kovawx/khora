import { useEffect, useMemo, useState } from 'react';
import { MarkdownBlock } from './MarkdownBlock';
import { copyTextToClipboard } from '../clipboard';
import {
  AlertTriangle,
  Brain,
  Check,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Clock,
  Copy,
  Database,
  Download,
  FileText,
  History,
  Pin,
  RefreshCw,
  Search,
  ShieldCheck,
  Sparkles,
  Wrench,
  X,
} from 'lucide-react';
import type {
  ChatMessage,
  ConsoleMode,
  MemoryCard,
  NodeMeta,
  NodeRecordItem,
  PhaseCode,
  Space,
  TurnPhaseTrace,
  UsageStats,
} from '../types';
import {
  APPROVAL_DECISION_DICT,
  ERR_CODE_DICT,
  LIFECYCLE_DICT,
  MEM_SCOPE_DICT,
  MEM_TIER_DICT,
  OP_CODE_DICT,
  PHASE_CODE_DICT,
  REASONING_EFFORT_DICT,
  REASON_DICT,
  STIMULUS_KIND_DICT,
  formatCodeLabel,
  formatLifecycleComposite,
  lookupEntry,
} from '../dictionary';

export type RecordCategory = 'all' | 'trajectory' | 'thinking' | 'tools' | 'activity' | 'memory';

export interface AgentRecordsViewProps {
  mode: ConsoleMode;
  node: NodeMeta;
  spaces: Space[];
  records: NodeRecordItem[];
  loading: boolean;
  hasMore: boolean;
  nextBeforeSeq: number | null;
  messages: ChatMessage[];
  memoryCards: MemoryCard[];
  activePhase?: PhaseCode;
  showRawCodes: boolean;
  onRefresh: (nodeId: string) => void | Promise<void>;
  onLoadMore: (nodeId: string, beforeSeq: number) => void | Promise<void>;
}

function asRecord(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asString(value: unknown, fallback = ''): string {
  return typeof value === 'string' ? value : fallback;
}

function asNumber(value: unknown, fallback = 0): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

function tryParseJsonRecord(raw: string): Record<string, unknown> | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith('{') || !trimmed.endsWith('}')) return null;
  try {
    const parsed: unknown = JSON.parse(trimmed);
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function normalizeDedupText(raw: string): string {
  return raw
    .trim()
    .replace(/^[“”"'「」『』]+|[“”"'「」『』]+$/g, '')
    .replace(/\s+/g, ' ');
}

function extractPhases(payload: Record<string, unknown>): TurnPhaseTrace[] {
  const raw = payload.phases;
  if (!Array.isArray(raw)) return [];
  const out: TurnPhaseTrace[] = [];
  for (const item of raw) {
    const obj = asRecord(item);
    const code = asNumber(obj.phase_code, -1);
    const text =
      typeof obj.content === 'string'
        ? obj.content
        : typeof obj.text === 'string'
          ? obj.text
          : '';
    if ((code === 0 || code === 1 || code === 2 || code === 3) && text.trim().length > 0) {
      out.push({ phase_code: code as PhaseCode, content: text });
    }
  }
  return out;
}

function extractUsage(payload: Record<string, unknown>): UsageStats | null {
  const raw = asRecord(payload.usage);
  if (
    typeof raw.in_tokens === 'number' ||
    typeof raw.out_tokens === 'number' ||
    typeof raw.latency_ms === 'number'
  ) {
    return {
      in_tokens: asNumber(raw.in_tokens, 0),
      cached_in_tokens: asNumber(raw.cached_in_tokens, 0),
      out_tokens: asNumber(raw.out_tokens, 0),
      latency_ms: asNumber(raw.latency_ms, 0),
    };
  }
  return null;
}

function formatRecordTime(ts: number): string {
  if (!ts) return '--:--:--';
  const d = new Date(ts * 1000);
  const now = new Date();
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) {
    return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  }
  return d.toLocaleString([], {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function getLivePhasePresentation(phase: PhaseCode): { text: string; tone: string } {
  switch (phase) {
    case 1:
      return { text: '🧠 正在深度思考...', tone: 'violet' };
    case 2:
      return { text: '🔧 正在执行工具...', tone: 'blue' };
    case 3:
      return { text: '✅ 正在校验结果...', tone: 'amber' };
    default:
      return { text: '✍️ 正在流式输出...', tone: 'emerald' };
  }
}

function getPhaseDisplayMeta(phaseCode: PhaseCode): {
  icon: string;
  title: string;
  className: string;
} {
  switch (phaseCode) {
    case 1:
      return { icon: '💭', title: '思考推演', className: 'phase-think' };
    case 2:
      return { icon: '🔧', title: '工具调用', className: 'phase-tool' };
    case 3:
      return { icon: '✅', title: '结果校验', className: 'phase-verify' };
    default:
      return { icon: '💬', title: '输出结论', className: 'phase-output' };
  }
}

function buildSearchableText(rec: NodeRecordItem): string {
  const parts: string[] = [
    rec.event_id,
    rec.space_id ?? '',
    rec.actor_id,
    String(rec.op),
    lookupEntry(OP_CODE_DICT, rec.op).label,
  ];
  const p = rec.payload;
  if (typeof p.output === 'string') parts.push(p.output);
  if (typeof p.content === 'string') parts.push(p.content);
  if (typeof p.tool_id === 'string') parts.push(p.tool_id);
  if (typeof p.turn_id === 'string') parts.push(p.turn_id);
  if (typeof p.from_id === 'string') parts.push(p.from_id);
  if (typeof p.approval_id === 'string') parts.push(p.approval_id);
  if (typeof p.trajectory_kind === 'string') parts.push(p.trajectory_kind);
  if (typeof p.source_node_id === 'string') parts.push(p.source_node_id);
  if (typeof p.room_id === 'string') parts.push(p.room_id);
  if (typeof p.stimulus_kind === 'number') {
    parts.push(lookupEntry(STIMULUS_KIND_DICT, p.stimulus_kind).label);
  }
  const dataObj = asRecord(p.data);
  if (typeof dataObj.thought === 'string') parts.push(dataObj.thought);
  if (typeof dataObj.text === 'string') parts.push(dataObj.text);
  if (typeof dataObj.content === 'string') parts.push(dataObj.content);
  if (typeof dataObj.reason === 'string') parts.push(dataObj.reason);
  if (typeof dataObj.direction === 'string') parts.push(dataObj.direction);
  if (typeof dataObj.action === 'string') parts.push(dataObj.action);
  if (typeof dataObj.note === 'string') parts.push(dataObj.note);
  for (const ph of extractPhases(p)) {
    parts.push(ph.content);
  }
  if (p.args !== undefined) {
    try {
      parts.push(JSON.stringify(p.args));
    } catch {
      // ignore circular
    }
  }
  if (p.result !== undefined) {
    try {
      parts.push(JSON.stringify(p.result));
    } catch {
      // ignore circular
    }
  }
  return parts.join(' ').toLowerCase();
}

export function AgentRecordsView({
  mode,
  node,
  spaces,
  records,
  loading,
  hasMore,
  nextBeforeSeq,
  messages,
  memoryCards,
  activePhase,
  showRawCodes,
  onRefresh,
  onLoadMore,
}: AgentRecordsViewProps) {
  const [category, setCategory] = useState<RecordCategory>('all');
  const [query, setQuery] = useState('');
  const [expandedPhases, setExpandedPhases] = useState<Record<string, boolean>>({});
  const [expandedJson, setExpandedJson] = useState<Record<string, boolean>>({});
  const [copiedId, setCopiedId] = useState<string | null>(null);

  // Reset per-node expanded overrides when switching nodes so newest turn is auto-expanded cleanly
  useEffect(() => {
    setExpandedPhases({});
    setExpandedJson({});
  }, [node.node_id]);

  // Active streaming messages for live thinking banner:
  // Never display stale streaming cards once the node has left Busy/WaitingApproval
  // or once a persisted op=204 TurnDone record already exists for that turn_id.
  const streamingMessages = useMemo(() => {
    if (node.lifecycle_state !== 3 && node.lifecycle_state !== 4) {
      return [];
    }
    const completedTurnIds = new Set<string>();
    for (const r of records) {
      if (r.op === 204) {
        const tid = asString(r.payload.turn_id);
        if (tid) completedTurnIds.add(tid);
      }
    }
    return messages.filter(
      (m) =>
        m.node_id === node.node_id &&
        m.role === 'assistant' &&
        m.streaming &&
        (!m.turn_id || !completedTurnIds.has(m.turn_id)),
    );
  }, [messages, records, node.node_id, node.lifecycle_state]);

  // Merge backend/demo records with any completed session ChatMessages not yet represented by op=204
  const mergedRecords = useMemo<NodeRecordItem[]>(() => {
    const existingTurnIds = new Set<string>();
    for (const r of records) {
      if (r.op === 204) {
        const tid = asString(r.payload.turn_id);
        if (tid) existingTurnIds.add(tid);
      }
    }

    const synthesized: NodeRecordItem[] = [];
    let synthIdx = 0;
    for (const m of messages) {
      if (m.node_id !== node.node_id || m.role !== 'assistant' || m.streaming) continue;
      const tid = m.turn_id ?? m.id;
      if (existingTurnIds.has(tid)) continue;
      existingTurnIds.add(tid);
      const phases: TurnPhaseTrace[] = (m.phases ?? [])
        .filter((seg) => seg.phase_code !== 0 && seg.text.trim().length > 0)
        .map((seg) => ({ phase_code: seg.phase_code, content: seg.text }));
      synthesized.push({
        seq_id: -1000 - synthIdx++,
        event_id: `session_${tid}`,
        space_id: m.space_id,
        actor_id: m.node_id,
        op: 204,
        payload: {
          turn_id: tid,
          status_code: 0,
          output: m.content,
          usage: m.usage,
          phases,
        },
        ts: m.ts,
      });
    }

    const combined = [...records, ...synthesized];
    combined.sort((a, b) => {
      if (b.ts !== a.ts) return b.ts - a.ts;
      return b.seq_id - a.seq_id;
    });
    return combined;
  }, [records, messages, node.node_id]);

  // Relevant MemoryCards for this node: private, global, or shared in spaces this node belongs to
  const nodeSpaceIds = useMemo(() => {
    const set = new Set<string>();
    for (const sp of spaces) {
      if (sp.member_ids.includes(node.node_id)) set.add(sp.space_id);
    }
    return set;
  }, [spaces, node.node_id]);

  const nodeMemoryCards = useMemo(() => {
    const matched = memoryCards.filter(
      (c) =>
        c.owner_id === node.node_id ||
        c.mem_scope === 2 ||
        (c.mem_scope === 1 && nodeSpaceIds.has(c.owner_id)),
    );
    return [...matched].sort((a, b) => {
      if (a.owner_id === node.node_id && b.owner_id !== node.node_id) return -1;
      if (b.owner_id === node.node_id && a.owner_id !== node.node_id) return 1;
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      return b.heat_score - a.heat_score;
    });
  }, [memoryCards, node.node_id, nodeSpaceIds]);

  const isPerceptionOrMonologue407 = (rec: NodeRecordItem): boolean => {
    if (rec.op !== 407) return false;
    const kind = asString(rec.payload.trajectory_kind, 'stimulus');
    return (
      kind === 'stimulus' ||
      kind === 'inner_thought' ||
      kind === 'step_aside' ||
      kind === 'world_interact' ||
      kind === 'agent_action'
    );
  };

  const isInternalServiceTurn = (rec: NodeRecordItem): boolean => {
    if (rec.op !== 204) return false;
    const turnId = asString(rec.payload.turn_id);
    return turnId.startsWith('t_mem_') || Boolean(rec.payload.service_kind);
  };

  const extractThinkingMonologueText = (rec: NodeRecordItem): string => {
    if (rec.op !== 204 || isInternalServiceTurn(rec)) return '';
    return extractPhases(rec.payload)
      .filter((p) => p.phase_code === 1 && p.content.trim().length > 0)
      .map((p) => p.content.trim())
      .join('\n\n');
  };

  // Deduplicate paired records in the "全部" overview so one sensory reflex does not show
  // both an auto-captured op=407 inner_thought AND an identical op=204 TurnDone (or both a
  // structured op=407 stimulus AND its raw JSON op=201 dispatch wrapper).
  const allTabDedup = useMemo(() => {
    const suppressedInAll = new Set<string>();
    const mergedUsageByEventId = new Map<string, UsageStats>();
    const mergedSpaceByEventId = new Map<string, string>();

    const stimulus407Ids = new Set<string>();
    const turnDoneRecords: NodeRecordItem[] = [];
    const autoThoughtRecords: NodeRecordItem[] = [];

    for (const rec of mergedRecords) {
      if (rec.op === 407) {
        const trajKind = asString(rec.payload.trajectory_kind, 'stimulus');
        if (trajKind === 'stimulus') {
          stimulus407Ids.add(rec.event_id);
        } else if (trajKind === 'inner_thought') {
          const data = asRecord(rec.payload.data);
          if (Boolean(rec.payload.auto_captured || data.auto_captured)) {
            autoThoughtRecords.push(rec);
          }
        }
      } else if (rec.op === 204 && !isInternalServiceTurn(rec)) {
        turnDoneRecords.push(rec);
      }
    }

    // 1. Pair auto-captured inner_thought (op=407) with its identical TurnDone (op=204)
    const matchedTurnIds = new Set<string>();
    for (const rec407 of autoThoughtRecords) {
      const p = rec407.payload;
      const data = asRecord(p.data);
      const thoughtNorm = normalizeDedupText(
        asString(data.thought) ||
          asString(p.thought) ||
          asString(data.text) ||
          asString(p.text) ||
          asString(data.content) ||
          asString(p.content),
      );
      if (thoughtNorm.length < 2) continue;

      let bestMatch: NodeRecordItem | null = null;
      let bestDelta = Infinity;
      for (const rec204 of turnDoneRecords) {
        if (matchedTurnIds.has(rec204.event_id)) continue;
        const delta = Math.abs(rec407.ts - rec204.ts);
        if (delta > 8) continue;
        const outNorm = normalizeDedupText(asString(rec204.payload.output));
        if (!outNorm) continue;
        const sameText =
          outNorm === thoughtNorm ||
          (thoughtNorm.length >= 6 &&
            (outNorm.startsWith(thoughtNorm) || thoughtNorm.startsWith(outNorm)));
        if (sameText && delta < bestDelta) {
          bestDelta = delta;
          bestMatch = rec204;
        }
      }

      if (bestMatch) {
        matchedTurnIds.add(bestMatch.event_id);
        const hasThoughtPhases = extractPhases(bestMatch.payload).some(
          (ph) => ph.phase_code !== 0,
        );
        if (hasThoughtPhases) {
          // Keep the richer TurnDone card (with reasoning/tool accordion) in "全部"
          suppressedInAll.add(rec407.event_id);
        } else {
          // Keep the cleaner auto-captured monologue card and carry over token/latency stats
          suppressedInAll.add(bestMatch.event_id);
          const usage = extractUsage(bestMatch.payload);
          if (usage) mergedUsageByEventId.set(rec407.event_id, usage);
          if (bestMatch.space_id) mergedSpaceByEventId.set(rec407.event_id, bestMatch.space_id);
        }
      }
    }

    // 2. Suppress raw op=201 world_stimulus envelope when the structured op=407 stimulus card exists
    for (const rec of mergedRecords) {
      if (rec.op !== 201) continue;
      const fromId = asString(rec.payload.from_id) || rec.actor_id;
      if (fromId !== 'world_stimulus') continue;
      const parsed = tryParseJsonRecord(asString(rec.payload.content));
      const stimEventId = parsed ? asString(parsed.event_id) : '';
      if (stimEventId && stimulus407Ids.has(stimEventId)) {
        suppressedInAll.add(rec.event_id);
      }
    }

    return { suppressedInAll, mergedUsageByEventId, mergedSpaceByEventId };
  }, [mergedRecords]);

  const categoryCounts = useMemo(() => {
    let trajectory = 0;
    let thinking = streamingMessages.length;
    let tools = 0;
    let activity = 0;
    for (const rec of mergedRecords) {
      const isSensory407 = isPerceptionOrMonologue407(rec);
      const isServiceTurn = isInternalServiceTurn(rec);
      const hasTurnMonologue = rec.op === 204 && !isServiceTurn && extractThinkingMonologueText(rec).length > 0;
      if (isSensory407 || hasTurnMonologue) trajectory++;
      const nonOutputPhases =
        rec.op === 204 && !isServiceTurn
          ? extractPhases(rec.payload).filter((p) => p.phase_code !== 0)
          : [];
      if (rec.op === 204 && !isServiceTurn && nonOutputPhases.length > 0) thinking++;
      if (
        rec.op === 207 ||
        rec.op === 208 ||
        rec.op === 209 ||
        rec.op === 404 ||
        nonOutputPhases.some((p) => p.phase_code === 2)
      ) {
        tools++;
      }
      if (rec.op === 104 || rec.op === 105 || isServiceTurn || (rec.op === 407 && !isSensory407)) {
        activity++;
      }
    }
    const meaningfulAll = mergedRecords.filter(
      (rec) =>
        rec.op !== 104 &&
        rec.op !== 105 &&
        rec.op !== 403 &&
        !isInternalServiceTurn(rec) &&
        !allTabDedup.suppressedInAll.has(rec.event_id),
    ).length;
    return {
      all: meaningfulAll + streamingMessages.length,
      trajectory,
      thinking,
      tools,
      activity,
      memory: nodeMemoryCards.length,
    };
  }, [mergedRecords, nodeMemoryCards.length, streamingMessages.length, allTabDedup]);

  const normalizedQuery = query.trim().toLowerCase();

  const filteredRecords = useMemo(() => {
    return mergedRecords.filter((rec) => {
      const isSensory407 = isPerceptionOrMonologue407(rec);
      const isServiceTurn = isInternalServiceTurn(rec);
      const nonOutputPhases =
        rec.op === 204 && !isServiceTurn
          ? extractPhases(rec.payload).filter((p) => p.phase_code !== 0)
          : [];
      if (category === 'all') {
        // Hide noisy lifecycle state transitions (sleep/wake/offline op=104, meta sync op=105,
        // raw stream op=403), internal memory curation turns (t_mem_*), and deduplicated pairs.
        if (
          rec.op === 104 ||
          rec.op === 105 ||
          rec.op === 403 ||
          isServiceTurn ||
          allTabDedup.suppressedInAll.has(rec.event_id)
        ) {
          return false;
        }
      } else if (category === 'trajectory') {
        const hasTurnMonologue = rec.op === 204 && !isServiceTurn && extractThinkingMonologueText(rec).length > 0;
        if (!isSensory407 && !hasTurnMonologue) return false;
      } else if (category === 'thinking') {
        if (rec.op !== 204 || isServiceTurn || nonOutputPhases.length === 0) return false;
      } else if (category === 'tools') {
        const isToolOp = rec.op === 207 || rec.op === 208 || rec.op === 209 || rec.op === 404;
        const hasToolPhase = rec.op === 204 && !isServiceTurn && nonOutputPhases.some((p) => p.phase_code === 2);
        if (!isToolOp && !hasToolPhase) return false;
      } else if (category === 'activity') {
        if (rec.op !== 104 && rec.op !== 105 && !isServiceTurn && !(rec.op === 407 && !isSensory407)) return false;
      } else if (category === 'memory') {
        return false;
      }

      if (normalizedQuery && !buildSearchableText(rec).includes(normalizedQuery)) {
        return false;
      }
      return true;
    });
  }, [mergedRecords, category, normalizedQuery, allTabDedup]);

  const filteredMemoryCards = useMemo(() => {
    if (!normalizedQuery) return nodeMemoryCards;
    return nodeMemoryCards.filter((card) => {
      const hay = [
        card.card_id,
        card.summary,
        card.owner_id,
        ...card.entity_ids,
        ...card.source_event_ids,
      ]
        .join(' ')
        .toLowerCase();
      return hay.includes(normalizedQuery);
    });
  }, [nodeMemoryCards, normalizedQuery]);

  // Default all turn phase accordions to collapsed so multi-step tool traces never blow out the viewport
  const isPhasesExpanded = (eventId: string): boolean => {
    return Boolean(expandedPhases[eventId]);
  };

  // Fallback KPI stats derived from op=204 records when node.empirical hasn't been populated yet
  const effectiveKpi = useMemo(() => {
    if (node.empirical.tasks_total > 0) {
      return {
        tasksOk: node.empirical.tasks_ok,
        tasksTotal: node.empirical.tasks_total,
        avgLatencyMs: node.empirical.avg_latency_ms,
      };
    }
    const doneTurns = mergedRecords.filter((r) => r.op === 204);
    let ok = 0;
    let latencySum = 0;
    let latencyCount = 0;
    for (const r of doneTurns) {
      const status = typeof r.payload.status_code === 'number' ? r.payload.status_code : 0;
      if (status === 0) ok++;
      const usage = r.payload.usage as { latency_ms?: unknown } | undefined;
      if (usage && typeof usage.latency_ms === 'number' && usage.latency_ms > 0) {
        latencySum += usage.latency_ms;
        latencyCount++;
      }
    }
    return {
      tasksOk: ok,
      tasksTotal: doneTurns.length,
      avgLatencyMs: latencyCount > 0 ? Math.round(latencySum / latencyCount) : 0,
    };
  }, [mergedRecords, node.empirical]);

  const togglePhases = (eventId: string) => {
    setExpandedPhases((prev) => ({
      ...prev,
      [eventId]: !isPhasesExpanded(eventId),
    }));
  };

  const toggleJson = (eventId: string) => {
    setExpandedJson((prev) => ({ ...prev, [eventId]: !prev[eventId] }));
  };

  const handleCopyText = (id: string, text: string) => {
    void copyTextToClipboard(text).then((ok) => {
      if (!ok) return;
      setCopiedId(id);
      window.setTimeout(() => {
        setCopiedId((cur) => (cur === id ? null : cur));
      }, 1500);
    });
  };

  const handleExportJson = () => {
    const payload = {
      exported_at: new Date().toISOString(),
      mode,
      node_id: node.node_id,
      empirical: node.empirical,
      records: mergedRecords,
      memory_cards: nodeMemoryCards,
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${node.node_id}-records.json`;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    URL.revokeObjectURL(url);
  };

  const lifeStatus = formatLifecycleComposite(node.lifecycle_state, node.reason_code, showRawCodes);
  const livePhaseInfo = activePhase !== undefined ? getLivePhasePresentation(activePhase) : null;

  const filterTabs: Array<{ key: RecordCategory; label: string; count: number }> = [
    { key: 'all', label: '全部', count: categoryCounts.all },
    { key: 'trajectory', label: '👁️ 感知与独白', count: categoryCounts.trajectory },
    { key: 'thinking', label: '🧠 思考链', count: categoryCounts.thinking },
    { key: 'tools', label: '🔧 工具与审批', count: categoryCounts.tools },
    { key: 'activity', label: '📋 状态流水', count: categoryCounts.activity },
    { key: 'memory', label: '💾 记忆沉淀', count: categoryCounts.memory },
  ];

  return (
    <div className="records-shell" style={{ gap: 7 }}>
      {/* COMPACT 1-LINE TELEMETRY STRIP (replaces giant 2-row KPI box so the feed gets maximum height) */}
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 8,
          flexWrap: 'wrap',
          padding: '5px 10px',
          borderRadius: 9,
          background: 'var(--bg-surface)',
          border: '1px solid var(--border-subtle)',
          fontSize: 11,
          flexShrink: 0,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
          {livePhaseInfo ? (
            <span className={`records-live-pill tone-${livePhaseInfo.tone}`}>
              <span className="records-live-dot" />
              {livePhaseInfo.text}
            </span>
          ) : (
            <span className={`badge tone-${lifeStatus.tone}`} style={{ fontSize: 10 }} title={lifeStatus.title}>
              {lifeStatus.text}
            </span>
          )}
          <span className="mono" style={{ color: 'var(--text-secondary)' }}>
            完成 <strong>{effectiveKpi.tasksOk}/{effectiveKpi.tasksTotal}</strong>
            {' · '}均延 <strong>{effectiveKpi.avgLatencyMs >= 1000 ? `${(effectiveKpi.avgLatencyMs / 1000).toFixed(1)}s` : `${effectiveKpi.avgLatencyMs}ms`}</strong>
            {' · '}<strong>{mergedRecords.length}</strong> 条
          </span>
        </div>
        <span
          className={`records-source-badge ${mode === 'live' ? 'is-live' : 'is-demo'}`}
          title={
            mode === 'live'
              ? '数据来源于 khorad 引擎 SQLite WAL 持久化事件日志与实时 WS 流'
              : '当前为本地沙箱演练数据，切换至直连引擎即可读取 SQLite 持久化记录'
          }
        >
          <Database size={10} />
          {mode === 'live' ? 'SQLite 持久化' : '沙箱记录'}
        </span>
      </div>

      {/* TOOLBAR: FILTERS + SEARCH + REFRESH/EXPORT */}
      <div className="records-toolbar">
        <div className="records-filter-row" role="tablist" aria-label="记录分类过滤">
          {filterTabs.map((tab) => (
            <button
              key={tab.key}
              type="button"
              role="tab"
              aria-selected={category === tab.key}
              className={`records-filter-pill ${category === tab.key ? 'active' : ''}`}
              onClick={() => setCategory(tab.key)}
            >
              <span>{tab.label}</span>
              <span className="records-filter-count mono">{tab.count}</span>
            </button>
          ))}
        </div>

        <div className="records-search-row">
          <div className="records-search-wrap">
            <Search size={12} className="records-search-icon" />
            <input
              type="text"
              className="records-search-input"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索思考内容、工具或关键词..."
            />
            {query && (
              <button
                type="button"
                className="records-search-clear"
                onClick={() => setQuery('')}
                title="清空搜索"
              >
                <X size={11} />
              </button>
            )}
          </div>
          <button
            type="button"
            className="btn btn-xs records-action-btn"
            onClick={() => void onRefresh(node.node_id)}
            disabled={loading}
            title="从引擎拉取最新记录"
          >
            <RefreshCw size={11} className={loading ? 'records-spin' : ''} />
            刷新
          </button>
          <button
            type="button"
            className="btn btn-xs records-action-btn"
            onClick={handleExportJson}
            title={`导出 ${node.node_id}-records.json`}
          >
            <Download size={11} />
            导出
          </button>
        </div>
      </div>

      {/* SCROLLABLE CONTENT BODY */}
      <div className="records-feed">
        {/* LIVE STREAMING THINKING BANNER */}
        {category !== 'memory' && streamingMessages.length > 0 && (
          <div className="records-live-banner">
            <div className="records-live-banner-head">
              <span className="records-live-banner-title">
                <span className="records-live-dot" />
                实时思考推演流
              </span>
              <span className="mono records-live-banner-sub">
                {activePhase !== undefined
                  ? lookupEntry(PHASE_CODE_DICT, activePhase).label
                  : '流式推理中'}
              </span>
            </div>
            {streamingMessages.map((msg) => {
              const nonOut = (msg.phases ?? []).filter((p) => p.phase_code !== 0 && p.text.trim());
              return (
                <div key={msg.id} className="records-live-banner-body">
                  {nonOut.map((seg, idx) => {
                    const pm = getPhaseDisplayMeta(seg.phase_code);
                    return (
                      <div key={idx} className={`records-phase-block ${pm.className}`}>
                        <div className="records-phase-head">
                          <span>
                            {pm.icon} {pm.title}
                          </span>
                          {showRawCodes && (
                            <span className="mono records-code-hint">
                              phase={seg.phase_code}
                            </span>
                          )}
                        </div>
                        <div className="records-phase-text">{seg.text}</div>
                      </div>
                    );
                  })}
                  {msg.content && (
                    <div className="records-live-output-preview">
                      <span className="records-live-output-tag">正在生成回复</span>
                      <div className="records-output-text">{msg.content}</div>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

        {/* MEMORY SUB-VIEW */}
        {category === 'memory' ? (
          filteredMemoryCards.length === 0 ? (
            <div className="records-empty">
              <Brain size={20} className="records-empty-icon" />
              <div className="records-empty-title">暂无匹配的记忆沉淀</div>
              <div className="records-empty-sub">
                当节点进入休眠沉淀或写入共享记忆后，可溯源的记忆卡片将展示于此。
              </div>
            </div>
          ) : (
            filteredMemoryCards.map((card) => {
              const scopeEntry = lookupEntry(MEM_SCOPE_DICT, card.mem_scope);
              const tierEntry = lookupEntry(MEM_TIER_DICT, card.mem_tier);
              const heatPct = Math.round(Math.max(0, Math.min(1, card.heat_score)) * 100);
              return (
                <article key={card.card_id} className="records-card records-mem-card">
                  <div className="records-card-head">
                    <div className="records-card-head-left">
                      <span className={`badge tone-${tierEntry.tone}`}>
                        {formatCodeLabel(tierEntry, showRawCodes)}
                      </span>
                      <span className={`badge tone-${scopeEntry.tone}`}>
                        {scopeEntry.shortLabel ?? scopeEntry.label}
                      </span>
                      {card.pinned && (
                        <span className="badge tone-amber" title="已钉选常驻">
                          <Pin size={10} />
                          钉选
                        </span>
                      )}
                    </div>
                    <span className="records-time mono">热度 {heatPct}%</span>
                  </div>

                  <div className="records-mem-summary">{card.summary}</div>

                  {card.entity_ids.length > 0 && (
                    <div className="records-chip-wrap">
                      {card.entity_ids.map((ent) => (
                        <span key={ent} className="records-entity-chip mono">
                          #{ent}
                        </span>
                      ))}
                    </div>
                  )}

                  <div className="records-mem-footer mono">
                    <span>召回 {card.recall_count} 次</span>
                    <span>·</span>
                    <span>归属 {card.owner_id}</span>
                    {card.source_event_ids.length > 0 && (
                      <>
                        <span>·</span>
                        <span title="溯源事件 ID">
                          溯源: {card.source_event_ids.join(', ')}
                        </span>
                      </>
                    )}
                  </div>
                </article>
              );
            })
          )
        ) : filteredRecords.length === 0 ? (
          <div className="records-empty">
            <History size={20} className="records-empty-icon" />
            <div className="records-empty-title">
              {loading ? '正在从引擎拉取工作记录...' : '暂无符合条件的思考或活动记录'}
            </div>
            <div className="records-empty-sub">
              {normalizedQuery
                ? '尝试清空搜索词或切换其他分类标签。'
                : '向该员工发送指令或在工作台执行协作任务后，完整思考链与工具流水会实时记录在这里。'}
            </div>
          </div>
        ) : (
          <div className="traj-timeline">
            <div className="traj-rail" aria-hidden="true" />
            {filteredRecords.map((rec) => {
              // 0. LIFE TRAJECTORY EVENT CARD (op === 407: stimulus / inner_thought / step_aside)
              if (rec.op === 407) {
                const p = rec.payload;
                const trajKind = asString(p.trajectory_kind, 'stimulus');
                const sourceNodeId = asString(p.source_node_id);
                const roomId = asString(p.room_id);
                const data = asRecord(p.data);
                const jsonOpen = Boolean(expandedJson[rec.event_id]);

                if (trajKind === 'inner_thought') {
                  const thoughtText =
                    asString(data.thought) ||
                    asString(p.thought) ||
                    asString(data.text) ||
                    asString(p.text) ||
                    asString(data.content) ||
                    asString(p.content) ||
                    '（无声心理活动）';
                  const mood = asString(data.mood) || asString(p.mood);
                  const isAutoCaptured = Boolean(p.auto_captured || data.auto_captured);
                  const mergedUsage = allTabDedup.mergedUsageByEventId.get(rec.event_id);
                  const mergedSpace =
                    rec.space_id || allTabDedup.mergedSpaceByEventId.get(rec.event_id);
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-violet" aria-hidden="true" />
                      <article className="records-card records-traj-card kind-inner-thought">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-violet">
                              {isAutoCaptured
                                ? '💭 行为独白（自动捕获）'
                                : '💭 内心独白（仅老板可见）'}
                            </span>
                            {sourceNodeId && (
                              <span className="badge tone-neutral mono">因 {sourceNodeId}</span>
                            )}
                            {mood && <span className="badge tone-violet">{mood}</span>}
                            {mergedSpace && (
                              <span className="badge tone-blue mono">{mergedSpace}</span>
                            )}
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <div className="records-card-head-right">
                            <span className="records-time mono">
                              <Clock size={10} />
                              {formatRecordTime(rec.ts)}
                            </span>
                            <button
                              type="button"
                              className="records-mini-icon-btn"
                              onClick={() => handleCopyText(rec.event_id, thoughtText)}
                              title="复制内心独白"
                            >
                              {copiedId === rec.event_id ? <Check size={11} /> : <Copy size={11} />}
                            </button>
                          </div>
                        </div>
                        <blockquote className="traj-thought-quote">“{thoughtText}”</blockquote>
                        {mergedUsage && (
                          <div className="records-usage-bar mono">
                            <span>输入 {mergedUsage.in_tokens}</span>
                            <span>缓存 {mergedUsage.cached_in_tokens}</span>
                            <span>输出 {mergedUsage.out_tokens}</span>
                            <span>耗时 {mergedUsage.latency_ms}ms</span>
                          </div>
                        )}
                      </article>
                    </div>
                  );
                }

                if (trajKind === 'step_aside') {
                  const rawDir = asString(data.direction, 'auto');
                  const dirLabel =
                    rawDir === 'left' ? '左侧' : rawDir === 'right' ? '右侧' : '侧旁';
                  const awayFrom = asString(data.away_from_node_id) || sourceNodeId;
                  const reason = asString(data.reason);
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-emerald" aria-hidden="true" />
                      <article className="records-card records-traj-card kind-step-aside">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-emerald">🦶 自主挪位</span>
                            {roomId && <span className="badge tone-neutral mono">{roomId}</span>}
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <span className="records-time mono">
                            <Clock size={10} />
                            {formatRecordTime(rec.ts)}
                          </span>
                        </div>
                        <div className="records-event-headline">
                          悄悄向{dirLabel}挪开半步{awayFrom ? `避让 ${awayFrom}` : ''}
                        </div>
                        {reason && <div className="records-event-detail">{reason}</div>}
                      </article>
                    </div>
                  );
                }

                if (trajKind === 'world_interact') {
                  const objLabel = asString(data.object_label) || asString(data.object_id, '世界物体');
                  const interaction = asString(data.interaction, 'interact');
                  const interactNote = asString(data.note);
                  const objState = asRecord(data.state);
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-emerald" aria-hidden="true" />
                      <article className="records-card records-traj-card kind-agent-action">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-emerald">🧩 物体交互</span>
                            <span className="badge tone-neutral">{objLabel}</span>
                            <span className="badge tone-neutral mono">{interaction}</span>
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <span className="records-time mono">
                            <Clock size={10} />
                            {formatRecordTime(rec.ts)}
                          </span>
                        </div>
                        <div className="records-event-headline">
                          操作世界物体「{objLabel}」· {interaction}
                        </div>
                        {interactNote && (
                          <blockquote className="traj-thought-quote">“{interactNote}”</blockquote>
                        )}
                        {Object.keys(objState).length > 0 && (
                          <div className="records-event-detail mono" style={{ fontSize: 11.5 }}>
                            状态：{JSON.stringify(objState)}
                          </div>
                        )}
                      </article>
                    </div>
                  );
                }

                if (trajKind === 'agent_action') {
                  const actionName = asString(data.action, 'action');
                  const targetRoom = asString(data.room_id) || roomId;
                  const actionNote = asString(data.note) || asString(data.reason);
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-cyan" aria-hidden="true" />
                      <article className="records-card records-traj-card kind-agent-action">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-cyan">🎭 自主动作</span>
                            <span className="badge tone-neutral mono">{actionName}</span>
                            {targetRoom && (
                              <span className="badge tone-neutral mono">{targetRoom}</span>
                            )}
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <span className="records-time mono">
                            <Clock size={10} />
                            {formatRecordTime(rec.ts)}
                          </span>
                        </div>
                        <div className="records-event-headline">
                          自主表达动作：{actionName}
                          {targetRoom ? ` → ${targetRoom}` : ''}
                        </div>
                        {actionNote && (
                          <blockquote className="traj-thought-quote">“{actionNote}”</blockquote>
                        )}
                      </article>
                    </div>
                  );
                }

                if (trajKind === 'subtask_yield') {
                  const stId = asString(p.subtask_id);
                  const waitReason = asString(p.wait_reason, '等待外部异步完成');
                  const resumeSec = asNumber(p.resume_after_sec, 0);
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-violet" aria-hidden="true" />
                      <article className="records-card records-traj-card">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-violet">⏸️ 挂起让出调度</span>
                            {stId && <span className="badge tone-neutral mono">{stId}</span>}
                            {resumeSec > 0 && (
                              <span className="badge tone-neutral mono">{resumeSec}s 后复查</span>
                            )}
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <span className="records-time mono">
                            <Clock size={10} />
                            {formatRecordTime(rec.ts)}
                          </span>
                        </div>
                        <div className="records-event-headline">{waitReason}</div>
                      </article>
                    </div>
                  );
                }

                if (trajKind === 'subtask_wake') {
                  const stId = asString(p.subtask_id);
                  const trigger = asString(p.trigger, 'wake');
                  const resumeNote = asString(p.resume_note) || asString(p.wait_reason);
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-cyan" aria-hidden="true" />
                      <article className="records-card records-traj-card">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-cyan">⏰ 唤醒续办</span>
                            {stId && <span className="badge tone-neutral mono">{stId}</span>}
                            <span className="badge tone-neutral mono">{trigger}</span>
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <span className="records-time mono">
                            <Clock size={10} />
                            {formatRecordTime(rec.ts)}
                          </span>
                        </div>
                        {resumeNote && (
                          <div className="records-event-headline">{resumeNote}</div>
                        )}
                      </article>
                    </div>
                  );
                }

                if (trajKind !== 'stimulus') {
                  return (
                    <div key={rec.event_id} className="traj-item">
                      <span className="traj-dot dot-slate" aria-hidden="true" />
                      <article className="records-card records-traj-card">
                        <div className="records-card-head">
                          <div className="records-card-head-left">
                            <span className="badge tone-neutral mono">{trajKind}</span>
                            {showRawCodes && (
                              <span className="records-code-hint mono">op=407</span>
                            )}
                          </div>
                          <span className="records-time mono">
                            <Clock size={10} />
                            {formatRecordTime(rec.ts)}
                          </span>
                        </div>
                        <div className="records-event-detail mono" style={{ fontSize: 11.5 }}>
                          {JSON.stringify(p)}
                        </div>
                      </article>
                    </div>
                  );
                }

                // Default: trajectory_kind === 'stimulus'
                const stimCode = asNumber(p.stimulus_kind, 0);
                const stimEntry = lookupEntry(STIMULUS_KIND_DICT, stimCode, '刺激');
                const facts = asRecord(data.facts ?? data);
                const overlapRaw =
                  typeof facts.overlap_ratio === 'number' ? facts.overlap_ratio : null;
                const overlapPct =
                  overlapRaw !== null ? Math.round(Math.max(0, Math.min(1, overlapRaw)) * 100) : null;
                const distPx =
                  typeof facts.distance_px === 'number' ? Math.round(facts.distance_px) : null;

                const factEvent = asString(facts.event);
                const factPeer = asString(facts.peer_node_id) || sourceNodeId;
                let stimHeadline = `${stimEntry.label}`;
                if (stimCode === 0) {
                  stimHeadline = `${stimEntry.label} · 被 ${sourceNodeId || '同伴'} 挡住了视线${
                    overlapPct !== null ? ` (重叠度 ${overlapPct}%)` : ''
                  }`;
                } else if (factEvent === 'peer_online') {
                  stimHeadline = `同伴上线 · 来自 ${factPeer || '同伴'}`;
                } else if (sourceNodeId) {
                  stimHeadline = `${stimEntry.label} · 来自 ${sourceNodeId}`;
                }

                const stimDetail = [
                  factEvent === 'peer_online' ? '同伴已上线并加入协作网络' : stimEntry.desc,
                  distPx !== null ? `水平间距 ${distPx}px` : '',
                  roomId ? `房间 ${roomId}` : '',
                ]
                  .filter(Boolean)
                  .join(' · ');

                return (
                  <div key={rec.event_id} className="traj-item">
                    <span className={`traj-dot dot-${stimEntry.tone}`} aria-hidden="true" />
                    <article className="records-card records-traj-card kind-stimulus">
                      <div className="records-card-head">
                        <div className="records-card-head-left">
                          <span className={`badge tone-${stimEntry.tone}`}>👁️ 环境感知</span>
                          <span className="badge tone-neutral">
                            {formatCodeLabel(stimEntry, showRawCodes)}
                          </span>
                          {roomId && <span className="badge tone-neutral mono">{roomId}</span>}
                          {showRawCodes && (
                            <span className="records-code-hint mono">op=407</span>
                          )}
                        </div>
                        <span className="records-time mono">
                          <Clock size={10} />
                          {formatRecordTime(rec.ts)}
                        </span>
                      </div>
                      <div className="records-event-headline">{stimHeadline}</div>
                      <div className="records-event-detail">{stimDetail}</div>
                      {Object.keys(facts).length > 0 && (
                        <div className="records-json-wrap">
                          <button
                            type="button"
                            className="records-json-toggle"
                            onClick={() => toggleJson(rec.event_id)}
                          >
                            {jsonOpen ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
                            <span>{jsonOpen ? '隐藏客观空间事实' : '查看客观空间事实'}</span>
                          </button>
                          {jsonOpen && (
                            <pre className="records-json-box mono">
                              {JSON.stringify(facts, null, 2)}
                            </pre>
                          )}
                        </div>
                      )}
                    </article>
                  </div>
                );
              }

              // 1. TURN & THINKING CARD (op === 204)
              if (rec.op === 204) {
                // In the Perception & Monologue tab, surface the turn's real inner reasoning
                // directly as a zero-extra-token monologue card.
                if (category === 'trajectory') {
                  const monologueText = extractThinkingMonologueText(rec);
                  if (monologueText) {
                    const isLong = monologueText.length > 260;
                    const expanded = Boolean(expandedPhases[`mono_${rec.event_id}`]);
                    const visibleText =
                      isLong && !expanded
                        ? `${monologueText.slice(0, 260)}…`
                        : monologueText;
                    const turnId = asString(rec.payload.turn_id);
                    return (
                      <div key={rec.event_id} className="traj-item">
                        <span className="traj-dot dot-violet" aria-hidden="true" />
                        <article className="records-card records-traj-card kind-inner-thought">
                          <div className="records-card-head">
                            <div className="records-card-head-left">
                              <span className="badge tone-violet">💭 思考独白（零额外消耗）</span>
                              {turnId && (
                                <span className="badge tone-neutral mono">{turnId}</span>
                              )}
                              {showRawCodes && (
                                <span className="records-code-hint mono">op=204·p1</span>
                              )}
                            </div>
                            <div className="records-card-head-right">
                              <span className="records-time mono">
                                <Clock size={10} />
                                {formatRecordTime(rec.ts)}
                              </span>
                              <button
                                type="button"
                                className="records-mini-icon-btn"
                                onClick={() => handleCopyText(rec.event_id, monologueText)}
                                title="复制思考独白"
                              >
                                {copiedId === rec.event_id ? (
                                  <Check size={11} />
                                ) : (
                                  <Copy size={11} />
                                )}
                              </button>
                            </div>
                          </div>
                          <blockquote
                            className="traj-thought-quote"
                            style={{ whiteSpace: 'pre-wrap' }}
                          >
                            “{visibleText}”
                          </blockquote>
                          {isLong && (
                            <div className="records-json-wrap">
                              <button
                                type="button"
                                className="records-json-toggle"
                                onClick={() => togglePhases(`mono_${rec.event_id}`)}
                              >
                                {expanded ? (
                                  <ChevronDown size={11} />
                                ) : (
                                  <ChevronRight size={11} />
                                )}
                                <span>
                                  {expanded
                                    ? '收起完整独白'
                                    : `展开完整独白（共 ${monologueText.length} 字）`}
                                </span>
                              </button>
                            </div>
                          )}
                        </article>
                      </div>
                    );
                  }
                }
                const p = rec.payload;
                const statusCode = asNumber(p.status_code, 0);
                const output = asString(p.output);
                const usage = extractUsage(p);
                const allPhases = extractPhases(p);
                const thoughtPhases = allPhases.filter((ph) => ph.phase_code !== 0);
                const expanded = isPhasesExpanded(rec.event_id);
                const isOk = statusCode === 0;
                const errEntry = !isOk ? lookupEntry(ERR_CODE_DICT, statusCode, '错误') : null;

                const copyPayload = [
                  ...thoughtPhases.map((ph) => {
                    const pm = getPhaseDisplayMeta(ph.phase_code);
                    return `[${pm.title}]\n${ph.content}`;
                  }),
                  output ? `[最终输出]\n${output}` : '',
                ]
                  .filter(Boolean)
                  .join('\n\n');

                return (
                  <div key={rec.event_id} className="traj-item">
                    <span
                      className={`traj-dot ${isOk ? 'dot-emerald' : 'dot-rose'}`}
                      aria-hidden="true"
                    />
                    <article className="records-card records-turn-card">
                    <div className="records-card-head">
                      <div className="records-card-head-left">
                        <span className={`badge ${isOk ? 'tone-emerald' : 'tone-rose'}`}>
                          {isOk ? (
                            <>
                              <CheckCircle2 size={10} />
                              {isInternalServiceTurn(rec) ? '🧠 后台记忆整理' : '完成'}
                            </>
                          ) : (
                            <>
                              <AlertTriangle size={10} />
                              {errEntry ? formatCodeLabel(errEntry, showRawCodes) : `异常 ${statusCode}`}
                            </>
                          )}
                        </span>
                        {rec.space_id && (
                          <span className="badge tone-blue mono">{rec.space_id}</span>
                        )}
                        {showRawCodes && (
                          <span className="records-code-hint mono">op=204</span>
                        )}
                      </div>
                      <div className="records-card-head-right">
                        <span className="records-time mono">
                          <Clock size={10} />
                          {formatRecordTime(rec.ts)}
                        </span>
                        <button
                          type="button"
                          className="records-mini-icon-btn"
                          onClick={() => handleCopyText(rec.event_id, copyPayload || output)}
                          title="复制完整思考链与结论"
                        >
                          {copiedId === rec.event_id ? <Check size={11} /> : <Copy size={11} />}
                        </button>
                      </div>
                    </div>

                    {/* Collapsible Reasoning / Tool / Verify Accordion */}
                    {thoughtPhases.length > 0 && (
                      <div className="records-accordion">
                        <button
                          type="button"
                          className="records-accordion-toggle"
                          onClick={() => togglePhases(rec.event_id)}
                          aria-expanded={expanded}
                        >
                          <span className="records-accordion-left">
                            {expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                            <Sparkles size={12} className="accent-violet" />
                            <span>思考与执行过程</span>
                            <span className="records-phase-summary-pills">
                              {thoughtPhases.map((ph, idx) => {
                                const pm = getPhaseDisplayMeta(ph.phase_code);
                                return (
                                  <span
                                    key={idx}
                                    className={`records-phase-mini ${pm.className}`}
                                  >
                                    {pm.icon} {pm.title}
                                  </span>
                                );
                              })}
                            </span>
                          </span>
                          <span className="records-accordion-hint">
                            {expanded ? '收起' : '展开'}
                          </span>
                        </button>

                        {expanded && (
                          <div className="records-phase-list">
                            {thoughtPhases.map((ph, idx) => {
                              const pm = getPhaseDisplayMeta(ph.phase_code);
                              const dictPh = lookupEntry(PHASE_CODE_DICT, ph.phase_code);
                              return (
                                <div key={idx} className={`records-phase-block ${pm.className}`}>
                                  <div className="records-phase-head">
                                    <span>
                                      {pm.icon} {pm.title}
                                    </span>
                                    {showRawCodes && (
                                      <span className="mono records-code-hint">
                                        {dictPh.shortLabel ?? dictPh.label} · {ph.phase_code}
                                      </span>
                                    )}
                                  </div>
                                  <div className="records-phase-text">{ph.content}</div>
                                </div>
                              );
                            })}
                          </div>
                        )}
                      </div>
                    )}

                    {/* Final Output Summary */}
                    {output && (
                      <div className="records-output-box">
                        <MarkdownBlock text={output} className="records-output-text" />
                      </div>
                    )}

                    {/* Token & Latency Telemetry Footer */}
                    {usage && (
                      <div className="records-usage-bar mono">
                        <span>输入 {usage.in_tokens}</span>
                        <span>缓存 {usage.cached_in_tokens}</span>
                        <span>输出 {usage.out_tokens}</span>
                        <span>耗时 {usage.latency_ms}ms</span>
                      </div>
                    )}
                    </article>
                  </div>
                );
              }

              // 2. TOOL / APPROVAL / STATE / INPUT / OTHER CARDS
              const opEntry = lookupEntry(OP_CODE_DICT, rec.op);
              const p = rec.payload;
              const jsonOpen = Boolean(expandedJson[rec.event_id]);

              let badgeLabel = formatCodeLabel(opEntry, showRawCodes);
              let headline = opEntry.label;
              let detailText = '';
              let accentTone: string = opEntry.tone;
              let jsonPayload: unknown = null;

              if (rec.op === 201) {
                const fromId = asString(p.from_id) || rec.actor_id || '管理员';
                const targetId = asString(p.target_node_id);
                const inputType = asNumber(p.input_type, 0);
                const content = asString(p.content);
                const isAdminOrClient =
                  fromId === '管理员' ||
                  fromId.startsWith('admin') ||
                  fromId.startsWith('client');
                if (fromId === 'world_stimulus') {
                  badgeLabel = showRawCodes ? '环境感知触发 (201)' : '环境感知触发';
                  accentTone = 'violet';
                  const parsedStim = tryParseJsonRecord(content);
                  if (parsedStim) {
                    const stimFacts = asRecord(parsedStim.facts);
                    const evName = asString(stimFacts.event);
                    const srcId =
                      asString(parsedStim.source_node_id) || asString(stimFacts.peer_node_id);
                    const stimCode = asNumber(parsedStim.stimulus_kind, -1);
                    const stimDict =
                      stimCode >= 0 ? lookupEntry(STIMULUS_KIND_DICT, stimCode, '环境刺激') : null;
                    const stimRoom = asString(parsedStim.room_id);
                    headline =
                      evName === 'peer_online'
                        ? `同伴上线感知 · 来自 ${srcId || '同伴'}`
                        : stimDict
                          ? `${stimDict.label}${srcId ? ` · 来自 ${srcId}` : ''}`
                          : `收到环境感知刺激${srcId ? ` · 来自 ${srcId}` : ''}`;
                    detailText = [
                      evName === 'peer_online'
                        ? '同伴已上线并加入当前协作网络'
                        : stimDict?.desc || '环境刺激已触发轻量化感知反馈',
                      stimRoom ? `房间 ${stimRoom}` : '',
                    ]
                      .filter(Boolean)
                      .join(' · ');
                    jsonPayload = parsedStim;
                  } else {
                    headline = '收到环境感知刺激';
                    detailText = content || '（空指令内容）';
                  }
                } else if (fromId === 'world_pulse') {
                  badgeLabel = showRawCodes ? '世界脉搏巡检 (201)' : '世界脉搏巡检';
                  headline = '触发自主巡检脉搏';
                  accentTone = 'violet';
                  detailText = content || '（空指令内容）';
                } else if (inputType === 1 || !isAdminOrClient) {
                  badgeLabel = showRawCodes ? '同事协作发言 (201)' : '同事协作发言';
                  if (fromId === node.node_id) {
                    headline = targetId ? `向 ${targetId} 发言` : '在空间内发言';
                    accentTone = 'emerald';
                  } else {
                    headline = `收到同事消息 · 来自 ${fromId}`;
                    accentTone = 'violet';
                  }
                  detailText = content || '（空指令内容）';
                } else if (fromId.startsWith('admin_ch_')) {
                  badgeLabel = showRawCodes ? '通知渠道消息 (201)' : '通知渠道消息';
                  headline = `收到渠道消息 · 来自 ${fromId}`;
                  accentTone = 'blue';
                  detailText = content || '（空指令内容）';
                } else {
                  headline = `收到任务指令 · 来自 ${fromId}`;
                  accentTone = 'blue';
                  detailText = content || '（空指令内容）';
                }
              } else if (rec.op === 207) {
                const toolId = asString(p.tool_id, 'unknown.tool');
                headline = `申请调用工具 · ${toolId}`;
                detailText = '向引擎发起工具执行申请';
                accentTone = 'amber';
                jsonPayload = p.args ?? p;
              } else if (rec.op === 208) {
                const toolId = asString(p.tool_id, 'unknown.tool');
                const sc = asNumber(p.status_code, 0);
                headline = `工具执行${sc === 0 ? '成功' : '失败'} · ${toolId}`;
                detailText =
                  sc === 0
                    ? '工具已返回结构化执行结果'
                    : `执行返回异常码 (${lookupEntry(ERR_CODE_DICT, sc).label})`;
                accentTone = sc === 0 ? 'emerald' : 'rose';
                jsonPayload = p.result ?? p;
              } else if (rec.op === 209) {
                const decCode = asNumber(p.decision, 0);
                const decEntry = lookupEntry(APPROVAL_DECISION_DICT, decCode);
                const toolId = asString(p.tool_id);
                const aprId = asString(p.approval_id);
                headline = `审批决议 · ${formatCodeLabel(decEntry, showRawCodes)}`;
                detailText = [
                  toolId ? `工具 ${toolId}` : '',
                  aprId ? `审批单 ${aprId}` : '',
                  decEntry.desc,
                ]
                  .filter(Boolean)
                  .join(' · ');
                accentTone = decEntry.tone;
              } else if (rec.op === 404) {
                const toolId = asString(p.tool_id, '受控工具');
                const aprId = asString(p.approval_id);
                headline = `触发安全白盒审批 · ${toolId}`;
                detailText = aprId
                  ? `审批单 ${aprId} 已挂起，等待人工放行或驳回`
                  : '高危工具被内核拦截，等待人工审批';
                accentTone = 'amber';
                jsonPayload = p.args ?? p;
              } else if (rec.op === 104) {
                const prevCode = asNumber(p.prev_state, 0);
                const nextCode = asNumber(p.next_state, 0);
                const reasonCode = asNumber(p.reason_code, 0);
                const prevLabel = formatCodeLabel(
                  lookupEntry(LIFECYCLE_DICT, prevCode, '状态'),
                  showRawCodes,
                );
                const nextLabel = formatCodeLabel(
                  lookupEntry(LIFECYCLE_DICT, nextCode, '状态'),
                  showRawCodes,
                );
                const reasonEntry = lookupEntry(REASON_DICT, reasonCode, '原因');
                headline = `状态流转：${prevLabel} → ${nextLabel}`;
                detailText =
                  reasonCode !== 0
                    ? `原因：${formatCodeLabel(reasonEntry, showRawCodes)} — ${reasonEntry.desc}`
                    : reasonEntry.desc;
                accentTone = lookupEntry(LIFECYCLE_DICT, nextCode).tone;
              } else if (rec.op === 105) {
                const rcObj =
                  p.runtime_control && typeof p.runtime_control === 'object'
                    ? (p.runtime_control as Record<string, unknown>)
                    : null;
                if (rcObj) {
                  const effCode = asNumber(rcObj.reasoning_effort, 0);
                  const effEntry = lookupEntry(REASONING_EFFORT_DICT, effCode, '强度');
                  const budgetNum = asNumber(rcObj.thinking_budget_tokens, 0);
                  const modelOvr = asString(rcObj.model_override);
                  const tierOvr = asString(rcObj.service_tier);
                  const cliArgs = Array.isArray(rcObj.cli_extra_args)
                    ? rcObj.cli_extra_args.filter((x): x is string => typeof x === 'string')
                    : [];
                  headline = `推理与透传策略热推：${effEntry.label} · ${effEntry.shortLabel ?? effCode}`;
                  detailText = [
                    budgetNum > 0 ? `思考预算 ${budgetNum} tokens` : '思考预算自动按档位',
                    modelOvr ? `模型覆盖 ${modelOvr}` : '',
                    tierOvr ? `服务档位 ${tierOvr}` : '',
                    cliArgs.length > 0 ? `CLI 参数 ${cliArgs.join(' ')}` : '',
                  ]
                    .filter(Boolean)
                    .join(' · ');
                  accentTone = effEntry.tone;
                } else {
                  headline = '节点内核元数据热推同步';
                  detailText = opEntry.desc;
                  accentTone = 'violet';
                }
                jsonPayload = p;
              } else {
                headline = formatCodeLabel(opEntry, showRawCodes);
                detailText = opEntry.desc;
                jsonPayload = p;
              }

              return (
                <div key={rec.event_id} className="traj-item">
                  <span className={`traj-dot dot-${accentTone}`} aria-hidden="true" />
                  <article className={`records-card records-event-card tone-${accentTone}`}>
                  <div className="records-card-head">
                    <div className="records-card-head-left">
                      <span className={`badge tone-${accentTone}`}>
                        {rec.op === 207 || rec.op === 208 ? (
                          <Wrench size={10} />
                        ) : rec.op === 209 || rec.op === 404 ? (
                          <ShieldCheck size={10} />
                        ) : (
                          <FileText size={10} />
                        )}
                        {badgeLabel}
                      </span>
                      {rec.space_id && (
                        <span className="badge tone-neutral mono">{rec.space_id}</span>
                      )}
                    </div>
                    <span className="records-time mono">
                      <Clock size={10} />
                      {formatRecordTime(rec.ts)}
                    </span>
                  </div>

                  <div className="records-event-headline">{headline}</div>
                  {detailText && <div className="records-event-detail">{detailText}</div>}

                  {jsonPayload !== null && (
                    <div className="records-json-wrap">
                      <button
                        type="button"
                        className="records-json-toggle"
                        onClick={() => toggleJson(rec.event_id)}
                      >
                        {jsonOpen ? <ChevronDown size={11} /> : <ChevronRight size={11} />}
                        <span>{jsonOpen ? '隐藏详细参数 / 结果' : '查看详细参数 / 结果'}</span>
                      </button>
                      {jsonOpen && (
                        <pre className="records-json-box mono">
                          {JSON.stringify(jsonPayload, null, 2)}
                        </pre>
                      )}
                    </div>
                  )}
                  </article>
                </div>
              );
            })}

            {/* PAGINATION: LOAD EARLIER RECORDS */}
            {hasMore && nextBeforeSeq !== null && (
              <button
                type="button"
                className="btn records-load-more-btn"
                disabled={loading}
                onClick={() => void onLoadMore(node.node_id, nextBeforeSeq)}
              >
                <RefreshCw size={12} className={loading ? 'records-spin' : ''} />
                {loading ? '正在加载更早记录...' : '加载更早记录'}
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
