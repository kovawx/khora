import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  Check,
  CheckCircle2,
  Coins,
  Plus,
  Save,
  Shield,
  ShieldAlert,
  Sliders,
  UserMinus,
  X,
} from 'lucide-react';
import type {
  ApprovalDecision,
  ApprovalPendingPayload,
  ApprovalTimeoutAction,
  ConsoleMode,
  NodeMeta,
  NodeMetaPatchPayload,
  NodePricing,
  OffboardMemPolicy,
  SecurityPolicy,
  SecurityTier,
} from '../types';
import {
  APPROVAL_DECISION_DICT,
  APPROVAL_TIMEOUT_ACTION_DICT,
  FEATURE_FLAGS_DICT,
  OFFBOARD_POLICY_DICT,
  SECURITY_TIER_DICT,
  formatCodeLabel,
  formatLifecycleComposite,
  getNodeDisplayProfile,
  lookupEntry,
} from '../dictionary';
import {
  type AvatarBindingsMap,
  resolveAvatarSelection,
} from '../avatarPresets';
import type { SpriteActionPack } from '../spritePacks';
import type { GlbModelMeta } from '../three/glbModelStore';
import { AvatarPortrait, getChibiPoseForNodeState } from './AvatarPicker';

interface GuardrailsViewProps {
  mode: ConsoleMode;
  nodes: NodeMeta[];
  avatarBindings: AvatarBindingsMap;
  spritePacks?: SpriteActionPack[];
  spriteClipUrls?: Record<string, string>;
  glbModels?: GlbModelMeta[];
  selectedNodeId: string;
  onSelectNode: (nodeId: string) => void;
  approvals: ApprovalPendingPayload[];
  showRawCodes: boolean;
  onResolveApproval: (approvalId: string, decision: ApprovalDecision) => Promise<void>;
  onPatchNodeMeta: (nodeId: string, patch: NodeMetaPatchPayload) => Promise<void>;
  onOffboardNode: (
    nodeId: string,
    policy: OffboardMemPolicy,
    targetNodeId?: string,
  ) => Promise<void>;
  onDemoTriggerApproval: (nodeId: string) => void;
  nodeSecurityMap?: Record<string, SecurityPolicy>;
  nodePricingMap?: Record<string, NodePricing>;
  onSaveNodeSecurity?: (nodeId: string, policy: SecurityPolicy) => Promise<void>;
  onSaveNodePricing?: (nodeId: string, pricing: NodePricing) => Promise<void>;
}

const DEFAULT_SECURITY_POLICY: SecurityPolicy = {
  tier: 0,
  tool_allowlist: [],
  cmd_allowlist: [],
  approval_timeout_sec: 0,
  approval_timeout_action: 0,
};

const DEFAULT_NODE_PRICING: NodePricing = {
  base_in_micros_per_1m: 0,
  base_cached_in_micros_per_1m: 0,
  base_out_micros_per_1m: 0,
  windows: [],
};

