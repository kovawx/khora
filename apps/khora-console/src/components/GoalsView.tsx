import { useEffect, useMemo, useState } from 'react';
import {
  Activity,
  AlertTriangle,
  BarChart3,
  CheckCircle2,
  Copy,
  Download,
  FileCode2,
  GitBranch,
  Pause,
  Play,
  Plus,
  RefreshCw,
  ShieldCheck,
  SkipBack,
  SkipForward,
  Sparkles,
  Target,
  Trash2,
} from 'lucide-react';
import type {
  ConsoleMode,
  CreateGoalBody,
  CreateSubtaskBody,
  DistillMemoryReq,
  GoalWithSubtasks,
  MemoryCard,
  NodeMeta,
  Space,
} from '../types';
import {
  GOAL_STATUS_DICT,
  SUBTASK_STATUS_DICT,
  formatCodeLabel,
  lookupEntry,
} from '../dictionary';
import {
  formatDigestHighlightKindLabel,
  formatDigestHighlightSummary,
  type WorldArtifactItem,
  type WorldDigestSnapshot,
} from '../worldSkins';
import { KhoraRestClient } from '../khoraClient';
import { copyTextToClipboard } from '../clipboard';

interface GoalsViewProps {
  mode: ConsoleMode;
  hubUrl?: string;
  token?: string;
  goals: GoalWithSubtasks[];
  nodes: NodeMeta[];
  spaces: Space[];
  memoryCards: MemoryCard[];
  showRawCodes: boolean;
  worldDigest?: WorldDigestSnapshot | null;
  onRefreshWorldDigest?: (hours?: number) => Promise<void>;
  onSetNodeBudgetOverride?: (nodeId: string, bypassed: boolean) => Promise<void>;
  worldArtifacts?: WorldArtifactItem[];
  onDeleteArtifact?: (artifactId: string) => Promise<void>;
  onRefreshGoals: () => Promise<void>;
  onCreateGoal: (body: CreateGoalBody) => Promise<void>;
  onLaunchUnattendedMission?: (input: {
    goal: CreateGoalBody;
    initialSubtask?: CreateSubtaskBody;
    autoPlan?: boolean;
  }) => Promise<void>;
  onPlanGoal?: (goalId: string) => Promise<void>;
  scheduledTasks?: import('../types').ScheduledTask[];
  onCreateRecurringGoal?: (input: {
    space_id: string;
    objective: string;
    acceptance_criteria?: string;
    repeat_interval_sec: number;
    owner_node_id?: string;
  }) => Promise<void>;
  onPatchSchedule?: (
    taskId: string,
    body: import('../types').PatchScheduledTaskBody,
  ) => Promise<void>;
  onCancelSchedule?: (taskId: string) => Promise<void>;
  onAddSubtask: (goalId: string, body: CreateSubtaskBody) => Promise<void>;
  onAdvanceGoal: (goalId: string) => Promise<void>;
  onDistillKnowledge: (req: DistillMemoryReq) => Promise<void>;
}

