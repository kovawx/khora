import React, { useCallback, useEffect, useState } from 'react';
import { Database, HardDrive, RefreshCw, Save, Trash2 } from 'lucide-react';
import { KhoraRestClient } from '../khoraClient';

interface StorageGovernancePanelProps {
  hubUrl: string;
  token: string;
}

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export const StorageGovernancePanel: React.FC<StorageGovernancePanelProps> = ({
  hubUrl,
  token,
}) => {
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [msgOk, setMsgOk] = useState(true);
  const [data, setData] = useState<Awaited<ReturnType<KhoraRestClient['getWorldStorage']>> | null>(
    null,
  );

  // Editable policy state
  const [eventDays, setEventDays] = useState('30');
  const [eventMaxRows, setEventMaxRows] = useState('50000');
  const [artifactDays, setArtifactDays] = useState('30');
  const [proposalDays, setProposalDays] = useState('30');
  const [coldMemDays, setColdMemDays] = useState('0');
  const [passDays, setPassDays] = useState('7');
  const [compactEventDays, setCompactEventDays] = useState('7');
  const [offloadLargeExt, setOffloadLargeExt] = useState(true);
  const [compactWal, setCompactWal] = useState(true);

  const refresh = useCallback(async () => {
    if (!hubUrl || !token) return;
    setBusy(true);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const res = await client.getWorldStorage();
      setData(res);
      const p = res.policy;
      setEventDays(String(p.event_log_retention_days));
      setEventMaxRows(String(p.event_log_max_rows));
      setArtifactDays(String(p.artifact_retention_days));
      setProposalDays(String(p.resolved_proposal_retention_days));
      setColdMemDays(String(p.cold_memory_retention_days));
      setPassDays(String(p.inactive_pass_retention_days));
      setCompactEventDays(String(p.event_payload_compact_days ?? 7));
      setOffloadLargeExt(Boolean(p.offload_large_ext_docs ?? true));
      setCompactWal(Boolean(p.compact_wal));
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '加载存储统计失败');
    } finally {
      setBusy(false);
    }
  }, [hubUrl, token]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const handleSavePolicy = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      await client.updateWorldRetentionPolicy({
        event_log_retention_days: Math.max(0, Number.parseInt(eventDays, 10) || 0),
        event_log_max_rows: Math.max(0, Number.parseInt(eventMaxRows, 10) || 0),
        artifact_retention_days: Math.max(0, Number.parseInt(artifactDays, 10) || 0),
        resolved_proposal_retention_days: Math.max(0, Number.parseInt(proposalDays, 10) || 0),
        cold_memory_retention_days: Math.max(0, Number.parseInt(coldMemDays, 10) || 0),
        inactive_pass_retention_days: Math.max(0, Number.parseInt(passDays, 10) || 0),
        event_payload_compact_days: Math.max(0, Number.parseInt(compactEventDays, 10) || 0),
        offload_large_ext_docs: offloadLargeExt,
        compact_wal: compactWal,
      });
      setMsgOk(true);
      setMsg('数据生命周期保留策略已保存（后台每 6 小时零 Token 自动巡检清理）。');
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '保存策略失败');
    } finally {
      setBusy(false);
    }
  };

  const handlePrune = async (vacuum: boolean) => {
    setBusy(true);
    setMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const res = await client.pruneWorldStorage({
        vacuum,
        purge_inactive_passes: true,
      });
      const r = res.report;
      setMsgOk(true);
      setMsg(
        `清理完成：外置大文档 ${r.offloaded_ext_docs} 篇 (${formatBytes(r.offloaded_ext_bytes)})、压缩日志载荷 ${r.compacted_event_payloads} 条、删除日志 -${r.pruned_events}、物料 -${r.pruned_artifacts}、过期令牌 -${r.pruned_passes}、孤立突触 -${r.pruned_orphan_synapses}、孤立 Blob -${r.gc_orphan_blobs}；SQLite 体积 ${formatBytes(r.db_bytes_before)} → ${formatBytes(r.db_bytes_after)}${r.vacuumed ? ' (已 VACUUM 压缩)' : ''}。`,
      );
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '执行清理失败');
    } finally {
      setBusy(false);
    }
  };

  const stats = data?.stats;

  return (
    <section className="card">
      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'center',
          flexWrap: 'wrap',
          gap: 8,
          marginBottom: 10,
        }}
      >
        <div>
          <h3 style={{ margin: 0, display: 'flex', alignItems: 'center', gap: 6 }}>
            <Database size={16} /> 数据生命周期与存储治理（防无限膨胀）
          </h3>
          <p className="muted" style={{ fontSize: 12, margin: '4px 0 0' }}>
            统一管理引擎 SQLite 表的 TTL 留存、上限裁剪、孤立数据垃圾回收、失效令牌自动清理与 WAL / VACUUM 空间回收（后台每 6 小时 0-Token 自动运行）。
          </p>
        </div>
        <button
          type="button"
          className="btn btn-xs"
          disabled={busy}
          onClick={() => void refresh()}
        >
          <RefreshCw size={11} /> 刷新统计
        </button>
      </div>

      {msg && (
        <div
          style={{
            padding: '7px 10px',
            borderRadius: 8,
            marginBottom: 10,
            fontSize: 12,
            background: msgOk ? 'rgba(16,185,129,0.12)' : 'rgba(244,63,94,0.12)',
            border: `1px solid ${msgOk ? 'rgba(16,185,129,0.35)' : 'rgba(244,63,94,0.35)'}`,
          }}
        >
          {msg}
        </div>
      )}

      {stats && (
        <>
          <div
            style={{
              display: 'grid',
              gridTemplateColumns: 'repeat(auto-fit, minmax(140px, 1fr))',
              gap: 8,
              marginBottom: 12,
            }}
          >
            <div className="metric-box" style={{ padding: '8px 10px', borderRadius: 8, background: 'var(--bg-surface-subtle)', border: '1px solid var(--border-subtle)' }}>
              <div className="muted" style={{ fontSize: 11 }}>SQLite 总占用</div>
              <div className="mono" style={{ fontSize: 16, fontWeight: 700 }}>{formatBytes(stats.db_bytes)}</div>
              <div className="muted mono" style={{ fontSize: 10.5 }}>可回收页 {formatBytes(stats.reclaimable_bytes)}</div>
            </div>
            <div className="metric-box" style={{ padding: '8px 10px', borderRadius: 8, background: 'var(--bg-surface-subtle)', border: '1px solid var(--border-subtle)' }}>
              <div className="muted" style={{ fontSize: 11 }}>事件日志 (event_log)</div>
              <div className="mono" style={{ fontSize: 16, fontWeight: 700 }}>{stats.event_log_rows.toLocaleString()} 行</div>
              <div className="muted mono" style={{ fontSize: 10.5 }}>{formatBytes(stats.event_log_bytes)}</div>
            </div>
            <div className="metric-box" style={{ padding: '8px 10px', borderRadius: 8, background: 'var(--bg-surface-subtle)', border: '1px solid var(--border-subtle)' }}>
              <div className="muted" style={{ fontSize: 11 }}>扩展文档 (ext_documents)</div>
              <div className="mono" style={{ fontSize: 16, fontWeight: 700 }}>{stats.ext_documents_rows.toLocaleString()} 篇</div>
              <div className="muted mono" style={{ fontSize: 10.5 }}>库内 {formatBytes(stats.ext_documents_bytes)}</div>
            </div>
            <div className="metric-box" style={{ padding: '8px 10px', borderRadius: 8, background: 'var(--bg-surface-subtle)', border: '1px solid var(--border-subtle)' }}>
              <div className="muted" style={{ fontSize: 11 }}>外置去重 Blob (磁盘)</div>
              <div className="mono" style={{ fontSize: 16, fontWeight: 700 }}>{stats.blob_files_count.toLocaleString()} 文件</div>
              <div className="muted mono" style={{ fontSize: 10.5 }}>{formatBytes(stats.blob_disk_bytes)}</div>
            </div>
            <div className="metric-box" style={{ padding: '8px 10px', borderRadius: 8, background: 'var(--bg-surface-subtle)', border: '1px solid var(--border-subtle)' }}>
              <div className="muted" style={{ fontSize: 11 }}>记忆与突触</div>
              <div className="mono" style={{ fontSize: 16, fontWeight: 700 }}>{stats.memory_cards_rows} 卡</div>
              <div className="muted mono" style={{ fontSize: 10.5 }}>{stats.memory_synapses_rows} 突触 · {stats.goals_rows} 目标</div>
            </div>
          </div>

          {stats.top_ext_namespaces.length > 0 && (
            <div
              style={{
                padding: 10,
                borderRadius: 10,
                background: 'var(--bg-surface-subtle)',
                border: '1px solid var(--border-subtle)',
                marginBottom: 12,
              }}
            >
              <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 6, display: 'flex', alignItems: 'center', gap: 5 }}>
                <HardDrive size={13} /> 扩展文档空间占用排行（Top Namespaces）
              </div>
              <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                {stats.top_ext_namespaces.slice(0, 8).map((ns) => (
                  <div
                    key={ns.namespace}
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      fontSize: 11.5,
                      padding: '3px 6px',
                      borderRadius: 6,
                      background: ns.total_bytes > 20 * 1024 * 1024 ? 'rgba(245,158,11,0.12)' : 'transparent',
                    }}
                  >
                    <span className="mono">{ns.namespace}</span>
                    <span className="mono muted">
                      {ns.doc_count} docs · <strong style={{ color: 'var(--text-primary)' }}>{formatBytes(ns.total_bytes)}</strong>
                    </span>
                  </div>
                ))}
              </div>
            </div>
          )}
        </>
      )}

      {/* Editable Retention Policy */}
      <div
        style={{
          padding: 10,
          borderRadius: 10,
          background: 'var(--bg-surface-subtle)',
          border: '1px solid var(--border-subtle)',
          marginBottom: 10,
        }}
      >
        <div style={{ fontSize: 12, fontWeight: 600, marginBottom: 8 }}>
          ⚙️ 自动留存与裁剪策略（0 表示不按此项自动删除）
        </div>
        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit, minmax(175px, 1fr))',
            gap: 8,
          }}
        >
          <label style={{ fontSize: 11.5 }}>
            事件日志留存天数
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              max={3650}
              value={eventDays}
              onChange={(e) => setEventDays(e.target.value)}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            事件日志最大行数上限
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              step={1000}
              value={eventMaxRows}
              onChange={(e) => setEventMaxRows(e.target.value)}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            历史物料留存天数 (非进行中目标)
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              max={3650}
              value={artifactDays}
              onChange={(e) => setArtifactDays(e.target.value)}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            已处理演化提案留存天数
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              max={3650}
              value={proposalDays}
              onChange={(e) => setProposalDays(e.target.value)}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            未置顶冷记忆留存天数 (0=永久)
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              max={3650}
              value={coldMemDays}
              onChange={(e) => setColdMemDays(e.target.value)}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            过期/吊销令牌自动清理天数
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              max={365}
              value={passDays}
              onChange={(e) => setPassDays(e.target.value)}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            历史事件大载荷压缩天数
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={0}
              max={365}
              value={compactEventDays}
              onChange={(e) => setCompactEventDays(e.target.value)}
            />
          </label>
        </div>

        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            flexWrap: 'wrap',
            gap: 8,
            marginTop: 10,
          }}
        >
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={offloadLargeExt}
                onChange={(e) => setOffloadLargeExt(e.target.checked)}
              />
              自动将超大扩展文档（&ge; 64 KB，如贴图块/大补丁）透明外置到内容寻址 Blob 目录并做孤立回收
            </label>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={compactWal}
                onChange={(e) => setCompactWal(e.target.checked)}
              />
              清理后自动执行 <code>WAL Checkpoint (TRUNCATE)</code> 与索引优化
            </label>
          </div>
          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
            <button
              type="button"
              className="btn btn-xs btn-primary"
              disabled={busy}
              onClick={() => void handleSavePolicy()}
            >
              <Save size={12} /> 保存策略
            </button>
            <button
              type="button"
              className="btn btn-xs"
              disabled={busy}
              onClick={() => void handlePrune(false)}
              title="按当前策略立即清理过期日志/物料/失效令牌/孤立突触，并执行 WAL Checkpoint"
            >
              <Trash2 size={12} /> 立即清理
            </button>
            <button
              type="button"
              className="btn btn-xs"
              disabled={busy}
              onClick={() => void handlePrune(true)}
              title="执行清理并运行 SQLite VACUUM 彻底释放磁盘空间"
            >
              <HardDrive size={12} /> 清理 + VACUUM 压缩
            </button>
          </div>
        </div>
      </div>
    </section>
  );
};
