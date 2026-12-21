import {
  AlertTriangle,
  Bell,
  Check,
  CheckCheck,
  MessageSquare,
  ShieldAlert,
  X,
} from 'lucide-react';
import type { ApprovalPendingPayload, GoalWithSubtasks, NodeMeta } from '../types';

export interface HumanInboxItem {
  id: string;
  kind: 'human_notice' | 'handoff_loop_reminder' | 'node_alert';
  title: string;
  message: string;
  nodeId?: string;
  urgency: 'info' | 'attention' | 'urgent';
  ts: number;
  read: boolean;
}

interface HumanInboxPopoverProps {
  open: boolean;
  onClose: () => void;
  approvals: ApprovalPendingPayload[];
  items: HumanInboxItem[];
  goals: GoalWithSubtasks[];
  nodes: NodeMeta[];
  onResolveApproval: (approvalId: string, decision: 0 | 1 | 2) => Promise<void>;
  onJumpToNodeChat: (nodeId: string) => void;
  onJumpToKanban: () => void;
  onMarkRead: (id: string) => void;
  onMarkAllRead: () => void;
  onClearRead: () => void;
}

function formatAge(tsSec: number): string {
  const diff = Math.max(0, Math.floor(Date.now() / 1000) - tsSec);
  if (diff < 60) return `${diff}s 前`;
  if (diff < 3600) return `${Math.floor(diff / 60)}m 前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h 前`;
  return `${Math.floor(diff / 86400)}d 前`;
}

