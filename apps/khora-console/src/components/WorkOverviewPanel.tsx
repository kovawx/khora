import { useMemo, useState } from 'react';
import {
  BellOff,
  BellRing,
  CheckCircle2,
  Clock,
  FileText,
  MessageSquare,
  Plus,
  Sparkles,
  Sun,
  User,
  Bot,
  AlertTriangle,
} from 'lucide-react';
import type {
  ApprovalPendingPayload,
  ChatMessage,
  GoalWithSubtasks,
  NodeMeta,
} from '../types';
import type { AvatarBindingsMap } from '../avatarPresets';
import type { WorldArtifactItem } from '../worldSkins';
import type { WorldGuardrailsSnapshot } from './FlowsView';
import { formatLifecycleComposite, getNodeDisplayProfile } from '../dictionary';

export interface WorkOverviewPanelProps {
  nodes: NodeMeta[];
  goals: GoalWithSubtasks[];
  messages: ChatMessage[];
  approvals: ApprovalPendingPayload[];
  worldArtifacts: WorldArtifactItem[];
  avatarBindings: AvatarBindingsMap;
  worldGuardrails: WorldGuardrailsSnapshot | null;
  onToggleSensoryLlmDispatch: (enabled: boolean) => Promise<void> | void;
  onWakeNode?: (nodeId: string) => Promise<void> | void;
  onWakeAllSleeping?: () => Promise<void> | void;
  onOpenNodeChat: (nodeId: string) => void;
  onOpenKanban: (subtaskId?: string | null) => void;
  onOpenQuickGoal: () => void;
  onResolveApproval?: (approvalId: string, decision: 0 | 1 | 2) => Promise<void> | void;
}

type OriginFilter = 'all_work' | 'human' | 'schedule' | 'agent';

