import { useEffect, useMemo, useState } from 'react';
import {
  CalendarClock,
  ChevronDown,
  ChevronUp,
  Clock,
  Edit3,
  Pause,
  Play,
  Plus,
  Repeat,
  Save,
  Sparkles,
  Target,
  Trash2,
  X,
  Zap,
} from 'lucide-react';
import type {
  CreateScheduledTaskBody,
  NodeMeta,
  PatchScheduledTaskBody,
  ScheduledTask,
  Space,
} from '../types';
import { MarkdownBlock } from './MarkdownBlock';

interface SchedulesPanelProps {
  scheduledTasks: ScheduledTask[];
  spaces: Space[];
  nodes: NodeMeta[];
  onCreateSchedule?: (body: CreateScheduledTaskBody) => Promise<void>;
  onPatchSchedule?: (taskId: string, body: PatchScheduledTaskBody) => Promise<void>;
  onCancelSchedule?: (taskId: string) => Promise<void>;
}

type ScheduleMode = 'recurring_goal' | 'wakeup';
type CadenceKind = 'daily' | 'interval' | 'once';
type FilterTab = 'active' | 'all' | 'paused' | 'completed';

interface ParsedScheduleContent {
  mode: ScheduleMode;
  title: string;
  detail: string;
  autoPlan: boolean;
}

function parseScheduleContent(raw: string): ParsedScheduleContent {
  const trimmed = raw.trim();
  if (trimmed.startsWith('{')) {
    try {
      const obj = JSON.parse(trimmed) as {
        kind?: string;
        objective?: string;
        acceptance_criteria?: string;
        auto_plan?: boolean;
      };
      if (obj && obj.kind === 'recurring_goal' && typeof obj.objective === 'string') {
        return {
          mode: 'recurring_goal',
          title: obj.objective.trim() || '定时无人值守目标',
          detail: typeof obj.acceptance_criteria === 'string' ? obj.acceptance_criteria.trim() : '',
          autoPlan: obj.auto_plan !== false,
        };
      }
    } catch {
      // fall back to plain wakeup
    }
  }
  const firstLine = trimmed.split(/\r?\n/)[0]?.trim() || '定时唤醒任务';
  const title = firstLine.length > 76 ? `${firstLine.slice(0, 76)}…` : firstLine;
  return {
    mode: 'wakeup',
    title,
    detail: trimmed,
    autoPlan: false,
  };
}

function encodeScheduleContent(
  mode: ScheduleMode,
  title: string,
  detail: string,
  autoPlan = true,
): string {
  if (mode === 'recurring_goal') {
    const payload: Record<string, unknown> = {
      kind: 'recurring_goal',
      objective: title.trim(),
      auto_plan: autoPlan,
    };
    if (detail.trim()) {
      payload.acceptance_criteria = detail.trim();
    }
    return JSON.stringify(payload);
  }
  return detail.trim() || title.trim();
}

function isCompletedOneShot(t: ScheduledTask): boolean {
  return !t.enabled && t.repeat_interval_sec === 0 && Boolean(t.last_run_ts);
}

function formatRepeatLabel(sec: number): string {
  if (sec <= 0) return '仅执行一次';
  if (sec === 86400) return '每天 1 次';
  if (sec % 86400 === 0) return `每 ${sec / 86400} 天`;
  if (sec % 3600 === 0) return `每 ${sec / 3600} 小时`;
  if (sec >= 3600) return `每 ${(sec / 3600).toFixed(1)} 小时`;
  if (sec % 60 === 0) return `每 ${sec / 60} 分钟`;
  return `每 ${sec} 秒`;
}

function formatClockLabel(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  const now = new Date();
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  const sameDay =
    d.getFullYear() === now.getFullYear() &&
    d.getMonth() === now.getMonth() &&
    d.getDate() === now.getDate();
  if (sameDay) return `今天 ${hh}:${mm}`;
  const tomorrow = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  if (
    d.getFullYear() === tomorrow.getFullYear() &&
    d.getMonth() === tomorrow.getMonth() &&
    d.getDate() === tomorrow.getDate()
  ) {
    return `明天 ${hh}:${mm}`;
  }
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (
    d.getFullYear() === yesterday.getFullYear() &&
    d.getMonth() === yesterday.getMonth() &&
    d.getDate() === yesterday.getDate()
  ) {
    return `昨天 ${hh}:${mm}`;
  }
  const mo = String(d.getMonth() + 1).padStart(2, '0');
  const da = String(d.getDate()).padStart(2, '0');
  return `${mo}-${da} ${hh}:${mm}`;
}

