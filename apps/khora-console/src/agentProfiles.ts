import type {
  NodeKind,
  ReasoningEffort,
  SecurityTier,
  SyncMode,
} from './types';
import { normalizeBaseUrl, toWsBaseUrl } from './khoraClient';

export type AgentAccessKind = 'builtin_api' | 'external_cli' | 'external_mcp';

export type ExternalCliFormat =
  | 'raw'
  | 'codex_jsonl'
  | 'claude_stream_json'
  | 'gemini_stream_json'
  | 'generic_jsonl';

export type ApiWireFormat = 'OpenAiCompat' | 'AnthropicMessages';

export interface AgentConnectionProfile {
  node_id: string;
  access_kind: AgentAccessKind;
  // Built-in API (`khora-node`)
  provider_preset?: string; // 'deepseek' | 'openai' | 'anthropic' | 'gemini' | 'qwen' | 'zhipu' | 'moonshot' | 'minimax' | 'xai' | 'openrouter' | 'siliconflow' | 'ollama' | 'custom'
  model?: string;
  base_url?: string;
  api_key_env?: string;
  // External CLI (`khora-host` single-host daemon)
  cli_preset?: string; // 'codex' | 'claude' | 'gemini' | 'aider' | 'custom'
  cli_command?: string;
  cli_args?: string[];
  cli_format?: ExternalCliFormat;
  cli_capabilities?: string[]; // host capabilities advertised via op=101 local_tools (e.g. computer_use, browser, gpu)
  cli_exclusive_group?: string; // optional per-host mutex group (e.g. desktop)
  cli_resume_session?: boolean; // persist native CLI session_id across multi-turn interactions
  cli_interactive?: boolean; // keep child window visible on Windows desktop
  sync_mode?: SyncMode; // 0=Hub主导, 1=本地主导, 2=双向协同
  // Shared
  security_tier?: SecurityTier;
  reasoning_effort?: ReasoningEffort;
  thinking_budget_tokens?: number;
  updated_at: number;
}

export type AgentProfilesMap = Record<string, AgentConnectionProfile>;

export const AGENT_PROFILES_EXT_NAMESPACE = 'ui.agent_profiles';
export const AGENT_PROFILES_EXT_KEY = 'default';
export const LS_AGENT_PROFILES = 'khora_agent_profiles_v1';

export interface ApiPlatformPresetSpec {
  id: string;
  label: string;
  shortLabel: string;
  suggestedNodePrefix: string;
  suggestedDisplayName: string;
  defaultModel: string;
  defaultBaseUrl: string;
  defaultApiKeyEnv: string;
  wireFormat: ApiWireFormat;
  requiresApiKey: boolean;
  desc: string;
}

