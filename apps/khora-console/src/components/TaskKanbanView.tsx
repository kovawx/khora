import { useEffect, useMemo, useState } from 'react';
import { copyTextToClipboard } from '../clipboard';
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  ClipboardList,
  Clock,
  Copy,
  Download,
  FileCode2,
  GitBranch,
  LayoutGrid,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  ShieldCheck,
  Sparkles,
  Users,
  X,
} from 'lucide-react';
import type {
  ConsoleMode,
  CreateGoalBody,
  CreateSubtaskBody,
  GoalRecord,
  GoalWithSubtasks,
  NodeMeta,
  PhaseCode,
  Space,
  SubtaskRecord,
} from '../types';
import type { AvatarBindingsMap } from '../avatarPresets';
import { resolveAvatarSelection } from '../avatarPresets';
import { AvatarPortrait, getChibiPoseForNodeState } from './AvatarPicker';
import type { WorldArtifactItem } from '../worldSkins';
import {
  GOAL_STATUS_DICT,
  PHASE_CODE_DICT,
  SUBTASK_STATUS_DICT,
  getNodeDisplayProfile,
  lookupEntry,
} from '../dictionary';

export interface SubtaskProgressCheckpoint {
  subtask_id: string;
  goal_id?: string;
  actor_id?: string;
  progress_pct: number;
  stage_note?: string;
  updated_at?: number;
  history?: Array<{
    actor_id: string;
    progress_pct: number;
    stage_note: string;
    ts: number;
  }>;
}

export interface PatchSubtaskBody {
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
}

interface TaskKanbanViewProps {
  mode: ConsoleMode;
  goals: GoalWithSubtasks[];
  nodes: NodeMeta[];
  spaces: Space[];
  avatarBindings: AvatarBindingsMap;
  activePhaseByNode: Record<string, PhaseCode | undefined>;
  activeTurnByNode?: Record<string, string | undefined>;
  worldArtifacts: WorldArtifactItem[];
  subtaskProgressMap: Record<string, SubtaskProgressCheckpoint>;
  onRefreshGoals: () => Promise<void>;
  onAdvanceGoal: (goalId: string) => Promise<void>;
  onLaunchUnattendedMission: (input: {
    goal: CreateGoalBody;
    initialSubtask?: CreateSubtaskBody;
    autoPlan?: boolean;
  }) => Promise<void>;
  onAddSubtask: (goalId: string, body: CreateSubtaskBody) => Promise<void>;
  onPatchSubtask: (subtaskId: string, patch: PatchSubtaskBody) => Promise<void>;
  onPlanGoal?: (goalId: string) => Promise<void>;
  onOpenArtifactDrawer?: () => void;
  focusRequest?: {
    subtaskId?: string | null;
    openQuickGoal?: boolean;
    seq: number;
  } | null;
}

interface FlatKanbanItem {
  goal: GoalRecord;
  subtask: SubtaskRecord;
  progress?: SubtaskProgressCheckpoint;
  matchedArtifacts: WorldArtifactItem[];
}

interface SubtaskLiveStatus {
  kind:
    | 'executing'
    | 'reviewing'
    | 'queued_busy'
    | 'waiting_approval'
    | 'waiting_deps'
    | 'waiting_external'
    | 'waiting_node_idle'
    | 'node_offline'
    | 'ready'
    | 'done'
    | 'failed';
  actorNodeId?: string | null;
  actorName?: string;
  headline: string;
  subline?: string;
  isLiveActive: boolean;
  tone: 'cyan' | 'amber' | 'emerald' | 'rose' | 'violet' | 'neutral';
}

function shortTaskTitle(text: string, maxLen = 24): string {
  const oneLine = text.replace(/\s+/g, ' ').replace(/^[#*\-\s`【\[]+/, '').trim();
  if (oneLine.length <= maxLen) return oneLine;
  return `${oneLine.slice(0, maxLen)}…`;
}

type KanbanColumnId = 'queued' | 'running' | 'review' | 'done' | 'failed';

const STATUS_COLUMNS: Array<{
  id: KanbanColumnId;
  title: string;
  subtitle: string;
  accent: string;
  statuses: number[];
}> = [
  {
    id: 'queued',
    title: '待认领 / 排队',
    subtitle: 'Pending · Ready（拖入可重排）',
    accent: '#64748b',
    statuses: [0, 1],
  },
  {
    id: 'running',
    title: 'AI 执行 / 等待中',
    subtitle: 'Running · Waiting（含挂起等构建/CI）',
    accent: '#0284c7',
    statuses: [2, 6],
  },
  {
    id: 'review',
    title: '独立验收 / 待拍板',
    subtitle: 'InReview · NeedsDecision（评审达上限暂停，非失败）',
    accent: '#d97706',
    statuses: [3, 7],
  },
  {
    id: 'done',
    title: '已交付完成',
    subtitle: 'Done · 验收通过',
    accent: '#10b981',
    statuses: [4],
  },
  {
    id: 'failed',
    title: '失败 / 需介入',
    subtitle: 'Failed · 可重试或拖拽改派',
    accent: '#e11d48',
    statuses: [5],
  },
];

function formatElapsed(tsSec: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - tsSec);
  if (diff < 60) return `${diff}s 前`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m 前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h 前`;
  return `${Math.floor(diff / 86400)}d 前`;
}

function effectiveProgressPct(item: FlatKanbanItem): number {
  if (item.subtask.status === 4) return 100;
  if (typeof item.progress?.progress_pct === 'number') {
    return Math.min(100, Math.max(0, item.progress.progress_pct));
  }
  if (item.subtask.status === 7) return 90;
  if (item.subtask.status === 3) return 88;
  if (item.subtask.status === 6) return 60;
  if (item.subtask.status === 2) return 45;
  if (item.subtask.status === 1) return 10;
  return 0;
}

function classifyArtifactBadge(art: WorldArtifactItem): { label: string; tone: string } {
  const idLower = `${art.artifact_id} ${art.title}`.toLowerCase();
  if (
    idLower.includes('patch') ||
    idLower.includes('diff') ||
    art.content.includes('diff --git ')
  ) {
    return { label: '补丁 DIFF', tone: 'tone-cyan' };
  }
  if (
    idLower.includes('accept') ||
    idLower.includes('verif') ||
    art.title.includes('验收') ||
    art.title.includes('复核')
  ) {
    return { label: '验收单', tone: 'tone-emerald' };
  }
  if (idLower.includes('frame') || idLower.includes('harness') || art.content.trim().startsWith('{')) {
    return { label: '证据 / 数据', tone: 'tone-violet' };
  }
  if (idLower.includes('result') || idLower.includes('report') || art.title.includes('报告')) {
    return { label: '执行报告', tone: 'tone-amber' };
  }
  return { label: '共享资料', tone: 'tone-neutral' };
}

function downloadArtifactFile(art: WorldArtifactItem) {
  const trimmed = art.content.trim();
  const ext = art.content.includes('diff --git ')
    ? 'diff'
    : (trimmed.startsWith('{') || trimmed.startsWith('['))
      ? 'json'
      : 'md';
  const safeName = art.artifact_id.replace(/[^a-zA-Z0-9._-]/g, '_');
  const blob = new Blob([art.content], { type: 'text/plain;charset=utf-8' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = `${safeName}_v${art.version}.${ext}`;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}

function buildGoalMarkdownBrief(bundle: GoalWithSubtasks, arts: WorldArtifactItem[]): string {
  const { goal, subtasks } = bundle;
  const doneCount = subtasks.filter((s) => s.status === 4).length;
  const lines: string[] = [
    `# 目标交付单：${goal.objective}`,
    '',
    `- **Goal ID**: \`${goal.goal_id}\``,
    `- **协作空间**: \`${goal.space_id}\``,
    `- **进度**: ${doneCount} / ${subtasks.length} 子任务验收通过`,
  ];
  if (goal.acceptance_criteria) {
    lines.push(`- **验收标准**: ${goal.acceptance_criteria}`);
  }
  lines.push('', '## 子任务执行与验收明细', '');
  for (const st of subtasks) {
    const stEntry = lookupEntry(SUBTASK_STATUS_DICT, st.status, '子任务');
    lines.push(
      `### ${st.subtask_id}（${stEntry.label} · 执行：${st.owner_node_id || '待分配'}${st.verifier_node_id ? ` → 验收：${st.verifier_node_id}` : ''}）`,
    );
    if (st.result_summary) {
      lines.push(`- **交付结论**：${st.result_summary}`);
    }
    if (st.last_feedback) {
      lines.push(`- **独立验收意见**：${st.last_feedback}`);
    }
    lines.push('');
  }
  if (arts.length > 0) {
    lines.push('## 关联资料库产出', '');
    for (const a of arts) {
      lines.push(
        `- \`${a.artifact_id}\` v${a.version} — ${a.title}（维护人：${a.last_updated_by ?? a.author_node_id}，${((a.size_bytes ?? a.content.length) / 1024).toFixed(1)} KB）`,
      );
    }
  }
  return lines.join('\n');
}

function renderRichDeliverableContent(content: string) {
  const lines = content.split('\n');
  return (
    <div
      className="mono"
      style={{
        fontSize: 11.5,
        lineHeight: 1.55,
        whiteSpace: 'pre-wrap',
        wordBreak: 'break-word',
        display: 'flex',
        flexDirection: 'column',
        gap: 1,
      }}
    >
      {lines.map((line, i) => {
        const isAdd = line.startsWith('+') && !line.startsWith('+++');
        const isDel = line.startsWith('-') && !line.startsWith('---') && !line.startsWith('- ');
        const isHunk = line.startsWith('@@') || line.startsWith('diff --git');
        const isHeading = line.startsWith('#');
        let bg = 'transparent';
        let color = 'var(--text-primary)';
        let fontWeight: number | undefined;
        if (isAdd) {
          bg = 'rgba(16, 185, 129, 0.14)';
          color = 'var(--accent-emerald)';
        } else if (isDel) {
          bg = 'rgba(244, 63, 94, 0.14)';
          color = 'var(--accent-rose)';
        } else if (isHunk) {
          bg = 'rgba(14, 165, 233, 0.12)';
          color = 'var(--accent-cyan)';
          fontWeight = 700;
        } else if (isHeading) {
          color = 'var(--text-primary)';
          fontWeight = 800;
        }
        return (
          <div
            key={i}
            style={{
              background: bg,
              color,
              fontWeight,
              padding: bg !== 'transparent' ? '1px 6px' : isHeading ? '4px 0 1px' : '0 2px',
              borderRadius: bg !== 'transparent' ? 4 : 0,
            }}
          >
            {line || ' '}
          </div>
        );
      })}
    </div>
  );
}

