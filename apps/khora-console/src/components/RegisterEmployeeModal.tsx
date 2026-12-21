import { useEffect, useMemo, useState } from 'react';
import {
  Check,
  ChevronDown,
  ChevronUp,
  Copy,
  KeyRound,
  Lock,
  Plug,
  Rocket,
  Shield,
  Sparkles,
  Terminal,
  UserPlus,
  X,
} from 'lucide-react';
import type {
  ConsoleMode,
  NodeMeta,
  ReasoningEffort,
  SecurityTier,
  Space,
  SyncMode,
} from '../types';
import {
  API_PLATFORM_PRESETS,
  CLI_FORMAT_OPTIONS,
  EXTERNAL_CLI_PRESETS,
  SYNC_MODE_OPTIONS,
  type AgentAccessKind,
  type AgentConnectionProfile,
  type ExternalCliFormat,
  buildBashLaunchCommand,
  buildMcpConfigJson,
  buildPowerShellLaunchCommand,
  buildWorkspaceEntryJson,
  getAccessBadgeText,
  getApiPlatformPreset,
  getExternalCliPreset,
  inferFallbackAgentProfile,
} from '../agentProfiles';
import {
  type AvatarPreset,
  type AvatarSpriteView,
  getAvatarPresetById,
} from '../avatarPresets';
import type { SpriteActionPack } from '../spritePacks';
import type { GlbModelMeta } from '../three/glbModelStore';
import {
  AvatarPicker,
  AvatarPortrait,
  type AvatarPickerValue,
  getChibiPoseForNodeState,
} from './AvatarPicker';

export interface RegisterEmployeeInput {
  nodeId: string;
  displayName: string;
  essence: string;
  capabilityNote: string;
  spaceId: string;
  avatarPresetId: string; // 'none' | 'custom' | 'sprite_pack' | 'model_3d' | preset id
  customAvatarUrl: string;
  spritePackId?: string | null;
  model3dId?: string | null;
  accent?: string;
  connectionProfile: AgentConnectionProfile;
  reasoningEffort: ReasoningEffort;
  thinkingBudgetTokens: number;
  securityTier: SecurityTier;
  cliExtraArgs: string[];
}

export interface RegisterEmployeeSubmitResult {
  mintedToken?: string;
  wsNodePath?: string;
  mcpPath?: string;
}

interface RegisterEmployeeModalProps {
  open: boolean;
  mode: ConsoleMode;
  hubUrl: string;
  authToken: string;
  nodes: NodeMeta[];
  spaces: Space[];
  spawnWorldPos?: { x: number; y: number } | null;
  inspectProfile?: AgentConnectionProfile | null;
  inspectNode?: NodeMeta | null;
  inspectDisplayName?: string | null;
  spritePacks?: SpriteActionPack[];
  spriteClipUrls?: Record<string, string>;
  onOpenSpritePackManager?: (onSelectPack?: (packId: string) => void) => void;
  glbModels?: GlbModelMeta[];
  glbModelUrls?: Record<string, string>;
  onImportGlbFile?: (file: File) => Promise<GlbModelMeta | null>;
  onRotateGlbYaw?: (modelId: string) => void;
  onDeleteGlbModel?: (modelId: string) => void;
  onClose: () => void;
  onSubmit: (
    input: RegisterEmployeeInput,
  ) => Promise<RegisterEmployeeSubmitResult | void> | RegisterEmployeeSubmitResult | void;
}

type KitTab = 'powershell' | 'bash' | 'workspace' | 'mcp' | 'sdk';

const ONBOARD_EFFORT_OPTIONS: { code: ReasoningEffort; label: string }[] = [
  { code: 0, label: '自动' },
  { code: 2, label: '低' },
  { code: 3, label: '中' },
  { code: 4, label: '高' },
  { code: 5, label: '极限' },
];

const SECURITY_TIER_OPTIONS: { tier: SecurityTier; label: string; hint: string }[] = [
  { tier: 0, label: '要求审批', hint: '高危工具/命令需人工确认（推荐）' },
  { tier: 1, label: '白名单', hint: '放行安全工具，其余走审批' },
  { tier: 2, label: '完全访问', hint: '信任模式下自动执行全部工具' },
];

function suggestNextNodeId(prefix: string, existingIds: Set<string>): string {
  const clean = prefix.toLowerCase().replace(/[^a-z0-9_]/g, '') || 'agent';
  const base = `n_${clean}`;
  if (!existingIds.has(base)) return base;
  for (let i = 1; i <= 99; i += 1) {
    const candidate = `${base}_${String(i).padStart(2, '0')}`;
    if (!existingIds.has(candidate)) return candidate;
  }
  return `${base}_${Date.now().toString(36).slice(-4)}`;
}

function parseCliArgs(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  return trimmed.split(/\s+/).filter(Boolean);
}

function suggestCapabilityNoteForPreset(accessKind: AgentAccessKind, presetId: string): string {
  if (accessKind === 'builtin_api') {
    switch (presetId) {
      case 'deepseek':
        return '擅长系统架构拆解、复杂逻辑推理与报告整合；无原生联网搜索，需最新资料时可优先求助空闲的检索同事。';
      case 'openai':
        return '擅长工程实现、数据分析与结构化代码产出；适合复杂方案落地与自动化脚本编写。';
      case 'anthropic':
        return '擅长严格安全审计、规范制定、边界条件验收与复杂项目分工统筹。';
      case 'gemini':
        return '自带搜索引擎与长上下文，擅长实时检索、多模态资料收集与行业数据汇总。';
      case 'qwen':
        return '擅长中文深度调研、多文档归纳与全栈工程辅助；响应快速，适合综合协作。';
      case 'zhipu':
        return '擅长中文业务需求梳理、API 对接与工具链脚本编写。';
      case 'moonshot':
        return '擅长超长文档通读、资料比对与关键信息抽取汇总。';
      case 'minimax':
        return '擅长长文本推理、创意文案整理与多轮上下文归纳。';
      case 'xai':
        return '擅长实时热点洞察、跨学科技术分析与直率的问题定位。';
      case 'openrouter':
        return '支持按需切换多厂商模型路由，适合灵活补位与跨模型交叉验证。';
      case 'siliconflow':
        return '高吞吐开源推理算力，适合批量文档处理与快速初稿生成。';
      case 'ollama':
        return '完全离线运行在本机，擅长隐私敏感代码/文档本地处理与零成本预检。';
      default:
        return '对接自建模型端点，可按团队需要灵活补位与协作。';
    }
  }
  if (accessKind === 'external_cli') {
    switch (presetId) {
      case 'antigravity':
        return '运行在 Google Antigravity CLI (agy) 上，原生挂载 Khora MCP 工具集，擅长联网检索、交叉验证与自主技能沉淀。';
      case 'codex':
        return '擅长本地仓库代码实现、自动化脚本清洗数据、构建测试与回归验证。';
      case 'claude':
        return '擅长本地大型代码库深度重构、安全审计、规范把关与复杂任务统筹验收。';
      case 'gemini':
        return '自带搜索引擎与长上下文 CLI 能力，擅长实时检索、资料汇总与多模态验证。';
      case 'aider':
        return '专注本地 Git 仓库结对编程、精准 Diff 修改与小步快跑提交。';
      default:
        return '外部命令行自主执行节点，可调用本机脚本与自定义工程工具链。';
    }
  }
  return '外部 MCP 客户端协作者，可通过 /v1/mcp 共享海马体记忆、观测工作室状态并参与平级协作。';
}