export const API_PLATFORM_PRESETS: ApiPlatformPresetSpec[] = [
  {
    id: 'deepseek',
    label: 'DeepSeek',
    shortLabel: 'DeepSeek',
    suggestedNodePrefix: 'deepseek',
    suggestedDisplayName: 'DeepSeek 研究员',
    defaultModel: 'deepseek-reasoner',
    defaultBaseUrl: 'https://api.deepseek.com/v1/chat/completions',
    defaultApiKeyEnv: 'DEEPSEEK_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: '支持深度推理流式输出与高性价比长文本',
  },
  {
    id: 'openai',
    label: 'OpenAI',
    shortLabel: 'OpenAI',
    suggestedNodePrefix: 'openai',
    suggestedDisplayName: 'OpenAI 架构师',
    defaultModel: 'gpt-5',
    defaultBaseUrl: 'https://api.openai.com/v1/chat/completions',
    defaultApiKeyEnv: 'OPENAI_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: 'GPT / o-series 原生 OpenAI 兼容协议',
  },
  {
    id: 'anthropic',
    label: 'Anthropic (Claude)',
    shortLabel: 'Claude API',
    suggestedNodePrefix: 'claude',
    suggestedDisplayName: 'Claude 审校官',
    defaultModel: 'claude-sonnet-4-5',
    defaultBaseUrl: 'https://api.anthropic.com/v1/messages',
    defaultApiKeyEnv: 'ANTHROPIC_API_KEY',
    wireFormat: 'AnthropicMessages',
    requiresApiKey: true,
    desc: 'Anthropic Messages 协议，原生支持思考预算',
  },
  {
    id: 'gemini',
    label: 'Google Gemini',
    shortLabel: 'Gemini',
    suggestedNodePrefix: 'gemini',
    suggestedDisplayName: 'Gemini 顾问',
    defaultModel: 'gemini-2.5-pro',
    defaultBaseUrl: 'https://generativelanguage.googleapis.com/v1beta/openai/chat/completions',
    defaultApiKeyEnv: 'GEMINI_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: '超长上下文与多模态推理，OpenAI 兼容接入',
  },
  {
    id: 'qwen',
    label: '通义千问 (Qwen)',
    shortLabel: '通义千问',
    suggestedNodePrefix: 'qwen',
    suggestedDisplayName: '千问研究官',
    defaultModel: 'qwen-plus',
    defaultBaseUrl: 'https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions',
    defaultApiKeyEnv: 'DASHSCOPE_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: '阿里云百炼 DashScope 兼容接口',
  },
  {
    id: 'zhipu',
    label: '智谱清言 (GLM)',
    shortLabel: '智谱 GLM',
    suggestedNodePrefix: 'zhipu',
    suggestedDisplayName: '智谱工程师',
    defaultModel: 'glm-4-plus',
    defaultBaseUrl: 'https://open.bigmodel.cn/api/paas/v4/chat/completions',
    defaultApiKeyEnv: 'ZHIPU_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: '智谱 BigModel 开放平台 GLM 系列',
  },
  {
    id: 'moonshot',
    label: '月之暗面 (Kimi)',
    shortLabel: 'Kimi',
    suggestedNodePrefix: 'kimi',
    suggestedDisplayName: 'Kimi 资料官',
    defaultModel: 'moonshot-v1-auto',
    defaultBaseUrl: 'https://api.moonshot.cn/v1/chat/completions',
    defaultApiKeyEnv: 'MOONSHOT_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: 'Moonshot Kimi 长文本检索与整理',
  },
  {
    id: 'minimax',
    label: 'MiniMax',
    shortLabel: 'MiniMax',
    suggestedNodePrefix: 'minimax',
    suggestedDisplayName: 'MiniMax 协作者',
    defaultModel: 'MiniMax-M1',
    defaultBaseUrl: 'https://api.minimaxi.com/v1/chat/completions',
    defaultApiKeyEnv: 'MINIMAX_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: 'MiniMax 推理与长上下文 OpenAI 兼容端点',
  },
  {
    id: 'xai',
    label: 'xAI (Grok)',
    shortLabel: 'Grok',
    suggestedNodePrefix: 'grok',
    suggestedDisplayName: 'Grok 分析师',
    defaultModel: 'grok-3',
    defaultBaseUrl: 'https://api.x.ai/v1/chat/completions',
    defaultApiKeyEnv: 'XAI_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: 'xAI Grok OpenAI 兼容推理接口',
  },
  {
    id: 'openrouter',
    label: 'OpenRouter',
    shortLabel: 'OpenRouter',
    suggestedNodePrefix: 'openrouter',
    suggestedDisplayName: 'OpenRouter 聚合员',
    defaultModel: 'anthropic/claude-sonnet-4',
    defaultBaseUrl: 'https://openrouter.ai/api/v1/chat/completions',
    defaultApiKeyEnv: 'OPENROUTER_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: '统一网关路由多厂商模型',
  },
  {
    id: 'siliconflow',
    label: '硅基流动 (SiliconFlow)',
    shortLabel: '硅基流动',
    suggestedNodePrefix: 'siliconflow',
    suggestedDisplayName: '硅基算力员',
    defaultModel: 'deepseek-ai/DeepSeek-R1',
    defaultBaseUrl: 'https://api.siliconflow.cn/v1/chat/completions',
    defaultApiKeyEnv: 'SILICONFLOW_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: true,
    desc: '国内高速托管开源大模型推理平台',
  },
  {
    id: 'ollama',
    label: 'Ollama (本机模型)',
    shortLabel: 'Ollama 本机',
    suggestedNodePrefix: 'ollama',
    suggestedDisplayName: '本地 Ollama',
    defaultModel: 'qwen2.5:14b',
    defaultBaseUrl: 'http://127.0.0.1:11434/v1/chat/completions',
    defaultApiKeyEnv: '',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: false,
    desc: '完全离线运行在本机，无需云端 API Key',
  },
  {
    id: 'custom',
    label: '自定义端点 (Custom)',
    shortLabel: '自定义 API',
    suggestedNodePrefix: 'custom',
    suggestedDisplayName: '自定义模型员',
    defaultModel: 'custom-model',
    defaultBaseUrl: '',
    defaultApiKeyEnv: 'KHORA_API_KEY',
    wireFormat: 'OpenAiCompat',
    requiresApiKey: false,
    desc: '对接自建 vLLM / LiteLLM / OneAPI 或企业网关',
  },
];

export interface ExternalCliPresetSpec {
  id: string;
  label: string;
  shortLabel: string;
  suggestedNodePrefix: string;
  suggestedDisplayName: string;
  program: string;
  defaultArgs: string[];
  outputFormat: ExternalCliFormat;
  desc: string;
}

