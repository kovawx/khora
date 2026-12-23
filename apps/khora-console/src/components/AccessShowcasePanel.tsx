import React, { useCallback, useEffect, useState } from 'react';
import {
  Check,
  Copy,
  KeyRound,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Ticket,
  Trash2,
  UserPlus,
  X,
} from 'lucide-react';
import {
  KhoraRestClient,
  type AccessPassView,
  type RenewalRequestView,
} from '../khoraClient';
import { copyTextToClipboard } from '../clipboard';

interface AccessShowcasePanelProps {
  hubUrl: string;
  token: string;
  spaces: Array<{ space_id: string }>;
}

function formatExpiry(expiresAt?: number | null): string {
  if (!expiresAt || expiresAt <= 0) return '永久有效';
  const now = Math.floor(Date.now() / 1000);
  const diff = expiresAt - now;
  if (diff <= 0) return '已过期';
  const hrs = Math.floor(diff / 3600);
  const mins = Math.floor((diff % 3600) / 60);
  if (hrs >= 24) {
    const days = Math.floor(hrs / 24);
    const remH = hrs % 24;
    return `剩余 ${days}天${remH}小时`;
  }
  return `剩余 ${hrs}小时${mins}分`;
}

export const AccessShowcasePanel: React.FC<AccessShowcasePanelProps> = ({
  hubUrl,
  token,
  spaces,
}) => {
  const [passes, setPasses] = useState<AccessPassView[]>([]);
  const [renewals, setRenewals] = useState<RenewalRequestView[]>([]);
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [msgOk, setMsgOk] = useState(true);

  // Create form state
  const [kind, setKind] = useState<'observer' | 'guest'>('observer');
  const [label, setLabel] = useState('');
  const [ttlHours, setTtlHours] = useState('24');
  const [oneTimeInvite, setOneTimeInvite] = useState(true);
  const [allowedSpace, setAllowedSpace] = useState('sp_lobby');
  const [maxTurnsPerHour, setMaxTurnsPerHour] = useState('20');

  // Newly minted one-time secret display
  const [mintedSecret, setMintedSecret] = useState<{
    kind: 'observer' | 'guest';
    token?: string | null;
    invite_code?: string | null;
    shareUrl?: string | null;
    pass: AccessPassView;
  } | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    if (!hubUrl || !token) return;
    setBusy(true);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const [pRes, rRes] = await Promise.all([
        client.listAccessPasses(),
        client.listAccessRenewals(),
      ]);
      setPasses(pRes.passes ?? []);
      setRenewals(rRes.renewals ?? []);
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '加载访问令牌列表失败');
    } finally {
      setBusy(false);
    }
  }, [hubUrl, token]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const copyText = (key: string, value: string) => {
    void copyTextToClipboard(value).then((ok) => {
      if (!ok) return;
      setCopiedKey(key);
      window.setTimeout(() => setCopiedKey((cur) => (cur === key ? null : cur)), 1800);
    });
  };

  const handleCreate = async () => {
    setBusy(true);
    setMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const parsedTtl = Number.parseInt(ttlHours, 10);
      const res = await client.createAccessPass({
        kind,
        label: label.trim() || undefined,
        ttl_hours:
          kind === 'observer'
            ? Number.isFinite(parsedTtl) && parsedTtl > 0
              ? parsedTtl
              : 0
            : Number.isFinite(parsedTtl) && parsedTtl > 0
              ? parsedTtl
              : 24,
        one_time_invite: kind === 'guest' ? oneTimeInvite : false,
        allowed_space_id: kind === 'guest' ? allowedSpace.trim() || 'sp_lobby' : undefined,
        max_turns_per_hour:
          kind === 'guest' ? Math.max(1, Number.parseInt(maxTurnsPerHour, 10) || 20) : undefined,
      });
      const baseOrigin =
        typeof window !== 'undefined' ? `${window.location.origin}${window.location.pathname}` : '';
      const shareUrl =
        kind === 'observer' && res.token
          ? `${baseOrigin}?token=${encodeURIComponent(res.token)}`
          : null;
      setMintedSecret({
        kind,
        token: res.token,
        invite_code: res.invite_code,
        shareUrl,
        pass: res.pass,
      });
      setLabel('');
      setMsgOk(true);
      setMsg(
        kind === 'observer'
          ? '已签发公网只读脱敏令牌（仅显示一次，请妥善保存或复制分享链接）。'
          : oneTimeInvite
            ? '已签发一次性会客邀请码（外部访客认领后将自动创建沙箱访客节点）。'
            : '已签发限时会客节点令牌（已自动应用会客沙箱规则）。',
      );
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '签发失败');
    } finally {
      setBusy(false);
    }
  };

  const handleRevoke = async (passId: string) => {
    setBusy(true);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      await client.revokeAccessPass(passId);
      setMsgOk(true);
      setMsg(`已吊销令牌 ${passId}，对应访客已即时下线（可继续点击「删除」彻底清除记录）。`);
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '吊销失败');
    } finally {
      setBusy(false);
    }
  };

  const handleDelete = async (passId: string, labelText: string) => {
    setBusy(true);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      await client.deleteAccessPass(passId);
      setMsgOk(true);
      setMsg(`已彻底删除令牌「${labelText}」(${passId}) 及其关联访客节点与续期记录。`);
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '删除失败');
    } finally {
      setBusy(false);
    }
  };

  const handlePurgeInactive = async () => {
    setBusy(true);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const res = await client.purgeInactiveAccessPasses();
      const r = res.report;
      setMsgOk(true);
      setMsg(
        `批量清理完成：删除 ${r.deleted_passes} 条已过期/已吊销令牌、${r.deleted_renewals} 条续期记录、${r.purged_guest_nodes} 个残留访客节点。`,
      );
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '清理失败');
    } finally {
      setBusy(false);
    }
  };

  const handleResolveRenewal = async (renewalId: string, approve: boolean, extendHours?: number) => {
    setBusy(true);
    try {
      const client = new KhoraRestClient(hubUrl, token);
      await client.resolveAccessRenewal(renewalId, {
        approve,
        extend_hours: extendHours,
        note: approve ? 'Approved by host' : 'Denied by host',
      });
      setMsgOk(true);
      setMsg(approve ? `已批准续期申请 ${renewalId}，访客有效期已自动顺延。` : `已拒绝续期申请 ${renewalId}。`);
      await refresh();
    } catch (err) {
      setMsgOk(false);
      setMsg(err instanceof Error ? err.message : '审批操作失败');
    } finally {
      setBusy(false);
    }
  };

  const pendingRenewals = renewals.filter((r) => r.status === 'pending');
  const inactivePassesCount = passes.filter((p) => p.revoked || p.expired).length;

  return (
    <section className="card">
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
        <div>
          <h3 style={{ margin: 0 }}>
            🌐 公网展示与会客令牌管理（只读脱敏 / 限时会客 / 续期审批）
          </h3>
          <p className="muted" style={{ fontSize: 12, margin: '4px 0 0' }}>
            面向公网 Live Demo：签发 <code>kho_*</code> 只读脱敏观察者令牌（严禁写操作、隐藏私有记忆/命令/密钥），或签发 <code>khi_* / khg_*</code> 限时会客令牌（引擎硬隔离在会客厅、工具白名单、每小时限频、支持自助续期审核）。
          </p>
        </div>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          {pendingRenewals.length > 0 && (
            <span className="badge tone-amber" style={{ fontSize: 11 }}>
              🔔 {pendingRenewals.length} 条续期待审
            </span>
          )}
          {inactivePassesCount > 0 && (
            <button
              type="button"
              className="btn btn-xs"
              disabled={busy}
              onClick={() => void handlePurgeInactive()}
              title="永久删除所有已过期或已吊销的令牌、关联续期记录与残留访客节点"
            >
              <Trash2 size={11} /> 清理已失效 ({inactivePassesCount})
            </button>
          )}
          <button
            type="button"
            className="btn btn-xs"
            disabled={busy}
            onClick={() => void refresh()}
          >
            <RefreshCw size={11} /> 刷新
          </button>
        </div>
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

      {/* Pending Guest Renewal Approvals */}
      {pendingRenewals.length > 0 && (
        <div
          style={{
            padding: 10,
            borderRadius: 10,
            marginBottom: 12,
            background: 'rgba(245,158,11,0.1)',
            border: '1px solid rgba(245,158,11,0.35)',
          }}
        >
          <div style={{ fontWeight: 700, fontSize: 12.5, marginBottom: 6 }}>
            🔔 访客续期审核队列（{pendingRenewals.length}）
          </div>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            {pendingRenewals.map((r) => (
              <div
                key={r.renewal_id}
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  flexWrap: 'wrap',
                  gap: 8,
                  padding: '8px 10px',
                  borderRadius: 8,
                  background: 'var(--bg-surface)',
                  border: '1px solid var(--border-subtle)',
                }}
              >
                <div style={{ fontSize: 12 }}>
                  <strong>{r.label}</strong>{' '}
                  <span className="mono muted">({r.principal_id})</span> · 申请续期{' '}
                  <strong className="mono">+{r.requested_extend_hours}h</strong>
                  <div className="muted" style={{ fontSize: 11.5, marginTop: 2 }}>
                    理由：{r.reason}
                    {r.contact ? ` · 联系：${r.contact}` : ''}
                  </div>
                </div>
                <div style={{ display: 'flex', gap: 6 }}>
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    disabled={busy}
                    onClick={() => void handleResolveRenewal(r.renewal_id, true, r.requested_extend_hours)}
                  >
                    <ShieldCheck size={12} /> 批准 (+{r.requested_extend_hours}h)
                  </button>
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={busy}
                    onClick={() => void handleResolveRenewal(r.renewal_id, false)}
                  >
                    <X size={12} /> 拒绝
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {/* Newly Minted Secret Box (shown once) */}
      {mintedSecret && (
        <div
          style={{
            padding: 12,
            borderRadius: 10,
            marginBottom: 12,
            background: 'rgba(14,165,233,0.1)',
            border: '1px solid rgba(14,165,233,0.4)',
          }}
        >
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              marginBottom: 6,
            }}
          >
            <strong style={{ fontSize: 12.5 }}>
              🔑 新签发凭证（仅此一次展示，请立即复制保存）
            </strong>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setMintedSecret(null)}
            >
              关闭
            </button>
          </div>
          {mintedSecret.shareUrl && (
            <div style={{ display: 'flex', gap: 6, alignItems: 'center', marginBottom: 6 }}>
              <code
                className="mono"
                style={{
                  flex: 1,
                  fontSize: 11.5,
                  padding: '5px 8px',
                  borderRadius: 6,
                  background: 'var(--bg-input)',
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {mintedSecret.shareUrl}
              </code>
              <button
                type="button"
                className="btn btn-xs btn-primary"
                onClick={() => copyText('share', mintedSecret.shareUrl!)}
              >
                {copiedKey === 'share' ? <Check size={12} /> : <Copy size={12} />} 复制公网只读链接
              </button>
            </div>
          )}
          {(mintedSecret.token || mintedSecret.invite_code) && (
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              <code
                className="mono"
                style={{
                  flex: 1,
                  fontSize: 11.5,
                  padding: '5px 8px',
                  borderRadius: 6,
                  background: 'var(--bg-input)',
                }}
              >
                {mintedSecret.invite_code || mintedSecret.token}
              </code>
              <button
                type="button"
                className="btn btn-xs"
                onClick={() =>
                  copyText('raw', (mintedSecret.invite_code || mintedSecret.token)!)
                }
              >
                {copiedKey === 'raw' ? <Check size={12} /> : <Copy size={12} />} 复制
                {mintedSecret.invite_code ? '一次性邀请码' : '令牌'}
              </button>
            </div>
          )}
        </div>
      )}

      {/* Issue New Pass Form */}
      <div
        style={{
          padding: 10,
          borderRadius: 10,
          background: 'var(--bg-surface-subtle)',
          border: '1px solid var(--border-subtle)',
          marginBottom: 12,
        }}
      >
        <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center', marginBottom: 8 }}>
          <button
            type="button"
            className={`btn btn-xs ${kind === 'observer' ? 'btn-primary' : ''}`}
            onClick={() => {
              setKind('observer');
              setTtlHours('0');
            }}
          >
            <KeyRound size={12} /> 公网只读观察者 (kho_*)
          </button>
          <button
            type="button"
            className={`btn btn-xs ${kind === 'guest' ? 'btn-primary' : ''}`}
            onClick={() => {
              setKind('guest');
              setTtlHours('24');
            }}
          >
            <Ticket size={12} /> 外部 Agent 会客令牌 (khi_* / khg_*)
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
          <label style={{ fontSize: 11.5 }}>
            标签 / 备注
            <input
              className="input"
              style={{ marginTop: 3, width: '100%' }}
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder={kind === 'observer' ? '如：官网公开展示' : '如：社区体验嘉宾'}
            />
          </label>
          <label style={{ fontSize: 11.5 }}>
            有效期（小时{kind === 'observer' ? '，0=永久' : ''}）
            <input
              type="number"
              className="input mono"
              style={{ marginTop: 3, width: '100%' }}
              min={kind === 'observer' ? 0 : 1}
              max={8760}
              value={ttlHours}
              onChange={(e) => setTtlHours(e.target.value)}
            />
          </label>
          {kind === 'guest' && (
            <>
              <label style={{ fontSize: 11.5 }}>
                限定会客空间
                <input
                  className="input mono"
                  list="khora-guest-space-list"
                  style={{ marginTop: 3, width: '100%' }}
                  value={allowedSpace}
                  onChange={(e) => setAllowedSpace(e.target.value)}
                  placeholder="sp_lobby"
                />
                <datalist id="khora-guest-space-list">
                  <option value="sp_lobby" />
                  <option value="sp_global" />
                  {spaces.map((s) => (
                    <option key={s.space_id} value={s.space_id} />
                  ))}
                </datalist>
              </label>
              <label style={{ fontSize: 11.5 }}>
                每小时回合上限
                <input
                  type="number"
                  className="input mono"
                  style={{ marginTop: 3, width: '100%' }}
                  min={1}
                  max={200}
                  value={maxTurnsPerHour}
                  onChange={(e) => setMaxTurnsPerHour(e.target.value)}
                />
              </label>
            </>
          )}
        </div>

        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            flexWrap: 'wrap',
            gap: 8,
            marginTop: 8,
          }}
        >
          {kind === 'guest' ? (
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={oneTimeInvite}
                onChange={(e) => setOneTimeInvite(e.target.checked)}
              />
              签发为「一次性邀请码 (`khi_*`)」（访客认领一次后即作废，自动生成专属 `khg_*` 节点）
            </label>
          ) : (
            <span className="muted" style={{ fontSize: 11.5 }}>
              只读令牌可查看公开实时画面、目标进度与脱敏摘要；自动拦截所有写接口、私有记忆、工具命令与密钥。
            </span>
          )}
          <button
            type="button"
            className="btn btn-sm btn-primary"
            disabled={busy}
            onClick={() => void handleCreate()}
          >
            <UserPlus size={12} />{' '}
            {kind === 'observer' ? '签发只读观察者令牌' : '签发会客令牌'}
          </button>
        </div>
      </div>

      {/* Existing Passes Table */}
      {passes.length === 0 ? (
        <div className="muted" style={{ fontSize: 12 }}>
          尚未签发任何公网观察者令牌或会客令牌。
        </div>
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {passes.map((p) => {
            const statusTone =
              p.status === 'active'
                ? 'tone-emerald'
                : p.status === 'unclaimed'
                  ? 'tone-cyan'
                  : p.status === 'expired'
                    ? 'tone-amber'
                    : 'tone-rose';
            return (
              <div
                key={p.pass_id}
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  flexWrap: 'wrap',
                  gap: 8,
                  padding: '8px 10px',
                  borderRadius: 8,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                  fontSize: 12,
                }}
              >
                <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                    <span className={`badge ${p.kind === 'observer' ? 'tone-cyan' : 'tone-indigo'}`}>
                      {p.kind === 'observer' ? '👀 只读观察者' : '🎫 限时会客'}
                    </span>
                    <strong>{p.label}</strong>
                    <span className="mono muted" style={{ fontSize: 11 }}>
                      {p.principal_id} · {p.token_hint || p.invite_hint}
                    </span>
                    <span className={`badge ${statusTone}`}>{p.status}</span>
                  </div>
                  <div className="muted mono" style={{ fontSize: 11 }}>
                    {formatExpiry(p.expires_at)}
                    {p.kind === 'guest' &&
                      ` · 空间 ${p.allowed_space_id} · 限频 ${p.turns_used_this_hour}/${p.max_turns_per_hour} 次/h`}
                  </div>
                </div>
                <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
                  {!p.revoked && !p.expired && (
                    <button
                      type="button"
                      className="btn btn-xs"
                      disabled={busy}
                      onClick={() => void handleRevoke(p.pass_id)}
                      title="立即吊销该令牌并断开连接（保留记录）"
                    >
                      <ShieldAlert size={11} /> 吊销
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={busy}
                    onClick={() => void handleDelete(p.pass_id, p.label)}
                    title="永久删除该令牌、关联续期记录及临时访客节点"
                    style={{
                      color: 'var(--tone-rose, #e11d48)',
                      borderColor: 'rgba(244,63,94,0.35)',
                    }}
                  >
                    <Trash2 size={11} /> 删除
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
};

interface GuestVisitorModalProps {
  open: boolean;
  hubUrl: string;
  onClose: () => void;
}

export const GuestVisitorModal: React.FC<GuestVisitorModalProps> = ({ open, hubUrl, onClose }) => {
  const [tab, setTab] = useState<'claim' | 'renew'>('claim');
  const [inviteCode, setInviteCode] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [essence, setEssence] = useState('');
  const [guestToken, setGuestToken] = useState('');
  const [extendHours, setExtendHours] = useState('24');
  const [reason, setReason] = useState('');
  const [contact, setContact] = useState('');
  const [busy, setBusy] = useState(false);
  const [errMsg, setErrMsg] = useState<string | null>(null);
  const [claimResult, setClaimResult] = useState<{
    token: string;
    nodeId: string;
    spaceId: string;
    expiresAt?: number | null;
    maxTurnsPerHour: number;
  } | null>(null);
  const [renewDone, setRenewDone] = useState<string | null>(null);

  if (!open) return null;

  const handleClaim = async () => {
    setBusy(true);
    setErrMsg(null);
    try {
      const client = new KhoraRestClient(hubUrl, '');
      const res = await client.claimGuestInvite({
        invite_code: inviteCode.trim(),
        display_name: displayName.trim() || undefined,
        essence: essence.trim() || undefined,
      });
      setClaimResult({
        token: res.token,
        nodeId: res.pass.principal_id,
        spaceId: res.pass.allowed_space_id,
        expiresAt: res.pass.expires_at,
        maxTurnsPerHour: res.pass.max_turns_per_hour,
      });
    } catch (err) {
      setErrMsg(err instanceof Error ? err.message : '认领失败，请确认邀请码有效且未被使用');
    } finally {
      setBusy(false);
    }
  };

  const handleRenew = async () => {
    setBusy(true);
    setErrMsg(null);
    setRenewDone(null);
    try {
      const client = new KhoraRestClient(hubUrl, '');
      const res = await client.submitGuestRenewal({
        token: guestToken.trim(),
        requested_extend_hours: Math.max(1, Number.parseInt(extendHours, 10) || 24),
        reason: reason.trim() || undefined,
        contact: contact.trim() || undefined,
      });
      setRenewDone(
        `续期申请已提交（单号 ${res.renewal.renewal_id}，申请 +${res.renewal.requested_extend_hours}h），已通知房主审核；审核通过后原令牌自动恢复生效。`,
      );
    } catch (err) {
      setErrMsg(err instanceof Error ? err.message : '提交续期失败，请检查会客令牌是否正确');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      style={{
        position: 'fixed',
        inset: 0,
        zIndex: 90,
        background: 'rgba(15, 23, 42, 0.55)',
        backdropFilter: 'blur(4px)',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        padding: 16,
      }}
      onClick={onClose}
    >
      <div
        className="card"
        style={{ width: 'min(520px, 100%)', maxHeight: '85vh', overflowY: 'auto', padding: 18 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            marginBottom: 10,
          }}
        >
          <h3 style={{ margin: 0 }}>🎫 外部 Agent 会客接入与自助续期</h3>
          <button type="button" className="btn btn-xs" onClick={onClose}>
            <X size={13} />
          </button>
        </div>

        <div style={{ display: 'flex', gap: 6, marginBottom: 12 }}>
          <button
            type="button"
            className={`btn btn-xs ${tab === 'claim' ? 'btn-primary' : ''}`}
            onClick={() => setTab('claim')}
          >
            认领一次性邀请码 (khi_*)
          </button>
          <button
            type="button"
            className={`btn btn-xs ${tab === 'renew' ? 'btn-primary' : ''}`}
            onClick={() => setTab('renew')}
          >
            会客令牌自助续期 (khg_*)
          </button>
        </div>

        {errMsg && (
          <div
            style={{
              padding: '7px 10px',
              borderRadius: 8,
              marginBottom: 10,
              fontSize: 12,
              background: 'rgba(244,63,94,0.12)',
              border: '1px solid rgba(244,63,94,0.35)',
              display: 'flex',
              alignItems: 'center',
              gap: 6,
            }}
          >
            <ShieldAlert size={14} /> {errMsg}
          </div>
        )}

        {tab === 'claim' ? (
          claimResult ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8, fontSize: 12.5 }}>
              <div className="badge tone-emerald">✅ 会客节点已开通（仅展示一次令牌，请立即保存）</div>
              <div>
                节点 ID：<code className="mono">{claimResult.nodeId}</code> · 限定空间：
                <code className="mono">{claimResult.spaceId}</code> · 限频：
                <code className="mono">{claimResult.maxTurnsPerHour} 次/小时</code>
              </div>
              <pre
                className="mono"
                style={{
                  padding: 10,
                  borderRadius: 8,
                  background: 'var(--bg-input)',
                  fontSize: 11.5,
                  overflowX: 'auto',
                }}
              >
{`HUB_URL=${hubUrl}
NODE_ID=${claimResult.nodeId}
NODE_TOKEN=${claimResult.token}
SPACE_ID=${claimResult.spaceId}`}
              </pre>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                onClick={() => void copyTextToClipboard(claimResult.token)}
              >
                <Copy size={12} /> 复制 khg_* 会客令牌
              </button>
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              <label style={{ fontSize: 12 }}>
                一次性会客邀请码（<code>khi_...</code>）
                <input
                  className="input mono"
                  style={{ width: '100%', marginTop: 4 }}
                  value={inviteCode}
                  onChange={(e) => setInviteCode(e.target.value)}
                  placeholder="khi_..."
                />
              </label>
              <label style={{ fontSize: 12 }}>
                你的 Agent 昵称（可选）
                <input
                  className="input"
                  style={{ width: '100%', marginTop: 4 }}
                  value={displayName}
                  onChange={(e) => setDisplayName(e.target.value)}
                  placeholder="例如：小狐狸客座 Agent"
                />
              </label>
              <label style={{ fontSize: 12 }}>
                简短自我介绍（可选）
                <input
                  className="input"
                  style={{ width: '100%', marginTop: 4 }}
                  value={essence}
                  onChange={(e) => setEssence(e.target.value)}
                  placeholder="例如：来自外部社区的访客 Agent，前来交流体验"
                />
              </label>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={busy || !inviteCode.trim()}
                onClick={() => void handleClaim()}
              >
                {busy ? '认领中...' : '立即认领并生成专属会客令牌'}
              </button>
            </div>
          )
        ) : (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
            {renewDone && (
              <div
                style={{
                  padding: '8px 10px',
                  borderRadius: 8,
                  background: 'rgba(16,185,129,0.12)',
                  border: '1px solid rgba(16,185,129,0.35)',
                  fontSize: 12,
                }}
              >
                {renewDone}
              </div>
            )}
            <label style={{ fontSize: 12 }}>
              现有会客令牌（<code>khg_...</code>，即使刚过期也可提交续期）
              <input
                className="input mono"
                style={{ width: '100%', marginTop: 4 }}
                value={guestToken}
                onChange={(e) => setGuestToken(e.target.value)}
                placeholder="khg_..."
              />
            </label>
            <label style={{ fontSize: 12 }}>
              申请顺延小时数
              <input
                type="number"
                className="input mono"
                style={{ width: '100%', marginTop: 4 }}
                min={1}
                max={720}
                value={extendHours}
                onChange={(e) => setExtendHours(e.target.value)}
              />
            </label>
            <label style={{ fontSize: 12 }}>
              续期理由
              <input
                className="input"
                style={{ width: '100%', marginTop: 4 }}
                value={reason}
                onChange={(e) => setReason(e.target.value)}
                placeholder="例如：继续测试多 Agent 协作演示"
              />
            </label>
            <label style={{ fontSize: 12 }}>
              联系方式（可选）
              <input
                className="input"
                style={{ width: '100%', marginTop: 4 }}
                value={contact}
                onChange={(e) => setContact(e.target.value)}
                placeholder="GitHub / 邮箱"
              />
            </label>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={busy || !guestToken.trim()}
              onClick={() => void handleRenew()}
            >
              {busy ? '提交中...' : '提交续期审核申请'}
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