export function HumanInboxPopover({
  open,
  onClose,
  approvals,
  items,
  goals,
  nodes,
  onResolveApproval,
  onJumpToNodeChat,
  onJumpToKanban,
  onMarkRead,
  onMarkAllRead,
  onClearRead,
}: HumanInboxPopoverProps) {
  if (!open) return null;

  const failedSubtasks = goals.flatMap((g) =>
    g.subtasks
      .filter((s) => s.status === 5)
      .map((s) => ({ goal: g.goal, subtask: s })),
  );
  const exhaustedNodes = nodes.filter(
    (n) => n.lifecycle_state === 1 && n.reason_code === 201,
  );
  const unreadCount = items.filter((i) => !i.read).length;
  const totalAttention =
    approvals.length + unreadCount + failedSubtasks.length + exhaustedNodes.length;

  return (
    <div
      style={{
        position: 'fixed',
        top: 62,
        right: 18,
        width: 410,
        maxWidth: 'calc(100vw - 24px)',
        maxHeight: 'calc(100vh - 96px)',
        zIndex: 920,
        borderRadius: 16,
        background: 'var(--bg-surface)',
        border: '1px solid var(--border-subtle)',
        boxShadow: '0 20px 50px rgba(15, 23, 42, 0.22)',
        display: 'flex',
        flexDirection: 'column',
        overflow: 'hidden',
      }}
      onClick={(e) => e.stopPropagation()}
    >
      {/* Header */}
      <div
        style={{
          padding: '12px 14px',
          borderBottom: '1px solid var(--border-subtle)',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 8,
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
          <Bell size={15} color="var(--accent-amber)" />
          <strong style={{ fontSize: 13.5 }}>待我关注</strong>
          <span
            className={`badge mono ${totalAttention > 0 ? 'tone-amber' : 'tone-emerald'}`}
            style={{ fontSize: 10.5 }}
          >
            {totalAttention > 0 ? `${totalAttention} 项待处理` : '全部已清'}
          </span>
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          {unreadCount > 0 && (
            <button
              type="button"
              className="btn btn-xs"
              onClick={onMarkAllRead}
              title="全部标为已读"
            >
              <CheckCheck size={11} />
              全部已读
            </button>
          )}
          {items.some((i) => i.read) && (
            <button
              type="button"
              className="btn btn-xs"
              onClick={onClearRead}
              title="清空已读记录"
            >
              清空已读
            </button>
          )}
          <button
            type="button"
            className="btn btn-xs"
            onClick={onClose}
            aria-label="关闭待关注面板"
          >
            <X size={12} />
          </button>
        </div>
      </div>

      {/* Body */}
      <div
        style={{
          flex: 1,
          overflowY: 'auto',
          padding: 12,
          display: 'flex',
          flexDirection: 'column',
          gap: 10,
        }}
      >
        {/* 1. Pending High-Risk Approvals */}
        {approvals.map((ap) => (
          <div
            key={ap.approval_id}
            style={{
              padding: '10px 12px',
              borderRadius: 12,
              background: 'rgba(245, 158, 11, 0.1)',
              border: '1px solid rgba(245, 158, 11, 0.38)',
              display: 'flex',
              flexDirection: 'column',
              gap: 6,
            }}
          >
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
              <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5, fontWeight: 700, fontSize: 12.5 }}>
                <ShieldAlert size={13} color="var(--accent-amber)" />
                审批请求 · {ap.node_id}
              </span>
              <span className="badge tone-amber mono" style={{ fontSize: 10 }}>
                {ap.tool_id}
              </span>
            </div>
            <div
              className="mono"
              style={{
                fontSize: 11,
                color: 'var(--text-secondary)',
                whiteSpace: 'pre-wrap',
                wordBreak: 'break-word',
                maxHeight: 80,
                overflowY: 'auto',
              }}
            >
              {JSON.stringify(ap.args)}
            </div>
            <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
              <button
                type="button"
                className="btn btn-xs btn-emerald"
                onClick={() => void onResolveApproval(ap.approval_id, 0)}
              >
                <Check size={11} />
                批准本次
              </button>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                onClick={() => void onResolveApproval(ap.approval_id, 1)}
              >
                同空间自动放行
              </button>
              <button
                type="button"
                className="btn btn-xs btn-rose"
                onClick={() => void onResolveApproval(ap.approval_id, 2)}
              >
                拒绝
              </button>
            </div>
          </div>
        ))}

        {/* 2. Quota-Exhausted / Failed Subtasks */}
        {exhaustedNodes.map((n) => (
          <div
            key={`ex_${n.node_id}`}
            style={{
              padding: '9px 12px',
              borderRadius: 12,
              background: 'rgba(244, 63, 94, 0.08)',
              border: '1px solid rgba(244, 63, 94, 0.32)',
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 8,
            }}
          >
            <div style={{ fontSize: 12 }}>
              <div style={{ fontWeight: 700, color: 'var(--accent-rose)' }}>
                ⚠️ {n.node_id} 已触发预算/配额熔断
              </div>
              <div style={{ fontSize: 11, color: 'var(--text-muted)', marginTop: 2 }}>
                已停止自动调度，避免继续消耗 Token
              </div>
            </div>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => {
                onJumpToNodeChat(n.node_id);
                onClose();
              }}
            >
              查看
            </button>
          </div>
        ))}

        {failedSubtasks.map(({ goal, subtask }) => (
          <div
            key={`fail_${subtask.subtask_id}`}
            style={{
              padding: '9px 12px',
              borderRadius: 12,
              background: 'rgba(244, 63, 94, 0.08)',
              border: '1px solid rgba(244, 63, 94, 0.3)',
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 8,
            }}
          >
            <div style={{ fontSize: 12, minWidth: 0 }}>
              <div style={{ fontWeight: 700, color: 'var(--accent-rose)' }}>
                ❌ 任务失败需介入 · {subtask.owner_node_id || '未认领'}
              </div>
              <div style={{ fontSize: 11, color: 'var(--text-secondary)', marginTop: 2 }}>
                {goal.objective.slice(0, 60)}
              </div>
            </div>
            <button
              type="button"
              className="btn btn-xs btn-primary"
              onClick={() => {
                onJumpToKanban();
                onClose();
              }}
            >
              去看板
            </button>
          </div>
        ))}

        {/* 3. Agent Notices (`khora_notify_human`) & Non-Blocking Handoff Reminders */}
        {items.map((item) => {
          const borderColor = item.read
            ? 'var(--border-subtle)'
            : item.urgency === 'urgent'
              ? 'rgba(244, 63, 94, 0.42)'
              : item.urgency === 'attention'
                ? 'rgba(245, 158, 11, 0.42)'
                : 'rgba(14, 165, 233, 0.38)';
          const bgColor = item.read
            ? 'var(--bg-surface-subtle)'
            : item.urgency === 'urgent'
              ? 'rgba(244, 63, 94, 0.07)'
              : item.urgency === 'attention'
                ? 'rgba(245, 158, 11, 0.08)'
                : 'rgba(14, 165, 233, 0.06)';
          return (
            <div
              key={item.id}
              style={{
                padding: '10px 12px',
                borderRadius: 12,
                background: bgColor,
                border: `1px solid ${borderColor}`,
                opacity: item.read ? 0.72 : 1,
                display: 'flex',
                flexDirection: 'column',
                gap: 6,
              }}
            >
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', gap: 6 }}>
                <span style={{ fontWeight: 700, fontSize: 12.5, display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                  {item.kind === 'handoff_loop_reminder' ? (
                    <AlertTriangle size={13} color="var(--accent-amber)" />
                  ) : (
                    <Bell size={13} color="var(--accent-cyan)" />
                  )}
                  {item.title}
                </span>
                <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)', flexShrink: 0 }}>
                  {formatAge(item.ts)}
                </span>
              </div>
              {item.message && (
                <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', lineHeight: 1.45, whiteSpace: 'pre-wrap' }}>
                  {item.message}
                </div>
              )}
              <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                {item.nodeId && (
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    onClick={() => {
                      onMarkRead(item.id);
                      onJumpToNodeChat(item.nodeId!);
                      onClose();
                    }}
                  >
                    <MessageSquare size={10} />
                    去回复 {item.nodeId}
                  </button>
                )}
                {!item.read && (
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => onMarkRead(item.id)}
                  >
                    标为已读
                  </button>
                )}
              </div>
            </div>
          );
        })}

        {approvals.length === 0 &&
          failedSubtasks.length === 0 &&
          exhaustedNodes.length === 0 &&
          items.length === 0 && (
            <div
              style={{
                padding: '28px 16px',
                textAlign: 'center',
                color: 'var(--text-muted)',
                fontSize: 12.5,
              }}
            >
              🎉 暂无需要你拍板的事项。<br />
              <span style={{ fontSize: 11 }}>
                当 Agent 主动调用 <code>khora_notify_human</code>、请求高危审批或出现高频往返时，会汇总在这里。
              </span>
            </div>
          )}
      </div>
    </div>
  );
}