export const EXTERNAL_CLI_PRESETS: ExternalCliPresetSpec[] = [
  {
    id: 'antigravity',
    label: 'Antigravity CLI (agy)',
    shortLabel: 'Antigravity',
    suggestedNodePrefix: 'gemini_agy',
    suggestedDisplayName: 'Antigravity 探索员',
    program: 'agy',
    defaultArgs: ['--output-format', 'stream-json', '--dangerously-skip-permissions'],
    outputFormat: 'generic_jsonl',
    desc: 'Google Antigravity 原生 CLI（agy），原生 MCP 工具直连与多模态自主推理',
  },
  {
    id: 'codex',
    label: 'Codex CLI',
    shortLabel: 'Codex',
    suggestedNodePrefix: 'codex',
    suggestedDisplayName: 'Codex 编码员',
    program: 'codex',
    defaultArgs: ['exec', '--json', '--full-auto'],
    outputFormat: 'codex_jsonl',
    desc: 'OpenAI Codex 本地命令行 Agent，自动解析 JSONL 思考与工具流',
  },
  {
    id: 'claude',
    label: 'Claude Code',
    shortLabel: 'Claude Code',
    suggestedNodePrefix: 'claude_cli',
    suggestedDisplayName: 'Claude Code 工程师',
    program: 'claude',
    defaultArgs: ['-p', '--output-format', 'stream-json', '--verbose'],
    outputFormat: 'claude_stream_json',
    desc: 'Anthropic Claude Code CLI，支持 stream-json 分阶段遥测与推理档位透传',
  },
  {
    id: 'gemini',
    label: 'Gemini CLI',
    shortLabel: 'Gemini CLI',
    suggestedNodePrefix: 'gemini_cli',
    suggestedDisplayName: 'Gemini CLI 助手',
    program: 'gemini',
    defaultArgs: ['-p', '--output-format', 'stream-json'],
    outputFormat: 'gemini_stream_json',
    desc: 'Google Gemini CLI 外部执行器，实时回传流式输出与工具调用',
  },
  {
    id: 'aider',
    label: 'Aider',
    shortLabel: 'Aider',
    suggestedNodePrefix: 'aider',
    suggestedDisplayName: 'Aider 代码搭档',
    program: 'aider',
    defaultArgs: ['--yes-always', '--no-auto-commits', '--message'],
    outputFormat: 'raw',
    desc: '经典开源终端结对编程 CLI，直接复用本地 Git 仓库工作流',
  },
  {
    id: 'custom',
    label: '自定义 CLI',
    shortLabel: '自定义 CLI',
    suggestedNodePrefix: 'cli',
    suggestedDisplayName: '外部 CLI 节点',
    program: 'my-agent-cli',
    defaultArgs: [],
    outputFormat: 'generic_jsonl',
    desc: '通过 khora-adapter 桥接任意命令行 Agent 或自动化脚本',
  },
];

export const CLI_FORMAT_OPTIONS: { value: ExternalCliFormat; label: string }[] = [
  { value: 'codex_jsonl', label: 'codex_jsonl (Codex 事件流)' },
  { value: 'claude_stream_json', label: 'claude_stream_json (Claude 流)' },
  { value: 'gemini_stream_json', label: 'gemini_stream_json (Gemini 流)' },
  { value: 'generic_jsonl', label: 'generic_jsonl (通用 JSONL)' },
  { value: 'raw', label: 'raw (纯文本标准输出)' },
];

export const SYNC_MODE_OPTIONS: { value: SyncMode; label: string; desc: string }[] = [
  { value: 0, label: 'Hub 主导', desc: '中枢 Meta 覆盖本地人设' },
  { value: 1, label: '本地 SOUL.md 主导', desc: '以本机仓库配置文件为准' },
  { value: 2, label: '双向协同', desc: '冲突时按版本合并或提示' },
];

const SEED_TS = 1740000000;