export function GuardrailsView({
  mode,
  nodes,
  avatarBindings,
  spritePacks = [],
  spriteClipUrls = {},
  glbModels = [],
  selectedNodeId,
  onSelectNode,
  approvals,
  showRawCodes,
  onResolveApproval,
  onPatchNodeMeta,
  onOffboardNode,
  onDemoTriggerApproval,
  nodeSecurityMap = {},
  nodePricingMap = {},
  onSaveNodeSecurity,
  onSaveNodePricing,
}: GuardrailsViewProps) {
  const activeNode =
    nodes.find((n) => n.node_id === selectedNodeId) ?? nodes[0] ?? null;

  const [flags, setFlags] = useState(0);
  const [essence, setEssence] = useState('');
  const [allowedTools, setAllowedTools] = useState<string[]>([]);
  const [approvalTools, setApprovalTools] = useState<string[]>([]);
  const [newAllowed, setNewAllowed] = useState('');
  const [newApproval, setNewApproval] = useState('');
  const [saving, setSaving] = useState(false);

  // Offboard modal
  const [showOffboard, setShowOffboard] = useState(false);
  const [offboardPolicy, setOffboardPolicy] = useState<OffboardMemPolicy>(0);
  const [handoverTarget, setHandoverTarget] = useState('');

  // Security tier & pass-through draft
  const [secTier, setSecTier] = useState<SecurityTier>(0);
  const [secToolAllow, setSecToolAllow] = useState('');
  const [secCmdAllow, setSecCmdAllow] = useState('');
  const [secTimeoutSec, setSecTimeoutSec] = useState(120);
  const [secTimeoutAction, setSecTimeoutAction] = useState<ApprovalTimeoutAction>(0);
  const [savingSec, setSavingSec] = useState(false);

  // Pricing rate card draft
  const [priceIn, setPriceIn] = useState(0);
  const [priceCached, setPriceCached] = useState(0);
  const [priceOut, setPriceOut] = useState(0);
  const [winStartUtc, setWinStartUtc] = useState(990);
  const [winEndUtc, setWinEndUtc] = useState(30);
  const [winCostBps, setWinCostBps] = useState(5000);
  const [hasDiscountWin, setHasDiscountWin] = useState(false);
  const [savingPrice, setSavingPrice] = useState(false);

  useEffect(() => {
    if (!activeNode) return;
    setFlags(activeNode.feature_flags);
    setEssence(activeNode.core_payload.essence);
    setAllowedTools([...activeNode.contract.allowed_tools]);
    setApprovalTools([...activeNode.contract.approval_required_tools]);

    const sec = nodeSecurityMap[activeNode.node_id] ?? DEFAULT_SECURITY_POLICY;
    setSecTier(sec.tier);
    setSecToolAllow(sec.tool_allowlist.join(', '));
    setSecCmdAllow(sec.cmd_allowlist.join(', '));
    setSecTimeoutSec(sec.approval_timeout_sec);
    setSecTimeoutAction(sec.approval_timeout_action);

    const pr = nodePricingMap[activeNode.node_id] ?? DEFAULT_NODE_PRICING;
    setPriceIn(pr.base_in_micros_per_1m);
    setPriceCached(pr.base_cached_in_micros_per_1m);
    setPriceOut(pr.base_out_micros_per_1m);
    if (pr.windows.length > 0) {
      setHasDiscountWin(true);
      setWinStartUtc(pr.windows[0].start_min_utc);
      setWinEndUtc(pr.windows[0].end_min_utc);
      setWinCostBps(pr.windows[0].cost_bps);
    } else {
      setHasDiscountWin(false);
    }
  }, [activeNode, nodeSecurityMap, nodePricingMap]);

  const handleSaveSecurity = async () => {
    if (!activeNode || !onSaveNodeSecurity) return;
    setSavingSec(true);
    try {
      const splitList = (raw: string) =>
        raw
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
      await onSaveNodeSecurity(activeNode.node_id, {
        tier: secTier,
        tool_allowlist: splitList(secToolAllow),
        cmd_allowlist: splitList(secCmdAllow),
        approval_timeout_sec: Math.max(0, Number(secTimeoutSec) || 0),
        approval_timeout_action: secTimeoutAction,
      });
    } finally {
      setSavingSec(false);
    }
  };

  const handleSavePricing = async () => {
    if (!activeNode || !onSaveNodePricing) return;
    setSavingPrice(true);
    try {
      await onSaveNodePricing(activeNode.node_id, {
        base_in_micros_per_1m: Math.max(0, Number(priceIn) || 0),
        base_cached_in_micros_per_1m: Math.max(0, Number(priceCached) || 0),
        base_out_micros_per_1m: Math.max(0, Number(priceOut) || 0),
        windows: hasDiscountWin
          ? [
              {
                start_min_utc: Math.max(0, Math.min(1439, Number(winStartUtc) || 0)),
                end_min_utc: Math.max(0, Math.min(1439, Number(winEndUtc) || 0)),
                cost_bps: Math.max(1, Number(winCostBps) || 10000),
              },
            ]
          : [],
      });
    } finally {
      setSavingPrice(false);
    }
  };

  const toggleFlag = (mask: number) => {
    setFlags((prev) => (prev & mask ? prev & ~mask : prev | mask));
  };

  const handleSaveMeta = async () => {
    if (!activeNode) return;
    setSaving(true);
    try {
      await onPatchNodeMeta(activeNode.node_id, {
        feature_flags: flags,
        core_payload: {
          essence,
          samples: activeNode.core_payload.samples,
        },
        allowed_tools: allowedTools,
        approval_required_tools: approvalTools,
      });
    } finally {
      setSaving(false);
    }
  };

  const handleConfirmOffboard = async () => {
    if (!activeNode) return;
    await onOffboardNode(
      activeNode.node_id,
      offboardPolicy,
      offboardPolicy === 1 && handoverTarget ? handoverTarget : undefined,
    );
    setShowOffboard(false);
  };

  return (
    <div className="page-stack">
      <div className="two-col">
        {/* Left: 高危操作待审批队列 */}
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <ShieldAlert size={16} color="var(--accent-amber)" />
                高危操作待审批队列 (op=404)
              </div>
              <div className="card-subtitle">
                Rust 硬权限门实时拦截高危工具调用，放行后通过 op=209 恢复节点执行
              </div>
            </div>
            {mode === 'demo' && activeNode && (
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => onDemoTriggerApproval(activeNode.node_id)}
              >
                <Plus size={13} />
                模拟拦截
              </button>
            )}
          </div>

          {approvals.length === 0 ? (
            <div
              style={{
                padding: '28px 16px',
                textAlign: 'center',
                color: 'var(--text-muted)',
                background: 'var(--bg-surface-subtle)',
                borderRadius: 12,
                border: '1px dashed var(--border-strong)',
              }}
            >
              <CheckCircle2 size={28} color="var(--accent-emerald)" style={{ marginBottom: 6 }} />
              <div style={{ fontWeight: 600, color: 'var(--text-primary)' }}>
                当前无待审批高危操作
              </div>
              <div style={{ fontSize: 12.5, marginTop: 3 }}>
                当任意节点申请执行受限工具时，实时审批卡片将自动弹出至此队列。
              </div>
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
              {approvals.map((apr) => {
                const profile = getNodeDisplayProfile(apr.node_id);
                const resolvedAvatar = resolveAvatarSelection(null, avatarBindings, apr.node_id);
                const resolvedPack = resolvedAvatar.spritePackId
                  ? (spritePacks.find((p) => p.id === resolvedAvatar.spritePackId) ?? null)
                  : null;
                const resolvedGlb = resolvedAvatar.model3dId
                  ? (glbModels.find((m) => m.id === resolvedAvatar.model3dId) ?? null)
                  : null;
                const customName = avatarBindings[apr.node_id]?.display_name;
                const aprNode = nodes.find((n) => n.node_id === apr.node_id);
                const aprPose = aprNode
                  ? getChibiPoseForNodeState(aprNode.lifecycle_state, aprNode.reason_code)
                  : 'blocked';
                return (
                  <div
                    key={apr.approval_id}
                    style={{
                      border: '1px solid var(--accent-amber)',
                      background: 'var(--bg-surface-subtle)',
                      borderRadius: 12,
                      padding: 14,
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 10,
                    }}
                  >
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 8,
                        flexWrap: 'wrap',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                        {(resolvedAvatar.isBuiltIn ||
                          resolvedAvatar.customUrl ||
                          resolvedPack ||
                          resolvedAvatar.model3dId) && (
                          <AvatarPortrait
                            presetId={resolvedAvatar.presetId}
                            customUrl={resolvedAvatar.customUrl}
                            spritePack={resolvedPack}
                            spriteClipUrls={spriteClipUrls}
                            model3dId={resolvedAvatar.model3dId}
                            glbModelName={resolvedGlb?.name}
                            alt={customName || profile.displayName}
                            monogram={resolvedAvatar.preset?.monogram || profile.avatarText}
                            accent={resolvedAvatar.preset?.accent || profile.accentColor}
                            size={34}
                            pose={aprPose}
                            showBase={false}
                          />
                        )}
                        <span className="badge tone-amber">
                          <AlertTriangle size={12} />
                          待审批
                        </span>
                        <strong>{customName || profile.displayName}</strong>
                        <span className="mono" style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                          {apr.node_id}
                        </span>
                      </div>
                      <span className="badge tone-rose mono">{apr.tool_id}</span>
                    </div>

                    <div
                      className="mono"
                      style={{
                        fontSize: 11.5,
                        color: 'var(--text-muted)',
                        display: 'flex',
                        gap: 12,
                        flexWrap: 'wrap',
                      }}
                    >
                      <span>id: {apr.approval_id}</span>
                      {apr.space_id && <span>space: {apr.space_id}</span>}
                      <span>turn: {apr.turn_id}</span>
                    </div>

                    {(() => {
                      const aObj = (apr.args && typeof apr.args === 'object' ? apr.args : {}) as Record<string, unknown>;
                      const cmd = typeof aObj.command === 'string' ? aObj.command : '';
                      const cwd = typeof aObj.cwd === 'string' ? aObj.cwd : '';
                      const host = typeof aObj.host === 'string' ? aObj.host : '';
                      const reason = typeof aObj.reason === 'string' ? aObj.reason : '';
                      const files = Array.isArray(aObj.file_changes)
                        ? aObj.file_changes
                        : Array.isArray(aObj.fileChanges)
                          ? aObj.fileChanges
                          : [];
                      if (cmd || cwd || reason || files.length > 0) {
                        return (
                          <div style={{ display: 'flex', flexDirection: 'column', gap: 6, fontSize: 12 }}>
                            {host && (
                              <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                                来源设备: {host}
                              </div>
                            )}
                            {cmd && (
                              <div
                                className="mono"
                                style={{
                                  background: 'rgba(15, 23, 42, 0.08)',
                                  border: '1px solid var(--border-subtle)',
                                  borderRadius: 8,
                                  padding: '8px 10px',
                                  wordBreak: 'break-all',
                                  fontWeight: 600,
                                }}
                              >
                                $ {cmd}
                              </div>
                            )}
                            {files.length > 0 && (
                              <div className="mono" style={{ fontSize: 11.5 }}>
                                变更文件:{' '}
                                {files
                                  .slice(0, 6)
                                  .map((f: unknown) => {
                                    const fo = (f && typeof f === 'object' ? f : {}) as Record<string, unknown>;
                                    return String(fo.path ?? fo.file ?? f);
                                  })
                                  .join(', ')}
                              </div>
                            )}
                            {cwd && (
                              <div className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                                工作目录: {cwd}
                              </div>
                            )}
                            {reason && (
                              <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                                原因说明: {reason}
                              </div>
                            )}
                          </div>
                        );
                      }
                      return <pre className="json-box">{JSON.stringify(apr.args, null, 2)}</pre>;
                    })()}

                    <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        onClick={() => void onResolveApproval(apr.approval_id, 1)}
                      >
                        <Check size={13} />
                        {formatCodeLabel(lookupEntry(APPROVAL_DECISION_DICT, 1), showRawCodes)}
                      </button>
                      <button
                        type="button"
                        className="btn btn-emerald btn-sm"
                        onClick={() => void onResolveApproval(apr.approval_id, 2)}
                      >
                        <CheckCircle2 size={13} />
                        {formatCodeLabel(lookupEntry(APPROVAL_DECISION_DICT, 2), showRawCodes)}
                      </button>
                      <button
                        type="button"
                        className="btn btn-rose btn-sm"
                        onClick={() => void onResolveApproval(apr.approval_id, 0)}
                      >
                        <X size={13} />
                        {formatCodeLabel(lookupEntry(APPROVAL_DECISION_DICT, 0), showRawCodes)}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Right: 节点权限与能力开关面板 */}
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <Sliders size={16} color="var(--accent-blue)" />
                节点权限与能力白盒 (op=105 热推)
              </div>
              <div className="card-subtitle">
                修改位掩码、内核人设与工具白名单后保存，将立即递增 meta_version 并热推至节点
              </div>
            </div>
            {activeNode && (
              <select
                className="select mono"
                value={activeNode.node_id}
                onChange={(e) => onSelectNode(e.target.value)}
              >
                {nodes.map((n) => (
                  <option key={n.node_id} value={n.node_id}>
                    {n.node_id} (v{n.meta_version})
                  </option>
                ))}
              </select>
            )}
          </div>

          {!activeNode ? (
            <div style={{ color: 'var(--text-muted)', fontSize: 13 }}>暂无可编辑节点。</div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                  padding: '8px 12px',
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  {(() => {
                    const av = resolveAvatarSelection(null, avatarBindings, activeNode.node_id);
                    const pack = av.spritePackId
                      ? (spritePacks.find((p) => p.id === av.spritePackId) ?? null)
                      : null;
                    const glb = av.model3dId
                      ? (glbModels.find((m) => m.id === av.model3dId) ?? null)
                      : null;
                    const prof = getNodeDisplayProfile(activeNode.node_id);
                    return av.isBuiltIn || av.customUrl || pack || av.model3dId ? (
                      <AvatarPortrait
                        presetId={av.presetId}
                        customUrl={av.customUrl}
                        spritePack={pack}
                        spriteClipUrls={spriteClipUrls}
                        model3dId={av.model3dId}
                        glbModelName={glb?.name}
                        alt={avatarBindings[activeNode.node_id]?.display_name || prof.displayName}
                        monogram={av.preset?.monogram || prof.avatarText}
                        accent={av.preset?.accent || prof.accentColor}
                        size={34}
                        pose={getChibiPoseForNodeState(
                          activeNode.lifecycle_state,
                          activeNode.reason_code,
                        )}
                        showBase={false}
                      />
                    ) : null;
                  })()}
                  <span className="mono" style={{ fontWeight: 700 }}>
                    {activeNode.node_id}
                  </span>
                  <span className="badge tone-neutral mono">
                    meta_v{activeNode.meta_version}
                  </span>
                  <span className="badge tone-blue mono">flags={flags}</span>
                </div>
                {(() => {
                  const st = formatLifecycleComposite(
                    activeNode.lifecycle_state,
                    activeNode.reason_code,
                    showRawCodes,
                  );
                  return <span className={`badge tone-${st.tone}`}>{st.text}</span>;
                })()}
              </div>

              {/* Feature Flags Bits 0..6 */}
              <div>
                <div style={{ fontWeight: 600, fontSize: 12.5, marginBottom: 4 }}>
                  🌍 世界规则开关 (World Rules · bits 0..6)
                </div>
                <div style={{ fontSize: 11.5, color: 'var(--text-muted)', marginBottom: 8 }}>
                  仅高危外部工具需要人工审批；成长、记忆沉淀与合作印象均由引擎按世界规则自动驱动
                </div>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  {FEATURE_FLAGS_DICT.map((f) => {
                    const enabled = (flags & f.mask) !== 0;
                    return (
                      <div key={f.bit} className="switch-row">
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontWeight: 600, fontSize: 12.5 }}>
                            {f.label}{' '}
                            {showRawCodes && (
                              <span className="mono" style={{ color: 'var(--text-muted)', fontSize: 11 }}>
                                · bit {f.bit} ({f.mask})
                              </span>
                            )}
                          </div>
                          <div style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>{f.desc}</div>
                        </div>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={enabled}
                          className={`toggle-switch ${enabled ? 'on' : ''}`}
                          onClick={() => toggleFlag(f.mask)}
                        >
                          <span className="toggle-knob" />
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>

              {/* Core Payload Essence */}
              <div>
                <div style={{ fontWeight: 600, fontSize: 12.5, marginBottom: 6 }}>
                  内核定位与职责摘要 (core_payload.essence)
                </div>
                <textarea
                  className="textarea"
                  value={essence}
                  onChange={(e) => setEssence(e.target.value)}
                />
              </div>

              {/* Allowed Tools */}
              <div>
                <div style={{ fontWeight: 600, fontSize: 12.5, marginBottom: 6 }}>
                  免审批工具白名单 (allowed_tools)
                </div>
                <div className="pill-row" style={{ marginBottom: 6 }}>
                  {allowedTools.map((tool) => (
                    <span key={tool} className="badge tone-emerald mono">
                      {tool}
                      <button
                        type="button"
                        style={{ border: 'none', background: 'none', cursor: 'pointer', color: 'inherit', padding: 0, display: 'inline-flex' }}
                        onClick={() => setAllowedTools((prev) => prev.filter((t) => t !== tool))}
                      >
                        <X size={11} />
                      </button>
                    </span>
                  ))}
                </div>
                <div style={{ display: 'flex', gap: 6 }}>
                  <input
                    className="input mono"
                    style={{ flex: 1 }}
                    placeholder="添加工具 ID，如 fs.read"
                    value={newAllowed}
                    onChange={(e) => setNewAllowed(e.target.value)}
                  />
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      const t = newAllowed.trim();
                      if (t && !allowedTools.includes(t)) {
                        setAllowedTools((prev) => [...prev, t]);
                        setNewAllowed('');
                      }
                    }}
                  >
                    <Plus size={13} />
                    添加
                  </button>
                </div>
              </div>

              {/* Approval Required Tools */}
              <div>
                <div style={{ fontWeight: 600, fontSize: 12.5, marginBottom: 6 }}>
                  强制审批工具列表 (approval_required_tools)
                </div>
                <div className="pill-row" style={{ marginBottom: 6 }}>
                  {approvalTools.map((tool) => (
                    <span key={tool} className="badge tone-amber mono">
                      {tool}
                      <button
                        type="button"
                        style={{ border: 'none', background: 'none', cursor: 'pointer', color: 'inherit', padding: 0, display: 'inline-flex' }}
                        onClick={() => setApprovalTools((prev) => prev.filter((t) => t !== tool))}
                      >
                        <X size={11} />
                      </button>
                    </span>
                  ))}
                </div>
                <div style={{ display: 'flex', gap: 6 }}>
                  <input
                    className="input mono"
                    style={{ flex: 1 }}
                    placeholder="添加受控工具 ID，如 shell.exec"
                    value={newApproval}
                    onChange={(e) => setNewApproval(e.target.value)}
                  />
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      const t = newApproval.trim();
                      if (t && !approvalTools.includes(t)) {
                        setApprovalTools((prev) => [...prev, t]);
                        setNewApproval('');
                      }
                    }}
                  >
                    <Plus size={13} />
                    添加
                  </button>
                </div>
              </div>

              <div
                style={{
                  display: 'flex',
                  justifyContent: 'space-between',
                  alignItems: 'center',
                  gap: 10,
                  paddingTop: 8,
                  borderTop: '1px solid var(--border-subtle)',
                  flexWrap: 'wrap',
                }}
              >
                <button
                  type="button"
                  className="btn btn-rose"
                  disabled={activeNode.lifecycle_state === 6}
                  onClick={() => setShowOffboard(true)}
                >
                  <UserMinus size={14} />
                  离职注销 (offboard)
                </button>
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={saving || activeNode.lifecycle_state === 6}
                  onClick={() => void handleSaveMeta()}
                >
                  <Save size={14} />
                  {saving ? '热推中...' : '保存并热推 (op=105)'}
                </button>
              </div>
            </div>
          )}
        </section>
      </div>

      {/* Security Tier Pass-Through & Pricing Rate Card */}
      {activeNode && (
        <div className="two-col">
          <section className="card">
            <div className="card-header">
              <div>
                <div className="card-title">
                  <Shield size={16} color="var(--accent-blue)" />
                  安全分级与原生透传 (/v1/nodes/{activeNode.node_id}/security)
                </div>
                <div className="card-subtitle">
                  Agent 注册自声明优先；管理端保存后立即通过 op=105 热推并透传至 Claude/Codex/Gemini 原生权限参数
                </div>
              </div>
              <span className={`badge tone-${lookupEntry(SECURITY_TIER_DICT, secTier).tone} mono`}>
                {formatCodeLabel(lookupEntry(SECURITY_TIER_DICT, secTier), showRawCodes)}
              </span>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 8 }}>
                {([0, 1, 2] as SecurityTier[]).map((t) => {
                  const entry = lookupEntry(SECURITY_TIER_DICT, t);
                  return (
                    <button
                      key={t}
                      type="button"
                      className={`btn btn-sm ${secTier === t ? 'btn-primary' : ''}`}
                      onClick={() => setSecTier(t)}
                      title={entry.desc}
                    >
                      {formatCodeLabel(entry, showRawCodes)}
                    </button>
                  );
                })}
              </div>

              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                <span>工具白名单 (tool_allowlist，逗号分隔)</span>
                <input
                  className="input mono"
                  placeholder="fs.write, fs.patch"
                  value={secToolAllow}
                  onChange={(e) => setSecToolAllow(e.target.value)}
                />
              </label>

              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                <span>命令白名单 (cmd_allowlist，逗号分隔)</span>
                <input
                  className="input mono"
                  placeholder="cargo, git, npm, pytest"
                  value={secCmdAllow}
                  onChange={(e) => setSecCmdAllow(e.target.value)}
                />
              </label>

              <div style={{ display: 'grid', gridTemplateColumns: '1fr 1.4fr', gap: 8 }}>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                  <span>审批超时解堵 (秒，0=不超时)</span>
                  <input
                    type="number"
                    min={0}
                    className="input mono"
                    value={secTimeoutSec}
                    onChange={(e) => setSecTimeoutSec(Number(e.target.value))}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                  <span>超时动作</span>
                  <select
                    className="select"
                    value={secTimeoutAction}
                    onChange={(e) =>
                      setSecTimeoutAction(Number(e.target.value) as ApprovalTimeoutAction)
                    }
                  >
                    {([0, 1] as ApprovalTimeoutAction[]).map((a) => (
                      <option key={a} value={a}>
                        {formatCodeLabel(lookupEntry(APPROVAL_TIMEOUT_ACTION_DICT, a), showRawCodes)}
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={savingSec || !onSaveNodeSecurity}
                  onClick={() => void handleSaveSecurity()}
                >
                  <Save size={13} />
                  {savingSec ? '热推中...' : '保存安全分级并热推'}
                </button>
              </div>
            </div>
          </section>

          <section className="card">
            <div className="card-header">
              <div>
                <div className="card-title">
                  <Coins size={16} color="var(--accent-emerald)" />
                  节点分时定价表 (/v1/nodes/{activeNode.node_id}/pricing)
                </div>
                <div className="card-subtitle">
                  纯费率表（绝不锁死白天调用），用于成本核算与空间级自动择优路由
                </div>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => {
                  setPriceIn(270000);
                  setPriceCached(70000);
                  setPriceOut(1100000);
                  setHasDiscountWin(true);
                  setWinStartUtc(990);
                  setWinEndUtc(30);
                  setWinCostBps(5000);
                }}
              >
                套用 DeepSeek 夜间 5 折
              </button>
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 8 }}>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>输入 μUSD/1M</span>
                  <input
                    type="number"
                    min={0}
                    className="input mono"
                    value={priceIn}
                    onChange={(e) => setPriceIn(Number(e.target.value))}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>缓存 μUSD/1M</span>
                  <input
                    type="number"
                    min={0}
                    className="input mono"
                    value={priceCached}
                    onChange={(e) => setPriceCached(Number(e.target.value))}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>输出 μUSD/1M</span>
                  <input
                    type="number"
                    min={0}
                    className="input mono"
                    value={priceOut}
                    onChange={(e) => setPriceOut(Number(e.target.value))}
                  />
                </label>
              </div>

              <label style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 12.5 }}>
                <input
                  type="checkbox"
                  checked={hasDiscountWin}
                  onChange={(e) => setHasDiscountWin(e.target.checked)}
                />
                <span>启用分时折价窗口（支持跨 UTC 零点环绕）</span>
              </label>

              {hasDiscountWin && (
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, 1fr)', gap: 8 }}>
                  <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                    <span>开始 UTC 分钟</span>
                    <input
                      type="number"
                      min={0}
                      max={1439}
                      className="input mono"
                      value={winStartUtc}
                      onChange={(e) => setWinStartUtc(Number(e.target.value))}
                    />
                  </label>
                  <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                    <span>结束 UTC 分钟</span>
                    <input
                      type="number"
                      min={0}
                      max={1439}
                      className="input mono"
                      value={winEndUtc}
                      onChange={(e) => setWinEndUtc(Number(e.target.value))}
                    />
                  </label>
                  <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                    <span>费率 bps (5000=5折)</span>
                    <input
                      type="number"
                      min={1}
                      max={50000}
                      className="input mono"
                      value={winCostBps}
                      onChange={(e) => setWinCostBps(Number(e.target.value))}
                    />
                  </label>
                </div>
              )}

              <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={savingPrice || !onSaveNodePricing}
                  onClick={() => void handleSavePricing()}
                >
                  <Save size={13} />
                  {savingPrice ? '保存中...' : '保存定价表'}
                </button>
              </div>
            </div>
          </section>
        </div>
      )}

      {/* Offboard Modal */}
      {showOffboard && activeNode && (
        <div className="modal-backdrop" onClick={() => setShowOffboard(false)}>
          <div className="modal-card" onClick={(e) => e.stopPropagation()}>
            <div className="card-title" style={{ color: 'var(--accent-rose)' }}>
              <UserMinus size={16} />
              确认离职注销节点：{activeNode.node_id}
            </div>
            <div style={{ fontSize: 13, color: 'var(--text-secondary)' }}>
              离职后该节点将永久进入终态 <span className="mono">Offboarded (6:501)</span>，退出所有空间并保留共享记忆。请选择其私有记忆处理策略：
            </div>

            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {([0, 1, 2] as OffboardMemPolicy[]).map((p) => {
                const entry = lookupEntry(OFFBOARD_POLICY_DICT, p);
                return (
                  <label
                    key={p}
                    style={{
                      display: 'flex',
                      alignItems: 'flex-start',
                      gap: 10,
                      padding: 10,
                      borderRadius: 10,
                      border:
                        offboardPolicy === p
                          ? '1px solid var(--accent-blue)'
                          : '1px solid var(--border-subtle)',
                      background: 'var(--bg-surface-subtle)',
                      cursor: 'pointer',
                    }}
                  >
                    <input
                      type="radio"
                      name="offboard_policy"
                      checked={offboardPolicy === p}
                      onChange={() => setOffboardPolicy(p)}
                      style={{ marginTop: 3 }}
                    />
                    <div>
                      <div style={{ fontWeight: 600, fontSize: 13 }}>
                        {formatCodeLabel(entry, true)}
                      </div>
                      <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>{entry.desc}</div>
                    </div>
                  </label>
                );
              })}
            </div>

            {offboardPolicy === 1 && (
              <label style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12.5 }}>
                <span>接任节点 ID (target_node_id)</span>
                <select
                  className="select mono"
                  value={handoverTarget}
                  onChange={(e) => setHandoverTarget(e.target.value)}
                >
                  <option value="">-- 选择接任节点 --</option>
                  {nodes
                    .filter((n) => n.node_id !== activeNode.node_id && n.lifecycle_state !== 6)
                    .map((n) => (
                      <option key={n.node_id} value={n.node_id}>
                        {n.node_id}
                      </option>
                    ))}
                </select>
              </label>
            )}

            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
              <button type="button" className="btn" onClick={() => setShowOffboard(false)}>
                取消
              </button>
              <button
                type="button"
                className="btn btn-rose"
                onClick={() => void handleConfirmOffboard()}
              >
                确认执行离职
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
