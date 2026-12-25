import { useEffect, useMemo, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronUp,
  Code2,
  Copy,
  Plug,
  Plus,
  Rocket,
  RotateCcw,
  Save,
  Sparkles,
  Trash2,
  X,
  Zap,
} from 'lucide-react';
import type {
  MetricRule,
  NodeMeta,
  NodeMetaPatchPayload,
  ReasoningEffort,
  RelationImpression,
  RelationUpsertBody,
  RuntimeControl,
  Space,
} from '../types';
import {
  type AgentConnectionProfile,
  SYNC_MODE_OPTIONS,
  getAccessBadgeText,
  getAccessShortTag,
  getApiPlatformPreset,
  getExternalCliPreset,
  inferFallbackAgentProfile,
} from '../agentProfiles';
import {
  FEATURE_FLAGS_DICT,
  METRIC_OP_DICT,
  REASONING_EFFORT_DICT,
  lookupEntry,
} from '../dictionary';

export interface NodeMetaEditorProps {
  node: NodeMeta;
  nodes: NodeMeta[];
  spaces: Space[];
  relations: RelationImpression[];
  showRawCodes: boolean;
  connectionProfile?: AgentConnectionProfile | null;
  onOpenConnectionKit?: (nodeId: string) => void;
  onPatchNodeMeta: (nodeId: string, patch: NodeMetaPatchPayload) => Promise<void>;
  onUpdateMetric: (nodeId: string, metricId: string, value: number) => Promise<void>;
  onToggleSpaceMembership?: (spaceId: string, nodeId: string, join: boolean) => Promise<void>;
  onUpsertRelation?: (
    nodeId: string,
    targetNodeId: string,
    body: RelationUpsertBody,
  ) => Promise<void>;
  onReflectRelation?: (nodeId: string, targetNodeId: string) => Promise<void>;
}

const EFFORT_OPTIONS: {
  code: ReasoningEffort;
  shortCn: string;
  autoBudget: number | null;
  dispatchHint: string;
}[] = [
  {
    code: 0,
    shortCn: '自动',
    autoBudget: null,
    dispatchHint:
      'Anthropic / OpenAI-compat 沿用节点默认 · Codex / Claude Code CLI 不附加推理档位覆写',
  },
  {
    code: 1,
    shortCn: '关闭',
    autoBudget: 0,
    dispatchHint:
      'Anthropic 关闭 thinking · OpenAI-compat reasoning_effort="none" · Codex / Claude Code CLI 关闭扩展思考',
  },
  {
    code: 2,
    shortCn: '低',
    autoBudget: 1024,
    dispatchHint:
      'Anthropic thinking.budget_tokens=1024 · OpenAI-compat reasoning_effort="low" · Codex / Claude Code CLI low',
  },
  {
    code: 3,
    shortCn: '中',
    autoBudget: 4096,
    dispatchHint:
      'Anthropic thinking.budget_tokens=4096 · OpenAI-compat reasoning_effort="medium" · Codex / Claude Code CLI medium',
  },
  {
    code: 4,
    shortCn: '高',
    autoBudget: 12000,
    dispatchHint:
      'Anthropic thinking.budget_tokens=12000 · OpenAI-compat reasoning_effort="high" · Codex / Claude Code CLI high',
  },
  {
    code: 5,
    shortCn: '极限',
    autoBudget: 24000,
    dispatchHint:
      'Anthropic thinking.budget_tokens=24000 · OpenAI-compat reasoning_effort="high" · Codex CLI xhigh · Claude Code CLI max',
  },
];

const CLI_ARG_HINT_CHIPS = ['--full-auto', '--max-turns 8', '--no-stream'] as const;

const IDLE_SLEEP_CHIPS: { label: string; value: number }[] = [
  { label: '不休眠 0', value: 0 },
  { label: '5分钟 300', value: 300 },
  { label: '15分钟 900', value: 900 },
  { label: '30分钟 1800', value: 1800 },
];

const TOKEN_BUDGET_CHIPS: { label: string; value: number }[] = [
  { label: '不限 0', value: 0 },
  { label: '10万', value: 100000 },
  { label: '20万', value: 200000 },
  { label: '50万', value: 500000 },
];

const METRIC_OP_CODES = [0, 1, 2, 3] as const;

function parseCliArgsInput(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  return trimmed.split(/\s+/).filter(Boolean);
}

function appendCliArgChip(current: string, chip: string): string {
  const trimmed = current.trim();
  if (!trimmed) return chip;
  if (trimmed === chip || trimmed.includes(chip)) return trimmed;
  return `${trimmed} ${chip}`;
}

function parseNonNegInt(raw: string): number {
  const n = Number(raw);
  if (!Number.isFinite(n) || n <= 0) return 0;
  return Math.floor(n);
}