export const DEFAULT_AGENT_PROFILES: AgentProfilesMap = {
  n_deepseek: {
    node_id: 'n_deepseek',
    access_kind: 'builtin_api',
    provider_preset: 'deepseek',
    model: 'deepseek-reasoner',
    base_url: 'https://api.deepseek.com/v1/chat/completions',
    api_key_env: 'DEEPSEEK_API_KEY',
    security_tier: 0,
    reasoning_effort: 4,
    thinking_budget_tokens: 0,
    updated_at: SEED_TS,
  },
  n_gpt: {
    node_id: 'n_gpt',
    access_kind: 'external_cli',
    cli_preset: 'codex',
    cli_command: 'codex',
    cli_args: ['exec', '--json', '--full-auto'],
    cli_format: 'codex_jsonl',
    sync_mode: 2,
    security_tier: 1,
    reasoning_effort: 3,
    thinking_budget_tokens: 0,
    updated_at: SEED_TS,
  },
  n_claude: {
    node_id: 'n_claude',
    access_kind: 'external_cli',
    cli_preset: 'claude',
    cli_command: 'claude',
    cli_args: ['-p', '--output-format', 'stream-json', '--verbose'],
    cli_format: 'claude_stream_json',
    sync_mode: 2,
    security_tier: 0,
    reasoning_effort: 4,
    thinking_budget_tokens: 0,
    updated_at: SEED_TS,
  },
  n_gemini: {
    node_id: 'n_gemini',
    access_kind: 'builtin_api',
    provider_preset: 'gemini',
    model: 'gemini-2.5-pro',
    base_url: 'https://generativelanguage.googleapis.com/v1beta/openai/chat/completions',
    api_key_env: 'GEMINI_API_KEY',
    security_tier: 0,
    reasoning_effort: 3,
    thinking_budget_tokens: 0,
    updated_at: SEED_TS,
  },
};

export function getApiPlatformPreset(presetId?: string): ApiPlatformPresetSpec {
  return (
    API_PLATFORM_PRESETS.find((p) => p.id === presetId) ?? API_PLATFORM_PRESETS[0]
  );
}

export function getExternalCliPreset(presetId?: string): ExternalCliPresetSpec {
  return (
    EXTERNAL_CLI_PRESETS.find((p) => p.id === presetId) ?? EXTERNAL_CLI_PRESETS[0]
  );
}

export function accessKindToNodeKind(kind: AgentAccessKind): NodeKind {
  if (kind === 'external_cli') return 1;
  if (kind === 'external_mcp') return 2;
  return 0;
}

export function getAccessShortTag(profile?: AgentConnectionProfile | null): {
  text: string;
  tone: 'blue' | 'violet' | 'emerald';
} {
  if (!profile) {
    return { text: '🤖 自有 API', tone: 'blue' };
  }
  if (profile.access_kind === 'external_cli') {
    return { text: '🔌 外部 CLI', tone: 'violet' };
  }
  if (profile.access_kind === 'external_mcp') {
    return { text: '🌐 MCP', tone: 'emerald' };
  }
  return { text: '🤖 自有 API', tone: 'blue' };
}

export function getAccessBadgeText(profile?: AgentConnectionProfile | null): string {
  if (!profile) return '🤖 自有 API';
  if (profile.access_kind === 'builtin_api') {
    const model = profile.model?.trim() || getApiPlatformPreset(profile.provider_preset).defaultModel;
    return `🤖 自有 API · ${model}`;
  }
  if (profile.access_kind === 'external_cli') {
    const preset = EXTERNAL_CLI_PRESETS.find((p) => p.id === profile.cli_preset);
    const label = preset && preset.id !== 'custom' ? preset.shortLabel : (profile.cli_command?.trim() || '自定义 CLI');
    return `🔌 外部 CLI · ${label}`;
  }
  return '🌐 MCP 接入';
}

export function inferFallbackAgentProfile(nodeId: string): AgentConnectionProfile {
  if (DEFAULT_AGENT_PROFILES[nodeId]) {
    return { ...DEFAULT_AGENT_PROFILES[nodeId] };
  }
  const lower = nodeId.toLowerCase();
  if (lower.includes('codex')) {
    const p = getExternalCliPreset('codex');
    return {
      node_id: nodeId,
      access_kind: 'external_cli',
      cli_preset: p.id,
      cli_command: p.program,
      cli_args: [...p.defaultArgs],
      cli_format: p.outputFormat,
      sync_mode: 2,
      security_tier: 0,
      reasoning_effort: 0,
      thinking_budget_tokens: 0,
      updated_at: Math.floor(Date.now() / 1000),
    };
  }
  if (lower.includes('mcp')) {
    return {
      node_id: nodeId,
      access_kind: 'external_mcp',
      security_tier: 0,
      reasoning_effort: 0,
      thinking_budget_tokens: 0,
      updated_at: Math.floor(Date.now() / 1000),
    };
  }
  const matchedApi = API_PLATFORM_PRESETS.find((p) => p.id !== 'custom' && lower.includes(p.id));
  const preset = matchedApi ?? getApiPlatformPreset('deepseek');
  return {
    node_id: nodeId,
    access_kind: 'builtin_api',
    provider_preset: preset.id,
    model: preset.defaultModel,
    base_url: preset.defaultBaseUrl,
    api_key_env: preset.defaultApiKeyEnv,
    security_tier: 0,
    reasoning_effort: 0,
    thinking_budget_tokens: 0,
    updated_at: Math.floor(Date.now() / 1000),
  };
}