function formatRelativeCountdown(tsSec: number, nowSec: number): string {
  const diff = tsSec - nowSec;
  if (diff <= 0) return '即将触发';
  if (diff < 60) return `${diff} 秒后`;
  const mins = Math.floor(diff / 60);
  if (mins < 60) return `${mins} 分钟后`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hours < 24) {
    return remMins > 0 ? `${hours} 小时 ${remMins} 分钟后` : `${hours} 小时后`;
  }
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours > 0 ? `${days} 天 ${remHours} 小时后` : `${days} 天后`;
}

function computeNextDailyTs(hhmm: string): number {
  const [hStr, mStr] = hhmm.split(':');
  const h = Number(hStr);
  const m = Number(mStr);
  const now = new Date();
  const target = new Date(
    now.getFullYear(),
    now.getMonth(),
    now.getDate(),
    Number.isFinite(h) ? h : 23,
    Number.isFinite(m) ? m : 0,
    0,
    0,
  );
  if (target.getTime() <= now.getTime() + 15_000) {
    target.setDate(target.getDate() + 1);
  }
  return Math.floor(target.getTime() / 1000);
}

function toLocalDatetimeInput(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  const yyyy = d.getFullYear();
  const mo = String(d.getMonth() + 1).padStart(2, '0');
  const da = String(d.getDate()).padStart(2, '0');
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  return `${yyyy}-${mo}-${da}T${hh}:${mm}`;
}

