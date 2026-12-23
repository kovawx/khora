import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Brain,
  Check,
  Compass,
  Flame,
  Focus,
  Layers,
  List,
  Maximize2,
  Network,
  Pin,
  RotateCcw,
  Search,
  Snowflake,
  Sparkles,
  Trash2,
  X,
  Zap,
  ZoomIn,
  ZoomOut,
} from 'lucide-react';
import { KhoraRestClient } from '../khoraClient';
import type {
  DistillMemoryReq,
  EvolutionProposal,
  MemCardPatchPayload,
  MemScope,
  MemTier,
  MemoryCard,
  NodeMeta,
} from '../types';
import type { AvatarBindingsMap } from '../avatarPresets';
import { PROPOSAL_STATUS_DICT, lookupEntry } from '../dictionary';
import type { WorldSkillPlaybook } from '../worldSkins';

export interface MemorySynapseEdge {
  owner_node_id: string;
  src_card_id: string;
  dst_card_id: string;
  weight: number;
  kind?: string;
}

interface MemorySyncNodeStatus {
  node_id: string;
  last_sync_ts: number;
  sync_mode: string;
  source_host?: string | null;
  last_pushed: number;
  last_deduped: number;
  last_pulled: number;
  total_pushed: number;
  revoked_count: number;
}

type ConsolidationStrategy =
  | 'rule_only'
  | 'model_endpoint'
  | 'designated_agent'
  | 'idle_agent'
  | 'self_agent';

interface MemoryPolicyConfig {
  strategy: ConsolidationStrategy;
  designated_node_id: string | null;
  candidate_node_ids: string[];
  model_base_url: string | null;
  model_name: string | null;
  model_api_key?: string | null;
  has_api_key?: boolean;
  defer_when_curator_busy: boolean;
  fallback_to_rule: boolean;
  passive_recall_max_tokens: number;
  passive_recall_max_cards: number;
}

const DEFAULT_MEMORY_POLICY: MemoryPolicyConfig = {
  strategy: 'rule_only',
  designated_node_id: null,
  candidate_node_ids: [],
  model_base_url: null,
  model_name: null,
  defer_when_curator_busy: true,
  fallback_to_rule: true,
  passive_recall_max_tokens: 256,
  passive_recall_max_cards: 3,
};

const STRATEGY_LABELS: Record<ConsolidationStrategy, { title: string; short: string; desc: string }> = {
  rule_only: {
    title: '0-Token 纯规则',
    short: '规则',
    desc: '不调用外部模型，仅做降噪清洗与去重（默认零额外费用）。',
  },
  model_endpoint: {
    title: '指定模型接口',
    short: '模型接口',
    desc: '休眠时调用指定 OpenAI 兼容模型提纯人话卡片（留空自动复用 KHORA_CONSOLIDATOR_* / JEV）。',
  },
  designated_agent: {
    title: '指定 Agent 负责',
    short: '指定Agent',
    desc: '指定某位在线 Agent（如低成本角色）在空闲时统一替团队提纯休眠日志。',
  },
  idle_agent: {
    title: '空闲 Agent 自动接管',
    short: '闲时接管',
    desc: '自动挑选当前空闲/休眠且单价最低的候选 Agent 提纯，全员忙碌时延后不抢主任务。',
  },
  self_agent: {
    title: '各 Agent 闲时自整理',
    short: '闲时自理',
    desc: '谁的记忆由谁自己在空闲窗口整理，彻底保留各自认知风格。',
  },
};

export interface HippocampusBrainViewProps {
  cards: MemoryCard[];
  proposals: EvolutionProposal[];
  nodes: NodeMeta[];
  avatarBindings: AvatarBindingsMap;
  showRawCodes: boolean;
  hubUrl?: string;
  token?: string;
  worldSkills?: WorldSkillPlaybook[];
  onDeleteSkill?: (skillId: string) => Promise<void>;
  onPatchCard: (cardId: string, patch: MemCardPatchPayload) => Promise<void>;
  onDeleteCard: (cardId: string) => Promise<void>;
  onProposeEvolution: (nodeId: string) => Promise<void>;
  onResolveProposal: (proposalId: string, decision: 0 | 1) => Promise<void>;
  onRollbackProposal?: (proposalId: string) => Promise<void>;
  onDeleteProposal?: (proposalId: string) => Promise<void>;
  onDistillKnowledge?: (req: DistillMemoryReq) => Promise<void>;
  onOpenNodeInspector?: (nodeId: string) => void;
}

type GraphNodeKind = 'global_hub' | 'space_hub' | 'agent_hub' | 'skill' | 'memory';

interface GraphNode {
  id: string;
  kind: GraphNodeKind;
  label: string;
  shortLabel: string;
  x: number;
  y: number;
  radius: number;
  color: string;
  glow: string;
  tier?: MemTier;
  scope?: MemScope;
  pinned?: boolean;
  heat?: number;
  recallCount?: number;
  card?: MemoryCard;
  skill?: WorldSkillPlaybook;
  nodeMeta?: NodeMeta;
  ownerId?: string;
  matchSearch?: boolean;
}

interface GraphEdge {
  id: string;
  source: string;
  target: string;
  kind: 'ownership' | 'hebbian' | 'entity' | 'skill_link';
  weight: number;
  label?: string;
}

const AGENT_PALETTE = ['#6366f1', '#06b6d4', '#10b981', '#f59e0b', '#ec4899', '#8b5cf6'];
const GOLDEN_ANGLE = Math.PI * (3 - Math.sqrt(5));

function hashString(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i += 1) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return Math.abs(h);
}

function truncateText(text: string, max: number): string {
  const clean = text.replace(/\s+/g, ' ').trim();
  if (clean.length <= max) return clean;
  return `${clean.slice(0, max - 1)}…`;
}