export function TaskKanbanView({
  mode,
  goals,
  nodes,
  spaces,
  avatarBindings,
  activePhaseByNode,
  activeTurnByNode = {},
  worldArtifacts,
  subtaskProgressMap,
  onRefreshGoals,
  onAdvanceGoal,
  onLaunchUnattendedMission,
  onAddSubtask,
  onPatchSubtask,
  onPlanGoal,
  focusRequest,
}: TaskKanbanViewProps) {
  const activeNodes = useMemo(
    () => nodes.filter((n) => n.lifecycle_state !== 6),
    [nodes],
  );
  const nodeById = useMemo(() => {
    const map: Record<string, NodeMeta> = {};
    for (const n of nodes) map[n.node_id] = n;
    return map;
  }, [nodes]);

  const getNodeLabel = (nodeId: string | undefined | null): string => {
    if (!nodeId) return '待分配';
    const custom = avatarBindings[nodeId]?.display_name?.trim();
    if (custom) return custom;
    const meta = nodeById[nodeId];
    return getNodeDisplayProfile(nodeId, meta?.core_payload.essence).shortName || nodeId;
  };

  const [boardLayout, setBoardLayout] = useState<'delivery' | 'status' | 'agent' | 'artifacts'>('delivery');
  const [selectedGoalId, setSelectedGoalId] = useState<string | null>(null);
  const [deliveryArtId, setDeliveryArtId] = useState<string | null>(null);
  const [copiedGoalId, setCopiedGoalId] = useState<string | null>(null);
  const [selectedArtifactId, setSelectedArtifactId] = useState<string | null>(null);
  const [copiedArtId, setCopiedArtId] = useState<string | null>(null);
  const [goalFilter, setGoalFilter] = useState<string>('all');
  const [agentFilter, setAgentFilter] = useState<string>('all');
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [refreshing, setRefreshing] = useState(false);

  // Quick Mission / Subtask creators
  const [showQuickGoal, setShowQuickGoal] = useState(false);
  const [quickObjective, setQuickObjective] = useState('');
  const [quickCriteria, setQuickCriteria] = useState('');
  const [quickSpaceId, setQuickSpaceId] = useState(spaces[0]?.space_id ?? 'sp_global');
  const [quickBusy, setQuickBusy] = useState(false);

  const [showQuickSubtask, setShowQuickSubtask] = useState(false);
  const [newStGoalId, setNewStGoalId] = useState(goals[0]?.goal.goal_id ?? '');
  const [newStOwner, setNewStOwner] = useState('');
  const [newStVerifier, setNewStVerifier] = useState('');
  const [newStContent, setNewStContent] = useState('');

  // Selected card for slide-over detail inspector
  const [selectedSubtaskId, setSelectedSubtaskId] = useState<string | null>(null);
  const [expandedArtId, setExpandedArtId] = useState<string | null>(null);
  const [draggingSubtaskId, setDraggingSubtaskId] = useState<string | null>(null);
  const [dragOverTarget, setDragOverTarget] = useState<string | null>(null);
  const [patchingId, setPatchingId] = useState<string | null>(null);

  // Manual progress checkpoint editor inside slide-over
  const [editProgressPct, setEditProgressPct] = useState<number>(50);
  const [editStageNote, setEditStageNote] = useState<string>('');

  // Respond to deep-link focus requests from the 2D Mission Exhibition Board
  useEffect(() => {
    if (!focusRequest) return;
    if (focusRequest.openQuickGoal) {
      setShowQuickGoal(true);
      setShowQuickSubtask(false);
    }
    if (focusRequest.subtaskId) {
      setGoalFilter('all');
      setSearchQuery('');
      setSelectedSubtaskId(focusRequest.subtaskId);
      const prog = subtaskProgressMap[focusRequest.subtaskId];
      if (prog) {
        setEditProgressPct(prog.progress_pct);
        setEditStageNote(prog.stage_note ?? '');
      }
    }
  }, [focusRequest, subtaskProgressMap]);

  const sortedGoals = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return [...goals]
      .filter((bundle) => {
        if (goalFilter !== 'all' && bundle.goal.goal_id !== goalFilter) return false;
        if (!q) return true;
        const hay = [
          bundle.goal.goal_id,
          bundle.goal.objective,
          bundle.goal.acceptance_criteria ?? '',
          ...bundle.subtasks.map(
            (s) =>
              `${s.subtask_id} ${s.content} ${s.owner_node_id ?? ''} ${s.verifier_node_id ?? ''} ${s.result_summary ?? ''} ${s.last_feedback ?? ''}`,
          ),
        ]
          .join(' ')
          .toLowerCase();
        return hay.includes(q);
      })
      .sort((a, b) => (b.goal.updated_at || b.goal.created_at) - (a.goal.updated_at || a.goal.created_at));
  }, [goals, goalFilter, searchQuery]);

  const activeDeliveryBundle = useMemo<GoalWithSubtasks | null>(() => {
    if (sortedGoals.length === 0) return null;
    if (selectedGoalId) {
      const hit = sortedGoals.find((g) => g.goal.goal_id === selectedGoalId);
      if (hit) return hit;
    }
    return sortedGoals[0];
  }, [sortedGoals, selectedGoalId]);

  const artifactsForGoal = useMemo(() => {
    const map: Record<string, WorldArtifactItem[]> = {};
    for (const bundle of goals) {
      const gid = bundle.goal.goal_id;
      const stIds = bundle.subtasks.map((s) => s.subtask_id);
      const refBlob = bundle.subtasks
        .map((s) => `${s.content}\n${s.result_summary ?? ''}\n${s.last_feedback ?? ''}`)
        .join('\n');
      const numericStamp = gid.replace(/^goal_/, '').split('_')[0];
      map[gid] = worldArtifacts.filter((a) => {
        if (a.goal_id && a.goal_id === gid) return true;
        if (refBlob.includes(a.artifact_id)) return true;
        if (numericStamp && numericStamp.length >= 6 && a.artifact_id.includes(numericStamp)) return true;
        if (a.content && (a.content.includes(gid) || stIds.some((id) => id.length >= 4 && a.content.includes(id)))) {
          return true;
        }
        return false;
      });
    }
    return map;
  }, [goals, worldArtifacts]);

  const flatItems = useMemo<FlatKanbanItem[]>(() => {
    const out: FlatKanbanItem[] = [];
    const q = searchQuery.trim().toLowerCase();
    for (const bundle of goals) {
      if (goalFilter !== 'all' && bundle.goal.goal_id !== goalFilter) continue;
      for (const st of bundle.subtasks) {
        if (
          agentFilter !== 'all' &&
          st.owner_node_id !== agentFilter &&
          st.verifier_node_id !== agentFilter
        ) {
          continue;
        }
        if (q) {
          const ownerLabel = st.owner_node_id ? getNodeLabel(st.owner_node_id) : '';
          const verifierLabel = st.verifier_node_id ? getNodeLabel(st.verifier_node_id) : '';
          const hay =
            `${st.subtask_id} ${st.content} ${st.owner_node_id ?? ''} ${ownerLabel} ${st.verifier_node_id ?? ''} ${verifierLabel} ${bundle.goal.objective} ${st.result_summary ?? ''}`.toLowerCase();
          if (!hay.includes(q)) continue;
        }
        const matchedArtifacts = worldArtifacts.filter((a) => {
          if (a.goal_id && a.goal_id === bundle.goal.goal_id) return true;
          if (st.result_summary && st.result_summary.includes(a.artifact_id)) return true;
          if (st.content.includes(a.artifact_id)) return true;
          if (a.content && (a.content.includes(st.subtask_id) || a.content.includes(bundle.goal.goal_id))) return true;
          return false;
        });
        out.push({
          goal: bundle.goal,
          subtask: st,
          progress: subtaskProgressMap[st.subtask_id],
          matchedArtifacts,
        });
      }
    }
    return out;
  }, [goals, goalFilter, agentFilter, searchQuery, worldArtifacts, subtaskProgressMap, avatarBindings, nodeById]);

  // Global live execution truth across all subtasks (independent of current search/filter)
  const { liveStatusBySubtask, nodeWorkloadMap, teamSummary } = useMemo(() => {
    const allSubtasks: SubtaskRecord[] = [];
    const byId: Record<string, SubtaskRecord> = {};
    for (const bundle of goals) {
      for (const st of bundle.subtasks) {
        allSubtasks.push(st);
        byId[st.subtask_id] = st;
      }
    }

    // Group active subtasks (Running=2, InReview=3) by the node currently holding the ball
    const activeBallByNode: Record<string, SubtaskRecord[]> = {};
    for (const st of allSubtasks) {
      if (st.status !== 2 && st.status !== 3) continue;
      const actor = st.status === 2 ? st.owner_node_id : st.verifier_node_id;
      if (!actor) continue;
      if (!activeBallByNode[actor]) activeBallByNode[actor] = [];
      activeBallByNode[actor].push(st);
    }

    // Determine which SINGLE subtask is actually occupying each busy node right now
    const occupyingSubtaskByNode: Record<string, SubtaskRecord | undefined> = {};
    for (const [nodeId, list] of Object.entries(activeBallByNode)) {
      const node = nodeById[nodeId];
      if (!node || node.lifecycle_state !== 3) continue;
      const liveTurnId = activeTurnByNode[nodeId];
      // 1) Exact match against live WS turn_id
      let winner = liveTurnId ? list.find((s) => s.active_turn_id === liveTurnId) : undefined;
      // 2) Subtask with non-empty active_turn_id (prefer Running over InReview, newest updated_at)
      if (!winner) {
        const withTurn = list.filter((s) => Boolean(s.active_turn_id));
        if (withTurn.length > 0) {
          withTurn.sort((a, b) => (a.status - b.status) || (b.updated_at - a.updated_at));
          winner = withTurn[0];
        }
      }
      // 3) If only one active task belongs to this busy node, attribute current busy turn to it
      if (!winner && list.length === 1) {
        winner = list[0];
      }
      if (winner) occupyingSubtaskByNode[nodeId] = winner;
    }

    const statusMap: Record<string, SubtaskLiveStatus> = {};
    for (const st of allSubtasks) {
      if (st.status === 4) {
        statusMap[st.subtask_id] = {
          kind: 'done',
          actorNodeId: st.verifier_node_id ?? st.owner_node_id,
          actorName: getNodeLabel(st.verifier_node_id ?? st.owner_node_id),
          headline: '已验收交付',
          isLiveActive: false,
          tone: 'emerald',
        };
        continue;
      }
      if (st.status === 5) {
        statusMap[st.subtask_id] = {
          kind: 'failed',
          actorNodeId: st.owner_node_id,
          actorName: getNodeLabel(st.owner_node_id),
          headline: '执行失败 · 需人工介入或重试',
          isLiveActive: false,
          tone: 'rose',
        };
        continue;
      }
      if (st.status === 0 || st.status === 1) {
        const unmetDeps = st.depends_on.filter((dep) => byId[dep] && byId[dep].status !== 4);
        const ownerId = st.owner_node_id;
        const ownerNode = ownerId ? nodeById[ownerId] : undefined;
        const ownerName = getNodeLabel(ownerId);
        if (unmetDeps.length > 0) {
          statusMap[st.subtask_id] = {
            kind: 'waiting_deps',
            actorNodeId: ownerId,
            actorName: ownerName,
            headline: `等待前置任务完成（${unmetDeps.length} 项未完）`,
            subline: `前置: ${unmetDeps.slice(0, 2).join(', ')}`,
            isLiveActive: false,
            tone: 'neutral',
          };
        } else if (ownerNode?.lifecycle_state === 1) {
          statusMap[st.subtask_id] = {
            kind: 'node_offline',
            actorNodeId: ownerId,
            actorName: ownerName,
            headline: `${ownerName} 已离线（等待重连或改派）`,
            isLiveActive: false,
            tone: 'rose',
          };
        } else if (ownerNode?.lifecycle_state === 3) {
          const blocker = ownerId ? occupyingSubtaskByNode[ownerId] : undefined;
          statusMap[st.subtask_id] = {
            kind: 'queued_busy',
            actorNodeId: ownerId,
            actorName: ownerName,
            headline: blocker
              ? `排队等待 ${ownerName}（正忙于「${shortTaskTitle(blocker.content, 16)}」）`
              : `排队等待 ${ownerName} 空闲`,
            isLiveActive: false,
            tone: 'amber',
          };
        } else {
          statusMap[st.subtask_id] = {
            kind: 'ready',
            actorNodeId: ownerId,
            actorName: ownerName,
            headline: ownerId ? `待 ${ownerName} 认领执行` : '就绪 · 等待空闲 AI 认领',
            isLiveActive: false,
            tone: 'neutral',
          };
        }
        continue;
      }

      if (st.status === 6) {
        const ownerId = st.owner_node_id;
        const ownerName = getNodeLabel(ownerId);
        const remainSec =
          typeof st.wait_until_ts === 'number'
            ? Math.max(0, st.wait_until_ts - Math.floor(Date.now() / 1000))
            : null;
        const remainLabel =
          remainSec === null
            ? '待外部/手动唤醒'
            : remainSec < 60
              ? `${remainSec}s 后自动复查`
              : `${Math.ceil(remainSec / 60)}m 后自动复查`;
        statusMap[st.subtask_id] = {
          kind: 'waiting_external',
          actorNodeId: ownerId,
          actorName: ownerName,
          headline: `已挂起让出调度 · ${remainLabel}`,
          subline: st.wait_reason || '等待外部构建 / CI 完成',
          isLiveActive: false,
          tone: 'violet',
        };
        continue;
      }

      // Running (2) or InReview (3)
      const isReview = st.status === 3;
      const actorId = isReview ? st.verifier_node_id : st.owner_node_id;
      const actorNode = actorId ? nodeById[actorId] : undefined;
      const actorName = getNodeLabel(actorId);
      const roleAction = isReview ? '验收' : '执行';

      if (!actorId) {
        statusMap[st.subtask_id] = {
          kind: 'waiting_node_idle',
          actorNodeId: null,
          actorName: '待指派',
          headline: isReview ? '等待引擎分配独立验收人' : '等待引擎分配执行人',
          isLiveActive: false,
          tone: 'amber',
        };
        continue;
      }
      if (!actorNode || actorNode.lifecycle_state === 1) {
        statusMap[st.subtask_id] = {
          kind: 'node_offline',
          actorNodeId: actorId,
          actorName,
          headline: `${actorName} 已离线 · ${roleAction}暂停`,
          isLiveActive: false,
          tone: 'rose',
        };
        continue;
      }
      if (actorNode.lifecycle_state === 4) {
        statusMap[st.subtask_id] = {
          kind: 'waiting_approval',
          actorNodeId: actorId,
          actorName,
          headline: `${actorName} 等待人工审批`,
          isLiveActive: false,
          tone: 'rose',
        };
        continue;
      }
      if (actorNode.lifecycle_state === 3) {
        const occupier = occupyingSubtaskByNode[actorId];
        const phaseCode = activePhaseByNode[actorId];
        const phaseLabel =
          phaseCode !== undefined
            ? lookupEntry(PHASE_CODE_DICT, phaseCode, '处理中').label
            : '处理中';
        if (occupier && occupier.subtask_id === st.subtask_id) {
          statusMap[st.subtask_id] = {
            kind: isReview ? 'reviewing' : 'executing',
            actorNodeId: actorId,
            actorName,
            headline: `${actorName} 正在${roleAction} · ${phaseLabel}`,
            subline: st.active_turn_id || activeTurnByNode[actorId] || undefined,
            isLiveActive: true,
            tone: isReview ? 'violet' : 'cyan',
          };
        } else {
          statusMap[st.subtask_id] = {
            kind: 'queued_busy',
            actorNodeId: actorId,
            actorName,
            headline: occupier
              ? `排队等待 ${actorName}（正忙于「${shortTaskTitle(occupier.content, 16)}」）`
              : `排队等待 ${actorName} 完成当前回合`,
            subline: isReview ? '已交稿，待排到后立即验收' : '已排入该节点队列',
            isLiveActive: false,
            tone: 'amber',
          };
        }
        continue;
      }

      // Node is Idle (2) or Sleeping (5) while subtask is Running/InReview
      statusMap[st.subtask_id] = {
        kind: 'waiting_node_idle',
        actorNodeId: actorId,
        actorName,
        headline:
          actorNode.lifecycle_state === 5
            ? `等待唤醒 ${actorName} 进行${roleAction}（当前休眠）`
            : `等待 ${actorName} 接手${roleAction}（当前空闲）`,
        isLiveActive: false,
        tone: 'amber',
      };
    }

    const workload: Record<
      string,
      {
        occupying?: SubtaskRecord;
        queuedCount: number;
        reviewQueueCount: number;
        phaseLabel?: string;
      }
    > = {};
    let busyCount = 0;
    let sleepingCount = 0;
    let idleCount = 0;
    let offlineCount = 0;
    for (const n of activeNodes) {
      if (n.lifecycle_state === 3) busyCount++;
      else if (n.lifecycle_state === 5) sleepingCount++;
      else if (n.lifecycle_state === 1) offlineCount++;
      else idleCount++;

      const occ = occupyingSubtaskByNode[n.node_id];
      const ballList = activeBallByNode[n.node_id] ?? [];
      const queuedOnNode = ballList.filter((s) => s.subtask_id !== occ?.subtask_id);
      const readyOwned = allSubtasks.filter(
        (s) => (s.status === 0 || s.status === 1) && s.owner_node_id === n.node_id,
      );
      const phaseCode = activePhaseByNode[n.node_id];
      workload[n.node_id] = {
        occupying: occ,
        queuedCount: queuedOnNode.length + readyOwned.length,
        reviewQueueCount: queuedOnNode.filter((s) => s.status === 3).length,
        phaseLabel:
          phaseCode !== undefined
            ? lookupEntry(PHASE_CODE_DICT, phaseCode, '处理中').label
            : undefined,
      };
    }

    return {
      liveStatusBySubtask: statusMap,
      nodeWorkloadMap: workload,
      teamSummary: { busyCount, sleepingCount, idleCount, offlineCount },
    };
  }, [goals, activeNodes, nodeById, activePhaseByNode, activeTurnByNode, avatarBindings]);

  const selectedItem = useMemo(
    () => flatItems.find((i) => i.subtask.subtask_id === selectedSubtaskId) ?? null,
    [flatItems, selectedSubtaskId],
  );

  const emptyActiveGoals = useMemo(
    () => goals.filter((b) => b.goal.status === 0 && b.subtasks.length === 0),
    [goals],
  );

  const counts = useMemo(() => {
    let queued = 0;
    let running = 0;
    let review = 0;
    let done = 0;
    let failed = 0;
    for (const item of flatItems) {
      if (item.subtask.status === 0 || item.subtask.status === 1) queued++;
      else if (item.subtask.status === 2) running++;
      else if (item.subtask.status === 3) review++;
      else if (item.subtask.status === 4) done++;
      else if (item.subtask.status === 5) failed++;
    }
    return { total: flatItems.length, queued, running, review, done, failed };
  }, [flatItems]);

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await onRefreshGoals();
    } finally {
      setRefreshing(false);
    }
  };

  const handleDropOnStatusColumn = async (colId: KanbanColumnId) => {
    const stId = draggingSubtaskId;
    setDraggingSubtaskId(null);
    setDragOverTarget(null);
    if (!stId) return;
    const item = flatItems.find((i) => i.subtask.subtask_id === stId);
    if (!item) return;

    if (colId === 'queued' || colId === 'running') {
      setPatchingId(stId);
      try {
        await onPatchSubtask(stId, { reset_to_ready: true });
      } finally {
        setPatchingId(null);
      }
    }
  };

  const handleDropOnAgentLane = async (targetNodeId: string) => {
    const stId = draggingSubtaskId;
    setDraggingSubtaskId(null);
    setDragOverTarget(null);
    if (!stId) return;
    const item = flatItems.find((i) => i.subtask.subtask_id === stId);
    if (!item) return;
    const desiredOwner = targetNodeId === '__unassigned__' ? '' : targetNodeId;
    const currentOwner = item.subtask.owner_node_id ?? '';
    if (desiredOwner === currentOwner && item.subtask.status === 2) return;

    setPatchingId(stId);
    try {
      await onPatchSubtask(stId, {
        owner_node_id: desiredOwner,
        reset_to_ready: item.subtask.status !== 4,
      });
    } finally {
      setPatchingId(null);
    }
  };

  const renderNodeChip = (
    nodeId: string | undefined | null,
    roleLabel: 'owner' | 'verifier',
    opts?: { isBallHolder?: boolean; isCompletedRole?: boolean },
  ) => {
    if (!nodeId) {
      return (
        <span
          className="badge tone-neutral mono"
          style={{ fontSize: 10.5, display: 'inline-flex', alignItems: 'center', gap: 4 }}
        >
          {roleLabel === 'owner' ? '⚡ 待自组织认领' : '🛡️ 晚绑定同行'}
        </span>
      );
    }
    const meta = nodeById[nodeId];
    const displayName = getNodeLabel(nodeId);
    const av = resolveAvatarSelection(null, avatarBindings, nodeId);
    const st = meta?.lifecycle_state ?? 2;
    const pose = getChibiPoseForNodeState(st, activePhaseByNode[nodeId]);
    const stateDotColor =
      st === 3 ? '#0284c7' : st === 4 ? '#e11d48' : st === 5 ? '#94a3b8' : st === 1 ? '#64748b' : '#10b981';
    const stateText =
      st === 3 ? '干活中' : st === 4 ? '待审批' : st === 5 ? '休眠' : st === 1 ? '离线' : '空闲';
    const roleTag = roleLabel === 'verifier' ? '验收' : '执行';
    const isHolder = opts?.isBallHolder === true;
    const isCompleted = opts?.isCompletedRole === true;
    return (
      <span
        className={`badge ${isCompleted ? 'tone-neutral' : roleLabel === 'verifier' ? 'tone-amber' : 'tone-cyan'}`}
        title={`${roleTag}: ${displayName} (${nodeId}) · 当前状态: ${stateText}`}
        style={{
          fontSize: 10.5,
          display: 'inline-flex',
          alignItems: 'center',
          gap: 4,
          padding: '2px 7px 2px 3px',
          opacity: isCompleted ? 0.65 : 1,
          outline: isHolder ? `1.5px solid ${roleLabel === 'verifier' ? '#d97706' : '#0284c7'}` : undefined,
          fontWeight: isHolder ? 700 : 500,
        }}
      >
        <span
          style={{
            position: 'relative',
            width: 18,
            height: 18,
            borderRadius: '50%',
            overflow: 'hidden',
            display: 'inline-flex',
            alignItems: 'center',
            justifyContent: 'center',
            background: 'rgba(15, 23, 42, 0.2)',
            flexShrink: 0,
          }}
        >
          <AvatarPortrait presetId={av.presetId} customUrl={av.customUrl} alt={displayName} size={18} pose={pose} />
        </span>
        <span style={{ fontSize: 9.5, opacity: 0.78 }}>{roleTag}</span>
        {roleLabel === 'verifier' && <ShieldCheck size={10} />}
        <span>{displayName}</span>
        {isCompleted ? (
          <span style={{ fontSize: 9.5, color: '#10b981', fontWeight: 700 }}>✓</span>
        ) : (
          <span
            style={{
              width: 6,
              height: 6,
              borderRadius: '50%',
              background: stateDotColor,
              flexShrink: 0,
            }}
          />
        )}
      </span>
    );
  };

  const renderLiveStatusBanner = (live: SubtaskLiveStatus | undefined, compact = false) => {
    if (!live || live.kind === 'done') return null;
    const palette: Record<
      SubtaskLiveStatus['tone'],
      { bg: string; border: string; color: string; dot: string }
    > = {
      cyan: {
        bg: 'rgba(2, 132, 199, 0.11)',
        border: 'rgba(2, 132, 199, 0.35)',
        color: '#0369a1',
        dot: '#0284c7',
      },
      violet: {
        bg: 'rgba(124, 58, 237, 0.11)',
        border: 'rgba(124, 58, 237, 0.35)',
        color: '#6d28d9',
        dot: '#7c3aed',
      },
      amber: {
        bg: 'rgba(217, 119, 6, 0.1)',
        border: 'rgba(217, 119, 6, 0.32)',
        color: '#b45309',
        dot: '#d97706',
      },
      rose: {
        bg: 'rgba(225, 29, 72, 0.1)',
        border: 'rgba(225, 29, 72, 0.32)',
        color: '#be123c',
        dot: '#e11d48',
      },
      emerald: {
        bg: 'rgba(16, 185, 129, 0.1)',
        border: 'rgba(16, 185, 129, 0.32)',
        color: '#047857',
        dot: '#10b981',
      },
      neutral: {
        bg: 'var(--bg-surface-subtle)',
        border: 'var(--border-subtle)',
        color: 'var(--text-muted)',
        dot: '#94a3b8',
      },
    };
    const p = palette[live.tone];
    const prefix = live.isLiveActive
      ? null
      : live.kind === 'queued_busy'
        ? '⏳'
        : live.kind === 'waiting_deps'
          ? '🔗'
          : live.kind === 'node_offline'
            ? '⚫'
            : live.kind === 'waiting_approval'
              ? '🛡️'
              : live.kind === 'waiting_node_idle'
                ? '💤'
                : live.kind === 'failed'
                  ? '⚠️'
                  : '🕒';

    return (
      <div
        title={live.subline ? `${live.headline} · ${live.subline}` : live.headline}
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 6,
          padding: compact ? '3px 7px' : '5px 8px',
          borderRadius: 7,
          background: p.bg,
          border: `1px solid ${p.border}`,
          color: p.color,
          fontSize: compact ? 10.5 : 11,
          fontWeight: live.isLiveActive ? 700 : 600,
          lineHeight: 1.35,
        }}
      >
        <span
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 5,
            minWidth: 0,
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
        >
          {live.isLiveActive ? (
            <span
              className="status-dot pulse"
              style={{
                width: 7,
                height: 7,
                borderRadius: '50%',
                background: p.dot,
                flexShrink: 0,
              }}
            />
          ) : (
            <span style={{ flexShrink: 0 }}>{prefix}</span>
          )}
          <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
            {live.headline}
          </span>
        </span>
        {live.subline && !compact && (
          <span
            className="mono"
            style={{
              fontSize: 9.5,
              opacity: 0.78,
              flexShrink: 0,
              maxWidth: '40%',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {live.subline}
          </span>
        )}
      </div>
    );
  };

  const renderTaskCard = (item: FlatKanbanItem) => {
    const { goal, subtask, progress, matchedArtifacts } = item;
    const stMeta = lookupEntry(SUBTASK_STATUS_DICT, subtask.status, '子任务');
    const isRunning = subtask.status === 2;
    const isReview = subtask.status === 3;
    const isDone = subtask.status === 4;
    const isFailed = subtask.status === 5;
    const isSelected = selectedSubtaskId === subtask.subtask_id;
    const isPatching = patchingId === subtask.subtask_id;
    const liveStatus = liveStatusBySubtask[subtask.subtask_id];
    const isActivelyBurning = liveStatus?.isLiveActive === true;
    const pct = effectiveProgressPct(item);

    return (
      <div
        key={subtask.subtask_id}
        draggable
        onDragStart={(e) => {
          setDraggingSubtaskId(subtask.subtask_id);
          e.dataTransfer.effectAllowed = 'move';
          e.dataTransfer.setData('text/plain', subtask.subtask_id);
        }}
        onDragEnd={() => {
          setDraggingSubtaskId(null);
          setDragOverTarget(null);
        }}
        onClick={() => {
          setSelectedSubtaskId(subtask.subtask_id);
          setEditProgressPct(progress?.progress_pct ?? pct);
          setEditStageNote(progress?.stage_note ?? '');
        }}
        style={{
          padding: '11px 12px',
          borderRadius: 12,
          border: isSelected
            ? '1.5px solid var(--accent-cyan)'
            : isActivelyBurning
              ? '1.5px solid rgba(2, 132, 199, 0.55)'
              : liveStatus?.kind === 'queued_busy'
                ? '1px solid rgba(217, 119, 6, 0.42)'
                : isFailed
                  ? '1px solid rgba(225, 29, 72, 0.45)'
                  : '1px solid var(--border-subtle)',
          background: isSelected
            ? 'rgba(56, 189, 248, 0.1)'
            : 'var(--bg-surface)',
          boxShadow: isActivelyBurning
            ? '0 4px 16px rgba(2, 132, 199, 0.14)'
            : '0 1px 4px rgba(15, 23, 42, 0.06)',
          cursor: 'grab',
          display: 'flex',
          flexDirection: 'column',
          gap: 8,
          opacity: isPatching ? 0.6 : 1,
          transition: 'border-color 140ms ease, box-shadow 140ms ease, transform 140ms ease',
        }}
      >
        {/* Top Row: Goal Tag + Subtask ID + Elapsed */}
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            gap: 6,
            fontSize: 10.5,
          }}
        >
          <span
            className="mono"
            style={{
              color: 'var(--text-muted)',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              maxWidth: '68%',
            }}
            title={goal.objective}
          >
            🎯 {goal.objective}
          </span>
          <span className="mono" style={{ color: 'var(--text-muted)', flexShrink: 0 }}>
            <Clock size={10} style={{ verticalAlign: '-1px', marginRight: 2 }} />
            {formatElapsed(subtask.updated_at)}
          </span>
        </div>

        {/* Task Content */}
        <div
          style={{
            fontSize: 12.5,
            fontWeight: 600,
            lineHeight: 1.45,
            color: 'var(--text-primary)',
            display: '-webkit-box',
            WebkitLineClamp: 3,
            WebkitBoxOrient: 'vertical',
            overflow: 'hidden',
          }}
        >
          {subtask.content}
        </div>

        {/* Owner -> Verifier Row (highlights whoever currently holds the ball) */}
        <div style={{ display: 'flex', alignItems: 'center', gap: 5, flexWrap: 'wrap' }}>
          {renderNodeChip(subtask.owner_node_id, 'owner', {
            isBallHolder: isRunning,
            isCompletedRole: isReview || isDone,
          })}
          {subtask.verifier_node_id && (
            <>
              <ArrowRight size={11} color="var(--text-muted)" />
              {renderNodeChip(subtask.verifier_node_id, 'verifier', {
                isBallHolder: isReview,
                isCompletedRole: isDone,
              })}
            </>
          )}
        </div>

        {/* Unambiguous Live Execution / Queue / Waiting Banner */}
        {renderLiveStatusBanner(liveStatus)}

        {/* Progress Bar & Stage Note */}
        {(isRunning || isReview || isDone || progress) && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div
              style={{
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                fontSize: 10.5,
                color: 'var(--text-muted)',
              }}
              className="mono"
            >
              <span
                style={{
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                  maxWidth: '78%',
                }}
              >
                {progress?.stage_note
                  ? progress.stage_note
                  : isRunning
                    ? 'AI 正在推进执行...'
                    : isReview
                      ? '等待独立同行复核'
                      : isDone
                        ? '已通过交付验收'
                        : stMeta.label}
              </span>
              <span style={{ fontWeight: 700 }}>{pct}%</span>
            </div>
            <div
              style={{
                height: 5,
                borderRadius: 999,
                background: 'var(--bg-input)',
                overflow: 'hidden',
              }}
            >
              <div
                style={{
                  width: `${pct}%`,
                  height: '100%',
                  borderRadius: 999,
                  background: isDone
                    ? '#10b981'
                    : isFailed
                      ? '#e11d48'
                      : isReview
                        ? '#d97706'
                        : '#0284c7',
                  transition: 'width 260ms ease',
                }}
              />
            </div>
          </div>
        )}

        {/* Dependencies & Artifacts & Retries Footer */}
        {(subtask.depends_on.length > 0 ||
          matchedArtifacts.length > 0 ||
          subtask.retries > 0 ||
          isFailed) && (
          <div style={{ display: 'flex', gap: 5, flexWrap: 'wrap', alignItems: 'center' }}>
            {subtask.depends_on.map((dep) => (
              <span key={dep} className="badge tone-neutral mono" style={{ fontSize: 10 }}>
                <GitBranch size={9} style={{ marginRight: 2 }} />
                {dep}
              </span>
            ))}
            {matchedArtifacts.slice(0, 2).map((art) => (
              <span key={art.artifact_id} className="badge tone-emerald mono" style={{ fontSize: 10 }}>
                <FileCode2 size={9} style={{ marginRight: 2 }} />
                {art.artifact_id} v{art.version}
              </span>
            ))}
            {subtask.required_caps && subtask.required_caps.length > 0 && (
              <span
                className="badge mono"
                style={{ fontSize: 10 }}
                title="硬能力约束（仅具备这些能力的节点可接单或故障转移）"
              >
                🔒 {subtask.required_caps.join(', ')}
              </span>
            )}
            {subtask.resource_locks && subtask.resource_locks.length > 0 && (
              <span
                className="badge tone-amber mono"
                style={{ fontSize: 10 }}
                title="不透明资源互斥锁（持有相同锁标签的子任务不会并行执行）"
              >
                🔐 {subtask.resource_locks.join(', ')}
              </span>
            )}
            {typeof subtask.reasoning_effort === 'number' && subtask.reasoning_effort > 0 && (
              <span
                className="badge tone-cyan mono"
                style={{ fontSize: 10 }}
                title="子任务级推理强度覆盖"
              >
                ⚡ {(['Auto', 'Off', 'Low', 'Med', 'High', 'Max'][subtask.reasoning_effort] ?? `E${subtask.reasoning_effort}`)}
              </span>
            )}
            {subtask.retries > 0 && (
              <span className="badge tone-amber mono" style={{ fontSize: 10 }}>
                retry {subtask.retries}/{subtask.max_retries}
              </span>
            )}
            {subtask.status === 6 && mode === 'live' && (
              <button
                type="button"
                className="btn btn-xs btn-primary"
                style={{ marginLeft: 'auto' }}
                onClick={(e) => {
                  e.stopPropagation();
                  void onPatchSubtask(subtask.subtask_id, { reset_to_ready: true });
                }}
              >
                <RotateCcw size={10} />
                立即唤醒
              </button>
            )}
            {isFailed && (
              <button
                type="button"
                className="btn btn-xs btn-primary"
                style={{ marginLeft: 'auto' }}
                onClick={(e) => {
                  e.stopPropagation();
                  void onPatchSubtask(subtask.subtask_id, { reset_to_ready: true });
                }}
              >
                <RotateCcw size={10} />
                重试
              </button>
            )}
          </div>
        )}
      </div>
    );
  };

  return (
    <div
      style={{
        position: 'relative',
        width: '100%',
        height: '100%',
        display: 'flex',
        flexDirection: 'column',
        background: 'var(--bg-canvas)',
        overflow: 'hidden',
      }}
    >
      {/* Top Kanban Control Bar */}
      <div
        style={{
          padding: '12px 18px',
          borderBottom: '1px solid var(--border-subtle)',
          background: 'var(--bg-surface)',
          display: 'flex',
          flexDirection: 'column',
          gap: 10,
          flexShrink: 0,
        }}
      >
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            gap: 10,
            flexWrap: 'wrap',
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, fontWeight: 800, fontSize: 15 }}>
              <LayoutGrid size={17} color="var(--accent-cyan)" />
              <span>AI 协作任务看板</span>
              <span className="badge tone-neutral mono" style={{ fontSize: 11 }}>
                {counts.total} 项任务
              </span>
            </div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }} className="mono">
              <span className="badge tone-cyan" style={{ fontSize: 11 }}>
                执行中 {counts.running}
              </span>
              <span className="badge tone-amber" style={{ fontSize: 11 }}>
                验收中 {counts.review}
              </span>
              <span className="badge tone-emerald" style={{ fontSize: 11 }}>
                已完成 {counts.done}
              </span>
              {counts.failed > 0 && (
                <span className="badge tone-rose" style={{ fontSize: 11 }}>
                  需介入 {counts.failed}
                </span>
              )}
              <span
                className="badge tone-neutral"
                style={{ fontSize: 11 }}
                title="真实节点实时在岗统计（不同于任务卡片数）"
              >
                实际在忙 {teamSummary.busyCount} 人
                {teamSummary.sleepingCount > 0 ? ` · 休眠 ${teamSummary.sleepingCount}` : ''}
                {teamSummary.idleCount > 0 ? ` · 空闲 ${teamSummary.idleCount}` : ''}
                {teamSummary.offlineCount > 0 ? ` · 离线 ${teamSummary.offlineCount}` : ''}
              </span>
            </div>
          </div>

          {/* Layout & Action Controls */}
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
            <div className="pill-row">
              <button
                type="button"
                className={`filter-pill ${boardLayout === 'delivery' ? 'active' : ''}`}
                onClick={() => setBoardLayout('delivery')}
                title="一页看清每个目标的完成进度、子任务人话结论、独立验收意见与关联补丁/报告"
              >
                <ClipboardList size={11} style={{ marginRight: 4 }} />
                交付总览 ({goals.length})
              </button>
              <button
                type="button"
                className={`filter-pill ${boardLayout === 'status' ? 'active' : ''}`}
                onClick={() => setBoardLayout('status')}
              >
                <LayoutGrid size={11} style={{ marginRight: 4 }} />
                按状态分列
              </button>
              <button
                type="button"
                className={`filter-pill ${boardLayout === 'agent' ? 'active' : ''}`}
                onClick={() => setBoardLayout('agent')}
                title="拖拽卡片到任意 AI 泳道即可即时改派认领并唤醒执行"
              >
                <Users size={11} style={{ marginRight: 4 }} />
                按 AI 泳道
              </button>
              <button
                type="button"
                className={`filter-pill ${boardLayout === 'artifacts' ? 'active' : ''}`}
                onClick={() => {
                  setBoardLayout('artifacts');
                  if (!selectedArtifactId && worldArtifacts.length > 0) {
                    setSelectedArtifactId(worldArtifacts[0].artifact_id);
                  }
                }}
                title="集中浏览全部代码 Diff、测试结果与独立同行评审报告"
              >
                <FileCode2 size={11} style={{ marginRight: 4 }} />
                产出物与评审 ({worldArtifacts.length})
              </button>
            </div>

            <select
              className="select mono"
              style={{ width: 'auto', minWidth: 160, fontSize: 11.5 }}
              value={goalFilter}
              onChange={(e) => setGoalFilter(e.target.value)}
            >
              <option value="all">全部目标 ({goals.length})</option>
              {goals.map(({ goal, subtasks }) => {
                const gst = lookupEntry(GOAL_STATUS_DICT, goal.status, '目标');
                return (
                  <option key={goal.goal_id} value={goal.goal_id}>
                    [{gst.label}] {goal.objective.slice(0, 26)} ({subtasks.length})
                  </option>
                );
              })}
            </select>

            <div style={{ position: 'relative', display: 'inline-flex', alignItems: 'center' }}>
              <Search
                size={12}
                color="var(--text-muted)"
                style={{ position: 'absolute', left: 9, pointerEvents: 'none' }}
              />
              <input
                className="input"
                style={{ paddingLeft: 26, width: 170, fontSize: 12 }}
                placeholder="搜索任务 / AI / 产物..."
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
              />
            </div>

            <button
              type="button"
              className="btn btn-xs btn-primary"
              onClick={() => {
                setShowQuickGoal((v) => !v);
                setShowQuickSubtask(false);
              }}
            >
              <Sparkles size={11} />
              发布研发任务
            </button>
            {goals.length > 0 && (
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => {
                  setShowQuickSubtask((v) => !v);
                  setShowQuickGoal(false);
                  if (!newStGoalId && goals[0]) setNewStGoalId(goals[0].goal.goal_id);
                }}
              >
                <Plus size={11} />
                加子任务
              </button>
            )}
            <button
              type="button"
              className="btn btn-xs"
              disabled={refreshing}
              onClick={() => void handleRefresh()}
            >
              <RefreshCw size={11} />
              {refreshing ? '同步中' : '刷新'}
            </button>
          </div>
        </div>

        {/* Live Team Roster Strip: who is actually working vs waiting/sleeping */}
        {activeNodes.length > 0 && (
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              gap: 8,
              flexWrap: 'wrap',
              paddingTop: 6,
              borderTop: '1px dashed var(--border-subtle)',
            }}
          >
            <span style={{ fontSize: 11, fontWeight: 700, color: 'var(--text-muted)', flexShrink: 0 }}>
              全员实况：
            </span>
            {activeNodes.map((n) => {
              const name = getNodeLabel(n.node_id);
              const av = resolveAvatarSelection(null, avatarBindings, n.node_id);
              const wl = nodeWorkloadMap[n.node_id];
              const isBusy = n.lifecycle_state === 3;
              const isApproval = n.lifecycle_state === 4;
              const isSleep = n.lifecycle_state === 5;
              const isOffline = n.lifecycle_state === 1;
              const isFiltered = agentFilter === n.node_id;

              let detailText = '空闲待命';
              if (isBusy) {
                const taskHint = wl?.occupying
                  ? `${wl.occupying.status === 3 ? '验收' : '执行'}「${shortTaskTitle(wl.occupying.content, 14)}」`
                  : '处理对话/后台回合';
                detailText = `${wl?.phaseLabel ? `${wl.phaseLabel} · ` : ''}${taskHint}`;
              } else if (isApproval) {
                detailText = '等待人工审批';
              } else if (isOffline) {
                detailText = '已离线';
              } else if (isSleep) {
                detailText = wl && wl.queuedCount > 0 ? `休眠 · 待唤醒 (${wl.queuedCount})` : '休眠中 · 无待办';
              } else if (wl && wl.queuedCount > 0) {
                detailText = `空闲 · 待办 ${wl.queuedCount}`;
              }

              const borderColor = isFiltered
                ? 'var(--accent-cyan)'
                : isBusy
                  ? 'rgba(2, 132, 199, 0.45)'
                  : isApproval
                    ? 'rgba(225, 29, 72, 0.42)'
                    : 'var(--border-subtle)';
              const bgColor = isFiltered
                ? 'rgba(2, 132, 199, 0.14)'
                : isBusy
                  ? 'rgba(2, 132, 199, 0.08)'
                  : isApproval
                    ? 'rgba(225, 29, 72, 0.08)'
                    : 'var(--bg-surface-subtle)';

              return (
                <button
                  key={n.node_id}
                  type="button"
                  onClick={() => setAgentFilter((cur) => (cur === n.node_id ? 'all' : n.node_id))}
                  title={`点击按 ${name} (${n.node_id}) 筛选任务`}
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 6,
                    padding: '4px 10px 4px 5px',
                    borderRadius: 999,
                    border: `1px solid ${borderColor}`,
                    background: bgColor,
                    cursor: 'pointer',
                    fontSize: 11.5,
                    color: 'var(--text-primary)',
                    maxWidth: 420,
                  }}
                >
                  <span
                    style={{
                      width: 20,
                      height: 20,
                      borderRadius: '50%',
                      overflow: 'hidden',
                      display: 'inline-flex',
                      alignItems: 'center',
                      justifyContent: 'center',
                      background: 'rgba(15, 23, 42, 0.15)',
                      flexShrink: 0,
                    }}
                  >
                    <AvatarPortrait
                      presetId={av.presetId}
                      customUrl={av.customUrl}
                      alt={name}
                      size={20}
                      pose={getChibiPoseForNodeState(n.lifecycle_state, activePhaseByNode[n.node_id])}
                    />
                  </span>
                  <span
                    className={isBusy ? 'status-dot pulse' : undefined}
                    style={{
                      width: 7,
                      height: 7,
                      borderRadius: '50%',
                      background: isBusy
                        ? '#0284c7'
                        : isApproval
                          ? '#e11d48'
                          : isOffline
                            ? '#64748b'
                            : isSleep
                              ? '#94a3b8'
                              : '#10b981',
                      flexShrink: 0,
                    }}
                  />
                  <strong style={{ flexShrink: 0 }}>{name}</strong>
                  <span
                    style={{
                      color: isBusy ? '#0369a1' : isApproval ? '#be123c' : 'var(--text-muted)',
                      fontWeight: isBusy ? 600 : 400,
                      overflow: 'hidden',
                      textOverflow: 'ellipsis',
                      whiteSpace: 'nowrap',
                    }}
                  >
                    {detailText}
                  </span>
                  {isBusy && wl && wl.queuedCount > 0 && (
                    <span className="badge tone-amber mono" style={{ fontSize: 10, padding: '1px 6px' }}>
                      另排 {wl.queuedCount} 项
                    </span>
                  )}
                </button>
              );
            })}
            {agentFilter !== 'all' && (
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => setAgentFilter('all')}
                style={{ fontSize: 11 }}
              >
                <X size={11} />
                清除按 {getNodeLabel(agentFilter)} 筛选
              </button>
            )}
          </div>
        )}

        {/* Inline One-Sentence Engineering Task Composer */}
        {showQuickGoal && (
          <div
            style={{
              display: 'flex',
              flexDirection: 'column',
              gap: 8,
              padding: 10,
              borderRadius: 10,
              background: 'rgba(14, 165, 233, 0.06)',
              border: '1px solid rgba(14, 165, 233, 0.28)',
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', fontSize: 11.5 }}>
              <span style={{ fontWeight: 700, color: 'var(--text-secondary)' }}>⚡ 一键研发模板：</span>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => {
                  setQuickObjective('在 Khora 仓库中完成指定功能/修复并补充单元测试，经独立同行 Review 验收');
                  setQuickCriteria(
                    '1) 执行 AI 在本机 Khora 仓库修改代码并运行测试，用 khora_artifact_put 提交包含 git diff 与测试结果的交付报告；2) 独立验收 AI 读取产物、复跑测试并逐项核验后调用 khora_subtask_verify 签收。',
                  );
                }}
              >
                💻 代码实现 + 独立 Review（Khora 仓）
              </button>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => {
                  setQuickObjective('对 Khora 仓库指定模块做代码审查与边界 Bug 排查，输出可执行改进清单');
                  setQuickCriteria(
                    '1) 执行 AI 逐文件阅读源码并列出具体文件路径、行号与修复建议，通过 khora_artifact_put 发布评审报告；2) 独立验收 AI 核对每一处引用真实性并确认无误后签收。',
                  );
                }}
              >
                🔍 代码巡检 / 诊断报告
              </button>
            </div>
            <div
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(auto-fit, minmax(150px, 1fr))',
                gap: 8,
                alignItems: 'end',
              }}
            >
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5, gridColumn: 'span 2' }}>
                <span>研发任务需求（引擎自动分配执行 AI 与独立验收 AI，全程防自审）</span>
                <input
                  className="input"
                  placeholder="例如：给 khora-core 增加边界单元测试，提交 git diff 并由另一位 AI 独立复跑验收"
                  value={quickObjective}
                  onChange={(e) => setQuickObjective(e.target.value)}
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>验收标准（必填推荐，决定产出物格式与验收门槛）</span>
                <input
                  className="input"
                  placeholder="例如：测试全绿 + 提交 git diff 产出物 + 独立同行复跑通过"
                  value={quickCriteria}
                  onChange={(e) => setQuickCriteria(e.target.value)}
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>协作空间</span>
                <select
                  className="select mono"
                  value={quickSpaceId}
                  onChange={(e) => setQuickSpaceId(e.target.value)}
                >
                  {spaces.map((s) => (
                    <option key={s.space_id} value={s.space_id}>
                      {s.space_id}
                    </option>
                  ))}
                </select>
              </label>
              <div style={{ display: 'flex', gap: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  disabled={quickBusy || !quickObjective.trim()}
                  onClick={async () => {
                    const obj = quickObjective.trim();
                    if (!obj) return;
                    setQuickBusy(true);
                    try {
                      await onLaunchUnattendedMission({
                        goal: {
                          space_id: quickSpaceId,
                          objective: obj,
                          acceptance_criteria: quickCriteria.trim() || undefined,
                          max_retries: 2,
                        },
                        autoPlan: true,
                      });
                      setQuickObjective('');
                      setQuickCriteria('');
                      setShowQuickGoal(false);
                    } finally {
                      setQuickBusy(false);
                    }
                  }}
                >
                  <Sparkles size={12} />
                  {quickBusy ? '派发中...' : '发布并派发'}
                </button>
                <button type="button" className="btn btn-sm" onClick={() => setShowQuickGoal(false)}>
                  取消
                </button>
              </div>
            </div>
          </div>
        )}

        {/* Inline Add Subtask Composer */}
        {showQuickSubtask && (
          <div
            style={{
              display: 'grid',
              gridTemplateColumns: 'repeat(auto-fit, minmax(140px, 1fr))',
              gap: 8,
              padding: 10,
              borderRadius: 10,
              background: 'var(--bg-surface-subtle)',
              border: '1px solid var(--border-subtle)',
              alignItems: 'end',
            }}
          >
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>归属目标</span>
              <select
                className="select mono"
                value={newStGoalId}
                onChange={(e) => setNewStGoalId(e.target.value)}
              >
                {goals.map(({ goal }) => (
                  <option key={goal.goal_id} value={goal.goal_id}>
                    {goal.objective.slice(0, 28)} ({goal.goal_id})
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>认领 AI</span>
              <select
                className="select mono"
                value={newStOwner}
                onChange={(e) => setNewStOwner(e.target.value)}
              >
                <option value="">⚡ 自动自组织认领</option>
                {activeNodes.map((n) => (
                  <option key={n.node_id} value={n.node_id}>
                    {n.node_id}
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>独立验收 AI</span>
              <select
                className="select mono"
                value={newStVerifier}
                onChange={(e) => setNewStVerifier(e.target.value)}
              >
                <option value="">🛡️ 引擎自动晚绑定</option>
                {activeNodes
                  .filter((n) => n.node_id !== newStOwner)
                  .map((n) => (
                    <option key={n.node_id} value={n.node_id}>
                      {n.node_id}
                    </option>
                  ))}
              </select>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5, gridColumn: 'span 2' }}>
              <span>子任务内容</span>
              <input
                className="input"
                placeholder="具体交付要求（可要求调用 khora_subtask_progress 报进度 & khora_artifact_put 交产物）"
                value={newStContent}
                onChange={(e) => setNewStContent(e.target.value)}
              />
            </label>
            <div style={{ display: 'flex', gap: 6 }}>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={quickBusy || !newStGoalId || !newStContent.trim()}
                onClick={async () => {
                  setQuickBusy(true);
                  try {
                    await onAddSubtask(newStGoalId, {
                      owner_node_id: newStOwner || undefined,
                      verifier_node_id: newStVerifier || undefined,
                      depends_on: [],
                      content: newStContent.trim(),
                    });
                    setNewStContent('');
                    setShowQuickSubtask(false);
                  } finally {
                    setQuickBusy(false);
                  }
                }}
              >
                <Plus size={12} />
                添加并派发
              </button>
              <button type="button" className="btn btn-sm" onClick={() => setShowQuickSubtask(false)}>
                取消
              </button>
            </div>
          </div>
        )}

        {/* Active Goals awaiting DAG decomposition banner */}
        {emptyActiveGoals.length > 0 && (
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
            {emptyActiveGoals.map(({ goal }) => (
              <div
                key={goal.goal_id}
                style={{
                  display: 'inline-flex',
                  alignItems: 'center',
                  gap: 8,
                  padding: '5px 10px',
                  borderRadius: 8,
                  background: 'rgba(245, 158, 11, 0.1)',
                  border: '1px solid rgba(245, 158, 11, 0.35)',
                  fontSize: 12,
                }}
              >
                <span>⏳ 待拆解目标：<strong>{goal.objective}</strong></span>
                {onPlanGoal && (
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    onClick={() => void onPlanGoal(goal.goal_id)}
                  >
                    <Sparkles size={10} />
                    立即自动拆 DAG
                  </button>
                )}
              </div>
            ))}
          </div>
        )}
      </div>

      {/* Main Board Area + Optional Right Detail Inspector */}
      <div style={{ flex: 1, display: 'flex', minHeight: 0, overflow: 'hidden' }}>
        {boardLayout === 'delivery' ? (
          /* Human-Readable Goal Delivery & Live Progress Dossier */
          <div
            style={{
              flex: 1,
              display: 'grid',
              gridTemplateColumns: 'minmax(240px, 310px) minmax(0, 1fr)',
              gap: 14,
              padding: '16px 18px',
              minHeight: 0,
              overflow: 'hidden',
            }}
          >
            {/* Left Goal List */}
            <div
              style={{
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
                overflowY: 'auto',
                paddingRight: 4,
              }}
            >
              {sortedGoals.length === 0 ? (
                <div
                  style={{
                    padding: 20,
                    borderRadius: 12,
                    border: '1px dashed var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                    fontSize: 12,
                    color: 'var(--text-muted)',
                    textAlign: 'center',
                  }}
                >
                  暂无目标。点击右上角「发布研发任务」即可启动多 Agent 自主协作与交叉验收。
                </div>
              ) : (
                sortedGoals.map((bundle) => {
                  const { goal, subtasks } = bundle;
                  const doneCount = subtasks.filter((s) => s.status === 4).length;
                  const runningCount = subtasks.filter((s) => s.status === 2 || s.status === 3).length;
                  const pct =
                    subtasks.length > 0
                      ? Math.round((doneCount / subtasks.length) * 100)
                      : goal.status === 2
                        ? 100
                        : 0;
                  const goalArts = artifactsForGoal[goal.goal_id] ?? [];
                  const gst = lookupEntry(GOAL_STATUS_DICT, goal.status, '目标');
                  const isActive = activeDeliveryBundle?.goal.goal_id === goal.goal_id;
                  return (
                    <button
                      key={goal.goal_id}
                      type="button"
                      onClick={() => {
                        setSelectedGoalId(goal.goal_id);
                        setDeliveryArtId(null);
                      }}
                      style={{
                        textAlign: 'left',
                        padding: '11px 12px',
                        borderRadius: 12,
                        border: isActive
                          ? '1.5px solid var(--accent-cyan)'
                          : '1px solid var(--border-subtle)',
                        background: isActive
                          ? 'rgba(14, 165, 233, 0.09)'
                          : 'var(--bg-surface)',
                        cursor: 'pointer',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                        <span
                          className={`badge ${goal.status === 2 ? 'tone-emerald' : goal.status === 0 ? 'tone-cyan' : 'tone-neutral'}`}
                          style={{ fontSize: 10 }}
                        >
                          {goal.status === 2 ? '已完工' : goal.status === 0 ? '推进中' : gst.label}
                        </span>
                        <span className="mono" style={{ fontSize: 10, color: 'var(--text-muted)' }}>
                          {formatElapsed(goal.updated_at || goal.created_at)}
                        </span>
                      </div>
                      <div
                        style={{
                          fontWeight: 700,
                          fontSize: 12.5,
                          lineHeight: 1.4,
                          color: 'var(--text-primary)',
                          display: '-webkit-box',
                          WebkitLineClamp: 2,
                          WebkitBoxOrient: 'vertical',
                          overflow: 'hidden',
                        }}
                      >
                        {goal.objective}
                      </div>
                      <div
                        style={{
                          height: 4,
                          borderRadius: 999,
                          background: 'var(--bg-input)',
                          overflow: 'hidden',
                        }}
                      >
                        <div
                          style={{
                            width: `${pct}%`,
                            height: '100%',
                            background: goal.status === 2 ? '#10b981' : '#0284c7',
                          }}
                        />
                      </div>
                      <div
                        className="mono"
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          fontSize: 10.5,
                          color: 'var(--text-muted)',
                        }}
                      >
                        <span>
                          {doneCount}/{subtasks.length} 验收
                          {runningCount > 0 ? ` · ${runningCount} 进行中` : ''}
                        </span>
                        <span>📎 {goalArts.length} 产出</span>
                      </div>
                    </button>
                  );
                })
              )}
            </div>

            {/* Right Full-Width Human-Readable Delivery Dossier */}
            <div style={{ overflowY: 'auto', paddingRight: 4, display: 'flex', flexDirection: 'column', gap: 14 }}>
              {!activeDeliveryBundle ? (
                <div
                  style={{
                    flex: 1,
                    borderRadius: 14,
                    border: '1px dashed var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'center',
                    color: 'var(--text-muted)',
                    fontSize: 13,
                  }}
                >
                  选择左侧任意目标即可查看完整交付单、子任务结论与关联补丁/报告
                </div>
              ) : (() => {
                const { goal, subtasks } = activeDeliveryBundle;
                const goalArts = artifactsForGoal[goal.goal_id] ?? [];
                const doneCount = subtasks.filter((s) => s.status === 4).length;
                const pct =
                  subtasks.length > 0
                    ? Math.round((doneCount / subtasks.length) * 100)
                    : goal.status === 2
                      ? 100
                      : 0;
                const participants = Array.from(
                  new Set(
                    subtasks
                      .flatMap((s) => [s.owner_node_id, s.verifier_node_id])
                      .filter((x): x is string => Boolean(x)),
                  ),
                );
                const selectedArt =
                  goalArts.find((a) => a.artifact_id === deliveryArtId) ?? goalArts[0] ?? null;

                return (
                  <>
                    {/* Goal Summary Header Card */}
                    <section
                      style={{
                        borderRadius: 14,
                        border: '1px solid var(--border-subtle)',
                        background: 'var(--bg-surface)',
                        padding: '16px 18px',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 10,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', gap: 10, flexWrap: 'wrap' }}>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                          <span
                            className={`badge ${goal.status === 2 ? 'tone-emerald' : goal.status === 0 ? 'tone-cyan' : 'tone-neutral'}`}
                            style={{ fontSize: 11 }}
                          >
                            {goal.status === 2 ? '✅ 已验收完工' : goal.status === 0 ? '🚀 协作推进中' : '已结束'}
                          </span>
                          <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                            {goal.space_id}
                          </span>
                          <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            {goal.goal_id} · 更新于 {formatElapsed(goal.updated_at || goal.created_at)}
                          </span>
                        </div>

                        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => {
                              const md = buildGoalMarkdownBrief(activeDeliveryBundle, goalArts);
                              void copyTextToClipboard(md).then((ok) => {
                                if (!ok) return;
                                setCopiedGoalId(goal.goal_id);
                                window.setTimeout(() => setCopiedGoalId(null), 1800);
                              });
                            }}
                          >
                            <Copy size={11} />
                            {copiedGoalId === goal.goal_id ? '已复制 Markdown 交付单' : '复制交付单'}
                          </button>
                          {goal.status === 0 && subtasks.length === 0 && onPlanGoal && (
                            <button
                              type="button"
                              className="btn btn-xs btn-primary"
                              onClick={() => void onPlanGoal(goal.goal_id)}
                            >
                              <Sparkles size={11} />
                              自动拆 DAG
                            </button>
                          )}
                          {goal.status === 0 && subtasks.length > 0 && (
                            <button
                              type="button"
                              className="btn btn-xs btn-primary"
                              onClick={() => void onAdvanceGoal(goal.goal_id)}
                            >
                              <Play size={11} />
                              推进调度
                            </button>
                          )}
                        </div>
                      </div>

                      <div style={{ fontSize: 16, fontWeight: 800, lineHeight: 1.45, color: 'var(--text-primary)' }}>
                        {goal.objective}
                      </div>

                      {goal.acceptance_criteria && (
                        <div
                          style={{
                            padding: '8px 11px',
                            borderRadius: 9,
                            background: 'var(--bg-surface-subtle)',
                            border: '1px solid var(--border-subtle)',
                            fontSize: 12,
                            lineHeight: 1.5,
                            color: 'var(--text-secondary)',
                          }}
                        >
                          <strong style={{ color: 'var(--text-primary)' }}>验收标准：</strong>
                          {goal.acceptance_criteria}
                        </div>
                      )}

                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12, flexWrap: 'wrap' }}>
                        <div style={{ flex: '1 1 240px', display: 'flex', flexDirection: 'column', gap: 4 }}>
                          <div className="mono" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11.5 }}>
                            <span>
                              交付进度：<strong>{doneCount} / {subtasks.length}</strong> 个子任务验收通过
                            </span>
                            <strong>{pct}%</strong>
                          </div>
                          <div style={{ height: 7, borderRadius: 999, background: 'var(--bg-input)', overflow: 'hidden' }}>
                            <div
                              style={{
                                width: `${pct}%`,
                                height: '100%',
                                background: goal.status === 2 ? '#10b981' : '#0284c7',
                                transition: 'width 260ms ease',
                              }}
                            />
                          </div>
                        </div>
                        {participants.length > 0 && (
                          <div style={{ display: 'flex', alignItems: 'center', gap: 5, flexWrap: 'wrap' }}>
                            <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>参与同事：</span>
                            {participants.map((pid) => (
                              <span key={pid}>{renderNodeChip(pid, 'owner')}</span>
                            ))}
                          </div>
                        )}
                      </div>
                    </section>

                    {/* Subtasks Full Delivery & Review Cards */}
                    <section style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                        <div style={{ fontSize: 13.5, fontWeight: 800 }}>
                          📌 子任务交付结论与独立验收 ({subtasks.length})
                        </div>
                        <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                          点击右侧「管理/改派」可调整执行人、验收人或重跑
                        </span>
                      </div>

                      {subtasks.length === 0 ? (
                        <div
                          style={{
                            padding: 18,
                            borderRadius: 12,
                            border: '1px dashed var(--border-subtle)',
                            background: 'var(--bg-surface-subtle)',
                            fontSize: 12,
                            color: 'var(--text-muted)',
                            textAlign: 'center',
                          }}
                        >
                          尚未拆分子任务。点击上方「自动拆 DAG」或「加子任务」即可开始推进。
                        </div>
                      ) : (
                        subtasks.map((st, idx) => {
                          const prog = subtaskProgressMap[st.subtask_id];
                          const stEntry = lookupEntry(SUBTASK_STATUS_DICT, st.status, '子任务');
                          const isDone = st.status === 4;
                          const isRunning = st.status === 2;
                          const isReview = st.status === 3;
                          const isFailed = st.status === 5;
                          const liveStatus = liveStatusBySubtask[st.subtask_id];
                          const stPct = effectiveProgressPct({
                            goal,
                            subtask: st,
                            progress: prog,
                            matchedArtifacts: [],
                          });
                          const stRefText = `${st.content}\n${st.result_summary ?? ''}\n${st.last_feedback ?? ''}`;
                          const directArts = goalArts.filter((a) => stRefText.includes(a.artifact_id));

                          return (
                            <div
                              key={st.subtask_id}
                              style={{
                                borderRadius: 12,
                                border: isDone
                                  ? '1px solid rgba(16, 185, 129, 0.35)'
                                  : liveStatus?.isLiveActive
                                    ? '1.5px solid rgba(2, 132, 199, 0.5)'
                                    : isFailed
                                      ? '1px solid rgba(225, 29, 72, 0.45)'
                                      : '1px solid var(--border-subtle)',
                                background: 'var(--bg-surface)',
                                padding: '14px 16px',
                                display: 'flex',
                                flexDirection: 'column',
                                gap: 10,
                              }}
                            >
                              {/* Subtask Header Row */}
                              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                                <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap' }}>
                                  <span className="mono" style={{ fontSize: 12, fontWeight: 800, color: 'var(--text-primary)' }}>
                                    #{idx + 1} {st.subtask_id}
                                  </span>
                                  <span
                                    className={`badge ${isDone ? 'tone-emerald' : isRunning ? 'tone-cyan' : isReview ? 'tone-amber' : isFailed ? 'tone-rose' : 'tone-neutral'}`}
                                    style={{ fontSize: 10.5 }}
                                  >
                                    {stEntry.label}
                                  </span>
                                  {renderNodeChip(st.owner_node_id, 'owner', {
                                    isBallHolder: isRunning,
                                    isCompletedRole: isReview || isDone,
                                  })}
                                  {st.verifier_node_id && (
                                    <>
                                      <ArrowRight size={11} color="var(--text-muted)" />
                                      {renderNodeChip(st.verifier_node_id, 'verifier', {
                                        isBallHolder: isReview,
                                        isCompletedRole: isDone,
                                      })}
                                    </>
                                  )}
                                  {renderLiveStatusBanner(liveStatus, true)}
                                  {st.depends_on.map((dep) => (
                                    <span key={dep} className="badge tone-neutral mono" style={{ fontSize: 10 }}>
                                      <GitBranch size={9} style={{ marginRight: 2 }} />
                                      依赖 {dep}
                                    </span>
                                  ))}
                                  {st.retries > 0 && (
                                    <span className="badge tone-amber mono" style={{ fontSize: 10 }}>
                                      重试 {st.retries}/{st.max_retries}
                                    </span>
                                  )}
                                </div>

                                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                                  <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                                    {formatElapsed(st.updated_at)}
                                  </span>
                                  <button
                                    type="button"
                                    className="btn btn-xs"
                                    onClick={() => {
                                      setSelectedSubtaskId(st.subtask_id);
                                      setEditProgressPct(prog?.progress_pct ?? stPct);
                                      setEditStageNote(prog?.stage_note ?? '');
                                    }}
                                  >
                                    管理 / 改派
                                  </button>
                                </div>
                              </div>

                              {/* Live Checkpoint Progress Bar */}
                              {(!isDone || prog?.stage_note) && (
                                <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                                  <div className="mono" style={{ display: 'flex', justifyContent: 'space-between', fontSize: 11, color: 'var(--text-muted)' }}>
                                    <span>
                                      {prog?.stage_note
                                        ? `实况：${prog.stage_note}`
                                        : isRunning
                                          ? 'AI 正在推进执行中...'
                                          : isReview
                                            ? '已提交，等待独立验收人复核...'
                                            : isDone
                                              ? '已验收交付'
                                              : '排队等待前置依赖/调度'}
                                    </span>
                                    <strong>{stPct}%</strong>
                                  </div>
                                  <div style={{ height: 5, borderRadius: 999, background: 'var(--bg-input)', overflow: 'hidden' }}>
                                    <div
                                      style={{
                                        width: `${stPct}%`,
                                        height: '100%',
                                        background: isDone ? '#10b981' : isFailed ? '#e11d48' : isReview ? '#d97706' : '#0284c7',
                                      }}
                                    />
                                  </div>
                                </div>
                              )}

                              {/* Task Scope */}
                              <div
                                style={{
                                  fontSize: 12,
                                  lineHeight: 1.55,
                                  color: 'var(--text-secondary)',
                                  whiteSpace: 'pre-wrap',
                                  wordBreak: 'break-word',
                                }}
                              >
                                <strong style={{ color: 'var(--text-primary)' }}>任务范围：</strong>
                                {st.content}
                              </div>

                              {/* Full Delivery Summary */}
                              {st.result_summary && (
                                <div
                                  style={{
                                    padding: '10px 12px',
                                    borderRadius: 9,
                                    background: 'rgba(16, 185, 129, 0.07)',
                                    borderLeft: '3px solid #10b981',
                                    fontSize: 12.5,
                                    lineHeight: 1.6,
                                    color: 'var(--text-primary)',
                                    whiteSpace: 'pre-wrap',
                                    wordBreak: 'break-word',
                                  }}
                                >
                                  <div style={{ fontWeight: 800, fontSize: 11.5, color: 'var(--accent-emerald)', marginBottom: 4 }}>
                                    📦 交付结果（{st.owner_node_id || '执行节点'}）
                                  </div>
                                  {st.result_summary}
                                </div>
                              )}

                              {/* Independent Verifier Feedback */}
                              {st.last_feedback && (
                                <div
                                  style={{
                                    padding: '10px 12px',
                                    borderRadius: 9,
                                    background: isFailed
                                      ? 'rgba(225, 29, 72, 0.08)'
                                      : 'rgba(245, 158, 11, 0.08)',
                                    borderLeft: `3px solid ${isFailed ? '#e11d48' : '#d97706'}`,
                                    fontSize: 12.5,
                                    lineHeight: 1.6,
                                    color: 'var(--text-primary)',
                                    whiteSpace: 'pre-wrap',
                                    wordBreak: 'break-word',
                                  }}
                                >
                                  <div
                                    style={{
                                      fontWeight: 800,
                                      fontSize: 11.5,
                                      color: isFailed ? 'var(--accent-rose)' : 'var(--accent-amber)',
                                      marginBottom: 4,
                                    }}
                                  >
                                    🛡️ 独立交叉验收意见（{st.verifier_node_id || '验收节点'}）
                                  </div>
                                  {st.last_feedback}
                                </div>
                              )}

                              {/* Direct Referenced Artifacts Quick Jump */}
                              {directArts.length > 0 && (
                                <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                                  <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>相关产物：</span>
                                  {directArts.map((a) => {
                                    const badge = classifyArtifactBadge(a);
                                    return (
                                      <button
                                        key={a.artifact_id}
                                        type="button"
                                        className="btn btn-xs mono"
                                        onClick={() => setDeliveryArtId(a.artifact_id)}
                                        title={`点击在下方预览 ${a.title}`}
                                      >
                                        <FileCode2 size={10} />
                                        {a.artifact_id} v{a.version} · {badge.label}
                                      </button>
                                    );
                                  })}
                                </div>
                              )}
                            </div>
                          );
                        })
                      )}
                    </section>

                    {/* Associated Artifacts & Patch Previewer */}
                    <section
                      style={{
                        borderRadius: 14,
                        border: '1px solid var(--border-subtle)',
                        background: 'var(--bg-surface)',
                        padding: '14px 16px',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 10,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 8 }}>
                        <div style={{ fontSize: 13.5, fontWeight: 800 }}>
                          📎 目标关联产出与补丁库 ({goalArts.length})
                        </div>
                        <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                          点击任意产出可在下方直接审阅 Diff / 报告或下载到本地
                        </span>
                      </div>

                      {goalArts.length === 0 ? (
                        <div style={{ fontSize: 12, color: 'var(--text-muted)', padding: '10px 0' }}>
                          当前目标暂未归档资料库产物。
                        </div>
                      ) : (
                        <>
                          <div style={{ display: 'flex', gap: 7, flexWrap: 'wrap' }}>
                            {goalArts.map((art) => {
                              const badge = classifyArtifactBadge(art);
                              const active = selectedArt?.artifact_id === art.artifact_id;
                              return (
                                <button
                                  key={art.artifact_id}
                                  type="button"
                                  onClick={() => setDeliveryArtId(art.artifact_id)}
                                  style={{
                                    padding: '7px 10px',
                                    borderRadius: 10,
                                    border: active
                                      ? '1.5px solid var(--accent-cyan)'
                                      : '1px solid var(--border-subtle)',
                                    background: active
                                      ? 'rgba(14, 165, 233, 0.1)'
                                      : 'var(--bg-surface-subtle)',
                                    cursor: 'pointer',
                                    textAlign: 'left',
                                    display: 'flex',
                                    flexDirection: 'column',
                                    gap: 3,
                                    maxWidth: 280,
                                  }}
                                >
                                  <div style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                                    <span className={`badge ${badge.tone}`} style={{ fontSize: 9.5 }}>
                                      {badge.label}
                                    </span>
                                    <span className="mono" style={{ fontSize: 10.5, fontWeight: 700, color: 'var(--text-primary)' }}>
                                      v{art.version}
                                    </span>
                                    <span className="mono" style={{ fontSize: 10, color: 'var(--text-muted)' }}>
                                      {((art.size_bytes ?? art.content.length) / 1024).toFixed(1)} KB
                                    </span>
                                  </div>
                                  <div
                                    style={{
                                      fontSize: 11.5,
                                      fontWeight: 600,
                                      color: 'var(--text-primary)',
                                      overflow: 'hidden',
                                      textOverflow: 'ellipsis',
                                      whiteSpace: 'nowrap',
                                    }}
                                    title={art.title}
                                  >
                                    {art.title}
                                  </div>
                                  <div className="mono" style={{ fontSize: 10, color: 'var(--text-muted)' }}>
                                    {art.artifact_id} · {art.last_updated_by ?? art.author_node_id}
                                  </div>
                                </button>
                              );
                            })}
                          </div>

                          {selectedArt && (
                            <div
                              style={{
                                borderRadius: 11,
                                border: '1px solid var(--border-subtle)',
                                background: 'var(--bg-surface-subtle)',
                                overflow: 'hidden',
                              }}
                            >
                              <div
                                style={{
                                  padding: '10px 14px',
                                  borderBottom: '1px solid var(--border-subtle)',
                                  display: 'flex',
                                  justifyContent: 'space-between',
                                  alignItems: 'center',
                                  gap: 8,
                                  flexWrap: 'wrap',
                                }}
                              >
                                <div style={{ minWidth: 0 }}>
                                  <div style={{ fontWeight: 700, fontSize: 13, color: 'var(--text-primary)' }}>
                                    {selectedArt.title}
                                  </div>
                                  <div className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)', marginTop: 2 }}>
                                    {selectedArt.artifact_id} · v{selectedArt.version} · 维护人: {selectedArt.last_updated_by ?? selectedArt.author_node_id} ·{' '}
                                    {((selectedArt.size_bytes ?? selectedArt.content.length) / 1024).toFixed(1)} KB
                                  </div>
                                </div>
                                <div style={{ display: 'flex', gap: 6 }}>
                                  <button
                                    type="button"
                                    className="btn btn-xs"
                                    onClick={() => downloadArtifactFile(selectedArt)}
                                  >
                                    <Download size={11} />
                                    下载文件
                                  </button>
                                  <button
                                    type="button"
                                    className="btn btn-xs btn-primary"
                                    onClick={() => {
                                      void copyTextToClipboard(selectedArt.content).then((ok) => {
                                        if (!ok) return;
                                        setCopiedArtId(selectedArt.artifact_id);
                                        window.setTimeout(() => setCopiedArtId(null), 1600);
                                      });
                                    }}
                                  >
                                    <Copy size={11} />
                                    {copiedArtId === selectedArt.artifact_id ? '已复制全文' : '复制全文'}
                                  </button>
                                </div>
                              </div>
                              <div style={{ maxHeight: 420, overflowY: 'auto', padding: '12px 14px' }}>
                                {renderRichDeliverableContent(selectedArt.content)}
                              </div>
                            </div>
                          )}
                        </>
                      )}
                    </section>
                  </>
                );
              })()}
            </div>
          </div>
        ) : boardLayout === 'artifacts' ? (
          /* Dedicated Deliverables & Code Review Viewer */
          <div
            style={{
              flex: 1,
              display: 'grid',
              gridTemplateColumns: 'minmax(260px, 340px) minmax(0, 1fr)',
              gap: 14,
              padding: '16px 18px',
              minHeight: 0,
              overflow: 'hidden',
            }}
          >
            {/* Left List */}
            <div
              style={{
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
                overflowY: 'auto',
                paddingRight: 4,
              }}
            >
              {worldArtifacts.length === 0 ? (
                <div
                  style={{
                    padding: 20,
                    borderRadius: 12,
                    border: '1px dashed var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                    fontSize: 12,
                    color: 'var(--text-muted)',
                    textAlign: 'center',
                  }}
                >
                  暂无共享产出物。发布一条研发任务后，AI 通过 <code>khora_artifact_put</code> 提交的代码 Diff、测试报告与独立评审结论会自动汇总在这里。
                </div>
              ) : (
                worldArtifacts.map((art) => {
                  const active = (selectedArtifactId ?? worldArtifacts[0]?.artifact_id) === art.artifact_id;
                  return (
                    <button
                      key={art.artifact_id}
                      type="button"
                      onClick={() => setSelectedArtifactId(art.artifact_id)}
                      style={{
                        textAlign: 'left',
                        padding: '10px 12px',
                        borderRadius: 12,
                        border: active
                          ? '1.5px solid var(--accent-cyan)'
                          : '1px solid var(--border-subtle)',
                        background: active
                          ? 'rgba(14, 165, 233, 0.09)'
                          : 'var(--bg-surface)',
                        cursor: 'pointer',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 5,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                        <span style={{ fontWeight: 700, fontSize: 12.5, color: 'var(--text-primary)' }}>
                          {art.title}
                        </span>
                        <span className="badge tone-emerald mono" style={{ fontSize: 10, flexShrink: 0 }}>
                          v{art.version}
                        </span>
                      </div>
                      <div className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                        {art.artifact_id} · 维护人: {art.last_updated_by ?? art.author_node_id}
                        {art.contributors && art.contributors.length > 1
                          ? ` (+${art.contributors.length - 1})`
                          : ''}{' '}
                        · {formatElapsed(art.updated_at ?? 0)}
                      </div>
                      {art.tags && art.tags.length > 0 && (
                        <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                          {art.tags.slice(0, 4).map((t) => (
                            <span key={t} className="badge tone-neutral mono" style={{ fontSize: 9.5 }}>
                              #{t}
                            </span>
                          ))}
                        </div>
                      )}
                    </button>
                  );
                })
              )}
            </div>

            {/* Right Rich Diff / Report Reader */}
            {(() => {
              const activeArt =
                worldArtifacts.find((a) => a.artifact_id === selectedArtifactId) ??
                worldArtifacts[0] ??
                null;
              if (!activeArt) {
                return (
                  <div
                    style={{
                      borderRadius: 14,
                      border: '1px dashed var(--border-subtle)',
                      background: 'var(--bg-surface-subtle)',
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'center',
                      color: 'var(--text-muted)',
                      fontSize: 13,
                    }}
                  >
                    选择左侧产出物即可阅读完整代码 Diff 与独立验收报告
                  </div>
                );
              }
              return (
                <div
                  style={{
                    borderRadius: 14,
                    border: '1px solid var(--border-subtle)',
                    background: 'var(--bg-surface)',
                    display: 'flex',
                    flexDirection: 'column',
                    minHeight: 0,
                    overflow: 'hidden',
                  }}
                >
                  <div
                    style={{
                      padding: '12px 16px',
                      borderBottom: '1px solid var(--border-subtle)',
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      gap: 10,
                      flexWrap: 'wrap',
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontWeight: 800, fontSize: 14, color: 'var(--text-primary)' }}>
                        {activeArt.title}
                      </div>
                      <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)', marginTop: 2 }}>
                        ID: {activeArt.artifact_id} · 维护人: {activeArt.last_updated_by ?? activeArt.author_node_id}
                        {activeArt.created_by && activeArt.created_by !== (activeArt.last_updated_by ?? activeArt.author_node_id)
                          ? ` (创建: ${activeArt.created_by})`
                          : ''}
                        {activeArt.contributors && activeArt.contributors.length > 1
                          ? ` · 贡献者: ${activeArt.contributors.join(', ')}`
                          : ''} · v{activeArt.version} ·{' '}
                        {((activeArt.size_bytes ?? activeArt.content.length) / 1024).toFixed(1)} KB
                      </div>
                    </div>
                    <div style={{ display: 'flex', gap: 6 }}>
                      <button
                        type="button"
                        className="btn btn-xs"
                        onClick={() => downloadArtifactFile(activeArt)}
                      >
                        <Download size={11} />
                        下载文件
                      </button>
                      <button
                        type="button"
                        className="btn btn-xs btn-primary"
                        onClick={() => {
                          void copyTextToClipboard(activeArt.content).then((ok) => {
                            if (!ok) return;
                            setCopiedArtId(activeArt.artifact_id);
                            window.setTimeout(() => setCopiedArtId(null), 1600);
                          });
                        }}
                      >
                        <Copy size={11} />
                        {copiedArtId === activeArt.artifact_id ? '已复制全文' : '复制全文'}
                      </button>
                    </div>
                  </div>
                  <div style={{ flex: 1, overflowY: 'auto', padding: '14px 16px' }}>
                    {renderRichDeliverableContent(activeArt.content)}
                  </div>
                </div>
              );
            })()}
          </div>
        ) : (
        /* Horizontal Scrollable Columns */
        <div
          style={{
            flex: 1,
            display: 'flex',
            gap: 14,
            padding: '16px 18px',
            overflowX: 'auto',
            overflowY: 'hidden',
            alignItems: 'stretch',
          }}
        >
          {boardLayout === 'status'
            ? STATUS_COLUMNS.map((col) => {
                const colItems = flatItems.filter((i) =>
                  col.statuses.includes(i.subtask.status),
                );
                const isOver = dragOverTarget === `status:${col.id}`;
                return (
                  <div
                    key={col.id}
                    onDragOver={(e) => {
                      if (col.id === 'queued' || col.id === 'running') {
                        e.preventDefault();
                        setDragOverTarget(`status:${col.id}`);
                      }
                    }}
                    onDragLeave={() => setDragOverTarget(null)}
                    onDrop={(e) => {
                      e.preventDefault();
                      void handleDropOnStatusColumn(col.id);
                    }}
                    style={{
                      flex: '1 1 240px',
                      minWidth: 240,
                      display: 'flex',
                      flexDirection: 'column',
                      borderRadius: 14,
                      background: isOver
                        ? 'rgba(56, 189, 248, 0.08)'
                        : 'var(--bg-surface-subtle)',
                      border: isOver
                        ? `1.5px dashed ${col.accent}`
                        : '1px solid var(--border-subtle)',
                      overflow: 'hidden',
                    }}
                  >
                    {/* Column Header */}
                    <div
                      style={{
                        padding: '11px 13px',
                        borderBottom: '1px solid var(--border-subtle)',
                        borderTop: `3px solid ${col.accent}`,
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                      }}
                    >
                      <div>
                        <div style={{ fontWeight: 700, fontSize: 13 }}>{col.title}</div>
                        <div style={{ fontSize: 10.5, color: 'var(--text-muted)', marginTop: 2 }}>
                          {col.subtitle}
                        </div>
                      </div>
                      <span
                        className="badge tone-neutral mono"
                        style={{ fontSize: 11.5, fontWeight: 700 }}
                      >
                        {colItems.length}
                      </span>
                    </div>

                    {/* Cards */}
                    <div
                      style={{
                        flex: 1,
                        padding: 10,
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 10,
                        overflowY: 'auto',
                      }}
                    >
                      {colItems.length === 0 ? (
                        <div
                          style={{
                            padding: '22px 12px',
                            textAlign: 'center',
                            fontSize: 12,
                            color: 'var(--text-muted)',
                            border: '1px dashed var(--border-subtle)',
                            borderRadius: 10,
                          }}
                        >
                          暂无卡片
                        </div>
                      ) : (
                        colItems.map(renderTaskCard)
                      )}
                    </div>
                  </div>
                );
              })
            : [
                {
                  id: '__unassigned__',
                  title: '⚡ 待自组织认领',
                  subtitle: '拖入此处释放认领权，由引擎按能力/声誉重派',
                  accent: '#64748b',
                  node: null as NodeMeta | null,
                },
                ...activeNodes.map((n) => {
                  const wl = nodeWorkloadMap[n.node_id];
                  const label = getNodeLabel(n.node_id);
                  return {
                    id: n.node_id,
                    title: `${label} (${n.node_id})`,
                    subtitle:
                      n.lifecycle_state === 3
                        ? `干活中${wl?.phaseLabel ? ` · ${wl.phaseLabel}` : ''}${wl && wl.queuedCount > 0 ? ` · 另排 ${wl.queuedCount} 项` : ''}`
                        : n.lifecycle_state === 4
                          ? '等待人工审批 (Approval)'
                          : n.lifecycle_state === 5
                            ? '休眠待唤醒 (Sleeping) · 拖入自动唤醒'
                            : n.lifecycle_state === 1
                              ? '已离线 (Offline)'
                              : '在线空闲 (Idle) · 拖入立即执行',
                    accent:
                      n.lifecycle_state === 3
                        ? '#0284c7'
                        : n.lifecycle_state === 4
                          ? '#e11d48'
                          : n.lifecycle_state === 5 || n.lifecycle_state === 1
                            ? '#94a3b8'
                            : '#10b981',
                    node: n,
                  };
                }),
              ].map((lane) => {
                const laneItems = flatItems.filter((i) =>
                  lane.id === '__unassigned__'
                    ? !i.subtask.owner_node_id
                    : i.subtask.owner_node_id === lane.id ||
                      (i.subtask.status === 3 && i.subtask.verifier_node_id === lane.id),
                );
                const isOver = dragOverTarget === `agent:${lane.id}`;
                return (
                  <div
                    key={lane.id}
                    onDragOver={(e) => {
                      e.preventDefault();
                      setDragOverTarget(`agent:${lane.id}`);
                    }}
                    onDragLeave={() => setDragOverTarget(null)}
                    onDrop={(e) => {
                      e.preventDefault();
                      void handleDropOnAgentLane(lane.id);
                    }}
                    style={{
                      width: 320,
                      minWidth: 290,
                      flexShrink: 0,
                      display: 'flex',
                      flexDirection: 'column',
                      borderRadius: 14,
                      background: isOver
                        ? 'rgba(16, 185, 129, 0.1)'
                        : 'var(--bg-surface-subtle)',
                      border: isOver
                        ? `1.5px dashed ${lane.accent}`
                        : '1px solid var(--border-subtle)',
                      overflow: 'hidden',
                    }}
                  >
                    <div
                      style={{
                        padding: '11px 13px',
                        borderBottom: '1px solid var(--border-subtle)',
                        borderTop: `3px solid ${lane.accent}`,
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        gap: 8,
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
                        {lane.node && (() => {
                          const laneAv = resolveAvatarSelection(null, avatarBindings, lane.node.node_id);
                          return (
                            <span
                              style={{
                                width: 28,
                                height: 28,
                                borderRadius: '50%',
                                overflow: 'hidden',
                                display: 'inline-flex',
                                alignItems: 'center',
                                justifyContent: 'center',
                                background: 'rgba(15, 23, 42, 0.15)',
                                flexShrink: 0,
                              }}
                            >
                              <AvatarPortrait
                                presetId={laneAv.presetId}
                                customUrl={laneAv.customUrl}
                                alt={lane.node.node_id}
                                size={28}
                                pose={getChibiPoseForNodeState(
                                  lane.node.lifecycle_state,
                                  activePhaseByNode[lane.node.node_id],
                                )}
                              />
                            </span>
                          );
                        })()}
                        <div style={{ minWidth: 0 }}>
                          <div className="mono" style={{ fontWeight: 700, fontSize: 13 }}>
                            {lane.title}
                          </div>
                          <div style={{ fontSize: 10.5, color: 'var(--text-muted)', marginTop: 1 }}>
                            {lane.subtitle}
                          </div>
                        </div>
                      </div>
                      <span className="badge tone-neutral mono" style={{ fontSize: 11.5, fontWeight: 700 }}>
                        {laneItems.length}
                      </span>
                    </div>

                    <div
                      style={{
                        flex: 1,
                        padding: 10,
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 10,
                        overflowY: 'auto',
                      }}
                    >
                      {laneItems.length === 0 ? (
                        <div
                          style={{
                            padding: '22px 12px',
                            textAlign: 'center',
                            fontSize: 12,
                            color: 'var(--text-muted)',
                            border: '1px dashed var(--border-subtle)',
                            borderRadius: 10,
                          }}
                        >
                          将任务卡片拖拽至此即可改派
                        </div>
                      ) : (
                        laneItems.map(renderTaskCard)
                      )}
                    </div>
                  </div>
                );
              })}
        </div>
        )}

        {/* Right Slide-Over Task Detail Inspector */}
        {boardLayout !== 'artifacts' && selectedItem && (
          <aside
            style={{
              width: 390,
              maxWidth: '92vw',
              borderLeft: '1px solid var(--border-subtle)',
              background: 'var(--bg-surface)',
              display: 'flex',
              flexDirection: 'column',
              overflowY: 'auto',
              padding: 16,
              gap: 14,
              flexShrink: 0,
              boxShadow: '-6px 0 24px rgba(15, 23, 42, 0.08)',
            }}
          >
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'flex-start', gap: 8 }}>
              <div>
                <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                  {selectedItem.subtask.subtask_id} · {selectedItem.goal.goal_id}
                </div>
                <div style={{ fontWeight: 700, fontSize: 14, marginTop: 3 }}>
                  {selectedItem.goal.objective}
                </div>
              </div>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() => setSelectedSubtaskId(null)}
              >
                <X size={13} />
              </button>
            </div>

            {/* Live Truth Status Banner for Selected Subtask */}
            {renderLiveStatusBanner(liveStatusBySubtask[selectedItem.subtask.subtask_id])}

            {/* Full Subtask Description */}
            <div
              style={{
                padding: '10px 12px',
                borderRadius: 10,
                background: 'var(--bg-surface-subtle)',
                border: '1px solid var(--border-subtle)',
                fontSize: 12.5,
                lineHeight: 1.55,
                whiteSpace: 'pre-wrap',
              }}
            >
              {selectedItem.subtask.content}
            </div>

            {/* Operator Reassign & Reset Controls */}
            <div
              style={{
                padding: 12,
                borderRadius: 10,
                border: '1px solid var(--border-subtle)',
                background: 'var(--bg-surface-subtle)',
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
              }}
            >
              <div style={{ fontSize: 12, fontWeight: 700 }}>🧭 人工调度与改派（同步写入引擎）</div>
              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11 }}>
                  <span>认领执行 AI (owner)</span>
                  <select
                    className="select mono"
                    value={selectedItem.subtask.owner_node_id ?? ''}
                    disabled={mode !== 'live'}
                    onChange={(e) =>
                      void onPatchSubtask(selectedItem.subtask.subtask_id, {
                        owner_node_id: e.target.value,
                      })
                    }
                  >
                    <option value="">⚡ 自动自组织认领</option>
                    {activeNodes.map((n) => (
                      <option key={n.node_id} value={n.node_id}>
                        {getNodeLabel(n.node_id)} ({n.node_id})
                      </option>
                    ))}
                  </select>
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11 }}>
                  <span>独立验收 AI (verifier)</span>
                  <select
                    className="select mono"
                    value={selectedItem.subtask.verifier_node_id ?? ''}
                    disabled={mode !== 'live'}
                    onChange={(e) =>
                      void onPatchSubtask(selectedItem.subtask.subtask_id, {
                        verifier_node_id: e.target.value,
                      })
                    }
                  >
                    <option value="">🛡️ 晚绑定自动推选</option>
                    {activeNodes
                      .filter((n) => n.node_id !== selectedItem.subtask.owner_node_id)
                      .map((n) => (
                        <option key={n.node_id} value={n.node_id}>
                          {getNodeLabel(n.node_id)} ({n.node_id})
                        </option>
                      ))}
                  </select>
                </label>
              </div>
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  disabled={mode !== 'live'}
                  onClick={() =>
                    void onPatchSubtask(selectedItem.subtask.subtask_id, { reset_to_ready: true })
                  }
                >
                  <RotateCcw size={11} />
                  退回重跑并立即派发
                </button>
                {selectedItem.subtask.status !== 4 && (
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={mode !== 'live'}
                    title="管理员强制将此子任务标记为已完成并立即解锁下游 DAG"
                    onClick={() =>
                      void onPatchSubtask(selectedItem.subtask.subtask_id, {
                        force_status: 4,
                        result_summary: '管理员在控制台强制放行通过',
                      })
                    }
                  >
                    ✅ 强制放行
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => void onAdvanceGoal(selectedItem.goal.goal_id)}
                >
                  <Play size={11} />
                  推进整个 Goal DAG
                </button>
              </div>
            </div>

            {/* Live Progress Checkpoints */}
            <div
              style={{
                padding: 12,
                borderRadius: 10,
                border: '1px solid var(--border-subtle)',
                background: 'var(--bg-surface-subtle)',
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
              }}
            >
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                <span style={{ fontSize: 12, fontWeight: 700 }}>📈 推进进度检查点</span>
                <span className="badge tone-cyan mono" style={{ fontSize: 11 }}>
                  {effectiveProgressPct(selectedItem)}%
                </span>
              </div>
              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                <input
                  type="range"
                  min={0}
                  max={100}
                  value={editProgressPct}
                  onChange={(e) => setEditProgressPct(Number(e.target.value))}
                  style={{ flex: 1 }}
                />
                <span className="mono" style={{ fontSize: 11, width: 34, textAlign: 'right' }}>
                  {editProgressPct}%
                </span>
              </div>
              <div style={{ display: 'flex', gap: 6 }}>
                <input
                  className="input"
                  style={{ flex: 1, fontSize: 11.5 }}
                  placeholder="阶段备注（AI 可通过 khora_subtask_progress 自动上报）"
                  value={editStageNote}
                  onChange={(e) => setEditStageNote(e.target.value)}
                />
                <button
                  type="button"
                  className="btn btn-xs"
                  disabled={mode !== 'live'}
                  onClick={() =>
                    void onPatchSubtask(selectedItem.subtask.subtask_id, {
                      progress_pct: editProgressPct,
                      stage_note: editStageNote,
                    })
                  }
                >
                  记录
                </button>
              </div>
              {(selectedItem.progress?.history?.length ?? 0) > 0 && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 4, marginTop: 2 }}>
                  {[...(selectedItem.progress?.history ?? [])].reverse().map((h, idx) => (
                    <div
                      key={`${h.ts}-${idx}`}
                      className="mono"
                      style={{
                        fontSize: 11,
                        color: 'var(--text-secondary)',
                        display: 'flex',
                        justifyContent: 'space-between',
                        gap: 6,
                      }}
                    >
                      <span>
                        <strong>{h.progress_pct}%</strong> · {h.actor_id}: {h.stage_note || '(无备注)'}
                      </span>
                      <span style={{ color: 'var(--text-muted)', flexShrink: 0 }}>
                        {new Date(h.ts * 1000).toLocaleTimeString()}
                      </span>
                    </div>
                  ))}
                </div>
              )}
            </div>

            {/* Result Summary & Verifier Feedback */}
            {selectedItem.subtask.result_summary && (
              <div
                style={{
                  padding: '10px 12px',
                  borderRadius: 10,
                  border: '1px solid var(--border-subtle)',
                  background: 'var(--bg-surface-subtle)',
                  fontSize: 12,
                }}
              >
                <div style={{ fontWeight: 700, marginBottom: 4 }}>交付摘要</div>
                <div className="mono" style={{ whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
                  {selectedItem.subtask.result_summary}
                </div>
              </div>
            )}

            {selectedItem.subtask.last_feedback && (
              <div
                style={{
                  padding: '10px 12px',
                  borderRadius: 10,
                  background:
                    selectedItem.subtask.status === 4
                      ? 'rgba(16, 185, 129, 0.1)'
                      : 'rgba(245, 158, 11, 0.12)',
                  color:
                    selectedItem.subtask.status === 4
                      ? 'var(--accent-emerald)'
                      : 'var(--accent-amber)',
                  fontSize: 12,
                  display: 'flex',
                  gap: 6,
                  alignItems: 'flex-start',
                }}
              >
                {selectedItem.subtask.status === 4 ? (
                  <CheckCircle2 size={14} style={{ flexShrink: 0, marginTop: 2 }} />
                ) : (
                  <AlertTriangle size={14} style={{ flexShrink: 0, marginTop: 2 }} />
                )}
                <span style={{ whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
                  {selectedItem.subtask.last_feedback}
                </span>
              </div>
            )}

            {/* Matched Shared Artifacts */}
            {selectedItem.matchedArtifacts.length > 0 && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <div style={{ fontSize: 12, fontWeight: 700 }}>
                  📦 关联跨机共享产物 ({selectedItem.matchedArtifacts.length})
                </div>
                {selectedItem.matchedArtifacts.map((art) => {
                  const open = expandedArtId === art.artifact_id;
                  return (
                    <div
                      key={art.artifact_id}
                      style={{
                        padding: '8px 10px',
                        borderRadius: 8,
                        border: '1px solid var(--border-subtle)',
                        background: 'var(--bg-surface-subtle)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                        <span className="mono" style={{ fontSize: 11.5, fontWeight: 700 }}>
                          {art.title} (v{art.version})
                        </span>
                        <div style={{ display: 'flex', gap: 4 }}>
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => setExpandedArtId(open ? null : art.artifact_id)}
                          >
                            {open ? '收起' : '正文'}
                          </button>
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => void copyTextToClipboard(art.content)}
                            title="复制正文"
                          >
                            <Copy size={11} />
                          </button>
                        </div>
                      </div>
                      {open && (
                        <div
                          style={{
                            padding: 8,
                            borderRadius: 6,
                            background: 'var(--bg-input)',
                            maxHeight: 320,
                            overflowY: 'auto',
                          }}
                        >
                          {renderRichDeliverableContent(art.content)}
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </aside>
        )}
      </div>
    </div>
  );
}