export function GoalsView({
  mode,
  hubUrl,
  token,
  goals,
  nodes,
  spaces,
  memoryCards,
  showRawCodes,
  worldDigest = null,
  onRefreshWorldDigest,
  onSetNodeBudgetOverride,
  worldArtifacts = [],
  onDeleteArtifact,
  onRefreshGoals,
  onCreateGoal,
  onLaunchUnattendedMission,
  onPlanGoal,
  scheduledTasks = [],
  onCreateRecurringGoal,
  onPatchSchedule,
  onCancelSchedule,
  onAddSubtask,
  onAdvanceGoal,
  onDistillKnowledge,
}: GoalsViewProps) {
  const defaultSpaceId = spaces[0]?.space_id ?? 'sp_global';
  const activeNodes = nodes.filter((n) => n.lifecycle_state !== 6);

  const [viewTab, setViewTab] = useState<'missions' | 'artifacts' | 'digest'>('missions');
  const [expandedArtifactId, setExpandedArtifactId] = useState<string | null>(null);
  const [digestHours, setDigestHours] = useState<number>(24);
  const [digestBusy, setDigestBusy] = useState(false);
  const [editingRecTaskId, setEditingRecTaskId] = useState<string | null>(null);
  const [editRecObj, setEditRecObj] = useState('');
  const [editRecCriteria, setEditRecCriteria] = useState('');
  const [editRecBusy, setEditRecBusy] = useState(false);

  // Replay Timeline & Retrospective Export state
  const [replayKindFilter, setReplayKindFilter] = useState<string>('all');
  const [replayActorFilter, setReplayActorFilter] = useState<string>('all');
  const [replayIndex, setReplayIndex] = useState<number>(0);
  const [replayPlaying, setReplayPlaying] = useState<boolean>(false);
  const [exportCopied, setExportCopied] = useState<boolean>(false);
  const [subtaskActionBusy, setSubtaskActionBusy] = useState<string | null>(null);
  const [subtaskActionMsg, setSubtaskActionMsg] = useState<string | null>(null);
  const [directiveBySubtask, setDirectiveBySubtask] = useState<Record<string, string>>({});

  const handleSubtaskRetry = async (subtaskId: string) => {
    if (!hubUrl || !token) return;
    setSubtaskActionBusy(subtaskId);
    setSubtaskActionMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      await client.retryFailedSubtask(subtaskId, 1, 'Admin granted +1 retry from Console');
      setSubtaskActionMsg(`已为子任务 ${subtaskId} 增加 +1 次重试并重新入队调度。`);
      await onRefreshGoals();
    } catch (err) {
      setSubtaskActionMsg(err instanceof Error ? `重试失败：${err.message}` : '重试失败');
    } finally {
      setSubtaskActionBusy(null);
    }
  };

  const handleSubtaskContinueDecision = async (subtaskId: string, extraRounds = 2) => {
    if (!hubUrl || !token) return;
    setSubtaskActionBusy(subtaskId);
    setSubtaskActionMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const directive = (directiveBySubtask[subtaskId] ?? '').trim();
      await client.continueSubtaskDecision(subtaskId, extraRounds, directive || undefined);
      setSubtaskActionMsg(
        directive
          ? `已为子任务 ${subtaskId} 追加 +${extraRounds} 轮评审额度并注入拍板意见，已重新调度。`
          : `已为子任务 ${subtaskId} 追加 +${extraRounds} 轮评审额度并重新调度。`,
      );
      setDirectiveBySubtask((prev) => ({ ...prev, [subtaskId]: '' }));
      await onRefreshGoals();
    } catch (err) {
      setSubtaskActionMsg(err instanceof Error ? `续跑失败：${err.message}` : '续跑失败');
    } finally {
      setSubtaskActionBusy(null);
    }
  };

  const handleSubtaskDropDecision = async (subtaskId: string) => {
    if (!hubUrl || !token) return;
    setSubtaskActionBusy(subtaskId);
    setSubtaskActionMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const reason = (directiveBySubtask[subtaskId] ?? '').trim() || 'Stopped by human decision in Console';
      await client.dropSubtaskDecision(subtaskId, reason);
      setSubtaskActionMsg(`已人工止损并终止子任务 ${subtaskId}。`);
      await onRefreshGoals();
    } catch (err) {
      setSubtaskActionMsg(err instanceof Error ? `终止失败：${err.message}` : '终止失败');
    } finally {
      setSubtaskActionBusy(null);
    }
  };

  const handleSubtaskAcceptOverride = async (subtaskId: string) => {
    if (!hubUrl || !token) return;
    setSubtaskActionBusy(subtaskId);
    setSubtaskActionMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      await client.acceptSubtaskOverride(
        subtaskId,
        'Admin accepted current deliverable and unblocked downstream DAG',
      );
      setSubtaskActionMsg(`已采纳子任务 ${subtaskId} 当前成果并标记通过，下游依赖任务已解锁。`);
      await onRefreshGoals();
    } catch (err) {
      setSubtaskActionMsg(err instanceof Error ? `放行失败：${err.message}` : '放行失败');
    } finally {
      setSubtaskActionBusy(null);
    }
  };

  const [selectedGoalId, setSelectedGoalId] = useState<string>(goals[0]?.goal.goal_id ?? '');
  const [refreshing, setRefreshing] = useState(false);

  // Create Goal / 1-click Unattended Mission form
  const [goalSpaceId, setGoalSpaceId] = useState(defaultSpaceId);
  const [goalObjective, setGoalObjective] = useState('');
  const [goalCriteria, setGoalCriteria] = useState('');
  const [goalMaxRetries, setGoalMaxRetries] = useState(2);
  const [quickExecOwner, setQuickExecOwner] = useState(activeNodes[0]?.node_id ?? '');
  const [quickExecVerifier, setQuickExecVerifier] = useState(activeNodes[1]?.node_id ?? '');
  const [quickSubtaskPrompt, setQuickSubtaskPrompt] = useState('');
  const [creatingGoal, setCreatingGoal] = useState(false);

  // Recurring unattended Goal schedule form
  const [recObjective, setRecObjective] = useState('');
  const [recCriteria, setRecCriteria] = useState('');
  const [recIntervalSec, setRecIntervalSec] = useState<number>(86400);
  const [recBusy, setRecBusy] = useState(false);

  useEffect(() => {
    if (viewTab === 'digest' && onRefreshWorldDigest) {
      setDigestBusy(true);
      void onRefreshWorldDigest(digestHours).finally(() => setDigestBusy(false));
    }
  }, [viewTab, digestHours, onRefreshWorldDigest]);

  // Chronological (oldest -> newest) filtered replay events for the Replay Timeline
  const replayActors = useMemo(() => {
    const set = new Set<string>();
    for (const h of worldDigest?.recent_highlights ?? []) {
      if (h.actor_id) set.add(h.actor_id);
    }
    return Array.from(set).sort();
  }, [worldDigest]);

  const replayEvents = useMemo(() => {
    const raw = [...(worldDigest?.recent_highlights ?? [])].sort((a, b) => a.ts - b.ts);
    return raw.filter((h) => {
      if (replayKindFilter !== 'all' && h.kind !== replayKindFilter) return false;
      if (replayActorFilter !== 'all' && h.actor_id !== replayActorFilter) return false;
      return true;
    });
  }, [worldDigest, replayKindFilter, replayActorFilter]);

  useEffect(() => {
    if (replayEvents.length === 0) {
      setReplayIndex(0);
      setReplayPlaying(false);
    } else if (replayIndex >= replayEvents.length) {
      setReplayIndex(replayEvents.length - 1);
    }
  }, [replayEvents.length, replayIndex]);

  useEffect(() => {
    if (!replayPlaying || replayEvents.length <= 1) return;
    const timer = window.setInterval(() => {
      setReplayIndex((prev) => {
        if (prev >= replayEvents.length - 1) {
          setReplayPlaying(false);
          return prev;
        }
        return prev + 1;
      });
    }, 1400);
    return () => window.clearInterval(timer);
  }, [replayPlaying, replayEvents.length]);

  const buildRetrospectiveMarkdown = (): string => {
    const nowIso = new Date().toISOString();
    const lines: string[] = [];
    lines.push(`# Khora 无人值守复盘报告`);
    lines.push('');
    lines.push(`- 导出时间：\`${nowIso}\``);
    lines.push(`- 统计窗口：近 \`${worldDigest?.window_hours ?? digestHours}\` 小时`);
    if (worldDigest) {
      lines.push(
        `- 自治守卫状态：\`${worldDigest.autonomy_paused ? 'PAUSED' : 'RUNNING'}\``,
      );
      lines.push('');
      lines.push(`## 1. 核心指标`);
      lines.push(
        `- 目标进度：进行中 **${worldDigest.goals.active}** / 已完成 **${worldDigest.goals.completed}** / 失败 **${worldDigest.goals.failed}**`,
      );
      lines.push(
        `- 本地消耗：**${worldDigest.consumption.total_spent_tokens.toLocaleString()}** tokens（缓存读出 ${worldDigest.consumption.total_cached_tokens.toLocaleString()} · ${worldDigest.consumption.total_turns} 回合 · 估算 **$${worldDigest.consumption.total_cost_usd.toFixed(4)}**）`,
      );
      lines.push(
        `- 经验 Playbooks：**${worldDigest.skills.total}** 条（已验证 ${worldDigest.skills.verified} · 待修订 ${worldDigest.skills.needs_review}）`,
      );
      lines.push(
        `- 共享产物与世界变更：产物 **${worldDigest.stats.artifacts ?? worldArtifacts.length}** 份 · 物件变更 **${worldDigest.stats.object_mutations}** 次 · 人设演化 **${worldDigest.stats.evolutions}** 次`,
      );
      lines.push('');
      lines.push(`## 2. 各节点本地消耗账本`);
      lines.push(
        `| 节点 | 回合 | 新增输入 | 缓存读出 (命中率) | 输出 | 窗口估算成本 (USD) | 今日预算占用 |`,
      );
      lines.push(`| :--- | :---: | ---: | ---: | ---: | ---: | ---: |`);
      for (const row of worldDigest.consumption.by_node) {
        const capLabel = row.token_budget_daily > 0 ? row.token_budget_daily.toLocaleString() : '∞';
        lines.push(
          `| \`${row.node_id}\` | ${row.turns} | ${row.in_tokens.toLocaleString()} | ${row.cached_in_tokens.toLocaleString()} (${row.cache_hit_pct}%) | ${row.out_tokens.toLocaleString()} | $${row.estimated_cost_usd.toFixed(4)} | ${row.daily_spent_tokens.toLocaleString()} / ${capLabel} (${row.budget_pct}%) |`,
        );
      }
    }
    if (goals.length > 0) {
      lines.push('');
      lines.push(`## 3. 目标与子任务 DAG`);
      for (const bundle of goals) {
        const st = lookupEntry(GOAL_STATUS_DICT, bundle.goal.status, '目标');
        lines.push(`### [${st.label}] ${bundle.goal.objective} (\`${bundle.goal.goal_id}\`)`);
        if (bundle.goal.acceptance_criteria) {
          lines.push(`- 验收标准：${bundle.goal.acceptance_criteria}`);
        }
        if (bundle.goal.distilled_card_id) {
          lines.push(`- 结项蒸馏记忆卡：\`${bundle.goal.distilled_card_id}\``);
        }
        for (const sub of bundle.subtasks) {
          const sb = lookupEntry(SUBTASK_STATUS_DICT, sub.status, '子任务');
          lines.push(
            `- [${sb.label}] \`${sub.subtask_id}\` (owner=${sub.owner_node_id ?? 'auto'}, verifier=${sub.verifier_node_id ?? 'none'}): ${sub.content.replace(/\n/g, ' ')}`,
          );
          if (sub.last_feedback) {
            lines.push(`  - 验收反馈：${sub.last_feedback}`);
          }
        }
      }
    }
    if (worldArtifacts.length > 0) {
      lines.push('');
      lines.push(`## 4. 跨机共享产物交付架`);
      for (const art of worldArtifacts) {
        lines.push(
          `- **${art.title}** (\`${art.artifact_id}\`, v${art.version}, ${art.size_bytes} B, by \`${art.author_node_id ?? '-'}\`, hash=\`${art.content_hash ?? '-'}\`)`,
        );
      }
    }
    if ((worldDigest?.skills.items?.length ?? 0) > 0) {
      lines.push('');
      lines.push(`## 5. Playbooks 胜率清单`);
      for (const sk of worldDigest?.skills.items ?? []) {
        const wr = typeof sk.win_rate === 'number' ? `${Math.round(sk.win_rate * 100)}%` : '-';
        lines.push(
          `- [${sk.status ?? 'active'}] **${sk.title}** (\`${sk.skill_id}\`, by \`${sk.author_node_id ?? '-'}\`, 胜率 ${wr}, 召回 ${sk.recalled_count ?? 0})`,
        );
      }
    }
    if (replayEvents.length > 0) {
      lines.push('');
      lines.push(`## 6. 因果事件时间轴（共 ${replayEvents.length} 条）`);
      for (const ev of replayEvents) {
        const tsStr = new Date(ev.ts * 1000).toLocaleString();
        lines.push(
          `- \`${tsStr}\` [${formatDigestHighlightKindLabel(ev.kind)}] **${formatDigestHighlightSummary(ev)}**${ev.detail ? ` — ${ev.detail}` : ''}`,
        );
      }
    }
    lines.push('');
    return lines.join('\n');
  };

  const handleDownloadRetrospective = () => {
    const md = buildRetrospectiveMarkdown();
    const blob = new Blob([md], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const d = new Date();
    const pad = (n: number) => String(n).padStart(2, '0');
    const fname = `khora-retrospective-${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}.md`;
    const a = document.createElement('a');
    a.href = url;
    a.download = fname;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  };

  const handleCopyRetrospective = async () => {
    const ok = await copyTextToClipboard(buildRetrospectiveMarkdown());
    if (!ok) return;
    setExportCopied(true);
    window.setTimeout(() => setExportCopied(false), 1800);
  };

  // Add Subtask form
  const [stOwner, setStOwner] = useState(activeNodes[0]?.node_id ?? '');
  const [stVerifier, setStVerifier] = useState(activeNodes[1]?.node_id ?? '');
  const [stDeps, setStDeps] = useState<string[]>([]);
  const [stContent, setStContent] = useState('');
  const [addingSubtask, setAddingSubtask] = useState(false);

  // Long-Term Knowledge Distillation form
  const [distillSpaceId, setDistillSpaceId] = useState(defaultSpaceId);
  const [promoteGlobal, setPromoteGlobal] = useState(true);
  const [distilling, setDistilling] = useState(false);

  const selectedBundle =
    goals.find((g) => g.goal.goal_id === selectedGoalId) ?? goals[0] ?? null;

  const distilledCards = memoryCards.filter((c) => c.entity_ids.includes('distilled'));

  const handleRefresh = async () => {
    setRefreshing(true);
    try {
      await onRefreshGoals();
    } finally {
      setRefreshing(false);
    }
  };

  const handleSubmitGoal = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!goalObjective.trim()) return;
    setCreatingGoal(true);
    try {
      const goalBody: CreateGoalBody = {
        space_id: goalSpaceId,
        objective: goalObjective.trim(),
        acceptance_criteria: goalCriteria.trim() || undefined,
        max_retries: Math.max(0, Math.min(5, Number(goalMaxRetries) || 0)),
      };
      if (onLaunchUnattendedMission && quickSubtaskPrompt.trim()) {
        await onLaunchUnattendedMission({
          goal: goalBody,
          initialSubtask: {
            owner_node_id: quickExecOwner || undefined,
            verifier_node_id:
              quickExecVerifier && quickExecVerifier !== quickExecOwner
                ? quickExecVerifier
                : undefined,
            content: quickSubtaskPrompt.trim(),
            max_retries: goalBody.max_retries,
          },
        });
        setQuickSubtaskPrompt('');
      } else {
        await onCreateGoal(goalBody);
      }
      setGoalObjective('');
      setGoalCriteria('');
    } finally {
      setCreatingGoal(false);
    }
  };

  const handleSubmitSubtask = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!selectedBundle || !stContent.trim()) return;
    setAddingSubtask(true);
    try {
      await onAddSubtask(selectedBundle.goal.goal_id, {
        owner_node_id: stOwner || undefined,
        verifier_node_id: stVerifier && stVerifier !== stOwner ? stVerifier : undefined,
        depends_on: stDeps,
        content: stContent.trim(),
        max_retries: selectedBundle.goal.max_retries,
      });
      setStContent('');
      setStDeps([]);
    } finally {
      setAddingSubtask(false);
    }
  };

  const handleRunDistill = async () => {
    setDistilling(true);
    try {
      await onDistillKnowledge({
        space_id: distillSpaceId || undefined,
        promote_global: promoteGlobal,
      });
    } finally {
      setDistilling(false);
    }
  };

  const toggleDep = (subtaskId: string) => {
    setStDeps((prev) =>
      prev.includes(subtaskId) ? prev.filter((id) => id !== subtaskId) : [...prev, subtaskId],
    );
  };

  return (
    <div className="page-stack">
      {/* Top Official Center Switcher: Unattended Goals vs World Digest & Local Consumption */}
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 10,
          flexWrap: 'wrap',
        }}
      >
        <div className="pill-row">
          <button
            type="button"
            className={`filter-pill ${viewTab === 'missions' ? 'active' : ''}`}
            onClick={() => setViewTab('missions')}
          >
            <Target size={12} style={{ marginRight: 4 }} />
            🎯 无人值守目标 ({goals.filter((g) => g.goal.status === 0).length} 进行中)
          </button>
          <button
            type="button"
            className={`filter-pill ${viewTab === 'artifacts' ? 'active' : ''}`}
            onClick={() => setViewTab('artifacts')}
          >
            <FileCode2 size={12} style={{ marginRight: 4 }} />
            📦 产物交付架 ({worldArtifacts.length})
          </button>
          <button
            type="button"
            className={`filter-pill ${viewTab === 'digest' ? 'active' : ''}`}
            onClick={() => setViewTab('digest')}
          >
            <BarChart3 size={12} style={{ marginRight: 4 }} />
            📊 世界简报 & 本地消耗
          </button>
        </div>

        {viewTab === 'digest' && onRefreshWorldDigest && (
          <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
            {[6, 24, 72, 168].map((h) => (
              <button
                key={h}
                type="button"
                className={`filter-pill ${digestHours === h ? 'active' : ''}`}
                onClick={() => setDigestHours(h)}
              >
                {h === 168 ? '近 7d' : `近 ${h}h`}
              </button>
            ))}
            <button
              type="button"
              className="btn btn-xs"
              disabled={digestBusy}
              onClick={() => {
                setDigestBusy(true);
                void onRefreshWorldDigest(digestHours).finally(() => setDigestBusy(false));
              }}
            >
              <RefreshCw size={11} />
              {digestBusy ? '汇总中...' : '刷新简报'}
            </button>
            {worldDigest && (
              <>
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => void handleCopyRetrospective()}
                  title="复制完整复盘报告 Markdown 到剪贴板"
                >
                  <Copy size={11} />
                  {exportCopied ? '已复制' : '复制复盘'}
                </button>
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  onClick={handleDownloadRetrospective}
                  title="下载完整复盘报告（目标/产物/消耗账本/时间轴）为 .md 文件"
                >
                  <Download size={11} />
                  导出复盘 (.md)
                </button>
              </>
            )}
          </div>
        )}
      </div>

      {viewTab === 'artifacts' ? (
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <FileCode2 size={16} color="var(--accent-cyan)" />
                📦 跨机共享产物交付架 (Shared Artifacts)
              </div>
              <div className="card-subtitle">
                不同机器上的异构 Agent 通过 khora_artifact_put / khora_artifact_get 交换版本化代码、规范文档与验收报告
              </div>
            </div>
            <span className="badge tone-neutral mono">{worldArtifacts.length} artifacts</span>
          </div>

          {worldArtifacts.length === 0 ? (
            <div style={{ fontSize: 12.5, color: 'var(--text-muted)', padding: '10px 2px' }}>
              暂无已提交的版本化产物。员工执行无人值守目标时调用 <code>khora_artifact_put</code> 提交报告、代码补丁或配置清单后将实时出现在这里。
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              {worldArtifacts.map((art) => {
                const expanded = expandedArtifactId === art.artifact_id;
                return (
                  <div
                    key={art.artifact_id}
                    style={{
                      border: '1px solid var(--border-subtle)',
                      borderRadius: 10,
                      padding: '12px 14px',
                      background: 'var(--bg-surface-subtle)',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 8,
                    }}
                  >
                    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                        <strong style={{ fontSize: 13.5 }}>{art.title}</strong>
                        <span className="badge tone-cyan mono" style={{ fontSize: 10.5 }}>
                          v{art.version}
                        </span>
                        <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                          {art.mime_type || 'text/markdown'} · {art.size_bytes} B
                        </span>
                        {art.author_node_id && (
                          <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                            by {art.author_node_id}
                          </span>
                        )}
                        {art.goal_id && (
                          <span className="badge tone-violet mono" style={{ fontSize: 10.5 }}>
                            {art.goal_id}
                          </span>
                        )}
                      </div>
                      <div style={{ display: 'flex', gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() =>
                            setExpandedArtifactId(expanded ? null : art.artifact_id)
                          }
                        >
                          {expanded ? '收起正文' : '查看正文'}
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => void copyTextToClipboard(art.content)}
                          title="复制产物全文"
                        >
                          <Copy size={11} />
                        </button>
                        {onDeleteArtifact && (
                          <button
                            type="button"
                            className="btn btn-xs btn-rose"
                            onClick={() => void onDeleteArtifact(art.artifact_id)}
                            title="删除此产物"
                          >
                            <Trash2 size={11} />
                          </button>
                        )}
                      </div>
                    </div>
                    {!expanded && art.preview && (
                      <div style={{ fontSize: 12, color: 'var(--text-secondary)', whiteSpace: 'pre-wrap' }}>
                        {art.preview}
                      </div>
                    )}
                    {expanded && (
                      <pre
                        className="mono"
                        style={{
                          margin: 0,
                          padding: '10px 12px',
                          borderRadius: 8,
                          background: 'var(--bg-input)',
                          border: '1px solid var(--border-subtle)',
                          fontSize: 11.5,
                          whiteSpace: 'pre-wrap',
                          wordBreak: 'break-word',
                          maxHeight: 360,
                          overflowY: 'auto',
                        }}
                      >
                        {art.content}
                      </pre>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>
      ) : viewTab === 'digest' ? (
        <div className="page-stack">
          {!worldDigest ? (
            <section className="card">
              <div style={{ fontSize: 13, color: 'var(--text-muted)', padding: '12px 4px' }}>
                {mode === 'live'
                  ? '正在从引擎聚合 0-Token 因果简报与本地 Agent Token/费用消耗...'
                  : '连接云端引擎后即可查看真实的本地 Agent Token 消耗、费用估算与世界因果简报。'}
              </div>
            </section>
          ) : (
            <>
              {/* Executive Narrative Hero Card */}
              {(() => {
                const rows = worldDigest.consumption.by_node ?? [];
                const agentRows = rows.filter(
                  (r) => !((r as { is_system_service?: boolean }).is_system_service || r.node_id.startsWith('sys_')),
                );
                const sysRows = rows.filter(
                  (r) => Boolean((r as { is_system_service?: boolean }).is_system_service || r.node_id.startsWith('sys_')),
                );
                const sortedAgents = [...agentRows].sort((a, b) => b.turns - a.turns || b.spent_tokens - a.spent_tokens);
                const topAgent = sortedAgents[0];
                const topLabel = topAgent
                  ? ((topAgent as { display_name?: string | null }).display_name || topAgent.node_id)
                  : null;
                const activeAgentCnt = agentRows.filter((r) => r.turns > 0).length;
                const jevCalls = sysRows.reduce((acc, r) => acc + r.turns, 0);
                const jevTokens = sysRows.reduce((acc, r) => acc + r.spent_tokens, 0);
                const highlightCnt = worldDigest.recent_highlights?.length ?? 0;
                return (
                  <section
                    className="card"
                    style={{
                      background:
                        'linear-gradient(135deg, rgba(14,165,233,0.09) 0%, rgba(139,92,246,0.08) 100%)',
                      border: '1px solid rgba(56,189,248,0.3)',
                    }}
                  >
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        flexWrap: 'wrap',
                        gap: 8,
                        marginBottom: 8,
                      }}
                    >
                      <div style={{ fontWeight: 800, fontSize: 14 }}>
                        📰 过去 {worldDigest.window_hours} 小时 · 世界执行简报
                      </div>
                      <span
                        className={`badge ${worldDigest.autonomy_paused ? 'tone-amber' : 'tone-emerald'}`}
                        style={{ fontSize: 11 }}
                      >
                        {worldDigest.autonomy_paused ? '⏸ 自治已暂停' : '🟢 无人值守运行中'}
                      </span>
                    </div>
                    <div style={{ fontSize: 13, lineHeight: 1.7, color: 'var(--text-primary)' }}>
                      过去 <strong>{worldDigest.window_hours} 小时</strong>内，共有{' '}
                      <strong>{activeAgentCnt}</strong> 位角色保持活跃，累计完成{' '}
                      <strong>{worldDigest.consumption.total_turns}</strong> 轮执行、消耗{' '}
                      <strong>{worldDigest.consumption.total_spent_tokens.toLocaleString()}</strong> tokens
                      {worldDigest.consumption.total_cost_usd > 0
                        ? `（预估费用 $${worldDigest.consumption.total_cost_usd.toFixed(4)}）`
                        : ''}
                      {topLabel && topAgent.turns > 0
                        ? `；其中最活跃的是「${topLabel}」（${topAgent.turns} 回合）`
                        : ''}
                      。
                      {jevCalls > 0 && (
                        <>
                          {' '}
                          引擎决策大脑（JEV）共介入 <strong>{jevCalls}</strong> 次快速裁决（{jevTokens.toLocaleString()} tok）。
                        </>
                      )}{' '}
                      当前累计交付目标 <strong>{worldDigest.goals.completed}</strong> 个
                      {worldDigest.goals.active > 0 ? `（另有 ${worldDigest.goals.active} 个进行中）` : ''}
                      ，沉淀共享产物 <strong>{worldDigest.stats.artifacts ?? worldArtifacts.length}</strong> 份、人设演化{' '}
                      <strong>{worldDigest.stats.evolutions}</strong> 次、精选动态{' '}
                      <strong>{highlightCnt}</strong> 条。
                    </div>
                  </section>
                );
              })()}

              {/* 4 KPI Summary Cards */}
              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(170px, 1fr))',
                  gap: 10,
                }}
              >
                <div className="card" style={{ padding: '12px 14px' }}>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>🎯 无人值守目标</div>
                  <div style={{ fontSize: 22, fontWeight: 800, marginTop: 4 }} className="mono">
                    {worldDigest.goals.active} <span style={{ fontSize: 12, fontWeight: 500 }}>进行中</span>
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--accent-emerald)', marginTop: 2 }}>
                    已完成 {worldDigest.goals.completed} · 失败 {worldDigest.goals.failed}
                  </div>
                </div>
                <div className="card" style={{ padding: '12px 14px' }}>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                    ⚡ 本地消耗（近 {worldDigest.window_hours}h）
                  </div>
                  <div style={{ fontSize: 22, fontWeight: 800, marginTop: 4 }} className="mono">
                    {worldDigest.consumption.total_spent_tokens.toLocaleString()}
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', marginTop: 2 }} className="mono">
                    {worldDigest.consumption.total_turns} 回合
                    {worldDigest.consumption.total_cost_usd > 0
                      ? ` · ~$${worldDigest.consumption.total_cost_usd.toFixed(4)}`
                      : ' · 缓存 ' + worldDigest.consumption.total_cached_tokens.toLocaleString()}
                  </div>
                </div>
                <div className="card" style={{ padding: '12px 14px' }}>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>📘 技能 Playbooks</div>
                  <div style={{ fontSize: 22, fontWeight: 800, marginTop: 4 }} className="mono">
                    {worldDigest.skills.total}
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--accent-cyan)', marginTop: 2 }}>
                    已验证 {worldDigest.skills.verified} · 待修订 {worldDigest.skills.needs_review}
                  </div>
                </div>
                <div className="card" style={{ padding: '12px 14px' }}>
                  <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>🌍 世界活跃度</div>
                  <div style={{ fontSize: 22, fontWeight: 800, marginTop: 4 }} className="mono">
                    {worldDigest.stats.object_mutations + worldDigest.stats.evolutions}
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--accent-violet)', marginTop: 2 }}>
                    物体变更 {worldDigest.stats.object_mutations} · 人设演化 {worldDigest.stats.evolutions}
                  </div>
                </div>
              </div>

              {/* Goal Progress Overview inside Digest */}
              {worldDigest.goals.items.length > 0 && (
                <section className="card">
                  <div className="card-header">
                    <div>
                      <div className="card-title">🎯 目标交付进度一览</div>
                      <div className="card-subtitle">
                        展示进行中与近期已交付的无人值守目标及其子任务完成度
                      </div>
                    </div>
                    <span className="badge tone-neutral mono">
                      {worldDigest.goals.items.length} 项
                    </span>
                  </div>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                    {[...worldDigest.goals.items]
                      .sort((a, b) => b.updated_at - a.updated_at)
                      .slice(0, 6)
                      .map((g) => {
                        const pct =
                          g.subtask_total > 0
                            ? Math.round((g.subtask_done / g.subtask_total) * 100)
                            : g.status === 2
                              ? 100
                              : 0;
                        const statusLabel =
                          g.status === 2 ? '✅ 已完成' : g.status === 3 ? '❌ 失败' : '⚡ 进行中';
                        const tone =
                          g.status === 2 ? 'tone-emerald' : g.status === 3 ? 'tone-rose' : 'tone-cyan';
                        return (
                          <div
                            key={g.goal_id}
                            style={{
                              padding: '9px 12px',
                              borderRadius: 9,
                              background: 'var(--bg-surface-subtle)',
                              border: '1px solid var(--border-subtle)',
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 5,
                            }}
                          >
                            <div
                              style={{
                                display: 'flex',
                                justifyContent: 'space-between',
                                alignItems: 'center',
                                gap: 8,
                                flexWrap: 'wrap',
                              }}
                            >
                              <span style={{ fontWeight: 700, fontSize: 12.5 }}>
                                {g.objective.length > 88 ? `${g.objective.slice(0, 88)}…` : g.objective}
                              </span>
                              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                                <span className={`badge ${tone}`} style={{ fontSize: 10.5 }}>
                                  {statusLabel}
                                </span>
                                <span className="mono muted" style={{ fontSize: 11 }}>
                                  {g.subtask_done}/{g.subtask_total} ({pct}%)
                                </span>
                              </div>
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
                                  background: g.status === 2 ? '#10b981' : '#0ea5e9',
                                }}
                              />
                            </div>
                          </div>
                        );
                      })}
                  </div>
                </section>
              )}

              {/* Per-Node Local CLI Consumption Ledger */}
              <section className="card">
                <div className="card-header">
                  <div>
                    <div className="card-title">
                      <Activity size={15} color="var(--accent-emerald)" />
                      各员工本地消耗账本（输入 / 缓存命中 / 输出 / 日预算）
                    </div>
                    <div className="card-subtitle">
                      引擎自动从本地 CLI 流式遥测（dsh / agy / claude / codex / gemini）采集并持久化到 SQLite，重启不丢失
                    </div>
                  </div>
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  {worldDigest.consumption.by_node.map((row) => (
                    <div
                      key={row.node_id}
                      style={{
                        padding: '10px 12px',
                        borderRadius: 10,
                        border: '1px solid var(--border-subtle)',
                        background: 'var(--bg-surface-subtle)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', flexWrap: 'wrap', gap: 8 }}>
                        <span style={{ fontWeight: 700, fontSize: 13, display: 'inline-flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                          {row.node_id === 'sys_decision_engine'
                            ? '🧠 决策引擎 (JEV)'
                            : (row as { display_name?: string | null }).display_name || row.node_id}
                          <span className="mono muted" style={{ fontSize: 11, fontWeight: 400 }}>
                            {row.node_id}
                          </span>
                          {((row as { is_system_service?: boolean }).is_system_service || row.node_id.startsWith('sys_')) && (
                            <span className="badge tone-indigo" style={{ fontSize: 10 }}>
                              ⚙️ 引擎服务 · 非 Agent
                            </span>
                          )}
                          {row.budget_exhausted && (
                            <span className="badge tone-rose" style={{ marginLeft: 6, fontSize: 10 }}>
                              日预算已熔断
                            </span>
                          )}
                          {!row.budget_exhausted && row.budget_overridden_today && (
                            <span className="badge tone-amber" style={{ marginLeft: 6, fontSize: 10 }}>
                              今日已解除熔断
                            </span>
                          )}
                          {onSetNodeBudgetOverride && row.budget_exhausted && (
                            <button
                              type="button"
                              className="btn btn-sm btn-primary"
                              style={{ marginLeft: 6, padding: '2px 7px', fontSize: 10.5 }}
                              onClick={() => void onSetNodeBudgetOverride(row.node_id, true)}
                              title="解除今日自主派发熔断，保留全部消耗计数"
                            >
                              🔓 解除熔断
                            </button>
                          )}
                          {onSetNodeBudgetOverride && row.budget_overridden_today && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              style={{ marginLeft: 6, padding: '2px 7px', fontSize: 10.5 }}
                              onClick={() => void onSetNodeBudgetOverride(row.node_id, false)}
                              title="恢复按今日日预算执行熔断限制"
                            >
                              🔒 恢复限制
                            </button>
                          )}
                        </span>
                        <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                          窗口消耗 {row.spent_tokens.toLocaleString()} tok · {row.turns} 回合
                          {row.estimated_cost_usd > 0 ? ` · $${row.estimated_cost_usd.toFixed(4)}` : ''}
                        </span>
                      </div>
                      <div style={{ display: 'flex', gap: 12, flexWrap: 'wrap', fontSize: 11.5, color: 'var(--text-muted)' }} className="mono">
                        <span>输入 {row.in_tokens.toLocaleString()}</span>
                        <span>缓存命中 {row.cached_in_tokens.toLocaleString()} ({row.cache_hit_pct}%)</span>
                        <span>输出 {row.out_tokens.toLocaleString()}</span>
                        {row.avg_latency_ms > 0 && <span>均耗 {(row.avg_latency_ms / 1000).toFixed(1)}s</span>}
                        <span style={{ marginLeft: 'auto' }}>
                          今日预算 {row.daily_spent_tokens.toLocaleString()} / {row.token_budget_daily > 0 ? row.token_budget_daily.toLocaleString() : '∞'} ({row.budget_pct}%)
                        </span>
                      </div>
                      <div style={{ height: 5, borderRadius: 999, background: 'var(--bg-input)', overflow: 'hidden' }}>
                        <div
                          style={{
                            width: `${Math.min(100, row.budget_pct)}%`,
                            height: '100%',
                            borderRadius: 999,
                            background: row.budget_exhausted
                              ? '#e11d48'
                              : row.budget_pct > 75
                                ? '#d97706'
                                : '#10b981',
                          }}
                        />
                      </div>
                    </div>
                  ))}
                </div>
              </section>

              {/* Playbooks Empirical Win-Rate Leaderboard */}
              {worldDigest.skills.items.length > 0 && (
                <section className="card">
                  <div className="card-header">
                    <div>
                      <div className="card-title">
                        <ShieldCheck size={15} color="var(--accent-violet)" />
                        经验 Playbooks 胜率榜（自然选择淘汰）
                      </div>
                      <div className="card-subtitle">
                        引擎根据历史召回后的真实任务成功率自动分级（verified / active / needs_review）
                      </div>
                    </div>
                    <span className="badge tone-neutral mono">{worldDigest.skills.items.length} 条</span>
                  </div>
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                    {worldDigest.skills.items.map((sk) => {
                      const tone =
                        sk.status === 'verified'
                          ? 'emerald'
                          : sk.status === 'needs_review'
                            ? 'rose'
                            : 'cyan';
                      const wr =
                        typeof sk.win_rate === 'number' ? `${Math.round(sk.win_rate * 100)}%` : '-';
                      return (
                        <div
                          key={sk.skill_id}
                          style={{
                            padding: '8px 12px',
                            borderRadius: 8,
                            border: '1px solid var(--border-subtle)',
                            background: 'var(--bg-surface-subtle)',
                            display: 'flex',
                            justifyContent: 'space-between',
                            alignItems: 'center',
                            gap: 8,
                            flexWrap: 'wrap',
                          }}
                        >
                          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                            <span className={`badge tone-${tone} mono`} style={{ fontSize: 10.5 }}>
                              {sk.status || 'active'}
                            </span>
                            <strong style={{ fontSize: 12.5 }}>{sk.title}</strong>
                            <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              {sk.skill_id}
                            </span>
                          </div>
                          <div style={{ display: 'flex', gap: 8, fontSize: 11.5 }} className="mono">
                            <span>by {sk.author_node_id || '-'}</span>
                            <span>召回 {sk.recalled_count ?? 0}</span>
                            <span style={{ color: 'var(--accent-emerald)', fontWeight: 700 }}>
                              胜率 {wr}
                            </span>
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </section>
              )}

              {/* Interactive Causal Event Replay Timeline */}
              <section className="card">
                <div className="card-header">
                  <div>
                    <div className="card-title">
                      <Sparkles size={15} color="var(--accent-cyan)" />
                      🎞️ 因果事件回放时间轴（Replay Timeline · 近 {worldDigest.window_hours}h）
                    </div>
                    <div className="card-subtitle">
                      按时间顺序回放物件变更、共享产物交付、自组织派单、动力学法则 Tick 与人设演化
                    </div>
                  </div>
                  <span className="badge tone-neutral mono">{replayEvents.length} 条</span>
                </div>

                {/* Filter Bar */}
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'center',
                    gap: 8,
                    flexWrap: 'wrap',
                    marginBottom: 10,
                  }}
                >
                  <div className="pill-row">
                    {[
                      { id: 'all', label: '全部' },
                      { id: 'turn_completed', label: '💬 对话与工作' },
                      { id: 'subtask_progress', label: '📌 进度汇报' },
                      { id: 'artifact_put', label: '📦 产物交付' },
                      { id: 'persona_evolution', label: '✨ 人设演化' },
                      { id: 'inner_thought', label: '💭 内心独白' },
                      { id: 'self_organize_assign', label: '自组织派单' },
                      { id: 'world_interact', label: '物件交互' },
                      { id: 'world_law', label: '动力学法则' },
                    ].map((opt) => (
                      <button
                        key={opt.id}
                        type="button"
                        className={`filter-pill ${replayKindFilter === opt.id ? 'active' : ''}`}
                        onClick={() => {
                          setReplayKindFilter(opt.id);
                          setReplayIndex(0);
                          setReplayPlaying(false);
                        }}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                  <select
                    className="select mono"
                    style={{ width: 'auto', minWidth: 130, fontSize: 11.5 }}
                    value={replayActorFilter}
                    onChange={(e) => {
                      setReplayActorFilter(e.target.value);
                      setReplayIndex(0);
                      setReplayPlaying(false);
                    }}
                  >
                    <option value="all">全部主体</option>
                    {replayActors.map((a) => (
                      <option key={a} value={a}>
                        {a}
                      </option>
                    ))}
                  </select>
                </div>

                {replayEvents.length === 0 ? (
                  <div style={{ fontSize: 12.5, color: 'var(--text-muted)', padding: '6px 2px' }}>
                    当前筛选条件下暂无因果事件记录。
                  </div>
                ) : (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                    {/* Scrubber & Playback Controls */}
                    <div
                      style={{
                        padding: '10px 12px',
                        borderRadius: 10,
                        border: '1px solid rgba(56, 189, 248, 0.35)',
                        background: 'rgba(56, 189, 248, 0.06)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => {
                            setReplayPlaying(false);
                            setReplayIndex(0);
                          }}
                          title="跳到起点"
                        >
                          <SkipBack size={11} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={replayIndex <= 0}
                          onClick={() => {
                            setReplayPlaying(false);
                            setReplayIndex((i) => Math.max(0, i - 1));
                          }}
                        >
                          上一条
                        </button>
                        <button
                          type="button"
                          className={`btn btn-xs ${replayPlaying ? 'btn-amber' : 'btn-primary'}`}
                          onClick={() => {
                            if (!replayPlaying && replayIndex >= replayEvents.length - 1) {
                              setReplayIndex(0);
                            }
                            setReplayPlaying((p) => !p);
                          }}
                        >
                          {replayPlaying ? <Pause size={11} /> : <Play size={11} />}
                          {replayPlaying ? '暂停回放' : '播放回放'}
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={replayIndex >= replayEvents.length - 1}
                          onClick={() => {
                            setReplayPlaying(false);
                            setReplayIndex((i) => Math.min(replayEvents.length - 1, i + 1));
                          }}
                        >
                          下一条
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => {
                            setReplayPlaying(false);
                            setReplayIndex(replayEvents.length - 1);
                          }}
                          title="跳到最新"
                        >
                          <SkipForward size={11} />
                        </button>
                        <input
                          type="range"
                          min={0}
                          max={Math.max(0, replayEvents.length - 1)}
                          value={Math.min(replayIndex, Math.max(0, replayEvents.length - 1))}
                          onChange={(e) => {
                            setReplayPlaying(false);
                            setReplayIndex(Number(e.target.value));
                          }}
                          style={{ flex: 1, minWidth: 120 }}
                        />
                        <span className="badge tone-cyan mono" style={{ fontSize: 11 }}>
                          {Math.min(replayIndex + 1, replayEvents.length)} / {replayEvents.length}
                        </span>
                      </div>

                      {replayEvents[replayIndex] && (
                        <div
                          style={{
                            padding: '8px 10px',
                            borderRadius: 8,
                            background: 'var(--bg-surface)',
                            border: '1px solid var(--border-subtle)',
                          }}
                        >
                          <div
                            style={{
                              display: 'flex',
                              justifyContent: 'space-between',
                              alignItems: 'center',
                              gap: 8,
                              flexWrap: 'wrap',
                            }}
                          >
                            <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                              <span className="badge tone-violet" style={{ fontSize: 10.5 }}>
                                {formatDigestHighlightKindLabel(replayEvents[replayIndex].kind)}
                              </span>
                              <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                                {replayEvents[replayIndex].actor_id}
                              </span>
                              <strong style={{ fontSize: 13 }}>
                                {formatDigestHighlightSummary(replayEvents[replayIndex])}
                              </strong>
                            </div>
                            <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                              {new Date(replayEvents[replayIndex].ts * 1000).toLocaleString()}
                            </span>
                          </div>
                          {replayEvents[replayIndex].detail && (
                            <div
                              style={{
                                fontSize: 12,
                                color: 'var(--text-secondary)',
                                marginTop: 6,
                                whiteSpace: 'pre-wrap',
                              }}
                            >
                              {replayEvents[replayIndex].detail}
                            </div>
                          )}
                        </div>
                      )}
                    </div>

                    {/* Clickable Timeline List (newest on top for quick scan, clicking syncs scrubber) */}
                    <div
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                        maxHeight: 340,
                        overflowY: 'auto',
                      }}
                    >
                      {[...replayEvents].reverse().map((h, revIdx) => {
                        const chronoIdx = replayEvents.length - 1 - revIdx;
                        const isActive = chronoIdx === replayIndex;
                        return (
                          <div
                            key={h.event_id}
                            onClick={() => {
                              setReplayPlaying(false);
                              setReplayIndex(chronoIdx);
                            }}
                            style={{
                              cursor: 'pointer',
                              padding: '8px 12px',
                              borderRadius: 8,
                              border: isActive
                                ? '1px solid var(--accent-cyan)'
                                : '1px solid var(--border-subtle)',
                              background: isActive
                                ? 'rgba(56, 189, 248, 0.1)'
                                : 'var(--bg-surface-subtle)',
                              fontSize: 12.5,
                            }}
                          >
                            <div style={{ display: 'flex', justifyContent: 'space-between', gap: 8 }}>
                              <div style={{ display: 'flex', alignItems: 'center', gap: 6, minWidth: 0 }}>
                                <span className="badge tone-neutral" style={{ fontSize: 10 }}>
                                  #{chronoIdx + 1} {formatDigestHighlightKindLabel(h.kind)}
                                </span>
                                <strong>{formatDigestHighlightSummary(h)}</strong>
                              </div>
                              <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)', flexShrink: 0 }}>
                                {new Date(h.ts * 1000).toLocaleTimeString()}
                              </span>
                            </div>
                            {h.detail && (
                              <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 4 }}>
                                {h.detail}
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </section>
            </>
          )}
        </div>
      ) : (
        <>
      {/* 1. Goal Board Header & Create Form */}
      <section className="card">
        <div className="card-header">
          <div>
            <div className="card-title">
              <Target size={16} color="var(--accent-cyan)" />
              无人值守目标编排中心 (Goal DAG · 自动验收 · 结项自省)
            </div>
            <div className="card-subtitle">
              无人值守必须以清晰目标为锚点：设定目标与验收标准，员工将自主执行、交叉复核、沉淀 Playbook 并回传本地消耗
            </div>
          </div>
          <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
            <span className="badge tone-neutral mono">{goals.length} goals</span>
            <button
              type="button"
              className="btn btn-xs"
              disabled={refreshing}
              onClick={() => void handleRefresh()}
            >
              <RefreshCw size={11} />
              {refreshing ? '刷新中...' : '刷新'}
            </button>
          </div>
        </div>

        <form
          onSubmit={(e) => void handleSubmitGoal(e)}
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit, minmax(140px, 1fr))',
            gap: 8,
            padding: 12,
            background: 'var(--bg-surface-subtle)',
            borderRadius: 12,
            border: '1px solid var(--border-subtle)',
            marginBottom: 14,
            alignItems: 'end',
          }}
        >
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
            <span>协作空间</span>
            <select
              className="select mono"
              value={goalSpaceId}
              onChange={(e) => setGoalSpaceId(e.target.value)}
            >
              {spaces.map((s) => (
                <option key={s.space_id} value={s.space_id}>
                  {s.space_id}
                </option>
              ))}
            </select>
          </label>
          <label
            style={{
              display: 'flex',
              flexDirection: 'column',
              gap: 4,
              fontSize: 11.5,
              gridColumn: 'span 2',
            }}
          >
            <span>目标内容 (objective)</span>
            <input
              className="input"
              placeholder="例如：交付鉴权网关并通过边界安全验收"
              value={goalObjective}
              onChange={(e) => setGoalObjective(e.target.value)}
            />
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
            <span>验收标准 (可选)</span>
            <input
              className="input"
              placeholder="例如：单元测试 + 越权拦截全绿"
              value={goalCriteria}
              onChange={(e) => setGoalCriteria(e.target.value)}
            />
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
            <span>自愈重试上限 (0-5)</span>
            <input
              type="number"
              min={0}
              max={5}
              className="input mono"
              value={goalMaxRetries}
              onChange={(e) => setGoalMaxRetries(Number(e.target.value))}
            />
          </label>
          {onLaunchUnattendedMission && (
            <>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5, gridColumn: 'span 2' }}>
                <span>首步执行指令（填写后将一键建目标并立刻派发给下方执行者与验收者）</span>
                <input
                  className="input"
                  placeholder="可选：直接写明第一步怎么做，留空则只建目标壳"
                  value={quickSubtaskPrompt}
                  onChange={(e) => setQuickSubtaskPrompt(e.target.value)}
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>执行者</span>
                <select
                  className="select mono"
                  value={quickExecOwner}
                  onChange={(e) => setQuickExecOwner(e.target.value)}
                >
                  <option value="">⚡ 自动按能力与声誉自组织认领</option>
                  {activeNodes.map((n) => (
                    <option key={n.node_id} value={n.node_id}>
                      {n.node_id}
                    </option>
                  ))}
                </select>
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>独立验收者</span>
                <select
                  className="select mono"
                  value={quickExecVerifier}
                  onChange={(e) => setQuickExecVerifier(e.target.value)}
                >
                  <option value="">⚡ 自动推选独立同行验收</option>
                  {activeNodes.map((n) => (
                    <option key={n.node_id} value={n.node_id}>
                      {n.node_id}
                    </option>
                  ))}
                </select>
              </label>
            </>
          )}
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            <button
              type="submit"
              className="btn btn-primary btn-sm"
              disabled={creatingGoal || !goalObjective.trim()}
            >
              <Plus size={12} />
              新建目标
            </button>
            {onLaunchUnattendedMission && (
              <button
                type="button"
                className="btn btn-sm"
                style={{
                  background: 'rgba(139, 92, 246, 0.16)',
                  borderColor: 'rgba(139, 92, 246, 0.45)',
                }}
                disabled={creatingGoal || !goalObjective.trim()}
                title="只需一句话目标：引擎自动选出最优 Planner 拆解多阶段 DAG 并派发全队执行与验收"
                onClick={async () => {
                  const obj = goalObjective.trim();
                  if (!obj) return;
                  setCreatingGoal(true);
                  try {
                    await onLaunchUnattendedMission({
                      goal: {
                        space_id: goalSpaceId,
                        objective: obj,
                        acceptance_criteria: goalCriteria.trim() || undefined,
                        max_retries: goalMaxRetries,
                      },
                      autoPlan: true,
                    });
                    setGoalObjective('');
                    setGoalCriteria('');
                    setQuickSubtaskPrompt('');
                  } finally {
                    setCreatingGoal(false);
                  }
                }}
              >
                <Sparkles size={12} />
                🧠 一句话自动拆 DAG
              </button>
            )}
          </div>
        </form>

        {/* Goals List */}
        {goals.length === 0 ? (
          <div className="empty-hint">
            当前暂无目标。可在上方创建目标，或由 Lead Agent 调用{' '}
            <code className="mono">khora.goal_create</code> 自动建单。
          </div>
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            {goals.map(({ goal, subtasks }) => {
              const st = lookupEntry(GOAL_STATUS_DICT, goal.status, '目标');
              const doneCount = subtasks.filter((s) => s.status === 4).length;
              const pct = subtasks.length > 0 ? Math.round((doneCount / subtasks.length) * 100) : 0;
              const isSelected = selectedBundle?.goal.goal_id === goal.goal_id;
              return (
                <div
                  key={goal.goal_id}
                  onClick={() => setSelectedGoalId(goal.goal_id)}
                  role="button"
                  tabIndex={0}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' || e.key === ' ') setSelectedGoalId(goal.goal_id);
                  }}
                  style={{
                    padding: '12px 14px',
                    borderRadius: 12,
                    cursor: 'pointer',
                    border: isSelected
                      ? '1.5px solid var(--accent-cyan)'
                      : '1px solid var(--border-subtle)',
                    background: isSelected
                      ? 'rgba(56, 189, 248, 0.07)'
                      : 'var(--bg-surface-subtle)',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                    overflow: 'hidden',
                  }}
                >
                  {/* Row 1: Status & Scope Badges */}
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      gap: 6,
                      flexWrap: 'wrap',
                    }}
                  >
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                      <span className={`badge tone-${st.tone}`}>
                        {formatCodeLabel(st, showRawCodes)}
                      </span>
                      <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                        {goal.space_id}
                      </span>
                      <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                        {doneCount}/{subtasks.length} ({pct}%)
                      </span>
                      {goal.distilled_card_id && (
                        <span className="badge tone-violet" style={{ fontSize: 10 }}>
                          已沉淀
                        </span>
                      )}
                    </div>
                    <span
                      className="mono"
                      style={{ fontSize: 10.5, color: 'var(--text-muted)' }}
                      title={goal.goal_id}
                    >
                      {goal.goal_id}
                    </span>
                  </div>

                  {/* Row 2: Full-Width Readable Objective */}
                  <div
                    style={{
                      fontWeight: 600,
                      fontSize: 13.5,
                      lineHeight: 1.5,
                      color: 'var(--text-primary)',
                      overflowWrap: 'anywhere',
                      wordBreak: 'break-word',
                    }}
                  >
                    {goal.objective}
                  </div>

                  {/* Row 3: Acceptance Criteria (if any) */}
                  {goal.acceptance_criteria && (
                    <div
                      style={{
                        fontSize: 11.5,
                        lineHeight: 1.45,
                        color: 'var(--text-secondary)',
                        padding: '6px 9px',
                        borderRadius: 8,
                        background: 'var(--bg-surface)',
                        border: '1px solid var(--border-subtle)',
                        overflowWrap: 'anywhere',
                        wordBreak: 'break-word',
                      }}
                    >
                      <span style={{ color: 'var(--text-muted)', marginRight: 6 }}>验收标准:</span>
                      {goal.acceptance_criteria}
                    </div>
                  )}

                  {/* Row 4: Metadata + Action Buttons */}
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      gap: 8,
                      flexWrap: 'wrap',
                      paddingTop: 6,
                      borderTop: '1px dashed var(--border-subtle)',
                    }}
                  >
                    <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                      发起: {goal.created_by} · 重试上限 {goal.max_retries}
                    </span>
                    <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                      {goal.status === 0 && subtasks.length === 0 && onPlanGoal && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={(e) => {
                            e.stopPropagation();
                            void onPlanGoal(goal.goal_id);
                          }}
                          title="派发最优 Planner 自动将本目标拆解为多阶段 DAG 子任务"
                        >
                          <Sparkles size={11} />
                          自动拆 DAG
                        </button>
                      )}
                      {goal.status === 0 && (
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          onClick={(e) => {
                            e.stopPropagation();
                            void onAdvanceGoal(goal.goal_id);
                          }}
                          title="立即触发一次 0-Token DAG 依赖推进调度 (POST /advance)"
                        >
                          <Play size={11} />
                          推进调度
                        </button>
                      )}
                    </div>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* 2. Selected Goal Subtask DAG & Verifier Feedback */}
      {selectedBundle && (
        <section className="card">
          <div className="card-header">
            <div style={{ minWidth: 0 }}>
              <div className="card-title" style={{ flexWrap: 'wrap' }}>
                <GitBranch size={15} color="var(--accent-blue)" style={{ flexShrink: 0 }} />
                <span>子任务 DAG 编排与验收流水</span>
              </div>
              <div
                className="card-subtitle mono"
                style={{ overflowWrap: 'anywhere', marginTop: 2 }}
              >
                {selectedBundle.goal.goal_id} · 前置依赖、独立验收与打回自愈反馈
              </div>
            </div>
            <span className="badge tone-neutral mono" style={{ flexShrink: 0 }}>
              {selectedBundle.subtasks.length} 项子任务
            </span>
          </div>

          {selectedBundle.subtasks.length === 0 ? (
            <div className="empty-hint" style={{ marginBottom: 12 }}>
              该目标尚未拆分子任务。可在下方添加 DAG 子任务，或点击上方「自动拆 DAG」由 Agent 自动拆分。
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 14 }}>
              {selectedBundle.subtasks.map((st) => {
                const badge = lookupEntry(SUBTASK_STATUS_DICT, st.status, '子任务');
                return (
                  <div
                    key={st.subtask_id}
                    style={{
                      padding: '10px 12px',
                      borderRadius: 10,
                      border: '1px solid var(--border-subtle)',
                      background: 'var(--bg-surface-subtle)',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 7,
                      overflow: 'hidden',
                    }}
                  >
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        alignItems: 'center',
                        gap: 6,
                        flexWrap: 'wrap',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                        <span className={`badge tone-${badge.tone}`}>
                          {formatCodeLabel(badge, showRawCodes)}
                        </span>
                        <span className="mono" style={{ fontWeight: 600, fontSize: 11.5 }}>
                          {st.subtask_id}
                        </span>
                      </div>
                      <div
                        style={{ display: 'flex', gap: 5, alignItems: 'center', flexWrap: 'wrap' }}
                        className="mono"
                      >
                        {st.owner_node_id && (
                          <span className="badge tone-blue" style={{ fontSize: 10.5 }}>
                            执行:{st.owner_node_id}
                          </span>
                        )}
                        {st.verifier_node_id && (
                          <span className="badge tone-amber" style={{ fontSize: 10.5 }}>
                            <ShieldCheck size={10} style={{ marginRight: 3 }} />
                            验收:{st.verifier_node_id}
                          </span>
                        )}
                        {(st.review_rounds ?? 0) > 0 && (
                          <span className="badge tone-amber" style={{ fontSize: 10.5 }}>
                            评审:R{st.review_rounds}/{st.max_review_rounds ?? 4}
                          </span>
                        )}
                        <span
                          className={`badge ${st.retries > 0 ? 'tone-rose' : 'tone-neutral'}`}
                          style={{ fontSize: 10.5 }}
                        >
                          故障重试:{st.retries}/{st.max_retries}
                        </span>
                      </div>
                    </div>

                    <div
                      style={{
                        fontSize: 12.5,
                        lineHeight: 1.5,
                        color: 'var(--text-primary)',
                        overflowWrap: 'anywhere',
                        wordBreak: 'break-word',
                      }}
                    >
                      {st.content}
                    </div>

                    {st.depends_on.length > 0 && (
                      <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                        <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>前置依赖:</span>
                        {st.depends_on.map((dep) => (
                          <span key={dep} className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                            ← {dep}
                          </span>
                        ))}
                      </div>
                    )}

                    {st.last_feedback && (
                      <div
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          gap: 6,
                          fontSize: 11.5,
                          padding: '6px 8px',
                          borderRadius: 8,
                          background:
                            st.status === 4
                              ? 'rgba(16, 185, 129, 0.1)'
                              : 'rgba(245, 158, 11, 0.12)',
                          color: st.status === 4 ? 'var(--accent-emerald)' : 'var(--accent-amber)',
                        }}
                      >
                        {st.status === 4 ? (
                          <CheckCircle2 size={12} />
                        ) : (
                          <AlertTriangle size={12} />
                        )}
                        <span>验收/自愈反馈：{st.last_feedback}</span>
                      </div>
                    )}

                    {st.result_summary && (
                      <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                        交付摘要：<span className="mono">{st.result_summary}</span>
                      </div>
                    )}

                    {st.review_history && st.review_history.length > 0 && (
                      <div
                        style={{
                          fontSize: 11.5,
                          padding: '8px 10px',
                          borderRadius: 8,
                          background: 'rgba(245, 158, 11, 0.08)',
                          border: '1px solid rgba(245, 158, 11, 0.25)',
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 4,
                        }}
                      >
                        <div style={{ fontWeight: 600, color: 'var(--accent-amber)' }}>
                          评审修订轨迹（共 {st.review_history.length} 轮）
                        </div>
                        {st.review_history.map((rh) => (
                          <div key={rh.round} style={{ lineHeight: 1.45, color: 'var(--text-secondary)' }}>
                            <span className="mono" style={{ fontWeight: 600 }}>
                              R{rh.round}
                            </span>{' '}
                            [{rh.verifier_node_id} · {rh.approved ? '通过' : '退回修订'}]：
                            {rh.feedback}
                          </div>
                        ))}
                      </div>
                    )}

                    {st.status === 7 && st.decision_brief && (
                      <pre
                        style={{
                          margin: 0,
                          whiteSpace: 'pre-wrap',
                          fontSize: 11.5,
                          lineHeight: 1.5,
                          padding: '8px 10px',
                          borderRadius: 8,
                          background: 'var(--bg-surface-subtle)',
                          border: '1px solid rgba(245, 158, 11, 0.45)',
                          color: 'var(--text-primary)',
                          fontFamily: 'inherit',
                        }}
                      >
                        {st.decision_brief}
                      </pre>
                    )}

                    {mode === 'live' &&
                      hubUrl &&
                      token &&
                      (st.status === 7 || st.status === 5 || st.status === 3) && (
                        <div
                          style={{
                            display: 'flex',
                            flexDirection: 'column',
                            gap: 6,
                            marginTop: 4,
                            paddingTop: 6,
                            borderTop: '1px dashed var(--border-subtle)',
                          }}
                        >
                          {st.status === 7 && (
                            <input
                              type="text"
                              className="input"
                              style={{ fontSize: 12, padding: '5px 8px' }}
                              placeholder="可选：输入一句拍板意见（注入下一轮执行与验收，如：先不管样式，把核心单测修绿就过）"
                              value={directiveBySubtask[st.subtask_id] ?? ''}
                              onChange={(e) =>
                                setDirectiveBySubtask((prev) => ({
                                  ...prev,
                                  [st.subtask_id]: e.target.value,
                                }))
                              }
                            />
                          )}
                          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                            {st.status === 7 && (
                              <button
                                type="button"
                                className="btn btn-xs btn-primary"
                                disabled={subtaskActionBusy === st.subtask_id}
                                onClick={() => void handleSubtaskContinueDecision(st.subtask_id, 2)}
                                title="追加 +2 轮评审额度（可附拍板意见）并立即恢复调度"
                              >
                                <RefreshCw size={11} /> 继续修订 (+2 轮)
                              </button>
                            )}
                            {st.status === 5 && (
                              <button
                                type="button"
                                className="btn btn-xs"
                                disabled={subtaskActionBusy === st.subtask_id}
                                onClick={() => void handleSubtaskRetry(st.subtask_id)}
                                title="增加 +1 次故障重试额度并重新唤醒父目标调度"
                              >
                                <RefreshCw size={11} /> +1 重试继续
                              </button>
                            )}
                            <button
                              type="button"
                              className="btn btn-xs"
                              disabled={subtaskActionBusy === st.subtask_id}
                              onClick={() => void handleSubtaskAcceptOverride(st.subtask_id)}
                              title="管理员采纳当前补丁/成果直接标记通过，剩余意见归入后续跟进"
                            >
                              <CheckCircle2 size={11} /> 采纳当前成果并放行
                            </button>
                            {st.status === 7 && (
                              <button
                                type="button"
                                className="btn btn-xs"
                                style={{ color: 'var(--accent-rose)' }}
                                disabled={subtaskActionBusy === st.subtask_id}
                                onClick={() => void handleSubtaskDropDecision(st.subtask_id)}
                                title="人工确认止损放弃此子任务（标记为失败）"
                              >
                                <AlertTriangle size={11} /> 止损终止
                              </button>
                            )}
                          </div>
                        </div>
                      )}
                  </div>
                );
              })}
            </div>
          )}

          {subtaskActionMsg && (
            <div
              style={{
                padding: '6px 10px',
                borderRadius: 8,
                marginBottom: 10,
                fontSize: 12,
                background: 'rgba(14,165,233,0.1)',
                border: '1px solid rgba(14,165,233,0.35)',
              }}
            >
              {subtaskActionMsg}
            </div>
          )}

          {/* Add Subtask Form (when goal is Active) */}
          {selectedBundle.goal.status === 0 && (
            <form
              onSubmit={(e) => void handleSubmitSubtask(e)}
              style={{
                display: 'flex',
                flexDirection: 'column',
                gap: 8,
                padding: 12,
                background: 'var(--bg-surface-subtle)',
                borderRadius: 12,
                border: '1px solid var(--border-subtle)',
              }}
            >
              <div style={{ fontSize: 12, fontWeight: 600 }}>+ 添加子任务节点</div>
              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(130px, 1fr))',
                  gap: 8,
                }}
              >
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>执行者 (owner)</span>
                  <select
                    className="select mono"
                    value={stOwner}
                    onChange={(e) => setStOwner(e.target.value)}
                  >
                    <option value="">自动路由</option>
                    {activeNodes.map((n) => (
                      <option key={n.node_id} value={n.node_id}>
                        {n.node_id}
                      </option>
                    ))}
                  </select>
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>独立验收人 (verifier)</span>
                  <select
                    className="select mono"
                    value={stVerifier}
                    onChange={(e) => setStVerifier(e.target.value)}
                  >
                    <option value="">免验收直接 Done</option>
                    {activeNodes
                      .filter((n) => n.node_id !== stOwner)
                      .map((n) => (
                        <option key={n.node_id} value={n.node_id}>
                          {n.node_id}
                        </option>
                      ))}
                  </select>
                </label>
                <label
                  style={{
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 4,
                    fontSize: 11.5,
                    gridColumn: 'span 2',
                  }}
                >
                  <span>任务说明 (content)</span>
                  <input
                    className="input"
                    placeholder="例如：实现 JWT 签名校验并补充过期边界测试"
                    value={stContent}
                    onChange={(e) => setStContent(e.target.value)}
                  />
                </label>
              </div>

              {selectedBundle.subtasks.length > 0 && (
                <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                  <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    勾选前置依赖 (depends_on):
                  </span>
                  {selectedBundle.subtasks.map((existing) => {
                    const active = stDeps.includes(existing.subtask_id);
                    return (
                      <button
                        key={existing.subtask_id}
                        type="button"
                        className={`btn btn-xs mono ${active ? 'btn-primary' : ''}`}
                        onClick={() => toggleDep(existing.subtask_id)}
                      >
                        {active ? '✓ ' : '+ '}
                        {existing.subtask_id}
                      </button>
                    );
                  })}
                </div>
              )}

              <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                <button
                  type="submit"
                  className="btn btn-primary btn-sm"
                  disabled={addingSubtask || !stContent.trim()}
                >
                  <Plus size={12} />
                  追加子任务并触发调度
                </button>
              </div>
            </form>
          )}
        </section>
      )}

      {/* 3. Knowledge Distillation Control & Pinned Cards */}
      <section className="card">
        <div className="card-header">
          <div>
            <div className="card-title">
              <Sparkles size={15} color="var(--accent-violet)" />
              长期知识沉淀 (POST /v1/memory/distill)
            </div>
            <div className="card-subtitle">
              将高频高权记忆（importance ≥ 0.85 且 recall ≥ 2 或 pinned）幂等提炼为置顶 distilled 知识卡
            </div>
          </div>
          <span className="badge tone-violet mono">{distilledCards.length} distilled</span>
        </div>

        <div
          style={{
            display: 'flex',
            gap: 10,
            alignItems: 'center',
            flexWrap: 'wrap',
            padding: 12,
            background: 'var(--bg-surface-subtle)',
            borderRadius: 12,
            border: '1px solid var(--border-subtle)',
            marginBottom: 12,
          }}
        >
          <select
            className="select mono"
            value={distillSpaceId}
            onChange={(e) => setDistillSpaceId(e.target.value)}
            style={{ minWidth: 140 }}
          >
            <option value="">全部共享空间</option>
            {spaces.map((s) => (
              <option key={s.space_id} value={s.space_id}>
                {s.space_id}
              </option>
            ))}
          </select>
          <label
            style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12, cursor: 'pointer' }}
          >
            <input
              type="checkbox"
              checked={promoteGlobal}
              onChange={(e) => setPromoteGlobal(e.target.checked)}
            />
            提升至全局共享 (GlobalShared)
          </label>
          <button
            type="button"
            className="btn btn-primary btn-sm"
            disabled={distilling}
            onClick={() => void handleRunDistill()}
          >
            <Sparkles size={12} />
            {distilling ? '沉淀中...' : '一键沉淀长期知识'}
          </button>
          {mode === 'demo' && (
            <span className="badge tone-neutral" style={{ fontSize: 10.5 }}>
              沙箱模式：本地模拟沉淀
            </span>
          )}
        </div>

        {distilledCards.length === 0 ? (
          <div className="empty-hint">
            暂无已沉淀的长期知识卡。Goal 全部子任务完成或点击上方“一键沉淀长期知识”后将自动展示在此。
          </div>
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            {distilledCards.map((card) => (
              <div
                key={card.card_id}
                style={{
                  padding: '9px 11px',
                  borderRadius: 10,
                  border: '1px solid rgba(139, 92, 246, 0.3)',
                  background: 'rgba(139, 92, 246, 0.06)',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 4,
                }}
              >
                <div style={{ fontSize: 12.5, fontWeight: 500 }}>{card.summary}</div>
                <div
                  className="mono"
                  style={{
                    display: 'flex',
                    gap: 8,
                    flexWrap: 'wrap',
                    fontSize: 10.5,
                    color: 'var(--text-muted)',
                  }}
                >
                  <span>{card.card_id}</span>
                  <span>scope={card.mem_scope}</span>
                  <span>owner={card.owner_id}</span>
                  <span>pinned={String(card.pinned)}</span>
                  {card.entity_ids
                    .filter((e) => !e.startsWith('distill_src_'))
                    .map((e) => (
                      <span key={e} className="badge tone-violet" style={{ fontSize: 10 }}>
                        #{e}
                      </span>
                    ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Track 2: Recurring Unattended Goal Schedules */}
      {onCreateRecurringGoal && (
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <RefreshCw size={15} color="var(--accent-amber)" />
                ⏰ 定时无人值守目标计划（Recurring Auto-DAG Goals）
              </div>
              <div className="card-subtitle">
                到点自动创建新 Goal 并派发最优 Planner 拆解 DAG 执行，暂停自主护栏时自动静默
              </div>
            </div>
            <span className="badge tone-neutral mono">
              {scheduledTasks.filter((t) => t.enabled && t.content.includes('"recurring_goal"')).length} 项启用
            </span>
          </div>

          <div
            style={{
              display: 'grid',
              gridTemplateColumns: 'repeat(auto-fit, minmax(150px, 1fr))',
              gap: 8,
              alignItems: 'end',
              padding: 10,
              borderRadius: 10,
              background: 'var(--bg-surface-subtle)',
              border: '1px solid var(--border-subtle)',
              marginBottom: 10,
            }}
          >
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5, gridColumn: 'span 2' }}>
              <span>周期无人值守目标（一句话）</span>
              <input
                className="input"
                placeholder="例如：每日巡检世界状态并交付健康报告至产物交付架"
                value={recObjective}
                onChange={(e) => setRecObjective(e.target.value)}
              />
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>验收标准（可选）</span>
              <input
                className="input"
                placeholder="例如：发布产物并经独立同行复核"
                value={recCriteria}
                onChange={(e) => setRecCriteria(e.target.value)}
              />
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>执行周期</span>
              <select
                className="select mono"
                value={recIntervalSec}
                onChange={(e) => setRecIntervalSec(Number(e.target.value))}
              >
                <option value={3600}>每 1 小时</option>
                <option value={21600}>每 6 小时</option>
                <option value={43200}>每 12 小时</option>
                <option value={86400}>每 24 小时（每日）</option>
              </select>
            </label>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={recBusy || !recObjective.trim()}
              onClick={async () => {
                const obj = recObjective.trim();
                if (!obj) return;
                setRecBusy(true);
                try {
                  await onCreateRecurringGoal({
                    space_id: goalSpaceId,
                    objective: obj,
                    acceptance_criteria: recCriteria.trim() || undefined,
                    repeat_interval_sec: recIntervalSec,
                    owner_node_id: activeNodes[0]?.node_id || 'auto',
                  });
                  setRecObjective('');
                  setRecCriteria('');
                } finally {
                  setRecBusy(false);
                }
              }}
            >
              <Plus size={12} />
              添加定时目标
            </button>
          </div>

          {scheduledTasks.filter((t) => t.repeat_interval_sec > 0 && t.content.includes('"recurring_goal"')).length > 0 && (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              {scheduledTasks
                .filter((t) => t.repeat_interval_sec > 0 && t.content.includes('"recurring_goal"'))
                .map((task) => {
                  let parsedObj = task.content;
                  let parsedCriteria = '';
                  try {
                    const j = JSON.parse(task.content) as {
                      objective?: string;
                      acceptance_criteria?: string;
                    };
                    if (j.objective) parsedObj = j.objective;
                    if (j.acceptance_criteria) parsedCriteria = j.acceptance_criteria;
                  } catch {
                    // keep raw
                  }
                  const repeatText =
                    task.repeat_interval_sec === 86400
                      ? '每天 1 次'
                      : task.repeat_interval_sec >= 3600
                        ? `每 ${Math.round(task.repeat_interval_sec / 3600)}h`
                        : `每 ${Math.max(1, Math.round(task.repeat_interval_sec / 60))}m`;
                  const isEditingThis = editingRecTaskId === task.task_id;
                  return (
                    <div
                      key={task.task_id}
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                        padding: '8px 10px',
                        borderRadius: 8,
                        border: '1px solid var(--border-subtle)',
                        background: 'var(--bg-surface-subtle)',
                      }}
                    >
                      <div
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          alignItems: 'center',
                          gap: 8,
                          flexWrap: 'wrap',
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                          <span className={`badge ${task.enabled ? 'tone-emerald' : 'tone-amber'} mono`} style={{ fontSize: 10 }}>
                            {task.enabled ? repeatText : `已暂停 · ${repeatText}`}
                          </span>
                          <strong style={{ fontSize: 12.5 }}>{parsedObj}</strong>
                          <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            下次执行：{new Date(task.start_at_ts * 1000).toLocaleString()}
                          </span>
                        </div>
                        <div style={{ display: 'flex', gap: 6 }}>
                          {onPatchSchedule && (
                            <button
                              type="button"
                              className="btn btn-xs"
                              onClick={() => {
                                if (isEditingThis) {
                                  setEditingRecTaskId(null);
                                } else {
                                  setEditingRecTaskId(task.task_id);
                                  setEditRecObj(parsedObj);
                                  setEditRecCriteria(parsedCriteria);
                                }
                              }}
                            >
                              {isEditingThis ? '取消编辑' : '✏️ 编辑提示词'}
                            </button>
                          )}
                          {onCancelSchedule && (
                            <button
                              type="button"
                              className="btn btn-xs btn-rose"
                              onClick={() => void onCancelSchedule(task.task_id)}
                            >
                              <Trash2 size={11} />
                              删除
                            </button>
                          )}
                        </div>
                      </div>
                      {isEditingThis && onPatchSchedule && (
                        <div style={{ display: 'flex', flexDirection: 'column', gap: 6, paddingTop: 4 }}>
                          <input
                            className="input"
                            value={editRecObj}
                            onChange={(e) => setEditRecObj(e.target.value)}
                            placeholder="定时目标标题"
                          />
                          <textarea
                            className="input"
                            rows={5}
                            style={{ resize: 'vertical', lineHeight: 1.5 }}
                            value={editRecCriteria}
                            onChange={(e) => setEditRecCriteria(e.target.value)}
                            placeholder="执行提示词 / 验收标准（Markdown）"
                          />
                          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 6 }}>
                            <button
                              type="button"
                              className="btn btn-xs"
                              onClick={() => setEditingRecTaskId(null)}
                            >
                              取消
                            </button>
                            <button
                              type="button"
                              className="btn btn-xs btn-primary"
                              disabled={editRecBusy || !editRecObj.trim()}
                              onClick={async () => {
                                setEditRecBusy(true);
                                try {
                                  const nextPayload: Record<string, unknown> = {
                                    kind: 'recurring_goal',
                                    objective: editRecObj.trim(),
                                    auto_plan: true,
                                  };
                                  if (editRecCriteria.trim()) {
                                    nextPayload.acceptance_criteria = editRecCriteria.trim();
                                  }
                                  await onPatchSchedule(task.task_id, {
                                    content: JSON.stringify(nextPayload),
                                  });
                                  setEditingRecTaskId(null);
                                } finally {
                                  setEditRecBusy(false);
                                }
                              }}
                            >
                              {editRecBusy ? '保存中…' : '保存提示词'}
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })}
            </div>
          )}
        </section>
      )}
        </>
      )}
    </div>
  );
}