function formatShortTime(tsSec: number): string {
  if (!tsSec || tsSec <= 0) return '—';
  const d = new Date(tsSec * 1000);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function scopeLabel(scope: MemScope): string {
  if (scope === 0) return '节点私有';
  if (scope === 1) return '空间共享';
  return '全局共享';
}

function tierLabel(tier: MemTier): { text: string; tone: string } {
  if (tier === 0) return { text: '热区', tone: 'tone-amber' };
  if (tier === 1) return { text: '温区', tone: 'tone-cyan' };
  return { text: '冷归档', tone: 'tone-slate' };
}

function skillStatusLabel(status?: string): { text: string; color: string; tone: string } {
  if (status === 'verified') return { text: '已验证', color: '#10b981', tone: 'tone-emerald' };
  if (status === 'needs_review') return { text: '待复核', color: '#f59e0b', tone: 'tone-amber' };
  return { text: '活跃', color: '#6366f1', tone: 'tone-indigo' };
}

export const HippocampusBrainView: React.FC<HippocampusBrainViewProps> = React.memo(({
  cards,
  proposals,
  nodes,
  avatarBindings,
  hubUrl,
  token,
  worldSkills = [],
  onDeleteSkill,
  onPatchCard,
  onDeleteCard,
  onProposeEvolution,
  onResolveProposal,
  onRollbackProposal,
  onDeleteProposal,
  onDistillKnowledge,
  onOpenNodeInspector,
}) => {
  const [viewMode, setViewMode] = useState<'graph' | 'list'>('graph');
  const [scopeFilter, setScopeFilter] = useState<'all' | 'skills' | MemScope>('all');
  const [tierFilter, setTierFilter] = useState<'all' | MemTier>('all');
  const [focusAgentId, setFocusAgentId] = useState<string>('all');
  const [search, setSearch] = useState<string>('');
  const [showAllNeurons, setShowAllNeurons] = useState<boolean>(false);
  const [showSynapseEdges, setShowSynapseEdges] = useState<boolean>(true);
  const [pulseEnabled, setPulseEnabled] = useState<boolean>(true);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState<boolean>(true);
  const [showProposalsTab, setShowProposalsTab] = useState<boolean>(false);
  const [syncNodes, setSyncNodes] = useState<MemorySyncNodeStatus[]>([]);
  const [hebbianSynapses, setHebbianSynapses] = useState<MemorySynapseEdge[]>([]);
  const [distillBusy, setDistillBusy] = useState<boolean>(false);
  const [busyActionId, setBusyActionId] = useState<string | null>(null);
  const [policyModalOpen, setPolicyModalOpen] = useState<boolean>(false);
  const [memoryPolicy, setMemoryPolicy] = useState<MemoryPolicyConfig>(DEFAULT_MEMORY_POLICY);
  const [policyDraft, setPolicyDraft] = useState<MemoryPolicyConfig>(DEFAULT_MEMORY_POLICY);
  const [policyApiKeyInput, setPolicyApiKeyInput] = useState<string>('');
  const [policySaving, setPolicySaving] = useState<boolean>(false);
  const [policyMsg, setPolicyMsg] = useState<string | null>(null);

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const viewportRectRef = useRef<{ width: number; height: number; left: number; top: number }>({
    width: 1100,
    height: 680,
    left: 0,
    top: 0,
  });
  const wakeCanvasRef = useRef<() => void>(() => {});
  const hoveredIdRef = useRef<string | null>(null);
  const hoverMoveRafRef = useRef<number | null>(null);
  const camRef = useRef<{ x: number; y: number; zoom: number; targetX: number; targetY: number; targetZoom: number }>({
    x: 0,
    y: 0,
    zoom: 0.92,
    targetX: 0,
    targetY: 0,
    targetZoom: 0.92,
  });
  const [zoomPct, setZoomPct] = useState<number>(92);
  const dragOverridesRef = useRef<Map<string, { x: number; y: number }>>(new Map());
  const dragStateRef = useRef<{
    mode: 'none' | 'pan' | 'node';
    nodeId?: string;
    startClientX: number;
    startClientY: number;
    startCamX: number;
    startCamY: number;
    moved: boolean;
  }>({ mode: 'none', startClientX: 0, startClientY: 0, startCamX: 0, startCamY: 0, moved: false });

  const displayName = useCallback(
    (nid: string) => {
      const bound = avatarBindings[nid]?.display_name?.trim();
      if (bound) return bound;
      const found = nodes.find((n) => n.node_id === nid);
      if (found?.core_payload?.essence) {
        const first = found.core_payload.essence.split(/[，,。\n]/)[0]?.trim();
        if (first && first.length <= 16) return first;
      }
      return nid;
    },
    [avatarBindings, nodes],
  );

  // Fetch optional cloud sync telemetry, real Hebbian memory_synapses, and live memory policy
  useEffect(() => {
    if (!token) return;
    let alive = true;
    const apiBase = (hubUrl || '').replace(/\/$/, '');
    const client = new KhoraRestClient(apiBase, token);
    void client
      .getMemorySyncStatus()
      .then((res) => {
        if (alive) setSyncNodes(res.nodes || []);
      })
      .catch(() => {});

    // Optional real Hebbian synapse graph endpoint (gracefully ignored if Hub hasn't enabled it yet)
    void fetch(`${apiBase}/v1/memory/synapses?limit=800`, {
      headers: { Authorization: `Bearer ${token}` },
    })
      .then((r) => (r.ok ? r.json() : null))
      .then((data) => {
        if (alive && data && Array.isArray(data.synapses)) {
          setHebbianSynapses(data.synapses as MemorySynapseEdge[]);
        }
      })
      .catch(() => {});

    // Load live memory consolidation & passive recall policy (falls back to ext doc if Hub hasn't restarted yet)
    void fetch(`${apiBase}/v1/world/memory-policy`, {
      headers: { Authorization: `Bearer ${token}` },
    })
      .then(async (r) => {
        if (r.ok) return r.json();
        const ext = await fetch(`${apiBase}/v1/ext/world.memory_policy/default`, {
          headers: { Authorization: `Bearer ${token}` },
        });
        if (!ext.ok) return null;
        const doc = await ext.json();
        return doc?.data ?? null;
      })
      .then((data) => {
        if (alive && data && typeof data.strategy === 'string') {
          const merged: MemoryPolicyConfig = {
            ...DEFAULT_MEMORY_POLICY,
            ...data,
            candidate_node_ids: Array.isArray(data.candidate_node_ids)
              ? data.candidate_node_ids
              : [],
          };
          setMemoryPolicy(merged);
          setPolicyDraft(merged);
        }
      })
      .catch(() => {});

    return () => {
      alive = false;
    };
  }, [hubUrl, token, cards.length]);

  const activeNodes = useMemo(
    () => nodes.filter((n) => n.lifecycle_state !== 6),
    [nodes],
  );

  const agentColorMap = useMemo(() => {
    const m: Record<string, string> = {};
    activeNodes.forEach((n, idx) => {
      m[n.node_id] = AGENT_PALETTE[idx % AGENT_PALETTE.length];
    });
    return m;
  }, [activeNodes]);

  const normalizedQuery = search.trim().toLowerCase();

  // Filtered memories & skills
  const { visibleCards, totalMatchedCards, visibleSkills } = useMemo(() => {
    const matchedCards = cards.filter((c) => {
      if (scopeFilter === 'skills') return false;
      if (scopeFilter !== 'all' && c.mem_scope !== scopeFilter) return false;
      if (tierFilter !== 'all' && c.mem_tier !== tierFilter) return false;
      if (focusAgentId !== 'all') {
        const ownedByAgent = c.owner_id === focusAgentId;
        const mentionsAgent = c.entity_ids.some((e) => e.toLowerCase() === focusAgentId.toLowerCase());
        if (!ownedByAgent && !mentionsAgent && c.mem_scope === 0) return false;
      }
      if (normalizedQuery) {
        const hay = `${c.summary} ${c.owner_id} ${c.card_id} ${c.entity_ids.join(' ')}`.toLowerCase();
        if (!hay.includes(normalizedQuery)) return false;
      }
      return true;
    });

    // Prioritize pinned -> hot -> high recall -> high heat so the mind-map stays ultra crisp
    const sorted = [...matchedCards].sort((a, b) => {
      if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
      if (a.mem_tier !== b.mem_tier) return a.mem_tier - b.mem_tier;
      if (b.heat_score !== a.heat_score) return b.heat_score - a.heat_score;
      return b.recall_count - a.recall_count;
    });

    const capped = showAllNeurons || viewMode === 'list' ? sorted : sorted.slice(0, 120);

    const matchedSkills = worldSkills.filter((sk) => {
      if (scopeFilter !== 'all' && scopeFilter !== 'skills') return false;
      if (focusAgentId !== 'all') {
        const author = sk.author_node_id || sk.created_by || '';
        const isContrib = (sk.contributors ?? []).includes(focusAgentId);
        if (author !== focusAgentId && !isContrib) return false;
      }
      if (normalizedQuery) {
        const hay = `${sk.title} ${sk.skill_id} ${sk.trigger_when} ${(sk.tags ?? []).join(' ')} ${(sk.steps ?? []).join(' ')}`.toLowerCase();
        if (!hay.includes(normalizedQuery)) return false;
      }
      return true;
    });

    return {
      visibleCards: capped,
      totalMatchedCards: sorted.length,
      visibleSkills: matchedSkills,
    };
  }, [cards, worldSkills, scopeFilter, tierFilter, focusAgentId, normalizedQuery, showAllNeurons, viewMode]);

  // Deterministic organic hippocampus topology + real Hebbian & entity/skill synapses
  const { graphNodes, graphEdges, adjacencyMap, nodeById } = useMemo(() => {
    const gNodes: GraphNode[] = [];
    const gEdges: GraphEdge[] = [];
    const seenIds = new Set<string>();
    const overrides = dragOverridesRef.current;

    const place = (id: string, x: number, y: number) => {
      const ov = overrides.get(id);
      return ov ? { x: ov.x, y: ov.y } : { x, y };
    };

    // 1. Global Hippocampus Core Nucleus
    const globalPos = place('hub:global', 0, 0);
    gNodes.push({
      id: 'hub:global',
      kind: 'global_hub',
      label: '全局海马体中枢',
      shortLabel: '全局记忆核',
      x: globalPos.x,
      y: globalPos.y,
      radius: 28,
      color: '#8b5cf6',
      glow: 'rgba(139, 92, 246, 0.45)',
    });
    seenIds.add('hub:global');

    // 2. Discover active space hubs from space-scoped cards & skills
    const spaceSet = new Set<string>();
    for (const c of visibleCards) {
      if (c.mem_scope === 1 && c.owner_id) spaceSet.add(c.owner_id);
    }
    for (const s of visibleSkills) {
      if (s.space_id) spaceSet.add(s.space_id);
    }
    if (spaceSet.size === 0) spaceSet.add('sp_zero');
    const spaceList = Array.from(spaceSet).sort();
    const spaceAnchorMap = new Map<string, { x: number; y: number }>();
    spaceList.forEach((spId, idx) => {
      const angle = (idx / Math.max(1, spaceList.length)) * Math.PI * 2 - Math.PI / 2;
      const dist = spaceList.length === 1 ? 125 : 145;
      const rawX = Math.cos(angle) * dist;
      const rawY = Math.sin(angle) * dist;
      const pos = place(`hub:space:${spId}`, rawX, rawY);
      spaceAnchorMap.set(spId, pos);
      gNodes.push({
        id: `hub:space:${spId}`,
        kind: 'space_hub',
        label: `协同空间 · ${spId}`,
        shortLabel: spId,
        x: pos.x,
        y: pos.y,
        radius: 21,
        color: '#06b6d4',
        glow: 'rgba(6, 182, 212, 0.4)',
        ownerId: spId,
      });
      seenIds.add(`hub:space:${spId}`);
      gEdges.push({
        id: `e:global:${spId}`,
        source: 'hub:global',
        target: `hub:space:${spId}`,
        kind: 'ownership',
        weight: 0.75,
      });
    });

    // 3. Agent Soma Hubs arranged in balanced outer constellation
    const agentAnchorMap = new Map<string, { x: number; y: number; angle: number }>();
    const agentCount = Math.max(1, activeNodes.length);
    activeNodes.forEach((n, idx) => {
      const angle = (idx / agentCount) * Math.PI * 2 + Math.PI / 6;
      const dist = 340;
      const rawX = Math.cos(angle) * dist;
      const rawY = Math.sin(angle) * dist;
      const pos = place(`hub:agent:${n.node_id}`, rawX, rawY);
      agentAnchorMap.set(n.node_id, { x: pos.x, y: pos.y, angle });
      const col = agentColorMap[n.node_id] ?? '#6366f1';
      gNodes.push({
        id: `hub:agent:${n.node_id}`,
        kind: 'agent_hub',
        label: `${displayName(n.node_id)} (${n.node_id})`,
        shortLabel: displayName(n.node_id),
        x: pos.x,
        y: pos.y,
        radius: 25,
        color: col,
        glow: `${col}66`,
        nodeMeta: n,
        ownerId: n.node_id,
      });
      seenIds.add(`hub:agent:${n.node_id}`);
      gEdges.push({
        id: `e:global:agent:${n.node_id}`,
        source: 'hub:global',
        target: `hub:agent:${n.node_id}`,
        kind: 'ownership',
        weight: 0.5,
      });
    });

    // 4. Skill Playbook Crystal Neurons (placed in vibrant synaptic arc around Global/Space/Author)
    const skillIndexByTag = new Map<string, string[]>();
    visibleSkills.forEach((sk, idx) => {
      const nodeId = `skill:${sk.skill_id}`;
      const author = sk.author_node_id || sk.created_by || '';
      const authorAnchor = agentAnchorMap.get(author);
      const spaceAnchor = sk.space_id ? spaceAnchorMap.get(sk.space_id) : undefined;
      const baseAngle = authorAnchor
        ? authorAnchor.angle + ((idx % 5) - 2) * 0.24
        : (idx / Math.max(1, visibleSkills.length)) * Math.PI * 2;
      const ringDist = authorAnchor ? 225 + (idx % 2) * 36 : 210 + (idx % 3) * 32;
      const rawX = (spaceAnchor ? spaceAnchor.x * 0.35 : 0) + Math.cos(baseAngle) * ringDist;
      const rawY = (spaceAnchor ? spaceAnchor.y * 0.35 : 0) + Math.sin(baseAngle) * ringDist;
      const pos = place(nodeId, rawX, rawY);
      const st = skillStatusLabel(sk.status);
      const r = 13 + Math.min(7, Math.sqrt(sk.recalled_count ?? 0) * 1.4);
      gNodes.push({
        id: nodeId,
        kind: 'skill',
        label: sk.title,
        shortLabel: truncateText(sk.title, 18),
        x: pos.x,
        y: pos.y,
        radius: r,
        color: st.color,
        glow: `${st.color}66`,
        skill: sk,
        ownerId: author || sk.space_id || 'global',
        recallCount: sk.recalled_count ?? 0,
        matchSearch: Boolean(normalizedQuery),
      });
      seenIds.add(nodeId);

      // Connect skill to author agent & space/global hub
      if (author && seenIds.has(`hub:agent:${author}`)) {
        gEdges.push({
          id: `e:skill_author:${sk.skill_id}:${author}`,
          source: `hub:agent:${author}`,
          target: nodeId,
          kind: 'skill_link',
          weight: 0.85,
          label: '掌握技能',
        });
      }
      const parentHub =
        sk.space_id && seenIds.has(`hub:space:${sk.space_id}`)
          ? `hub:space:${sk.space_id}`
          : 'hub:global';
      gEdges.push({
        id: `e:skill_hub:${sk.skill_id}`,
        source: parentHub,
        target: nodeId,
        kind: 'skill_link',
        weight: 0.65,
      });

      for (const t of sk.tags ?? []) {
        const key = t.trim().toLowerCase();
        if (!key) continue;
        const arr = skillIndexByTag.get(key) ?? [];
        arr.push(nodeId);
        skillIndexByTag.set(key, arr);
      }
    });

    // 5. Memory Neurons organically clustered around their owning Soma (Agent / Space / Global)
    const clusterCounter = new Map<string, number>();
    const entityToCards = new Map<string, string[]>();

    for (const c of visibleCards) {
      const nodeId = `card:${c.card_id}`;
      let anchorKey = 'hub:global';
      let anchorX = globalPos.x;
      let anchorY = globalPos.y;
      let baseRadius = 72;
      let radialScale = 15.5;

      if (c.mem_scope === 0 && agentAnchorMap.has(c.owner_id)) {
        const a = agentAnchorMap.get(c.owner_id)!;
        anchorKey = `hub:agent:${c.owner_id}`;
        anchorX = a.x;
        anchorY = a.y;
        baseRadius = 62;
        radialScale = 14.5;
      } else if (c.mem_scope === 1 && spaceAnchorMap.has(c.owner_id)) {
        const s = spaceAnchorMap.get(c.owner_id)!;
        anchorKey = `hub:space:${c.owner_id}`;
        anchorX = s.x;
        anchorY = s.y;
        baseRadius = 56;
        radialScale = 14.0;
      }

      const localIdx = clusterCounter.get(anchorKey) ?? 0;
      clusterCounter.set(anchorKey, localIdx + 1);

      const h = hashString(c.card_id);
      const jitterAngle = ((h % 100) / 100 - 0.5) * 0.25;
      const angle = localIdx * GOLDEN_ANGLE + jitterAngle;
      const dist = baseRadius + Math.sqrt(localIdx + 1) * radialScale;
      const rawX = anchorX + Math.cos(angle) * dist;
      const rawY = anchorY + Math.sin(angle) * dist;
      const pos = place(nodeId, rawX, rawY);

      const color =
        c.mem_tier === 0 ? '#f97316' : c.mem_tier === 1 ? '#38bdf8' : '#94a3b8';
      const glow =
        c.mem_tier === 0
          ? 'rgba(249, 115, 22, 0.5)'
          : c.mem_tier === 1
            ? 'rgba(56, 189, 248, 0.35)'
            : 'rgba(148, 163, 184, 0.2)';
      const r =
        (c.pinned ? 8.5 : 5.2) +
        Math.min(5.5, (c.heat_score ?? 0) * 3.8 + Math.log1p(c.recall_count ?? 0) * 0.75);

      gNodes.push({
        id: nodeId,
        kind: 'memory',
        label: c.summary,
        shortLabel: truncateText(c.summary, 16),
        x: pos.x,
        y: pos.y,
        radius: r,
        color,
        glow,
        tier: c.mem_tier,
        scope: c.mem_scope,
        pinned: c.pinned,
        heat: c.heat_score,
        recallCount: c.recall_count,
        card: c,
        ownerId: c.owner_id,
        matchSearch: Boolean(normalizedQuery),
      });
      seenIds.add(nodeId);

      gEdges.push({
        id: `e:own:${c.card_id}`,
        source: anchorKey,
        target: nodeId,
        kind: 'ownership',
        weight: c.pinned ? 0.65 : 0.28 + (c.heat_score ?? 0) * 0.25,
      });

      for (const ent of c.entity_ids) {
        const key = ent.trim().toLowerCase();
        if (!key || key === 'local_sync' || key === 'sp_zero' || key === 'sp_global') continue;
        const arr = entityToCards.get(key) ?? [];
        if (arr.length < 18) arr.push(nodeId);
        entityToCards.set(key, arr);

        // Wire memory card <-> skill playbooks sharing domain tags!
        const linkedSkills = skillIndexByTag.get(key);
        if (linkedSkills) {
          for (const skNodeId of linkedSkills) {
            gEdges.push({
              id: `e:skcard:${skNodeId}:${nodeId}:${key}`,
              source: skNodeId,
              target: nodeId,
              kind: 'skill_link',
              weight: 0.72,
              label: `#${key}`,
            });
          }
        }
      }
    }

    // 6. Real Hebbian Synapses from SQLite (`memory_synapses`)
    const edgePairDedup = new Set<string>();
    for (const syn of hebbianSynapses) {
      const a = `card:${syn.src_card_id}`;
      const b = `card:${syn.dst_card_id}`;
      if (!seenIds.has(a) || !seenIds.has(b) || a === b) continue;
      const pairKey = a < b ? `${a}|${b}` : `${b}|${a}`;
      if (edgePairDedup.has(pairKey)) continue;
      edgePairDedup.add(pairKey);
      gEdges.push({
        id: `e:heb:${pairKey}`,
        source: a,
        target: b,
        kind: 'hebbian',
        weight: Math.max(0.25, Math.min(1, syn.weight)),
        label: syn.kind || 'hebbian',
      });
    }

    // 7. Entity Co-activation Synapses (connects cards sharing concrete entities without hairball clutter)
    let entityEdgeCount = 0;
    for (const [ent, list] of entityToCards.entries()) {
      if (list.length < 2 || entityEdgeCount > 420) continue;
      // Chain top nodes within the entity cluster + star from hottest card
      const hubCard = list[0];
      for (let i = 1; i < Math.min(list.length, 8); i += 1) {
        const other = list[i];
        const pairKey = hubCard < other ? `${hubCard}|${other}` : `${other}|${hubCard}`;
        if (edgePairDedup.has(pairKey)) continue;
        edgePairDedup.add(pairKey);
        gEdges.push({
          id: `e:ent:${pairKey}`,
          source: hubCard,
          target: other,
          kind: 'entity',
          weight: 0.48,
          label: `#${ent}`,
        });
        entityEdgeCount += 1;
      }
    }

    const adj = new Map<string, Array<{ neighborId: string; edge: GraphEdge }>>();
    for (const e of gEdges) {
      const listA = adj.get(e.source) ?? [];
      listA.push({ neighborId: e.target, edge: e });
      adj.set(e.source, listA);
      const listB = adj.get(e.target) ?? [];
      listB.push({ neighborId: e.source, edge: e });
      adj.set(e.target, listB);
    }

    const byId = new Map<string, GraphNode>();
    for (const gn of gNodes) byId.set(gn.id, gn);

    return { graphNodes: gNodes, graphEdges: gEdges, adjacencyMap: adj, nodeById: byId };
  }, [
    activeNodes,
    agentColorMap,
    displayName,
    hebbianSynapses,
    normalizedQuery,
    visibleCards,
    visibleSkills,
  ]);

  // Compute 1-hop & 2-hop Spreading Activation spotlight sets for hovered/selected node
  const spotlight = useMemo(() => {
    const focusId = hoveredId ?? selectedId;
    if (!focusId || !nodeById.has(focusId)) {
      return null;
    }
    const hop1 = new Set<string>();
    const hop2 = new Set<string>();
    const activeEdges = new Set<string>();

    for (const { neighborId, edge } of adjacencyMap.get(focusId) ?? []) {
      hop1.add(neighborId);
      activeEdges.add(edge.id);
    }
    for (const mid of hop1) {
      // Only spread 2-hop through concrete neurons/skills (avoid flooding through Global Hub)
      const midNode = nodeById.get(mid);
      if (!midNode || midNode.kind === 'global_hub') continue;
      for (const { neighborId, edge } of adjacencyMap.get(mid) ?? []) {
        if (neighborId !== focusId && !hop1.has(neighborId)) {
          hop2.add(neighborId);
          activeEdges.add(edge.id);
        }
      }
    }
    return { focusId, hop1, hop2, activeEdges };
  }, [hoveredId, selectedId, adjacencyMap, nodeById]);

  // Camera fit & smooth focus helper
  const fitViewport = useCallback(() => {
    if (graphNodes.length === 0) return;
    let minX = Infinity;
    let maxX = -Infinity;
    let minY = Infinity;
    let maxY = -Infinity;
    for (const n of graphNodes) {
      minX = Math.min(minX, n.x - n.radius - 30);
      maxX = Math.max(maxX, n.x + n.radius + 30);
      minY = Math.min(minY, n.y - n.radius - 30);
      maxY = Math.max(maxY, n.y + n.radius + 30);
    }
    const rect = viewportRectRef.current;
    const w = Math.max(320, rect.width - (inspectorOpen ? 360 : 0));
    const h = Math.max(320, rect.height);
    const spanX = Math.max(200, maxX - minX);
    const spanY = Math.max(200, maxY - minY);
    const zoom = Math.max(0.38, Math.min(1.35, Math.min(w / spanX, h / spanY) * 0.88));
    camRef.current.targetX = (minX + maxX) / 2;
    camRef.current.targetY = (minY + maxY) / 2;
    camRef.current.targetZoom = zoom;
    setZoomPct(Math.round(zoom * 100));
    wakeCanvasRef.current();
  }, [graphNodes, inspectorOpen]);

  const flyToNode = useCallback(
    (id: string) => {
      const target = nodeById.get(id);
      if (!target) return;
      setSelectedId(id);
      setInspectorOpen(true);
      camRef.current.targetX = target.x;
      camRef.current.targetY = target.y;
      camRef.current.targetZoom = Math.max(camRef.current.targetZoom, 1.35);
      setZoomPct(Math.round(camRef.current.targetZoom * 100));
      wakeCanvasRef.current();
    },
    [nodeById],
  );

  // Cache container geometry with ResizeObserver (ZERO layout reflows during draw or mousemove)
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const syncRect = () => {
      const r = el.getBoundingClientRect();
      viewportRectRef.current = {
        width: Math.max(1, Math.round(r.width)),
        height: Math.max(1, Math.round(r.height)),
        left: r.left,
        top: r.top,
      };
      wakeCanvasRef.current();
    };
    syncRect();
    const ro = new ResizeObserver(syncRect);
    ro.observe(el);
    window.addEventListener('scroll', syncRect, { passive: true });
    return () => {
      ro.disconnect();
      window.removeEventListener('scroll', syncRect);
    };
  }, [viewMode]);

  // Initial fit on mount
  const didInitialFitRef = useRef(false);
  useEffect(() => {
    if (!didInitialFitRef.current && graphNodes.length > 0 && viewMode === 'graph') {
      didInitialFitRef.current = true;
      fitViewport();
    }
  }, [graphNodes.length, fitViewport, viewMode]);

  // Keep dynamic render props in a ref so hover/select never tears down the canvas loop
  const renderStateRef = useRef({
    graphNodes,
    graphEdges,
    nodeById,
    spotlight,
    selectedId,
    hoveredId,
    showSynapseEdges,
    pulseEnabled,
    inspectorOpen,
    normalizedQuery,
  });
  renderStateRef.current = {
    graphNodes,
    graphEdges,
    nodeById,
    spotlight,
    selectedId,
    hoveredId,
    showSynapseEdges,
    pulseEnabled,
    inspectorOpen,
    normalizedQuery,
  };

  useEffect(() => {
    wakeCanvasRef.current();
  }, [
    graphNodes,
    graphEdges,
    spotlight,
    selectedId,
    hoveredId,
    showSynapseEdges,
    pulseEnabled,
    inspectorOpen,
    normalizedQuery,
  ]);

  // Demand-driven, zero-reflow, batched HiDPI Canvas renderer (0% idle CPU when pulses off, 24fps gentle idle when pulsing, 60fps during pan/zoom/drag)
  useEffect(() => {
    if (viewMode !== 'graph') return;
    let rafId = 0;
    let running = false;
    let lastDrawMs = 0;
    let cachedDark = document.documentElement.getAttribute('data-theme') === 'dark';

    const themeObserver = new MutationObserver(() => {
      cachedDark = document.documentElement.getAttribute('data-theme') === 'dark';
      scheduleLoop();
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme'],
    });

    const drawHexagon = (
      ctx: CanvasRenderingContext2D,
      cx: number,
      cy: number,
      r: number,
    ) => {
      ctx.beginPath();
      for (let i = 0; i < 6; i += 1) {
        const a = (Math.PI / 3) * i - Math.PI / 6;
        const px = cx + r * Math.cos(a);
        const py = cy + r * Math.sin(a);
        if (i === 0) ctx.moveTo(px, py);
        else ctx.lineTo(px, py);
      }
      ctx.closePath();
    };

    const drawDiamond = (
      ctx: CanvasRenderingContext2D,
      cx: number,
      cy: number,
      r: number,
    ) => {
      ctx.beginPath();
      ctx.moveTo(cx, cy - r);
      ctx.lineTo(cx + r, cy);
      ctx.lineTo(cx, cy + r);
      ctx.lineTo(cx - r, cy);
      ctx.closePath();
    };

    const renderFrame = (nowMs: number) => {
      rafId = 0;
      if (document.hidden) {
        running = false;
        return;
      }

      const st = renderStateRef.current;
      const cam = camRef.current;
      const isDragging = dragStateRef.current.mode !== 'none';
      const camSettled =
        !isDragging &&
        Math.abs(cam.targetX - cam.x) < 0.08 &&
        Math.abs(cam.targetY - cam.y) < 0.08 &&
        Math.abs(cam.targetZoom - cam.zoom) < 0.0012;

      // Throttle idle pulse frames to ~24fps to keep GPU ultra-cool; keep full 60fps while moving camera or dragging
      if (camSettled && st.pulseEnabled && nowMs - lastDrawMs < 40) {
        rafId = requestAnimationFrame(renderFrame);
        return;
      }
      lastDrawMs = nowMs;

      const canvas = canvasRef.current;
      if (!canvas) {
        running = false;
        return;
      }

      const dpr = Math.min(1.5, window.devicePixelRatio || 1);
      const width = viewportRectRef.current.width;
      const height = viewportRectRef.current.height;
      const targetW = Math.max(1, Math.floor(width * dpr));
      const targetH = Math.max(1, Math.floor(height * dpr));
      if (canvas.width !== targetW || canvas.height !== targetH) {
        canvas.width = targetW;
        canvas.height = targetH;
      }

      if (camSettled) {
        cam.x = cam.targetX;
        cam.y = cam.targetY;
        cam.zoom = cam.targetZoom;
      } else {
        cam.x += (cam.targetX - cam.x) * 0.22;
        cam.y += (cam.targetY - cam.y) * 0.22;
        cam.zoom += (cam.targetZoom - cam.zoom) * 0.22;
      }

      const ctx = canvas.getContext('2d', { alpha: false });
      if (!ctx) {
        running = false;
        return;
      }
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);

      const isDark = cachedDark;
      const offsetCenterX = st.inspectorOpen && width > 840 ? (width - 360) / 2 : width / 2;
      const offsetCenterY = height / 2 + 12;

      // Fast solid backdrop + single soft atmospheric disc (ZERO per-frame createRadialGradient)
      ctx.fillStyle = isDark ? '#0b1120' : '#f1f5f9';
      ctx.fillRect(0, 0, width, height);
      ctx.fillStyle = isDark ? 'rgba(56, 189, 248, 0.035)' : 'rgba(99, 102, 241, 0.035)';
      ctx.beginPath();
      ctx.arc(offsetCenterX, offsetCenterY, Math.min(width, height) * 0.42, 0, Math.PI * 2);
      ctx.fill();

      ctx.save();
      ctx.translate(offsetCenterX, offsetCenterY);
      ctx.scale(cam.zoom, cam.zoom);
      ctx.translate(-cam.x, -cam.y);

      // Concentric hippocampus guide rings in a single batched stroke
      ctx.strokeStyle = isDark ? 'rgba(148, 163, 184, 0.08)' : 'rgba(100, 116, 139, 0.12)';
      ctx.lineWidth = 1 / cam.zoom;
      ctx.beginPath();
      for (const ringR of [135, 240, 355, 510]) {
        ctx.moveTo(ringR, 0);
        ctx.arc(0, 0, ringR, 0, Math.PI * 2);
      }
      ctx.stroke();

      const tSec = nowMs * 0.001;
      const { graphNodes: nodesList, graphEdges: edgesList, nodeById: byId, spotlight: spot } = st;

      // 1. Batched Synaptic Edges (~6 draw calls total instead of 400+)
      let hasPulses = false;
      if (st.showSynapseEdges) {
        type BucketKey =
          | 'dim'
          | 'ownership'
          | 'entity'
          | 'skill'
          | 'hebbian'
          | 'hi_ownership'
          | 'hi_entity'
          | 'hi_skill'
          | 'hi_hebbian';
        const buckets: Record<BucketKey, Array<{ sx: number; sy: number; cx: number; cy: number; dx: number; dy: number; id: string; kind: GraphEdge['kind']; hi: boolean }>> = {
          dim: [],
          ownership: [],
          entity: [],
          skill: [],
          hebbian: [],
          hi_ownership: [],
          hi_entity: [],
          hi_skill: [],
          hi_hebbian: [],
        };

        for (const edge of edgesList) {
          const src = byId.get(edge.source);
          const dst = byId.get(edge.target);
          if (!src || !dst) continue;

          const mx = (src.x + dst.x) * 0.5;
          const my = (src.y + dst.y) * 0.5;
          const vx = dst.x - src.x;
          const vy = dst.y - src.y;
          const curve = edge.kind === 'ownership' ? 0.06 : 0.14;
          const cx = mx - vy * curve;
          const cy = my + vx * curve;

          const isHighlighted = spot ? spot.activeEdges.has(edge.id) : false;
          let key: BucketKey;
          if (spot && !isHighlighted) {
            key = 'dim';
          } else if (isHighlighted) {
            key =
              edge.kind === 'hebbian'
                ? 'hi_hebbian'
                : edge.kind === 'skill_link'
                  ? 'hi_skill'
                  : edge.kind === 'entity'
                    ? 'hi_entity'
                    : 'hi_ownership';
          } else {
            key =
              edge.kind === 'hebbian'
                ? 'hebbian'
                : edge.kind === 'skill_link'
                  ? 'skill'
                  : edge.kind === 'entity'
                    ? 'entity'
                    : 'ownership';
          }
          buckets[key].push({
            sx: src.x,
            sy: src.y,
            cx,
            cy,
            dx: dst.x,
            dy: dst.y,
            id: edge.id,
            kind: edge.kind,
            hi: isHighlighted,
          });
        }

        const bucketStyles: Array<[BucketKey, string, number]> = [
          ['dim', isDark ? 'rgba(148, 163, 184, 0.04)' : 'rgba(100, 116, 139, 0.05)', 0.65],
          ['ownership', isDark ? 'rgba(148, 163, 184, 0.14)' : 'rgba(100, 116, 139, 0.16)', 0.85],
          ['entity', isDark ? 'rgba(56, 189, 248, 0.17)' : 'rgba(2, 132, 199, 0.16)', 0.9],
          ['skill', isDark ? 'rgba(16, 185, 129, 0.36)' : 'rgba(5, 150, 105, 0.30)', 1.2],
          ['hebbian', isDark ? 'rgba(251, 191, 36, 0.42)' : 'rgba(217, 119, 6, 0.38)', 1.35],
          ['hi_ownership', isDark ? 'rgba(196, 181, 253, 0.72)' : 'rgba(99, 102, 241, 0.6)', 1.6],
          ['hi_entity', 'rgba(56, 189, 248, 0.86)', 1.85],
          ['hi_skill', 'rgba(16, 185, 129, 0.94)', 2.1],
          ['hi_hebbian', 'rgba(251, 191, 36, 0.94)', 2.25],
        ];

        for (const [bKey, strokeStyle, lineWidth] of bucketStyles) {
          const list = buckets[bKey];
          if (list.length === 0) continue;
          ctx.strokeStyle = strokeStyle;
          ctx.lineWidth = lineWidth;
          ctx.beginPath();
          for (const seg of list) {
            ctx.moveTo(seg.sx, seg.sy);
            ctx.quadraticCurveTo(seg.cx, seg.cy, seg.dx, seg.dy);
          }
          ctx.stroke();
        }

        // Lightweight capped traveling synaptic pulses (max 24 dots per frame!)
        if (st.pulseEnabled) {
          const pulseList = spot
            ? [
                ...buckets.hi_hebbian,
                ...buckets.hi_skill,
                ...buckets.hi_entity,
                ...buckets.hi_ownership,
              ].slice(0, 24)
            : [...buckets.hebbian, ...buckets.skill].slice(0, 20);
          if (pulseList.length > 0) {
            hasPulses = true;
            for (const seg of pulseList) {
              const phase =
                (tSec * (seg.hi ? 0.8 : 0.32) + (hashString(seg.id) % 100) / 100) % 1;
              const inv = 1 - phase;
              const px = inv * inv * seg.sx + 2 * inv * phase * seg.cx + phase * phase * seg.dx;
              const py = inv * inv * seg.sy + 2 * inv * phase * seg.cy + phase * phase * seg.dy;
              ctx.fillStyle =
                seg.kind === 'skill_link'
                  ? '#34d399'
                  : seg.kind === 'hebbian'
                    ? '#fbbf24'
                    : '#38bdf8';
              ctx.beginPath();
              ctx.arc(px, py, seg.hi ? 2.8 : 2.0, 0, Math.PI * 2);
              ctx.fill();
            }
          }
        }
      }

      // 2. Draw Neurons & Hubs (flat translucent halo rings — ZERO radial gradients!)
      const labelQueue: Array<{
        x: number;
        y: number;
        text: string;
        fontSize: number;
        bold: boolean;
      }> = [];

      for (const n of nodesList) {
        const isSelected = st.selectedId === n.id;
        const isHovered = st.hoveredId === n.id;
        const isFocus = spot?.focusId === n.id;
        const isHop1 = spot?.hop1.has(n.id) ?? false;
        const isHop2 = spot?.hop2.has(n.id) ?? false;
        const dimmed = Boolean(spot && !isFocus && !isHop1 && !isHop2);

        ctx.globalAlpha = dimmed ? 0.16 : 1;

        // Lightweight concentric aura ring (20x faster than createRadialGradient)
        if (
          !dimmed &&
          (n.kind !== 'memory' || n.pinned || isSelected || isHovered || isHop1)
        ) {
          ctx.fillStyle = n.glow;
          ctx.beginPath();
          ctx.arc(n.x, n.y, n.radius * (isSelected || isHovered ? 2.15 : 1.7), 0, Math.PI * 2);
          ctx.fill();
        }

        // Node body geometry
        ctx.fillStyle = n.color;
        if (n.kind === 'skill') {
          drawHexagon(ctx, n.x, n.y, n.radius);
          ctx.fill();
          ctx.lineWidth = isSelected || isHovered ? 2.4 : 1.4;
          ctx.strokeStyle = isDark ? '#ecfdf5' : '#064e3b';
          ctx.stroke();
        } else if (n.kind === 'space_hub') {
          drawDiamond(ctx, n.x, n.y, n.radius);
          ctx.fill();
          ctx.lineWidth = 2;
          ctx.strokeStyle = isDark ? '#cffafe' : '#164e63';
          ctx.stroke();
        } else {
          ctx.beginPath();
          ctx.arc(n.x, n.y, n.radius, 0, Math.PI * 2);
          ctx.fill();

          if (n.pinned) {
            ctx.beginPath();
            ctx.arc(n.x, n.y, n.radius + 3, 0, Math.PI * 2);
            ctx.lineWidth = 1.6;
            ctx.strokeStyle = '#fbbf24';
            ctx.stroke();
          }
          if (n.kind === 'global_hub' || n.kind === 'agent_hub' || isSelected || isHovered) {
            ctx.beginPath();
            ctx.arc(n.x, n.y, n.radius + (isSelected ? 4.2 : 2), 0, Math.PI * 2);
            ctx.lineWidth = isSelected ? 2.4 : 1.5;
            ctx.strokeStyle = isSelected
              ? '#fbbf24'
              : isDark
                ? 'rgba(255,255,255,0.75)'
                : 'rgba(15,23,42,0.55)';
            ctx.stroke();
          }
        }

        // Subtle inner highlight dot for larger nodes
        if (n.radius >= 8) {
          ctx.fillStyle = 'rgba(255,255,255,0.42)';
          ctx.beginPath();
          ctx.arc(n.x - n.radius * 0.25, n.y - n.radius * 0.25, n.radius * 0.26, 0, Math.PI * 2);
          ctx.fill();
        }

        const showLabel =
          n.kind !== 'memory' ||
          isSelected ||
          isHovered ||
          isFocus ||
          isHop1 ||
          Boolean(st.normalizedQuery) ||
          (n.pinned && cam.zoom >= 0.78) ||
          cam.zoom >= 1.5;

        if (showLabel && !dimmed && labelQueue.length < 48) {
          labelQueue.push({
            x: n.x,
            y: n.y + n.radius + 6,
            text: n.kind === 'skill' ? `⚡ ${n.shortLabel}` : n.shortLabel,
            fontSize:
              n.kind === 'global_hub' || n.kind === 'agent_hub'
                ? 12.5
                : n.kind === 'skill' || n.kind === 'space_hub'
                  ? 11
                  : 10,
            bold: n.kind !== 'memory',
          });
        }
      }

      // 3. Draw crisp labels on top in one pass
      ctx.globalAlpha = 1;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'top';
      for (const lbl of labelQueue) {
        ctx.font = `${lbl.bold ? '700' : '500'} ${lbl.fontSize}px system-ui, -apple-system, sans-serif`;
        const approxW = Math.min(220, lbl.text.length * (lbl.fontSize * 0.78) + 12);
        const boxH = lbl.fontSize + 5;
        ctx.fillStyle = isDark ? 'rgba(15, 23, 42, 0.84)' : 'rgba(255, 255, 255, 0.90)';
        ctx.fillRect(lbl.x - approxW * 0.5, lbl.y - 2, approxW, boxH);
        ctx.fillStyle = isDark ? '#f1f5f9' : '#0f172a';
        ctx.fillText(lbl.text, lbl.x, lbl.y);
      }

      ctx.restore();

      // Keep running ONLY if camera is animating or active pulses exist; otherwise sleep at 0% CPU!
      if (!camSettled || hasPulses) {
        rafId = requestAnimationFrame(renderFrame);
      } else {
        running = false;
      }
    };

    const scheduleLoop = () => {
      if (running || document.hidden) return;
      running = true;
      rafId = requestAnimationFrame(renderFrame);
    };

    wakeCanvasRef.current = scheduleLoop;
    const onVisibility = () => {
      if (!document.hidden) scheduleLoop();
    };
    document.addEventListener('visibilitychange', onVisibility);
    scheduleLoop();

    return () => {
      themeObserver.disconnect();
      document.removeEventListener('visibilitychange', onVisibility);
      if (rafId) cancelAnimationFrame(rafId);
      running = false;
    };
  }, [viewMode]);

  // Screen <-> World coordinate projection & hit-testing (uses cached ResizeObserver rect — ZERO reflow)
  const screenToWorld = useCallback(
    (clientX: number, clientY: number) => {
      const rect = viewportRectRef.current;
      const sx = clientX - rect.left;
      const sy = clientY - rect.top;
      const offsetCenterX = inspectorOpen && rect.width > 840 ? (rect.width - 360) / 2 : rect.width / 2;
      const offsetCenterY = rect.height / 2 + 12;
      const cam = camRef.current;
      return {
        wx: (sx - offsetCenterX) / cam.zoom + cam.x,
        wy: (sy - offsetCenterY) / cam.zoom + cam.y,
      };
    },
    [inspectorOpen],
  );

  const hitTestNode = useCallback(
    (clientX: number, clientY: number): GraphNode | null => {
      const { wx, wy } = screenToWorld(clientX, clientY);
      // Reverse order so foreground/smaller nodes are easy to pick
      for (let i = graphNodes.length - 1; i >= 0; i -= 1) {
        const n = graphNodes[i];
        const dx = wx - n.x;
        const dy = wy - n.y;
        const hitR = Math.max(10, n.radius + 5);
        if (dx * dx + dy * dy <= hitR * hitR) {
          return n;
        }
      }
      return null;
    },
    [graphNodes, screenToWorld],
  );

  const handleMouseDown = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const hit = hitTestNode(e.clientX, e.clientY);
    if (hit) {
      dragStateRef.current = {
        mode: 'node',
        nodeId: hit.id,
        startClientX: e.clientX,
        startClientY: e.clientY,
        startCamX: camRef.current.targetX,
        startCamY: camRef.current.targetY,
        moved: false,
      };
    } else {
      dragStateRef.current = {
        mode: 'pan',
        startClientX: e.clientX,
        startClientY: e.clientY,
        startCamX: camRef.current.targetX,
        startCamY: camRef.current.targetY,
        moved: false,
      };
    }
  };

  const handleMouseMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const ds = dragStateRef.current;
    if (ds.mode === 'pan') {
      const dx = e.clientX - ds.startClientX;
      const dy = e.clientY - ds.startClientY;
      if (Math.abs(dx) > 3 || Math.abs(dy) > 3) ds.moved = true;
      camRef.current.targetX = ds.startCamX - dx / camRef.current.zoom;
      camRef.current.targetY = ds.startCamY - dy / camRef.current.zoom;
      wakeCanvasRef.current();
      return;
    }
    if (ds.mode === 'node' && ds.nodeId) {
      const dx = e.clientX - ds.startClientX;
      const dy = e.clientY - ds.startClientY;
      if (Math.abs(dx) > 3 || Math.abs(dy) > 3) ds.moved = true;
      const { wx, wy } = screenToWorld(e.clientX, e.clientY);
      dragOverridesRef.current.set(ds.nodeId, { x: wx, y: wy });
      const n = nodeById.get(ds.nodeId);
      if (n) {
        n.x = wx;
        n.y = wy;
      }
      wakeCanvasRef.current();
      return;
    }
    const clientX = e.clientX;
    const clientY = e.clientY;
    if (hoverMoveRafRef.current !== null) return;
    hoverMoveRafRef.current = requestAnimationFrame(() => {
      hoverMoveRafRef.current = null;
      const hit = hitTestNode(clientX, clientY);
      const nextId = hit?.id ?? null;
      if (nextId !== hoveredIdRef.current) {
        hoveredIdRef.current = nextId;
        setHoveredId(nextId);
      }
    });
  };

  const handleMouseUp = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const ds = dragStateRef.current;
    if (!ds.moved) {
      const hit = hitTestNode(e.clientX, e.clientY);
      if (hit) {
        setSelectedId(hit.id);
        setShowProposalsTab(false);
        setInspectorOpen(true);
      } else {
        setSelectedId(null);
      }
    }
    dragStateRef.current.mode = 'none';
    wakeCanvasRef.current();
  };

  const handleWheel = (e: React.WheelEvent<HTMLCanvasElement>) => {
    e.preventDefault();
    const factor = e.deltaY < 0 ? 1.12 : 0.89;
    const nextZoom = Math.max(0.32, Math.min(3.2, camRef.current.targetZoom * factor));
    camRef.current.targetZoom = nextZoom;
    setZoomPct(Math.round(nextZoom * 100));
    wakeCanvasRef.current();
  };

  const handleDoubleClick = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const hit = hitTestNode(e.clientX, e.clientY);
    if (hit) {
      flyToNode(hit.id);
    } else {
      fitViewport();
    }
  };

  const selectedNode = selectedId ? (nodeById.get(selectedId) ?? null) : null;
  const selectedNeighbors = useMemo(() => {
    if (!selectedNode) return [];
    const list = adjacencyMap.get(selectedNode.id) ?? [];
    return list
      .map(({ neighborId, edge }) => ({ node: nodeById.get(neighborId), edge }))
      .filter((x): x is { node: GraphNode; edge: GraphEdge } => Boolean(x.node))
      .sort((a, b) => b.edge.weight - a.edge.weight)
      .slice(0, 16);
  }, [selectedNode, adjacencyMap, nodeById]);

  const { hotCount, warmCount, coldCount } = useMemo(() => {
    let hot = 0;
    let warm = 0;
    let cold = 0;
    for (const c of cards) {
      if (c.mem_tier === 0) hot += 1;
      else if (c.mem_tier === 1) warm += 1;
      else cold += 1;
    }
    return { hotCount: hot, warmCount: warm, coldCount: cold };
  }, [cards]);
  const pendingProposals = useMemo(
    () => proposals.filter((p) => p.status_code === 0),
    [proposals],
  );

  const handleTriggerDistill = async () => {
    if (!onDistillKnowledge || distillBusy) return;
    setDistillBusy(true);
    try {
      await onDistillKnowledge({});
    } finally {
      setDistillBusy(false);
    }
  };

  const handleSaveMemoryPolicy = async () => {
    if (!token || policySaving) return;
    setPolicySaving(true);
    setPolicyMsg(null);
    try {
      const apiBase = (hubUrl || '').replace(/\/$/, '');
      const payload: MemoryPolicyConfig = {
        ...policyDraft,
        model_api_key: policyApiKeyInput.trim() ? policyApiKeyInput.trim() : undefined,
      };
      let res = await fetch(`${apiBase}/v1/world/memory-policy`, {
        method: 'PUT',
        headers: {
          Authorization: `Bearer ${token}`,
          'Content-Type': 'application/json',
        },
        body: JSON.stringify(payload),
      });
      let saved: MemoryPolicyConfig | null = null;
      let savedViaExtFallback = false;
      if (res.ok) {
        saved = (await res.json()) as MemoryPolicyConfig;
      } else if (res.status === 404) {
        // Fallback: persist directly to ext_documents so configuration is saved even before Hub restarts
        res = await fetch(`${apiBase}/v1/ext/world.memory_policy/default`, {
          method: 'PUT',
          headers: {
            Authorization: `Bearer ${token}`,
            'Content-Type': 'application/json',
          },
          body: JSON.stringify({ data: payload }),
        });
        if (!res.ok) {
          throw new Error(`HTTP ${res.status}`);
        }
        saved = payload;
        savedViaExtFallback = true;
      } else {
        const errText = await res.text().catch(() => '');
        throw new Error(errText || `HTTP ${res.status}`);
      }
      const merged: MemoryPolicyConfig = {
        ...DEFAULT_MEMORY_POLICY,
        ...(saved ?? payload),
        candidate_node_ids: Array.isArray(saved?.candidate_node_ids)
          ? saved.candidate_node_ids
          : payload.candidate_node_ids,
      };
      setMemoryPolicy(merged);
      setPolicyDraft(merged);
      setPolicyApiKeyInput('');
      setPolicyMsg(
        savedViaExtFallback
          ? '✅ 策略已保存到引擎配置（将在 Hub 下次重启更新后自动生效）'
          : '✅ 策略已实时生效',
      );
    } catch (err) {
      setPolicyMsg(`❌ 保存失败：${err instanceof Error ? err.message : '请求失败'}`);
    } finally {
      setPolicySaving(false);
    }
  };

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        paddingTop: 64,
        display: 'flex',
        flexDirection: 'column',
        background: 'var(--bg-canvas)',
        zIndex: 15,
      }}
    >
      {/* TOP CONTROL HUD */}
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 10,
          flexWrap: 'wrap',
          padding: '8px 18px',
          borderBottom: '1px solid var(--border-subtle)',
          background: 'var(--bg-surface)',
          zIndex: 5,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontWeight: 700, fontSize: 14 }}>
            <Brain size={17} style={{ color: '#8b5cf6' }} />
            <span>海马体记忆与技能脑图</span>
          </div>

          <div className="segmented-pill" style={{ padding: 2 }}>
            <button
              type="button"
              className={`seg-btn ${viewMode === 'graph' ? 'active' : ''}`}
              style={{ fontSize: 11.5, padding: '3px 9px' }}
              onClick={() => setViewMode('graph')}
            >
              <Network size={12} style={{ marginRight: 4 }} />
              神经元脑图
            </button>
            <button
              type="button"
              className={`seg-btn ${viewMode === 'list' ? 'active' : ''}`}
              style={{ fontSize: 11.5, padding: '3px 9px' }}
              onClick={() => setViewMode('list')}
            >
              <List size={12} style={{ marginRight: 4 }} />
              卡片与技能列表
            </button>
          </div>

          {/* Scope Filters */}
          <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
            {(
              [
                ['all', `全部 (${cards.length + worldSkills.length})`],
                ['skills', `⚡ 技能 (${worldSkills.length})`],
                [0, '私有'],
                [1, '空间'],
                [2, '全局'],
              ] as Array<['all' | 'skills' | MemScope, string]>
            ).map(([val, label]) => (
              <button
                key={String(val)}
                type="button"
                className={`btn btn-xs ${scopeFilter === val ? 'btn-primary' : 'btn-ghost'}`}
                onClick={() => setScopeFilter(val)}
              >
                {label}
              </button>
            ))}
          </div>

          {/* Tier Filters */}
          {scopeFilter !== 'skills' && (
            <div style={{ display: 'flex', gap: 3 }}>
              {(
                [
                  ['all', '全层级'],
                  [0, `🔥 热 ${hotCount}`],
                  [1, `🌤️ 温 ${warmCount}`],
                  [2, `❄️ 冷 ${coldCount}`],
                ] as Array<['all' | MemTier, string]>
              ).map(([val, label]) => (
                <button
                  key={String(val)}
                  type="button"
                  className={`btn btn-xs ${tierFilter === val ? 'btn-primary' : 'btn-ghost'}`}
                  onClick={() => setTierFilter(val)}
                >
                  {label}
                </button>
              ))}
            </div>
          )}

          {/* Agent Focus */}
          <select
            className="select select-compact"
            value={focusAgentId}
            onChange={(e) => setFocusAgentId(e.target.value)}
            style={{ fontSize: 11.5, height: 26 }}
            title="按员工聚焦记忆与技能子网"
          >
            <option value="all">全员神经元</option>
            {activeNodes.map((n) => (
              <option key={n.node_id} value={n.node_id}>
                {displayName(n.node_id)} ({n.node_id})
              </option>
            ))}
          </select>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
          {/* Search */}
          <div style={{ position: 'relative', display: 'flex', alignItems: 'center' }}>
            <Search
              size={13}
              style={{ position: 'absolute', left: 8, color: 'var(--text-muted)', pointerEvents: 'none' }}
            />
            <input
              type="text"
              className="input"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="搜索记忆、技能、实体标签..."
              style={{ paddingLeft: 26, paddingRight: search ? 24 : 8, height: 28, fontSize: 12, width: 210 }}
            />
            {search && (
              <button
                type="button"
                onClick={() => setSearch('')}
                style={{
                  position: 'absolute',
                  right: 6,
                  background: 'none',
                  border: 'none',
                  color: 'var(--text-muted)',
                  cursor: 'pointer',
                  padding: 0,
                }}
              >
                <X size={12} />
              </button>
            )}
          </div>

          {token && (
            <button
              type="button"
              className={`btn btn-xs ${policyModalOpen ? 'btn-primary' : 'btn-ghost'}`}
              onClick={() => {
                setPolicyDraft(memoryPolicy);
                setPolicyMsg(null);
                setPolicyModalOpen(true);
              }}
              title="配置休眠记忆提纯策略（指定模型 / 指定 Agent / 空闲 Agent 接管 / 自整理）与被动召回上下文上限"
            >
              ⚙️ 提纯策略
              <span className="badge tone-cyan" style={{ marginLeft: 4, fontSize: 10, padding: '0 5px' }}>
                {STRATEGY_LABELS[memoryPolicy.strategy]?.short ?? '规则'}
              </span>
            </button>
          )}

          {onDistillKnowledge && (
            <button
              type="button"
              className="btn btn-xs btn-primary"
              disabled={distillBusy}
              onClick={() => void handleTriggerDistill()}
              title="立即触发海马体知识沉淀，将高频协作轨迹提炼为长期记忆"
            >
              <Sparkles size={12} />
              {distillBusy ? '沉淀中…' : '沉淀知识'}
            </button>
          )}

          <button
            type="button"
            className={`btn btn-xs ${showProposalsTab ? 'btn-primary' : 'btn-ghost'}`}
            onClick={() => {
              setShowProposalsTab((v) => !v);
              setInspectorOpen(true);
            }}
            title="查看与审批员工人设自主演化提案"
          >
            🧬 演化提案
            {pendingProposals.length > 0 && (
              <span className="badge tone-rose" style={{ marginLeft: 4, fontSize: 10, padding: '0 5px' }}>
                {pendingProposals.length}
              </span>
            )}
          </button>

          <button
            type="button"
            className="btn btn-xs btn-ghost"
            onClick={() => setInspectorOpen((v) => !v)}
            title={inspectorOpen ? '收起右侧详情面板' : '展开右侧详情面板'}
          >
            <Layers size={12} />
            {inspectorOpen ? '收起面板' : '详情面板'}
          </button>
        </div>
      </div>

      {/* MAIN BODY: NEURAL CANVAS OR LIST MODE */}
      <div style={{ flex: 1, position: 'relative', overflow: 'hidden', display: 'flex' }}>
        {viewMode === 'graph' ? (
          <div ref={containerRef} style={{ flex: 1, position: 'relative', overflow: 'hidden' }}>
            <canvas
              ref={canvasRef}
              onMouseDown={handleMouseDown}
              onMouseMove={handleMouseMove}
              onMouseUp={handleMouseUp}
              onMouseLeave={() => {
                dragStateRef.current.mode = 'none';
                setHoveredId(null);
              }}
              onWheel={handleWheel}
              onDoubleClick={handleDoubleClick}
              style={{
                width: '100%',
                height: '100%',
                display: 'block',
                cursor: hoveredId ? 'pointer' : 'grab',
              }}
            />

            {/* BOTTOM-LEFT LEGEND & ZOOM TOOLBAR */}
            <div
              className="glass-pill"
              style={{
                position: 'absolute',
                left: 16,
                bottom: 16,
                display: 'flex',
                alignItems: 'center',
                gap: 10,
                padding: '6px 12px',
                fontSize: 11,
                flexWrap: 'wrap',
              }}
            >
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <span style={{ width: 8, height: 8, borderRadius: '50%', background: '#f97316' }} />
                热记忆
              </span>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <span style={{ width: 8, height: 8, borderRadius: '50%', background: '#38bdf8' }} />
                温记忆
              </span>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <span style={{ width: 8, height: 8, borderRadius: '50%', background: '#94a3b8' }} />
                冷归档
              </span>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                <span style={{ width: 8, height: 8, background: '#10b981', clipPath: 'polygon(50% 0%,100% 25%,100% 75%,50% 100%,0% 75%,0% 25%)' }} />
                技能 Playbook
              </span>
              <span style={{ opacity: 0.35 }}>|</span>
              <button
                type="button"
                className="btn btn-xs btn-ghost"
                style={{ padding: '2px 5px' }}
                onClick={() => {
                  camRef.current.targetZoom = Math.max(0.32, camRef.current.targetZoom * 0.85);
                  setZoomPct(Math.round(camRef.current.targetZoom * 100));
                  wakeCanvasRef.current();
                }}
                title="缩小"
              >
                <ZoomOut size={12} />
              </button>
              <span className="mono" style={{ minWidth: 34, textAlign: 'center' }}>
                {zoomPct}%
              </span>
              <button
                type="button"
                className="btn btn-xs btn-ghost"
                style={{ padding: '2px 5px' }}
                onClick={() => {
                  camRef.current.targetZoom = Math.min(3.2, camRef.current.targetZoom * 1.18);
                  setZoomPct(Math.round(camRef.current.targetZoom * 100));
                  wakeCanvasRef.current();
                }}
                title="放大"
              >
                <ZoomIn size={12} />
              </button>
              <button
                type="button"
                className="btn btn-xs btn-ghost"
                onClick={() => {
                  dragOverridesRef.current.clear();
                  fitViewport();
                }}
                title="重置视角并居中全部神经元"
              >
                <Maximize2 size={11} /> FIT
              </button>
              <button
                type="button"
                className={`btn btn-xs ${showSynapseEdges ? 'btn-primary' : 'btn-ghost'}`}
                onClick={() => setShowSynapseEdges((v) => !v)}
              >
                突触连线
              </button>
              <button
                type="button"
                className={`btn btn-xs ${pulseEnabled ? 'btn-primary' : 'btn-ghost'}`}
                onClick={() => setPulseEnabled((v) => !v)}
              >
                脉冲
              </button>
              {totalMatchedCards > visibleCards.length && (
                <button
                  type="button"
                  className="btn btn-xs btn-ghost"
                  onClick={() => setShowAllNeurons(true)}
                  title="当前优先展示最热门的前 180 颗神经元，点击展开全部"
                >
                  显示全部 {totalMatchedCards} 颗
                </button>
              )}
              {showAllNeurons && totalMatchedCards > 180 && (
                <button
                  type="button"
                  className="btn btn-xs btn-ghost"
                  onClick={() => setShowAllNeurons(false)}
                >
                  精简 Top 180
                </button>
              )}
            </div>

            {/* TOP-LEFT COMPACT TELEMETRY BADGE */}
            <div
              className="glass-pill mono"
              style={{
                position: 'absolute',
                left: 16,
                top: 14,
                padding: '5px 11px',
                fontSize: 11,
                display: 'flex',
                alignItems: 'center',
                gap: 10,
              }}
            >
              <span>🧠 {visibleCards.length}/{totalMatchedCards} 神经元</span>
              <span>⚡ {visibleSkills.length} 技能</span>
              <span>🔗 {graphEdges.length} 突触{hebbianSynapses.length > 0 ? ` (赫布 ${hebbianSynapses.length})` : ''}</span>
              <span style={{ color: 'var(--text-muted)' }}>悬停触发 2-hop 扩散高亮 · 拖拽可自由摆位</span>
            </div>
          </div>
        ) : (
          /* LIST VIEW MODE (CLEAN MULTI-COLUMN GRID FOR SKILLS & MEMORIES) */
          <div
            style={{
              flex: 1,
              overflowY: 'auto',
              padding: '18px 22px 48px',
              paddingRight: inspectorOpen ? 386 : 22,
            }}
          >
            {visibleSkills.length > 0 && (
              <section style={{ marginBottom: 22 }}>
                <div style={{ fontSize: 14, fontWeight: 700, marginBottom: 10, display: 'flex', alignItems: 'center', gap: 6 }}>
                  <Zap size={15} style={{ color: '#10b981' }} />
                  <span>团队结晶技能（Playbooks · {visibleSkills.length}）</span>
                </div>
                <div
                  style={{
                    display: 'grid',
                    gridTemplateColumns: 'repeat(auto-fill, minmax(300px, 1fr))',
                    gap: 12,
                  }}
                >
                  {visibleSkills.map((sk) => {
                    const st = skillStatusLabel(sk.status);
                    const author = sk.author_node_id || sk.created_by || '';
                    return (
                      <div
                        key={sk.skill_id}
                        className="card"
                        onClick={() => {
                          setSelectedId(`skill:${sk.skill_id}`);
                          setShowProposalsTab(false);
                          setInspectorOpen(true);
                        }}
                        style={{
                          padding: 13,
                          cursor: 'pointer',
                          borderColor: selectedId === `skill:${sk.skill_id}` ? '#10b981' : undefined,
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 6,
                        }}
                      >
                        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                          <span style={{ fontWeight: 700, fontSize: 13 }}>⚡ {sk.title}</span>
                          <span className={`badge ${st.tone}`} style={{ fontSize: 10 }}>
                            {st.text}
                          </span>
                        </div>
                        <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                          {truncateText(sk.trigger_when || sk.steps?.[0] || '', 90)}
                        </div>
                        <div className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)', display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                          {author && <span>作者 {displayName(author)}</span>}
                          <span>召回 {sk.recalled_count ?? 0}</span>
                          {typeof sk.win_rate === 'number' && <span>胜率 {Math.round(sk.win_rate * 100)}%</span>}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            )}

            {scopeFilter !== 'skills' && (
              <section>
                <div style={{ fontSize: 14, fontWeight: 700, marginBottom: 10, display: 'flex', alignItems: 'center', gap: 6 }}>
                  <Brain size={15} style={{ color: '#8b5cf6' }} />
                  <span>海马体记忆卡片（{visibleCards.length}）</span>
                </div>
                <div
                  style={{
                    display: 'grid',
                    gridTemplateColumns: 'repeat(auto-fill, minmax(310px, 1fr))',
                    gap: 10,
                  }}
                >
                  {visibleCards.slice(0, 120).map((c) => {
                    const tl = tierLabel(c.mem_tier);
                    return (
                      <div
                        key={c.card_id}
                        className="card"
                        onClick={() => {
                          setSelectedId(`card:${c.card_id}`);
                          setShowProposalsTab(false);
                          setInspectorOpen(true);
                        }}
                        style={{
                          padding: 12,
                          cursor: 'pointer',
                          borderColor: selectedId === `card:${c.card_id}` ? '#8b5cf6' : undefined,
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 6,
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 5, flexWrap: 'wrap' }}>
                          <span className="badge tone-indigo" style={{ fontSize: 10 }}>{scopeLabel(c.mem_scope)}</span>
                          <span className={`badge ${tl.tone}`} style={{ fontSize: 10 }}>{tl.text}</span>
                          {c.pinned && <span className="badge tone-amber" style={{ fontSize: 10 }}>📌 置顶</span>}
                          <span className="mono" style={{ fontSize: 10, color: 'var(--text-muted)', marginLeft: 'auto' }}>
                            {c.mem_scope === 0 ? displayName(c.owner_id) : c.owner_id} · 召回 {c.recall_count}
                          </span>
                        </div>
                        <div style={{ fontSize: 12, lineHeight: 1.5, color: 'var(--text-primary)' }}>
                          {truncateText(c.summary, 150)}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </section>
            )}
          </div>
        )}

        {/* RIGHT FLOATING GLASS INSPECTOR PANEL */}
        {inspectorOpen && (
          <aside
            style={{
              position: 'absolute',
              right: 12,
              top: 12,
              bottom: 12,
              width: 356,
              maxWidth: 'calc(100vw - 24px)',
              borderRadius: 14,
              background: 'var(--bg-surface)',
              border: '1px solid var(--border-subtle)',
              boxShadow: '0 12px 32px rgba(15, 23, 42, 0.16)',
              display: 'flex',
              flexDirection: 'column',
              overflow: 'hidden',
              zIndex: 8,
            }}
          >
            <div
              style={{
                padding: '10px 14px',
                borderBottom: '1px solid var(--border-subtle)',
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 8,
              }}
            >
              <div style={{ fontWeight: 700, fontSize: 13, display: 'flex', alignItems: 'center', gap: 6 }}>
                {showProposalsTab ? (
                  <>🧬 人设演化提案 ({proposals.length})</>
                ) : selectedNode?.kind === 'skill' ? (
                  <>⚡ 技能 Playbook 详情</>
                ) : selectedNode?.kind === 'memory' ? (
                  <>💫 记忆神经元详情</>
                ) : selectedNode?.kind === 'agent_hub' ? (
                  <>👤 {selectedNode.shortLabel} · 记忆核</>
                ) : (
                  <>🧠 海马体神经中枢总览</>
                )}
              </div>
              <div style={{ display: 'flex', gap: 4 }}>
                {(selectedNode || showProposalsTab) && (
                  <button
                    type="button"
                    className="btn btn-xs btn-ghost"
                    onClick={() => {
                      setSelectedId(null);
                      setShowProposalsTab(false);
                    }}
                    title="返回总览"
                  >
                    总览
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-xs btn-ghost"
                  onClick={() => setInspectorOpen(false)}
                >
                  <X size={13} />
                </button>
              </div>
            </div>

            <div style={{ flex: 1, overflowY: 'auto', padding: 14, display: 'flex', flexDirection: 'column', gap: 12 }}>
              {/* TAB: EVOLUTION PROPOSALS */}
              {showProposalsTab ? (
                <>
                  <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                    {activeNodes.map((n) => (
                      <button
                        key={n.node_id}
                        type="button"
                        className="btn btn-xs"
                        disabled={busyActionId === `evolve:${n.node_id}`}
                        onClick={async () => {
                          setBusyActionId(`evolve:${n.node_id}`);
                          try {
                            await onProposeEvolution(n.node_id);
                          } finally {
                            setBusyActionId(null);
                          }
                        }}
                      >
                        ✨ 触发 {displayName(n.node_id)} 演化
                      </button>
                    ))}
                  </div>
                  {proposals.length === 0 ? (
                    <div style={{ fontSize: 12, color: 'var(--text-muted)', textAlign: 'center', padding: 24 }}>
                      暂无人设演化提案
                    </div>
                  ) : (
                    proposals.map((p) => {
                      const st = lookupEntry(PROPOSAL_STATUS_DICT, p.status_code);
                      return (
                        <div key={p.proposal_id} className="card" style={{ padding: 10, display: 'flex', flexDirection: 'column', gap: 6 }}>
                          <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                            <span style={{ fontWeight: 700, fontSize: 12 }}>{displayName(p.node_id)}</span>
                            <span className={`badge tone-${st.tone}`} style={{ fontSize: 10 }}>{st.label}</span>
                          </div>
                          <div style={{ fontSize: 11.5, lineHeight: 1.5, whiteSpace: 'pre-wrap' }}>
                            {truncateText(p.proposed_essence, 240)}
                          </div>
                          <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap' }}>
                            {p.status_code === 0 && (
                              <>
                                <button
                                  type="button"
                                  className="btn btn-xs btn-primary"
                                  onClick={() => void onResolveProposal(p.proposal_id, 0)}
                                >
                                  <Check size={11} /> 批准生效
                                </button>
                                <button
                                  type="button"
                                  className="btn btn-xs"
                                  onClick={() => void onResolveProposal(p.proposal_id, 1)}
                                >
                                  拒绝
                                </button>
                              </>
                            )}
                            {p.status_code === 1 && onRollbackProposal && (
                              <button
                                type="button"
                                className="btn btn-xs"
                                onClick={() => void onRollbackProposal(p.proposal_id)}
                              >
                                <RotateCcw size={11} /> 回滚
                              </button>
                            )}
                            {onDeleteProposal && (
                              <button
                                type="button"
                                className="btn btn-xs btn-ghost"
                                onClick={() => void onDeleteProposal(p.proposal_id)}
                              >
                                <Trash2 size={11} /> 删除
                              </button>
                            )}
                          </div>
                        </div>
                      );
                    })
                  )}
                </>
              ) : selectedNode?.kind === 'memory' && selectedNode.card ? (
                /* INSPECT MEMORY NEURON */
                (() => {
                  const c = selectedNode.card;
                  const tl = tierLabel(c.mem_tier);
                  const heatPct = Math.round(Math.max(0, Math.min(1, c.heat_score)) * 100);
                  return (
                    <>
                      <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', alignItems: 'center' }}>
                        <span className="badge tone-indigo">{scopeLabel(c.mem_scope)}</span>
                        <span className={`badge ${tl.tone}`}>{tl.text}</span>
                        {c.pinned && <span className="badge tone-amber">📌 已置顶</span>}
                        <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)', marginLeft: 'auto' }}>
                          召回 {c.recall_count} 次
                        </span>
                      </div>
                      <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        归属：{c.mem_scope === 0 ? displayName(c.owner_id) : c.owner_id} · {c.card_id}
                      </div>
                      <div
                        style={{
                          padding: 10,
                          borderRadius: 10,
                          background: 'var(--bg-input)',
                          fontSize: 12.5,
                          lineHeight: 1.6,
                          whiteSpace: 'pre-wrap',
                          wordBreak: 'break-word',
                        }}
                      >
                        {c.summary}
                      </div>

                      {/* Heat Meter */}
                      <div>
                        <div className="mono" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, marginBottom: 4 }}>
                          <span>记忆热度 (heat_score)</span>
                          <span>{heatPct}%</span>
                        </div>
                        <div style={{ height: 6, borderRadius: 999, background: 'var(--bg-input)', overflow: 'hidden' }}>
                          <div
                            style={{
                              width: `${heatPct}%`,
                              height: '100%',
                              background: c.mem_tier === 0 ? '#f97316' : c.mem_tier === 1 ? '#38bdf8' : '#94a3b8',
                            }}
                          />
                        </div>
                      </div>

                      {/* Entity Tags */}
                      {c.entity_ids.length > 0 && (
                        <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                          {c.entity_ids.map((e) => (
                            <button
                              key={e}
                              type="button"
                              className="badge tone-slate mono"
                              style={{ cursor: 'pointer', fontSize: 10 }}
                              onClick={() => setSearch(e)}
                              title="点击按此实体标签聚焦关联神经元"
                            >
                              #{e}
                            </button>
                          ))}
                        </div>
                      )}

                      {/* Actions */}
                      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                        <button
                          type="button"
                          className={`btn btn-xs ${c.pinned ? 'btn-primary' : ''}`}
                          disabled={busyActionId === c.card_id}
                          onClick={async () => {
                            setBusyActionId(c.card_id);
                            try {
                              await onPatchCard(c.card_id, { pinned: !c.pinned });
                            } finally {
                              setBusyActionId(null);
                            }
                          }}
                        >
                          <Pin size={11} /> {c.pinned ? '取消置顶' : '置顶记忆'}
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={busyActionId === c.card_id}
                          onClick={async () => {
                            setBusyActionId(c.card_id);
                            try {
                              await onPatchCard(c.card_id, { mem_tier: c.mem_tier === 2 ? 0 : 2 });
                            } finally {
                              setBusyActionId(null);
                            }
                          }}
                        >
                          {c.mem_tier === 2 ? <><Flame size={11} /> 解冻升热</> : <><Snowflake size={11} /> 标冷归档</>}
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          style={{ color: '#e11d48', marginLeft: 'auto' }}
                          disabled={busyActionId === c.card_id}
                          onClick={async () => {
                            setBusyActionId(c.card_id);
                            try {
                              await onDeleteCard(c.card_id);
                              setSelectedId(null);
                            } finally {
                              setBusyActionId(null);
                            }
                          }}
                        >
                          <Trash2 size={11} /> 删除
                        </button>
                      </div>

                      {/* Synaptic Neighbors */}
                      {selectedNeighbors.length > 0 && (
                        <div>
                          <div style={{ fontSize: 11.5, fontWeight: 700, marginBottom: 6, color: 'var(--text-secondary)' }}>
                            🔗 突触关联神经元（{selectedNeighbors.length}）
                          </div>
                          <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                            {selectedNeighbors.map(({ node: nb, edge }) => (
                              <button
                                key={edge.id}
                                type="button"
                                onClick={() => flyToNode(nb.id)}
                                style={{
                                  textAlign: 'left',
                                  padding: '6px 8px',
                                  borderRadius: 8,
                                  border: '1px solid var(--border-subtle)',
                                  background: 'var(--bg-input)',
                                  color: 'var(--text-primary)',
                                  cursor: 'pointer',
                                  fontSize: 11.5,
                                  display: 'flex',
                                  alignItems: 'center',
                                  justifyContent: 'space-between',
                                  gap: 6,
                                }}
                              >
                                <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                                  {nb.kind === 'skill' ? '⚡ ' : nb.kind === 'agent_hub' ? '👤 ' : '💫 '}
                                  {nb.shortLabel}
                                </span>
                                <span className="mono" style={{ fontSize: 10, color: 'var(--text-muted)', flexShrink: 0 }}>
                                  {edge.label || (edge.kind === 'hebbian' ? `w=${edge.weight.toFixed(2)}` : edge.kind)}
                                </span>
                              </button>
                            ))}
                          </div>
                        </div>
                      )}
                    </>
                  );
                })()
              ) : selectedNode?.kind === 'skill' && selectedNode.skill ? (
                /* INSPECT SKILL PLAYBOOK */
                (() => {
                  const sk = selectedNode.skill;
                  const st = skillStatusLabel(sk.status);
                  const author = sk.author_node_id || sk.created_by || '';
                  return (
                    <>
                      <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                        <span className={`badge ${st.tone}`}>{st.text}</span>
                        {typeof sk.win_rate === 'number' && (
                          <span className="badge tone-emerald mono">胜率 {Math.round(sk.win_rate * 100)}%</span>
                        )}
                        <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)', marginLeft: 'auto' }}>
                          召回 {sk.recalled_count ?? 0} 次
                        </span>
                      </div>
                      <div style={{ fontSize: 14, fontWeight: 700 }}>{sk.title}</div>
                      <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        {sk.skill_id} {author ? `· 作者 ${displayName(author)}` : ''}
                      </div>

                      {sk.trigger_when && (
                        <div style={{ fontSize: 12, padding: 9, borderRadius: 8, background: 'var(--bg-input)' }}>
                          <div style={{ fontWeight: 700, fontSize: 11, color: 'var(--text-muted)', marginBottom: 3 }}>
                            触发场景
                          </div>
                          {sk.trigger_when}
                        </div>
                      )}

                      {sk.steps && sk.steps.length > 0 && (
                        <div>
                          <div style={{ fontWeight: 700, fontSize: 11.5, marginBottom: 5 }}>执行步骤</div>
                          <ol style={{ margin: 0, paddingLeft: 18, fontSize: 12, lineHeight: 1.55, display: 'flex', flexDirection: 'column', gap: 4 }}>
                            {sk.steps.map((step, i) => (
                              <li key={i}>{step}</li>
                            ))}
                          </ol>
                        </div>
                      )}

                      {sk.pitfalls && sk.pitfalls.length > 0 && (
                        <div style={{ fontSize: 11.5, padding: 9, borderRadius: 8, background: 'rgba(245, 158, 11, 0.09)', border: '1px solid rgba(245, 158, 11, 0.25)' }}>
                          <div style={{ fontWeight: 700, marginBottom: 4 }}>⚠️ 避坑提醒</div>
                          {sk.pitfalls.map((pf, i) => (
                            <div key={i}>• {pf}</div>
                          ))}
                        </div>
                      )}

                      {sk.tags && sk.tags.length > 0 && (
                        <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                          {sk.tags.map((t) => (
                            <button
                              key={t}
                              type="button"
                              className="badge tone-indigo mono"
                              style={{ cursor: 'pointer', fontSize: 10 }}
                              onClick={() => setSearch(t)}
                            >
                              #{t}
                            </button>
                          ))}
                        </div>
                      )}

                      {onDeleteSkill && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          style={{ color: '#e11d48', alignSelf: 'flex-start' }}
                          onClick={async () => {
                            await onDeleteSkill(sk.skill_id);
                            setSelectedId(null);
                          }}
                        >
                          <Trash2 size={11} /> 删除此技能
                        </button>
                      )}
                    </>
                  );
                })()
              ) : selectedNode?.kind === 'agent_hub' && selectedNode.nodeMeta ? (
                /* INSPECT AGENT SOMA HUB */
                (() => {
                  const nid = selectedNode.nodeMeta.node_id;
                  const agentCards = cards.filter((c) => c.owner_id === nid);
                  const agentSkills = worldSkills.filter(
                    (s) => (s.author_node_id || s.created_by) === nid || (s.contributors ?? []).includes(nid),
                  );
                  const sync = syncNodes.find((s) => s.node_id === nid);
                  return (
                    <>
                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                        <div>
                          <div style={{ fontSize: 15, fontWeight: 700 }}>{displayName(nid)}</div>
                          <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>{nid}</div>
                        </div>
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          onClick={() => setFocusAgentId(focusAgentId === nid ? 'all' : nid)}
                        >
                          <Focus size={11} /> {focusAgentId === nid ? '取消聚焦' : '只看此员工'}
                        </button>
                      </div>

                      <div className="mono" style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 6 }}>
                        <div className="card" style={{ padding: 8, textAlign: 'center' }}>
                          <div style={{ fontSize: 16, fontWeight: 700, color: '#f97316' }}>
                            {agentCards.filter((c) => c.mem_tier === 0).length}
                          </div>
                          <div style={{ fontSize: 10, color: 'var(--text-muted)' }}>热记忆</div>
                        </div>
                        <div className="card" style={{ padding: 8, textAlign: 'center' }}>
                          <div style={{ fontSize: 16, fontWeight: 700, color: '#38bdf8' }}>
                            {agentCards.filter((c) => c.mem_tier === 1).length}
                          </div>
                          <div style={{ fontSize: 10, color: 'var(--text-muted)' }}>温记忆</div>
                        </div>
                        <div className="card" style={{ padding: 8, textAlign: 'center' }}>
                          <div style={{ fontSize: 16, fontWeight: 700, color: '#10b981' }}>
                            {agentSkills.length}
                          </div>
                          <div style={{ fontSize: 10, color: 'var(--text-muted)' }}>结晶技能</div>
                        </div>
                      </div>

                      {sync && (
                        <div className="mono" style={{ fontSize: 11, padding: 8, borderRadius: 8, background: 'var(--bg-input)' }}>
                          ☁️ 本地同步：{sync.sync_mode} · 上云 {sync.total_pushed} · 最近 {formatShortTime(sync.last_sync_ts)}
                        </div>
                      )}

                      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => void onProposeEvolution(nid)}
                        >
                          🧬 发起人设演化
                        </button>
                        {onOpenNodeInspector && (
                          <button
                            type="button"
                            className="btn btn-xs btn-ghost"
                            onClick={() => onOpenNodeInspector(nid)}
                          >
                            <Compass size={11} /> 回到 2D 工位
                          </button>
                        )}
                      </div>

                      {agentCards.length > 0 && (
                        <div>
                          <div style={{ fontSize: 11.5, fontWeight: 700, marginBottom: 6 }}>🔥 最高热度记忆</div>
                          <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                            {[...agentCards]
                              .sort((a, b) => b.recall_count - a.recall_count)
                              .slice(0, 8)
                              .map((c) => (
                                <button
                                  key={c.card_id}
                                  type="button"
                                  onClick={() => flyToNode(`card:${c.card_id}`)}
                                  style={{
                                    textAlign: 'left',
                                    padding: '6px 8px',
                                    borderRadius: 8,
                                    border: '1px solid var(--border-subtle)',
                                    background: 'var(--bg-input)',
                                    color: 'var(--text-primary)',
                                    cursor: 'pointer',
                                    fontSize: 11.5,
                                  }}
                                >
                                  {truncateText(c.summary, 64)}
                                </button>
                              ))}
                          </div>
                        </div>
                      )}
                    </>
                  );
                })()
              ) : (
                /* OVERVIEW PANEL WHEN NOTHING SELECTED */
                <>
                  <div className="mono" style={{ display: 'grid', gridTemplateColumns: 'repeat(2, 1fr)', gap: 8 }}>
                    <div className="card" style={{ padding: 10 }}>
                      <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>海马体记忆神经元</div>
                      <div style={{ fontSize: 20, fontWeight: 700, marginTop: 2 }}>{cards.length}</div>
                      <div style={{ fontSize: 10.5, color: 'var(--text-muted)', marginTop: 2 }}>
                        🔥 {hotCount} · 🌤️ {warmCount} · ❄️ {coldCount}
                      </div>
                    </div>
                    <div className="card" style={{ padding: 10 }}>
                      <div style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>结晶技能 & 突触</div>
                      <div style={{ fontSize: 20, fontWeight: 700, marginTop: 2, color: '#10b981' }}>
                        {worldSkills.length}
                      </div>
                      <div style={{ fontSize: 10.5, color: 'var(--text-muted)', marginTop: 2 }}>
                        🔗 {graphEdges.length} 条神经连线
                      </div>
                    </div>
                  </div>

                  {/* Always-visible Memory Consolidation & Anti-Storm Policy Card */}
                  {token && (
                    <div
                      className="card"
                      style={{
                        padding: '10px 12px',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                        border: '1px solid var(--border-cyan)',
                        background: 'var(--accent-cyan-soft)',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
                        <span style={{ fontSize: 12, fontWeight: 700, color: 'var(--text-primary)' }}>
                          ⚙️ 休眠提纯 & 防风暴策略
                        </span>
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          onClick={() => {
                            setPolicyDraft(memoryPolicy);
                            setPolicyMsg(null);
                            setPolicyModalOpen(true);
                          }}
                        >
                          配置策略
                        </button>
                      </div>
                      <div style={{ fontSize: 11, color: 'var(--text-secondary)', lineHeight: 1.45 }}>
                        当前提纯：<strong>{STRATEGY_LABELS[memoryPolicy.strategy]?.title ?? '0-Token 纯规则'}</strong>
                        {' · '}被动注入上限：
                        <strong className="mono">
                          {memoryPolicy.passive_recall_max_tokens === 0 || memoryPolicy.passive_recall_max_cards === 0
                            ? '0 (纯按需 MCP)'
                            : `${memoryPolicy.passive_recall_max_tokens} tok / ${memoryPolicy.passive_recall_max_cards} 条`}
                        </strong>
                      </div>
                    </div>
                  )}

                  {/* Quick Jump to Agents */}
                  <div>
                    <div style={{ fontSize: 11.5, fontWeight: 700, marginBottom: 6 }}>👤 员工记忆核（点击飞跃聚焦）</div>
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                      {activeNodes.map((n) => {
                        const cnt = cards.filter((c) => c.owner_id === n.node_id).length;
                        const skCnt = worldSkills.filter(
                          (s) => (s.author_node_id || s.created_by) === n.node_id,
                        ).length;
                        return (
                          <button
                            key={n.node_id}
                            type="button"
                            onClick={() => flyToNode(`hub:agent:${n.node_id}`)}
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              justifyContent: 'space-between',
                              padding: '7px 10px',
                              borderRadius: 9,
                              border: '1px solid var(--border-subtle)',
                              background: 'var(--bg-input)',
                              color: 'var(--text-primary)',
                              cursor: 'pointer',
                              fontSize: 12,
                            }}
                          >
                            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontWeight: 600 }}>
                              <span
                                style={{
                                  width: 9,
                                  height: 9,
                                  borderRadius: '50%',
                                  background: agentColorMap[n.node_id] ?? '#6366f1',
                                }}
                              />
                              {displayName(n.node_id)}
                            </span>
                            <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                              🧠 {cnt} · ⚡ {skCnt}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>

                  {/* Top Skills */}
                  {worldSkills.length > 0 && (
                    <div>
                      <div style={{ fontSize: 11.5, fontWeight: 700, marginBottom: 6 }}>⚡ 核心结晶技能</div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 5 }}>
                        {worldSkills.slice(0, 6).map((sk) => {
                          const st = skillStatusLabel(sk.status);
                          return (
                            <button
                              key={sk.skill_id}
                              type="button"
                              onClick={() => flyToNode(`skill:${sk.skill_id}`)}
                              style={{
                                display: 'flex',
                                alignItems: 'center',
                                justifyContent: 'space-between',
                                gap: 6,
                                padding: '6px 9px',
                                borderRadius: 8,
                                border: '1px solid var(--border-subtle)',
                                background: 'var(--bg-input)',
                                color: 'var(--text-primary)',
                                cursor: 'pointer',
                                fontSize: 11.5,
                                textAlign: 'left',
                              }}
                            >
                              <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                                ⚡ {sk.title}
                              </span>
                              <span className={`badge ${st.tone}`} style={{ fontSize: 9.5, flexShrink: 0 }}>
                                {st.text}
                              </span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  )}

                  {/* Compact Sync Status */}
                  {syncNodes.length > 0 && (
                    <div>
                      <div style={{ fontSize: 11.5, fontWeight: 700, marginBottom: 6 }}>☁️ 节点周期云同步</div>
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                        {syncNodes.map((sn) => (
                          <div
                            key={sn.node_id}
                            className="mono"
                            style={{
                              fontSize: 10.5,
                              padding: '5px 8px',
                              borderRadius: 7,
                              background: 'var(--bg-input)',
                              display: 'flex',
                              justifyContent: 'space-between',
                            }}
                          >
                            <span>{displayName(sn.node_id)}</span>
                            <span style={{ color: 'var(--text-muted)' }}>
                              {sn.sync_mode} · 上云 {sn.total_pushed} · {formatShortTime(sn.last_sync_ts)}
                            </span>
                          </div>
                        ))}
                      </div>
                    </div>
                  )}
                </>
              )}
            </div>
          </aside>
        )}
      </div>

      {/* CONFIGURABLE MEMORY CONSOLIDATION & ANTI-STORM RECALL POLICY MODAL */}
      {policyModalOpen && (
        <div
          onClick={() => setPolicyModalOpen(false)}
          style={{
            position: 'fixed',
            inset: 0,
            zIndex: 60,
            background: 'rgba(15, 23, 42, 0.56)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            padding: 16,
          }}
        >
          <div
            onClick={(e) => e.stopPropagation()}
            style={{
              width: 'min(540px, 100%)',
              maxHeight: '86vh',
              overflowY: 'auto',
              borderRadius: 16,
              background: 'var(--bg-glass-strong)',
              border: '1px solid var(--border-strong)',
              boxShadow: 'var(--shadow-drawer)',
              padding: 18,
              display: 'flex',
              flexDirection: 'column',
              gap: 14,
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <div>
                <div style={{ fontSize: 15, fontWeight: 700, color: 'var(--text-primary)' }}>
                  ⚙️ 记忆提纯与防上下文风暴策略
                </div>
                <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginTop: 2 }}>
                  自由配置休眠提纯执行者，并控制每轮被动注入上限（不改写 Agent 主动写入的记忆）
                </div>
              </div>
              <button
                type="button"
                className="btn btn-xs btn-ghost"
                onClick={() => setPolicyModalOpen(false)}
              >
                <X size={14} />
              </button>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              <label style={{ fontSize: 12, fontWeight: 700, color: 'var(--text-primary)' }}>
                1. 休眠记忆提纯策略（由谁负责把事件日志提纯成人话卡片）
              </label>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(2, minmax(0, 1fr))', gap: 6 }}>
                {(Object.keys(STRATEGY_LABELS) as ConsolidationStrategy[]).map((key) => {
                  const active = policyDraft.strategy === key;
                  return (
                    <button
                      key={key}
                      type="button"
                      onClick={() => setPolicyDraft((p) => ({ ...p, strategy: key }))}
                      style={{
                        textAlign: 'left',
                        padding: '8px 10px',
                        borderRadius: 10,
                        border: active
                          ? '1.5px solid var(--accent-cyan)'
                          : '1px solid var(--border-subtle)',
                        background: active ? 'var(--accent-cyan-soft)' : 'var(--bg-surface)',
                        cursor: 'pointer',
                      }}
                    >
                      <div style={{ fontSize: 12, fontWeight: 700, color: 'var(--text-primary)' }}>
                        {STRATEGY_LABELS[key].title}
                      </div>
                      <div style={{ fontSize: 10.5, color: 'var(--text-muted)', marginTop: 2, lineHeight: 1.35 }}>
                        {STRATEGY_LABELS[key].desc}
                      </div>
                    </button>
                  );
                })}
              </div>
            </div>

            {policyDraft.strategy === 'designated_agent' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <label style={{ fontSize: 12, fontWeight: 600 }}>指定整理员 Agent</label>
                <select
                  className="select"
                  value={policyDraft.designated_node_id ?? ''}
                  onChange={(e) =>
                    setPolicyDraft((p) => ({ ...p, designated_node_id: e.target.value || null }))
                  }
                >
                  <option value="">— 请选择在线 Agent —</option>
                  {activeNodes.map((n) => (
                    <option key={n.node_id} value={n.node_id}>
                      {displayName(n.node_id)} ({n.node_id})
                    </option>
                  ))}
                </select>
              </div>
            )}

            {policyDraft.strategy === 'idle_agent' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <label style={{ fontSize: 12, fontWeight: 600 }}>
                  候选整理员池（留空 = 全部在线空闲 Agent，自动优先选低成本角色）
                </label>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {activeNodes.map((n) => {
                    const checked = policyDraft.candidate_node_ids.includes(n.node_id);
                    return (
                      <button
                        key={n.node_id}
                        type="button"
                        className={`btn btn-xs ${checked ? 'btn-primary' : 'btn-ghost'}`}
                        onClick={() =>
                          setPolicyDraft((p) => ({
                            ...p,
                            candidate_node_ids: checked
                              ? p.candidate_node_ids.filter((id) => id !== n.node_id)
                              : [...p.candidate_node_ids, n.node_id],
                          }))
                        }
                      >
                        {checked ? '✓ ' : ''}
                        {displayName(n.node_id)}
                      </button>
                    );
                  })}
                </div>
              </div>
            )}

            {policyDraft.strategy === 'model_endpoint' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                <label style={{ fontSize: 12, fontWeight: 600 }}>
                  OpenAI 兼容模型接口（留空将自动复用服务端环境变量 KHORA_CONSOLIDATOR_* 或 JEV）
                </label>
                <input
                  className="input mono"
                  value={policyDraft.model_base_url ?? ''}
                  onChange={(e) =>
                    setPolicyDraft((p) => ({ ...p, model_base_url: e.target.value || null }))
                  }
                  placeholder="Base URL，例如 https://api.deepseek.com/v1"
                />
                <input
                  className="input mono"
                  value={policyDraft.model_name ?? ''}
                  onChange={(e) =>
                    setPolicyDraft((p) => ({ ...p, model_name: e.target.value || null }))
                  }
                  placeholder="Model，例如 deepseek-chat"
                />
                <input
                  className="input mono"
                  type="password"
                  value={policyApiKeyInput}
                  onChange={(e) => setPolicyApiKeyInput(e.target.value)}
                  placeholder={
                    policyDraft.has_api_key
                      ? '已配置 API Key（留空保持不变）'
                      : 'API Key（可选，留空复用环境变量）'
                  }
                />
              </div>
            )}

            {(policyDraft.strategy === 'designated_agent' ||
              policyDraft.strategy === 'idle_agent' ||
              policyDraft.strategy === 'self_agent') && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={policyDraft.defer_when_curator_busy}
                    onChange={(e) =>
                      setPolicyDraft((p) => ({ ...p, defer_when_curator_busy: e.target.checked }))
                    }
                  />
                  <span>整理员忙碌时自动延后到下次空闲窗口（绝不抢占正在干正事的 Agent）</span>
                </label>
                <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={policyDraft.fallback_to_rule}
                    onChange={(e) =>
                      setPolicyDraft((p) => ({ ...p, fallback_to_rule: e.target.checked }))
                    }
                  />
                  <span>策略不可用时允许安全降级为 0-Token 规则清洗</span>
                </label>
              </div>
            )}

            <div
              style={{
                padding: '10px 12px',
                borderRadius: 10,
                background: 'var(--bg-surface-subtle)',
                border: '1px solid var(--border-subtle)',
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
              }}
            >
              <div style={{ fontSize: 12, fontWeight: 700, color: 'var(--text-primary)' }}>
                2. 防上下文风暴 · 每轮被动召回硬上限
              </div>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 10 }}>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>被动记忆 Token 上限（0 = 纯按需零注入）</span>
                  <input
                    type="number"
                    min={0}
                    max={2048}
                    step={32}
                    className="input mono"
                    value={policyDraft.passive_recall_max_tokens}
                    onChange={(e) =>
                      setPolicyDraft((p) => ({
                        ...p,
                        passive_recall_max_tokens: Math.max(0, Math.min(2048, Number(e.target.value) || 0)),
                      }))
                    }
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>最多注入条数（0 = 纯按需零注入）</span>
                  <input
                    type="number"
                    min={0}
                    max={12}
                    className="input mono"
                    value={policyDraft.passive_recall_max_cards}
                    onChange={(e) =>
                      setPolicyDraft((p) => ({
                        ...p,
                        passive_recall_max_cards: Math.max(0, Math.min(12, Number(e.target.value) || 0)),
                      }))
                    }
                  />
                </label>
              </div>
              <div style={{ fontSize: 11, color: 'var(--text-muted)', lineHeight: 1.45 }}>
                短闲聊 / 问时间自动 0 注入；泛空间标签（如 sp_zero）不再做 1-hop 连锁扩散；技能最多注入 1 行索引，详情由 Agent 按需调 `khora_mem_search` / `khora_skill_search` 拉取。
              </div>
            </div>

            {policyMsg && (
              <div style={{ fontSize: 12, fontWeight: 600, color: policyMsg.startsWith('✅') ? 'var(--accent-emerald)' : 'var(--accent-rose)' }}>
                {policyMsg}
              </div>
            )}

            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button
                type="button"
                className="btn btn-sm btn-ghost"
                onClick={() => setPolicyModalOpen(false)}
              >
                关闭
              </button>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={policySaving}
                onClick={() => void handleSaveMemoryPolicy()}
              >
                {policySaving ? '保存中…' : '保存并立即生效'}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
});