function toLocalTimeHHMM(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  return `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export function SchedulesPanel({
  scheduledTasks,
  spaces,
  nodes,
  onCreateSchedule,
  onPatchSchedule,
  onCancelSchedule,
}: SchedulesPanelProps) {
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const id = window.setInterval(() => setNowSec(Math.floor(Date.now() / 1000)), 30_000);
    return () => window.clearInterval(id);
  }, []);

  const [filterTab, setFilterTab] = useState<FilterTab>('active');
  const [showCreateForm, setShowCreateForm] = useState(false);
  const [expandedIds, setExpandedIds] = useState<Record<string, boolean>>({});
  const [editingTaskId, setEditingTaskId] = useState<string | null>(null);
  const [busyTaskId, setBusyTaskId] = useState<string | null>(null);
  const [purgingDone, setPurgingDone] = useState(false);

  // Create form state
  const [createMode, setCreateMode] = useState<ScheduleMode>('recurring_goal');
  const [createCadence, setCreateCadence] = useState<CadenceKind>('daily');
  const [createDailyTime, setCreateDailyTime] = useState('23:00');
  const [createIntervalMin, setCreateIntervalMin] = useState(360);
  const [createOnceAt, setCreateOnceAt] = useState(() =>
    toLocalDatetimeInput(Math.floor(Date.now() / 1000) + 600),
  );
  const [createSpaceId, setCreateSpaceId] = useState(
    spaces[1]?.space_id ?? spaces[0]?.space_id ?? 'sp_global',
  );
  const [createOwner, setCreateOwner] = useState(nodes[0]?.node_id ?? '');
  const [createTitle, setCreateTitle] = useState('');
  const [createDetail, setCreateDetail] = useState('');
  const [creating, setCreating] = useState(false);

  // Edit form state
  const [editMode, setEditMode] = useState<ScheduleMode>('wakeup');
  const [editOwner, setEditOwner] = useState('');
  const [editTitle, setEditTitle] = useState('');
  const [editDetail, setEditDetail] = useState('');
  const [editCadence, setEditCadence] = useState<CadenceKind>('daily');
  const [editDailyTime, setEditDailyTime] = useState('23:00');
  const [editIntervalMin, setEditIntervalMin] = useState(360);
  const [editOnceAt, setEditOnceAt] = useState('');

  useEffect(() => {
    if (!createOwner && nodes.length > 0) {
      setCreateOwner(nodes[0].node_id);
    }
  }, [nodes, createOwner]);

  const stats = useMemo(() => {
    let active = 0;
    let paused = 0;
    let completed = 0;
    let recurringGoals = 0;
    for (const t of scheduledTasks) {
      const parsed = parseScheduleContent(t.content);
      if (parsed.mode === 'recurring_goal' && t.enabled) recurringGoals += 1;
      if (t.enabled) active += 1;
      else if (isCompletedOneShot(t)) completed += 1;
      else paused += 1;
    }
    return { active, paused, completed, recurringGoals, total: scheduledTasks.length };
  }, [scheduledTasks]);

  const sortedTasks = useMemo(() => {
    const filtered = scheduledTasks.filter((t) => {
      if (filterTab === 'active') return t.enabled;
      if (filterTab === 'paused') return !t.enabled && !isCompletedOneShot(t);
      if (filterTab === 'completed') return isCompletedOneShot(t);
      return true;
    });
    return [...filtered].sort((a, b) => {
      if (a.enabled !== b.enabled) return a.enabled ? -1 : 1;
      if (a.enabled && b.enabled) return a.start_at_ts - b.start_at_ts;
      return (b.last_run_ts ?? b.created_at) - (a.last_run_ts ?? a.created_at);
    });
  }, [scheduledTasks, filterTab]);

  // If active tab is empty on first load while there are other items, gently allow viewing all
  const resolvedCreateStartTs = useMemo(() => {
    if (createCadence === 'daily') return computeNextDailyTs(createDailyTime);
    if (createCadence === 'once') {
      const parsed = Math.floor(new Date(createOnceAt).getTime() / 1000);
      return Number.isFinite(parsed) && parsed > nowSec ? parsed : nowSec + 60;
    }
    return nowSec + 60;
  }, [createCadence, createDailyTime, createOnceAt, nowSec]);

  const resolvedCreateRepeatSec = useMemo(() => {
    if (createCadence === 'daily') return 86400;
    if (createCadence === 'once') return 0;
    return Math.max(60, Math.round(createIntervalMin * 60));
  }, [createCadence, createIntervalMin]);

  const handleCreateSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!onCreateSchedule || !createOwner) return;
    const content = encodeScheduleContent(createMode, createTitle, createDetail, true);
    if (!content.trim()) return;
    setCreating(true);
    try {
      await onCreateSchedule({
        space_id: createSpaceId,
        owner_node_id: createOwner,
        content,
        start_at_ts: resolvedCreateStartTs,
        repeat_interval_sec: resolvedCreateRepeatSec,
      });
      setCreateTitle('');
      setCreateDetail('');
      setShowCreateForm(false);
      setFilterTab('active');
    } finally {
      setCreating(false);
    }
  };

  const startEditing = (task: ScheduledTask) => {
    const parsed = parseScheduleContent(task.content);
    setEditingTaskId(task.task_id);
    setEditMode(parsed.mode);
    setEditOwner(task.owner_node_id);
    setEditTitle(parsed.title);
    setEditDetail(parsed.mode === 'recurring_goal' ? parsed.detail : task.content);
    if (task.repeat_interval_sec === 86400) {
      setEditCadence('daily');
      setEditDailyTime(toLocalTimeHHMM(task.start_at_ts));
    } else if (task.repeat_interval_sec > 0) {
      setEditCadence('interval');
      setEditIntervalMin(Math.max(1, Math.round(task.repeat_interval_sec / 60)));
    } else {
      setEditCadence('once');
    }
    setEditOnceAt(toLocalDatetimeInput(Math.max(task.start_at_ts, nowSec + 60)));
  };

  const handleSaveEdit = async (task: ScheduledTask) => {
    if (!onPatchSchedule) return;
    const nextContent = encodeScheduleContent(editMode, editTitle, editDetail, true);
    if (!nextContent.trim()) return;
    let nextStartTs = task.start_at_ts;
    let nextRepeatSec = task.repeat_interval_sec;
    if (editCadence === 'daily') {
      nextStartTs = computeNextDailyTs(editDailyTime);
      nextRepeatSec = 86400;
    } else if (editCadence === 'interval') {
      nextRepeatSec = Math.max(60, Math.round(editIntervalMin * 60));
      const parsedDt = Math.floor(new Date(editOnceAt).getTime() / 1000);
      if (Number.isFinite(parsedDt) && parsedDt > nowSec) {
        nextStartTs = parsedDt;
      }
    } else {
      nextRepeatSec = 0;
      const parsedDt = Math.floor(new Date(editOnceAt).getTime() / 1000);
      if (Number.isFinite(parsedDt) && parsedDt > nowSec) {
        nextStartTs = parsedDt;
      }
    }

    setBusyTaskId(task.task_id);
    try {
      await onPatchSchedule(task.task_id, {
        owner_node_id: editOwner || task.owner_node_id,
        content: nextContent,
        start_at_ts: nextStartTs,
        repeat_interval_sec: nextRepeatSec,
      });
      setEditingTaskId(null);
    } finally {
      setBusyTaskId(null);
    }
  };

  const handlePurgeCompleted = async () => {
    if (!onCancelSchedule) return;
    const doneTasks = scheduledTasks.filter(isCompletedOneShot);
    if (doneTasks.length === 0) return;
    setPurgingDone(true);
    try {
      for (const t of doneTasks) {
        await onCancelSchedule(t.task_id);
      }
    } finally {
      setPurgingDone(false);
    }
  };

  const toggleExpand = (taskId: string) => {
    setExpandedIds((prev) => ({ ...prev, [taskId]: !prev[taskId] }));
  };

  const canSubmitCreate =
    Boolean(createOwner) &&
    (createMode === 'recurring_goal' ? Boolean(createTitle.trim()) : Boolean(createDetail.trim()));

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      {/* Top Header & KPI Strip */}
      <section className="card">
        <div className="card-header" style={{ alignItems: 'center' }}>
          <div>
            <div className="card-title">
              <CalendarClock size={16} color="var(--accent-amber)" />
              定时任务调度中心
            </div>
            <div className="card-subtitle">
              管理周期性无人值守目标（Auto-DAG）与定点员工唤醒任务，支持定点时刻、在线编辑与一键清理历史
            </div>
          </div>
          <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
            {stats.completed > 0 && onCancelSchedule && (
              <button
                type="button"
                className="btn btn-xs"
                disabled={purgingDone}
                onClick={() => void handlePurgeCompleted()}
                title="删除所有已执行完的一次性历史任务，保持列表整洁"
              >
                <Trash2 size={12} />
                {purgingDone ? '清理中…' : `清理已完成 (${stats.completed})`}
              </button>
            )}
            {onCreateSchedule && (
              <button
                type="button"
                className={`btn btn-sm ${showCreateForm ? '' : 'btn-primary'}`}
                onClick={() => setShowCreateForm((v) => !v)}
              >
                {showCreateForm ? <X size={13} /> : <Plus size={13} />}
                {showCreateForm ? '收起表单' : '新建定时任务'}
              </button>
            )}
          </div>
        </div>

        {/* 4-column summary strip */}
        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit, minmax(140px, 1fr))',
            gap: 8,
            marginBottom: showCreateForm ? 12 : 0,
          }}
        >
          <div
            style={{
              padding: '10px 12px',
              borderRadius: 10,
              background: 'rgba(16, 185, 129, 0.08)',
              border: '1px solid rgba(16, 185, 129, 0.25)',
            }}
          >
            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>运行中计划</div>
            <div style={{ fontSize: 20, fontWeight: 800, color: 'var(--accent-emerald)', marginTop: 2 }}>
              {stats.active}
            </div>
          </div>
          <div
            style={{
              padding: '10px 12px',
              borderRadius: 10,
              background: 'rgba(14, 165, 233, 0.08)',
              border: '1px solid rgba(14, 165, 233, 0.25)',
            }}
          >
            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>无人值守周期目标</div>
            <div style={{ fontSize: 20, fontWeight: 800, color: 'var(--accent-blue)', marginTop: 2 }}>
              {stats.recurringGoals}
            </div>
          </div>
          <div
            style={{
              padding: '10px 12px',
              borderRadius: 10,
              background: 'rgba(245, 158, 11, 0.08)',
              border: '1px solid rgba(245, 158, 11, 0.25)',
            }}
          >
            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>已暂停</div>
            <div style={{ fontSize: 20, fontWeight: 800, color: 'var(--accent-amber)', marginTop: 2 }}>
              {stats.paused}
            </div>
          </div>
          <div
            style={{
              padding: '10px 12px',
              borderRadius: 10,
              background: 'var(--bg-surface-subtle)',
              border: '1px solid var(--border-subtle)',
            }}
          >
            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>已完成一次性历史</div>
            <div style={{ fontSize: 20, fontWeight: 800, color: 'var(--text-secondary)', marginTop: 2 }}>
              {stats.completed}
            </div>
          </div>
        </div>

        {/* Collapsible Create Form */}
        {showCreateForm && onCreateSchedule && (
          <form
            onSubmit={(e) => void handleCreateSubmit(e)}
            style={{
              display: 'flex',
              flexDirection: 'column',
              gap: 10,
              padding: 14,
              borderRadius: 12,
              background: 'var(--bg-surface-subtle)',
              border: '1px solid rgba(14, 165, 233, 0.3)',
            }}
          >
            {/* Mode Switch */}
            <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
              <span style={{ fontSize: 12, fontWeight: 600, color: 'var(--text-secondary)' }}>任务类型：</span>
              <button
                type="button"
                className={`btn btn-xs ${createMode === 'recurring_goal' ? 'btn-primary' : ''}`}
                onClick={() => setCreateMode('recurring_goal')}
              >
                <Target size={12} />
                周期无人值守目标 (Auto-DAG)
              </button>
              <button
                type="button"
                className={`btn btn-xs ${createMode === 'wakeup' ? 'btn-primary' : ''}`}
                onClick={() => setCreateMode('wakeup')}
              >
                <Zap size={12} />
                定点唤醒单员工
              </button>
            </div>

            {/* Cadence & Target Grid */}
            <div
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(auto-fit, minmax(150px, 1fr))',
                gap: 8,
                alignItems: 'end',
              }}
            >
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>触发规律</span>
                <select
                  className="select"
                  value={createCadence}
                  onChange={(e) => setCreateCadence(e.target.value as CadenceKind)}
                >
                  <option value="daily">每天固定时刻</option>
                  <option value="interval">按固定间隔循环</option>
                  <option value="once">指定时间执行一次</option>
                </select>
              </label>

              {createCadence === 'daily' && (
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>每天几点（本地时间）</span>
                  <input
                    type="time"
                    className="input mono"
                    value={createDailyTime}
                    onChange={(e) => setCreateDailyTime(e.target.value)}
                  />
                </label>
              )}

              {createCadence === 'interval' && (
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>间隔周期</span>
                  <select
                    className="select"
                    value={createIntervalMin}
                    onChange={(e) => setCreateIntervalMin(Number(e.target.value))}
                  >
                    <option value={15}>每 15 分钟</option>
                    <option value={60}>每 1 小时</option>
                    <option value={180}>每 3 小时</option>
                    <option value={360}>每 6 小时</option>
                    <option value={720}>每 12 小时</option>
                    <option value={1440}>每 24 小时</option>
                  </select>
                </label>
              )}

              {createCadence === 'once' && (
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>执行时间</span>
                  <input
                    type="datetime-local"
                    className="input mono"
                    value={createOnceAt}
                    onChange={(e) => setCreateOnceAt(e.target.value)}
                  />
                </label>
              )}

              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>协作空间</span>
                <select
                  className="select mono"
                  value={createSpaceId}
                  onChange={(e) => setCreateSpaceId(e.target.value)}
                >
                  {spaces.map((s) => (
                    <option key={s.space_id} value={s.space_id}>
                      {s.space_id}
                    </option>
                  ))}
                </select>
              </label>

              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>{createMode === 'recurring_goal' ? '牵头 Planner 员工' : '目标唤醒员工'}</span>
                <select
                  className="select mono"
                  value={createOwner}
                  onChange={(e) => setCreateOwner(e.target.value)}
                >
                  {nodes.map((n) => (
                    <option key={n.node_id} value={n.node_id}>
                      {n.node_id}
                    </option>
                  ))}
                </select>
              </label>
            </div>

            {createMode === 'recurring_goal' ? (
              <>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>目标标题（一句话描述本次定时要达成的目标）</span>
                  <input
                    className="input"
                    value={createTitle}
                    onChange={(e) => setCreateTitle(e.target.value)}
                    placeholder="例如：每晚 23:00 巡检全仓库 Open Issues，修复新问题并关闭已解决存量"
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>执行范围与验收标准（可选，支持 Markdown）</span>
                  <textarea
                    className="input"
                    rows={4}
                    style={{ resize: 'vertical', lineHeight: 1.5 }}
                    value={createDetail}
                    onChange={(e) => setCreateDetail(e.target.value)}
                    placeholder="填写分支约束、验收标准、通知条件等详细要求…"
                  />
                </label>
              </>
            ) : (
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                <span>定时唤醒指令</span>
                <textarea
                  className="input"
                  rows={3}
                  style={{ resize: 'vertical', lineHeight: 1.5 }}
                  value={createDetail}
                  onChange={(e) => setCreateDetail(e.target.value)}
                  placeholder="例如：每 6 小时只读巡检本机日志，发现新异常时通过 khora_notify_human 汇报，正常静默。"
                />
              </label>
            )}

            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 8,
                flexWrap: 'wrap',
              }}
            >
              <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                📅 首次触发：{formatClockLabel(resolvedCreateStartTs)}（
                {formatRelativeCountdown(resolvedCreateStartTs, nowSec)}） ·{' '}
                {formatRepeatLabel(resolvedCreateRepeatSec)}
              </span>
              <div style={{ display: 'flex', gap: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setShowCreateForm(false)}
                >
                  取消
                </button>
                <button
                  type="submit"
                  className="btn btn-primary btn-sm"
                  disabled={creating || !canSubmitCreate}
                >
                  <Plus size={13} />
                  {creating ? '创建中…' : '创建计划'}
                </button>
              </div>
            </div>
          </form>
        )}
      </section>

      {/* Filter Bar + Task Cards */}
      <section className="card">
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
            flexWrap: 'wrap',
            marginBottom: 12,
          }}
        >
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            {(
              [
                { key: 'active', label: `运行中 (${stats.active})` },
                { key: 'paused', label: `已暂停 (${stats.paused})` },
                { key: 'completed', label: `已完成历史 (${stats.completed})` },
                { key: 'all', label: `全部 (${stats.total})` },
              ] as Array<{ key: FilterTab; label: string }>
            ).map((tab) => {
              const active = filterTab === tab.key;
              return (
                <button
                  key={tab.key}
                  type="button"
                  className={`btn btn-xs ${active ? 'btn-primary' : ''}`}
                  onClick={() => setFilterTab(tab.key)}
                >
                  {tab.label}
                </button>
              );
            })}
          </div>
          <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
            /v1/schedules · 按下次触发时间排序
          </span>
        </div>

        {sortedTasks.length === 0 ? (
          <div
            style={{
              textAlign: 'center',
              padding: '28px 16px',
              color: 'var(--text-muted)',
              fontSize: 12.5,
              borderRadius: 10,
              border: '1px dashed var(--border-subtle)',
            }}
          >
            {filterTab === 'active'
              ? '当前没有运行中的定时任务，可点击右上角「新建定时任务」或切换到其他状态查看。'
              : filterTab === 'paused'
                ? '没有已暂停的定时任务。'
                : filterTab === 'completed'
                  ? '没有已结束的一次性历史任务。'
                  : '暂无任何定时任务。'}
          </div>
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
            {sortedTasks.map((t) => {
              const parsed = parseScheduleContent(t.content);
              const doneOneShot = isCompletedOneShot(t);
              const isExpanded = Boolean(expandedIds[t.task_id]);
              const isEditing = editingTaskId === t.task_id;
              const isBusy = busyTaskId === t.task_id;
              const isAgentCreated =
                Boolean(t.created_by) && !/^(admin|client|operator)($|_)/i.test(t.created_by);
              const hasExpandableDetail =
                parsed.mode === 'recurring_goal'
                  ? Boolean(parsed.detail)
                  : parsed.detail.length > 76 || parsed.detail.includes('\n');

              return (
                <div
                  key={t.task_id}
                  style={{
                    borderRadius: 12,
                    border: t.enabled
                      ? '1px solid rgba(16, 185, 129, 0.28)'
                      : '1px solid var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                    padding: '12px 14px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                    opacity: doneOneShot ? 0.78 : 1,
                  }}
                >
                  {/* Row 1: Badges + Action Buttons */}
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 8,
                      flexWrap: 'wrap',
                    }}
                  >
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                      <span
                        className={`badge ${
                          t.enabled ? 'tone-emerald' : doneOneShot ? 'tone-slate' : 'tone-amber'
                        }`}
                      >
                        {t.enabled ? '运行中' : doneOneShot ? '已完成' : '已暂停'}
                      </span>
                      <span
                        className={`badge ${
                          parsed.mode === 'recurring_goal' ? 'tone-blue' : 'tone-cyan'
                        }`}
                      >
                        {parsed.mode === 'recurring_goal' ? (
                          <>
                            <Target size={11} style={{ marginRight: 3 }} />
                            周期目标
                          </>
                        ) : (
                          <>
                            <Zap size={11} style={{ marginRight: 3 }} />
                            定时唤醒
                          </>
                        )}
                      </span>
                      <span className="badge tone-neutral mono">{t.space_id}</span>
                      <span className="mono" style={{ fontSize: 12, fontWeight: 700 }}>
                        {t.owner_node_id}
                      </span>
                      {isAgentCreated && (
                        <span className="badge tone-cyan mono" title="由 Agent 通过 MCP 自主创建">
                          <Sparkles size={10} style={{ marginRight: 3 }} />
                          Agent 自建 · {t.created_by}
                        </span>
                      )}
                    </div>

                    <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                      {onPatchSchedule && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={isBusy}
                          onClick={() => (isEditing ? setEditingTaskId(null) : startEditing(t))}
                        >
                          {isEditing ? <X size={11} /> : <Edit3 size={11} />}
                          {isEditing ? '取消编辑' : '编辑提示词/排期'}
                        </button>
                      )}
                      {onPatchSchedule && !doneOneShot && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          disabled={isBusy}
                          onClick={() => {
                            setBusyTaskId(t.task_id);
                            void onPatchSchedule(t.task_id, { enabled: !t.enabled }).finally(() =>
                              setBusyTaskId(null),
                            );
                          }}
                        >
                          {t.enabled ? <Pause size={11} /> : <Play size={11} />}
                          {t.enabled ? '暂停' : '启用'}
                        </button>
                      )}
                      {onCreateSchedule && !doneOneShot && (
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          disabled={isBusy}
                          title="不改变原定时计划，立即单独触发一次试跑"
                          onClick={() => {
                            if (
                              !window.confirm(
                                `确认立即触发一次「${parsed.title.slice(0, 40)}」试跑吗？（不影响原有定时计划）`,
                              )
                            ) {
                              return;
                            }
                            setBusyTaskId(t.task_id);
                            void onCreateSchedule({
                              space_id: t.space_id,
                              owner_node_id: t.owner_node_id,
                              content: t.content,
                              start_at_ts: Math.floor(Date.now() / 1000) + 1,
                              repeat_interval_sec: 0,
                            }).finally(() => setBusyTaskId(null));
                          }}
                        >
                          <Play size={11} />
                          立即试跑
                        </button>
                      )}
                      {onCancelSchedule && (
                        <button
                          type="button"
                          className="btn btn-xs btn-rose"
                          disabled={isBusy}
                          onClick={() => {
                            setBusyTaskId(t.task_id);
                            void onCancelSchedule(t.task_id).finally(() => setBusyTaskId(null));
                          }}
                        >
                          <Trash2 size={11} />
                          删除
                        </button>
                      )}
                    </div>
                  </div>

                  {/* Row 2: Clean Human Title */}
                  {!isEditing && (
                    <div
                      style={{
                        fontSize: 13.5,
                        fontWeight: 650,
                        lineHeight: 1.45,
                        color: 'var(--text-primary)',
                      }}
                    >
                      {parsed.title}
                    </div>
                  )}

                  {/* Row 3: Timing & Cadence Metadata */}
                  {!isEditing && (
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 10,
                        flexWrap: 'wrap',
                        fontSize: 11.5,
                        color: 'var(--text-muted)',
                      }}
                    >
                      <div style={{ display: 'flex', gap: 14, flexWrap: 'wrap', alignItems: 'center' }}>
                        <span className="mono" style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                          <Clock size={12} color="var(--accent-amber)" />
                          {t.enabled ? (
                            <>
                              下次：<strong style={{ color: 'var(--text-primary)' }}>{formatClockLabel(t.start_at_ts)}</strong>
                              <span>（{formatRelativeCountdown(t.start_at_ts, nowSec)}）</span>
                            </>
                          ) : doneOneShot ? (
                            <span>一次性任务已执行完毕</span>
                          ) : (
                            <span>原定：{formatClockLabel(t.start_at_ts)}</span>
                          )}
                        </span>
                        <span className="mono" style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                          <Repeat size={12} />
                          {formatRepeatLabel(t.repeat_interval_sec)}
                        </span>
                        <span className="mono">
                          上次执行：{t.last_run_ts ? formatClockLabel(t.last_run_ts) : '尚未执行'}
                        </span>
                      </div>

                      {hasExpandableDetail && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => toggleExpand(t.task_id)}
                        >
                          {isExpanded ? <ChevronUp size={12} /> : <ChevronDown size={12} />}
                          {isExpanded ? '收起详情' : '查看详细说明'}
                        </button>
                      )}
                    </div>
                  )}

                  {/* Expanded Detail Drawer (Rendered Markdown, NOT raw JSON!) */}
                  {!isEditing && isExpanded && hasExpandableDetail && (
                    <div
                      style={{
                        marginTop: 4,
                        padding: '10px 12px',
                        borderRadius: 10,
                        background: 'var(--bg-surface)',
                        border: '1px solid var(--border-subtle)',
                      }}
                    >
                      <MarkdownBlock text={parsed.detail} />
                      <div
                        className="mono"
                        style={{
                          marginTop: 8,
                          paddingTop: 6,
                          borderTop: '1px dashed var(--border-subtle)',
                          fontSize: 10.5,
                          color: 'var(--text-muted)',
                          display: 'flex',
                          gap: 12,
                          flexWrap: 'wrap',
                        }}
                      >
                        <span>ID: {t.task_id}</span>
                        <span>创建人: {t.created_by || 'admin'}</span>
                        <span>创建于: {new Date(t.created_at * 1000).toLocaleString()}</span>
                        {onPatchSchedule && (
                          <button
                            type="button"
                            className="btn btn-xs"
                            style={{ marginLeft: 'auto' }}
                            onClick={() => startEditing(t)}
                          >
                            <Edit3 size={11} />
                            修改提示词
                          </button>
                        )}
                      </div>
                    </div>
                  )}

                  {/* Inline Edit Form */}
                  {isEditing && onPatchSchedule && (
                    <div
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                        padding: 12,
                        borderRadius: 10,
                        background: 'var(--bg-surface)',
                        border: '1px solid rgba(14, 165, 233, 0.35)',
                      }}
                    >
                      <div
                        style={{
                          display: 'grid',
                          gridTemplateColumns: 'repeat(auto-fit, minmax(145px, 1fr))',
                          gap: 8,
                        }}
                      >
                        <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                          <span>触发规律</span>
                          <select
                            className="select"
                            value={editCadence}
                            onChange={(e) => setEditCadence(e.target.value as CadenceKind)}
                          >
                            <option value="daily">每天固定时刻</option>
                            <option value="interval">按固定间隔循环</option>
                            <option value="once">仅执行一次</option>
                          </select>
                        </label>

                        {editCadence === 'daily' && (
                          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                            <span>每天触发时间</span>
                            <input
                              type="time"
                              className="input mono"
                              value={editDailyTime}
                              onChange={(e) => setEditDailyTime(e.target.value)}
                            />
                          </label>
                        )}

                        {editCadence === 'interval' && (
                          <>
                            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                              <span>重复间隔（分钟）</span>
                              <input
                                type="number"
                                min={1}
                                className="input mono"
                                value={editIntervalMin}
                                onChange={(e) => setEditIntervalMin(Number(e.target.value))}
                              />
                            </label>
                            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                              <span>下次触发时间</span>
                              <input
                                type="datetime-local"
                                className="input mono"
                                value={editOnceAt}
                                onChange={(e) => setEditOnceAt(e.target.value)}
                              />
                            </label>
                          </>
                        )}

                        {editCadence === 'once' && (
                          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                            <span>执行时间</span>
                            <input
                              type="datetime-local"
                              className="input mono"
                              value={editOnceAt}
                              onChange={(e) => setEditOnceAt(e.target.value)}
                            />
                          </label>
                        )}

                        <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                          <span>负责员工</span>
                          <select
                            className="select mono"
                            value={editOwner}
                            onChange={(e) => setEditOwner(e.target.value)}
                          >
                            {nodes.map((n) => (
                              <option key={n.node_id} value={n.node_id}>
                                {n.node_id}
                              </option>
                            ))}
                          </select>
                        </label>
                      </div>

                      {editMode === 'recurring_goal' ? (
                        <>
                          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                            <span>目标标题</span>
                            <input
                              className="input"
                              value={editTitle}
                              onChange={(e) => setEditTitle(e.target.value)}
                            />
                          </label>
                          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                            <span>执行范围与验收标准（Markdown）</span>
                            <textarea
                              className="input"
                              rows={6}
                              style={{ resize: 'vertical', lineHeight: 1.5 }}
                              value={editDetail}
                              onChange={(e) => setEditDetail(e.target.value)}
                            />
                          </label>
                        </>
                      ) : (
                        <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                          <span>唤醒指令内容</span>
                          <textarea
                            className="input"
                            rows={4}
                            style={{ resize: 'vertical', lineHeight: 1.5 }}
                            value={editDetail}
                            onChange={(e) => setEditDetail(e.target.value)}
                          />
                        </label>
                      )}

                      <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 6 }}>
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => setEditingTaskId(null)}
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          disabled={isBusy}
                          onClick={() => void handleSaveEdit(t)}
                        >
                          <Save size={11} />
                          保存修改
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
    </div>
  );
}