export function normalizeAgentProfiles(raw: unknown): AgentProfilesMap | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const out: AgentProfilesMap = {};
  for (const [key, val] of Object.entries(raw as Record<string, unknown>)) {
    if (!val || typeof val !== 'object' || Array.isArray(val)) continue;
    const obj = val as Record<string, unknown>;
    const accessKind = obj.access_kind;
    if (
      accessKind !== 'builtin_api' &&
      accessKind !== 'external_cli' &&
      accessKind !== 'external_mcp'
    ) {
      continue;
    }
    const nodeId = typeof obj.node_id === 'string' && obj.node_id.trim() ? obj.node_id.trim() : key;
    const profile: AgentConnectionProfile = {
      node_id: nodeId,
      access_kind: accessKind,
      updated_at:
        typeof obj.updated_at === 'number' && Number.isFinite(obj.updated_at)
          ? obj.updated_at
          : Math.floor(Date.now() / 1000),
    };
    if (typeof obj.provider_preset === 'string') profile.provider_preset = obj.provider_preset;
    if (typeof obj.model === 'string') profile.model = obj.model;
    if (typeof obj.base_url === 'string') profile.base_url = obj.base_url;
    if (typeof obj.api_key_env === 'string') profile.api_key_env = obj.api_key_env;
    if (typeof obj.cli_preset === 'string') profile.cli_preset = obj.cli_preset;
    if (typeof obj.cli_command === 'string') profile.cli_command = obj.cli_command;
    if (Array.isArray(obj.cli_args)) {
      profile.cli_args = obj.cli_args.filter((a): a is string => typeof a === 'string');
    }
    if (
      obj.cli_format === 'raw' ||
      obj.cli_format === 'codex_jsonl' ||
      obj.cli_format === 'claude_stream_json' ||
      obj.cli_format === 'gemini_stream_json' ||
      obj.cli_format === 'generic_jsonl'
    ) {
      profile.cli_format = obj.cli_format;
    }
    if (obj.sync_mode === 0 || obj.sync_mode === 1 || obj.sync_mode === 2) {
      profile.sync_mode = obj.sync_mode;
    }
    if (obj.security_tier === 0 || obj.security_tier === 1 || obj.security_tier === 2) {
      profile.security_tier = obj.security_tier;
    }
    if (
      obj.reasoning_effort === 0 ||
      obj.reasoning_effort === 1 ||
      obj.reasoning_effort === 2 ||
      obj.reasoning_effort === 3 ||
      obj.reasoning_effort === 4 ||
      obj.reasoning_effort === 5
    ) {
      profile.reasoning_effort = obj.reasoning_effort;
    }
    if (typeof obj.thinking_budget_tokens === 'number' && Number.isFinite(obj.thinking_budget_tokens)) {
      profile.thinking_budget_tokens = Math.max(0, Math.floor(obj.thinking_budget_tokens));
    }
    out[nodeId] = profile;
  }
  return out;
}

export function loadLocalAgentProfiles(): AgentProfilesMap {
  try {
    const raw = localStorage.getItem(LS_AGENT_PROFILES);
    if (!raw) return { ...DEFAULT_AGENT_PROFILES };
    const parsed = normalizeAgentProfiles(JSON.parse(raw));
    if (!parsed) return { ...DEFAULT_AGENT_PROFILES };
    return { ...DEFAULT_AGENT_PROFILES, ...parsed };
  } catch {
    return { ...DEFAULT_AGENT_PROFILES };
  }
}

export function saveLocalAgentProfiles(profiles: AgentProfilesMap): void {
  try {
    localStorage.setItem(LS_AGENT_PROFILES, JSON.stringify(profiles));
  } catch {
    // ignore quota error
  }
}

