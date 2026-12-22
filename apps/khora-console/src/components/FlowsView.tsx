import { useEffect, useState } from 'react';
import {
  Activity,
  ArrowRight,
  Clock,
  GitBranch,
  LogOut,
  Plug,
  Plus,
  RefreshCw,
  Save,
  Trash2,
} from 'lucide-react';
import type {
  ConsoleMode,
  CreateScheduledTaskBody,
  FlowEdge,
  NodeMeta,
  ProtocolEventItem,
  ProtocolSpec,
  ScheduledTask,
  Space,
} from '../types';
import { OP_CODE_DICT, formatCodeLabel, lookupEntry } from '../dictionary';
import type { FloorplanDocument } from '../floorplanSchema';
import { WORLD_SKINS, type WorldSkinId } from '../worldSkins';
import { AccessShowcasePanel } from './AccessShowcasePanel';
import { StorageGovernancePanel } from './StorageGovernancePanel';
import {
  KhoraRestClient,
  type AdapterManifestView,
  type AdapterPolicy,
  type ApprovalAutoMode,
  type DecisionAuditEntry,
  type DecisionConfigView,
  type NodeFleetReleaseView,
  type UpgradePolicy,
} from '../khoraClient';

export interface ChannelBidirectionalDraft {
  enabled: boolean;
  client_id?: string;
  client_secret?: string;
  has_client_secret?: boolean;
  verification_token?: string | null;
  allowed_sender_ids?: string[];
  card_template_id?: string | null;
  streaming_enabled?: boolean;
  last_chat_target?: string | null;
  last_chat_type?: string | null;
}

export interface ChannelProviderMeta {
  id: string;
  supports_outbound: boolean;
  supports_bidirectional: boolean;
  supports_streaming?: boolean;
  supports_media?: boolean;
  bidirectional_transport: string;
  client_id_hint?: string | null;
  client_secret_hint?: string | null;
  verification_token_hint?: string | null;
  card_template_hint?: string | null;
}

export interface ChannelRuntimeMeta {
  channel_id: string;
  provider: string;
  enabled: boolean;
  connected: boolean;
  state: string;
  last_error?: string | null;
  last_connected_ts: number;
  messages_handled: number;
}

export interface WorldWebhookEndpoint {
  id: string;
  label: string;
  url: string;
  format: 'generic' | 'feishu' | 'dingtalk' | 'slack' | string;
  events: string[];
  enabled: boolean;
  secret?: string;
  bidirectional?: ChannelBidirectionalDraft | null;
}

export interface WorldGuardrailsSnapshot {
  autonomy_paused: boolean;
  require_independent_verify?: boolean;
  sensory_llm_dispatch?: boolean;
  strict_sleep_guard?: boolean;
  daily_cost_soft_usd?: number;
  daily_cost_hard_usd?: number;
  daily_cost_soft_exceeded?: boolean;
  daily_cost_hard_exceeded?: boolean;
  utc_day: number;
  total_in_tokens?: number;
  total_cached_tokens?: number;
  total_out_tokens?: number;
  total_spent_tokens?: number;
  total_turns?: number;
  total_cost_usd?: number;
  nodes: Array<{
    node_id: string;
    lifecycle_state: number;
    daily_in_tokens?: number;
    daily_cached_tokens?: number;
    daily_out_tokens?: number;
    daily_spent_tokens: number;
    daily_turns?: number;
    avg_latency_ms?: number;
    estimated_cost_usd?: number;
    pricing_configured?: boolean;
    token_budget_daily: number;
    budget_pct: number;
    budget_over_cap?: boolean;
    budget_overridden_today?: boolean;
    budget_exhausted: boolean;
    world_perception_enabled: boolean;
  }>;
}

export type HumanPerspectiveMode = 'observer' | 'participant';

export type SettingsSubTab =
  | 'connect'
  | 'channels'
  | 'storage'
  | 'decision'
  | 'access'
  | 'fleet'
  | 'flows'
  | 'schedules';

interface FlowsViewProps {
  mode: ConsoleMode;
  liveOnly?: boolean;
  wsConnected?: boolean;
  initialTab?: SettingsSubTab;
  flows: FlowEdge[];
  nodes: NodeMeta[];
  spaces: Space[];
  hubUrl: string;
  token: string;
  spec: ProtocolSpec | null;
  events: ProtocolEventItem[];
  showRawCodes: boolean;
  onCreateFlow: (edge: FlowEdge) => Promise<void>;
  onDeleteFlow: (flowId: string) => Promise<void>;
  onSaveConnection: (hubUrl: string, token: string) => Promise<void>;
  onDisconnectLive?: () => void;
  scheduledTasks?: ScheduledTask[];
  onCreateSchedule?: (body: CreateScheduledTaskBody) => Promise<void>;
  onPatchSchedule?: (
    taskId: string,
    body: { enabled?: boolean; delay_sec?: number; repeat_interval_sec?: number; content?: string },
  ) => Promise<void>;
  onCancelSchedule?: (taskId: string) => Promise<void>;
  floorplan?: FloorplanDocument;
  extSyncStatus?: 'local' | 'saving' | 'synced' | 'error';
  extDocVersion?: number;
  extLastSavedAt?: number | null;
  onForceSaveFloorplan?: () => Promise<void>;
  onReloadFloorplanFromEngine?: () => Promise<void>;
  worldGuardrails?: WorldGuardrailsSnapshot | null;
  onToggleAutonomyPaused?: (paused: boolean) => Promise<void>;
  onToggleRequireIndependentVerify?: (required: boolean) => Promise<void>;
  onSaveDailyCostLimits?: (softUsd: number, hardUsd: number) => Promise<void>;
  onRefreshGuardrails?: () => Promise<void>;
  onSetNodeBudgetOverride?: (nodeId: string, bypassed: boolean) => Promise<void>;
  worldWebhooks?: WorldWebhookEndpoint[];
  onSaveWebhooks?: (webhooks: WorldWebhookEndpoint[]) => Promise<void>;
  onTestWebhooks?: () => Promise<{
    ok: boolean;
    count: number;
    results: Array<{ label: string; ok: boolean; status?: number; latency_ms: number; error?: string }>;
  } | null>;
  activeWorldSkinId?: WorldSkinId;
  onChangeWorldSkin?: (skinId: WorldSkinId) => Promise<void>;
  onTickWorldLaws?: () => Promise<void>;
  perspectiveMode?: HumanPerspectiveMode;
  participantName?: string;
  onChangePerspective?: (mode: HumanPerspectiveMode, name: string) => void;
}

function detectTokenRoleLabel(rawToken: string): string {
  const t = rawToken.trim();
  if (!t) return '未配置令牌';
  if (t.startsWith('kha_')) return 'Admin 管理员';
  if (t.startsWith('khc_')) return 'Client 访客';
  if (t.startsWith('khn_')) return 'Node 节点（请改用 Admin/Client）';
  return '自定义 Bearer Token';
}