function stripThinkAndNoise(raw: string): string {
  return raw
    .replace(/<(think|thought|reasoning)>[\s\S]*?<\/\1>/gi, '')
    .replace(/^#+\s*/gm, '')
    .replace(/\*\*/g, '')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
}

function summarizePlain(raw: string, maxLen = 140): string {
  const clean = stripThinkAndNoise(raw);
  if (!clean) return '';
  return clean.length > maxLen ? `${clean.slice(0, maxLen)}…` : clean;
}

function classifyCreator(createdBy: string): 'human' | 'schedule' | 'agent' {
  const c = (createdBy || '').trim().toLowerCase();
  if (!c || c === 'operator' || c === 'client' || c.startsWith('admin') || c.startsWith('cli')) {
    return 'human';
  }
  if (c.startsWith('sched')) return 'schedule';
  return 'agent';
}

function formatRelTime(tsSec: number): string {
  if (!tsSec) return '';
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - tsSec);
  if (diff < 60) return '刚刚';
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  const d = new Date(tsSec * 1000);
  return `${d.getMonth() + 1}/${d.getDate()} ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export function WorkOverviewPanel({
  nodes,
  goals,
  messages,
  approvals,
  worldArtifacts,
  avatarBindings,
  worldGuardrails,
  onToggleSensoryLlmDispatch,
  onWakeNode,
  onWakeAllSleeping,
  onOpenNodeChat,
  onOpenKanban,
  onOpenQuickGoal,
  onResolveApproval,
}: WorkOverviewPanelProps) {
  const [filter, setFilter] = useState<OriginFilter>('all_work');
  const [togglingSensory, setTogglingSensory] = useState(false);

  const resolveName = (id?: string | null): string => {
    if (!id) return '未分配';
    if (id === 'operator' || id === 'client' || id.startsWith('admin')) return '我';
    if (id.startsWith('sched')) return '定时任务';
    const custom = avatarBindings[id]?.display_name;
    if (custom) return custom;
    const found = nodes.find((n) => n.node_id === id);
    if (found) return getNodeDisplayProfile(found.node_id, found.core_payload.essence).shortName;
    return id;
  };

  const sensoryEnabled = worldGuardrails?.sensory_llm_dispatch ?? false;
  const activeNodes = useMemo(
    () => nodes.filter((n) => n.lifecycle_state !== 6),
    [nodes],
  );
  const busyNodes = activeNodes.filter((n) => n.lifecycle_state === 3);
  const readyNodes = activeNodes.filter((n) => n.lifecycle_state === 2);
  const sleepingNodes = activeNodes.filter((n) => n.lifecycle_state === 5);

  // Build unified human-readable work items from Goals + direct human Q&A pairs
  const workCards = useMemo(() => {
    type CardItem = {
      id: string;
      kind: 'goal' | 'direct_chat';
      origin: 'human' | 'schedule' | 'agent';
      status: 'running' | 'needs_human' | 'done' | 'failed';
      title: string;
      chain: string[];
      summary: string;
      fullDetail: string;
      ts: number;
      primaryNodeId?: string;
      subtaskId?: string;
      artifacts: WorldArtifactItem[];
    };

    const items: CardItem[] = [];

    for (const bundle of goals) {
      const g = bundle.goal;
      const origin = classifyCreator(g.created_by);
      const subtasks = bundle.subtasks ?? [];
      const chain: string[] = [origin === 'human' ? '👤 我派发' : origin === 'schedule' ? '⏰ 定时触发' : `🤖 ${resolveName(g.created_by)} 发起`];
      const seenActors = new Set<string>();
      for (const st of subtasks) {
        if (st.owner_node_id && !seenActors.has(`a:${st.owner_node_id}`)) {
          seenActors.add(`a:${st.owner_node_id}`);
          chain.push(`${resolveName(st.owner_node_id)} 执行`);
        }
        if (st.verifier_node_id && !seenActors.has(`v:${st.verifier_node_id}`)) {
          seenActors.add(`v:${st.verifier_node_id}`);
          chain.push(`${resolveName(st.verifier_node_id)} 验收`);
        }
      }

      const hasPending = subtasks.some((s) => s.status === 0 || s.status === 1 || s.status === 2);
      const hasFailed = g.status === 3 || subtasks.some((s) => s.status === 4);
      const status: CardItem['status'] =
        g.status === 2
          ? 'done'
          : hasFailed
            ? 'failed'
            : hasPending || g.status === 0 || g.status === 1
              ? 'running'
              : 'done';

      const latestNotes = subtasks
        .map((s) => (s.last_feedback || s.result_summary || '').trim())
        .filter(Boolean);
      const summary =
        latestNotes.length > 0
          ? summarizePlain(latestNotes[latestNotes.length - 1], 160)
          : status === 'done'
            ? `共 ${subtasks.length} 项子任务已全部完成并验收通过。`
            : `共 ${subtasks.length} 项子任务，正在推进中。`;

      const detailLines = subtasks.map((s, idx) => {
        const stLabel =
          s.status === 3
            ? '✅ 已验收'
            : s.status === 2
              ? '🔎 待验收'
              : s.status === 1
                ? '⚡ 进行中'
                : s.status === 4
                  ? '❌ 失败'
                  : '⏳ 待认领';
        const res = stripThinkAndNoise(s.result_summary || s.last_feedback || '');
        const subTitle = summarizePlain(s.content || s.subtask_id, 72);
        return `${idx + 1}. [${stLabel}] ${subTitle}（${resolveName(s.owner_node_id)}${s.verifier_node_id ? ` → ${resolveName(s.verifier_node_id)}` : ''}）${res ? `\n   结论：${res}` : ''}`;
      });

      const linkedArtifacts = worldArtifacts.filter(
        (a) => a.goal_id === g.goal_id || (g.objective && a.title && g.objective.includes(a.artifact_id)),
      );

      items.push({
        id: g.goal_id,
        kind: 'goal',
        origin,
        status,
        title: g.objective,
        chain,
        summary,
        fullDetail: detailLines.join('\n\n') || g.acceptance_criteria || '',
        ts: g.updated_at || g.created_at,
        primaryNodeId: subtasks[0]?.owner_node_id ?? undefined,
        subtaskId: subtasks[0]?.subtask_id,
        artifacts: linkedArtifacts,
      });
    }

    // Add direct human chat directives (excluding sensory stimulus / system noise)
    const userMsgs = messages.filter(
      (m) =>
        m.role === 'user' &&
        (m.trigger_kind === 'operator' || !m.trigger_kind) &&
        !m.content.trim().startsWith('⚡'),
    );
    for (const um of userMsgs.slice(-12)) {
      const reply = messages.find(
        (rm) =>
          rm.role === 'assistant' &&
          rm.node_id === (um.target_node_id || um.node_id) &&
          ((um.turn_id && rm.turn_id === um.turn_id && Math.abs(rm.ts - um.ts) <= 600) ||
            (rm.ts >= um.ts && rm.ts - um.ts <= 300)),
      );
      const cleanReply = reply ? stripThinkAndNoise(reply.content) : '';
      items.push({
        id: `chat_${um.id}`,
        kind: 'direct_chat',
        origin: 'human',
        status: reply ? (reply.streaming ? 'running' : 'done') : 'running',
        title: summarizePlain(um.content, 80),
        chain: ['👤 我直接指令', `${resolveName(um.target_node_id || um.node_id)} 处理`],
        summary: cleanReply
          ? summarizePlain(cleanReply, 160)
          : '等待员工回复中…',
        fullDetail: cleanReply || um.content,
        ts: reply?.ts ?? um.ts,
        primaryNodeId: um.target_node_id || um.node_id,
        artifacts: [],
      });
    }

    return items.sort((a, b) => {
      if (a.status === 'running' && b.status !== 'running') return -1;
      if (b.status === 'running' && a.status !== 'running') return 1;
      return b.ts - a.ts;
    });
  }, [goals, messages, worldArtifacts, nodes, avatarBindings]);

  const filteredCards = useMemo(() => {
    if (filter === 'human') return workCards.filter((c) => c.origin === 'human');
    if (filter === 'schedule') return workCards.filter((c) => c.origin === 'schedule');
    if (filter === 'agent') return workCards.filter((c) => c.origin === 'agent');
    return workCards;
  }, [workCards, filter]);

  const runningCount = workCards.filter((c) => c.status === 'running').length;

  // Per-agent concise "last meaningful thing they did"
  const lastMeaningfulByNode = useMemo(() => {
    const map: Record<string, { text: string; ts: number }> = {};
    for (const n of activeNodes) {
      const nodeReplies = messages
        .filter(
          (m) =>
            m.role === 'assistant' &&
            m.node_id === n.node_id &&
            m.trigger_kind !== 'action' &&
            !/感官刺激|overlap_ratio|peer_online|proximity/i.test(m.content),
        )
        .sort((a, b) => b.ts - a.ts);
      const latest = nodeReplies[0];
      if (latest) {
        const clean = summarizePlain(latest.content, 72);
        if (clean) {
          map[n.node_id] = { text: clean, ts: latest.ts };
        }
      }
    }
    return map;
  }, [activeNodes, messages]);

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        padding: '74px 24px 28px',
        overflowY: 'auto',
        background: 'var(--bg-canvas, #eef3f8)',
        zIndex: 18,
      }}
    >
      <div style={{ maxWidth: 1080, margin: '0 auto', display: 'flex', flexDirection: 'column', gap: 16 }}>
        {/* 1. BOSS STATUS HERO BAR */}
        <div
          className="glass-card"
          style={{
            padding: '16px 20px',
            display: 'flex',
            flexWrap: 'wrap',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 14,
            borderRadius: 16,
          }}
        >
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap' }}>
              <span style={{ fontSize: 17, fontWeight: 700 }}>
                {runningCount > 0 || busyNodes.length > 0
                  ? `⚡ 当前有 ${Math.max(runningCount, busyNodes.length)} 项工作正在推进`
                  : approvals.length > 0
                    ? `⚠️ 当前有 ${approvals.length} 项操作等你拍板`
                    : `🟢 当前无进行中的任务 · ${readyNodes.length} 位员工待命中`}
              </span>
              {sleepingNodes.length > 0 && (
                <span className="badge tone-amber">💤 {sleepingNodes.length} 位休眠</span>
              )}
            </div>
            <div style={{ fontSize: 12.5, opacity: 0.78 }}>
              {sensoryEnabled
                ? '⚠️ 环境感知自动唤醒已开启：同事上线/靠近可能会自动触发大模型回合。建议关闭以防空转。'
                : '✅ 静默待命模式已开启：仅在你派发指令、定时任务或真实协作交接时才调用大模型，杜绝自嗨刷屏。'}
            </div>
          </div>

          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
            <button
              type="button"
              className={`btn btn-sm ${sensoryEnabled ? 'btn-amber' : ''}`}
              disabled={togglingSensory}
              onClick={async () => {
                setTogglingSensory(true);
                try {
                  await onToggleSensoryLlmDispatch(!sensoryEnabled);
                } finally {
                  setTogglingSensory(false);
                }
              }}
              title="控制上线、靠近、挥手等 2D 环境感知是否自动唤醒大模型"
            >
              {sensoryEnabled ? <BellRing size={13} /> : <BellOff size={13} />}
              {sensoryEnabled ? '关闭环境自嗨唤醒' : '已仅响应指令与定时'}
            </button>

            {sleepingNodes.length > 0 && onWakeAllSleeping && (
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={() => void onWakeAllSleeping()}
              >
                <Sun size={13} />
                唤醒休眠 ({sleepingNodes.length})
              </button>
            )}

            <button type="button" className="btn btn-sm btn-primary" onClick={onOpenQuickGoal}>
              <Plus size={13} />
              派发新任务
            </button>
          </div>
        </div>

        {/* 2. PENDING HUMAN DECISIONS (ONLY WHEN PRESENT) */}
        {approvals.length > 0 && (
          <div
            className="glass-card"
            style={{
              padding: '14px 18px',
              borderRadius: 14,
              border: '1px solid rgba(245, 158, 11, 0.45)',
              display: 'flex',
              flexDirection: 'column',
              gap: 10,
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, fontWeight: 700, fontSize: 14 }}>
              <AlertTriangle size={15} className="accent-amber" />
              <span>需要你拍板 ({approvals.length})</span>
            </div>
            {approvals.map((apr) => {
              const aObj = (apr.args && typeof apr.args === 'object' ? apr.args : {}) as Record<string, unknown>;
              const cmd = typeof aObj.command === 'string' ? aObj.command : '';
              const host = typeof aObj.host === 'string' ? aObj.host : '';
              return (
              <div
                key={apr.approval_id}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 12,
                  padding: '8px 12px',
                  borderRadius: 10,
                  background: 'rgba(245, 158, 11, 0.08)',
                }}
              >
                <div style={{ fontSize: 13, minWidth: 0 }}>
                  <strong>{resolveName(apr.node_id)}</strong>
                  {host ? ` (${host})` : ''} 请求执行{' '}
                  <code className="mono">{apr.tool_id}</code>
                  {cmd && (
                    <div className="mono" style={{ fontSize: 11.5, opacity: 0.85, marginTop: 3, wordBreak: 'break-all' }}>
                      $ {cmd}
                    </div>
                  )}
                </div>
                {onResolveApproval && (
                  <div style={{ display: 'flex', gap: 6, flexShrink: 0 }}>
                    <button
                      type="button"
                      className="btn btn-xs btn-primary"
                      onClick={() => void onResolveApproval(apr.approval_id, 1)}
                    >
                      批准本次
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs btn-emerald"
                      onClick={() => void onResolveApproval(apr.approval_id, 2)}
                    >
                      本会话放行
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs btn-rose"
                      onClick={() => void onResolveApproval(apr.approval_id, 0)}
                    >
                      拒绝
                    </button>
                  </div>
                )}
              </div>
              );
            })}
          </div>
        )}

        {/* 3. WHO IS DOING WHAT RIGHT NOW (COMPACT EMPLOYEE STRIP) */}
        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fill, minmax(300px, 1fr))',
            gap: 12,
          }}
        >
          {activeNodes.map((n) => {
            const st = formatLifecycleComposite(n.lifecycle_state, n.reason_code, false);
            const last = lastMeaningfulByNode[n.node_id];
            return (
              <div
                key={n.node_id}
                className="glass-card"
                style={{
                  padding: '12px 14px',
                  borderRadius: 14,
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 8,
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                    <span className={`status-dot tone-${st.tone}`} />
                    <strong style={{ fontSize: 14 }}>{resolveName(n.node_id)}</strong>
                    <span className={`badge tone-${st.tone}`} style={{ fontSize: 11 }}>
                      {st.text}
                    </span>
                    <span className="badge tone-cyan mono" style={{ fontSize: 10.5 }} title="当前节点实际运行模型">
                      {n.runtime_control?.active_model || n.runtime_control?.model_override || '模型待上报'}
                    </span>
                    {n.runtime_control?.service_tier && (
                      <span
                        className="badge tone-amber mono"
                        style={{ fontSize: 10.5 }}
                        title="当前模型服务档位（Service Tier）"
                      >
                        ⚡ {n.runtime_control.service_tier}
                      </span>
                    )}
                  </div>
                  <div style={{ display: 'flex', gap: 6 }}>
                    {n.lifecycle_state === 5 && onWakeNode && (
                      <button
                        type="button"
                        className="btn btn-xs btn-primary"
                        onClick={() => void onWakeNode(n.node_id)}
                      >
                        ☀️ 唤醒
                      </button>
                    )}
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => onOpenNodeChat(n.node_id)}
                    >
                      <MessageSquare size={11} />
                      对话
                    </button>
                  </div>
                </div>
                <div style={{ fontSize: 12.5, opacity: 0.85, lineHeight: 1.5 }}>
                  {n.lifecycle_state === 3
                    ? '⚡ 正在处理当前任务中…'
                    : last
                      ? `最近动态（${formatRelTime(last.ts)}）：${last.text}`
                      : '暂无进行中的工作，等待你的新指令。'}
                </div>
              </div>
            );
          })}
        </div>

        {/* 4. HUMAN-READABLE WORK BRIEF LIST (GROUPED BY TASK / DIRECTIVE) */}
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', gap: 10 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Sparkles size={15} className="accent-cyan" />
            <span style={{ fontSize: 15, fontWeight: 700 }}>按“事”汇总的工作汇报</span>
            <span style={{ fontSize: 12, opacity: 0.65 }}>
              已过滤底层思考日志与环境杂音，只看起因、分工与结果
            </span>
          </div>

          <div className="segmented-pill">
            <button
              type="button"
              className={`seg-btn ${filter === 'all_work' ? 'active' : ''}`}
              onClick={() => setFilter('all_work')}
            >
              全部 ({workCards.length})
            </button>
            <button
              type="button"
              className={`seg-btn ${filter === 'human' ? 'active' : ''}`}
              onClick={() => setFilter('human')}
            >
              👤 我派发 ({workCards.filter((c) => c.origin === 'human').length})
            </button>
            <button
              type="button"
              className={`seg-btn ${filter === 'schedule' ? 'active' : ''}`}
              onClick={() => setFilter('schedule')}
            >
              ⏰ 定时 ({workCards.filter((c) => c.origin === 'schedule').length})
            </button>
            <button
              type="button"
              className={`seg-btn ${filter === 'agent' ? 'active' : ''}`}
              onClick={() => setFilter('agent')}
            >
              🤖 员工自建 ({workCards.filter((c) => c.origin === 'agent').length})
            </button>
          </div>
        </div>

        {filteredCards.length === 0 ? (
          <div className="glass-card" style={{ padding: 28, textAlign: 'center', borderRadius: 14, opacity: 0.8 }}>
            当前筛选下还没有工作记录。点击右上角「派发新任务」或去对话给员工下达明确目标即可开始。
          </div>
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            {filteredCards.map((card) => {
              const statusBadge =
                card.status === 'running'
                  ? { label: '⚡ 进行中', tone: 'cyan' }
                  : card.status === 'failed'
                    ? { label: '❌ 失败/卡住', tone: 'rose' }
                    : { label: '✅ 已完成', tone: 'emerald' };
              const originBadge =
                card.origin === 'human'
                  ? { label: '我派发', icon: <User size={11} />, tone: 'emerald' }
                  : card.origin === 'schedule'
                    ? { label: '定时触发', icon: <Clock size={11} />, tone: 'amber' }
                    : { label: '员工自建', icon: <Bot size={11} />, tone: 'violet' };

              return (
                <div
                  key={card.id}
                  className="glass-card"
                  style={{
                    padding: '14px 18px',
                    borderRadius: 14,
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10, flexWrap: 'wrap' }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
                      <span className={`badge tone-${statusBadge.tone}`}>{statusBadge.label}</span>
                      <span className={`badge tone-${originBadge.tone}`} style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                        {originBadge.icon}
                        {originBadge.label}
                      </span>
                      <strong style={{ fontSize: 14.5 }}>{card.title}</strong>
                    </div>
                    <span className="mono" style={{ fontSize: 11.5, opacity: 0.65 }}>
                      {formatRelTime(card.ts)}
                    </span>
                  </div>

                  {/* Flow chain */}
                  <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap', fontSize: 12, opacity: 0.8 }}>
                    {card.chain.map((step, i) => (
                      <span key={i} style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                        {i > 0 && <span style={{ opacity: 0.5 }}>→</span>}
                        <span
                          style={{
                            padding: '2px 8px',
                            borderRadius: 999,
                            background: 'rgba(15, 23, 42, 0.06)',
                          }}
                        >
                          {step}
                        </span>
                      </span>
                    ))}
                  </div>

                  {/* Plain summary */}
                  <div style={{ fontSize: 13.5, lineHeight: 1.6 }}>
                    {card.status === 'done' && <CheckCircle2 size={13} style={{ display: 'inline', marginRight: 6, verticalAlign: '-2px', color: '#10b981' }} />}
                    {card.summary}
                  </div>

                  {/* Artifacts & actions row */}
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', flexWrap: 'wrap', gap: 8, paddingTop: 2 }}>
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                      {card.artifacts.map((art) => (
                        <button
                          key={art.artifact_id}
                          type="button"
                          className="btn btn-xs"
                          onClick={() => onOpenKanban(card.subtaskId)}
                          title={`查看产出物 ${art.artifact_id}`}
                        >
                          <FileText size={11} />
                          {art.title || art.artifact_id} (v{art.version})
                        </button>
                      ))}
                    </div>

                    <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                      {card.kind === 'goal' && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => onOpenKanban(card.subtaskId)}
                        >
                          查看看板与产出 →
                        </button>
                      )}
                      {card.primaryNodeId && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => onOpenNodeChat(card.primaryNodeId!)}
                        >
                          查看完整对话
                        </button>
                      )}
                    </div>
                  </div>

                  {card.fullDetail && card.fullDetail.length > 90 && (
                    <details style={{ fontSize: 12.5, opacity: 0.85, marginTop: 2 }}>
                      <summary style={{ cursor: 'pointer', fontWeight: 600 }}>展开详细步骤与结论</summary>
                      <pre
                        style={{
                          marginTop: 8,
                          padding: 10,
                          borderRadius: 8,
                          background: 'rgba(15, 23, 42, 0.05)',
                          whiteSpace: 'pre-wrap',
                          wordBreak: 'break-word',
                          fontFamily: 'inherit',
                          fontSize: 12.5,
                          lineHeight: 1.55,
                        }}
                      >
                        {card.fullDetail}
                      </pre>
                    </details>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