function escapePsSingle(val: string): string {
  return val.replace(/'/g, "''");
}

function escapeBashSingle(val: string): string {
  return val.replace(/'/g, "'\\''");
}

function resolveNodeWsUrl(hubUrl: string): string {
  const wsBase = toWsBaseUrl(hubUrl);
  return wsBase.endsWith('/v1/ws/node') ? wsBase : `${wsBase}/v1/ws/node`;
}

function resolveMcpHttpUrl(hubUrl: string): string {
  const base = normalizeBaseUrl(hubUrl);
  return base.endsWith('/v1/mcp') ? base : `${base}/v1/mcp`;
}

export function buildPowerShellLaunchCommand(
  profile: AgentConnectionProfile,
  hubUrl: string,
  nodeToken: string,
): string {
  const tokenVal = nodeToken.trim() || '<YOUR_NODE_TOKEN>';
  const wsUrl = resolveNodeWsUrl(hubUrl);

  if (profile.access_kind === 'external_mcp') {
    const mcpUrl = resolveMcpHttpUrl(hubUrl);
    return [
      `# 外部 MCP 客户端直接连接中枢 /v1/mcp（无需启动本地守护进程）`,
      `# 可执行下方命令快速验证 MCP 服务连通性：`,
      `$headers = @{ "Authorization" = "Bearer ${escapePsSingle(tokenVal)}"; "Content-Type" = "application/json" }`,
      `Invoke-RestMethod -Method Post -Uri '${escapePsSingle(mcpUrl)}' -Headers $headers -Body '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'`,
    ].join('\n');
  }

  if (profile.access_kind === 'external_cli') {
    const preset = profile.cli_preset && profile.cli_preset !== 'custom' ? profile.cli_preset : '';
    const cmd = profile.cli_command?.trim() || (preset ? getExternalCliPreset(preset).program : 'my-agent-cli');
    const args = profile.cli_args ?? [];
    const format = profile.cli_format || 'generic_jsonl';
    const hostUrl = `${normalizeBaseUrl(hubUrl)}/khora-host.mjs`;
    const hasSpecialArg = args.some((a) => /[\s'"]/.test(a));
    const argsFlag =
      args.length === 0
        ? ''
        : hasSpecialArg
          ? ` --args-b64 '${escapePsSingle(btoa(unescape(encodeURIComponent(JSON.stringify(args)))))}'`
          : ` --args '${escapePsSingle(args.join(' '))}'`;
    const caps = (profile.cli_capabilities ?? []).map((c) => c.trim()).filter(Boolean);
    const capsFlag = caps.length > 0 ? ` --caps '${escapePsSingle(caps.join(','))}'` : '';
    const group = profile.cli_exclusive_group?.trim() || '';
    const groupFlag = group ? ` --exclusive-group '${escapePsSingle(group)}'` : '';
    const resumeFlag = profile.cli_resume_session ? ' --resume' : '';
    const interactiveFlag = profile.cli_interactive ? ' --interactive' : '';
    const lines: string[] = [
      `# 单机统一守护进程一键入驻 (Windows · 仅需 Node 20+，先 cd 到工作目录；同机多个 Agent 自动复用同一后台进程)`,
      `Invoke-WebRequest -UseBasicParsing '${escapePsSingle(hostUrl)}' -OutFile "$HOME\\.khora-host.mjs"`,
      `node "$HOME\\.khora-host.mjs" add --hub '${escapePsSingle(wsUrl)}' --node '${escapePsSingle(profile.node_id)}' --token '${escapePsSingle(tokenVal)}' --cmd '${escapePsSingle(cmd)}'${argsFlag} --format '${escapePsSingle(format)}'${capsFlag}${groupFlag}${resumeFlag}${interactiveFlag} --cwd "$PWD" --write-mcp`,
      `# 查看状态：node "$HOME\\.khora-host.mjs" status${group ? `   (让权暂停/恢复：pause-group ${group} / resume-group ${group})` : ''}`,
    ];
    return lines.join('\n');
  }

  // builtin_api (`khora-node`)
  const preset = getApiPlatformPreset(profile.provider_preset);
  const model = profile.model?.trim() || preset.defaultModel;
  const envName = (profile.api_key_env ?? preset.defaultApiKeyEnv).trim();
  const baseUrl = profile.base_url?.trim() || '';
  const needsCustomBaseUrl =
    Boolean(baseUrl) &&
    (preset.id === 'custom' || preset.id === 'ollama' || baseUrl !== preset.defaultBaseUrl);

  const lines: string[] = [
    `# 自有 API Agent (khora-node) · 模型密钥仅留本机环境变量，绝不上传中枢`,
    `$env:KHORA_HUB_WS_URL = '${escapePsSingle(wsUrl)}'`,
    `$env:KHORA_NODE_ID = '${escapePsSingle(profile.node_id)}'`,
    `$env:KHORA_TOKEN = '${escapePsSingle(tokenVal)}'`,
    `$env:KHORA_PROVIDER = '${escapePsSingle(preset.id)}'`,
    `$env:KHORA_MODEL = '${escapePsSingle(model)}'`,
  ];

  if (needsCustomBaseUrl) {
    lines.push(`$env:KHORA_API_BASE_URL = '${escapePsSingle(baseUrl)}'`);
  }
  if (profile.security_tier !== undefined) {
    lines.push(`$env:KHORA_SECURITY_TIER = '${profile.security_tier}'`);
  }
  if (envName) {
    lines.push(`# 确保本机已设置 $${envName}（如尚未配置可先执行下面一行）：`);
    lines.push(`# $env:${envName} = 'sk-your-local-api-key'`);
    if (envName !== preset.defaultApiKeyEnv && envName !== 'KHORA_API_KEY') {
      lines.push(`$env:KHORA_API_KEY = $env:${envName}`);
    }
  }
  lines.push(`khora-node`);
  return lines.join('\n');
}

export function buildBashLaunchCommand(
  profile: AgentConnectionProfile,
  hubUrl: string,
  nodeToken: string,
): string {
  const tokenVal = nodeToken.trim() || '<YOUR_NODE_TOKEN>';
  const wsUrl = resolveNodeWsUrl(hubUrl);

  if (profile.access_kind === 'external_mcp') {
    const mcpUrl = resolveMcpHttpUrl(hubUrl);
    return [
      `# 外部 MCP 客户端直接连接中枢 /v1/mcp（无需启动本地守护进程）`,
      `curl -sS -X POST '${escapeBashSingle(mcpUrl)}' \\`,
      `  -H 'Authorization: Bearer ${escapeBashSingle(tokenVal)}' \\`,
      `  -H 'Content-Type: application/json' \\`,
      `  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'`,
    ].join('\n');
  }

  if (profile.access_kind === 'external_cli') {
    const preset = profile.cli_preset && profile.cli_preset !== 'custom' ? profile.cli_preset : '';
    const cmd = profile.cli_command?.trim() || (preset ? getExternalCliPreset(preset).program : 'my-agent-cli');
    const args = profile.cli_args ?? [];
    const format = profile.cli_format || 'generic_jsonl';
    const hostUrl = `${normalizeBaseUrl(hubUrl)}/khora-host.mjs`;
    const hasSpecialArg = args.some((a) => /[\s'"]/.test(a));
    const argsLine =
      args.length === 0
        ? []
        : hasSpecialArg
          ? [`  --args-b64 '${escapeBashSingle(btoa(unescape(encodeURIComponent(JSON.stringify(args)))))}' \\`]
          : [`  --args '${escapeBashSingle(args.join(' '))}' \\`];
    const caps = (profile.cli_capabilities ?? []).map((c) => c.trim()).filter(Boolean);
    const group = profile.cli_exclusive_group?.trim() || '';
    const extraLines: string[] = [];
    if (caps.length > 0) extraLines.push(`  --caps '${escapeBashSingle(caps.join(','))}' \\`);
    if (group) extraLines.push(`  --exclusive-group '${escapeBashSingle(group)}' \\`);
    if (profile.cli_resume_session) extraLines.push(`  --resume \\`);
    if (profile.cli_interactive) extraLines.push(`  --interactive \\`);
    const envLines: string[] = [
      `# macOS / Linux 单机统一守护进程一键入驻（仅需 Node 20+，同机多个 Agent 自动复用同一个后台守护进程并热加载）`,
      `curl -fsSL '${escapeBashSingle(hostUrl)}' -o ~/.khora-host.mjs && \\`,
      `node ~/.khora-host.mjs add \\`,
      `  --hub '${escapeBashSingle(wsUrl)}' \\`,
      `  --node '${escapeBashSingle(profile.node_id)}' \\`,
      `  --token '${escapeBashSingle(tokenVal)}' \\`,
      `  --cmd '${escapeBashSingle(cmd)}' \\`,
      ...argsLine,
      `  --format '${escapeBashSingle(format)}' \\`,
      ...extraLines,
      `  --cwd "$(pwd)" \\`,
      `  --write-mcp`,
      `# 查看状态：node ~/.khora-host.mjs status${group ? `   (让权暂停/恢复：pause-group ${group} / resume-group ${group})` : '   (开机自启：node ~/.khora-host.mjs install-service)'}`,
    ];
    return envLines.join('\n');
  }

  const preset = getApiPlatformPreset(profile.provider_preset);
  const model = profile.model?.trim() || preset.defaultModel;
  const envName = (profile.api_key_env ?? preset.defaultApiKeyEnv).trim();
  const baseUrl = profile.base_url?.trim() || '';
  const needsCustomBaseUrl =
    Boolean(baseUrl) &&
    (preset.id === 'custom' || preset.id === 'ollama' || baseUrl !== preset.defaultBaseUrl);

  const lines: string[] = [
    `# 自有 API Agent (khora-node) · 模型密钥仅留本机环境变量，绝不上传中枢`,
  ];
  if (envName) {
    lines.push(`# export ${envName}='sk-your-local-api-key'`);
  }
  lines.push(`KHORA_HUB_WS_URL='${escapeBashSingle(wsUrl)}' \\`);
  lines.push(`KHORA_NODE_ID='${escapeBashSingle(profile.node_id)}' \\`);
  lines.push(`KHORA_TOKEN='${escapeBashSingle(tokenVal)}' \\`);
  lines.push(`KHORA_PROVIDER='${escapeBashSingle(preset.id)}' \\`);
  lines.push(`KHORA_MODEL='${escapeBashSingle(model)}' \\`);
  if (needsCustomBaseUrl) {
    lines.push(`KHORA_API_BASE_URL='${escapeBashSingle(baseUrl)}' \\`);
  }
  if (profile.security_tier !== undefined) {
    lines.push(`KHORA_SECURITY_TIER='${profile.security_tier}' \\`);
  }
  if (envName && envName !== preset.defaultApiKeyEnv && envName !== 'KHORA_API_KEY') {
    lines.push(`KHORA_API_KEY="\${${envName}}" \\`);
  }
  lines.push(`khora-node`);
  return lines.join('\n');
}

export function buildWorkspaceEntryJson(
  profile: AgentConnectionProfile,
  nodeToken: string,
  essence = '',
): string {
  const tokenVal = nodeToken.trim() || '<YOUR_NODE_TOKEN>';

  if (profile.access_kind === 'external_cli') {
    const preset = profile.cli_preset && profile.cli_preset !== 'custom' ? profile.cli_preset : null;
    const cmd = profile.cli_command?.trim() || (preset ? getExternalCliPreset(preset).program : 'my-agent-cli');
    const entry: Record<string, unknown> = {
      node_id: profile.node_id,
      token: tokenVal,
      ...(preset ? { preset } : {}),
      command: cmd,
      args: profile.cli_args ?? [],
      format: profile.cli_format || 'generic_jsonl',
      enabled: true,
      essence: essence.trim() || '外部 CLI 协作执行节点',
      ...(profile.security_tier !== undefined
        ? {
            security: {
              tier: profile.security_tier,
              tool_allowlist: ['fs.read', 'mem.search'],
              cmd_allowlist: [],
              approval_timeout_sec: 120,
              approval_timeout_action: 0,
            },
          }
        : {}),
    };
    return JSON.stringify({ external_adapters: [entry] }, null, 2);
  }

  if (profile.access_kind === 'external_mcp') {
    return JSON.stringify(
      {
        _note: '外部 MCP 客户端通过 /v1/mcp 接入，无需写入 agents 或 external_adapters 进程列表',
        node_id: profile.node_id,
        node_kind: 2,
        token: tokenVal,
      },
      null,
      2,
    );
  }

  const preset = getApiPlatformPreset(profile.provider_preset);
  const model = profile.model?.trim() || preset.defaultModel;
  const envName = (profile.api_key_env ?? preset.defaultApiKeyEnv).trim();
  const baseUrl = profile.base_url?.trim() || '';
  const includeBaseUrl =
    Boolean(baseUrl) &&
    (preset.id === 'custom' || preset.id === 'ollama' || baseUrl !== preset.defaultBaseUrl);

  const entry: Record<string, unknown> = {
    node_id: profile.node_id,
    token: tokenVal,
    provider: preset.id,
    model,
    ...(envName ? { api_key_env: envName } : {}),
    ...(includeBaseUrl ? { base_url: baseUrl } : {}),
    essence: essence.trim() || '独立算力与协作执行节点',
    allowed_tools: ['fs.read', 'mem.search'],
    approval_required_tools: ['shell.exec', 'net.send'],
    feature_flags: 27,
    ...(profile.security_tier !== undefined
      ? {
          security: {
            tier: profile.security_tier,
            tool_allowlist: ['fs.read', 'mem.search'],
            cmd_allowlist: [],
            approval_timeout_sec: 120,
            approval_timeout_action: 0,
          },
        }
      : {}),
  };
  return JSON.stringify({ agents: [entry] }, null, 2);
}

export function buildMcpConfigJson(
  profile: AgentConnectionProfile,
  hubUrl: string,
  clientToken: string,
): string {
  const mcpUrl = resolveMcpHttpUrl(hubUrl);
  const tokenVal = clientToken.trim() || '<KHORA_BEARER_TOKEN>';
  const config = {
    mcpServers: {
      khora: {
        url: mcpUrl,
        transport: 'streamable-http',
        headers: {
          Authorization: `Bearer ${tokenVal}`,
          'X-Khora-Node-Id': profile.node_id,
        },
      },
    },
  };
  return JSON.stringify(config, null, 2);
}