function formatTokensCompact(tokens: number): string {
  if (!Number.isFinite(tokens) || tokens <= 0) return '0';
  if (tokens >= 1_000_000) {
    const m = tokens / 1_000_000;
    return `${Number.isInteger(m) ? m : m.toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    const k = tokens / 1_000;
    return `${Number.isInteger(k) ? k : k.toFixed(1)}K`;
  }
  return String(tokens);
}

export function NodeMetaEditor(props: NodeMetaEditorProps) {
  const {
    node,
    nodes,
    spaces,
    relations,
    showRawCodes,
    connectionProfile,
    onOpenConnectionKit,
    onPatchNodeMeta,
    onUpdateMetric,
    onToggleSpaceMembership,
    onUpsertRelation,
    onReflectRelation,
  } = props;

  // Section 1: JSON preview
  const [showMetaJson, setShowMetaJson] = useState(false);
  const [jsonCopied, setJsonCopied] = useState(false);

  // Section 2: Runtime control
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffort>(
    node.runtime_control?.reasoning_effort ?? 0,
  );
  const [thinkingBudget, setThinkingBudget] = useState<string>(
    String(node.runtime_control?.thinking_budget_tokens ?? 0),
  );
  const [modelOverride, setModelOverride] = useState<string>(
    node.runtime_control?.model_override ?? '',
  );
  const [serviceTier, setServiceTier] = useState<string>(
    node.runtime_control?.service_tier ?? '',
  );
  const [cliArgsText, setCliArgsText] = useState<string>(
    (node.runtime_control?.cli_extra_args ?? []).join(' '),
  );
  const [runtimeSaving, setRuntimeSaving] = useState(false);

  // Section 3: Core payload (essence + samples) & natural-language capability_note
  const [capabilityNote, setCapabilityNote] = useState<string>(node.capability_note ?? '');
  const [essence, setEssence] = useState<string>(node.core_payload.essence);
  const [samples, setSamples] = useState<string[]>(() => [...(node.core_payload.samples ?? [])]);
  const [newSampleInput, setNewSampleInput] = useState('');

  // Section 4: Tools (allowed + approval_required)
  const [allowedTools, setAllowedTools] = useState<string[]>(() => [
    ...(node.contract.allowed_tools ?? []),
  ]);
  const [newAllowedTool, setNewAllowedTool] = useState('');
  const [approvalTools, setApprovalTools] = useState<string[]>(() => [
    ...(node.contract.approval_required_tools ?? []),
  ]);
  const [newApprovalTool, setNewApprovalTool] = useState('');

  // Section 5: Contract (idle_sleep_sec + token_budget_daily)
  const [idleSleepSec, setIdleSleepSec] = useState<string>(
    String(node.contract.idle_sleep_sec ?? 0),
  );
  const [tokenBudgetDaily, setTokenBudgetDaily] = useState<string>(
    String(node.contract.token_budget_daily ?? 0),
  );

  // Section 6: Feature flags
  const [featureFlags, setFeatureFlags] = useState<number>(node.feature_flags);

  // Section 7: Metric rules
  const [metricRules, setMetricRules] = useState<MetricRule[]>(() =>
    (node.metric_rules ?? []).map((r) => ({ ...r })),
  );
  const [ruleMetricId, setRuleMetricId] = useState('m_01');
  const [ruleOp, setRuleOp] = useState<number>(0);
  const [ruleThreshold, setRuleThreshold] = useState('0.3');
  const [ruleHint, setRuleHint] = useState('');

  // Section 8: Save state
  const [fullSaving, setFullSaving] = useState(false);

  // Section 9: Relation reflection & advanced manual override
  const [reflectTarget, setReflectTarget] = useState('');
  const [reflecting, setReflecting] = useState(false);
  const [showManualRelation, setShowManualRelation] = useState(false);
  const [relTarget, setRelTarget] = useState('');
  const [relAffinity, setRelAffinity] = useState(0.5);
  const [relNote, setRelNote] = useState('');

  const resetDraftFromNode = (source: NodeMeta) => {
    const rc = source.runtime_control;
    setReasoningEffort(rc?.reasoning_effort ?? 0);
    setThinkingBudget(String(rc?.thinking_budget_tokens ?? 0));
    setModelOverride(rc?.model_override ?? '');
    setServiceTier(rc?.service_tier ?? '');
    setCliArgsText((rc?.cli_extra_args ?? []).join(' '));
    setCapabilityNote(source.capability_note ?? '');
    setEssence(source.core_payload.essence);
    setSamples([...(source.core_payload.samples ?? [])]);
    setAllowedTools([...(source.contract.allowed_tools ?? [])]);
    setApprovalTools([...(source.contract.approval_required_tools ?? [])]);
    setIdleSleepSec(String(source.contract.idle_sleep_sec ?? 0));
    setTokenBudgetDaily(String(source.contract.token_budget_daily ?? 0));
    setFeatureFlags(source.feature_flags);
    setMetricRules((source.metric_rules ?? []).map((r) => ({ ...r })));
  };

  // Re-sync draft whenever the active node or its meta_version changes
  // (avoids overwriting unsaved edits when only live metrics like m_01 tick)
  useEffect(() => {
    resetDraftFromNode(node);
    setNewSampleInput('');
    setNewAllowedTool('');
    setNewApprovalTool('');
    setRuleHint('');
    setReflectTarget('');
    setReflecting(false);
    setShowManualRelation(false);
    setRelTarget('');
    setRelNote('');
    setJsonCopied(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [node.node_id, node.meta_version]);

  const buildRuntimeControl = (): RuntimeControl => {
    const thinkingBudgetTokens = parseNonNegInt(thinkingBudget);
    const trimmedModel = modelOverride.trim();
    const trimmedTier = serviceTier.trim().toLowerCase();
    return {
      reasoning_effort: reasoningEffort,
      thinking_budget_tokens: thinkingBudgetTokens,
      model_override: trimmedModel ? trimmedModel : null,
      service_tier: trimmedTier && trimmedTier !== 'default' && trimmedTier !== 'auto' ? trimmedTier : null,
      cli_extra_args: parseCliArgsInput(cliArgsText),
    };
  };

  const parsedIdleSleep = parseNonNegInt(idleSleepSec);
  const parsedTokenBudget = parseNonNegInt(tokenBudgetDaily);

  const isDirty = useMemo(() => {
    const origRc = node.runtime_control;
    const draftRc = {
      reasoning_effort: reasoningEffort,
      thinking_budget_tokens: parseNonNegInt(thinkingBudget),
      model_override: modelOverride.trim() ? modelOverride.trim() : null,
      cli_extra_args: parseCliArgsInput(cliArgsText),
    };
    const origRcNorm = {
      reasoning_effort: origRc?.reasoning_effort ?? 0,
      thinking_budget_tokens: origRc?.thinking_budget_tokens ?? 0,
      model_override: origRc?.model_override?.trim() ? origRc.model_override.trim() : null,
      cli_extra_args: origRc?.cli_extra_args ?? [],
    };
    if (JSON.stringify(draftRc) !== JSON.stringify(origRcNorm)) return true;
    if (capabilityNote.trim() !== (node.capability_note ?? '').trim()) return true;
    if (essence !== node.core_payload.essence) return true;
    if (JSON.stringify(samples) !== JSON.stringify(node.core_payload.samples ?? [])) return true;
    if (featureFlags !== node.feature_flags) return true;
    if (JSON.stringify(allowedTools) !== JSON.stringify(node.contract.allowed_tools ?? [])) {
      return true;
    }
    if (
      JSON.stringify(approvalTools) !==
      JSON.stringify(node.contract.approval_required_tools ?? [])
    ) {
      return true;
    }
    if (parsedIdleSleep !== (node.contract.idle_sleep_sec ?? 0)) return true;
    if (parsedTokenBudget !== (node.contract.token_budget_daily ?? 0)) return true;
    if (JSON.stringify(metricRules) !== JSON.stringify(node.metric_rules ?? [])) return true;
    return false;
  }, [
    node,
    reasoningEffort,
    thinkingBudget,
    modelOverride,
    cliArgsText,
    capabilityNote,
    essence,
    samples,
    featureFlags,
    allowedTools,
    approvalTools,
    parsedIdleSleep,
    parsedTokenBudget,
    metricRules,
  ]);

  const metaJsonText = useMemo(() => JSON.stringify(node, null, 2), [node]);
  const isOffboarded = node.lifecycle_state === 6;

  const handleCopyJson = async () => {
    try {
      await navigator.clipboard.writeText(metaJsonText);
      setJsonCopied(true);
      window.setTimeout(() => setJsonCopied(false), 1800);
    } catch {
      // Fallback copy via temporary textarea
      const ta = document.createElement('textarea');
      ta.value = metaJsonText;
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      try {
        document.execCommand('copy');
        setJsonCopied(true);
        window.setTimeout(() => setJsonCopied(false), 1800);
      } finally {
        document.body.removeChild(ta);
      }
    }
  };

  const handlePushRuntimeControl = async () => {
    setRuntimeSaving(true);
    try {
      await onPatchNodeMeta(node.node_id, {
        runtime_control: buildRuntimeControl(),
      });
    } finally {
      setRuntimeSaving(false);
    }
  };

  const handleSaveFullMeta = async () => {
    setFullSaving(true);
    try {
      const trimmedCapNote = capabilityNote.trim();
      await onPatchNodeMeta(node.node_id, {
        core_payload: {
          essence,
          samples,
        },
        capability_note: trimmedCapNote ? trimmedCapNote : null,
        feature_flags: featureFlags,
        allowed_tools: allowedTools,
        approval_required_tools: approvalTools,
        idle_sleep_sec: parsedIdleSleep,
        token_budget_daily: parsedTokenBudget,
        metric_rules: metricRules,
        runtime_control: buildRuntimeControl(),
      });
    } finally {
      setFullSaving(false);
    }
  };

  const handleAddSample = () => {
    const trimmed = newSampleInput.trim();
    if (!trimmed) return;
    setSamples((prev) => [...prev, trimmed]);
    setNewSampleInput('');
  };

  const handleAddAllowedTool = () => {
    const trimmed = newAllowedTool.trim();
    if (!trimmed) return;
    setAllowedTools((prev) => (prev.includes(trimmed) ? prev : [...prev, trimmed]));
    setNewAllowedTool('');
  };

  const handleAddApprovalTool = () => {
    const trimmed = newApprovalTool.trim();
    if (!trimmed) return;
    setApprovalTools((prev) => (prev.includes(trimmed) ? prev : [...prev, trimmed]));
    setNewApprovalTool('');
  };

  const handleAddMetricRule = () => {
    const mid = ruleMetricId.trim();
    const hint = ruleHint.trim();
    const thresholdNum = Number(ruleThreshold);
    if (!mid || !hint || !Number.isFinite(thresholdNum)) return;
    setMetricRules((prev) => [
      ...prev,
      {
        metric_id: mid,
        op: ruleOp,
        threshold: thresholdNum,
        ephemeral_hint: hint,
      },
    ]);
    setRuleHint('');
  };

  const activeEffortEntry = lookupEntry(REASONING_EFFORT_DICT, reasoningEffort);
  const activeEffortOpt =
    EFFORT_OPTIONS.find((o) => o.code === reasoningEffort) ?? EFFORT_OPTIONS[0];
  const budgetPlaceholder =
    activeEffortOpt.autoBudget === null
      ? '0（沿用节点默认）'
      : activeEffortOpt.autoBudget === 0
        ? '0（思考已关闭）'
        : `0（自动：${activeEffortOpt.autoBudget}）`;

  const m01Pct = Math.round((node.metrics['m_01'] ?? 0) * 100);

  return (
    <div className="meta-editor-stack">
      {/* ① Meta 版本与契约总览头栏 */}
      <section className="glass-card meta-overview-card">
        <div className="meta-section-head">
          <div className="meta-overview-title-row">
            <span className="meta-section-title">📋 Meta 档案总览</span>
            <span className="badge tone-blue mono">v{node.meta_version}</span>
            {isDirty && <span className="badge tone-amber meta-dirty-pill">有未保存修改</span>}
          </div>
          <div className="meta-overview-actions">
            <button
              type="button"
              className={`btn btn-xs ${showMetaJson ? 'btn-primary' : ''}`}
              onClick={() => setShowMetaJson((v) => !v)}
            >
              <Code2 size={11} />
              {showMetaJson ? '收起 JSON' : '查看完整 JSON'}
            </button>
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => void handleCopyJson()}
              title="复制完整 NodeMeta JSON"
            >
              {jsonCopied ? <Check size={11} /> : <Copy size={11} />}
              {jsonCopied ? '已复制' : '复制 JSON'}
            </button>
          </div>
        </div>

        <div className="meta-contract-strip">
          <div
            className="meta-stat-box"
            title={`effective_ctx_tokens = ${node.contract.effective_ctx_tokens}`}
          >
            <span className="meta-stat-label">上下文窗口</span>
            <span className="meta-stat-val mono">
              {formatTokensCompact(node.contract.effective_ctx_tokens)}
              <span className="meta-stat-unit"> tok</span>
            </span>
          </div>
          <div
            className="meta-stat-box"
            title={capabilityNote.trim() || '尚未填写自然语言能力范围声明'}
          >
            <span className="meta-stat-label">自然语言能力声明</span>
            <span className="meta-stat-val">
              {capabilityNote.trim() ? '已声明 · world_observe 可见' : '未填写'}
            </span>
          </div>
        </div>

        {showMetaJson && <pre className="meta-json-pre mono">{metaJsonText}</pre>}
      </section>

      {/* ② 🎭 人设内核与能力范围声明（prominent near top） */}
      <section className="glass-card meta-section-card">
        <div className="meta-section-head">
          <span className="meta-section-title">🎭 人设内核与能力范围声明</span>
          <span className="badge tone-violet mono">{samples.length} 条示例</span>
        </div>

        <label className="field-label" style={{ marginBottom: 0 }}>
          <span>📝 能力范围声明 / 备注信息元 (capability_note)</span>
          <div className="meta-world-rules-subtitle" style={{ marginTop: 2, marginBottom: 6 }}>
            用自然语言写清该角色擅长什么、有什么外部工具或短板（如“擅长实时搜索 / 信息收集一般”）；同伴 Agent 会通过 <span className="mono">world_observe</span> 自行读取并结合记忆与印象自主决定如何协作，不靠引擎写死规则。
          </div>
          <textarea
            className="textarea meta-essence-textarea"
            value={capabilityNote}
            onChange={(e) => setCapabilityNote(e.target.value)}
            placeholder="例如：擅长系统架构拆解与报告整合；实时全网检索一般，需要最新资料时可优先求助空闲的联网/数据同事。"
          />
        </label>

        <label className="field-label" style={{ marginBottom: 0 }}>
          <span>人设核心摘要 (essence)</span>
          <textarea
            className="textarea meta-essence-textarea"
            value={essence}
            onChange={(e) => setEssence(e.target.value)}
            placeholder="描述该 Agent 的角色职责、边界约束与输出风格..."
          />
        </label>

        <div className="meta-subsection">
          <div className="meta-subsection-label">风格示例 (samples · Few-shot)</div>
          {samples.length === 0 ? (
            <div className="meta-empty-inline">暂无风格示例，可添加几条典型回复范例引导语气。</div>
          ) : (
            <div className="meta-sample-list">
              {samples.map((s, idx) => (
                <div key={`${idx}-${s.slice(0, 16)}`} className="meta-sample-row">
                  <span className="meta-sample-index mono">#{idx + 1}</span>
                  <span className="meta-sample-text">{s}</span>
                  <button
                    type="button"
                    className="meta-row-remove"
                    title="移除该风格示例"
                    onClick={() => setSamples((prev) => prev.filter((_, i) => i !== idx))}
                  >
                    <X size={12} />
                  </button>
                </div>
              ))}
            </div>
          )}

          <div className="meta-inline-add">
            <input
              type="text"
              className="input"
              value={newSampleInput}
              onChange={(e) => setNewSampleInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleAddSample();
                }
              }}
              placeholder="新增风格示例（回车添加）..."
            />
            <button
              type="button"
              className="btn btn-xs btn-primary"
              disabled={!newSampleInput.trim()}
              onClick={handleAddSample}
            >
              <Plus size={12} />
              添加
            </button>
          </div>
        </div>
      </section>

      {/* ①.5 🔌 接入方式与启动套件 */}
      {(() => {
        const effectiveProfile = connectionProfile ?? inferFallbackAgentProfile(node.node_id);
        const accessTag = getAccessShortTag(effectiveProfile);
        const apiPreset =
          effectiveProfile.access_kind === 'builtin_api'
            ? getApiPlatformPreset(effectiveProfile.provider_preset)
            : null;
        const cliPreset =
          effectiveProfile.access_kind === 'external_cli'
            ? getExternalCliPreset(effectiveProfile.cli_preset)
            : null;
        const syncLabel =
          SYNC_MODE_OPTIONS.find((s) => s.value === (effectiveProfile.sync_mode ?? 2))?.label ??
          '双向协同';
        const effectiveModel =
          node.runtime_control?.model_override?.trim() ||
          effectiveProfile.model?.trim() ||
          apiPreset?.defaultModel ||
          '';
        return (
          <section className="glass-card meta-connection-card">
            <div className="meta-section-head">
              <div className="meta-overview-title-row">
                <span className="meta-section-title">🔌 接入方式与启动套件</span>
                <span className={`badge tone-${accessTag.tone}`}>{accessTag.text}</span>
              </div>
              {onOpenConnectionKit && (
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  onClick={() => onOpenConnectionKit(node.node_id)}
                >
                  <Rocket size={11} />
                  查看启动命令 / MCP 配置
                </button>
              )}
            </div>

            <div className="meta-connection-grid">
              {effectiveProfile.access_kind === 'builtin_api' && (
                <>
                  <div className="meta-stat-box">
                    <span className="meta-stat-label">平台与模型</span>
                    <span className="meta-stat-val mono">
                      {apiPreset?.shortLabel ?? effectiveProfile.provider_preset ?? 'API'} ·{' '}
                      {effectiveModel}
                    </span>
                  </div>
                  <div className="meta-stat-box">
                    <span className="meta-stat-label">本机密钥变量 · 协议</span>
                    <span className="meta-stat-val mono">
                      {effectiveProfile.api_key_env?.trim() || '无需密钥'} ·{' '}
                      {apiPreset?.wireFormat ?? 'OpenAiCompat'}
                    </span>
                  </div>
                </>
              )}

              {effectiveProfile.access_kind === 'external_cli' && (
                <>
                  <div className="meta-stat-box">
                    <span className="meta-stat-label">外部 CLI 命令与格式</span>
                    <span className="meta-stat-val mono">
                      {effectiveProfile.cli_command || cliPreset?.program || 'cli'} ·{' '}
                      {effectiveProfile.cli_format || cliPreset?.outputFormat || 'generic_jsonl'}
                    </span>
                  </div>
                  <div className="meta-stat-box">
                    <span className="meta-stat-label">人设同步策略</span>
                    <span className="meta-stat-val">
                      {syncLabel}
                      {effectiveProfile.cli_args && effectiveProfile.cli_args.length > 0
                        ? ` · ${effectiveProfile.cli_args.length} 项参数`
                        : ''}
                    </span>
                  </div>
                </>
              )}

              {effectiveProfile.access_kind === 'external_mcp' && (
                <div className="meta-stat-box" style={{ gridColumn: '1 / -1' }}>
                  <span className="meta-stat-label">外部 MCP 客户端端点</span>
                  <span className="meta-stat-val mono">
                    <Plug size={11} style={{ marginRight: 5, verticalAlign: '-1px' }} />
                    /v1/mcp (Streamable HTTP · {getAccessBadgeText(effectiveProfile)})
                  </span>
                </div>
              )}
            </div>
          </section>
        );
      })()}

      {/* ② 🧠 思考强度与 CLI 透传分发（热推 op=105） */}
      <section className="glass-card runtime-control-card">
        <div className="param-row">
          <span className="meta-section-title">🧠 思考强度与 CLI 透传分发（热推 op=105）</span>
          <span className={`badge tone-${activeEffortEntry.tone} mono`}>
            {activeEffortEntry.shortLabel}
            {showRawCodes ? ` · ${reasoningEffort}` : ''}
          </span>
        </div>

        <div className="effort-grid" role="group" aria-label="思考强度档位">
          {EFFORT_OPTIONS.map((opt) => {
            const entry = lookupEntry(REASONING_EFFORT_DICT, opt.code);
            const selected = reasoningEffort === opt.code;
            return (
              <button
                key={opt.code}
                type="button"
                className={`effort-btn tone-${entry.tone} ${selected ? 'active' : ''}`}
                onClick={() => setReasoningEffort(opt.code)}
                title={`${entry.label} (${entry.shortLabel}) — ${entry.desc}`}
              >
                <span className="effort-btn-label">{opt.shortCn}</span>
                <span className="effort-btn-code mono">{entry.shortLabel}</span>
              </button>
            );
          })}
        </div>

        <div className="effort-helper-box">
          <div className="effort-helper-title">
            {activeEffortEntry.label} · {activeEffortEntry.desc}
          </div>
          <div className="effort-mapping-line mono">{activeEffortOpt.dispatchHint}</div>
        </div>

        <div className="runtime-field-grid">
          <label className="field-label runtime-field">
            <span>思考预算 Token（0 = 按档位自动）</span>
            <input
              type="number"
              min={0}
              step={512}
              className="input mono"
              value={thinkingBudget}
              onChange={(e) => setThinkingBudget(e.target.value)}
              placeholder={budgetPlaceholder}
            />
            <span className="runtime-field-hint">
              {Number(thinkingBudget) > 0
                ? `当前显式覆盖为 ${Math.floor(Number(thinkingBudget))} tokens`
                : `占位策略：${budgetPlaceholder}`}
            </span>
          </label>

          <label className="field-label runtime-field">
            <span>指定模型覆盖（可选，点击 Agent 上报的模型快捷切换）</span>
            <input
              type="text"
              className="input mono"
              value={modelOverride}
              onChange={(e) => setModelOverride(e.target.value)}
              placeholder="留空沿用节点默认，或输入该 Agent 支持的模型 ID"
            />
            {(() => {
              const reported = Array.from(
                new Set(
                  [
                    ...(node.runtime_control?.available_models ?? []),
                    ...(node.runtime_control?.active_model ? [node.runtime_control.active_model] : []),
                  ]
                    .map((s) => s.trim())
                    .filter(Boolean),
                ),
              );
              if (reported.length === 0) {
                return (
                  <span className="runtime-field-hint">
                    该节点暂未上报可用模型列表，可直接输入模型 ID（支持由 Agent 通过 runtime-info 上报 available_models）。
                  </span>
                );
              }
              return (
                <div className="runtime-hint-chips">
                  <span className="runtime-hint-prefix">Agent 上报模型（{reported.length}）：</span>
                  {reported.map((m) => (
                    <button
                      key={m}
                      type="button"
                      className={`runtime-hint-chip mono ${modelOverride.trim() === m ? 'active' : ''}`}
                      onClick={() => setModelOverride(modelOverride.trim() === m ? '' : m)}
                    >
                      {m}
                    </button>
                  ))}
                </div>
              );
            })()}
          </label>

          <label className="field-label runtime-field">
            <span>服务档位 / 速度模式（Service Tier，可选，支持任意模型热切）</span>
            <input
              type="text"
              className="input mono"
              value={serviceTier}
              onChange={(e) => setServiceTier(e.target.value)}
              placeholder="留空沿用模型默认，如 fast / flex / priority"
            />
            {(() => {
              const tierChoices = Array.from(
                new Set(
                  [
                    'fast',
                    'flex',
                    'priority',
                    ...(node.runtime_control?.available_service_tiers ?? []),
                  ]
                    .map((s) => s.trim().toLowerCase())
                    .filter(Boolean),
                ),
              );
              const normalizedCur = serviceTier.trim().toLowerCase();
              return (
                <div className="runtime-hint-chips">
                  <span className="runtime-hint-prefix">快捷档位：</span>
                  <button
                    type="button"
                    className={`runtime-hint-chip ${!normalizedCur || normalizedCur === 'default' ? 'active' : ''}`}
                    onClick={() => setServiceTier('')}
                  >
                    默认
                  </button>
                  {tierChoices.map((tier) => (
                    <button
                      key={tier}
                      type="button"
                      className={`runtime-hint-chip mono ${normalizedCur === tier ? 'active' : ''}`}
                      onClick={() => setServiceTier(normalizedCur === tier ? '' : tier)}
                      title={`切换为 service_tier=${tier}（热推 op=105）`}
                    >
                      {tier === 'fast' ? '⚡ fast' : tier}
                    </button>
                  ))}
                </div>
              );
            })()}
          </label>

          <label className="field-label runtime-field">
            <span>透传 CLI 额外参数（可选）</span>
            <input
              type="text"
              className="input mono"
              value={cliArgsText}
              onChange={(e) => setCliArgsText(e.target.value)}
              placeholder="例如：--full-auto --max-turns 8（空格分隔，自动透传给 Codex/Claude/Gemini CLI）"
            />
            <div className="runtime-hint-chips">
              <span className="runtime-hint-prefix">快捷插入：</span>
              {CLI_ARG_HINT_CHIPS.map((chip) => {
                const inserted = cliArgsText.includes(chip);
                return (
                  <button
                    key={chip}
                    type="button"
                    className={`runtime-hint-chip mono ${inserted ? 'active' : ''}`}
                    onClick={() => setCliArgsText((prev) => appendCliArgChip(prev, chip))}
                    title={`点击追加 ${chip}`}
                  >
                    {inserted ? '✓ ' : '+ '}
                    {chip}
                  </button>
                );
              })}
              {cliArgsText.trim() && (
                <button
                  type="button"
                  className="runtime-hint-chip runtime-hint-clear"
                  onClick={() => setCliArgsText('')}
                >
                  清空
                </button>
              )}
            </div>
          </label>
        </div>

        <button
          type="button"
          className="btn btn-primary btn-sm"
          style={{ width: '100%', justifyContent: 'center' }}
          disabled={runtimeSaving || isOffboarded}
          onClick={() => void handlePushRuntimeControl()}
        >
          <Zap size={13} />
          {runtimeSaving ? '正在热推至引擎...' : '⚡ 热推下发至引擎'}
        </button>
      </section>

      {/* ④ 🛠️ 工具权限清单（allowed_tools & approval_required_tools） */}
      <section className="glass-card meta-section-card">
        <div className="meta-section-head">
          <span className="meta-section-title">🛠️ 工具权限清单</span>
          <span className="badge tone-neutral mono">
            {allowedTools.length} 放行 / {approvalTools.length} 审批
          </span>
        </div>

        {/* 自动放行工具 */}
        <div className="meta-subsection">
          <div className="meta-subsection-label meta-label-emerald">
            自动放行工具 (allowed_tools)
          </div>
          <div className="meta-pill-wrap">
            {allowedTools.length === 0 ? (
              <span className="meta-empty-inline">暂无自动放行工具</span>
            ) : (
              allowedTools.map((tool) => (
                <span key={tool} className="meta-tool-pill allowed mono">
                  <span>{tool}</span>
                  <button
                    type="button"
                    className="meta-pill-x"
                    title={`移除 ${tool}`}
                    onClick={() => setAllowedTools((prev) => prev.filter((t) => t !== tool))}
                  >
                    <X size={11} />
                  </button>
                </span>
              ))
            )}
          </div>
          <div className="meta-inline-add">
            <input
              type="text"
              className="input mono"
              value={newAllowedTool}
              onChange={(e) => setNewAllowedTool(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleAddAllowedTool();
                }
              }}
              placeholder="输入工具 ID，如 fs.read / mem.search"
            />
            <button
              type="button"
              className="btn btn-xs btn-emerald"
              disabled={!newAllowedTool.trim()}
              onClick={handleAddAllowedTool}
            >
              <Plus size={12} />
              添加
            </button>
          </div>
        </div>

        {/* 需人工审批工具 */}
        <div className="meta-subsection meta-subsection-divider">
          <div className="meta-subsection-label meta-label-amber">
            需人工审批工具 (approval_required_tools)
          </div>
          <div className="meta-pill-wrap">
            {approvalTools.length === 0 ? (
              <span className="meta-empty-inline">暂无受控高危工具</span>
            ) : (
              approvalTools.map((tool) => (
                <span key={tool} className="meta-tool-pill approval mono">
                  <span>{tool}</span>
                  <button
                    type="button"
                    className="meta-pill-x"
                    title={`移除 ${tool}`}
                    onClick={() => setApprovalTools((prev) => prev.filter((t) => t !== tool))}
                  >
                    <X size={11} />
                  </button>
                </span>
              ))
            )}
          </div>
          <div className="meta-inline-add">
            <input
              type="text"
              className="input mono"
              value={newApprovalTool}
              onChange={(e) => setNewApprovalTool(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleAddApprovalTool();
                }
              }}
              placeholder="输入高危工具 ID，如 shell.exec / deploy.release"
            />
            <button
              type="button"
              className="btn btn-xs"
              disabled={!newApprovalTool.trim()}
              onClick={handleAddApprovalTool}
            >
              <Plus size={12} />
              添加
            </button>
          </div>
        </div>
      </section>

      {/* ⑤ ⏱️ 休眠与预算契约（contract） */}
      <section className="glass-card meta-section-card">
        <div className="meta-section-head">
          <span className="meta-section-title">⏱️ 休眠与预算契约（contract）</span>
        </div>

        <div className="meta-contract-fields">
          <label className="field-label runtime-field">
            <span>空闲自动休眠 (秒 · idle_sleep_sec)</span>
            <input
              type="number"
              min={0}
              step={60}
              className="input mono"
              value={idleSleepSec}
              onChange={(e) => setIdleSleepSec(e.target.value)}
              placeholder="0 表示不休眠"
            />
            <div className="meta-quick-chips">
              {IDLE_SLEEP_CHIPS.map((c) => (
                <button
                  key={c.value}
                  type="button"
                  className={`meta-quick-chip mono ${parsedIdleSleep === c.value ? 'active' : ''}`}
                  onClick={() => setIdleSleepSec(String(c.value))}
                >
                  {c.label}
                </button>
              ))}
            </div>
          </label>

          <label className="field-label runtime-field">
            <span>每日 Token 预算 (token_budget_daily)</span>
            <input
              type="number"
              min={0}
              step={10000}
              className="input mono"
              value={tokenBudgetDaily}
              onChange={(e) => setTokenBudgetDaily(e.target.value)}
              placeholder="0 表示不限制"
            />
            <div className="meta-quick-chips">
              {TOKEN_BUDGET_CHIPS.map((c) => (
                <button
                  key={c.value}
                  type="button"
                  className={`meta-quick-chip mono ${parsedTokenBudget === c.value ? 'active' : ''}`}
                  onClick={() => setTokenBudgetDaily(String(c.value))}
                >
                  {c.label}
                </button>
              ))}
            </div>
          </label>
        </div>

        <div className="meta-subsection meta-subsection-divider">
          <div className="param-row" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
            <span>高级可选数值能力码 (cap_codes · 次要元数据)</span>
            <span className="mono">
              {node.contract.cap_codes.length > 0 ? node.contract.cap_codes.join(' · ') : '未设置'}
            </span>
          </div>
        </div>
      </section>

      {/* ⑥ 🌍 世界规则开关 (World Rules) */}
      <section className="glass-card meta-section-card">
        <div className="meta-section-head">
          <span className="meta-section-title">🌍 世界规则开关 (World Rules)</span>
          <span className="badge tone-blue mono">flags={featureFlags}</span>
        </div>
        <div className="meta-world-rules-subtitle">
          仅高危外部工具需要人工审批；成长、记忆沉淀与合作印象均由引擎按世界规则自动驱动
        </div>

        <div className="meta-flags-list">
          {FEATURE_FLAGS_DICT.map((f) => {
            const on = (featureFlags & f.mask) !== 0;
            return (
              <div key={f.bit} className="switch-row">
                <div className="meta-flag-info">
                  <div className="meta-flag-title">
                    {f.label}{' '}
                    {showRawCodes && <span className="mono meta-flag-bit">b{f.bit}</span>}
                  </div>
                  <div className="meta-flag-desc">{f.desc}</div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={on}
                  className={`toggle-switch ${on ? 'on' : ''}`}
                  onClick={() =>
                    setFeatureFlags((prev) => (prev & f.mask ? prev & ~f.mask : prev | f.mask))
                  }
                >
                  <span className="toggle-knob" />
                </button>
              </div>
            );
          })}
        </div>
      </section>

      {/* ⑦ 📊 实时指标 m_01 与触发规则（metric_rules） */}
      <section className="glass-card meta-section-card">
        <div className="meta-section-head">
          <span className="meta-section-title">📊 实时指标与触发规则（metric_rules）</span>
          <span className="badge tone-blue mono">{metricRules.length} 条规则</span>
        </div>

        <div className="meta-metric-slider-box">
          <div className="param-row">
            <span className="mono" style={{ fontSize: 11.5, fontWeight: 600 }}>
              METRIC m_01 (电量/状态指标 · 实时生效)
            </span>
            <span className="mono accent-cyan" style={{ fontSize: 12, fontWeight: 700 }}>
              {m01Pct}%
            </span>
          </div>
          <input
            type="range"
            min={0}
            max={100}
            value={m01Pct}
            onChange={(e) =>
              void onUpdateMetric(
                node.node_id,
                'm_01',
                Number((Number(e.target.value) / 100).toFixed(2)),
              )
            }
            style={{ width: '100%', accentColor: 'var(--accent-cyan)' }}
          />
        </div>

        <div className="meta-subsection meta-subsection-divider">
          <div className="meta-subsection-label">条件触发注入规则 (metric_rules)</div>
          {metricRules.length === 0 ? (
            <div className="meta-empty-inline">
              暂无规则；可配置指标阈值自动注入短效提示（需开启 b0 开关）。
            </div>
          ) : (
            <div className="meta-rules-list">
              {metricRules.map((rule, idx) => {
                const opEntry = lookupEntry(METRIC_OP_DICT, rule.op, '符号');
                return (
                  <div key={`${rule.metric_id}-${idx}`} className="meta-rule-row">
                    <div className="meta-rule-expr">
                      <span className="meta-rule-metric mono">{rule.metric_id}</span>
                      <span
                        className={`meta-rule-op mono tone-${opEntry.tone}`}
                        title={`${opEntry.label} (op=${rule.op})`}
                      >
                        {opEntry.shortLabel ?? opEntry.label}
                      </span>
                      <span className="meta-rule-threshold mono">{rule.threshold}</span>
                      <span className="meta-rule-arrow">→</span>
                      <span className="meta-rule-hint">{rule.ephemeral_hint}</span>
                    </div>
                    <button
                      type="button"
                      className="meta-row-remove"
                      title="删除此规则"
                      onClick={() => setMetricRules((prev) => prev.filter((_, i) => i !== idx))}
                    >
                      <Trash2 size={12} />
                    </button>
                  </div>
                );
              })}
            </div>
          )}

          <div className="meta-rule-form">
            <input
              type="text"
              className="input mono meta-rule-in-metric"
              value={ruleMetricId}
              onChange={(e) => setRuleMetricId(e.target.value)}
              placeholder="m_01"
              title="指标名，如 m_01"
            />
            <select
              className="select select-compact mono meta-rule-in-op"
              value={ruleOp}
              onChange={(e) => setRuleOp(Number(e.target.value))}
              title="比较符号"
            >
              {METRIC_OP_CODES.map((code) => {
                const entry = lookupEntry(METRIC_OP_DICT, code);
                return (
                  <option key={code} value={code}>
                    {entry.shortLabel} ({entry.label})
                  </option>
                );
              })}
            </select>
            <input
              type="number"
              step={0.05}
              className="input mono meta-rule-in-val"
              value={ruleThreshold}
              onChange={(e) => setRuleThreshold(e.target.value)}
              placeholder="0.3"
              title="阈值"
            />
            <input
              type="text"
              className="input meta-rule-in-hint"
              value={ruleHint}
              onChange={(e) => setRuleHint(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleAddMetricRule();
                }
              }}
              placeholder="注入提示词（如 concise_mode）"
            />
            <button
              type="button"
              className="btn btn-xs btn-primary meta-rule-add-btn"
              disabled={!ruleMetricId.trim() || !ruleHint.trim() || !Number.isFinite(Number(ruleThreshold))}
              onClick={handleAddMetricRule}
            >
              <Plus size={12} />
              添加规则
            </button>
          </div>
        </div>
      </section>

      {/* ⑧ 醒目全量保存按钮 */}
      <div className={`meta-save-bar ${isDirty ? 'is-dirty' : ''}`}>
        {isDirty && (
          <div className="meta-save-status-row">
            <span className="meta-save-dirty-hint">● 存在尚未同步至引擎的 Meta 修改</span>
            <button
              type="button"
              className="btn btn-xs"
              disabled={fullSaving}
              onClick={() => resetDraftFromNode(node)}
              title="放弃未保存改动并恢复为当前生效版本"
            >
              <RotateCcw size={11} />
              还原
            </button>
          </div>
        )}
        <button
          type="button"
          className="btn btn-primary meta-save-primary-btn"
          disabled={fullSaving || isOffboarded}
          onClick={() => void handleSaveFullMeta()}
        >
          <Save size={14} />
          {fullSaving ? '正在保存全量 Meta 并热推...' : '💾 保存全量 Meta 并热推 op=105'}
        </button>
      </div>

      {/* ⑨ 🌐 所在空间切换（op=402）& 同僚关系印象（RelationImpression） */}
      {onToggleSpaceMembership && spaces.length > 0 && (
        <section className="glass-card meta-section-card">
          <div className="meta-section-head">
            <span className="meta-section-title">🌐 所在空间切换（op=402）</span>
          </div>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {spaces.map((sp) => {
              const inSpace = sp.member_ids.includes(node.node_id);
              return (
                <button
                  key={sp.space_id}
                  type="button"
                  className={`btn btn-xs mono ${inSpace ? 'btn-primary' : ''}`}
                  onClick={() => void onToggleSpaceMembership(sp.space_id, node.node_id, !inSpace)}
                >
                  {inSpace ? '✓ ' : '+ '}
                  {sp.space_id}
                </button>
              );
            })}
          </div>
        </section>
      )}

      {(() => {
        const peerNodes = nodes.filter((n) => n.node_id !== node.node_id);
        const effectiveReflectTarget =
          peerNodes.some((p) => p.node_id === reflectTarget)
            ? reflectTarget
            : (peerNodes[0]?.node_id ?? '');
        return (
          <section className="glass-card meta-section-card">
            <div className="meta-section-head">
              <div className="meta-overview-title-row">
                <span className="meta-section-title">🤝 同僚合作印象</span>
                <span className="badge tone-emerald">🌍 引擎自动驱动</span>
              </div>
              <span className="badge tone-neutral mono">{relations.length}</span>
            </div>

            {relations.length === 0 ? (
              <div className="meta-empty-inline">
                暂无记录；与其他角色完成协作或接力后，引擎将按世界规则自动通知双方总结合作印象。
              </div>
            ) : (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
                {relations.map((rel) => {
                  const pct = Math.round(((Math.max(-1, Math.min(1, rel.affinity)) + 1) / 2) * 100);
                  const positive = rel.affinity >= 0;
                  const timeText = rel.updated_at
                    ? new Date(rel.updated_at * 1000).toLocaleTimeString([], {
                        hour: '2-digit',
                        minute: '2-digit',
                      })
                    : '';
                  return (
                    <div key={rel.target_node_id} className="meta-relation-item">
                      <div className="param-row">
                        <span className="mono" style={{ fontWeight: 700 }}>
                          → {rel.target_node_id}
                        </span>
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                          {timeText && (
                            <span
                              className="mono"
                              style={{ fontSize: 10.5, color: 'var(--text-muted)' }}
                              title={new Date(rel.updated_at * 1000).toLocaleString()}
                            >
                              {timeText}
                            </span>
                          )}
                          <span
                            className={`badge mono ${positive ? 'tone-emerald' : 'tone-rose'}`}
                          >
                            {positive ? '+' : ''}
                            {rel.affinity.toFixed(2)}
                          </span>
                        </div>
                      </div>
                      <div className="meta-affinity-track" aria-hidden="true">
                        <div
                          className={`meta-affinity-fill ${positive ? 'positive' : 'negative'}`}
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                      <div className="meta-relation-note">
                        {(() => {
                          const raw = (rel.note || '').trim();
                          const m = raw.match(/^sp:(\S+)\s+n:(\d+)\s+ok:(\S+)/);
                          if (m) {
                            return `已在 ${m[1]} 协同 ${m[2]} 次 · 待角色在自省或合作中沉淀主观印象（可点击下方触发复盘）`;
                          }
                          return raw || '暂无主观印象';
                        })()}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}

            {onReflectRelation && peerNodes.length > 0 && (
              <div className="meta-reflect-box">
                <div className="meta-reflect-label">
                  <Sparkles size={12} className="accent-cyan" />
                  <span>⚡ 触发合作复盘（由引擎按世界规则通知角色自我总结）</span>
                </div>
                <div style={{ display: 'flex', gap: 6 }}>
                  <select
                    className="select select-compact mono"
                    style={{ flex: 1 }}
                    value={effectiveReflectTarget}
                    onChange={(e) => setReflectTarget(e.target.value)}
                  >
                    {peerNodes.map((n) => (
                      <option key={n.node_id} value={n.node_id}>
                        {n.node_id}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    disabled={!effectiveReflectTarget || reflecting || isOffboarded}
                    onClick={() => {
                      if (!effectiveReflectTarget) return;
                      setReflecting(true);
                      void onReflectRelation(node.node_id, effectiveReflectTarget).finally(() =>
                        setReflecting(false),
                      );
                    }}
                  >
                    <Zap size={11} />
                    {reflecting ? '通知复盘中...' : '引擎通知复盘'}
                  </button>
                </div>
              </div>
            )}

            {onUpsertRelation && (
              <div className="meta-manual-relation-wrap">
                <button
                  type="button"
                  className="meta-manual-toggle"
                  onClick={() => setShowManualRelation((v) => !v)}
                >
                  <span>高级：管理员手动校准</span>
                  {showManualRelation ? <ChevronUp size={13} /> : <ChevronDown size={13} />}
                </button>
                {showManualRelation && (
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6, marginTop: 6 }}>
                    <div style={{ display: 'flex', gap: 6 }}>
                      <select
                        className="select select-compact mono"
                        style={{ flex: 1 }}
                        value={relTarget}
                        onChange={(e) => setRelTarget(e.target.value)}
                      >
                        <option value="">选择同伴...</option>
                        {peerNodes.map((n) => (
                          <option key={n.node_id} value={n.node_id}>
                            {n.node_id}
                          </option>
                        ))}
                      </select>
                      <input
                        type="number"
                        step={0.1}
                        min={-1}
                        max={1}
                        className="input mono"
                        style={{ width: 72 }}
                        value={relAffinity}
                        onChange={(e) => setRelAffinity(Number(e.target.value))}
                      />
                    </div>
                    <div style={{ display: 'flex', gap: 6 }}>
                      <input
                        className="input"
                        style={{ flex: 1 }}
                        placeholder="手动校准合作印象摘要..."
                        value={relNote}
                        onChange={(e) => setRelNote(e.target.value)}
                      />
                      <button
                        type="button"
                        className="btn btn-xs"
                        disabled={!relTarget || !relNote.trim()}
                        onClick={() => {
                          if (!relTarget || !relNote.trim()) return;
                          void onUpsertRelation(node.node_id, relTarget, {
                            affinity: Math.max(-1, Math.min(1, Number(relAffinity) || 0)),
                            note: relNote.trim(),
                          }).then(() => setRelNote(''));
                        }}
                      >
                        覆盖写入
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}
          </section>
        );
      })()}
    </div>
  );
}