function findMatchingSpritePack(
  spritePacks: SpriteActionPack[],
  exactId: string,
  keywords: string[],
): SpriteActionPack | null {
  if (!spritePacks || spritePacks.length === 0) return null;
  const exact = spritePacks.find((p) => p.id === exactId);
  if (exact) return exact;
  const lowerKeywords = keywords.map((k) => k.toLowerCase());
  return (
    spritePacks.find((p) => {
      const hay = `${p.id} ${p.name}`.toLowerCase();
      return lowerKeywords.some((kw) => hay.includes(kw));
    }) ?? null
  );
}

function buildSpritePackAvatarValue(packId: string): AvatarPickerValue {
  return {
    avatar_preset_id: 'sprite_pack',
    custom_avatar_url: '',
    sprite_pack_id: packId,
    model_3d_id: null,
  };
}

function buildPresetAvatarValue(presetId: string): AvatarPickerValue {
  return {
    avatar_preset_id: presetId,
    custom_avatar_url: '',
    sprite_pack_id: null,
    model_3d_id: null,
  };
}

function resolveSmartAvatarForPreset(
  accessKind: AgentAccessKind,
  presetId: string,
  spritePacks: SpriteActionPack[],
  current?: AvatarPickerValue,
): AvatarPickerValue {
  const tryPackOrPreset = (
    exactPackId: string,
    keywords: string[],
    fallbackPresetId: string,
  ): AvatarPickerValue => {
    const pack = findMatchingSpritePack(spritePacks, exactPackId, keywords);
    return pack ? buildSpritePackAvatarValue(pack.id) : buildPresetAvatarValue(fallbackPresetId);
  };

  if (accessKind === 'builtin_api') {
    switch (presetId) {
      case 'qwen':
        return tryPackOrPreset('sp_aigengtu_qwen', ['qwen', '千问'], 'qwen');
      case 'deepseek':
        return tryPackOrPreset('sp_aigengtu_deepseek', ['deepseek', '鲸鱼'], 'deepseek');
      case 'openai':
        return tryPackOrPreset('sp_aigengtu_gpt', ['gpt', 'openai', 'codex'], 'gpt');
      case 'anthropic':
        return tryPackOrPreset('sp_aigengtu_claude', ['claude', 'anthropic'], 'claude');
      case 'gemini':
        return tryPackOrPreset('sp_aigengtu_gemini', ['gemini'], 'gemini');
      case 'zhipu':
        return buildPresetAvatarValue('glm');
      case 'moonshot':
        return buildPresetAvatarValue('kimi');
      case 'minimax':
        return buildPresetAvatarValue('minimax');
      case 'xai':
        return buildPresetAvatarValue('grok');
      case 'ollama':
        return buildPresetAvatarValue('llama');
      default: {
        if (current && current.avatar_preset_id !== 'none') {
          return current;
        }
        return buildPresetAvatarValue('seed');
      }
    }
  }

  if (accessKind === 'external_cli') {
    switch (presetId) {
      case 'antigravity':
        return tryPackOrPreset('sp_aigengtu_gemini', ['gemini', 'antigravity'], 'gemini');
      case 'codex':
        return tryPackOrPreset('sp_aigengtu_gpt', ['gpt', 'codex', 'openai'], 'gpt');
      case 'claude':
        return tryPackOrPreset('sp_aigengtu_claude', ['claude', 'anthropic'], 'claude');
      case 'gemini':
        return tryPackOrPreset('sp_aigengtu_gemini', ['gemini'], 'gemini');
      default: {
        if (current && current.avatar_preset_id !== 'none') {
          return current;
        }
        return buildPresetAvatarValue('seed');
      }
    }
  }

  if (current && current.avatar_preset_id !== 'none') {
    return current;
  }
  return buildPresetAvatarValue('seed');
}

async function copyTextSafe(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const ta = document.createElement('textarea');
    ta.value = text;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    try {
      document.execCommand('copy');
      return true;
    } catch {
      return false;
    } finally {
      document.body.removeChild(ta);
    }
  }
}

