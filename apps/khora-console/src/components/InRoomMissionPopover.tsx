import { useEffect, useMemo, useState } from 'react';
import {
  ArrowUpRight,
  CheckCircle2,
  Clock,
  FileCode2,
  Pin,
  Play,
  RotateCcw,
  ShieldCheck,
  Sparkles,
  X,
} from 'lucide-react';
import type {
  CreateGoalBody,
  CreateSubtaskBody,
  GoalRecord,
  GoalWithSubtasks,
  NodeMeta,
  PhaseCode,
  Space,
  SubtaskRecord,
} from '../types';
import { getNodeDisplayProfile, PHASE_CODE_DICT, lookupEntry } from '../dictionary';
import { type AvatarBindingsMap, resolveAvatarSelection } from '../avatarPresets';
import { AvatarPortrait, getChibiPoseForNodeState } from './AvatarPicker';
import type { WorldArtifactItem } from '../worldSkins';
import type { PatchSubtaskBody, SubtaskProgressCheckpoint } from './TaskKanbanView';

export type InRoomMissionModalState =
  | { kind: 'subtask'; subtaskId: string }
  | { kind: 'goal_draft'; goalId: string }
  | { kind: 'composer' }
  | null;

interface InRoomMissionPopoverProps {
  modal: InRoomMissionModalState;
  onClose: () => void;
  goals: GoalWithSubtasks[];
  nodes: NodeMeta[];
  spaces: Space[];
  avatarBindings: AvatarBindingsMap;
  activePhaseByNode: Record<string, PhaseCode | undefined>;
  worldArtifacts: WorldArtifactItem[];
  subtaskProgressMap: Record<string, SubtaskProgressCheckpoint>;
  onPatchSubtask?: (subtaskId: string, patch: PatchSubtaskBody) => Promise<void>;
  onLaunchUnattendedMission?: (input: {
    goal: CreateGoalBody;
    initialSubtask?: CreateSubtaskBody;
    autoPlan?: boolean;
  }) => Promise<void>;
  onAdvanceGoal?: (goalId: string) => Promise<void>;
  onPlanGoal?: (goalId: string) => Promise<void>;
  onExpandKanban?: (subtaskId?: string | null) => void;
}

function getStatusBadgeMeta(status: number): {
  label: string;
  color: string;
  bg: string;
} {
  switch (status) {
    case 2:
      return { label: 'AI 执行中', color: '#0284c7', bg: 'rgba(14,165,233,0.14)' };
    case 3:
      return { label: '独立验收中', color: '#7c3aed', bg: 'rgba(139,92,246,0.14)' };
    case 4:
      return { label: '已交付完成', color: '#059669', bg: 'rgba(16,185,129,0.14)' };
    case 5:
      return { label: '需人工介入', color: '#e11d48', bg: 'rgba(244,63,94,0.14)' };
    case 1:
      return { label: '待认领', color: '#d97706', bg: 'rgba(245,158,11,0.14)' };
    default:
      return { label: '排队中', color: '#64748b', bg: 'rgba(100,116,139,0.14)' };
  }
}

