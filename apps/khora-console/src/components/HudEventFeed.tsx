import type { HudFeedItem } from '../types';

interface HudEventFeedProps {
  items: HudFeedItem[];
  showRawCodes?: boolean;
  statusHeadline?: string;
  onOpenTeamFeed?: () => void;
  onOpenWorkOverview?: () => void;
}

function formatClock(tsSec: number): string {
  const d = new Date(tsSec * 1000);
  const hh = String(d.getHours()).padStart(2, '0');
  const mm = String(d.getMinutes()).padStart(2, '0');
  const ss = String(d.getSeconds()).padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

function isTechnicalSyncNoise(item: HudFeedItem): boolean {
  const t = item.text;
  return (
    t.startsWith('[floorplan]') ||
    t.startsWith('[shelter]') ||
    t.startsWith('[studio] 已同步') ||
    t.startsWith('[khorad] 已建立实时 WS') ||
    t.startsWith('[ext] 文档') ||
    t.includes('指标 ') ||
    t.includes('回合完成 · 返回待命就绪')
  );
}

export function HudEventFeed({
  items,
  showRawCodes = false,
  statusHeadline,
  onOpenTeamFeed,
  onOpenWorkOverview,
}: HudEventFeedProps) {
  const filtered = showRawCodes ? items : items.filter((item) => !isTechnicalSyncNoise(item));
  const visible = filtered.slice(0, showRawCodes ? 60 : 5);

  if (visible.length === 0 && !statusHeadline && !showRawCodes) {
    return null;
  }

  return (
    <aside className="hud-event-feed" aria-label="实时工作态">
      <div className="hud-feed-header-row">
        <span className="hud-feed-header">📋 实时工作态</span>
        <div style={{ display: 'flex', gap: 6 }}>
          {onOpenWorkOverview && (
            <button
              type="button"
              className="hud-feed-more-btn"
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => onOpenWorkOverview()}
            >
              工作总览 →
            </button>
          )}
          {onOpenTeamFeed && (
            <button
              type="button"
              className="hud-feed-more-btn"
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => onOpenTeamFeed()}
            >
              对话 →
            </button>
          )}
        </div>
      </div>
      {statusHeadline && (
        <div
          style={{
            fontSize: 12,
            fontWeight: 600,
            padding: '5px 8px',
            borderRadius: 8,
            background: 'rgba(15, 23, 42, 0.05)',
            marginBottom: visible.length > 0 ? 4 : 0,
          }}
        >
          {statusHeadline}
        </div>
      )}
      {visible.length > 0 && (
        <div
          className="hud-feed-list"
          onWheel={(e) => e.stopPropagation()}
          onPointerDown={(e) => e.stopPropagation()}
        >
          {visible.map((item, idx) => (
            <button
              key={item.id}
              type="button"
              className={`hud-feed-line tone-${item.tone} ${onOpenWorkOverview || onOpenTeamFeed ? 'is-clickable' : ''}`}
              style={{ opacity: idx === 0 ? 1 : Math.max(0.55, 0.96 - Math.min(idx, 6) * 0.08) }}
              onClick={() => (onOpenWorkOverview ?? onOpenTeamFeed)?.()}
              title="点击查看完整工作总览与对话"
            >
              <span className="hud-feed-time mono">{formatClock(item.ts)}</span>
              <span className="hud-feed-text">{item.text}</span>
            </button>
          ))}
        </div>
      )}
    </aside>
  );
}