export function RegisterEmployeeModal({
  open,
  mode,
  hubUrl,
  authToken,
  nodes,
  spaces,
  spawnWorldPos,
  inspectProfile = null,
  inspectNode = null,
  inspectDisplayName = null,
  spritePacks = [],
  spriteClipUrls = {},
  onOpenSpritePackManager,
  glbModels = [],
  glbModelUrls = {},
  onImportGlbFile,
  onRotateGlbYaw,
  onDeleteGlbModel,
  onClose,
  onSubmit,
}: RegisterEmployeeModalProps) {
  const existingNodeIds = useMemo(() => new Set(nodes.map((n) => n.node_id)), [nodes]);
  const isInspectMode = Boolean(inspectNode || inspectProfile);

  // Modal step: 'form' (Step 1) or 'kit' (Step 2)
  const [step, setStep] = useState<'form' | 'kit'>('form');

  // 3-Mode Access Kind
  const [accessKind, setAccessKind] = useState<AgentAccessKind>('builtin_api');

  // Built-in API fields
  const [providerPreset, setProviderPreset] = useState<string>('deepseek');
  const [modelName, setModelName] = useState<string>('deepseek-reasoner');
  const [apiKeyEnv, setApiKeyEnv] = useState<string>('DEEPSEEK_API_KEY');
  const [baseUrl, setBaseUrl] = useState<string>('https://api.deepseek.com/v1/chat/completions');
  const [showBaseUrlOverride, setShowBaseUrlOverride] = useState<boolean>(false);

  // External CLI fields
  const [cliPreset, setCliPreset] = useState<string>('codex');
  const [cliCommand, setCliCommand] = useState<string>('codex');
  const [cliArgsText, setCliArgsText] = useState<string>('exec --json --full-auto');
  const [cliFormat, setCliFormat] = useState<ExternalCliFormat>('codex_jsonl');
  const [cliCapsText, setCliCapsText] = useState<string>('');
  const [cliExclusiveGroup, setCliExclusiveGroup] = useState<string>('');
  const [cliResumeSession, setCliResumeSession] = useState<boolean>(true);
  const [cliInteractive, setCliInteractive] = useState<boolean>(false);
  const [syncMode, setSyncMode] = useState<SyncMode>(2);

  // Shared runtime & security
  const [reasoningEffort, setReasoningEffort] = useState<ReasoningEffort>(3);
  const [securityTier, setSecurityTier] = useState<SecurityTier>(0);

  // Identity & Avatar fields
  const [nodeId, setNodeId] = useState('');
  const [nodeIdTouched, setNodeIdTouched] = useState(false);
  const [displayName, setDisplayName] = useState('');
  const [displayNameTouched, setDisplayNameTouched] = useState(false);
  const [essence, setEssence] = useState('');
  const [capabilityNote, setCapabilityNote] = useState('');
  const [capabilityNoteTouched, setCapabilityNoteTouched] = useState(false);
  const [spaceId, setSpaceId] = useState('sp_global');
  const [avatarExpanded, setAvatarExpanded] = useState(false);
  const [avatarVal, setAvatarVal] = useState<AvatarPickerValue>({
    avatar_preset_id: 'none',
    custom_avatar_url: '',
    sprite_pack_id: null,
    model_3d_id: null,
  });
  const [userPickedAvatarManually, setUserPickedAvatarManually] = useState(false);
  const [previewView, setPreviewView] = useState<AvatarSpriteView>('front');
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  // Step 2 Launch Kit state
  const [kitProfile, setKitProfile] = useState<AgentConnectionProfile | null>(null);
  const [kitDisplayName, setKitDisplayName] = useState<string>('');
  const [kitEssence, setKitEssence] = useState<string>('');
  const [kitToken, setKitToken] = useState<string>('');
  const [kitIsMinted, setKitIsMinted] = useState<boolean>(false);
  const [kitTab, setKitTab] = useState<KitTab>('powershell');
  const [copiedCode, setCopiedCode] = useState<boolean>(false);
  const [copiedToken, setCopiedToken] = useState<boolean>(false);
  const [copiedMcpPreview, setCopiedMcpPreview] = useState<boolean>(false);

  // Reset fields cleanly each time modal opens
  useEffect(() => {
    if (!open) return;
    setError(null);
    setSubmitting(false);
    setCopiedCode(false);
    setCopiedToken(false);
    setCopiedMcpPreview(false);
    setAvatarExpanded(false);

    if (inspectNode || inspectProfile) {
      const targetId = inspectProfile?.node_id ?? inspectNode?.node_id ?? 'n_agent';
      const resolvedProfile = inspectProfile
        ? { ...inspectProfile, node_id: targetId }
        : inferFallbackAgentProfile(targetId);
      setKitProfile(resolvedProfile);
      setKitDisplayName(inspectDisplayName || targetId.replace(/^n_/, ''));
      setKitEssence(inspectNode?.core_payload.essence ?? '');
      setKitIsMinted(false);
      setKitToken(
        resolvedProfile.access_kind === 'external_mcp'
          ? authToken.trim() || ''
          : mode === 'demo'
            ? `demo_tok_${targetId}`
            : '',
      );
      setKitTab(resolvedProfile.access_kind === 'external_mcp' ? 'mcp' : 'powershell');
      setStep('kit');
      return;
    }

    // Fresh Step 1 onboarding defaults
    const defaultApi = getApiPlatformPreset('deepseek');
    setStep('form');
    setAccessKind('builtin_api');
    setProviderPreset(defaultApi.id);
    setModelName(defaultApi.defaultModel);
    setApiKeyEnv(defaultApi.defaultApiKeyEnv);
    setBaseUrl(defaultApi.defaultBaseUrl);
    setShowBaseUrlOverride(false);

    const defaultCli = getExternalCliPreset('codex');
    setCliPreset(defaultCli.id);
    setCliCommand(defaultCli.program);
    setCliArgsText(defaultCli.defaultArgs.join(' '));
    setCliFormat(defaultCli.outputFormat);
    setSyncMode(2);

    setReasoningEffort(3);
    setSecurityTier(0);

    setNodeId(suggestNextNodeId(defaultApi.suggestedNodePrefix, existingNodeIds));
    setNodeIdTouched(false);
    setDisplayName(defaultApi.suggestedDisplayName);
    setDisplayNameTouched(false);
    setEssence('');
    setCapabilityNote(suggestCapabilityNoteForPreset('builtin_api', defaultApi.id));
    setCapabilityNoteTouched(false);
    setSpaceId(
      spaces.some((s) => s.space_id === 'sp_team')
        ? 'sp_team'
        : spaces.some((s) => s.space_id === 'sp_global')
          ? 'sp_global'
          : (spaces[0]?.space_id ?? 'sp_global'),
    );
    setUserPickedAvatarManually(false);
    setAvatarVal(resolveSmartAvatarForPreset('builtin_api', defaultApi.id, spritePacks));
    setPreviewView('front');
    setKitProfile(null);
    setKitToken('');
    setKitIsMinted(false);
  }, [open, inspectNode, inspectProfile, inspectDisplayName, existingNodeIds, spaces, authToken, mode]);

  // Keep auto-bound HD 35-action sprite pack / chibi avatar synced with platform/CLI selection
  // (also upgrades seamlessly if spritePacks hydrate asynchronously while the modal is open)
  useEffect(() => {
    if (!open || step !== 'form' || userPickedAvatarManually) return;
    const presetKey =
      accessKind === 'builtin_api'
        ? providerPreset
        : accessKind === 'external_cli'
          ? cliPreset
          : 'mcp';
    setAvatarVal((cur) => resolveSmartAvatarForPreset(accessKind, presetKey, spritePacks, cur));
  }, [open, step, userPickedAvatarManually, spritePacks, accessKind, providerPreset, cliPreset]);

  const activeApiPreset = useMemo(() => getApiPlatformPreset(providerPreset), [providerPreset]);

  const draftMcpProfile = useMemo<AgentConnectionProfile>(
    () => ({
      node_id: nodeId.trim() || 'n_mcp_agent',
      access_kind: 'external_mcp',
      security_tier: securityTier,
      reasoning_effort: 0,
      thinking_budget_tokens: 0,
      updated_at: Math.floor(Date.now() / 1000),
    }),
    [nodeId, securityTier],
  );

  const liveMcpPreviewJson = useMemo(
    () =>
      buildMcpConfigJson(
        draftMcpProfile,
        hubUrl,
        authToken.trim() || (mode === 'demo' ? 'khora_demo_client_token' : '<KHORA_BEARER_TOKEN>'),
      ),
    [draftMcpProfile, hubUrl, authToken, mode],
  );

  if (!open) return null;

  const activeGlbModel = avatarVal.model_3d_id
    ? (glbModels.find((m) => m.id === avatarVal.model_3d_id) ?? null)
    : null;
  const activeSpritePack =
    !activeGlbModel && avatarVal.sprite_pack_id
      ? (spritePacks.find((p) => p.id === avatarVal.sprite_pack_id) ?? null)
      : null;
  const activePreset =
    activeGlbModel || activeSpritePack ? null : getAvatarPresetById(avatarVal.avatar_preset_id);
  const isBuiltInPreview = Boolean(
    activePreset && !avatarVal.custom_avatar_url && !activeSpritePack && !activeGlbModel,
  );
  const previewAccent =
    activePreset?.accent || (activeGlbModel || activeSpritePack ? '#0EA5E9' : '#0284C7');
  const existingNode = nodes.find((n) => n.node_id === nodeId.trim());
  const isExistingNode = Boolean(existingNode);
  const previewPose = existingNode
    ? getChibiPoseForNodeState(existingNode.lifecycle_state, existingNode.reason_code)
    : 'idle';

  const handleSelectAccessKind = (nextKind: AgentAccessKind) => {
    setAccessKind(nextKind);
    setError(null);
    if (nextKind === 'builtin_api') {
      const p = getApiPlatformPreset(providerPreset);
      if (!nodeIdTouched) setNodeId(suggestNextNodeId(p.suggestedNodePrefix, existingNodeIds));
      if (!displayNameTouched) setDisplayName(p.suggestedDisplayName);
      if (!capabilityNoteTouched) {
        setCapabilityNote(suggestCapabilityNoteForPreset('builtin_api', p.id));
      }
    } else if (nextKind === 'external_cli') {
      const p = getExternalCliPreset(cliPreset);
      if (!nodeIdTouched) setNodeId(suggestNextNodeId(p.suggestedNodePrefix, existingNodeIds));
      if (!displayNameTouched) setDisplayName(p.suggestedDisplayName);
      if (!capabilityNoteTouched) {
        setCapabilityNote(suggestCapabilityNoteForPreset('external_cli', p.id));
      }
    } else {
      if (!nodeIdTouched) setNodeId(suggestNextNodeId('mcp', existingNodeIds));
      if (!displayNameTouched) setDisplayName('MCP 外部协作者');
      if (!capabilityNoteTouched) {
        setCapabilityNote(suggestCapabilityNoteForPreset('external_mcp', 'mcp'));
      }
    }
  };

  const handleSelectApiPreset = (presetId: string) => {
    const spec = getApiPlatformPreset(presetId);
    setProviderPreset(spec.id);
    setModelName(spec.defaultModel);
    setApiKeyEnv(spec.defaultApiKeyEnv);
    setBaseUrl(spec.defaultBaseUrl);
    setShowBaseUrlOverride(spec.id === 'custom' || spec.id === 'ollama');
    if (!nodeIdTouched) {
      setNodeId(suggestNextNodeId(spec.suggestedNodePrefix, existingNodeIds));
    }
    if (!displayNameTouched) {
      setDisplayName(spec.suggestedDisplayName);
    }
    if (!capabilityNoteTouched) {
      setCapabilityNote(suggestCapabilityNoteForPreset('builtin_api', spec.id));
    }
  };

  const handleSelectCliPreset = (presetId: string) => {
    const spec = getExternalCliPreset(presetId);
    setCliPreset(spec.id);
    setCliCommand(spec.program);
    setCliArgsText(spec.defaultArgs.join(' '));
    setCliFormat(spec.outputFormat);
    if (!nodeIdTouched) {
      setNodeId(suggestNextNodeId(spec.suggestedNodePrefix, existingNodeIds));
    }
    if (!displayNameTouched) {
      setDisplayName(spec.suggestedDisplayName);
    }
    if (!capabilityNoteTouched) {
      setCapabilityNote(suggestCapabilityNoteForPreset('external_cli', spec.id));
    }
  };

  const handleAvatarChange = (next: AvatarPickerValue, preset?: AvatarPreset | null) => {
    setUserPickedAvatarManually(true);
    setAvatarVal(next);
    setPreviewView('front');
    if (preset) {
      if (!nodeIdTouched) {
        setNodeId(suggestNextNodeId(preset.id, existingNodeIds));
      }
      if (!displayNameTouched) {
        setDisplayName(preset.name);
      }
    }
  };

  const handleFormSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmedId = nodeId.trim();
    if (!trimmedId) {
      setError('请填写员工 ID (node_id)，例如 n_qwen_01');
      return;
    }
    if (!/^[a-zA-Z0-9._:-]+$/.test(trimmedId)) {
      setError('员工 ID 仅支持字母、数字、下划线、点或短横线');
      return;
    }
    if (accessKind === 'builtin_api') {
      if (!modelName.trim()) {
        setError('请填写模型名称，例如 deepseek-reasoner 或 qwen-plus');
        return;
      }
      if (providerPreset === 'custom' && !baseUrl.trim()) {
        setError('自定义端点必须填写 Base URL，例如 http://127.0.0.1:8000/v1/chat/completions');
        return;
      }
    }
    if (accessKind === 'external_cli' && !cliCommand.trim()) {
      setError('请填写外部 CLI 启动命令，例如 codex / claude / gemini');
      return;
    }

    setError(null);
    setSubmitting(true);

    const parsedArgs = accessKind === 'external_cli' ? parseCliArgs(cliArgsText) : [];
    const parsedCaps =
      accessKind === 'external_cli'
        ? Array.from(
            new Set(
              cliCapsText
                .split(/[,;\s]+/)
                .map((s) => s.trim().toLowerCase())
                .filter(Boolean),
            ),
          )
        : [];
    const nowSec = Math.floor(Date.now() / 1000);
    const connectionProfile: AgentConnectionProfile =
      accessKind === 'builtin_api'
        ? {
            node_id: trimmedId,
            access_kind: 'builtin_api',
            provider_preset: providerPreset,
            model: modelName.trim(),
            base_url: baseUrl.trim() || activeApiPreset.defaultBaseUrl,
            api_key_env: apiKeyEnv.trim(),
            security_tier: securityTier,
            reasoning_effort: reasoningEffort,
            thinking_budget_tokens: 0,
            updated_at: nowSec,
          }
        : accessKind === 'external_cli'
          ? {
              node_id: trimmedId,
              access_kind: 'external_cli',
              cli_preset: cliPreset,
              cli_command: cliCommand.trim(),
              cli_args: parsedArgs,
              cli_format: cliFormat,
              ...(parsedCaps.length > 0 ? { cli_capabilities: parsedCaps } : {}),
              ...(cliExclusiveGroup.trim() ? { cli_exclusive_group: cliExclusiveGroup.trim() } : {}),
              cli_resume_session: cliResumeSession,
              ...(cliInteractive ? { cli_interactive: true } : {}),
              sync_mode: syncMode,
              security_tier: securityTier,
              reasoning_effort: reasoningEffort,
              thinking_budget_tokens: 0,
              updated_at: nowSec,
            }
          : {
              node_id: trimmedId,
              access_kind: 'external_mcp',
              security_tier: securityTier,
              reasoning_effort: 0,
              thinking_budget_tokens: 0,
              updated_at: nowSec,
            };

    const defaultEssence =
      accessKind === 'builtin_api'
        ? `${activeApiPreset.shortLabel} (${modelName.trim()}) 自有推理与协作节点`
        : accessKind === 'external_cli'
          ? `${getExternalCliPreset(cliPreset).label} 外部命令行自主执行节点`
          : '外部 MCP 客户端共享记忆与协同节点';

    const resolvedDisplayName =
      displayName.trim() ||
      activeGlbModel?.name ||
      activeSpritePack?.name ||
      activePreset?.name ||
      trimmedId.replace(/^n_/, '');
    const resolvedEssence = essence.trim() || activePreset?.subtitle || defaultEssence;

    const baseCapNote = capabilityNote.trim();
    const capsTagStr = parsedCaps.length > 0 ? `[host_caps: ${parsedCaps.join(', ')}]` : '';
    const finalCapabilityNote =
      capsTagStr && !baseCapNote.toLowerCase().includes('host_caps:')
        ? baseCapNote
          ? `${baseCapNote} ${capsTagStr}`
          : capsTagStr
        : baseCapNote;

    try {
      const result = await onSubmit({
        nodeId: trimmedId,
        displayName: resolvedDisplayName,
        essence: resolvedEssence,
        capabilityNote: finalCapabilityNote,
        spaceId,
        avatarPresetId: avatarVal.avatar_preset_id,
        customAvatarUrl: avatarVal.custom_avatar_url,
        spritePackId: avatarVal.sprite_pack_id ?? null,
        model3dId: avatarVal.model_3d_id ?? null,
        accent: activePreset?.accent || (activeGlbModel || activeSpritePack ? '#0EA5E9' : undefined),
        connectionProfile,
        reasoningEffort: accessKind === 'external_mcp' ? 0 : reasoningEffort,
        thinkingBudgetTokens: 0,
        securityTier,
        cliExtraArgs: [],
      });

      const minted = result?.mintedToken?.trim() || '';
      setKitProfile(connectionProfile);
      setKitDisplayName(resolvedDisplayName);
      setKitEssence(resolvedEssence);
      setKitIsMinted(Boolean(minted));
      setKitToken(
        minted ||
          (accessKind === 'external_mcp'
            ? authToken.trim() || (mode === 'demo' ? 'khora_demo_client_token' : '')
            : mode === 'demo'
              ? `demo_tok_${trimmedId}`
              : ''),
      );
      setKitTab(accessKind === 'external_mcp' ? 'mcp' : 'powershell');
      setStep('kit');
    } catch (err) {
      setError(err instanceof Error ? err.message : '节点入职注册失败，请检查引擎连接状态');
    } finally {
      setSubmitting(false);
    }
  };

  // Compute Step 2 code snippets
  const activeKitTokenForNode =
    kitToken.trim() ||
    (kitProfile?.access_kind === 'external_mcp'
      ? authToken.trim() || '<KHORA_BEARER_TOKEN>'
      : '<YOUR_NODE_TOKEN>');
  const activeKitTokenForMcp =
    (kitProfile?.access_kind === 'external_mcp' ? kitToken.trim() : '') ||
    authToken.trim() ||
    kitToken.trim() ||
    '<KHORA_BEARER_TOKEN>';

  const buildSdkBridgeCode = (nodeId: string, base: string, tok: string) => {
    const cleanBase = (base || 'http://127.0.0.1:18790').replace(/\/+$/, '');
    return [
      `// 使用 sdk/khora-sdk (@khora/sdk) 20 行接入自定义 Node.js 20+ Agent`,
      `import { KhoraNodeClient } from './sdk/khora-sdk/index.mjs';`,
      ``,
      `const agent = new KhoraNodeClient({`,
      `  httpUrl: '${cleanBase}',`,
      `  nodeId: '${nodeId}',`,
      `  token: '${tok}',`,
      `  async onTurn(dispatch, { callTool }) {`,
      `    const world = await callTool('khora_world_observe', {});`,
      `    const prompt = dispatch?.input?.content ?? '';`,
      `    // 在此调用你的模型 / 脚本，并用 callTool('khora_artifact_put', ...) 交付共享产物`,
      `    return {`,
      `      output: \`[${nodeId}] 已处理回合 (\${prompt.slice(0, 80)})\`,`,
      `      usage: { in_tokens: 0, cached_in_tokens: 0, out_tokens: 0 },`,
      `    };`,
      `  },`,
      `});`,
      ``,
      `agent.connect();`,
    ].join('\n');
  };

  const kitCodeText = kitProfile
    ? kitTab === 'powershell'
      ? buildPowerShellLaunchCommand(kitProfile, hubUrl, activeKitTokenForNode)
      : kitTab === 'bash'
        ? buildBashLaunchCommand(kitProfile, hubUrl, activeKitTokenForNode)
        : kitTab === 'workspace'
          ? buildWorkspaceEntryJson(kitProfile, activeKitTokenForNode, kitEssence)
          : kitTab === 'sdk'
            ? buildSdkBridgeCode(kitProfile.node_id, hubUrl, activeKitTokenForNode)
            : buildMcpConfigJson(kitProfile, hubUrl, activeKitTokenForMcp)
    : '';

  const handleCopyKitCode = async () => {
    if (!kitCodeText) return;
    const ok = await copyTextSafe(kitCodeText);
    if (ok) {
      setCopiedCode(true);
      window.setTimeout(() => setCopiedCode(false), 1800);
    }
  };

  const handleCopyKitToken = async () => {
    const val = kitToken.trim();
    if (!val) return;
    const ok = await copyTextSafe(val);
    if (ok) {
      setCopiedToken(true);
      window.setTimeout(() => setCopiedToken(false), 1800);
    }
  };

  const handleCopyMcpPreview = async () => {
    const ok = await copyTextSafe(liveMcpPreviewJson);
    if (ok) {
      setCopiedMcpPreview(true);
      window.setTimeout(() => setCopiedMcpPreview(false), 1800);
    }
  };

  const showCustomBaseUrlField =
    showBaseUrlOverride || providerPreset === 'custom' || providerPreset === 'ollama';

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label={step === 'kit' ? '一键接入与启动套件' : '添加 / 注册员工与接入配置'}
      onClick={onClose}
    >
      <div
        className={`modal-card register-employee-modal ${step === 'kit' ? 'register-kit-modal' : ''}`}
        onClick={(e) => e.stopPropagation()}
      >
        {/* MODAL HEADER */}
        <div className="register-modal-head">
          <div className="register-modal-title-group">
            <div className="register-modal-title-row">
              {step === 'kit' ? (
                <Rocket size={15} className="accent-cyan" />
              ) : (
                <UserPlus size={15} className="accent-cyan" />
              )}
              <span>
                {step === 'kit'
                  ? isInspectMode
                    ? `接入与启动套件 · ${kitDisplayName}`
                    : '🚀 一键接入与启动套件'
                  : '添加员工 / 接入外部 Agent'}
              </span>
              <span className={`badge mono ${mode === 'live' ? 'tone-emerald' : 'tone-blue'}`}>
                {mode === 'live' ? 'LIVE · /v1/nodes/provision' : 'DEMO SANDBOX'}
              </span>
            </div>
            <div className="card-subtitle">
              {step === 'kit'
                ? '复制下方任意命令或配置到本机运行，即可将该 Agent 接入当前 Khora 工作室'
                : '支持自有大模型 API、外部 CLI Agent (Codex / Claude Code / Gemini) 与 MCP 客户端统一入职'}
              {step === 'form' && spawnWorldPos
                ? ` · 落点 (${Math.round(spawnWorldPos.x)}, ${Math.round(spawnWorldPos.y)})`
                : ''}
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} title="关闭 (Esc)">
            <X size={15} />
          </button>
        </div>

        {/* ==================== STEP 1: 3-MODE ONBOARDING FORM ==================== */}
        {step === 'form' ? (
          <form className="register-modal-form" onSubmit={(e) => void handleFormSubmit(e)}>
            {/* 3-Mode Segmented Switcher */}
            <div className="onboard-mode-switcher" role="tablist" aria-label="Agent 接入模式">
              {(
                [
                  {
                    kind: 'builtin_api' as const,
                    title: '🤖 自有 Agent (API)',
                    sub: '直连 13 家模型平台 / Ollama',
                  },
                  {
                    kind: 'external_cli' as const,
                    title: '🔌 外部 CLI 接入',
                    sub: 'Codex / Claude / Gemini / Aider',
                  },
                  {
                    kind: 'external_mcp' as const,
                    title: '🌐 外部 MCP 接入',
                    sub: 'Cursor / Claude Desktop / Windsurf',
                  },
                ] as const
              ).map((item) => (
                <button
                  key={item.kind}
                  type="button"
                  role="tab"
                  aria-selected={accessKind === item.kind}
                  className={`onboard-mode-btn ${accessKind === item.kind ? 'active' : ''}`}
                  onClick={() => handleSelectAccessKind(item.kind)}
                >
                  <span className="onboard-mode-title">{item.title}</span>
                  <span className="onboard-mode-sub">{item.sub}</span>
                </button>
              ))}
            </div>

            {/* MODE-SPECIFIC CONFIGURATION CARD */}
            {accessKind === 'builtin_api' && (
              <div className="onboard-config-panel">
                <div className="onboard-panel-head">
                  <span className="onboard-panel-title">选择大模型平台（13 个内置传输预设）</span>
                  <span className="badge tone-neutral mono" style={{ fontSize: 10 }}>
                    {activeApiPreset.wireFormat}
                  </span>
                </div>

                <div className="preset-pill-grid" role="group" aria-label="大模型平台预设">
                  {API_PLATFORM_PRESETS.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      className={`preset-pill ${providerPreset === p.id ? 'active' : ''}`}
                      onClick={() => handleSelectApiPreset(p.id)}
                      title={`${p.label} — ${p.desc}`}
                    >
                      {p.shortLabel}
                    </button>
                  ))}
                </div>

                <div className="onboard-two-col">
                  <label className="field-label">
                    <span>模型名称 (model) *</span>
                    <input
                      className="input mono"
                      value={modelName}
                      onChange={(e) => setModelName(e.target.value)}
                      placeholder={activeApiPreset.defaultModel}
                    />
                  </label>

                  <label className="field-label">
                    <span>本机 API Key 环境变量名（非密钥原文）</span>
                    <input
                      className="input mono"
                      value={apiKeyEnv}
                      onChange={(e) => setApiKeyEnv(e.target.value)}
                      placeholder={
                        activeApiPreset.requiresApiKey
                          ? activeApiPreset.defaultApiKeyEnv
                          : '可选（本机 Ollama 无需密钥）'
                      }
                    />
                  </label>
                </div>

                <div className="local-key-hint">
                  <Lock size={13} />
                  <span>
                    <strong>隐私安全保障：</strong>
                    密钥仅留本机环境变量，绝不保存在浏览器、也不上传至中枢 <span className="mono">khorad</span>。
                  </span>
                  {providerPreset !== 'custom' && providerPreset !== 'ollama' && (
                    <button
                      type="button"
                      className="link-inline-btn"
                      onClick={() => setShowBaseUrlOverride((v) => !v)}
                    >
                      {showCustomBaseUrlField ? '收起自定义地址' : '自定义 Base URL'}
                    </button>
                  )}
                </div>

                {showCustomBaseUrlField && (
                  <label className="field-label">
                    <span>
                      自定义 API Base URL{' '}
                      {providerPreset === 'custom' ? '*' : '（可选，留空沿用官方端点）'}
                    </span>
                    <input
                      className="input mono"
                      value={baseUrl}
                      onChange={(e) => setBaseUrl(e.target.value)}
                      placeholder="例如 http://127.0.0.1:11434/v1/chat/completions"
                    />
                  </label>
                )}

                <div className="onboard-runtime-row">
                  <div className="onboard-inline-group">
                    <span className="onboard-mini-label">初始思考强度</span>
                    <div className="onboard-chip-row">
                      {ONBOARD_EFFORT_OPTIONS.map((opt) => (
                        <button
                          key={opt.code}
                          type="button"
                          className={`onboard-chip ${reasoningEffort === opt.code ? 'active' : ''}`}
                          onClick={() => setReasoningEffort(opt.code)}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="onboard-inline-group">
                    <span className="onboard-mini-label">
                      <Shield size={11} /> 安全等级
                    </span>
                    <div className="onboard-chip-row">
                      {SECURITY_TIER_OPTIONS.map((opt) => (
                        <button
                          key={opt.tier}
                          type="button"
                          className={`onboard-chip ${securityTier === opt.tier ? 'active' : ''}`}
                          onClick={() => setSecurityTier(opt.tier)}
                          title={opt.hint}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>
              </div>
            )}

            {accessKind === 'external_cli' && (
              <div className="onboard-config-panel">
                <div className="onboard-panel-head">
                  <span className="onboard-panel-title">选择外部命令行 Agent（khora-host 单机统一托管）</span>
                  <span className="badge tone-violet mono" style={{ fontSize: 10 }}>
                    node_kind=1
                  </span>
                </div>

                <div className="cli-preset-grid" role="group" aria-label="外部 CLI 预设">
                  {EXTERNAL_CLI_PRESETS.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      className={`cli-preset-card ${cliPreset === p.id ? 'active' : ''}`}
                      onClick={() => handleSelectCliPreset(p.id)}
                      title={p.desc}
                    >
                      <span className="cli-preset-name">{p.label}</span>
                      <span className="cli-preset-cmd mono">{p.program}</span>
                    </button>
                  ))}
                </div>

                <div className="onboard-two-col">
                  <label className="field-label">
                    <span>启动命令 (command) *</span>
                    <input
                      className="input mono"
                      value={cliCommand}
                      onChange={(e) => setCliCommand(e.target.value)}
                      placeholder="例如 codex / claude / gemini"
                    />
                  </label>

                  <label className="field-label">
                    <span>输出流解析格式 (format)</span>
                    <select
                      className="select mono"
                      value={cliFormat}
                      onChange={(e) => setCliFormat(e.target.value as ExternalCliFormat)}
                    >
                      {CLI_FORMAT_OPTIONS.map((opt) => (
                        <option key={opt.value} value={opt.value}>
                          {opt.label}
                        </option>
                      ))}
                    </select>
                  </label>
                </div>

                <label className="field-label">
                  <span>命令行参数 (args，空格分隔)</span>
                  <input
                    className="input mono"
                    value={cliArgsText}
                    onChange={(e) => setCliArgsText(e.target.value)}
                    placeholder="例如 exec --json --full-auto"
                  />
                </label>

                <div
                  style={{
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                    padding: '10px 12px',
                    borderRadius: 10,
                    border: '1px solid var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8, flexWrap: 'wrap' }}>
                    <span className="onboard-mini-label">宿主机能力标签 & 资源互斥（可选，同伴可在 world_observe 感知）</span>
                    <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                      {['computer_use', 'browser', 'desktop_gui', 'gpu'].map((cap) => {
                        const list = cliCapsText
                          .split(/[,;\s]+/)
                          .map((s) => s.trim().toLowerCase())
                          .filter(Boolean);
                        const active = list.includes(cap);
                        return (
                          <button
                            key={cap}
                            type="button"
                            className={`onboard-chip mono ${active ? 'active' : ''}`}
                            style={{ fontSize: 10.5, padding: '2px 7px' }}
                            onClick={() => {
                              const next = active ? list.filter((c) => c !== cap) : [...list, cap];
                              setCliCapsText(next.join(', '));
                              if (!active && (cap === 'computer_use' || cap === 'desktop_gui') && !cliExclusiveGroup.trim()) {
                                setCliExclusiveGroup('desktop');
                              }
                            }}
                          >
                            {active ? '✓ ' : '+ '}
                            {cap}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                  <div className="onboard-two-col">
                    <label className="field-label">
                      <span>能力标签 (--caps，逗号分隔)</span>
                      <input
                        className="input mono"
                        value={cliCapsText}
                        onChange={(e) => setCliCapsText(e.target.value)}
                        placeholder="如 computer_use, browser, macos_gui"
                      />
                    </label>
                    <label className="field-label">
                      <span>单机互斥组 (--exclusive-group，可选)</span>
                      <input
                        className="input mono"
                        value={cliExclusiveGroup}
                        onChange={(e) => setCliExclusiveGroup(e.target.value)}
                        placeholder="如 desktop（防同机抢键鼠/焦点）"
                      />
                    </label>
                  </div>
                  <div style={{ display: 'flex', gap: 14, flexWrap: 'wrap', fontSize: 11.5, color: 'var(--text-secondary)' }}>
                    <label style={{ display: 'inline-flex', alignItems: 'center', gap: 5, cursor: 'pointer' }}>
                      <input
                        type="checkbox"
                        checked={cliResumeSession}
                        onChange={(e) => setCliResumeSession(e.target.checked)}
                      />
                      <span>多轮会话续接 (--resume，人工介入后接着干)</span>
                    </label>
                    <label style={{ display: 'inline-flex', alignItems: 'center', gap: 5, cursor: 'pointer' }}>
                      <input
                        type="checkbox"
                        checked={cliInteractive}
                        onChange={(e) => setCliInteractive(e.target.checked)}
                      />
                      <span>可见桌面窗口 (--interactive)</span>
                    </label>
                  </div>
                </div>

                <div className="onboard-inline-group">
                  <span className="onboard-mini-label">人设同步模式 (SOUL.md / Hub Meta)</span>
                  <div className="onboard-chip-row">
                    {SYNC_MODE_OPTIONS.map((opt) => (
                      <button
                        key={opt.value}
                        type="button"
                        className={`onboard-chip ${syncMode === opt.value ? 'active' : ''}`}
                        onClick={() => setSyncMode(opt.value)}
                        title={opt.desc}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="onboard-runtime-row">
                  <div className="onboard-inline-group">
                    <span className="onboard-mini-label">初始思考强度</span>
                    <div className="onboard-chip-row">
                      {ONBOARD_EFFORT_OPTIONS.map((opt) => (
                        <button
                          key={opt.code}
                          type="button"
                          className={`onboard-chip ${reasoningEffort === opt.code ? 'active' : ''}`}
                          onClick={() => setReasoningEffort(opt.code)}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="onboard-inline-group">
                    <span className="onboard-mini-label">
                      <Shield size={11} /> 安全等级
                    </span>
                    <div className="onboard-chip-row">
                      {SECURITY_TIER_OPTIONS.map((opt) => (
                        <button
                          key={opt.tier}
                          type="button"
                          className={`onboard-chip ${securityTier === opt.tier ? 'active' : ''}`}
                          onClick={() => setSecurityTier(opt.tier)}
                          title={opt.hint}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>
              </div>
            )}

            {accessKind === 'external_mcp' && (
              <div className="onboard-config-panel">
                <div className="onboard-panel-head">
                  <span className="onboard-panel-title">🌐 标准 MCP 客户端接入（/v1/mcp）</span>
                  <span className="badge tone-emerald mono" style={{ fontSize: 10 }}>
                    node_kind=2 · JSON-RPC
                  </span>
                </div>
                <div className="onboard-mcp-desc">
                  将下方配置粘贴进 <strong>Cursor / Claude Desktop / Windsurf</strong> 或任意第三方 MCP Agent，即可直连 <span className="mono">/v1/mcp</span> 共享 Khora 的海马体记忆、协作空间、高危审批与 L3 目标看板。
                </div>
                <div className="onboard-mcp-preview-wrap">
                  <div className="onboard-mcp-preview-bar">
                    <span className="mono">mcpServers.khora 实时预览</span>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => void handleCopyMcpPreview()}
                    >
                      {copiedMcpPreview ? <Check size={11} /> : <Copy size={11} />}
                      {copiedMcpPreview ? '已复制' : '复制 JSON'}
                    </button>
                  </div>
                  <pre className="launch-kit-pre launch-kit-pre-compact mono">{liveMcpPreviewJson}</pre>
                </div>
                <div className="onboard-inline-group">
                  <span className="onboard-mini-label">
                    <Shield size={11} /> 工具安全等级
                  </span>
                  <div className="onboard-chip-row">
                    {SECURITY_TIER_OPTIONS.map((opt) => (
                      <button
                        key={opt.tier}
                        type="button"
                        className={`onboard-chip ${securityTier === opt.tier ? 'active' : ''}`}
                        onClick={() => setSecurityTier(opt.tier)}
                        title={opt.hint}
                      >
                        {opt.label}
                      </button>
                    ))}
                  </div>
                </div>
              </div>
            )}

            {/* IDENTITY FIELDS + LIVE MINI PREVIEW */}
            <div className="register-top-row">
              <div className="register-preview-card">
                <AvatarPortrait
                  presetId={avatarVal.avatar_preset_id}
                  customUrl={avatarVal.custom_avatar_url}
                  spritePack={activeSpritePack}
                  spriteClipUrls={spriteClipUrls}
                  model3dId={avatarVal.model_3d_id}
                  glbModelName={activeGlbModel?.name}
                  alt={displayName || nodeId || '新员工'}
                  monogram={activePreset?.monogram || nodeId.replace(/^n_/, '').slice(0, 2) || 'AI'}
                  accent={previewAccent}
                  size={68}
                  pose={previewPose}
                  view={isBuiltInPreview ? previewView : 'front'}
                  showBase={true}
                  showHardwareWhenEmpty
                />
                {isBuiltInPreview && (
                  <div
                    className="turnaround-switcher"
                    role="tablist"
                    aria-label="三视图角度切换"
                    style={{ '--turnaround-accent': previewAccent } as React.CSSProperties}
                  >
                    {(
                      [
                        { id: 'front', label: '正面' },
                        { id: 'side', label: '侧面' },
                        { id: 'back', label: '背面' },
                      ] as const
                    ).map((item) => (
                      <button
                        key={item.id}
                        type="button"
                        role="tab"
                        aria-selected={previewView === item.id}
                        className={`turnaround-btn ${previewView === item.id ? 'active' : ''}`}
                        onClick={() => setPreviewView(item.id)}
                      >
                        {item.label}
                      </button>
                    ))}
                  </div>
                )}
                <div className="register-preview-meta">
                  <div className="register-preview-name">
                    {displayName.trim() ||
                      activeGlbModel?.name ||
                      activeSpritePack?.name ||
                      activePreset?.name ||
                      '新员工工位'}
                  </div>
                  <div className="register-preview-id mono">{nodeId.trim() || 'n_new_01'}</div>
                </div>
              </div>

              <div className="register-fields-grid">
                <label className="field-label">
                  <span>
                    员工 ID (<span className="mono">node_id</span>) *
                  </span>
                  <input
                    className="input mono"
                    value={nodeId}
                    onChange={(e) => {
                      setNodeId(e.target.value);
                      setNodeIdTouched(true);
                    }}
                    placeholder="例如 n_qwen_01"
                  />
                </label>

                <label className="field-label">
                  <span>显示名称</span>
                  <input
                    className="input"
                    value={displayName}
                    onChange={(e) => {
                      setDisplayName(e.target.value);
                      setDisplayNameTouched(true);
                    }}
                    placeholder="例如 千问研究官（留空则自动生成）"
                  />
                </label>

                <label className="field-label">
                  <span>
                    绑定空间方盒 (<span className="mono">space_id</span>)
                  </span>
                  <select
                    className="select mono"
                    value={spaceId}
                    onChange={(e) => setSpaceId(e.target.value)}
                  >
                    {spaces.map((sp) => (
                      <option key={sp.space_id} value={sp.space_id}>
                        {sp.space_id} (
                        {sp.space_type === 2
                          ? '全局公共'
                          : sp.space_type === 1
                            ? '协作方盒'
                            : '专属空间'}
                        )
                      </option>
                    ))}
                  </select>
                </label>

                <label className="field-label">
                  <span>一句话底色 (essence，可选)</span>
                  <input
                    className="input"
                    value={essence}
                    onChange={(e) => setEssence(e.target.value)}
                    placeholder="例如 负责多模态调研与架构复核"
                  />
                </label>

                <label className="field-label" style={{ gridColumn: '1 / -1' }}>
                  <span>
                    能力范围声明（自然语言备注，供同伴自主协作参考 · <span className="mono">capability_note</span>）
                  </span>
                  <input
                    className="input"
                    value={capabilityNote}
                    onChange={(e) => {
                      setCapabilityNote(e.target.value);
                      setCapabilityNoteTouched(true);
                    }}
                    placeholder="例如：自带搜索引擎与长上下文，擅长实时检索与资料汇总（同伴会通过 world_observe 自行读取）"
                  />
                </label>
              </div>
            </div>

            {isExistingNode && (
              <div className="register-info-banner">
                <Sparkles size={12} />
                <span>
                  <strong className="mono">{nodeId.trim()}</strong> 已存在于当前节点列表：提交后将更新其接入档案、形象绑定并生成启动套件。
                </span>
              </div>
            )}

            {/* COLLAPSIBLE OPTIONAL Q-VERSION AVATAR / 3D / SPRITE PACK PICKER */}
            <div className="register-avatar-section register-avatar-collapsible">
              <button
                type="button"
                className="avatar-collapse-toggle"
                onClick={() => setAvatarExpanded((v) => !v)}
              >
                <span className="avatar-collapse-left">
                  <Sparkles size={13} className="accent-cyan" />
                  <span>Q 版形象 / 3D 模型 / 动作包（智能匹配 · 可随时更换）</span>
                  <span
                    className={`badge ${
                      activeSpritePack || activeGlbModel || activePreset || avatarVal.custom_avatar_url
                        ? 'tone-emerald'
                        : 'tone-neutral'
                    }`}
                    style={{ fontSize: 10 }}
                  >
                    {activeGlbModel
                      ? `3D 模型：${activeGlbModel.name}`
                      : activeSpritePack
                        ? `${userPickedAvatarManually ? '' : '✨ 自动匹配 '}动作包：${activeSpritePack.name}`
                        : avatarVal.custom_avatar_url
                          ? '自定义形象'
                          : activePreset
                            ? `${userPickedAvatarManually ? '' : '✨ 自动匹配 '}Q 版：${activePreset.name}`
                            : '纯硬件工位'}
                  </span>
                </span>
                {avatarExpanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
              </button>

              {avatarExpanded && (
                <div className="avatar-collapse-body">
                  <AvatarPicker
                    value={avatarVal}
                    onChange={handleAvatarChange}
                    searchable
                    compact
                    heading="选择潮玩形象、外部 .glb 或动作包"
                    spritePacks={spritePacks}
                    spriteClipUrls={spriteClipUrls}
                    onOpenSpritePackManager={onOpenSpritePackManager}
                    glbModels={glbModels}
                    glbModelUrls={glbModelUrls}
                    onImportGlbFile={onImportGlbFile}
                    onRotateGlbYaw={onRotateGlbYaw}
                    onDeleteGlbModel={onDeleteGlbModel}
                  />
                </div>
              )}
            </div>

            {error && <div className="avatar-upload-error">{error}</div>}

            <div className="register-modal-actions">
              <button type="button" className="btn" onClick={onClose}>
                取消
              </button>
              <button type="submit" className="btn btn-primary" disabled={submitting}>
                <Rocket size={14} />
                {submitting ? '正在注册并签发接入套件...' : '入职并生成接入套件'}
              </button>
            </div>
          </form>
        ) : (
          /* ==================== STEP 2: LAUNCH & CONNECTION KIT ==================== */
          <div className="launch-kit-shell">
            {kitProfile && (
              <>
                <div className="launch-kit-summary">
                  <div className="launch-kit-summary-left">
                    <span className="launch-kit-name">{kitDisplayName || kitProfile.node_id}</span>
                    <span className="badge tone-neutral mono">{kitProfile.node_id}</span>
                    <span
                      className={`badge ${
                        kitProfile.access_kind === 'external_cli'
                          ? 'tone-violet'
                          : kitProfile.access_kind === 'external_mcp'
                            ? 'tone-emerald'
                            : 'tone-blue'
                      }`}
                    >
                      {getAccessBadgeText(kitProfile)}
                    </span>
                  </div>
                  <span className="mono launch-kit-hub" title="当前中枢地址">
                    {hubUrl}
                  </span>
                </div>

                {/* Token Display / Local Helper Card */}
                <div className={`launch-kit-token-box ${kitIsMinted ? 'minted' : ''}`}>
                  <div className="launch-kit-token-head">
                    <span className="launch-kit-token-title">
                      <KeyRound size={13} />
                      <span>
                        {kitProfile.access_kind === 'external_mcp'
                          ? 'MCP 鉴权令牌 (Bearer Token)'
                          : kitIsMinted
                            ? '已签发一次性节点令牌 (KHORA_NODE_TOKEN)'
                            : '节点接入令牌 (KHORA_TOKEN)'}
                      </span>
                    </span>
                    {kitIsMinted ? (
                      <span className="badge tone-amber">仅展示一次 · 请立即保存</span>
                    ) : mode === 'demo' ? (
                      <span className="badge tone-blue">演示沙箱占位令牌</span>
                    ) : (
                      <span className="badge tone-neutral">仅本机拼装命令，不上传</span>
                    )}
                  </div>

                  {kitIsMinted ? (
                    <div className="launch-kit-token-row">
                      <code className="launch-kit-token-code mono">{kitToken}</code>
                      <button
                        type="button"
                        className="btn btn-xs btn-primary"
                        onClick={() => void handleCopyKitToken()}
                      >
                        {copiedToken ? <Check size={11} /> : <Copy size={11} />}
                        {copiedToken ? '已复制' : '复制令牌'}
                      </button>
                    </div>
                  ) : (
                    <div className="launch-kit-token-row">
                      <input
                        type="text"
                        className="input mono"
                        value={kitToken}
                        onChange={(e) => setKitToken(e.target.value)}
                        placeholder={
                          kitProfile.access_kind === 'external_mcp'
                            ? '留空将使用当前客户端 Token 或 <KHORA_BEARER_TOKEN>'
                            : '可临时粘贴该节点的 Token 自动填入下方命令（留空则显示占位符）'
                        }
                      />
                      {kitToken.trim() && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => void handleCopyKitToken()}
                        >
                          {copiedToken ? <Check size={11} /> : <Copy size={11} />}
                          {copiedToken ? '已复制' : '复制'}
                        </button>
                      )}
                    </div>
                  )}

                  <div className="launch-kit-token-note">
                    {mode === 'demo'
                      ? '当前处于演示沙箱模式；连接真实 khorad 引擎后，新员工入职将通过 POST /v1/nodes/provision 自动签发正式一次性节点令牌。'
                      : kitProfile.access_kind === 'builtin_api'
                        ? `提示：大模型 API Key (${kitProfile.api_key_env || '本地环境变量'}) 仅在本机终端读取，绝不会发送给 khorad。`
                        : kitProfile.access_kind === 'external_cli'
                          ? '提示：在目标工作目录运行下方命令即可注册到本机统一的 khora-host 后台守护进程；同一台机器接入多个 Agent 时自动复用单进程并热加载。'
                          : '提示：将该配置写入你的 MCP 客户端（Cursor / Claude Desktop / Windsurf）即可直接调用 Khora 工具。'}
                  </div>
                </div>

                {/* 5 Code Tabs */}
                <div className="launch-kit-tabs" role="tablist" aria-label="启动与接入方式">
                  {(
                    [
                      { id: 'powershell' as const, label: 'PowerShell (Windows)', icon: Terminal },
                      { id: 'bash' as const, label: 'Bash (macOS/Linux)', icon: Terminal },
                      { id: 'workspace' as const, label: 'khora.workspace.json', icon: Plug },
                      { id: 'mcp' as const, label: 'MCP 客户端 (mcpServers)', icon: Sparkles },
                      { id: 'sdk' as const, label: '@khora/sdk (Node/TS)', icon: Rocket },
                    ] as const
                  ).map((tab) => {
                    const Icon = tab.icon;
                    return (
                      <button
                        key={tab.id}
                        type="button"
                        role="tab"
                        aria-selected={kitTab === tab.id}
                        className={`launch-kit-tab ${kitTab === tab.id ? 'active' : ''}`}
                        onClick={() => {
                          setKitTab(tab.id);
                          setCopiedCode(false);
                        }}
                      >
                        <Icon size={12} />
                        <span>{tab.label}</span>
                      </button>
                    );
                  })}
                </div>

                {/* Copyable Code Box */}
                <div className="launch-kit-code-wrap">
                  <div className="launch-kit-code-bar">
                    <span className="mono launch-kit-code-label">
                      {kitTab === 'powershell'
                        ? 'Windows PowerShell 启动命令'
                        : kitTab === 'bash'
                          ? 'macOS / Linux Bash 启动命令'
                          : kitTab === 'workspace'
                            ? 'khora.workspace.json 片段'
                            : kitTab === 'sdk'
                              ? '@khora/sdk Node.js / TypeScript 20 行接入模板'
                              : 'MCP 客户端配置 (Cursor / Claude Desktop / Windsurf)'}
                    </span>
                    <button
                      type="button"
                      className={`btn btn-xs ${copiedCode ? 'btn-emerald' : 'btn-primary'}`}
                      onClick={() => void handleCopyKitCode()}
                    >
                      {copiedCode ? <Check size={12} /> : <Copy size={12} />}
                      {copiedCode ? '✓ 已复制' : '复制命令'}
                    </button>
                  </div>
                  <pre className="launch-kit-pre mono">{kitCodeText}</pre>
                </div>

                <div className="register-modal-actions">
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={onClose}
                  >
                    <Check size={14} />
                    {isInspectMode ? '完成并关闭' : '完成并进入工作楼'}
                  </button>
                </div>
              </>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