export function InRoomMissionPopover({
  modal,
  onClose,
  goals,
  nodes,
  spaces,
  avatarBindings,
  activePhaseByNode,
  worldArtifacts,
  subtaskProgressMap,
  onPatchSubtask,
  onLaunchUnattendedMission,
  onAdvanceGoal,
  onPlanGoal,
  onExpandKanban,
}: InRoomMissionPopoverProps) {
  const activeNodes = useMemo(
    () => nodes.filter((n) => n.lifecycle_state !== 6),
    [nodes],
  );

  // Locate selected subtask / goal
  const resolved = useMemo<{
    goal: GoalRecord;
    subtask?: SubtaskRecord;
  } | null>(() => {
    if (!modal || modal.kind === 'composer') return null;
    if (modal.kind === 'goal_draft') {
      const b = goals.find((g) => g.goal.goal_id === modal.goalId);
      return b ? { goal: b.goal } : null;
    }
    for (const b of goals) {
      const st = b.subtasks.find((s) => s.subtask_id === modal.subtaskId);
      if (st) return { goal: b.goal, subtask: st };
    }
    return null;
  }, [goals, modal]);

  const progress = resolved?.subtask
    ? subtaskProgressMap[resolved.subtask.subtask_id]
    : undefined;

  const currentPct = useMemo(() => {
    if (!resolved?.subtask) return 0;
    if (resolved.subtask.status === 4) return 100;
    if (typeof progress?.progress_pct === 'number') return progress.progress_pct;
    if (resolved.subtask.status === 3) return 88;
    if (resolved.subtask.status === 2) return 45;
    if (resolved.subtask.status === 1) return 10;
    return 0;
  }, [progress, resolved]);

  const [pctDraft, setPctDraft] = useState<number>(currentPct);
  const [noteDraft, setNoteDraft] = useState<string>(progress?.stage_note ?? '');
  const [busy, setBusy] = useState(false);

  // Composer state
  const [objective, setObjective] = useState('');
  const [criteria, setCriteria] = useState('');
  const [spaceId, setSpaceId] = useState(spaces[0]?.space_id ?? 'sp_global');
  const [autoPlan, setAutoPlan] = useState(true);

  useEffect(() => {
    if (modal?.kind === 'subtask') {
      setPctDraft(currentPct);
      setNoteDraft(progress?.stage_note ?? '');
    } else if (modal?.kind === 'composer') {
      setObjective('');
      setCriteria('');
      setSpaceId(spaces[0]?.space_id ?? 'sp_global');
      setAutoPlan(true);
    }
  }, [modal, currentPct, progress?.stage_note, spaces]);

  if (!modal) return null;

  const getDisplayName = (nodeId: string): string => {
    const n = nodes.find((x) => x.node_id === nodeId);
    return (
      avatarBindings[nodeId]?.display_name ||
      getNodeDisplayProfile(nodeId, n?.core_payload.essence).shortName ||
      nodeId
    );
  };

  // ==================== Composer Mode (`+ 贴任务`) ====================
  if (modal.kind === 'composer') {
    const handleSubmitComposer = async (e: React.FormEvent) => {
      e.preventDefault();
      const obj = objective.trim();
      if (!obj || !onLaunchUnattendedMission) return;
      setBusy(true);
      try {
        await onLaunchUnattendedMission({
          goal: {
            space_id: spaceId,
            objective: obj,
            acceptance_criteria: criteria.trim() || undefined,
          },
          autoPlan,
        });
        onClose();
      } finally {
        setBusy(false);
      }
    };

    return (
      <div
        className="inroom-modal-backdrop"
        onPointerDown={(e) => e.stopPropagation()}
        onWheel={(e) => e.stopPropagation()}
        onClick={onClose}
      >
        <form
          className="inroom-mission-card is-composer"
          onClick={(e) => e.stopPropagation()}
          onSubmit={(e) => void handleSubmitComposer(e)}
        >
          <span className="inroom-card-tack" style={{ background: '#0284c7' }} />
          <div className="inroom-card-head">
            <div className="inroom-card-head-left">
              <Pin size={14} style={{ color: '#0284c7' }} />
              <strong>在展板上贴一条新任务公告</strong>
            </div>
            <button type="button" className="inroom-icon-close" onClick={onClose} aria-label="关闭">
              <X size={14} />
            </button>
          </div>

          <div className="inroom-card-sub">
            提交后将立即上墙至 1F「任务公告展板」，并由大楼内的 AI 自动拆解与认领执行
          </div>

          <label className="field-label" style={{ marginTop: 4 }}>
            <span>任务目标（一句话描述要交付的结果）</span>
            <textarea
              className="input"
              rows={2}
              autoFocus
              value={objective}
              onChange={(e) => setObjective(e.target.value)}
              placeholder="例如：审查鉴权中间件边界条件并沉淀一份共享验收文档"
              required
            />
          </label>

          <label className="field-label">
            <span>验收标准（可选）</span>
            <input
              type="text"
              className="input"
              value={criteria}
              onChange={(e) => setCriteria(e.target.value)}
              placeholder="例如：单测全绿 + 独立 AI 同行复核通过"
            />
          </label>

          <div className="inroom-composer-row">
            <label className="inroom-check-label">
              <input
                type="checkbox"
                checked={autoPlan}
                onChange={(e) => setAutoPlan(e.target.checked)}
              />
              <span>自动拆解子任务 DAG 并上墙</span>
            </label>
            <select
              className="select mono"
              style={{ width: 'auto', fontSize: 11 }}
              value={spaceId}
              onChange={(e) => setSpaceId(e.target.value)}
            >
              {spaces.map((sp) => (
                <option key={sp.space_id} value={sp.space_id}>
                  {sp.space_id}
                </option>
              ))}
            </select>
          </div>

          <div className="inroom-card-actions">
            <button type="button" className="btn btn-sm" onClick={onClose}>
              取消
            </button>
            <button
              type="submit"
              className="btn btn-sm btn-primary"
              disabled={busy || !objective.trim()}
            >
              <Sparkles size={12} />
              <span>{busy ? '上墙拆解中...' : '立即贴上展板'}</span>
            </button>
          </div>
        </form>
      </div>
    );
  }

  if (!resolved) return null;

  // ==================== Unsplit Goal Draft Mode ====================
  if (modal.kind === 'goal_draft' || !resolved.subtask) {
    const g = resolved.goal;
    return (
      <div
        className="inroom-modal-backdrop"
        onPointerDown={(e) => e.stopPropagation()}
        onWheel={(e) => e.stopPropagation()}
        onClick={onClose}
      >
        <div className="inroom-mission-card" onClick={(e) => e.stopPropagation()}>
          <span className="inroom-card-tack" style={{ background: '#f59e0b' }} />
          <div className="inroom-card-head">
            <div className="inroom-card-head-left">
              <span
                className="inroom-status-pill"
                style={{ color: '#d97706', background: 'rgba(245,158,11,0.14)' }}
              >
                <Sparkles size={11} />
                新公告 · 待拆解
              </span>
              <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                {g.goal_id}
              </span>
            </div>
            <button type="button" className="inroom-icon-close" onClick={onClose} aria-label="关闭">
              <X size={14} />
            </button>
          </div>

          <div className="inroom-task-title">{g.objective}</div>
          {g.acceptance_criteria && (
            <div className="inroom-task-criteria">验收标准：{g.acceptance_criteria}</div>
          )}

          <div className="inroom-card-actions">
            {onPlanGoal && (
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={busy}
                onClick={async () => {
                  setBusy(true);
                  try {
                    await onPlanGoal(g.goal_id);
                    onClose();
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                <Sparkles size={12} />
                <span>{busy ? '拆解中...' : '一键拆解子任务'}</span>
              </button>
            )}
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => {
                onClose();
                onExpandKanban?.(null);
              }}
            >
              <span>展开完整看板</span>
              <ArrowUpRight size={12} />
            </button>
          </div>
        </div>
      </div>
    );
  }

  // ==================== Interactive Subtask Notice Inspector ====================
  const st = resolved.subtask;
  const g = resolved.goal;
  const badge = getStatusBadgeMeta(st.status);
  const matchedArtifacts = worldArtifacts.filter((a) => {
    if (a.goal_id && a.goal_id === g.goal_id) return true;
    if (st.result_summary && st.result_summary.includes(a.artifact_id)) return true;
    if (st.content.includes(a.artifact_id)) return true;
    return false;
  });

  const handleAssignOwner = async (ownerId: string) => {
    if (!onPatchSubtask) return;
    setBusy(true);
    try {
      await onPatchSubtask(st.subtask_id, { owner_node_id: ownerId });
    } finally {
      setBusy(false);
    }
  };

  const handleAssignVerifier = async (verifierId: string) => {
    if (!onPatchSubtask) return;
    setBusy(true);
    try {
      await onPatchSubtask(st.subtask_id, { verifier_node_id: verifierId });
    } finally {
      setBusy(false);
    }
  };

  const handleSaveProgress = async () => {
    if (!onPatchSubtask) return;
    setBusy(true);
    try {
      await onPatchSubtask(st.subtask_id, {
        progress_pct: pctDraft,
        stage_note: noteDraft.trim() || undefined,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="inroom-modal-backdrop"
      onPointerDown={(e) => e.stopPropagation()}
      onWheel={(e) => e.stopPropagation()}
      onClick={onClose}
    >
      <div className="inroom-mission-card" onClick={(e) => e.stopPropagation()}>
        <span className="inroom-card-tack" style={{ background: badge.color }} />

        <div className="inroom-card-head">
          <div className="inroom-card-head-left">
            <span
              className="inroom-status-pill"
              style={{ color: badge.color, background: badge.bg }}
            >
              {st.status === 4 ? (
                <CheckCircle2 size={11} />
              ) : st.status === 3 ? (
                <ShieldCheck size={11} />
              ) : (
                <Clock size={11} />
              )}
              <span>{badge.label}</span>
            </span>
            <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
              {st.subtask_id}
            </span>
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => {
                onClose();
                onExpandKanban?.(st.subtask_id);
              }}
              title="在全屏任务看板中展开完整视图"
            >
              <span>全屏看板</span>
              <ArrowUpRight size={11} />
            </button>
            <button type="button" className="inroom-icon-close" onClick={onClose} aria-label="关闭">
              <X size={14} />
            </button>
          </div>
        </div>

        <div className="inroom-goal-crumb">🎯 {g.objective}</div>
        <div className="inroom-task-title">{st.content}</div>

        {/* Direct In-Room Owner Reassignment Bar */}
        <div className="inroom-section">
          <div className="inroom-section-label">
            <span>认领 / 执行 AI（点击头像直接改派）</span>
            {st.owner_node_id && activePhaseByNode[st.owner_node_id] !== undefined && (
              <span className="inroom-live-phase">
                ● {lookupEntry(PHASE_CODE_DICT, activePhaseByNode[st.owner_node_id]!).label}
              </span>
            )}
          </div>
          <div className="inroom-agent-chips">
            {activeNodes.map((n) => {
              const isOwner = st.owner_node_id === n.node_id;
              const av = resolveAvatarSelection(null, avatarBindings, n.node_id);
              const pose = getChibiPoseForNodeState(
                n.lifecycle_state,
                activePhaseByNode[n.node_id],
              );
              const label = getDisplayName(n.node_id);
              return (
                <button
                  key={n.node_id}
                  type="button"
                  disabled={busy}
                  className={`inroom-agent-chip ${isOwner ? 'is-active' : ''}`}
                  onClick={() => void handleAssignOwner(n.node_id)}
                  title={`指派 ${label} (${n.node_id}) 执行此任务`}
                >
                  <AvatarPortrait
                    presetId={av.presetId}
                    customUrl={av.customUrl}
                    alt={label}
                    size={18}
                    pose={pose}
                  />
                  <span>{label}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Independent Peer Verifier Selector */}
        <div className="inroom-section">
          <div className="inroom-section-label">
            <span>🛡️ 独立复核 AI（防自审交叉验收）</span>
          </div>
          <div className="inroom-agent-chips">
            {activeNodes
              .filter((n) => n.node_id !== st.owner_node_id)
              .map((n) => {
                const isVer = st.verifier_node_id === n.node_id;
                const label = getDisplayName(n.node_id);
                return (
                  <button
                    key={n.node_id}
                    type="button"
                    disabled={busy}
                    className={`inroom-agent-chip is-verifier ${isVer ? 'is-active' : ''}`}
                    onClick={() => void handleAssignVerifier(n.node_id)}
                  >
                    <span>🛡️ {label}</span>
                  </button>
                );
              })}
          </div>
        </div>

        {/* Live Progress Slider + Stage Note Checkpoint */}
        <div className="inroom-section">
          <div className="inroom-section-label">
            <span>实时推进进度</span>
            <span className="mono" style={{ fontWeight: 700, color: badge.color }}>
              {pctDraft}%
            </span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            step={5}
            value={pctDraft}
            onChange={(e) => setPctDraft(Number(e.target.value))}
            style={{ width: '100%', accentColor: badge.color }}
          />
          <div style={{ display: 'flex', gap: 6, marginTop: 4 }}>
            <input
              type="text"
              className="input"
              style={{ flex: 1, fontSize: 11.5, padding: '5px 8px' }}
              value={noteDraft}
              onChange={(e) => setNoteDraft(e.target.value)}
              placeholder="填写当前阶段进展或人工批注..."
            />
            <button
              type="button"
              className="btn btn-xs btn-primary"
              disabled={busy || !onPatchSubtask}
              onClick={() => void handleSaveProgress()}
            >
              更新进度
            </button>
          </div>
        </div>

        {st.result_summary && (
          <div className="inroom-task-criteria">交付摘要：{st.result_summary}</div>
        )}

        {matchedArtifacts.length > 0 && (
          <div className="inroom-artifacts-row">
            {matchedArtifacts.slice(0, 3).map((art) => (
              <span key={art.artifact_id} className="inroom-art-pill mono">
                <FileCode2 size={11} />
                <span>{art.artifact_id}</span>
                <span>v{art.version}</span>
              </span>
            ))}
          </div>
        )}

        {/* Footer Quick Engine Controls */}
        <div className="inroom-card-actions">
          {st.status !== 1 && onPatchSubtask && (
            <button
              type="button"
              className="btn btn-xs"
              disabled={busy}
              onClick={async () => {
                setBusy(true);
                try {
                  await onPatchSubtask(st.subtask_id, { reset_to_ready: true });
                } finally {
                  setBusy(false);
                }
              }}
            >
              <RotateCcw size={11} />
              <span>重置为待认领</span>
            </button>
          )}
          {onAdvanceGoal && (
            <button
              type="button"
              className="btn btn-xs"
              disabled={busy}
              onClick={async () => {
                setBusy(true);
                try {
                  await onAdvanceGoal(g.goal_id);
                } finally {
                  setBusy(false);
                }
              }}
            >
              <Play size={11} />
              <span>立即推进目标</span>
            </button>
          )}
          <button type="button" className="btn btn-xs" onClick={onClose} style={{ marginLeft: 'auto' }}>
            完成
          </button>
        </div>
      </div>
    </div>
  );
}