export function FlowsView({
  mode,
  liveOnly = false,
  wsConnected = false,
  initialTab = 'connect',
  flows,
  nodes,
  spaces,
  hubUrl,
  token,
  spec,
  events,
  showRawCodes,
  onCreateFlow,
  onDeleteFlow,
  onSaveConnection,
  onDisconnectLive,
  scheduledTasks = [],
  onCreateSchedule,
  onPatchSchedule,
  onCancelSchedule,
  floorplan,
  extSyncStatus = 'local',
  extDocVersion = 1,
  extLastSavedAt = null,
  onForceSaveFloorplan,
  onReloadFloorplanFromEngine,
  worldGuardrails = null,
  onToggleAutonomyPaused,
  onToggleRequireIndependentVerify,
  onSaveDailyCostLimits,
  onRefreshGuardrails,
  onSetNodeBudgetOverride,
  worldWebhooks = [],
  onSaveWebhooks,
  onTestWebhooks,
  activeWorldSkinId = 'khora-studio-building',
  onChangeWorldSkin,
  onTickWorldLaws,
  perspectiveMode = 'observer',
  participantName = '研究员',
  onChangePerspective,
}: FlowsViewProps) {
  const [subTab, setSubTab] = useState<SettingsSubTab>(initialTab);
  useEffect(() => {
    setSubTab(initialTab);
  }, [initialTab]);

  // Flow creator form
  const [flowSpaceId, setFlowSpaceId] = useState(
    spaces[1]?.space_id ?? spaces[0]?.space_id ?? 'sp_global',
  );
  const [fromNode, setFromNode] = useState(nodes[0]?.node_id ?? '');
  const [toNode, setToNode] = useState(nodes[1]?.node_id ?? nodes[0]?.node_id ?? '');
  const [triggerStatus, setTriggerStatus] = useState(0);

  // Connection form
  const [editUrl, setEditUrl] = useState(hubUrl);
  const [editToken, setEditToken] = useState(token);
  const [connecting, setConnecting] = useState(false);
  const [expandedEventId, setExpandedEventId] = useState<string | null>(null);
  const [showFloorplanJson, setShowFloorplanJson] = useState(false);
  const [whLabel, setWhLabel] = useState('');
  const [whUrl, setWhUrl] = useState('');
  const [whFormat, setWhFormat] = useState<'feishu' | 'dingtalk' | 'slack' | 'telegram' | 'generic'>('feishu');
  const [whSecret, setWhSecret] = useState('');
  const [whEvents, setWhEvents] = useState<string[]>([
    'approval_pending',
    'agent_notify_human',
    'handoff_loop_reminder',
    'goal_completed',
    'goal_failed',
    'budget_warning',
    'budget_hard_cap',
    'node_alert',
    'node_online',
    'node_upgrade_available',
    'node_upgrade_completed',
    'node_upgrade_failed',
  ]);
  const [fleetManifest, setFleetManifest] = useState<AdapterManifestView | null>(null);
  const [fleetBusy, setFleetBusy] = useState(false);
  const [fleetMsg, setFleetMsg] = useState<string | null>(null);
  const [fleetMsgOk, setFleetMsgOk] = useState(true);
  const [editingPolicyNodeId, setEditingPolicyNodeId] = useState<string | null>(null);
  const [policyUpgradeMode, setPolicyUpgradeMode] = useState<UpgradePolicy>('idle_auto');
  const [policySourceFallback, setPolicySourceFallback] = useState(true);
  const [policySyncMode, setPolicySyncMode] = useState<string>('');
  const [policySyncInterval, setPolicySyncInterval] = useState<string>('300');
  const [policyIncludeGlobal, setPolicyIncludeGlobal] = useState<string>('default');
  const [policyPathsText, setPolicyPathsText] = useState<string>('');
  const [pubMode, setPubMode] = useState<'binary' | 'source'>('binary');
  const [pubVersion, setPubVersion] = useState('');
  const [pubTarget, setPubTarget] = useState('x86_64-pc-windows-msvc');
  const [pubCommit, setPubCommit] = useState('');
  const [pubNotes, setPubNotes] = useState('');
  const [pubAutoDispatch, setPubAutoDispatch] = useState(true);
  const [pubFile, setPubFile] = useState<File | null>(null);

  // Generic System One (JEV) Decision Engine state
  const [jevCfg, setJevCfg] = useState<DecisionConfigView | null>(null);
  const [jevEnabled, setJevEnabled] = useState(false);
  const [jevEndpoint, setJevEndpoint] = useState(
    'https://dashscope.aliyuncs.com/compatible-mode/v1/systemone',
  );
  const [jevModel, setJevModel] = useState('decision-model');
  const [jevApiKey, setJevApiKey] = useState('');
  const [jevTimeoutMs, setJevTimeoutMs] = useState('2500');
  const [jevMinConf, setJevMinConf] = useState('0.55');
  const [jevInboundRouting, setJevInboundRouting] = useState(true);
  const [jevHandoffSup, setJevHandoffSup] = useState(true);
  const [jevApprovalTriage, setJevApprovalTriage] = useState(true);
  const [jevSubtaskMatch, setJevSubtaskMatch] = useState(true);
  const [jevMemAdmission, setJevMemAdmission] = useState(true);
  const [jevApprovalMode, setJevApprovalMode] = useState<ApprovalAutoMode>('advisory_only');
  const [jevAudit, setJevAudit] = useState<DecisionAuditEntry[]>([]);
  const [jevBusy, setJevBusy] = useState(false);
  const [jevMsg, setJevMsg] = useState<string | null>(null);
  const [jevMsgOk, setJevMsgOk] = useState(true);

  const refreshJevState = async () => {
    if (mode !== 'live' || !hubUrl || !token) return;
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const [cfg, audit] = await Promise.all([
        client.getWorldDecisionConfig(),
        client.getWorldDecisionAudit(),
      ]);
      setJevCfg(cfg);
      setJevEnabled(cfg.enabled);
      setJevEndpoint(cfg.endpoint_url || '');
      setJevModel(cfg.model || 'decision-model');
      setJevTimeoutMs(String(cfg.timeout_ms || 2500));
      setJevMinConf(String(cfg.min_confidence ?? 0.55));
      setJevInboundRouting(cfg.enable_inbound_routing);
      setJevHandoffSup(cfg.enable_handoff_supervision);
      setJevApprovalTriage(cfg.enable_approval_triage);
      setJevSubtaskMatch(cfg.enable_subtask_matching ?? true);
      setJevMemAdmission(cfg.enable_memory_admission ?? true);
      setJevApprovalMode(cfg.approval_auto_mode || 'advisory_only');
      setJevAudit(audit.entries || []);
    } catch {
      // ignore on older hubs
    }
  };

  useEffect(() => {
    if (mode !== 'live' || !hubUrl || !token) return;
    void refreshJevState();
  }, [mode, hubUrl, token]);

  const refreshFleetManifest = async () => {
    if (mode !== 'live' || !hubUrl || !token) return;
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const manifest = await client.getAdapterReleaseManifest();
      setFleetManifest(manifest);
    } catch {
      // ignore on older hubs
    }
  };

  useEffect(() => {
    if (mode !== 'live' || !hubUrl || !token) return;
    void refreshFleetManifest();
  }, [mode, hubUrl, token]);

  const openNodePolicyEditor = (item: NodeFleetReleaseView) => {
    setEditingPolicyNodeId(item.node_id);
    setPolicyUpgradeMode(item.policy.upgrade_policy || 'idle_auto');
    setPolicySourceFallback(item.policy.allow_source_build_fallback !== false);
    setPolicySyncMode(
      item.policy.sync_mode === null || item.policy.sync_mode === undefined
        ? ''
        : String(item.policy.sync_mode),
    );
    setPolicySyncInterval(
      item.policy.sync_interval_sec === null || item.policy.sync_interval_sec === undefined
        ? ''
        : String(item.policy.sync_interval_sec),
    );
    setPolicyIncludeGlobal(
      item.policy.include_global === null || item.policy.include_global === undefined
        ? 'default'
        : item.policy.include_global
          ? 'true'
          : 'false',
    );
    setPolicyPathsText((item.policy.private_memory_paths || []).join('\n'));
  };
  const [costSoftInput, setCostSoftInput] = useState<string>('');
  const [costHardInput, setCostHardInput] = useState<string>('');
  const [costSaving, setCostSaving] = useState<boolean>(false);

  useEffect(() => {
    if (!worldGuardrails) return;
    setCostSoftInput(
      worldGuardrails.daily_cost_soft_usd && worldGuardrails.daily_cost_soft_usd > 0
        ? String(worldGuardrails.daily_cost_soft_usd)
        : '',
    );
    setCostHardInput(
      worldGuardrails.daily_cost_hard_usd && worldGuardrails.daily_cost_hard_usd > 0
        ? String(worldGuardrails.daily_cost_hard_usd)
        : '',
    );
  }, [worldGuardrails?.daily_cost_soft_usd, worldGuardrails?.daily_cost_hard_usd]);
  const [whBusy, setWhBusy] = useState(false);
  const [whTestMsg, setWhTestMsg] = useState<string | null>(null);
  const [whTestOk, setWhTestOk] = useState<boolean>(true);
  const [channelProviders, setChannelProviders] = useState<ChannelProviderMeta[]>([]);
  const [channelStatuses, setChannelStatuses] = useState<Record<string, ChannelRuntimeMeta>>({});
  const [channelDetails, setChannelDetails] = useState<Record<string, ChannelBidirectionalDraft | null>>({});
  const [liveChannels, setLiveChannels] = useState<WorldWebhookEndpoint[]>([]);
  const [channelsLoaded, setChannelsLoaded] = useState(false);
  const [editingBiChannelId, setEditingBiChannelId] = useState<string | null>(null);
  const [editOutUrl, setEditOutUrl] = useState('');
  const [editOutSecret, setEditOutSecret] = useState('');
  const [biEnabled, setBiEnabled] = useState(false);
  const [biClientId, setBiClientId] = useState('');
  const [biClientSecret, setBiClientSecret] = useState('');
  const [biHasSecret, setBiHasSecret] = useState(false);
  const [biVerifyToken, setBiVerifyToken] = useState('');
  const [biAllowedSenders, setBiAllowedSenders] = useState('');
  const [biStreamingEnabled, setBiStreamingEnabled] = useState(true);
  const [biCardTemplateId, setBiCardTemplateId] = useState('');
  const [newBiEnabled, setNewBiEnabled] = useState(false);
  const [newBiClientId, setNewBiClientId] = useState('');
  const [newBiClientSecret, setNewBiClientSecret] = useState('');
  const [newBiVerifyToken, setNewBiVerifyToken] = useState('');
  const [newBiAllowedSenders, setNewBiAllowedSenders] = useState('');

  const refreshChannelRegistry = () => {
    if (mode !== 'live' || !hubUrl || !token) return Promise.resolve();
    const client = new KhoraRestClient(hubUrl, token);
    return client
      .getWorldChannels()
      .then((res) => {
        setChannelProviders(res.providers || []);
        setChannelStatuses(res.statuses || {});
        const loaded: WorldWebhookEndpoint[] = (res.channels || []).map((ch) => ({
          id: ch.id,
          label: ch.label,
          url: ch.url || '',
          format: ch.format,
          events: ch.events || [],
          enabled: ch.enabled,
          secret: ch.secret,
          bidirectional: ch.bidirectional ?? null,
        }));
        setLiveChannels(loaded);
        setChannelsLoaded(true);
        const map: Record<string, ChannelBidirectionalDraft | null> = {};
        for (const ch of loaded) {
          map[ch.id] = ch.bidirectional ?? null;
        }
        setChannelDetails(map);
      })
      .catch(() => {
        // non-fatal
      });
  };

  useEffect(() => {
    void refreshChannelRegistry();
  }, [mode, hubUrl, token, worldWebhooks.length]);

  // Auto-poll channel statuses every 2.5s while any enabled bidirectional channel is mid-handshake.
  const hasConnectingChannel = Object.values(channelStatuses).some(
    (st) => st.enabled && !st.connected && (st.state === 'connecting' || st.state === 'reconnecting'),
  );
  useEffect(() => {
    if (!hasConnectingChannel || mode !== 'live' || !hubUrl || !token) return;
    const timer = window.setInterval(() => {
      void refreshChannelRegistry();
    }, 2500);
    return () => window.clearInterval(timer);
  }, [hasConnectingChannel, mode, hubUrl, token]);

  const displayedChannels = channelsLoaded ? liveChannels : worldWebhooks;

  const openBidirectionalEditor = (ep: WorldWebhookEndpoint) => {
    if (editingBiChannelId === ep.id) {
      setEditingBiChannelId(null);
      return;
    }
    const cur = channelDetails[ep.id] ?? ep.bidirectional ?? null;
    setEditingBiChannelId(ep.id);
    setEditOutUrl(ep.url || '');
    setEditOutSecret('');
    setBiEnabled(Boolean(cur?.enabled));
    setBiClientId(cur?.client_id || '');
    setBiClientSecret('');
    setBiHasSecret(Boolean(cur?.has_client_secret));
    setBiVerifyToken(cur?.verification_token || '');
    setBiAllowedSenders((cur?.allowed_sender_ids || []).join(', '));
    setBiStreamingEnabled(cur?.streaming_enabled ?? true);
    setBiCardTemplateId(cur?.card_template_id || '');
  };
  const [desktopNotifyOn, setDesktopNotifyOn] = useState<boolean>(
    () =>
      typeof window !== 'undefined' &&
      localStorage.getItem('khora_desktop_notify_v1') === '1' &&
      'Notification' in window &&
      Notification.permission === 'granted',
  );

  const WEBHOOK_EVENT_OPTIONS: Array<{ id: string; label: string }> = [
    { id: 'approval_pending', label: '🛡️ 审批等待' },
    { id: 'agent_notify_human', label: '🙋 Agent 主动呼叫' },
    { id: 'handoff_loop_reminder', label: '🔄 高频往返提醒' },
    { id: 'goal_completed', label: '✅ 目标完成' },
    { id: 'goal_failed', label: '❌ 目标失败' },
    { id: 'budget_warning', label: '💰 日花费软提醒' },
    { id: 'budget_hard_cap', label: '🛑 日花费硬暂停' },
    { id: 'node_alert', label: '⚠️ 节点掉线/熔断' },
    { id: 'node_online', label: '🟢 节点上线恢复' },
    { id: 'node_upgrade_available', label: '⬆️ 节点有新版本' },
    { id: 'node_upgrade_completed', label: '✅ 节点升级成功' },
    { id: 'node_upgrade_failed', label: '⚠️ 节点升级异常/回滚' },
  ];

  const handleToggleDesktopNotify = async () => {
    if (typeof window === 'undefined' || !('Notification' in window)) {
      setWhTestMsg('当前浏览器不支持系统桌面通知');
      return;
    }
    if (desktopNotifyOn) {
      localStorage.setItem('khora_desktop_notify_v1', '0');
      setDesktopNotifyOn(false);
      return;
    }
    const perm =
      Notification.permission === 'granted'
        ? 'granted'
        : await Notification.requestPermission();
    if (perm === 'granted') {
      localStorage.setItem('khora_desktop_notify_v1', '1');
      setDesktopNotifyOn(true);
      new Notification('Khora · 人类感知提醒已开启', {
        body: '当 Agent 主动呼叫、请求审批或高频往返时将弹出桌面提醒',
      });
    } else {
      setWhTestMsg('浏览器未授予桌面通知权限，请在地址栏权限中允许通知');
    }
  };

  useEffect(() => {
    setEditUrl(hubUrl);
  }, [hubUrl]);

  useEffect(() => {
    setEditToken(token);
  }, [token]);

  // Scheduled task form (World Clock)
  const [schedSpaceId, setSchedSpaceId] = useState(
    spaces[1]?.space_id ?? spaces[0]?.space_id ?? 'sp_global',
  );
  const [schedOwner, setSchedOwner] = useState(nodes[0]?.node_id ?? '');
  const [schedDelaySec, setSchedDelaySec] = useState(60);
  const [schedRepeatSec, setSchedRepeatSec] = useState(0);
  const [schedContent, setSchedContent] = useState('');
  const [creatingSched, setCreatingSched] = useState(false);

  const handleCreateSchedule = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!onCreateSchedule || !schedOwner || !schedContent.trim()) return;
    setCreatingSched(true);
    try {
      await onCreateSchedule({
        space_id: schedSpaceId,
        owner_node_id: schedOwner,
        content: schedContent.trim(),
        delay_sec: Math.max(0, Number(schedDelaySec) || 0),
        repeat_interval_sec: Math.max(0, Number(schedRepeatSec) || 0),
      });
      setSchedContent('');
    } finally {
      setCreatingSched(false);
    }
  };

  const handleAddFlow = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!fromNode || !toNode || fromNode === toNode) return;
    await onCreateFlow({
      flow_id: `flow_${Date.now().toString(36)}`,
      space_id: flowSpaceId,
      from_node_id: fromNode,
      to_node_id: toNode,
      trigger_status_code: Number(triggerStatus) || 0,
      enabled: true,
    });
  };

  const handleReconnect = async (e: React.FormEvent) => {
    e.preventDefault();
    setConnecting(true);
    try {
      await onSaveConnection(editUrl, editToken);
    } finally {
      setConnecting(false);
    }
  };

  const isLiveConnected = mode === 'live' && Boolean(spec) && Boolean(token.trim());
  const statusBannerTone =
    mode === 'demo'
      ? 'tone-blue'
      : isLiveConnected && wsConnected
        ? 'tone-emerald'
        : isLiveConnected
          ? 'tone-amber'
          : 'tone-rose';

  const statusHeadline =
    mode === 'demo'
      ? '本地开发沙箱（离线模拟数据，不连真引擎）'
      : isLiveConnected && wsConnected
        ? '已直连真实引擎 · WebSocket 实时在线'
        : isLiveConnected
          ? '已直连真实引擎 · WebSocket 正在重连'
          : '尚未连接真实引擎 · 请填写访问令牌';

  const onlineNodeCount = nodes.filter(
    (n) => n.lifecycle_state !== 1 && n.lifecycle_state !== 6,
  ).length;

  return (
    <div className="page-stack">
      {/* Unmistakable Top Environment Status Banner */}
      <section className={`settings-status-banner ${statusBannerTone}`}>
        <div className="settings-status-top">
          <div className="settings-status-title">
            <span className={`ws-led ${isLiveConnected && wsConnected ? 'online' : ''}`} />
            <span>{statusHeadline}</span>
          </div>
          <span className={`badge ${statusBannerTone}`}>
            {mode === 'live' ? (liveOnly ? '云端直连' : '直连模式') : '本地沙箱'}
          </span>
        </div>
        <div className="settings-status-meta mono">
          <span>引擎：{hubUrl || '未配置'}</span>
          <span>·</span>
          <span>身份：{detectTokenRoleLabel(token)}</span>
          <span>·</span>
          <span>
            员工：{onlineNodeCount}/{nodes.length} 在线
          </span>
        </div>
      </section>

      {/* Spacious 2-Column Settings Studio (Left Navigation Sidebar + Right Content Canvas) */}
      <div
        style={{
          display: 'flex',
          gap: 16,
          alignItems: 'flex-start',
          flexWrap: 'wrap',
        }}
      >
        <nav
          role="tablist"
          aria-label="设置与自动化分类"
          style={{
            width: 196,
            flexShrink: 0,
            position: 'sticky',
            top: 4,
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
            padding: '10px 8px',
            borderRadius: 12,
            background: 'var(--bg-surface-subtle)',
            border: '1px solid var(--border-subtle)',
          }}
        >
          {[
            {
              group: '基础与安全',
              items: [
                { key: 'connect' as SettingsSubTab, label: '🔌 连接与外观', desc: 'Hub 地址与场景' },
                { key: 'channels' as SettingsSubTab, label: '🛡️ 护栏与通知', desc: '预算与钉钉/飞书' },
                { key: 'storage' as SettingsSubTab, label: '💾 存储与清理', desc: '留存策略与压缩' },
              ],
            },
            {
              group: '智能与开放',
              items: [
                { key: 'decision' as SettingsSubTab, label: '🧠 决策大脑 (JEV)', desc: 'System One 路由' },
                { key: 'access' as SettingsSubTab, label: '🌐 公网与会客', desc: '只读与限时令牌' },
                { key: 'fleet' as SettingsSubTab, label: '🚀 节点升级', desc: '热配置与原子更新' },
              ],
            },
            {
              group: '自动化',
              items: [
                {
                  key: 'flows' as SettingsSubTab,
                  label: `🔀 协作接力 (${flows.length})`,
                  desc: '自动流转规则',
                },
                {
                  key: 'schedules' as SettingsSubTab,
                  label: `⏰ 定时与日志 (${scheduledTasks.length})`,
                  desc: '定时与协议流水',
                },
              ],
            },
          ].map((sec) => (
            <div key={sec.group} style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
              <div
                style={{
                  fontSize: 10.5,
                  fontWeight: 700,
                  color: 'var(--text-muted)',
                  padding: '0 8px 2px',
                  letterSpacing: '0.04em',
                }}
              >
                {sec.group}
              </div>
              {sec.items.map((item) => {
                const active = subTab === item.key;
                return (
                  <button
                    key={item.key}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => setSubTab(item.key)}
                    style={{
                      textAlign: 'left',
                      padding: '8px 10px',
                      borderRadius: 9,
                      border: active
                        ? '1px solid rgba(14,165,233,0.45)'
                        : '1px solid transparent',
                      background: active ? 'rgba(14,165,233,0.12)' : 'transparent',
                      color: active ? 'var(--text-primary)' : 'var(--text-secondary)',
                      cursor: 'pointer',
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 2,
                      transition: 'all 140ms ease',
                    }}
                  >
                    <span style={{ fontSize: 12.5, fontWeight: active ? 700 : 600 }}>
                      {item.label}
                    </span>
                    <span style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                      {item.desc}
                    </span>
                  </button>
                );
              })}
            </div>
          ))}
        </nav>

        <div
          style={{
            flex: 1,
            minWidth: 'min(320px, 100%)',
            display: 'flex',
            flexDirection: 'column',
            gap: 14,
          }}
        >

      {/* TAB: GUARDRAILS & EXTERNAL CHANNELS */}
      {subTab === 'channels' && (
        <>
          {/* Pillar 4: 7x24 Autonomy Kill-Switch & Daily Token Budget Guardrails */}
          {mode === 'live' && onToggleAutonomyPaused && (
            <section className="card">
              <div className="card-header">
                <div>
                  <div className="card-title">
                    <Activity size={15} color={worldGuardrails?.autonomy_paused ? 'var(--accent-amber)' : 'var(--accent-emerald)'} />
                    <span>7×24 自主护栏与今日 Token 预算</span>
                  </div>
                  <div className="card-subtitle">
                    一键暂停或恢复全员自主感知/反思（暂停后 0 Token 后台消耗），并按节点日预算自动硬熔断
                  </div>
                </div>
              </div>

              <div
                style={{
                  display: 'flex',
                  gap: 6,
                  alignItems: 'center',
                  flexWrap: 'wrap',
                  marginTop: 8,
                  marginBottom: 4,
                }}
              >
                {onRefreshGuardrails && (
                  <button
                    type="button"
                    className="btn btn-xs"
                    onClick={() => void onRefreshGuardrails()}
                    title="刷新实时消耗统计"
                  >
                    <RefreshCw size={11} />
                    刷新
                  </button>
                )}
                <button
                  type="button"
                  className={`btn btn-sm ${worldGuardrails?.autonomy_paused ? 'btn-emerald' : 'btn-rose'}`}
                  onClick={() => void onToggleAutonomyPaused(!worldGuardrails?.autonomy_paused)}
                >
                  {worldGuardrails?.autonomy_paused ? '▶️ 恢复自主运行' : '⏸️ 暂停全部自主感知'}
                </button>
                {onToggleRequireIndependentVerify && (
                  <button
                    type="button"
                    className={`btn btn-sm ${worldGuardrails?.require_independent_verify ? 'btn-emerald' : ''}`}
                    onClick={() =>
                      void onToggleRequireIndependentVerify(
                        !worldGuardrails?.require_independent_verify,
                      )
                    }
                    title="开启后，若子任务提交时未指定验收者，引擎将自动指派另一位独立同事进入验收，杜绝自审"
                  >
                    {worldGuardrails?.require_independent_verify
                      ? '🛡️ 独立验收守卫: 已开启'
                      : '🛡️ 独立验收守卫: 关闭'}
                  </button>
                )}
              </div>

              {onSaveDailyCostLimits && (
                <div
                  style={{
                    display: 'flex',
                    gap: 8,
                    alignItems: 'center',
                    flexWrap: 'wrap',
                    marginTop: 8,
                    padding: '8px 10px',
                    borderRadius: 10,
                    background: 'var(--bg-surface-subtle)',
                    border: '1px solid var(--border-subtle)',
                    fontSize: 12,
                  }}
                >
                  <span style={{ fontWeight: 600 }}>💰 每日美元护栏</span>
                  <label style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                    <span style={{ color: 'var(--text-muted)' }}>软提醒($)</span>
                    <input
                      type="number"
                      min="0"
                      step="1"
                      placeholder="0=关闭"
                      value={costSoftInput}
                      onChange={(e) => setCostSoftInput(e.target.value)}
                      className="input"
                      style={{ width: 84, padding: '3px 6px', fontSize: 12 }}
                    />
                  </label>
                  <label style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
                    <span style={{ color: 'var(--text-muted)' }}>硬暂停($)</span>
                    <input
                      type="number"
                      min="0"
                      step="1"
                      placeholder="0=关闭"
                      value={costHardInput}
                      onChange={(e) => setCostHardInput(e.target.value)}
                      className="input"
                      style={{ width: 84, padding: '3px 6px', fontSize: 12 }}
                    />
                  </label>
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    disabled={costSaving}
                    onClick={async () => {
                      setCostSaving(true);
                      try {
                        const s = Math.max(0, Number(costSoftInput) || 0);
                        const h = Math.max(0, Number(costHardInput) || 0);
                        await onSaveDailyCostLimits(s, h);
                      } finally {
                        setCostSaving(false);
                      }
                    }}
                  >
                    保存护栏
                  </button>
                  {typeof worldGuardrails?.total_cost_usd === 'number' && (
                    <span className="mono" style={{ marginLeft: 'auto', fontSize: 11.5, color: 'var(--text-muted)' }}>
                      今日累计: ${worldGuardrails.total_cost_usd.toFixed(4)}
                    </span>
                  )}
                </div>
              )}

              {worldGuardrails && worldGuardrails.nodes.length > 0 && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginTop: 6 }}>
                  {worldGuardrails.nodes.map((gn) => (
                    <div
                      key={gn.node_id}
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 4,
                        padding: '8px 10px',
                        borderRadius: 10,
                        background: 'var(--bg-surface-subtle)',
                        border: '1px solid var(--border-subtle)',
                      }}
                    >
                      <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontSize: 12 }}>
                        <span className="mono" style={{ fontWeight: 700 }}>
                          {gn.node_id}
                          {gn.world_perception_enabled && (
                            <span className="badge tone-cyan" style={{ marginLeft: 6, fontSize: 10 }}>
                              主动感知开
                            </span>
                          )}
                          {gn.budget_exhausted && (
                            <span className="badge tone-rose" style={{ marginLeft: 6, fontSize: 10 }}>
                              已熔断
                            </span>
                          )}
                          {!gn.budget_exhausted && gn.budget_overridden_today && (
                            <span className="badge tone-amber" style={{ marginLeft: 6, fontSize: 10 }}>
                              今日已解除熔断
                            </span>
                          )}
                        </span>
                        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                          <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                            {gn.daily_spent_tokens.toLocaleString()} / {gn.token_budget_daily > 0 ? gn.token_budget_daily.toLocaleString() : '∞'} tok ({gn.budget_pct}%)
                            {typeof gn.estimated_cost_usd === 'number' && gn.estimated_cost_usd > 0
                              ? ` · $${gn.estimated_cost_usd.toFixed(4)}`
                              : ''}
                          </span>
                          {onSetNodeBudgetOverride && gn.budget_exhausted && (
                            <button
                              type="button"
                              className="btn btn-sm btn-primary"
                              style={{ padding: '2px 7px', fontSize: 10.5 }}
                              onClick={() => void onSetNodeBudgetOverride(gn.node_id, true)}
                              title="解除今日自主派发熔断，保留已消耗计数"
                            >
                              🔓 解除熔断
                            </button>
                          )}
                          {onSetNodeBudgetOverride && gn.budget_overridden_today && (
                            <button
                              type="button"
                              className="btn btn-sm"
                              style={{ padding: '2px 7px', fontSize: 10.5 }}
                              onClick={() => void onSetNodeBudgetOverride(gn.node_id, false)}
                              title="恢复按今日预算执行熔断限制（保留计数）"
                            >
                              🔒 恢复限制
                            </button>
                          )}
                        </span>
                      </div>
                      <div style={{ display: 'flex', gap: 10, flexWrap: 'wrap', fontSize: 11, color: 'var(--text-muted)' }} className="mono">
                        <span>回合 {gn.daily_turns ?? 0}</span>
                        <span>输入 {(gn.daily_in_tokens ?? 0).toLocaleString()}</span>
                        <span>缓存 {(gn.daily_cached_tokens ?? 0).toLocaleString()}</span>
                        <span>输出 {(gn.daily_out_tokens ?? 0).toLocaleString()}</span>
                        {gn.avg_latency_ms ? <span>均耗 {(gn.avg_latency_ms / 1000).toFixed(1)}s</span> : null}
                      </div>
                      <div style={{ height: 5, borderRadius: 999, background: 'var(--bg-input)', overflow: 'hidden' }}>
                        <div
                          style={{
                            width: `${Math.min(100, gn.budget_pct)}%`,
                            height: '100%',
                            borderRadius: 999,
                            background: gn.budget_exhausted
                              ? '#e11d48'
                              : gn.budget_pct > 75
                                ? '#d97706'
                                : '#10b981',
                            transition: 'width 200ms ease',
                          }}
                        />
                      </div>
                    </div>
                  ))}
                </div>
              )}
            </section>
          )}

          {/* Human-Awareness & Outbound Webhook / IM Notification Center */}
          {mode === 'live' && onSaveWebhooks && (
            <section className="card">
              <div className="card-header">
                <div>
                  <div className="card-title">🔔 人类感知与外部通知（飞书 / 钉钉 / Slack / 桌面提醒）</div>
                  <div className="card-subtitle">
                    不盯屏也能及时获知：审批等待、Agent 主动呼叫（khora_notify_human）、高频往返提醒、目标完成与节点异常，支持飞书/钉钉/Slack 推送与桌面弹窗
                  </div>
                </div>
                <div style={{ display: 'flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className={`btn btn-xs ${desktopNotifyOn ? 'btn-emerald' : ''}`}
                    onClick={() => void handleToggleDesktopNotify()}
                    title="开启浏览器原生桌面通知弹窗，标签页在后台也能收到提醒"
                  >
                    {desktopNotifyOn ? '🖥️ 桌面提醒: 已开启' : '🖥️ 开启桌面提醒'}
                  </button>
                  <span className="badge tone-neutral mono">{displayedChannels.length} 个渠道</span>
                  {onTestWebhooks && displayedChannels.some((w) => w.enabled) && (
                    <button
                      type="button"
                      className="btn btn-xs btn-primary"
                      disabled={whBusy}
                      onClick={() => {
                        setWhBusy(true);
                        setWhTestMsg(null);
                        void onTestWebhooks()
                          .then((res) => {
                            if (!res) return;
                            if (res.count === 0) {
                              setWhTestOk(false);
                              setWhTestMsg('当前没有已启用的通知渠道可测试');
                              return;
                            }
                            const okCount = res.results.filter((r) => r.ok).length;
                            setWhTestOk(res.ok && okCount > 0);
                            const formatErr = (err?: string) => {
                              if (!err) return '失败';
                              if (err.startsWith('no_chat_target_yet')) {
                                return '尚未绑定推送目标（请先在钉钉里给机器人发一句 /status 即可自动记住该会话，或点「⚙️ 编辑」补填 Webhook URL）';
                              }
                              if (err === 'no_outbound_webhook_url') {
                                return '未配置出站 Webhook URL';
                              }
                              return err;
                            };
                            setWhTestMsg(
                              `已测试 ${res.count} 个渠道：${okCount} 成功（${res.results
                                .map((r) => `${r.label}: ${r.ok ? `${r.status} OK (${r.latency_ms}ms)` : formatErr(r.error)}`)
                                .join(' · ')}）`,
                            );
                          })
                          .finally(() => setWhBusy(false));
                      }}
                    >
                      ⚡ 发送测试推送
                    </button>
                  )}
                </div>
              </div>

              {whTestMsg && (
                <div
                  className="mono"
                  style={{
                    fontSize: 11.5,
                    padding: '6px 10px',
                    borderRadius: 8,
                    marginBottom: 8,
                    background: whTestOk ? 'rgba(16, 185, 129, 0.1)' : 'rgba(244, 63, 94, 0.1)',
                    border: whTestOk
                      ? '1px solid rgba(16, 185, 129, 0.35)'
                      : '1px solid rgba(244, 63, 94, 0.35)',
                    color: whTestOk ? 'var(--text-primary)' : 'var(--accent-rose, #e11d48)',
                    overflowWrap: 'anywhere',
                    wordBreak: 'break-word',
                  }}
                >
                  {whTestMsg}
                </div>
              )}

              {displayedChannels.length > 0 && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 10 }}>
                  {displayedChannels.map((ep) => {
                    const provider = channelProviders.find(
                      (p) => p.id.toLowerCase() === (ep.format || '').toLowerCase(),
                    );
                    const chStatus = channelStatuses[ep.id];
                    const biSaved = channelDetails[ep.id] ?? ep.bidirectional ?? null;
                    const supportsBi = Boolean(provider?.supports_bidirectional);
                    const isEditingBi = editingBiChannelId === ep.id;
                    return (
                      <div
                        key={ep.id}
                        style={{
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 8,
                          padding: '8px 10px',
                          borderRadius: 10,
                          background: 'var(--bg-surface-subtle)',
                          border: '1px solid var(--border-subtle)',
                        }}
                      >
                        <div
                          style={{
                            display: 'flex',
                            justifyContent: 'space-between',
                            alignItems: 'center',
                            gap: 8,
                            flexWrap: 'wrap',
                          }}
                        >
                          <div style={{ display: 'flex', flexDirection: 'column', gap: 4, minWidth: 0, flex: '1 1 200px' }}>
                            <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                              <span className={`badge ${ep.enabled ? 'tone-emerald' : 'tone-neutral'} mono`} style={{ fontSize: 10 }}>
                                {ep.format}
                              </span>
                              <strong style={{ fontSize: 12.5 }}>{ep.label}</strong>
                              {supportsBi && (
                                <span
                                  className={`badge mono ${
                                    chStatus?.connected
                                      ? 'tone-emerald'
                                      : biSaved?.enabled
                                        ? 'tone-amber'
                                        : 'tone-neutral'
                                  }`}
                                  style={{ fontSize: 10 }}
                                  title={chStatus?.last_error || undefined}
                                >
                                  {chStatus?.connected
                                    ? chStatus.state === 'ready_webhook'
                                      ? `🟣 双向回调就绪 (${chStatus.messages_handled} 条)`
                                      : `🟢 双向已连接 (${chStatus.messages_handled} 条)`
                                    : biSaved?.enabled
                                      ? `🟡 ${chStatus?.state || 'connecting'}`
                                      : '仅出站'}
                                </span>
                              )}
                              {ep.url?.trim() && (
                                <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)', wordBreak: 'break-all' }}>
                                  {ep.url}
                                </span>
                              )}
                              {!ep.url?.trim() && (
                                <span
                                  className={`badge mono ${biSaved?.last_chat_target ? 'tone-emerald' : 'tone-cyan'}`}
                                  style={{ fontSize: 10 }}
                                >
                                  {biSaved?.last_chat_target
                                    ? `📤 已绑定主动推送 (${biSaved.last_chat_type === 'group' ? '群聊' : '私聊'})`
                                    : '💬 先在钉钉发 /status 绑定推送目标'}
                                </span>
                              )}
                            </div>
                            {Array.isArray(ep.events) && ep.events.length > 0 && (
                              <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap' }}>
                                {ep.events.map((ev) => (
                                  <span key={ev} className="badge tone-neutral mono" style={{ fontSize: 9.5 }}>
                                    {ev}
                                  </span>
                                ))}
                              </div>
                            )}
                            {chStatus?.last_error && (
                              <div className="mono" style={{ fontSize: 10.5, color: 'var(--accent-rose, #e11d48)' }}>
                                双向通道错误：{chStatus.last_error}
                              </div>
                            )}
                          </div>
                          <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                            <button
                              type="button"
                              className={`btn btn-xs ${isEditingBi ? 'btn-primary' : ''}`}
                              disabled={whBusy}
                              onClick={() => openBidirectionalEditor(ep)}
                            >
                              {supportsBi ? '⚙️ 编辑 / 双向' : '⚙️ 编辑'}
                            </button>
                            <button
                              type="button"
                              className="btn btn-xs"
                              disabled={whBusy}
                              onClick={() => {
                                setWhBusy(true);
                                const next = displayedChannels.map((w) =>
                                  w.id === ep.id ? { ...w, enabled: !w.enabled } : w,
                                );
                                void onSaveWebhooks(next)
                                  .then(() => refreshChannelRegistry())
                                  .finally(() => setWhBusy(false));
                              }}
                            >
                              {ep.enabled ? '停用' : '启用'}
                            </button>
                            <button
                              type="button"
                              className="btn btn-xs btn-rose"
                              disabled={whBusy}
                              onClick={() => {
                                setWhBusy(true);
                                const next = displayedChannels.filter((w) => w.id !== ep.id);
                                void onSaveWebhooks(next)
                                  .then(() => refreshChannelRegistry())
                                  .finally(() => setWhBusy(false));
                              }}
                            >
                              删除
                            </button>
                          </div>
                        </div>

                        {isEditingBi && (
                          <div
                            style={{
                              padding: 10,
                              borderRadius: 8,
                              background: 'var(--bg-surface)',
                              border: '1px solid var(--border-subtle)',
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 8,
                            }}
                          >
                            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', fontSize: 11.5 }}>
                              <strong>
                                ⚙️ {ep.format} 渠道配置{provider?.supports_bidirectional ? <>（双向模式：<span className="mono">{provider.bidirectional_transport}</span>）</> : ''}
                              </strong>
                              <button
                                type="button"
                                className="btn btn-xs"
                                onClick={() => void refreshChannelRegistry()}
                              >
                                <RefreshCw size={10} /> 刷新状态
                              </button>
                            </div>
                            <div style={{ display: 'grid', gridTemplateColumns: '2fr 1fr', gap: 8 }}>
                              <label className="field">
                                <span>出站 Webhook URL（可选，留空为纯双向通道）</span>
                                <input
                                  className="input mono"
                                  value={editOutUrl}
                                  onChange={(e) => setEditOutUrl(e.target.value)}
                                  placeholder="选填：https://oapi.dingtalk.com/robot/send?..."
                                />
                              </label>
                              <label className="field">
                                <span>出站加签 Secret（留空保持不变）</span>
                                <input
                                  type="password"
                                  className="input mono"
                                  value={editOutSecret}
                                  onChange={(e) => setEditOutSecret(e.target.value)}
                                  placeholder={ep.secret ? '已保存，留空不变' : '可选 SEC...'}
                                />
                              </label>
                            </div>
                            {provider?.supports_bidirectional && (
                              <>
                                {(provider.bidirectional_transport === 'event_webhook' ||
                                  provider.bidirectional_transport === 'inbound_api') && (
                                  <div className="mono" style={{ fontSize: 11, color: 'var(--text-secondary)', wordBreak: 'break-all' }}>
                                    入站回调地址：{hubUrl.replace(/\/$/, '')}/v1/world/channels/{ep.id}/webhook
                                  </div>
                                )}
                                <label className="checkbox-row" style={{ fontSize: 12, display: 'flex', alignItems: 'center', gap: 6 }}>
                                  <input
                                    type="checkbox"
                                    checked={biEnabled}
                                    onChange={(e) => setBiEnabled(e.target.checked)}
                                  />
                                  <span>启用此渠道的双向指令与对话（支持 `/status`、`/pause`、`/resume`、`/wake`、`/goal`、`@节点名 消息`；未指定节点时交由引擎/监督模型自动路由）</span>
                                </label>
                                {(provider.client_id_hint || provider.client_secret_hint) && (
                                  <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                                    <label className="field">
                                      <span>{provider.client_id_hint || 'Client ID'}</span>
                                      <input
                                        className="input mono"
                                        value={biClientId}
                                        onChange={(e) => setBiClientId(e.target.value)}
                                        placeholder={provider.client_id_hint || 'Client ID'}
                                      />
                                    </label>
                                    <label className="field">
                                      <span>
                                        {provider.client_secret_hint || 'Client Secret'}
                                        {biHasSecret ? ' · 已保存' : ''}
                                      </span>
                                      <input
                                        type="password"
                                        className="input mono"
                                        value={biClientSecret}
                                        onChange={(e) => setBiClientSecret(e.target.value)}
                                        placeholder={biHasSecret ? '留空保持已保存密钥不变' : '填写应用密钥'}
                                      />
                                    </label>
                                  </div>
                                )}
                                {provider.verification_token_hint && (
                                  <label className="field">
                                    <span>{provider.verification_token_hint}</span>
                                    <input
                                      className="input mono"
                                      value={biVerifyToken}
                                      onChange={(e) => setBiVerifyToken(e.target.value)}
                                      placeholder="可选校验 Token，留空保持不变或不校验"
                                    />
                                  </label>
                                )}
                                <label className="field">
                                  <span>允许发送者 ID 白名单（可选，逗号分隔，留空允许群内成员）</span>
                                  <input
                                    className="input mono"
                                    value={biAllowedSenders}
                                    onChange={(e) => setBiAllowedSenders(e.target.value)}
                                    placeholder="留空不限，或填 user1, user2"
                                  />
                                </label>
                                {provider.supports_streaming && (
                                  <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                                    <label
                                      style={{
                                        display: 'flex',
                                        alignItems: 'center',
                                        gap: 8,
                                        fontSize: 12,
                                        cursor: 'pointer',
                                      }}
                                    >
                                      <input
                                        type="checkbox"
                                        checked={biStreamingEnabled}
                                        onChange={(e) => setBiStreamingEnabled(e.target.checked)}
                                      />
                                      <span>
                                        启用实时流式输出与即时状态确认（支持原生流式卡片的渠道自动原地刷新，否则自动降级为秒回状态确认）
                                      </span>
                                    </label>
                                    {provider.card_template_hint && (
                                      <label className="field">
                                        <span>流式卡片模板 ID（可选，留空使用默认模板）</span>
                                        <input
                                          className="input mono"
                                          value={biCardTemplateId}
                                          onChange={(e) => setBiCardTemplateId(e.target.value)}
                                          placeholder={provider.card_template_hint}
                                        />
                                      </label>
                                    )}
                                  </div>
                                )}
                              </>
                            )}
                            <div style={{ display: 'flex', gap: 8 }}>
                              <button
                                type="button"
                                className="btn btn-sm btn-primary"
                                disabled={whBusy}
                                onClick={() => {
                                  setWhBusy(true);
                                  const client = new KhoraRestClient(hubUrl, token);
                                  const allowed = biAllowedSenders
                                    .split(',')
                                    .map((s) => s.trim())
                                    .filter(Boolean);
                                  const trimmedUrl = editOutUrl.trim();
                                  const nextChannels = displayedChannels.map((w) => {
                                    const existingBi = channelDetails[w.id] ?? w.bidirectional ?? null;
                                    if (w.id !== ep.id) {
                                      return { ...w, bidirectional: existingBi };
                                    }
                                    return {
                                      ...w,
                                      url: trimmedUrl,
                                      secret: editOutSecret.trim() || w.secret,
                                      events: trimmedUrl
                                        ? w.events.length > 0
                                          ? w.events
                                          : ['approval_pending', 'agent_notify_human', 'handoff_loop_reminder', 'goal_completed', 'goal_failed', 'budget_warning', 'budget_hard_cap', 'node_alert', 'node_online']
                                        : [],
                                      bidirectional: provider?.supports_bidirectional
                                        ? {
                                            enabled: biEnabled,
                                            client_id: biClientId.trim(),
                                            client_secret: biClientSecret.trim() || undefined,
                                            verification_token: biVerifyToken.trim() || null,
                                            allowed_sender_ids: allowed,
                                            streaming_enabled: biStreamingEnabled,
                                            card_template_id: biCardTemplateId.trim() || null,
                                          }
                                        : existingBi,
                                    };
                                  });
                                  void client
                                    .putWorldChannels({ channels: nextChannels })
                                    .then((res) => {
                                      setChannelProviders(res.providers || []);
                                      setChannelStatuses(res.statuses || {});
                                      const loaded: WorldWebhookEndpoint[] = (res.channels || []).map((ch) => ({
                                        id: ch.id,
                                        label: ch.label,
                                        url: ch.url || '',
                                        format: ch.format,
                                        events: ch.events || [],
                                        enabled: ch.enabled,
                                        secret: ch.secret,
                                        bidirectional: ch.bidirectional ?? null,
                                      }));
                                      setLiveChannels(loaded);
                                      setChannelsLoaded(true);
                                      const map: Record<string, ChannelBidirectionalDraft | null> = {};
                                      for (const ch of loaded) {
                                        map[ch.id] = ch.bidirectional ?? null;
                                      }
                                      setChannelDetails(map);
                                      setBiHasSecret(Boolean(map[ep.id]?.has_client_secret));
                                      setBiClientSecret('');
                                      setEditOutSecret('');
                                      setWhTestOk(true);
                                      setWhTestMsg(`✅ 渠道「${ep.label}」配置已保存并热重载`);
                                      window.setTimeout(() => void refreshChannelRegistry(), 2000);
                                    })
                                    .catch((err) => {
                                      setWhTestOk(false);
                                      setWhTestMsg(
                                        err instanceof Error ? `保存失败：${err.message}` : '保存失败',
                                      );
                                    })
                                    .finally(() => setWhBusy(false));
                                }}
                              >
                                <Save size={12} />
                                保存并热重载该渠道
                              </button>
                              <button
                                type="button"
                                className="btn btn-sm"
                                onClick={() => setEditingBiChannelId(null)}
                              >
                                收起
                              </button>
                            </div>
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}

              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(140px, 1fr))',
                  gap: 8,
                  alignItems: 'end',
                  padding: 10,
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                }}
              >
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>名称</span>
                  <input
                    className="input"
                    placeholder="例如：飞书运维群"
                    value={whLabel}
                    onChange={(e) => setWhLabel(e.target.value)}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>格式</span>
                  <select
                    className="select mono"
                    value={whFormat}
                    onChange={(e) =>
                      setWhFormat(
                        e.target.value as 'feishu' | 'dingtalk' | 'slack' | 'telegram' | 'generic',
                      )
                    }
                  >
                    <option value="feishu">feishu (飞书机器人)</option>
                    <option value="dingtalk">dingtalk (钉钉机器人)</option>
                    <option value="telegram">telegram (Telegram Bot API)</option>
                    <option value="slack">slack</option>
                    <option value="generic">generic (通用 JSON)</option>
                  </select>
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5, gridColumn: 'span 2' }}>
                  <span>出站 Webhook URL（可选，纯双向机器人可留空）</span>
                  <input
                    className="input mono"
                    placeholder="选填：https://oapi.dingtalk.com/robot/send?... 或飞书 Hook"
                    value={whUrl}
                    onChange={(e) => setWhUrl(e.target.value)}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>出站加签 Secret（可选）</span>
                  <input
                    className="input mono"
                    placeholder="钉钉/飞书密钥，Telegram 填 chat_id，留空不填"
                    value={whSecret}
                    onChange={(e) => setWhSecret(e.target.value)}
                  />
                </label>
                {(() => {
                  const selProvider = channelProviders.find(
                    (p) => p.id.toLowerCase() === whFormat.toLowerCase(),
                  );
                  if (!selProvider?.supports_bidirectional) return null;
                  return (
                    <div
                      style={{
                        gridColumn: '1 / -1',
                        padding: 8,
                        borderRadius: 8,
                        background: 'var(--bg-surface)',
                        border: '1px solid var(--border-subtle)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                      }}
                    >
                      <label className="checkbox-row" style={{ fontSize: 12, display: 'flex', alignItems: 'center', gap: 6 }}>
                        <input
                          type="checkbox"
                          checked={newBiEnabled}
                          onChange={(e) => setNewBiEnabled(e.target.checked)}
                        />
                        <span>
                          同时启用双向对话插件（<span className="mono">{selProvider.bidirectional_transport}</span>，无需 Webhook 即可独立使用）
                        </span>
                      </label>
                      {newBiEnabled && (
                        <>
                          {(selProvider.client_id_hint || selProvider.client_secret_hint) && (
                            <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
                              <label className="field">
                                <span>{selProvider.client_id_hint || 'Client ID'}</span>
                                <input
                                  className="input mono"
                                  value={newBiClientId}
                                  onChange={(e) => setNewBiClientId(e.target.value)}
                                  placeholder={selProvider.client_id_hint || 'Client ID'}
                                />
                              </label>
                              <label className="field">
                                <span>{selProvider.client_secret_hint || 'Client Secret'}</span>
                                <input
                                  type="password"
                                  className="input mono"
                                  value={newBiClientSecret}
                                  onChange={(e) => setNewBiClientSecret(e.target.value)}
                                  placeholder={selProvider.client_secret_hint || 'Client Secret'}
                                />
                              </label>
                            </div>
                          )}
                          {selProvider.verification_token_hint && (
                            <label className="field">
                              <span>{selProvider.verification_token_hint}</span>
                              <input
                                className="input mono"
                                value={newBiVerifyToken}
                                onChange={(e) => setNewBiVerifyToken(e.target.value)}
                                placeholder="可选回调校验 Token"
                              />
                            </label>
                          )}
                          <label className="field">
                            <span>允许发送者 ID 白名单（可选，逗号分隔）</span>
                            <input
                              className="input mono"
                              value={newBiAllowedSenders}
                              onChange={(e) => setNewBiAllowedSenders(e.target.value)}
                              placeholder="留空不限，或填 user1, user2"
                            />
                          </label>
                        </>
                      )}
                    </div>
                  );
                })()}
                {whUrl.trim() && (
                  <div style={{ gridColumn: '1 / -1', display: 'flex', flexDirection: 'column', gap: 5, fontSize: 11.5 }}>
                    <span style={{ color: 'var(--text-secondary)', fontWeight: 600 }}>出站订阅事件：</span>
                    <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                      {WEBHOOK_EVENT_OPTIONS.map((opt) => {
                        const active = whEvents.includes(opt.id);
                        return (
                          <button
                            key={opt.id}
                            type="button"
                            className={`filter-pill ${active ? 'active' : ''}`}
                            onClick={() =>
                              setWhEvents((prev) =>
                                prev.includes(opt.id)
                                  ? prev.filter((x) => x !== opt.id)
                                  : [...prev, opt.id],
                              )
                            }
                          >
                            {opt.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  disabled={
                    whBusy ||
                    (!whUrl.trim() && !newBiEnabled)
                  }
                  onClick={() => {
                    const url = whUrl.trim();
                    if (!url && !newBiEnabled) return;
                    setWhBusy(true);
                    const allowed = newBiAllowedSenders
                      .split(',')
                      .map((s) => s.trim())
                      .filter(Boolean);
                    const next: WorldWebhookEndpoint[] = [
                      ...displayedChannels.map((w) => ({
                        ...w,
                        bidirectional: channelDetails[w.id] ?? w.bidirectional ?? undefined,
                      })),
                      {
                        id: `ch_${Date.now().toString(36)}`,
                        label: whLabel.trim() || `${whFormat} channel`,
                        url,
                        format: whFormat,
                        events: url
                          ? whEvents.length > 0
                            ? whEvents
                            : [
                                'approval_pending',
                                'agent_notify_human',
                                'handoff_loop_reminder',
                                'goal_completed',
                                'goal_failed',
                                'budget_warning',
                                'budget_hard_cap',
                                'node_alert',
                                'node_online',
                                'node_upgrade_available',
                                'node_upgrade_completed',
                                'node_upgrade_failed',
                              ]
                          : [],
                        enabled: true,
                        secret: whSecret.trim() || undefined,
                        bidirectional: newBiEnabled
                          ? {
                              enabled: true,
                              client_id: newBiClientId.trim(),
                              client_secret: newBiClientSecret.trim() || undefined,
                              verification_token: newBiVerifyToken.trim() || null,
                              allowed_sender_ids: allowed,
                            }
                          : undefined,
                      },
                    ];
                    void onSaveWebhooks(next)
                      .then(() => {
                        setWhLabel('');
                        setWhUrl('');
                        setWhSecret('');
                        setNewBiEnabled(false);
                        setNewBiClientId('');
                        setNewBiClientSecret('');
                        setNewBiVerifyToken('');
                        setNewBiAllowedSenders('');
                        window.setTimeout(() => void refreshChannelRegistry(), 2000);
                        return refreshChannelRegistry();
                      })
                      .finally(() => setWhBusy(false));
                  }}
                >
                  + 添加通知/交互渠道
                </button>
              </div>
            </section>
          )}
        </>
      )}

      {/* TAB: STORAGE GOVERNANCE & DATA RETENTION */}
      {subTab === 'storage' && (
        <>
          {mode === 'live' && hubUrl && token ? (
            <StorageGovernancePanel hubUrl={hubUrl} token={token} />
          ) : (
            <section className="card">
              <div className="muted" style={{ fontSize: 13 }}>
                请先在「🔌 连接与外观」中以管理员令牌连接云端 Khora 引擎，即可查看 SQLite 存储占用、配置数据留存策略并执行清理压缩。
              </div>
            </section>
          )}
        </>
      )}

      {/* TAB: PUBLIC SHOWCASE OBSERVER & GUEST PASSES */}
      {subTab === 'access' && (
        <>
          {mode === 'live' && hubUrl && token ? (
            <AccessShowcasePanel hubUrl={hubUrl} token={token} spaces={spaces} />
          ) : (
            <section className="card">
              <div className="muted" style={{ fontSize: 13 }}>
                请先在「🔌 连接与外观」中以管理员令牌连接云端 Khora 引擎，即可签发公网只读脱敏令牌与限时会客令牌。
              </div>
            </section>
          )}
        </>
      )}

      {/* TAB: GENERIC SYSTEM ONE (JEV) DECISION BRAIN */}
      {subTab === 'decision' && (
        <>
          {/* Generic System One (JEV) Engine Decision Layer */}
          {mode === 'live' && hubUrl && token && (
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
                    🧠 引擎决策大脑（Generic System One / JEV）
                  </h3>
                  <p className="muted" style={{ fontSize: 12, margin: '4px 0 0' }}>
                    基于标准 <code>POST /v1/systemone</code> 协议（<code>noul / choice / score</code>，零文本生成延迟），兼容阿里云百炼 <code>decision-model</code>、TypeSafe Jev、vLLM、Ollama 等；任何超时或低置信度均自动无感降级。
                  </p>
                </div>
                <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
                  <span
                    className={`badge ${jevCfg?.enabled ? 'tone-emerald' : 'tone-neutral'}`}
                    style={{ fontSize: 11 }}
                  >
                    {jevCfg?.enabled ? '🟢 已启用' : '⚪ 未启用'}
                  </span>
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={jevBusy}
                    onClick={() => void refreshJevState()}
                  >
                    <RefreshCw size={11} /> 刷新
                  </button>
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={jevBusy || !jevEndpoint.trim() || !jevModel.trim()}
                    onClick={() => {
                      setJevBusy(true);
                      const client = new KhoraRestClient(hubUrl, token);
                      void client
                        .testWorldDecision({
                          endpoint_url: jevEndpoint.trim(),
                          model: jevModel.trim(),
                          api_key: jevApiKey.trim() || undefined,
                          timeout_ms: Number.parseInt(jevTimeoutMs, 10) || 2500,
                        })
                        .then((res) => {
                          setJevMsgOk(res.ok);
                          if (res.ok) {
                            setJevMsg(
                              `⚡ System One 连通成功（${res.latency_ms}ms · ${res.model}）：${JSON.stringify(res.answers ?? {}).slice(0, 180)}`,
                            );
                          } else {
                            setJevMsg(`❌ 实测失败：${res.error || 'unknown error'}`);
                          }
                          return refreshJevState();
                        })
                        .catch((err) => {
                          setJevMsgOk(false);
                          setJevMsg(err instanceof Error ? err.message : '测试失败');
                        })
                        .finally(() => setJevBusy(false));
                    }}
                  >
                    ⚡ 一键实测
                  </button>
                </div>
              </div>

              {jevMsg && (
                <div
                  className="mono"
                  style={{
                    fontSize: 11.5,
                    padding: '6px 10px',
                    borderRadius: 8,
                    marginBottom: 8,
                    wordBreak: 'break-all',
                    background: jevMsgOk ? 'rgba(16,185,129,0.10)' : 'rgba(244,63,94,0.10)',
                    border: `1px solid ${jevMsgOk ? 'rgba(16,185,129,0.35)' : 'rgba(244,63,94,0.35)'}`,
                  }}
                >
                  {jevMsg}
                </div>
              )}

              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(180px, 1fr))',
                  gap: 8,
                  padding: 10,
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                  marginBottom: 10,
                }}
              >
                <label
                  className="checkbox-row"
                  style={{ gridColumn: '1 / -1', fontSize: 12, display: 'flex', alignItems: 'center', gap: 6 }}
                >
                  <input
                    type="checkbox"
                    checked={jevEnabled}
                    onChange={(e) => setJevEnabled(e.target.checked)}
                  />
                  <strong>启用 Generic System One 引擎决策层（关闭时仍保留下方审批自动模式，路由与监督走确定性规则）</strong>
                </label>

                <label className="field" style={{ gridColumn: 'span 2' }}>
                  <span>System One 端点 URL（自动补齐 `/systemone`）</span>
                  <input
                    className="input mono"
                    value={jevEndpoint}
                    onChange={(e) => setJevEndpoint(e.target.value)}
                    placeholder="https://dashscope.aliyuncs.com/compatible-mode/v1/systemone"
                  />
                  <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginTop: 4 }}>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => {
                        setJevEndpoint('https://dashscope.aliyuncs.com/compatible-mode/v1/systemone');
                        setJevModel('decision-model');
                      }}
                    >
                      填入百炼兼容端点
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => {
                        setJevEndpoint('https://coding.dashscope.aliyuncs.com/v1/systemone');
                        setJevModel('decision-model');
                      }}
                    >
                      填入百炼 Coding Plan
                    </button>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => {
                        setJevEndpoint('http://127.0.0.1:8000/v1/systemone');
                        setJevModel('jev-latest');
                      }}
                    >
                      填入本地 /v1/systemone
                    </button>
                  </div>
                </label>

                <label className="field">
                  <span>决策模型 ID</span>
                  <input
                    className="input mono"
                    value={jevModel}
                    onChange={(e) => setJevModel(e.target.value)}
                    placeholder="decision-model"
                  />
                </label>

                <label className="field">
                  <span>API Key {jevCfg?.has_api_key ? '· 已保存' : ''}</span>
                  <input
                    type="password"
                    className="input mono"
                    value={jevApiKey}
                    onChange={(e) => setJevApiKey(e.target.value)}
                    placeholder={jevCfg?.has_api_key ? '留空保持已保存密钥不变' : '填写 Bearer API Key'}
                  />
                </label>

                <label className="field">
                  <span>单次超时上限（ms）</span>
                  <input
                    className="input mono"
                    value={jevTimeoutMs}
                    onChange={(e) => setJevTimeoutMs(e.target.value)}
                    placeholder="2500"
                  />
                </label>

                <label className="field">
                  <span>最低采纳置信度（0.10–0.99）</span>
                  <input
                    className="input mono"
                    value={jevMinConf}
                    onChange={(e) => setJevMinConf(e.target.value)}
                    placeholder="0.55"
                  />
                </label>

                <label className="field" style={{ gridColumn: '1 / -1' }}>
                  <span>🛡️ 工具审批自动化策略（无人值守核心开关）</span>
                  <select
                    className="select"
                    value={jevApprovalMode}
                    onChange={(e) => setJevApprovalMode(e.target.value as ApprovalAutoMode)}
                  >
                    <option value="advisory_only">
                      仅标注风险分，仍需人工审批（advisory_only · 最保守）
                    </option>
                    <option value="auto_allow_low_risk">
                      极低风险自动放行，中高风险转人工（auto_allow_low_risk · 平衡）
                    </option>
                    <option value="auto_allow_all">
                      🚀 全放行 · 无人值守模式（auto_allow_all · 自动放行全部审批并保留审计）
                    </option>
                  </select>
                </label>

                <div
                  style={{
                    gridColumn: '1 / -1',
                    display: 'flex',
                    gap: 14,
                    flexWrap: 'wrap',
                    fontSize: 12,
                  }}
                >
                  <label className="checkbox-row" style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                    <input
                      type="checkbox"
                      checked={jevInboundRouting}
                      onChange={(e) => setJevInboundRouting(e.target.checked)}
                    />
                    <span>1. 入站消息智能路由（未 @节点 自动选最合适 Agent）</span>
                  </label>
                  <label className="checkbox-row" style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                    <input
                      type="checkbox"
                      checked={jevHandoffSup}
                      onChange={(e) => setJevHandoffSup(e.target.checked)}
                    />
                    <span>2. 协作死循环语义监督</span>
                  </label>
                  <label className="checkbox-row" style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                    <input
                      type="checkbox"
                      checked={jevApprovalTriage}
                      onChange={(e) => setJevApprovalTriage(e.target.checked)}
                    />
                    <span>3. 工具审批风险评估</span>
                  </label>
                  <label className="checkbox-row" style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                    <input
                      type="checkbox"
                      checked={jevSubtaskMatch}
                      onChange={(e) => setJevSubtaskMatch(e.target.checked)}
                    />
                    <span>4. 目标子任务智能选人 / 选验收人</span>
                  </label>
                  <label className="checkbox-row" style={{ display: 'flex', alignItems: 'center', gap: 5 }}>
                    <input
                      type="checkbox"
                      checked={jevMemAdmission}
                      onChange={(e) => setJevMemAdmission(e.target.checked)}
                    />
                    <span>5. 记忆准入与冷热分级</span>
                  </label>
                </div>

                <div style={{ gridColumn: '1 / -1', display: 'flex', gap: 8 }}>
                  <button
                    type="button"
                    className="btn btn-sm btn-primary"
                    disabled={jevBusy}
                    onClick={() => {
                      setJevBusy(true);
                      const client = new KhoraRestClient(hubUrl, token);
                      const parsedTimeout = Number.parseInt(jevTimeoutMs, 10);
                      const parsedConf = Number.parseFloat(jevMinConf);
                      void client
                        .putWorldDecisionConfig({
                          enabled: jevEnabled,
                          endpoint_url: jevEndpoint.trim(),
                          model: jevModel.trim(),
                          api_key: jevApiKey.trim() || undefined,
                          timeout_ms: Number.isFinite(parsedTimeout) ? parsedTimeout : 2500,
                          min_confidence: Number.isFinite(parsedConf) ? parsedConf : 0.55,
                          enable_inbound_routing: jevInboundRouting,
                          enable_handoff_supervision: jevHandoffSup,
                          enable_approval_triage: jevApprovalTriage,
                          enable_subtask_matching: jevSubtaskMatch,
                          enable_memory_admission: jevMemAdmission,
                          approval_auto_mode: jevApprovalMode,
                        })
                        .then((res) => {
                          setJevCfg(res.config);
                          setJevApiKey('');
                          setJevMsgOk(true);
                          setJevMsg(
                            `✅ 决策引擎配置已保存并热生效（enabled=${res.config.enabled ? 'ON' : 'OFF'} · approval=${res.config.approval_auto_mode}）`,
                          );
                        })
                        .catch((err) => {
                          setJevMsgOk(false);
                          setJevMsg(err instanceof Error ? `保存失败：${err.message}` : '保存失败');
                        })
                        .finally(() => setJevBusy(false));
                    }}
                  >
                    <Save size={12} /> 保存并热生效
                  </button>
                </div>
              </div>

              <details
                style={{
                  padding: '8px 10px',
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                }}
              >
                <summary style={{ cursor: 'pointer', fontSize: 12, fontWeight: 700 }}>
                  📋 最近决策审计日志（{jevAudit.length} 条）
                </summary>
                <div style={{ marginTop: 8, display: 'flex', flexDirection: 'column', gap: 6, maxHeight: 240, overflowY: 'auto' }}>
                  {jevAudit.length === 0 ? (
                    <div className="muted" style={{ fontSize: 11.5 }}>
                      暂无决策记录，点击「⚡ 一键实测」或触发入站路由/审批后将在此展示。
                    </div>
                  ) : (
                    jevAudit.slice(0, 15).map((entry) => (
                      <div
                        key={entry.id}
                        className="mono"
                        style={{
                          fontSize: 11,
                          padding: '6px 8px',
                          borderRadius: 6,
                          background: 'var(--bg-surface)',
                          border: '1px solid var(--border-subtle)',
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 2,
                        }}
                      >
                        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
                          <span className={`badge ${entry.used_jev ? 'tone-emerald' : 'tone-amber'}`} style={{ fontSize: 10 }}>
                            {entry.used_jev ? 'JEV' : 'FALLBACK'}
                          </span>
                          <strong>{entry.decision_point}</strong>
                          <span className="muted">{entry.latency_ms}ms</span>
                          <span className="muted">{new Date(entry.ts * 1000).toLocaleTimeString()}</span>
                        </div>
                        <div>{entry.summary}</div>
                      </div>
                    ))
                  )}
                </div>
              </details>
            </section>
          )}
        </>
      )}

      {/* TAB: FLEET ADAPTER SELF-UPGRADE & HOT CONFIG */}
      {subTab === 'fleet' && (
        <>
          {/* Fleet Adapter Self-Upgrade & Cloud Hot-Config Center */}
          {mode === 'live' && hubUrl && token && (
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
                  <h3 style={{ margin: 0 }}>🚀 节点自主升级与云端热配置（跨平台原子更新）</h3>
                  <p className="muted" style={{ fontSize: 12, margin: '4px 0 0' }}>
                    支持免重启下发记忆同步与升级策略；混合升级模式优先拉取 Hub 托管二进制（SHA-256 + 自检 + 25s 握手失败自动回滚），开发机可回退源码构建；升级事件通过上方全部已启用的通知渠道广播。
                  </p>
                </div>
                <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="btn btn-xs"
                    disabled={fleetBusy}
                    onClick={() => void refreshFleetManifest()}
                  >
                    <RefreshCw size={11} /> 刷新固件状态
                  </button>
                  <button
                    type="button"
                    className="btn btn-xs btn-primary"
                    disabled={fleetBusy}
                    onClick={() => {
                      setFleetBusy(true);
                      const client = new KhoraRestClient(hubUrl, token);
                      void client
                        .triggerFleetUpgrade(true)
                        .then((res) => {
                          const sent = res.dispatches.filter((d) => d.dispatched).length;
                          setFleetMsgOk(true);
                          setFleetMsg(`🚀 已向 ${sent} 个在线节点下发滚动升级指令（空闲安全窗口执行）`);
                          return refreshFleetManifest();
                        })
                        .catch((err) => {
                          setFleetMsgOk(false);
                          setFleetMsg(err instanceof Error ? `下发失败：${err.message}` : '下发失败');
                        })
                        .finally(() => setFleetBusy(false));
                    }}
                  >
                    🚀 批量滚动升级
                  </button>
                </div>
              </div>

              {fleetMsg && (
                <div
                  style={{
                    fontSize: 12,
                    padding: '6px 10px',
                    borderRadius: 8,
                    marginBottom: 8,
                    background: fleetMsgOk ? 'rgba(16,185,129,0.10)' : 'rgba(244,63,94,0.10)',
                    border: `1px solid ${fleetMsgOk ? 'rgba(16,185,129,0.35)' : 'rgba(244,63,94,0.35)'}`,
                  }}
                >
                  {fleetMsg}
                </div>
              )}

              {/* Registered release targets & source marker summary */}
              {fleetManifest && (fleetManifest.targets.length > 0 || fleetManifest.source_release) && (
                <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', marginBottom: 10 }}>
                  {fleetManifest.targets.map((t) => (
                    <span key={t.target_triple} className="badge tone-cyan mono" style={{ fontSize: 11 }}>
                      📦 {t.target_triple}: {t.latest_version}
                    </span>
                  ))}
                  {fleetManifest.source_release && (
                    <span className="badge tone-neutral mono" style={{ fontSize: 11 }}>
                      🧬 源码广播: {fleetManifest.source_release.version}
                      {fleetManifest.source_release.source_commit
                        ? ` (${fleetManifest.source_release.source_commit})`
                        : ''}
                    </span>
                  )}
                </div>
              )}

              {/* Per-node version, upgrade status, and inline hot-config editor */}
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 12 }}>
                {(fleetManifest?.nodes ?? []).map((item) => {
                  const isEditingPol = editingPolicyNodeId === item.node_id;
                  const upg = item.upgrade_status;
                  const upgPolicyLabel =
                    item.policy.upgrade_policy === 'idle_auto'
                      ? '空闲自动'
                      : item.policy.upgrade_policy === 'manual'
                        ? '手动触发'
                        : '已关闭';
                  return (
                    <div
                      key={item.node_id}
                      style={{
                        padding: '8px 10px',
                        borderRadius: 10,
                        background: 'var(--bg-surface-subtle)',
                        border: '1px solid var(--border-subtle)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 8,
                      }}
                    >
                      <div
                        style={{
                          display: 'flex',
                          alignItems: 'center',
                          justifyContent: 'space-between',
                          flexWrap: 'wrap',
                          gap: 8,
                        }}
                      >
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                          <span
                            className={`badge ${item.connected ? 'tone-emerald' : 'tone-neutral'}`}
                            style={{ fontSize: 10.5 }}
                          >
                            {item.connected ? '🟢 在线' : '⚪ 离线'}
                          </span>
                          <strong className="mono" style={{ fontSize: 12.5 }}>
                            {item.node_id}
                          </strong>
                          <span className="badge tone-cyan mono" style={{ fontSize: 10.5 }}>
                            {item.adapter_version || '旧版未上报'}
                          </span>
                          {item.target_triple && (
                            <span className="mono muted" style={{ fontSize: 11 }}>
                              {item.target_triple}
                            </span>
                          )}
                          {item.host_name && (
                            <span className="mono muted" style={{ fontSize: 11 }}>
                              @{item.host_name}
                            </span>
                          )}
                          <span className="badge tone-neutral" style={{ fontSize: 10.5 }}>
                            策略：{upgPolicyLabel}
                          </span>
                          {item.upgrade_available && item.latest_release && (
                            <span className="badge tone-amber mono" style={{ fontSize: 10.5 }}>
                              ⬆️ 可升至 {item.latest_release.version}
                            </span>
                          )}
                          {upg && upg.state && upg.state !== 'idle' && (
                            <span
                              className={`badge mono ${
                                upg.state === 'completed'
                                  ? 'tone-emerald'
                                  : upg.state === 'failed' || upg.state === 'rolled_back'
                                    ? 'tone-rose'
                                    : 'tone-amber'
                              }`}
                              style={{ fontSize: 10.5 }}
                              title={upg.detail || ''}
                            >
                              {upg.state}
                              {upg.to_version ? ` → ${upg.to_version}` : ''}
                            </span>
                          )}
                        </div>
                        <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() =>
                              isEditingPol
                                ? setEditingPolicyNodeId(null)
                                : openNodePolicyEditor(item)
                            }
                          >
                            ⚙️ {isEditingPol ? '收起热配置' : '热配置'}
                          </button>
                          <button
                            type="button"
                            className="btn btn-xs"
                            disabled={!item.connected || fleetBusy}
                            onClick={() => {
                              setFleetBusy(true);
                              const client = new KhoraRestClient(hubUrl, token);
                              void client
                                .triggerNodeSyncNow(item.node_id)
                                .then(() => {
                                  setFleetMsgOk(true);
                                  setFleetMsg(`🔄 已通知 ${item.node_id} 立即执行一次云端/本地记忆同步`);
                                })
                                .catch((err) => {
                                  setFleetMsgOk(false);
                                  setFleetMsg(err instanceof Error ? err.message : '同步触发失败');
                                })
                                .finally(() => setFleetBusy(false));
                            }}
                          >
                            🔄 同步记忆
                          </button>
                          <button
                            type="button"
                            className={`btn btn-xs ${item.upgrade_available ? 'btn-primary' : ''}`}
                            disabled={!item.connected || fleetBusy}
                            onClick={() => {
                              setFleetBusy(true);
                              const client = new KhoraRestClient(hubUrl, token);
                              void client
                                .triggerNodeUpgrade(item.node_id, true)
                                .then((res) => {
                                  setFleetMsgOk(res.dispatched);
                                  setFleetMsg(
                                    res.dispatched
                                      ? `⬆️ 已向 ${item.node_id} 派发升级（${res.method} → ${res.target_version ?? 'latest'}）`
                                      : `未派发升级（${item.node_id}）：${res.reason}`,
                                  );
                                  return refreshFleetManifest();
                                })
                                .catch((err) => {
                                  setFleetMsgOk(false);
                                  setFleetMsg(err instanceof Error ? err.message : '升级下发失败');
                                })
                                .finally(() => setFleetBusy(false));
                            }}
                          >
                            ⬆️ 升级
                          </button>
                        </div>
                      </div>

                      {upg?.detail && (upg.state === 'failed' || upg.state === 'rolled_back') && (
                        <div className="mono" style={{ fontSize: 11, color: 'var(--accent-rose)' }}>
                          最近异常：{upg.detail}
                        </div>
                      )}

                      {isEditingPol && (
                        <div
                          style={{
                            padding: 10,
                            borderRadius: 8,
                            background: 'var(--bg-surface)',
                            border: '1px solid var(--border-subtle)',
                            display: 'grid',
                            gridTemplateColumns: 'repeat(auto-fit, minmax(170px, 1fr))',
                            gap: 8,
                          }}
                        >
                          <label className="field">
                            <span>自主升级策略</span>
                            <select
                              className="select"
                              value={policyUpgradeMode}
                              onChange={(e) => setPolicyUpgradeMode(e.target.value as UpgradePolicy)}
                            >
                              <option value="idle_auto">空闲自动升级 (idle_auto)</option>
                              <option value="manual">仅通知，手动触发 (manual)</option>
                              <option value="off">关闭升级 (off)</option>
                            </select>
                          </label>
                          <label className="field">
                            <span>记忆同步模式（云端热覆盖）</span>
                            <select
                              className="select"
                              value={policySyncMode}
                              onChange={(e) => setPolicySyncMode(e.target.value)}
                            >
                              <option value="">跟随节点本地默认</option>
                              <option value="0">0 · 云端只读下发</option>
                              <option value="1">1 · 仅本地优先</option>
                              <option value="2">2 · 双向受控同步</option>
                            </select>
                          </label>
                          <label className="field">
                            <span>定期同步周期（秒，0=关闭）</span>
                            <input
                              className="input mono"
                              value={policySyncInterval}
                              onChange={(e) => setPolicySyncInterval(e.target.value)}
                              placeholder="留空默认 300"
                            />
                          </label>
                          <label className="field">
                            <span>同步全局共享记忆</span>
                            <select
                              className="select"
                              value={policyIncludeGlobal}
                              onChange={(e) => setPolicyIncludeGlobal(e.target.value)}
                            >
                              <option value="default">跟随本地默认</option>
                              <option value="true">开启</option>
                              <option value="false">关闭</option>
                            </select>
                          </label>
                          <label className="field" style={{ gridColumn: '1 / -1' }}>
                            <span>附加本地记忆文件/目录（每行一个，支持 `~/`，如 `~/.codex/memories`）</span>
                            <textarea
                              className="input mono"
                              rows={2}
                              value={policyPathsText}
                              onChange={(e) => setPolicyPathsText(e.target.value)}
                              placeholder="留空沿用节点本地设置；填入路径后云端热下发生效"
                            />
                          </label>
                          <label
                            className="checkbox-row"
                            style={{ gridColumn: '1 / -1', fontSize: 12, display: 'flex', alignItems: 'center', gap: 6 }}
                          >
                            <input
                              type="checkbox"
                              checked={policySourceFallback}
                              onChange={(e) => setPolicySourceFallback(e.target.checked)}
                            />
                            <span>
                              允许源码构建回退（当 Hub 无该平台预编译包且本机有 git + Cargo 时自动拉源码编译）
                            </span>
                          </label>
                          <div style={{ gridColumn: '1 / -1', display: 'flex', gap: 8 }}>
                            <button
                              type="button"
                              className="btn btn-sm btn-primary"
                              disabled={fleetBusy}
                              onClick={() => {
                                setFleetBusy(true);
                                const parsedInterval = policySyncInterval.trim()
                                  ? Number.parseInt(policySyncInterval.trim(), 10)
                                  : null;
                                const payload: AdapterPolicy = {
                                  upgrade_policy: policyUpgradeMode,
                                  allow_source_build_fallback: policySourceFallback,
                                  sync_mode:
                                    policySyncMode === ''
                                      ? null
                                      : Number.parseInt(policySyncMode, 10),
                                  sync_interval_sec:
                                    parsedInterval !== null && Number.isFinite(parsedInterval)
                                      ? Math.max(0, parsedInterval)
                                      : null,
                                  include_global:
                                    policyIncludeGlobal === 'default'
                                      ? null
                                      : policyIncludeGlobal === 'true',
                                  private_memory_paths: policyPathsText
                                    .split(/\r?\n|,/)
                                    .map((s) => s.trim())
                                    .filter(Boolean),
                                };
                                const client = new KhoraRestClient(hubUrl, token);
                                void client
                                  .putNodePolicy(item.node_id, payload)
                                  .then((res) => {
                                    setFleetMsgOk(true);
                                    setFleetMsg(
                                      `✅ 已保存 ${item.node_id} 热配置${res.pushed_live ? '并实时推送到在线节点（零重启生效）' : '（节点上线时将自动应用）'}`,
                                    );
                                    setEditingPolicyNodeId(null);
                                    return refreshFleetManifest();
                                  })
                                  .catch((err) => {
                                    setFleetMsgOk(false);
                                    setFleetMsg(err instanceof Error ? err.message : '保存失败');
                                  })
                                  .finally(() => setFleetBusy(false));
                              }}
                            >
                              <Save size={12} /> 保存并热推送到节点
                            </button>
                            <button
                              type="button"
                              className="btn btn-sm"
                              onClick={() => setEditingPolicyNodeId(null)}
                            >
                              取消
                            </button>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>

              {/* Publish new adapter binary or source release */}
              <details
                style={{
                  padding: '8px 10px',
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                }}
              >
                <summary style={{ cursor: 'pointer', fontSize: 12, fontWeight: 700 }}>
                  📦 发布新版本制品 / 广播源码版本
                </summary>
                <div style={{ marginTop: 10, display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <div style={{ display: 'flex', gap: 6 }}>
                    <button
                      type="button"
                      className={`filter-pill ${pubMode === 'binary' ? 'active' : ''}`}
                      onClick={() => setPubMode('binary')}
                    >
                      上传预编译二进制
                    </button>
                    <button
                      type="button"
                      className={`filter-pill ${pubMode === 'source' ? 'active' : ''}`}
                      onClick={() => setPubMode('source')}
                    >
                      广播源码版本（Mac/开发机自编译）
                    </button>
                  </div>
                  <div
                    style={{
                      display: 'grid',
                      gridTemplateColumns: 'repeat(auto-fit, minmax(160px, 1fr))',
                      gap: 8,
                    }}
                  >
                    <label className="field">
                      <span>版本号（如 `0.1.0+a1b2c3d`）</span>
                      <input
                        className="input mono"
                        value={pubVersion}
                        onChange={(e) => setPubVersion(e.target.value)}
                        placeholder="0.1.0+da703c7"
                      />
                    </label>
                    {pubMode === 'binary' && (
                      <label className="field">
                        <span>目标平台 (Target Triple)</span>
                        <select
                          className="select mono"
                          value={pubTarget}
                          onChange={(e) => setPubTarget(e.target.value)}
                        >
                          <option value="x86_64-pc-windows-msvc">x86_64-pc-windows-msvc</option>
                          <option value="aarch64-apple-darwin">aarch64-apple-darwin</option>
                          <option value="x86_64-apple-darwin">x86_64-apple-darwin</option>
                          <option value="x86_64-unknown-linux-gnu">x86_64-unknown-linux-gnu</option>
                          <option value="aarch64-unknown-linux-gnu">aarch64-unknown-linux-gnu</option>
                        </select>
                      </label>
                    )}
                    <label className="field">
                      <span>Git Commit（可选）</span>
                      <input
                        className="input mono"
                        value={pubCommit}
                        onChange={(e) => setPubCommit(e.target.value)}
                        placeholder="例如 da703c7"
                      />
                    </label>
                    <label className="field">
                      <span>更新说明（可选）</span>
                      <input
                        className="input"
                        value={pubNotes}
                        onChange={(e) => setPubNotes(e.target.value)}
                        placeholder="简述本次改动"
                      />
                    </label>
                    {pubMode === 'binary' && (
                      <label className="field" style={{ gridColumn: '1 / -1' }}>
                        <span>选择编译好的 `khora-adapter` / `khora-adapter.exe`</span>
                        <input
                          type="file"
                          className="input"
                          onChange={(e) => setPubFile(e.target.files?.[0] ?? null)}
                        />
                      </label>
                    )}
                  </div>
                  <label className="checkbox-row" style={{ fontSize: 12, display: 'flex', alignItems: 'center', gap: 6 }}>
                    <input
                      type="checkbox"
                      checked={pubAutoDispatch}
                      onChange={(e) => setPubAutoDispatch(e.target.checked)}
                    />
                    <span>发布后立即向空闲自动节点派发升级（并向手动节点发送全渠道更新提醒）</span>
                  </label>
                  <div>
                    <button
                      type="button"
                      className="btn btn-sm btn-primary"
                      disabled={fleetBusy || !pubVersion.trim() || (pubMode === 'binary' && !pubFile)}
                      onClick={() => {
                        setFleetBusy(true);
                        const client = new KhoraRestClient(hubUrl, token);
                        const work =
                          pubMode === 'binary' && pubFile
                            ? client
                                .uploadAdapterRelease(pubFile, {
                                  version: pubVersion.trim(),
                                  target: pubTarget,
                                  filename: pubFile.name,
                                  source_commit: pubCommit.trim() || undefined,
                                  notes: pubNotes.trim() || undefined,
                                  auto_dispatch: pubAutoDispatch,
                                })
                                .then((res) => {
                                  setFleetMsgOk(true);
                                  setFleetMsg(
                                    `📦 已上传 ${res.release.target_triple} ${res.release.version}（SHA-256: ${res.release.sha256.slice(0, 12)}...），触发 ${res.dispatches.filter((d) => d.dispatched).length} 个节点升级`,
                                  );
                                  setPubFile(null);
                                })
                            : client
                                .announceSourceRelease({
                                  version: pubVersion.trim(),
                                  source_commit: pubCommit.trim() || undefined,
                                  notes: pubNotes.trim() || undefined,
                                  auto_dispatch: pubAutoDispatch,
                                })
                                .then((res) => {
                                  setFleetMsgOk(true);
                                  setFleetMsg(
                                    `🧬 已广播源码版本 ${res.source_release.version}，触发 ${res.dispatches.filter((d) => d.dispatched).length} 个开发机节点升级`,
                                  );
                                });
                        void work
                          .then(() => refreshFleetManifest())
                          .catch((err) => {
                            setFleetMsgOk(false);
                            setFleetMsg(err instanceof Error ? `发布失败：${err.message}` : '发布失败');
                          })
                          .finally(() => setFleetBusy(false));
                      }}
                    >
                      {pubMode === 'binary' ? '⬆️ 上传二进制并分发' : '📣 广播源码版本'}
                    </button>
                  </div>
                </div>
              </details>
            </section>
          )}
        </>
      )}

      {/* TAB: ENGINE CONNECTION & APPEARANCE */}
      {subTab === 'connect' && (
        <>
          {/* Scene Theme & Display Preferences (Collapsed by default so Settings focuses on real engineering ops) */}
          {onChangeWorldSkin && (
            <details className="card" style={{ cursor: 'pointer' }}>
              <summary
                style={{
                  listStyle: 'none',
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  fontSize: 12.5,
                  fontWeight: 700,
                  color: 'var(--text-primary)',
                }}
              >
                <span>🎨 高级：场景主题、称呼与环境设置</span>
                <span style={{ fontSize: 11, color: 'var(--text-muted)', fontWeight: 500 }}>展开</span>
              </summary>

              <div style={{ marginTop: 12, cursor: 'default' }}>
                <div style={{ display: 'grid', gridTemplateColumns: 'repeat(3, minmax(0, 1fr))', gap: 8, marginBottom: 12 }}>
                  {WORLD_SKINS.map((skin) => {
                    const active = skin.id === activeWorldSkinId;
                    return (
                      <button
                        key={skin.id}
                        type="button"
                        onClick={() => void onChangeWorldSkin(skin.id)}
                        style={{
                          textAlign: 'left',
                          padding: '9px 10px',
                          borderRadius: 10,
                          border: active ? '1.5px solid var(--accent-cyan)' : '1px solid var(--border-subtle)',
                          background: active ? 'rgba(14, 165, 233, 0.08)' : 'var(--bg-surface-subtle)',
                          cursor: 'pointer',
                          display: 'flex',
                          flexDirection: 'column',
                          gap: 3,
                        }}
                      >
                        <div style={{ fontWeight: 700, fontSize: 12.5 }}>{skin.name}</div>
                        <div style={{ fontSize: 11, color: 'var(--text-muted)', lineHeight: 1.35 }}>
                          {skin.actions.length} 动作 · {skin.badge}
                        </div>
                      </button>
                    );
                  })}
                </div>

                {onChangePerspective && (
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 8,
                      flexWrap: 'wrap',
                      paddingTop: 10,
                      borderTop: '1px dashed var(--border-subtle)',
                      fontSize: 12,
                    }}
                  >
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
                      <span style={{ fontWeight: 600 }}>我的显示称呼</span>
                      <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                        群聊发言与房间互动时的署名，留空默认显示「我」
                      </span>
                    </div>
                    <input
                      className="input"
                      style={{ width: 150, padding: '5px 9px', fontSize: 12 }}
                      value={perspectiveMode === 'participant' ? participantName : ''}
                      onChange={(e) => {
                        const val = e.target.value;
                        onChangePerspective(val.trim() ? 'participant' : 'observer', val);
                      }}
                      placeholder="默认显示「我」"
                    />
                  </div>
                )}

                {onTickWorldLaws && (
                  <div
                    style={{
                      marginTop: 10,
                      paddingTop: 10,
                      borderTop: '1px solid var(--border-subtle)',
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 8,
                      flexWrap: 'wrap',
                    }}
                  >
                    <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', flex: '1 1 200px', minWidth: 0 }}>
                      <strong>⚙️ 环境定时更新（无 Token 消耗）：</strong>
                      {(WORLD_SKINS.find((s) => s.id === activeWorldSkinId)?.worldLaws ?? [])
                        .map((law) => `${law.label}（每 ${Math.round(law.interval_sec / 60)}m）`)
                        .join(' · ') || '无'}
                    </div>
                    <button
                      type="button"
                      className="btn btn-xs"
                      onClick={() => void onTickWorldLaws()}
                      title="立即更新一次房间环境物品状态"
                    >
                      ⚡ 立即更新环境
                    </button>
                  </div>
                )}
              </div>
            </details>
          )}

          <section className="card">
            <div className="card-header">
              <div>
                <div className="card-title">
                  <Plug size={15} color="var(--accent-emerald)" />
                  连接 Khora 引擎 (khorad)
                </div>
                <div className="card-subtitle">
                  填写服务端地址与访问令牌；保存后立即建立 REST + 实时 WebSocket 链路
                </div>
              </div>
            </div>

            <form
              onSubmit={(e) => void handleReconnect(e)}
              style={{ display: 'flex', flexDirection: 'column', gap: 10 }}
            >
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                <span>Hub 地址（云端部署保持当前域名即可）</span>
                <input
                  className="input mono"
                  value={editUrl}
                  onChange={(e) => setEditUrl(e.target.value)}
                  placeholder="http://127.0.0.1:18780"
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                <span>访问令牌（Admin 以 kha_ 开头可管理员工 · Client 以 khc_ 开头）</span>
                <input
                  type="password"
                  className="input mono"
                  value={editToken}
                  onChange={(e) => setEditToken(e.target.value)}
                  placeholder="粘贴 kha_... 或 khc_... 令牌"
                />
              </label>
              <div
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                  marginTop: 2,
                }}
              >
                {onDisconnectLive && token.trim() ? (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => {
                      setEditToken('');
                      onDisconnectLive();
                    }}
                    title="清空当前浏览器缓存的令牌并断开 WS"
                  >
                    <LogOut size={12} />
                    清空令牌
                  </button>
                ) : (
                  <span />
                )}
                <button type="submit" className="btn btn-primary" disabled={connecting}>
                  <Plug size={14} />
                  {connecting ? '连接验证中...' : '保存并连接引擎'}
                </button>
              </div>
            </form>
          </section>

          {/* Concise 3-Step Usage Guide */}
          <section className="settings-guide-box">
            <div className="settings-guide-title">🧭 快速上手（3 步让真实 Agent 入驻工作楼）</div>
            <ol className="settings-guide-list">
              <li>
                <strong>连上真实引擎</strong>：粘贴 <code>kha_...</code> 管理员令牌点击连接，顶部绿灯亮起即进入实时同步。
              </li>
              <li>
                <strong>接入员工</strong>：点击底部 <strong>「+ 添加员工」</strong> 选择外部 CLI（如 <code>dsh</code> / Claude Code / Codex）或模型 API，引擎会自动签发专属 <code>khn_...</code> 节点令牌并生成启动命令。
              </li>
              <li>
                <strong>观察与协作</strong>：员工进程上线后，一切走房、动作、内心独白与协作均由 Agent 自己通过 Khora MCP 决定，点击角色即可打开对话终端与生命轨迹。
              </li>
            </ol>
          </section>

          {/* Compact Layout Sync Controls */}
          {floorplan && onForceSaveFloorplan && (
            <section className="card">
              <div className="card-header">
                <div>
                  <div className="card-title">
                    <Save size={14} color="var(--accent-blue)" />
                    空间布局与多端同步
                  </div>
                  <div className="card-subtitle">
                    工作楼房间与平面图改动会自动同步到引擎 SQLite，跨设备打开自动拉取最新布局
                  </div>
                </div>
                <span
                  className={`badge mono ${
                    extSyncStatus === 'synced'
                      ? 'tone-emerald'
                      : extSyncStatus === 'error'
                        ? 'tone-rose'
                        : 'tone-blue'
                  }`}
                >
                  {extSyncStatus === 'synced'
                    ? `EXT v${extDocVersion}`
                    : extSyncStatus === 'saving'
                      ? 'SYNCING...'
                      : `LOCAL v${extDocVersion}`}
                </span>
              </div>
              <div className="pill-row">
                <button
                  type="button"
                  className="btn btn-sm btn-primary"
                  onClick={() => void onForceSaveFloorplan()}
                >
                  <Save size={12} />
                  立即同步布局
                </button>
                {mode === 'live' && onReloadFloorplanFromEngine && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void onReloadFloorplanFromEngine()}
                  >
                    <RefreshCw size={12} />
                    从引擎重新拉取
                  </button>
                )}
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => setShowFloorplanJson((v) => !v)}
                >
                  {showFloorplanJson ? '收起 JSON' : '查看布局 JSON'}
                </button>
                {extLastSavedAt && (
                  <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                    上次同步 {new Date(extLastSavedAt).toLocaleTimeString()}
                  </span>
                )}
              </div>
              {showFloorplanJson && (
                <pre className="json-box" style={{ marginTop: 10, maxHeight: 180 }}>
                  {JSON.stringify(floorplan, null, 2)}
                </pre>
              )}
            </section>
          )}

          {/* Collapsed Protocol Spec Details (No longer clutters Settings!) */}
          {spec && (
            <details className="chat-process-fold">
              <summary className="chat-process-summary">
                <span>📜 引擎协议契约快照 (/v1/spec)</span>
                <span className="chat-process-meta mono">
                  v={spec.v} · mcp={spec.mcp_path} · ops={spec.op_codes.length}
                </span>
              </summary>
              <div className="chat-process-body">
                <div className="pill-row" style={{ marginBottom: 6 }}>
                  <span className="badge tone-blue mono">v={spec.v}</span>
                  <span className="badge tone-emerald mono">mcp={spec.mcp_path}</span>
                  <span className="badge tone-violet mono">
                    flags_mask={spec.feature_flags_mask}
                  </span>
                  <span className="badge tone-neutral mono">ops={spec.op_codes.length}</span>
                  <span className="badge tone-neutral mono">errs={spec.err_codes.length}</span>
                </div>
                <pre className="json-box" style={{ maxHeight: 180 }}>
                  {JSON.stringify(spec, null, 2)}
                </pre>
              </div>
            </details>
          )}
        </>
      )}

      {/* TAB 2: OPTIONAL PIPELINE HANDOFF FLOWS */}
      {subTab === 'flows' && (
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <GitBranch size={15} color="var(--accent-blue)" />
                固定接力规则 (FlowEdge · 可选)
              </div>
              <div className="card-subtitle">
                用于固定流水线（如 A 完成后自动唤醒 B 审核）；日常平级求助与开会由 Agent 自主判断，无需配置此项
              </div>
            </div>
            <span className="badge tone-neutral mono">{flows.length} rules</span>
          </div>

          <form
            onSubmit={(e) => void handleAddFlow(e)}
            style={{
              display: 'grid',
              gridTemplateColumns: 'repeat(auto-fit, minmax(115px, 1fr))',
              gap: 8,
              padding: 10,
              background: 'var(--bg-surface-subtle)',
              borderRadius: 10,
              border: '1px solid var(--border-subtle)',
              marginBottom: 12,
              alignItems: 'end',
            }}
          >
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>空间</span>
              <select
                className="select mono"
                value={flowSpaceId}
                onChange={(e) => setFlowSpaceId(e.target.value)}
              >
                {spaces.map((s) => (
                  <option key={s.space_id} value={s.space_id}>
                    {s.space_id}
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>上游员工</span>
              <select
                className="select mono"
                value={fromNode}
                onChange={(e) => setFromNode(e.target.value)}
              >
                {nodes.map((n) => (
                  <option key={n.node_id} value={n.node_id}>
                    {n.node_id}
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>下游员工</span>
              <select
                className="select mono"
                value={toNode}
                onChange={(e) => setToNode(e.target.value)}
              >
                {nodes.map((n) => (
                  <option key={n.node_id} value={n.node_id}>
                    {n.node_id}
                  </option>
                ))}
              </select>
            </label>
            <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
              <span>触发状态码</span>
              <input
                type="number"
                className="input mono"
                value={triggerStatus}
                onChange={(e) => setTriggerStatus(Number(e.target.value))}
              />
            </label>
            <button
              type="submit"
              className="btn btn-primary btn-sm"
              disabled={!fromNode || !toNode || fromNode === toNode}
            >
              <Plus size={13} />
              新建接力
            </button>
          </form>

          {flows.length === 0 ? (
            <div style={{ color: 'var(--text-muted)', textAlign: 'center', padding: '16px 0', fontSize: 12.5 }}>
              当前未配置固定接力规则（Agent 仍可随时自主协作）。
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
              {flows.map((edge) => (
                <div
                  key={edge.flow_id}
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 8,
                    padding: '10px 12px',
                    borderRadius: 10,
                    border: '1px solid var(--border-subtle)',
                    background: 'var(--bg-surface-subtle)',
                    flexWrap: 'wrap',
                  }}
                >
                  <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                    <span className="badge tone-blue mono">{edge.space_id}</span>
                    <span className="mono" style={{ fontWeight: 700, fontSize: 12 }}>
                      {edge.from_node_id}
                    </span>
                    <ArrowRight size={14} color="var(--accent-blue)" />
                    <span className="mono" style={{ fontWeight: 700, fontSize: 12 }}>
                      {edge.to_node_id}
                    </span>
                    <span className="badge tone-emerald mono">
                      status={edge.trigger_status_code}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="btn btn-xs btn-rose"
                    onClick={() => void onDeleteFlow(edge.flow_id)}
                  >
                    <Trash2 size={11} />
                    删除
                  </button>
                </div>
              ))}
            </div>
          )}
        </section>
      )}

      {/* TAB 3: WORLD CLOCK SCHEDULES & PROTOCOL PULSE LOG */}
      {subTab === 'schedules' && (
        <>
          <section className="card">
            <div className="card-header">
              <div>
                <div className="card-title">
                  <Clock size={15} color="var(--accent-amber)" />
                  定时唤醒任务 (/v1/schedules)
                </div>
                <div className="card-subtitle">
                  按延迟或周期定时唤醒指定员工巡检、总结或汇报（重复间隔填 0 表示仅触发一次）
                </div>
              </div>
              <span className="badge tone-neutral mono">{scheduledTasks.length} tasks</span>
            </div>

            {onCreateSchedule && (
              <form
                onSubmit={(e) => void handleCreateSchedule(e)}
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(115px, 1fr))',
                  gap: 8,
                  padding: 10,
                  background: 'var(--bg-surface-subtle)',
                  borderRadius: 10,
                  border: '1px solid var(--border-subtle)',
                  marginBottom: 12,
                  alignItems: 'end',
                }}
              >
                <div style={{ gridColumn: '1 / -1', display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', fontSize: 11 }}>
                  <span style={{ color: 'var(--text-muted)' }}>快捷周期：</span>
                  {[
                    { label: '单次 (1m 后)', delay: 60, repeat: 0 },
                    { label: '每 15 分钟', delay: 60, repeat: 900 },
                    { label: '每 1 小时', delay: 60, repeat: 3600 },
                    { label: '每天一次', delay: 60, repeat: 86400 },
                  ].map((p) => (
                    <button
                      key={p.label}
                      type="button"
                      className="btn btn-xs"
                      onClick={() => {
                        setSchedDelaySec(p.delay);
                        setSchedRepeatSec(p.repeat);
                      }}
                    >
                      {p.label}
                    </button>
                  ))}
                </div>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>空间</span>
                  <select
                    className="select mono"
                    value={schedSpaceId}
                    onChange={(e) => setSchedSpaceId(e.target.value)}
                  >
                    {spaces.map((s) => (
                      <option key={s.space_id} value={s.space_id}>
                        {s.space_id}
                      </option>
                    ))}
                  </select>
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>唤醒员工</span>
                  <select
                    className="select mono"
                    value={schedOwner}
                    onChange={(e) => setSchedOwner(e.target.value)}
                  >
                    {nodes.map((n) => (
                      <option key={n.node_id} value={n.node_id}>
                        {n.node_id}
                      </option>
                    ))}
                  </select>
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>延迟启动 (秒)</span>
                  <input
                    type="number"
                    min={0}
                    className="input mono"
                    value={schedDelaySec}
                    onChange={(e) => setSchedDelaySec(Number(e.target.value))}
                  />
                </label>
                <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                  <span>重复周期 (秒)</span>
                  <input
                    type="number"
                    min={0}
                    className="input mono"
                    value={schedRepeatSec}
                    onChange={(e) => setSchedRepeatSec(Number(e.target.value))}
                  />
                </label>
                <label
                  style={{
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 4,
                    fontSize: 11.5,
                    gridColumn: '1 / -1',
                  }}
                >
                  <span>唤醒指令内容</span>
                  <div style={{ display: 'flex', gap: 8 }}>
                    <input
                      className="input"
                      style={{ flex: 1 }}
                      value={schedContent}
                      onChange={(e) => setSchedContent(e.target.value)}
                      placeholder="例如：巡检服务器状态并简要汇报"
                    />
                    <button
                      type="submit"
                      className="btn btn-primary btn-sm"
                      disabled={creatingSched || !schedOwner || !schedContent.trim()}
                    >
                      <Plus size={13} />
                      创建
                    </button>
                  </div>
                </label>
              </form>
            )}

            {scheduledTasks.length === 0 ? (
              <div style={{ color: 'var(--text-muted)', textAlign: 'center', padding: '14px 0', fontSize: 12.5 }}>
                暂无定时唤醒任务。
              </div>
            ) : (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                {scheduledTasks.map((t) => (
                  <div
                    key={t.task_id}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 10,
                      padding: '10px 12px',
                      borderRadius: 10,
                      border: '1px solid var(--border-subtle)',
                      background: 'var(--bg-surface-subtle)',
                      flexWrap: 'wrap',
                    }}
                  >
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                        <span className={`badge ${t.enabled ? 'tone-emerald' : t.last_run_ts && t.repeat_interval_sec === 0 ? 'tone-slate' : 'tone-amber'}`}>
                          {t.enabled ? '待触发' : t.last_run_ts && t.repeat_interval_sec === 0 ? '已完成' : '已暂停'}
                        </span>
                        <span className="badge tone-blue mono">{t.space_id}</span>
                        <span className="mono" style={{ fontWeight: 700, fontSize: 12 }}>
                          {t.owner_node_id}
                        </span>
                        {t.created_by && !/^(admin|client|operator)($|_)/i.test(t.created_by) && (
                          <span className="badge tone-cyan mono" title="由 Agent 通过 MCP 自主创建">
                            Agent 自建 · {t.created_by}
                          </span>
                        )}
                        <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                          下次 {new Date(t.start_at_ts * 1000).toLocaleTimeString()}
                          {t.repeat_interval_sec >= 3600
                            ? ` · 每 ${(t.repeat_interval_sec / 3600).toFixed(t.repeat_interval_sec % 3600 === 0 ? 0 : 1)}h`
                            : t.repeat_interval_sec >= 60
                              ? ` · 每 ${Math.round(t.repeat_interval_sec / 60)}m`
                              : t.repeat_interval_sec > 0
                                ? ` · 每 ${t.repeat_interval_sec}s`
                                : ' · 单次'}
                        </span>
                      </div>
                      <div style={{ fontSize: 12.5 }}>{t.content}</div>
                    </div>
                    <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                      {onPatchSchedule && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => void onPatchSchedule(t.task_id, { enabled: !t.enabled })}
                        >
                          {t.enabled ? '⏸ 暂停' : '▶ 恢复'}
                        </button>
                      )}
                      {onCreateSchedule && (
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          title="不等待定时，立即向该员工触发一次试跑"
                          onClick={() =>
                            void onCreateSchedule({
                              space_id: t.space_id,
                              owner_node_id: t.owner_node_id,
                              content: t.content,
                              start_at_ts: Math.floor(Date.now() / 1000) + 1,
                              repeat_interval_sec: 0,
                            })
                          }
                        >
                          ▶ 立即试跑
                        </button>
                      )}
                      {onCancelSchedule && (
                        <button
                          type="button"
                          className="btn btn-xs btn-rose"
                          onClick={() => void onCancelSchedule(t.task_id)}
                        >
                          <Trash2 size={11} />
                          取消
                        </button>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </section>

          <details className="chat-process-fold">
            <summary className="chat-process-summary">
              <span>
                <Activity size={12} style={{ verticalAlign: -2, marginRight: 5 }} />
                底层协议事件脉冲流 (op 401 ~ 407)
              </span>
              <span className="chat-process-meta mono">{events.length} frames</span>
            </summary>
            <div className="chat-process-body" style={{ maxHeight: 300 }}>
              {events.length === 0 ? (
                <div style={{ color: 'var(--text-muted)', textAlign: 'center', padding: '12px 0', fontSize: 12 }}>
                  暂无实时协议帧。
                </div>
              ) : (
                events.map((ev) => {
                  const opEntry = lookupEntry(OP_CODE_DICT, ev.op, 'OP');
                  const expanded = expandedEventId === ev.id;
                  return (
                    <div
                      key={ev.id}
                      style={{
                        border: '1px solid var(--border-subtle)',
                        borderRadius: 8,
                        background: 'var(--bg-surface)',
                        padding: '7px 10px',
                        cursor: 'pointer',
                      }}
                      onClick={() => setExpandedEventId(expanded ? null : ev.id)}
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
                        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                          <span className={`badge tone-${opEntry.tone}`}>
                            {formatCodeLabel(opEntry, showRawCodes)}
                          </span>
                          <span style={{ fontSize: 12 }}>{ev.summary}</span>
                        </div>
                        <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                          seq={ev.seq} · {new Date(ev.ts * 1000).toLocaleTimeString()}
                        </span>
                      </div>
                      {expanded && (
                        <pre className="json-box" style={{ marginTop: 6 }}>
                          {JSON.stringify(ev.raw, null, 2)}
                        </pre>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </details>
        </>
      )}
        </div>
      </div>
    </div>
  );
}
