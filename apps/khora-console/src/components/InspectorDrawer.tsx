import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Brain,
  Check,
  CheckCircle2,
  Copy,
  GitBranch,
  Layers,
  Maximize2,
  MessageSquare,
  Paperclip,
  RotateCw,
  Send,
  ShieldAlert,
  Smile,
  Sparkles,
  Target,
  Trash2,
  X,
} from 'lucide-react';
import type {
  ApprovalDecision,
  ApprovalPendingPayload,
  ChatMessage,
  ConsoleMode,
  CreateGoalBody,
  CreateScheduledTaskBody,
  CreateSubtaskBody,
  DistillMemoryReq,
  DrawerKind,
  EvolutionProposal,
  FlowEdge,
  GoalWithSubtasks,
  MemCardPatchPayload,
  MemoryCard,
  NodeMeta,
  NodeMetaPatchPayload,
  NodePricing,
  NodeRecordItem,
  OffboardMemPolicy,
  PatchScheduledTaskBody,
  PhaseCode,
  ProtocolEventItem,
  ProtocolSpec,
  RelationImpression,
  RelationUpsertBody,
  ScheduledTask,
  SecurityPolicy,
  Space,
} from '../types';
import {
  APPROVAL_DECISION_DICT,
  PHASE_CODE_DICT,
  REASONING_EFFORT_DICT,
  formatCodeLabel,
  formatLifecycleComposite,
  getNodeDisplayProfile,
  lookupEntry,
} from '../dictionary';
import {
  ACCENT_PRESETS,
  FLOOR_MATERIALS,
  MIN_SHELL_H,
  MIN_SHELL_W,
  type ComponentRotation,
  type FloorMaterial,
  type FloorplanComponent,
  type FloorplanDocument,
  clampShellEntranceX,
  getCatalogItem,
  normalizeRotation,
} from '../floorplanSchema';
import { GuardrailsView } from './GuardrailsView';
import { MemoryView } from './MemoryView';
import {
  FlowsView,
  type HumanPerspectiveMode,
  type SettingsSubTab,
  type WorldGuardrailsSnapshot,
  type WorldWebhookEndpoint,
} from './FlowsView';
import type { WorldArtifactItem, WorldDigestSnapshot, WorldSkillPlaybook, WorldSkinId } from '../worldSkins';
import { GoalsView } from './GoalsView';
import { AgentRecordsView } from './AgentRecordsView';
import { KhoraRestClient, formatAttachmentTag, parseAttachmentTags, type MediaRecord } from '../khoraClient';
import { MarkdownBlock } from './MarkdownBlock';
import { NodeMetaEditor } from './NodeMetaEditor';
import {
  type AvatarBindingsMap,
  resolveAvatarSelection,
} from '../avatarPresets';
import {
  type AgentConnectionProfile,
  getAccessBadgeText,
  getAccessShortTag,
  inferFallbackAgentProfile,
} from '../agentProfiles';
import type { SpriteActionPack } from '../spritePacks';
import type { GlbModelMeta } from '../three/glbModelStore';
import {
  AvatarPicker,
  AvatarPortrait,
  type AvatarPickerValue,
  getChibiPoseForNodeState,
} from './AvatarPicker';

interface InspectorDrawerProps {
  openDrawer: DrawerKind;
  onClose: () => void;
  onSwitchDrawer: (kind: DrawerKind) => void;
  mode: ConsoleMode;
  liveOnly?: boolean;
  wsConnected?: boolean;
  initialSettingsTab?: SettingsSubTab;
  onDisconnectLive?: () => void;
  nodes: NodeMeta[];
  spaces: Space[];
  flows: FlowEdge[];
  approvals: ApprovalPendingPayload[];
  memoryCards: MemoryCard[];
  proposals: EvolutionProposal[];
  messages: ChatMessage[];
  events: ProtocolEventItem[];
  spec: ProtocolSpec | null;
  hubUrl: string;
  token: string;
  showRawCodes: boolean;
  selectedNodeId: string;
  onSelectNode: (nodeId: string) => void;
  activePhaseByNode: Record<string, PhaseCode | undefined>;
  chatFocusSignal?: number;
  teamFeedFocusSignal?: number;
  initialNodeSubTab?: 'terminal' | 'records' | 'params';
  recordsFocusSignal?: number;
  metaFocusSignal?: number;
  onNodeSubTabChange?: (tab: 'terminal' | 'records' | 'params') => void;
  nodeRecords?: NodeRecordItem[];
  nodeRecordsLoading?: boolean;
  nodeRecordsHasMore?: boolean;
  nodeRecordsNextBeforeSeq?: number | null;
  onRefreshNodeRecords?: (nodeId: string) => void | Promise<void>;
  onLoadMoreNodeRecords?: (nodeId: string, beforeSeq: number) => void | Promise<void>;
  avatarBindings: AvatarBindingsMap;
  avatarPickerFocusSignal?: number;
  spritePacks?: SpriteActionPack[];
  spriteClipUrls?: Record<string, string>;
  onOpenSpritePackManager?: (onSelectPack?: (packId: string) => void, targetLabel?: string) => void;
  glbModels?: GlbModelMeta[];
  glbModelUrls?: Record<string, string>;
  onImportGlbFile?: (file: File) => Promise<GlbModelMeta | null>;
  onRotateGlbYaw?: (modelId: string) => void;
  onDeleteGlbModel?: (modelId: string) => void;
  onUpdateNodeAvatar: (nodeId: string, next: AvatarPickerValue) => void;
  onUpdateWorkstationAvatar: (compId: string, next: AvatarPickerValue) => void;
  // Floorplan / Ext Store
  floorplan: FloorplanDocument;
  extDocVersion: number;
  extSyncStatus: 'local' | 'saving' | 'synced' | 'error';
  extLastSavedAt: number | null;
  onReloadFloorplanFromEngine: () => Promise<void>;
  onForceSaveFloorplan: () => Promise<void>;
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
  onCommitShellChange: (nextShell: FloorplanDocument['shell']) => void;
  onFitViewport: () => void;
  onClearSelectedComponent: () => void;
  selectedComponent: FloorplanComponent | null;
  onUpdateComponent: (compId: string, patch: Partial<FloorplanComponent>) => void;
  onDuplicateComponent: (compId: string) => void;
  onDeleteComponent: (compId: string) => void;
  // Engine actions
  onSendChat: (spaceId: string, nodeId: string, text: string) => void;
  onWakeNode?: (nodeId: string) => Promise<void>;
  onRecoverNode?: (nodeId: string) => Promise<void>;
  onCancelNodeTurn?: (nodeId: string) => Promise<void>;
  onDrainNode?: (nodeId: string) => Promise<void>;
  onUndrainNode?: (nodeId: string) => Promise<void>;
  drainingNodeIds?: Record<string, boolean>;
  onWakeAllSleeping?: () => Promise<void>;
  onUpdateMetric: (nodeId: string, metricId: string, value: number) => Promise<void>;
  onResolveApproval: (approvalId: string, decision: ApprovalDecision) => Promise<void>;
  onPatchNodeMeta: (nodeId: string, patch: NodeMetaPatchPayload) => Promise<void>;
  onOffboardNode: (
    nodeId: string,
    policy: OffboardMemPolicy,
    targetNodeId?: string,
  ) => Promise<void>;
  onDemoTriggerApproval: (nodeId: string) => void;
  onPatchCard: (cardId: string, patch: MemCardPatchPayload) => Promise<void>;
  onDeleteCard: (cardId: string) => Promise<void>;
  onProposeEvolution: (nodeId: string) => Promise<void>;
  onResolveProposal: (proposalId: string, decision: 0 | 1) => Promise<void>;
  onRollbackProposal?: (proposalId: string) => Promise<void>;
  onDeleteProposal?: (proposalId: string) => Promise<void>;
  worldSkills?: WorldSkillPlaybook[];
  onDeleteSkill?: (skillId: string) => Promise<void>;
  onCreateFlow: (edge: FlowEdge) => Promise<void>;
  onDeleteFlow: (flowId: string) => Promise<void>;
  onSaveConnection: (hubUrl: string, token: string) => Promise<void>;
  // Living World + Security/Pricing/Schedules/Relations
  agentProfilesMap?: Record<string, AgentConnectionProfile>;
  onOpenConnectionKit?: (nodeId: string) => void;
  nodeSecurityMap?: Record<string, SecurityPolicy>;
  nodePricingMap?: Record<string, NodePricing>;
  scheduledTasks?: ScheduledTask[];
  nodeRelationsMap?: Record<string, RelationImpression[]>;
  onSaveNodeSecurity?: (nodeId: string, policy: SecurityPolicy) => Promise<void>;
  onSaveNodePricing?: (nodeId: string, pricing: NodePricing) => Promise<void>;
  onCreateSchedule?: (body: CreateScheduledTaskBody) => Promise<void>;
  onPatchSchedule?: (taskId: string, body: PatchScheduledTaskBody) => Promise<void>;
  onCancelSchedule?: (taskId: string) => Promise<void>;
  onUpsertRelation?: (
    nodeId: string,
    targetNodeId: string,
    body: RelationUpsertBody,
  ) => Promise<void>;
  onReflectRelation?: (nodeId: string, targetNodeId: string) => Promise<void>;
  onToggleSpaceMembership?: (spaceId: string, nodeId: string, join: boolean) => Promise<void>;
  // Goal DAG Board & Long-Term Knowledge Distillation
  goals?: GoalWithSubtasks[];
  worldDigest?: WorldDigestSnapshot | null;
  onRefreshWorldDigest?: (hours?: number) => Promise<void>;
  worldArtifacts?: WorldArtifactItem[];
  onDeleteArtifact?: (artifactId: string) => Promise<void>;
  onRefreshGoals?: () => Promise<void>;
  onCreateGoal?: (body: CreateGoalBody) => Promise<void>;
  onLaunchUnattendedMission?: (input: {
    goal: CreateGoalBody;
    initialSubtask?: CreateSubtaskBody;
    autoPlan?: boolean;
  }) => Promise<void>;
  onPlanGoal?: (goalId: string) => Promise<void>;
  onCreateRecurringGoal?: (input: {
    space_id: string;
    objective: string;
    acceptance_criteria?: string;
    repeat_interval_sec: number;
    owner_node_id?: string;
  }) => Promise<void>;
  onAddSubtask?: (goalId: string, body: CreateSubtaskBody) => Promise<void>;
  onAdvanceGoal?: (goalId: string) => Promise<void>;
  onDistillKnowledge?: (req: DistillMemoryReq) => Promise<void>;
}

const DRAWER_TITLES: Record<
  Exclude<DrawerKind, null>,
  { title: string; subtitle: string; rawSubtitle: string }
> = {
  chat: {
    title: '对话与协作实况',
    subtitle: '查看全员互动来龙去脉，或向指定员工发指令',
    rawSubtitle: 'NODE TERMINAL // OP 201 · 403 · 105',
  },
  guardrails: {
    title: '安全与审批',
    subtitle: '高危操作人工确认与工具权限白名单',
    rawSubtitle: 'GUARDRAILS // OP 404 · 209 · 105',
  },
  memory: {
    title: '记忆与成长',
    subtitle: '员工长期记忆卡片与人设自主成长记录',
    rawSubtitle: 'HIPPO MATRIX // TIER 0-2 · BIT 2 · DISTILL',
  },
  flows: {
    title: '连接与系统设置',
    subtitle: '云端引擎状态、自动接力规则与定时任务',
    rawSubtitle: 'FLOW ROUTER & /V1/EXT STORE',
  },
  goals: {
    title: '任务与目标看板',
    subtitle: '多员工协同目标拆解、自动验收与知识沉淀',
    rawSubtitle: 'GOAL DAG // AUTO-VERIFY · SELF-HEAL · DISTILL',
  },
  inspector: {
    title: '房间与设施属性',
    subtitle: '调整当前选中房间或办公设施布局',
    rawSubtitle: 'BUILD INSPECTOR // FLOORPLAN V3',
  },
};

export function InspectorDrawer(props: InspectorDrawerProps) {
  const {
    openDrawer,
    onClose,
    mode,
  liveOnly = false,
  wsConnected = false,
  initialSettingsTab = 'connect',
  onDisconnectLive,
    nodes,
    spaces,
    flows,
    approvals,
    memoryCards,
    proposals,
    messages,
    events,
    spec,
    hubUrl,
    token,
    showRawCodes,
    selectedNodeId,
    onSelectNode,
    activePhaseByNode,
    chatFocusSignal,
    teamFeedFocusSignal = 0,
    initialNodeSubTab,
    recordsFocusSignal,
    metaFocusSignal,
    onNodeSubTabChange,
    nodeRecords = [],
    nodeRecordsLoading = false,
    nodeRecordsHasMore = false,
    nodeRecordsNextBeforeSeq = null,
    onRefreshNodeRecords,
    onLoadMoreNodeRecords,
    avatarBindings,
    avatarPickerFocusSignal,
    spritePacks = [],
    spriteClipUrls = {},
    onOpenSpritePackManager,
    glbModels = [],
    glbModelUrls = {},
    onImportGlbFile,
    onRotateGlbYaw,
    onDeleteGlbModel,
    onUpdateNodeAvatar,
    onUpdateWorkstationAvatar,
    floorplan,
    extDocVersion,
    extSyncStatus,
    extLastSavedAt,
    onReloadFloorplanFromEngine,
    onForceSaveFloorplan,
    worldGuardrails,
    onToggleAutonomyPaused,
    onToggleRequireIndependentVerify,
    onSaveDailyCostLimits,
    onRefreshGuardrails,
    onSetNodeBudgetOverride,
    worldWebhooks = [],
    onSaveWebhooks,
    onTestWebhooks,
    activeWorldSkinId,
    onChangeWorldSkin,
    onTickWorldLaws,
    perspectiveMode,
    participantName,
    onChangePerspective,
    onCommitShellChange,
    onFitViewport,
    onClearSelectedComponent,
    selectedComponent,
    onUpdateComponent,
    onDuplicateComponent,
    onDeleteComponent,
    onSendChat,
    onUpdateMetric,
    onResolveApproval,
    onPatchNodeMeta,
    onWakeNode,
    onRecoverNode,
    onCancelNodeTurn,
    onDrainNode,
    onUndrainNode,
    drainingNodeIds,
    onWakeAllSleeping,
    onOffboardNode,
    onDemoTriggerApproval,
    onPatchCard,
    onDeleteCard,
    onProposeEvolution,
    onResolveProposal,
    onRollbackProposal,
    onDeleteProposal,
    worldSkills = [],
    onDeleteSkill,
    onCreateFlow,
    onDeleteFlow,
    onSaveConnection,
    agentProfilesMap = {},
    onOpenConnectionKit,
    nodeSecurityMap = {},
    nodePricingMap = {},
    scheduledTasks = [],
    nodeRelationsMap = {},
    onSaveNodeSecurity,
    onSaveNodePricing,
    onCreateSchedule,
    onPatchSchedule,
    onCancelSchedule,
    onUpsertRelation,
    onReflectRelation,
    onToggleSpaceMembership,
    goals = [],
    worldDigest = null,
    onRefreshWorldDigest,
    worldArtifacts = [],
    onDeleteArtifact,
    onRefreshGoals,
    onCreateGoal,
    onLaunchUnattendedMission,
    onPlanGoal,
    onCreateRecurringGoal,
    onAddSubtask,
    onAdvanceGoal,
    onDistillKnowledge,
  } = props;

  // Chat drawer internal state
  const [teamFeedMode, setTeamFeedMode] = useState<boolean>(true);
  const [showSystemActions, setShowSystemActions] = useState<boolean>(false);
  const [drawerExpanded, setDrawerExpanded] = useState<boolean>(false);

  const splitThinkingFromDialogue = (
    rawContent: string,
    phases?: ChatMessage['phases'],
  ): { cleanText: string; processPhases: NonNullable<ChatMessage['phases']> } => {
    const extraThinking: NonNullable<ChatMessage['phases']> = [];
    const cleaned = (rawContent || '')
      .replace(/<(think|thought|reasoning)>([\s\S]*?)<\/\1>/gi, (_m, _tag, body: string) => {
        const t = String(body || '').trim();
        if (t) extraThinking.push({ phase_code: 1 as const, text: t });
        return '';
      })
      .trim();
    const basePhases = (phases ?? []).filter(
      (seg) => seg.phase_code !== 0 && seg.text.trim().length > 0,
    );
    return {
      cleanText: cleaned,
      processPhases: [...basePhases, ...extraThinking],
    };
  };
  const [nodeSubTab, setNodeSubTab] = useState<'terminal' | 'records' | 'params'>(
    initialNodeSubTab ?? 'terminal',
  );
  const [chatSpaceId, setChatSpaceId] = useState<string>('sp_team');
  const [chatInput, setChatInput] = useState('');
  const [pendingAttachments, setPendingAttachments] = useState<MediaRecord[]>([]);
  const [uploadingMedia, setUploadingMedia] = useState(false);
  const [uploadError, setUploadError] = useState<string | null>(null);
  const [showStickerPicker, setShowStickerPicker] = useState(false);
  const [stickerLibrary, setStickerLibrary] = useState<MediaRecord[]>([]);
  const [showChatAvatarPicker, setShowChatAvatarPicker] = useState(false);
  const [avatarHighlightPulse, setAvatarHighlightPulse] = useState(false);
  const chatScrollRef = useRef<HTMLDivElement | null>(null);
  const chatInputRef = useRef<HTMLInputElement | null>(null);
  const fileUploadInputRef = useRef<HTMLInputElement | null>(null);
  const stickerUploadInputRef = useRef<HTMLInputElement | null>(null);
  const inspectorAvatarRef = useRef<HTMLDivElement | null>(null);

  const mediaClient = useMemo(
    () => (mode === 'live' && hubUrl ? new KhoraRestClient(hubUrl, token) : null),
    [mode, hubUrl, token],
  );

  const handleUploadFiles = async (
    files: FileList | File[],
    forcedKind?: 'image' | 'sticker' | 'file',
  ) => {
    if (!mediaClient) {
      setUploadError('当前处于演示模式，连接真实引擎后支持上传附件与表情包');
      return;
    }
    const list = Array.from(files);
    if (list.length === 0) return;
    setUploadingMedia(true);
    setUploadError(null);
    try {
      const uploaded: MediaRecord[] = [];
      for (const f of list) {
        const inferredKind: 'image' | 'sticker' | 'file' =
          forcedKind ?? (f.type.startsWith('image/') ? 'image' : 'file');
        const rec = await mediaClient.uploadMediaFile(f, {
          filename: f.name || (inferredKind === 'image' ? 'paste.png' : 'attachment.bin'),
          kind: inferredKind,
          sourceChannel: 'console',
        });
        uploaded.push(rec);
      }
      setPendingAttachments((prev) => [...prev, ...uploaded]);
      if (forcedKind === 'sticker') {
        setStickerLibrary((prev) => [...uploaded, ...prev]);
        setShowStickerPicker(false);
      }
    } catch (err) {
      setUploadError(err instanceof Error ? err.message : '上传失败');
    } finally {
      setUploadingMedia(false);
    }
  };

  const toggleStickerPicker = () => {
    const next = !showStickerPicker;
    setShowStickerPicker(next);
    if (next && mediaClient) {
      void mediaClient
        .listMediaFiles('sticker', 24)
        .then((res) => setStickerLibrary(res.files || []))
        .catch(() => {});
    }
  };

  // Component inspector internal JSON state
  const [propsJsonText, setPropsJsonText] = useState('{}');
  const [propsJsonError, setPropsJsonError] = useState<string | null>(null);

  // Room shell area numeric drafts
  const [shellWInput, setShellWInput] = useState<string>(() => String(floorplan.shell.w));
  const [shellHInput, setShellHInput] = useState<string>(() => String(floorplan.shell.h));
  const [shellEntranceInput, setShellEntranceInput] = useState<string>(() =>
    String(floorplan.shell.entrance_x),
  );

  useEffect(() => {
    setShellWInput(String(floorplan.shell.w));
    setShellHInput(String(floorplan.shell.h));
    setShellEntranceInput(String(floorplan.shell.entrance_x));
  }, [floorplan.shell.w, floorplan.shell.h, floorplan.shell.entrance_x]);

  const activeNode = useMemo(
    () => nodes.find((n) => n.node_id === selectedNodeId) ?? nodes[0] ?? null,
    [nodes, selectedNodeId],
  );

  const spritePackMap = useMemo(() => {
    const map = new Map<string, SpriteActionPack>();
    for (const p of spritePacks) map.set(p.id, p);
    return map;
  }, [spritePacks]);

  const glbModelMap = useMemo(() => {
    const map = new Map<string, GlbModelMeta>();
    for (const m of glbModels) map.set(m.id, m);
    return map;
  }, [glbModels]);

  // Sync chatSpaceId automatically to the space containing activeNode
  useEffect(() => {
    if (!activeNode) return;
    const memberSpace = spaces.find(
      (s) => s.space_type === 1 && s.member_ids.includes(activeNode.node_id),
    );
    if (memberSpace) {
      setChatSpaceId(memberSpace.space_id);
    } else if (spaces.length > 0 && !spaces.some((s) => s.space_id === chatSpaceId)) {
      setChatSpaceId(spaces[0].space_id);
    }
  }, [activeNode, spaces, chatSpaceId]);

  useEffect(() => {
    if (!selectedComponent) return;
    setPropsJsonText(JSON.stringify(selectedComponent.custom_props ?? {}, null, 2));
    setPropsJsonError(null);
  }, [selectedComponent]);

  const isWorldPulseText = (raw?: string | null): boolean => {
    const t = (raw || '').trim();
    return t.startsWith('{') && (t.includes('"pulse":true') || t.includes('"pulse": true'));
  };

  const formatTriggerExcerpt = (raw?: string | null): string | null => {
    if (!raw) return null;
    if (isWorldPulseText(raw)) return '后台自主巡检脉冲';
    return raw;
  };

  const isHiddenBackgroundChatMessage = (m: ChatMessage): boolean => {
    if (m.role === 'system') return true;
    if (m.from_id === 'world_pulse' || isWorldPulseText(m.content)) return true;
    if (
      m.role === 'assistant' &&
      !m.streaming &&
      !m.content.trim() &&
      (!m.phases || m.phases.length === 0)
    ) {
      return true;
    }
    return false;
  };

  const nodeMessages = useMemo(() => {
    if (!activeNode) return [];
    return messages
      .filter(
        (m) =>
          (showSystemActions || !isHiddenBackgroundChatMessage(m)) &&
          (m.node_id === activeNode.node_id ||
            m.target_node_id === activeNode.node_id ||
            m.from_id === activeNode.node_id),
      )
      .sort((a, b) => a.ts - b.ts);
  }, [messages, activeNode, showSystemActions]);

  const teamMessages = useMemo(() => {
    return messages
      .filter((m) => showSystemActions || !isHiddenBackgroundChatMessage(m))
      .sort((a, b) => a.ts - b.ts);
  }, [messages, showSystemActions]);

  const resolveActorDisplay = (id?: string | null): string => {
    if (!id) return '系统';
    if (id === 'world_pulse') return '定时脉冲';
    if (id === 'operator' || id === 'client' || id.startsWith('admin')) {
      return perspectiveMode === 'participant' && participantName?.trim()
        ? participantName.trim()
        : '我';
    }
    if (id === 'world' || id === 'system') return '系统';
    if (id.startsWith('sched')) return '定时调度';
    const custom = avatarBindings[id]?.display_name;
    if (custom) return custom;
    const found = nodes.find((n) => n.node_id === id);
    if (found) {
      return getNodeDisplayProfile(found.node_id, found.core_payload.essence).shortName;
    }
    return id;
  };

  useEffect(() => {
    if (openDrawer === 'chat' && (teamFeedMode || nodeSubTab === 'terminal') && chatScrollRef.current) {
      chatScrollRef.current.scrollTop = chatScrollRef.current.scrollHeight;
    }
  }, [teamMessages.length, nodeMessages.length, openDrawer, nodeSubTab, teamFeedMode]);

  useEffect(() => {
    onNodeSubTabChange?.(nodeSubTab);
  }, [nodeSubTab, onNodeSubTabChange]);

  useEffect(() => {
    if (!teamFeedFocusSignal || openDrawer !== 'chat') return;
    setTeamFeedMode(true);
  }, [teamFeedFocusSignal, openDrawer]);

  useEffect(() => {
    if (!chatFocusSignal || openDrawer !== 'chat') return;
    setTeamFeedMode(false);
    setNodeSubTab('terminal');
    const timer = window.setTimeout(() => {
      chatInputRef.current?.focus();
    }, 45);
    return () => window.clearTimeout(timer);
  }, [chatFocusSignal, openDrawer]);

  useEffect(() => {
    if (!recordsFocusSignal || openDrawer !== 'chat') return;
    setTeamFeedMode(false);
    setNodeSubTab('records');
  }, [recordsFocusSignal, openDrawer]);

  useEffect(() => {
    if (!metaFocusSignal || openDrawer !== 'chat') return;
    setTeamFeedMode(false);
    setNodeSubTab('params');
  }, [metaFocusSignal, openDrawer]);

  useEffect(() => {
    if (!avatarPickerFocusSignal || openDrawer !== 'inspector') return;
    const timer = window.setTimeout(() => {
      inspectorAvatarRef.current?.scrollIntoView({ behavior: 'smooth', block: 'center' });
      setAvatarHighlightPulse(true);
    }, 70);
    const clearPulse = window.setTimeout(() => {
      setAvatarHighlightPulse(false);
    }, 1450);
    return () => {
      window.clearTimeout(timer);
      window.clearTimeout(clearPulse);
    };
  }, [avatarPickerFocusSignal, openDrawer]);

  if (!openDrawer) return null;

  const headerMeta = DRAWER_TITLES[openDrawer];
  const nodePendingApprovals = activeNode
    ? approvals.filter((a) => a.node_id === activeNode.node_id)
    : [];

  const handleChatSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const text = chatInput.trim();
    if ((!text && pendingAttachments.length === 0) || !activeNode) return;
    const attachmentLines = pendingAttachments.map((att) => formatAttachmentTag(att));
    const composed = [text, ...attachmentLines].filter(Boolean).join('\n');
    onSendChat(chatSpaceId, activeNode.node_id, composed);
    setChatInput('');
    setPendingAttachments([]);
    setUploadError(null);
    setShowStickerPicker(false);
  };

  const handleApplyCustomProps = () => {
    if (!selectedComponent) return;
    try {
      const parsed: unknown = JSON.parse(propsJsonText || '{}');
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
        setPropsJsonError('custom_props 必须是 JSON 对象 ({ ... })');
        return;
      }
      setPropsJsonError(null);
      onUpdateComponent(selectedComponent.id, {
        custom_props: parsed as Record<string, unknown>,
      });
    } catch (err) {
      setPropsJsonError(err instanceof Error ? err.message : 'JSON 解析失败');
    }
  };

  const handleExpandShell = (dir: 'w' | 'e' | 'n' | 's') => {
    const s = floorplan.shell;
    let nextX = s.x;
    let nextY = s.y;
    let nextW = s.w;
    let nextH = s.h;
    if (dir === 'w') {
      nextX = s.x - 240;
      nextW = s.w + 240;
    } else if (dir === 'e') {
      nextW = s.w + 240;
    } else if (dir === 'n') {
      nextY = s.y - 200;
      nextH = s.h + 200;
    } else {
      nextH = s.h + 200;
    }
    onCommitShellChange({
      x: nextX,
      y: nextY,
      w: nextW,
      h: nextH,
      entrance_x: clampShellEntranceX(nextX, nextW, s.entrance_x),
    });
  };

  const commitShellWidth = (raw: string, enforceMin: boolean) => {
    const num = Number(raw);
    if (!Number.isFinite(num)) {
      if (enforceMin) setShellWInput(String(floorplan.shell.w));
      return;
    }
    if (!enforceMin && num < MIN_SHELL_W) return;
    const nextW = Math.max(MIN_SHELL_W, Math.round(num));
    const s = floorplan.shell;
    if (nextW === s.w) {
      if (enforceMin) setShellWInput(String(s.w));
      return;
    }
    onCommitShellChange({
      ...s,
      w: nextW,
      entrance_x: clampShellEntranceX(s.x, nextW, s.entrance_x),
    });
  };

  const commitShellHeight = (raw: string, enforceMin: boolean) => {
    const num = Number(raw);
    if (!Number.isFinite(num)) {
      if (enforceMin) setShellHInput(String(floorplan.shell.h));
      return;
    }
    if (!enforceMin && num < MIN_SHELL_H) return;
    const nextH = Math.max(MIN_SHELL_H, Math.round(num));
    const s = floorplan.shell;
    if (nextH === s.h) {
      if (enforceMin) setShellHInput(String(s.h));
      return;
    }
    onCommitShellChange({
      ...s,
      h: nextH,
    });
  };

  const commitShellEntrance = (raw: string, enforceClamp: boolean) => {
    const num = Number(raw);
    const s = floorplan.shell;
    if (!Number.isFinite(num)) {
      if (enforceClamp) setShellEntranceInput(String(s.entrance_x));
      return;
    }
    const minE = s.x + 100;
    const maxE = s.x + s.w - 100;
    if (!enforceClamp && (num < minE || num > maxE)) return;
    const nextE = clampShellEntranceX(s.x, s.w, num);
    if (nextE === s.entrance_x) {
      if (enforceClamp) setShellEntranceInput(String(s.entrance_x));
      return;
    }
    onCommitShellChange({
      ...s,
      entrance_x: nextE,
    });
  };

  return (
    <aside
      className={`glass-drawer ${
        drawerExpanded
          ? 'drawer-expanded'
          : openDrawer === 'flows' ||
              openDrawer === 'goals' ||
              (openDrawer === 'chat' && !teamFeedMode && (nodeSubTab === 'records' || nodeSubTab === 'params'))
            ? 'drawer-wide'
            : ''
      }`}
      style={
        openDrawer === 'flows'
          ? { width: 'min(1060px, calc(100vw - 28px))', maxWidth: 'calc(100vw - 28px)' }
          : undefined
      }
      role="dialog"
      aria-label={headerMeta.title}
    >
      <div className="drawer-header">
        <div className="drawer-title-group">
          <div className="drawer-title-row">
            {openDrawer === 'chat' && <MessageSquare size={15} className="accent-cyan" />}
            {openDrawer === 'guardrails' && <ShieldAlert size={15} className="accent-amber" />}
            {openDrawer === 'memory' && <Brain size={15} className="accent-violet" />}
            {openDrawer === 'flows' && <GitBranch size={15} className="accent-cyan" />}
            {openDrawer === 'goals' && <Target size={15} className="accent-cyan" />}
            {openDrawer === 'inspector' && <Layers size={15} className="accent-emerald" />}
            <span className="drawer-title">{headerMeta.title}</span>
          </div>
          {openDrawer !== 'chat' && (
            <div className={`drawer-subtitle ${showRawCodes ? 'mono' : ''}`}>
              {showRawCodes ? headerMeta.rawSubtitle : headerMeta.subtitle}
            </div>
          )}
        </div>
        <div style={{ display: 'flex', alignItems: 'center', gap: 4 }}>
          {openDrawer !== 'flows' && (
            <button
              type="button"
              className="icon-btn"
              onClick={() => setDrawerExpanded((v) => !v)}
              title={drawerExpanded ? '恢复默认宽度' : '宽屏展开（更方便看对话与轨迹）'}
            >
              <Maximize2 size={14} />
            </button>
          )}
          <button type="button" className="icon-btn" onClick={onClose} title="关闭抽屉">
            <X size={15} />
          </button>
        </div>
      </div>

      <div className="drawer-body">
        {/* 1. TEAM LIVE FEED & NODE CHAT */}
        {openDrawer === 'chat' && (
          <div className="drawer-chat-shell">
            {/* Quick Switcher Rail: 全员实况 first, then each employee */}
            <div className="node-switcher-row">
              <button
                type="button"
                className={`node-chip node-chip-team ${teamFeedMode ? 'active' : ''}`}
                onClick={() => setTeamFeedMode(true)}
                title="在一个时间线里看所有员工的对话、任务触发和自主动作"
              >
                <span>🌐 全员实况</span>
                {nodes.some((n) => n.lifecycle_state === 3) && (
                  <span className="status-dot tone-cyan is-pulse" />
                )}
              </button>
              {nodes.map((n) => {
                const prof = getNodeDisplayProfile(n.node_id, n.core_payload.essence);
                const isActive = !teamFeedMode && activeNode?.node_id === n.node_id;
                const st = formatLifecycleComposite(n.lifecycle_state, n.reason_code, false);
                const av = resolveAvatarSelection(null, avatarBindings, n.node_id);
                const chipPack = av.spritePackId ? (spritePackMap.get(av.spritePackId) ?? null) : null;
                const chipGlb = av.model3dId ? (glbModelMap.get(av.model3dId) ?? null) : null;
                const customName = avatarBindings[n.node_id]?.display_name;
                return (
                  <button
                    key={n.node_id}
                    type="button"
                    className={`node-chip ${isActive ? 'active' : ''}`}
                    onClick={() => {
                      setTeamFeedMode(false);
                      onSelectNode(n.node_id);
                    }}
                  >
                    {av.isBuiltIn || av.customUrl || chipPack || av.model3dId ? (
                      <AvatarPortrait
                        presetId={av.presetId}
                        customUrl={av.customUrl}
                        spritePack={chipPack}
                        spriteClipUrls={spriteClipUrls}
                        model3dId={av.model3dId}
                        glbModelName={chipGlb?.name}
                        alt={customName || prof.shortName}
                        monogram={av.preset?.monogram || prof.avatarText}
                        accent={av.preset?.accent || prof.accentColor}
                        size={22}
                        pose={getChibiPoseForNodeState(n.lifecycle_state, n.reason_code)}
                        showBase={false}
                        className="chip-avatar-mini"
                      />
                    ) : (
                      <span className={`status-dot tone-${st.tone}`} />
                    )}
                    <span className="mono">{customName || prof.shortName}</span>
                  </button>
                );
              })}
              <button
                type="button"
                className={`btn btn-xs ${showSystemActions ? 'btn-primary' : ''}`}
                style={{ marginLeft: 'auto', flexShrink: 0 }}
                onClick={() => setShowSystemActions((v) => !v)}
                title="切换是否显示环境感知与动作流水提示"
              >
                {showSystemActions ? '隐藏系统动态' : '显示系统动态'}
              </button>
              {onWakeAllSleeping && nodes.some((n) => n.lifecycle_state === 5) && (
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  style={{ flexShrink: 0 }}
                  onClick={() => void onWakeAllSleeping()}
                  title="一键唤醒所有处于休眠待机状态的员工"
                >
                  ☀️ 唤醒休眠 ({nodes.filter((n) => n.lifecycle_state === 5).length})
                </button>
              )}
            </div>

            {teamFeedMode ? (
              <>
                <div ref={chatScrollRef} className="chat-stream">
                  {teamMessages.length === 0 ? (
                    <div className="empty-hint">
                      <div style={{ fontSize: 13, fontWeight: 600, marginBottom: 4 }}>
                        🌐 全员协作实况
                      </div>
                      <div>所有老板指令、目标任务派发与员工之间的实时对话，都会在这里按时间顺序展示并标明触发原因。</div>
                    </div>
                  ) : (
                    teamMessages.map((msg) => {
                      if (msg.role === 'system' && msg.trigger_kind === 'action') {
                        return (
                          <div key={msg.id} className="chat-action-pill">
                            <span className="chat-action-pill-who">{resolveActorDisplay(msg.node_id)}</span>
                            <span className="chat-action-pill-text">{msg.content}</span>
                            <span className="chat-action-pill-time mono">
                              {new Date(msg.ts * 1000).toLocaleTimeString()}
                            </span>
                          </div>
                        );
                      }
                      const senderName =
                        msg.role === 'user'
                          ? resolveActorDisplay(msg.from_id || 'operator')
                          : resolveActorDisplay(msg.node_id);
                      const targetName =
                        msg.role === 'user'
                          ? resolveActorDisplay(msg.target_node_id || msg.node_id)
                          : msg.target_node_id
                            ? resolveActorDisplay(msg.target_node_id)
                            : null;
                      const causeBadge =
                        msg.trigger_kind === 'goal'
                          ? { text: '🎯 目标任务', tone: 'cyan' }
                          : msg.trigger_kind === 'peer'
                            ? { text: '💬 同事呼叫', tone: 'violet' }
                            : msg.trigger_kind === 'schedule'
                              ? { text: '⏰ 定时触发', tone: 'amber' }
                              : msg.trigger_kind === 'operator'
                                ? { text: '👤 我的指令', tone: 'emerald' }
                                : null;

                      return (
                        <div key={msg.id} className={`chat-bubble role-${msg.role} is-team-bubble`}>
                          <div className="chat-bubble-meta">
                            <span className="chat-meta-route">
                              <strong>{senderName}</strong>
                              {targetName && targetName !== senderName && (
                                <span className="chat-meta-arrow"> → {targetName}</span>
                              )}
                              {causeBadge && (
                                <span className={`chat-cause-tag tone-${causeBadge.tone}`}>
                                  {causeBadge.text}
                                </span>
                              )}
                            </span>
                            <span className="mono">{new Date(msg.ts * 1000).toLocaleTimeString()}</span>
                          </div>

                          {msg.role === 'assistant' && (msg.trigger_label || msg.trigger_excerpt) && (
                            <div className="chat-cause-ribbon">
                              <span className="chat-cause-ribbon-label">
                                ↳ {isWorldPulseText(msg.trigger_excerpt) ? '自主巡检触发' : msg.trigger_label || '触发原因'}
                              </span>
                              {formatTriggerExcerpt(msg.trigger_excerpt) && (
                                <span className="chat-cause-ribbon-excerpt">
                                  ：{formatTriggerExcerpt(msg.trigger_excerpt)}
                                </span>
                              )}
                            </div>
                          )}

                          {(() => {
                            const { cleanText, processPhases } = splitThinkingFromDialogue(
                              msg.content,
                              msg.phases,
                            );
                            const thinkSteps = processPhases.filter((s) => s.phase_code === 1).length;
                            const toolSteps = processPhases.filter((s) => s.phase_code === 2).length;
                            const summaryParts: string[] = [];
                            if (thinkSteps > 0) summaryParts.push(`${thinkSteps} 段思考`);
                            if (toolSteps > 0) summaryParts.push(`${toolSteps} 次工具`);
                            if (summaryParts.length === 0 && processPhases.length > 0) {
                              summaryParts.push(`${processPhases.length} 步过程`);
                            }
                            return (
                              <>
                                {processPhases.length > 0 && (
                                  <details className="chat-process-fold">
                                    <summary className="chat-process-summary">
                                      <span>💭 思考与执行过程（已折叠）</span>
                                      <span className="chat-process-meta mono">
                                        {summaryParts.join(' · ')}
                                      </span>
                                    </summary>
                                    <div className="chat-process-body">
                                      {processPhases.map((seg, i) => {
                                        const ph = lookupEntry(PHASE_CODE_DICT, seg.phase_code);
                                        return (
                                          <div key={i} className={`phase-chip tone-${ph.tone}`}>
                                            <span className="phase-tag mono">
                                              {ph.shortLabel || ph.label}
                                            </span>
                                            <span className="phase-chip-text">{seg.text}</span>
                                          </div>
                                        );
                                      })}
                                    </div>
                                  </details>
                                )}
                                {cleanText ? (
                                  <MarkdownBlock text={cleanText} className="chat-bubble-text" />
                                ) : msg.streaming ? (
                                  <div className="streaming-indicator">
                                    ⚙️ 正在思考与执行工具，稍候输出回复…
                                  </div>
                                ) : null}
                              </>
                            );
                          })()}

                          {msg.streaming && msg.content.trim().length > 0 && (
                            <div className="streaming-indicator">
                              正在回复
                              {activePhaseByNode[msg.node_id] !== undefined
                                ? ` · ${lookupEntry(PHASE_CODE_DICT, activePhaseByNode[msg.node_id]!).label}`
                                : ''}
                              ...
                            </div>
                          )}

                          {msg.usage && showRawCodes && (
                            <div className="chat-usage mono">
                              in:{msg.usage.in_tokens} (cache:{msg.usage.cached_in_tokens}) · out:
                              {msg.usage.out_tokens} · {msg.usage.latency_ms}ms
                            </div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>

                {activeNode && (() => {
                  const targetSleeping = activeNode.lifecycle_state === 5;
                  const targetOffline = activeNode.lifecycle_state === 1;
                  const targetBlocked = targetSleeping || targetOffline;
                  return (
                  <form className="chat-composer" onSubmit={handleChatSubmit}>
                    <select
                      className="select select-compact"
                      style={{ maxWidth: 132 }}
                      value={activeNode.node_id}
                      onChange={(e) => onSelectNode(e.target.value)}
                      title="选择要发消息的员工"
                    >
                      {nodes.map((n) => (
                        <option key={n.node_id} value={n.node_id}>
                          发给 {resolveActorDisplay(n.node_id)}
                        </option>
                      ))}
                    </select>
                    <input
                      ref={chatInputRef}
                      className="input"
                      style={{ flex: 1 }}
                      value={chatInput}
                      disabled={targetBlocked}
                      onChange={(e) => setChatInput(e.target.value)}
                      placeholder={
                        targetOffline
                          ? `⚫ ${resolveActorDisplay(activeNode.node_id)} 已离线（指令与动作已拦截）`
                          : targetSleeping
                            ? `💤 ${resolveActorDisplay(activeNode.node_id)} 休眠中（指令已拦截），请先唤醒…`
                            : `给 ${resolveActorDisplay(activeNode.node_id)} 发消息...`
                      }
                    />
                    {targetSleeping && onWakeNode ? (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        onClick={() => void onWakeNode(activeNode.node_id)}
                      >
                        ☀️ 唤醒
                      </button>
                    ) : (
                      <button
                        type="submit"
                        className="btn btn-primary btn-sm"
                        disabled={targetBlocked || !chatInput.trim()}
                      >
                        <Send size={13} />
                        发送
                      </button>
                    )}
                  </form>
                  );
                })()}
              </>
            ) : activeNode && (() => {
              const activeProfile = getNodeDisplayProfile(
                activeNode.node_id,
                activeNode.core_payload.essence,
              );
              const activeCustomName = avatarBindings[activeNode.node_id]?.display_name;
              const activeAvatar = resolveAvatarSelection(null, avatarBindings, activeNode.node_id);
              const activeSpritePack = activeAvatar.spritePackId
                ? (spritePackMap.get(activeAvatar.spritePackId) ?? null)
                : null;
              const activeGlbModel = activeAvatar.model3dId
                ? (glbModelMap.get(activeAvatar.model3dId) ?? null)
                : null;
              const activeStatus = formatLifecycleComposite(
                activeNode.lifecycle_state,
                activeNode.reason_code,
                showRawCodes,
              );
              return (
              <>
                {/* Active Node 3D Figurine / GLB Portrait Header & Quick Avatar Switch */}
                <div className="chat-node-hero">
                  <div className="chat-node-hero-head">
                    <AvatarPortrait
                      presetId={activeAvatar.presetId}
                      customUrl={activeAvatar.customUrl}
                      spritePack={activeSpritePack}
                      spriteClipUrls={spriteClipUrls}
                      model3dId={activeAvatar.model3dId}
                      glbModelName={activeGlbModel?.name}
                      alt={activeCustomName || activeProfile.displayName}
                      monogram={activeAvatar.preset?.monogram || activeProfile.avatarText}
                      accent={activeAvatar.preset?.accent || activeProfile.accentColor}
                      size={36}
                      pose={getChibiPoseForNodeState(
                        activeNode.lifecycle_state,
                        activeNode.reason_code,
                      )}
                      showBase={false}
                      showHardwareWhenEmpty
                    />
                    <div className="chat-node-hero-meta">
                      <div className="chat-node-hero-top">
                        <span className="chat-node-hero-name">
                          {activeCustomName || activeProfile.displayName}
                        </span>
                        <span className={`badge tone-${activeStatus.tone}`} style={{ fontSize: 10 }}>
                          {activeStatus.text}
                        </span>
                        {(() => {
                          const connProf =
                            agentProfilesMap[activeNode.node_id] ??
                            inferFallbackAgentProfile(activeNode.node_id);
                          const accessTag = getAccessShortTag(connProf);
                          return (
                            <button
                              type="button"
                              className={`badge access-hero-pill tone-${accessTag.tone}`}
                              title={`${getAccessBadgeText(connProf)} · 点击查看启动命令与 MCP 配置`}
                              onClick={() => onOpenConnectionKit?.(activeNode.node_id)}
                            >
                              {accessTag.text}
                            </button>
                          );
                        })()}
                        {(() => {
                          const rc = activeNode.runtime_control;
                          const eff = rc?.reasoning_effort ?? 0;
                          if (eff >= 2) {
                            const effEntry = lookupEntry(REASONING_EFFORT_DICT, eff);
                            const budgetInfo =
                              rc && rc.thinking_budget_tokens > 0
                                ? ` · 预算 ${rc.thinking_budget_tokens} tok`
                                : '';
                            const modelInfo = rc?.model_override
                              ? ` · 模型 ${rc.model_override}`
                              : '';
                            return (
                              <span
                                className={`badge effort-hero-pill tone-${effEntry.tone} mono`}
                                title={`${effEntry.label} (${effEntry.shortLabel})${budgetInfo}${modelInfo}`}
                              >
                                🧠 {effEntry.shortLabel}
                              </span>
                            );
                          }
                          if (eff === 1) {
                            const effEntry = lookupEntry(REASONING_EFFORT_DICT, 1);
                            return (
                              <span
                                className="badge effort-hero-pill tone-neutral"
                                title={`${effEntry.label} — ${effEntry.desc}`}
                              >
                                思考关
                              </span>
                            );
                          }
                          return null;
                        })()}
                      </div>
                      <div className="chat-node-hero-sub mono">
                        <span className="chat-node-hero-id">{activeNode.node_id}</span>
                        <span>·</span>
                        <span
                          className="badge tone-cyan mono"
                          style={{ fontSize: 10, padding: '1px 6px', flexShrink: 0 }}
                          title="当前节点实际运行的模型"
                        >
                          {activeNode.runtime_control?.active_model ||
                            activeNode.runtime_control?.model_override ||
                            '模型待上报'}
                        </span>
                        <span>·</span>
                        <span
                          className="chat-node-hero-pack"
                          title={
                            activeGlbModel || activeAvatar.model3dId
                              ? `3D 模型：${activeGlbModel?.name ?? activeAvatar.model3dId}`
                              : activeSpritePack
                                ? `动作包：${activeSpritePack.name}`
                                : activeAvatar.preset
                                  ? activeAvatar.preset.name
                                  : activeAvatar.customUrl
                                    ? '自定义形象'
                                    : '纯硬件工位'
                          }
                        >
                          {activeGlbModel || activeAvatar.model3dId
                            ? `3D 模型：${activeGlbModel?.name ?? activeAvatar.model3dId}`
                            : activeSpritePack
                              ? `动作包：${activeSpritePack.name}`
                              : activeAvatar.preset
                                ? activeAvatar.preset.name
                                : activeAvatar.customUrl
                                  ? '自定义形象'
                                  : '纯硬件工位'}
                        </span>
                      </div>
                    </div>
                  </div>
                  <div className="chat-node-hero-actions">
                    {activeNode.lifecycle_state === 5 && onWakeNode && (
                      <button
                        type="button"
                        className="btn btn-xs btn-primary"
                        onClick={() => void onWakeNode(activeNode.node_id)}
                        title="唤醒此休眠员工进入空闲就绪状态"
                      >
                        ☀️ 唤醒
                      </button>
                    )}
                    {activeNode.lifecycle_state === 3 && onCancelNodeTurn && (
                      <button
                        type="button"
                        className="btn btn-xs"
                        onClick={() => void onCancelNodeTurn(activeNode.node_id)}
                        title="强制中止此节点当前卡住的忙碌回合，释放绑定子任务并恢复空闲"
                      >
                        ⚡ 中止回合
                      </button>
                    )}
                    {activeNode.lifecycle_state === 4 && onRecoverNode && (
                      <button
                        type="button"
                        className="btn btn-xs btn-primary"
                        onClick={() => void onRecoverNode(activeNode.node_id)}
                        title="强制解除受阻/欠费停损状态并恢复入池（无需重启脚本）"
                      >
                        🔄 恢复入池
                      </button>
                    )}
                    {drainingNodeIds?.[activeNode.node_id] ? (
                      onUndrainNode && (
                        <button
                          type="button"
                          className="btn btn-xs btn-primary"
                          onClick={() => void onUndrainNode(activeNode.node_id)}
                          title="取消提前交接排空状态，恢复向此节点派发任务"
                        >
                          ▶️ 恢复接单
                        </button>
                      )
                    ) : (
                      activeNode.lifecycle_state !== 6 &&
                      onDrainNode && (
                        <button
                          type="button"
                          className="btn btn-xs"
                          onClick={() => void onDrainNode(activeNode.node_id)}
                          title="提前通知该节点即将离线：停止新派单、立即转交排队任务与验收，并催促把手中任务交接给在线同事"
                        >
                          📦 下班交接
                        </button>
                      )
                    )}
                    <button
                      type="button"
                      className={`btn btn-xs chat-hero-avatar-btn ${showChatAvatarPicker ? 'btn-primary' : ''}`}
                      style={{ marginLeft: 'auto' }}
                      onClick={() => setShowChatAvatarPicker((v) => !v)}
                      title="可选更换或取消绑定此员工的 3D 潮玩形象、外部 .glb 模型或动态动作包"
                    >
                      <Sparkles size={11} />
                      {showChatAvatarPicker ? '收起形象' : '更换形象'}
                    </button>
                  </div>
                </div>

                {showChatAvatarPicker && (
                  <div className="glass-card chat-avatar-picker-card">
                    <AvatarPicker
                      value={{
                        avatar_preset_id: activeAvatar.presetId,
                        custom_avatar_url: activeAvatar.customUrl,
                        sprite_pack_id: activeAvatar.spritePackId,
                        model_3d_id: activeAvatar.model3dId,
                      }}
                      onChange={(next) => onUpdateNodeAvatar(activeNode.node_id, next)}
                      compact
                      searchable={false}
                      heading="人物形象 / 3D 模型 / 动作包（可选）"
                      spritePacks={spritePacks}
                      spriteClipUrls={spriteClipUrls}
                      onOpenSpritePackManager={
                        onOpenSpritePackManager
                          ? (onSelect) =>
                              onOpenSpritePackManager(
                                onSelect,
                                activeCustomName || activeProfile.displayName,
                              )
                          : undefined
                      }
                      glbModels={glbModels}
                      glbModelUrls={glbModelUrls}
                      onImportGlbFile={onImportGlbFile}
                      onRotateGlbYaw={onRotateGlbYaw}
                      onDeleteGlbModel={onDeleteGlbModel}
                    />
                  </div>
                )}

                {/* Active Node Telemetry Strip + Sub-Tab Switch */}
                <div className="drawer-subbar">
                  <div className="drawer-subtabs">
                    <button
                      type="button"
                      className={`subtab-btn ${nodeSubTab === 'terminal' ? 'active' : ''}`}
                      onClick={() => setNodeSubTab('terminal')}
                    >
                      💬 对话
                    </button>
                    <button
                      type="button"
                      className={`subtab-btn ${nodeSubTab === 'records' ? 'active' : ''}`}
                      onClick={() => setNodeSubTab('records')}
                    >
                      📜 轨迹
                    </button>
                    <button
                      type="button"
                      className={`subtab-btn ${nodeSubTab === 'params' ? 'active' : ''}`}
                      onClick={() => setNodeSubTab('params')}
                    >
                      ⚙️ 档案
                    </button>
                  </div>

                  {nodeSubTab === 'terminal' && spaces.length > 1 && (
                    <select
                      className="select select-compact mono"
                      value={chatSpaceId}
                      onChange={(e) => setChatSpaceId(e.target.value)}
                      title="目标对话空间"
                    >
                      {spaces.map((sp) => (
                        <option key={sp.space_id} value={sp.space_id}>
                          {sp.space_id === 'sp_global'
                            ? '公共大厅'
                            : sp.space_id === 'sp_team'
                              ? '团队会议室'
                              : sp.space_id}
                        </option>
                      ))}
                    </select>
                  )}
                </div>

                {/* Inline Pending Approvals for this node */}
                {nodePendingApprovals.map((apr) => {
                  const aObj = (apr.args && typeof apr.args === 'object' ? apr.args : {}) as Record<string, unknown>;
                  const cmdText = typeof aObj.command === 'string' ? aObj.command : '';
                  const cwdText = typeof aObj.cwd === 'string' ? aObj.cwd : '';
                  const hostText = typeof aObj.host === 'string' ? aObj.host : '';
                  const reasonText = typeof aObj.reason === 'string' ? aObj.reason : '';
                  return (
                  <div key={apr.approval_id} className="inline-approval-box">
                    <div className="inline-approval-head">
                      <span className="badge tone-amber">
                        <AlertTriangle size={11} />
                        远端授权拦截
                      </span>
                      <span className="mono" style={{ fontSize: 11.5, fontWeight: 700 }}>
                        {apr.tool_id}
                      </span>
                      {hostText && (
                        <span className="badge tone-neutral mono" style={{ fontSize: 10 }}>
                          {hostText}
                        </span>
                      )}
                    </div>
                    {cmdText || cwdText || reasonText ? (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11.5 }}>
                        {cmdText && (
                          <div className="mono" style={{ background: 'rgba(15,23,42,0.08)', padding: '5px 8px', borderRadius: 6, wordBreak: 'break-all' }}>
                            $ {cmdText}
                          </div>
                        )}
                        {cwdText && <div className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>目录: {cwdText}</div>}
                        {reasonText && <div style={{ fontSize: 11, color: 'var(--text-secondary)' }}>说明: {reasonText}</div>}
                      </div>
                    ) : (
                      <pre className="json-box" style={{ maxHeight: 84 }}>
                        {JSON.stringify(apr.args, null, 2)}
                      </pre>
                    )}
                    <div className="pill-row">
                      <button
                        type="button"
                        className="btn btn-primary btn-xs"
                        onClick={() => void onResolveApproval(apr.approval_id, 1)}
                      >
                        <Check size={11} />
                        {formatCodeLabel(lookupEntry(APPROVAL_DECISION_DICT, 1), showRawCodes)}
                      </button>
                      <button
                        type="button"
                        className="btn btn-emerald btn-xs"
                        onClick={() => void onResolveApproval(apr.approval_id, 2)}
                      >
                        <CheckCircle2 size={11} />
                        {formatCodeLabel(lookupEntry(APPROVAL_DECISION_DICT, 2), showRawCodes)}
                      </button>
                      <button
                        type="button"
                        className="btn btn-rose btn-xs"
                        onClick={() => void onResolveApproval(apr.approval_id, 0)}
                      >
                        <X size={11} />
                        驳回
                      </button>
                    </div>
                  </div>
                  );
                })}

                {nodeSubTab === 'terminal' ? (
                  <>
                    <div ref={chatScrollRef} className="chat-stream">
                      {nodeMessages.length === 0 ? (
                        <div className="empty-hint">
                          <div style={{ fontSize: 13, fontWeight: 600, marginBottom: 4 }}>
                            {activeCustomName || activeProfile.displayName} 已就绪
                          </div>
                          <div>在下方输入消息即可开始对话，或切到「🌐 全员实况」查看所有同事的互动记录。</div>
                        </div>
                      ) : (
                        nodeMessages.map((msg) => {
                          if (msg.role === 'system' && msg.trigger_kind === 'action') {
                            return (
                              <div key={msg.id} className="chat-action-pill">
                                <span className="chat-action-pill-text">{msg.content}</span>
                                <span className="chat-action-pill-time mono">
                                  {new Date(msg.ts * 1000).toLocaleTimeString()}
                                </span>
                              </div>
                            );
                          }
                          return (
                            <div key={msg.id} className={`chat-bubble role-${msg.role}`}>
                              <div className="chat-bubble-meta">
                                <span className="chat-meta-route">
                                  <strong>
                                    {msg.role === 'user'
                                      ? resolveActorDisplay(msg.from_id || 'operator')
                                      : resolveActorDisplay(msg.node_id)}
                                  </strong>
                                  {msg.target_node_id && msg.target_node_id !== msg.node_id && (
                                    <span className="chat-meta-arrow">
                                      {' '}
                                      → {resolveActorDisplay(msg.target_node_id)}
                                    </span>
                                  )}
                                  {showRawCodes && (
                                    <span className="mono" style={{ opacity: 0.7 }}>
                                      {' '}
                                      · {msg.space_id}
                                    </span>
                                  )}
                                </span>
                                <span className="mono">
                                  {new Date(msg.ts * 1000).toLocaleTimeString()}
                                </span>
                              </div>

                              {msg.role === 'assistant' &&
                                (msg.trigger_label || msg.trigger_excerpt) && (
                                  <div className="chat-cause-ribbon">
                                    <span className="chat-cause-ribbon-label">
                                      ↳ {isWorldPulseText(msg.trigger_excerpt) ? '自主巡检触发' : msg.trigger_label || '触发原因'}
                                    </span>
                                    {formatTriggerExcerpt(msg.trigger_excerpt) && (
                                      <span className="chat-cause-ribbon-excerpt">
                                        ：{formatTriggerExcerpt(msg.trigger_excerpt)}
                                      </span>
                                    )}
                                  </div>
                                )}

                              {(() => {
                                const { cleanText: rawNoThink, processPhases } =
                                  splitThinkingFromDialogue(msg.content, msg.phases);
                                const { cleanText, attachments: msgAttachments } =
                                  parseAttachmentTags(rawNoThink);
                                const thinkSteps = processPhases.filter(
                                  (s) => s.phase_code === 1,
                                ).length;
                                const toolSteps = processPhases.filter(
                                  (s) => s.phase_code === 2,
                                ).length;
                                const summaryParts: string[] = [];
                                if (thinkSteps > 0) summaryParts.push(`${thinkSteps} 段思考`);
                                if (toolSteps > 0) summaryParts.push(`${toolSteps} 次工具`);
                                if (summaryParts.length === 0 && processPhases.length > 0) {
                                  summaryParts.push(`${processPhases.length} 步过程`);
                                }
                                return (
                                  <>
                                    {processPhases.length > 0 && (
                                      <details className="chat-process-fold">
                                        <summary className="chat-process-summary">
                                          <span>💭 思考与执行过程（已折叠）</span>
                                          <span className="chat-process-meta mono">
                                            {summaryParts.join(' · ')}
                                          </span>
                                        </summary>
                                        <div className="chat-process-body">
                                          {processPhases.map((seg, i) => {
                                            const ph = lookupEntry(PHASE_CODE_DICT, seg.phase_code);
                                            return (
                                              <div key={i} className={`phase-chip tone-${ph.tone}`}>
                                                <span className="phase-tag mono">
                                                  {ph.shortLabel || ph.label}
                                                </span>
                                                <span className="phase-chip-text">{seg.text}</span>
                                              </div>
                                            );
                                          })}
                                        </div>
                                      </details>
                                    )}
                                    {cleanText ? (
                                      <MarkdownBlock text={cleanText} className="chat-bubble-text" />
                                    ) : msg.streaming && msgAttachments.length === 0 ? (
                                      <div className="streaming-indicator">
                                        ⚙️ 正在思考与执行工具，稍候输出回复…
                                      </div>
                                    ) : null}
                                    {msgAttachments.length > 0 && (
                                      <div
                                        style={{
                                          display: 'flex',
                                          flexWrap: 'wrap',
                                          gap: 8,
                                          marginTop: cleanText ? 8 : 2,
                                        }}
                                      >
                                        {msgAttachments.map((att) => {
                                          const href = mediaClient
                                            ? mediaClient.buildMediaUrl(att.download_path)
                                            : att.download_path;
                                          const isVisual =
                                            att.kind === 'image' ||
                                            att.kind === 'sticker' ||
                                            att.mime_type.startsWith('image/');
                                          if (isVisual) {
                                            return (
                                              <a
                                                key={att.file_id}
                                                href={href}
                                                target="_blank"
                                                rel="noreferrer"
                                                title={`${att.filename} (${att.kind})`}
                                                style={{
                                                  display: 'inline-flex',
                                                  flexDirection: 'column',
                                                  gap: 3,
                                                  textDecoration: 'none',
                                                }}
                                              >
                                                <img
                                                  src={href}
                                                  alt={att.filename}
                                                  style={{
                                                    maxWidth: att.kind === 'sticker' ? 128 : 220,
                                                    maxHeight: att.kind === 'sticker' ? 128 : 180,
                                                    borderRadius: 10,
                                                    border: '1px solid var(--border)',
                                                    objectFit: 'contain',
                                                    background: 'rgba(15,23,42,0.04)',
                                                  }}
                                                />
                                                <span
                                                  className="mono muted"
                                                  style={{ fontSize: 10, maxWidth: 200, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
                                                >
                                                  {att.kind === 'sticker' ? '😊 ' : '🖼️ '}
                                                  {att.filename}
                                                </span>
                                              </a>
                                            );
                                          }
                                          const sizeKb = att.size_bytes
                                            ? `${Math.max(1, Math.round(att.size_bytes / 1024))} KB`
                                            : '';
                                          return (
                                            <a
                                              key={att.file_id}
                                              href={href}
                                              target="_blank"
                                              rel="noreferrer"
                                              className="badge tone-slate"
                                              style={{
                                                textDecoration: 'none',
                                                display: 'inline-flex',
                                                alignItems: 'center',
                                                gap: 5,
                                                padding: '4px 9px',
                                              }}
                                            >
                                              <span>📎 {att.filename}</span>
                                              {sizeKb && <span className="mono muted">{sizeKb}</span>}
                                            </a>
                                          );
                                        })}
                                      </div>
                                    )}
                                  </>
                                );
                              })()}

                              {msg.streaming && msg.content.trim().length > 0 && (
                                <div className="streaming-indicator">
                                  正在回复
                                  {activePhaseByNode[msg.node_id] !== undefined
                                    ? ` · ${lookupEntry(PHASE_CODE_DICT, activePhaseByNode[msg.node_id]!).label}`
                                    : ''}
                                  ...
                                </div>
                              )}

                              {msg.usage && showRawCodes && (
                                <div className="chat-usage mono">
                                  in:{msg.usage.in_tokens} (cache:{msg.usage.cached_in_tokens}) ·
                                  out:{msg.usage.out_tokens} · {msg.usage.latency_ms}ms
                                </div>
                              )}
                            </div>
                          );
                        })
                      )}
                    </div>

                    {/* Composer */}
                    {(() => {
                      const targetSleeping = activeNode.lifecycle_state === 5;
                      const targetOffline = activeNode.lifecycle_state === 1;
                      const targetBlocked = targetSleeping || targetOffline;
                      return (
                      <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                        {pendingAttachments.length > 0 && (
                          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, padding: '0 2px' }}>
                            {pendingAttachments.map((att) => {
                              const thumbUrl = mediaClient
                                ? mediaClient.buildMediaUrl(att.download_path)
                                : '';
                              const isImg =
                                att.kind === 'image' ||
                                att.kind === 'sticker' ||
                                att.mime_type.startsWith('image/');
                              return (
                                <div
                                  key={att.file_id}
                                  className="badge tone-slate"
                                  style={{
                                    display: 'inline-flex',
                                    alignItems: 'center',
                                    gap: 6,
                                    padding: '3px 7px',
                                  }}
                                >
                                  {isImg && thumbUrl && (
                                    <img
                                      src={thumbUrl}
                                      alt={att.filename}
                                      style={{
                                        width: 24,
                                        height: 24,
                                        borderRadius: 4,
                                        objectFit: 'cover',
                                      }}
                                    />
                                  )}
                                  <span style={{ maxWidth: 140, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                                    {att.kind === 'sticker' ? '😊 ' : isImg ? '🖼️ ' : '📎 '}
                                    {att.filename}
                                  </span>
                                  <button
                                    type="button"
                                    className="icon-btn"
                                    style={{ width: 16, height: 16, padding: 0 }}
                                    onClick={() =>
                                      setPendingAttachments((prev) =>
                                        prev.filter((x) => x.file_id !== att.file_id),
                                      )
                                    }
                                    title="移除附件"
                                  >
                                    <X size={11} />
                                  </button>
                                </div>
                              );
                            })}
                          </div>
                        )}
                        {showStickerPicker && (
                          <div
                            className="inset-card"
                            style={{
                              padding: 8,
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 8,
                            }}
                          >
                            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
                              <span style={{ fontSize: 11, fontWeight: 600 }}>😊 引擎表情包库</span>
                              <button
                                type="button"
                                className="btn btn-xs btn-ghost"
                                disabled={uploadingMedia || mode !== 'live'}
                                onClick={() => stickerUploadInputRef.current?.click()}
                              >
                                ＋ 上传新表情包
                              </button>
                            </div>
                            {stickerLibrary.length === 0 ? (
                              <div className="muted" style={{ fontSize: 11 }}>
                                暂无自定义表情包，点击右上角上传 PNG/GIF/WebP，之后可一键发送给任意 Agent。
                              </div>
                            ) : (
                              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, maxHeight: 140, overflowY: 'auto' }}>
                                {stickerLibrary.map((st) => (
                                  <button
                                    key={st.file_id}
                                    type="button"
                                    className="btn btn-xs btn-ghost"
                                    style={{ padding: 4, borderRadius: 8 }}
                                    title={st.filename}
                                    onClick={() => {
                                      setPendingAttachments((prev) => [...prev, st]);
                                      setShowStickerPicker(false);
                                    }}
                                  >
                                    <img
                                      src={mediaClient ? mediaClient.buildMediaUrl(st.download_path) : ''}
                                      alt={st.filename}
                                      style={{ width: 44, height: 44, objectFit: 'contain', borderRadius: 6 }}
                                    />
                                  </button>
                                ))}
                              </div>
                            )}
                          </div>
                        )}
                        {uploadError && (
                          <div className="tone-rose" style={{ fontSize: 11, padding: '0 4px' }}>
                            ⚠️ {uploadError}
                          </div>
                        )}
                        <input
                          ref={fileUploadInputRef}
                          type="file"
                          multiple
                          style={{ display: 'none' }}
                          onChange={(e) => {
                            if (e.target.files && e.target.files.length > 0) {
                              void handleUploadFiles(e.target.files);
                              e.target.value = '';
                            }
                          }}
                        />
                        <input
                          ref={stickerUploadInputRef}
                          type="file"
                          accept="image/*"
                          style={{ display: 'none' }}
                          onChange={(e) => {
                            if (e.target.files && e.target.files.length > 0) {
                              void handleUploadFiles(e.target.files, 'sticker');
                              e.target.value = '';
                            }
                          }}
                        />
                        <form className="chat-composer" onSubmit={handleChatSubmit}>
                          <button
                            type="button"
                            className="icon-btn"
                            disabled={targetBlocked || uploadingMedia}
                            onClick={() => fileUploadInputRef.current?.click()}
                            title="上传图片或文件（也支持在输入框直接 Ctrl+V 粘贴截图）"
                          >
                            <Paperclip size={14} />
                          </button>
                          <button
                            type="button"
                            className="icon-btn"
                            disabled={targetBlocked || uploadingMedia}
                            onClick={toggleStickerPicker}
                            title="选择或上传表情包"
                          >
                            <Smile size={14} />
                          </button>
                          <input
                            ref={chatInputRef}
                            className="input"
                            style={{ flex: 1 }}
                            value={chatInput}
                            disabled={targetBlocked}
                            onChange={(e) => setChatInput(e.target.value)}
                            onPaste={(e) => {
                              const items = e.clipboardData?.items;
                              if (!items) return;
                              const pastedFiles: File[] = [];
                              for (const item of Array.from(items)) {
                                if (item.kind === 'file') {
                                  const f = item.getAsFile();
                                  if (f) pastedFiles.push(f);
                                }
                              }
                              if (pastedFiles.length > 0) {
                                e.preventDefault();
                                void handleUploadFiles(pastedFiles);
                              }
                            }}
                            placeholder={
                              uploadingMedia
                                ? '正在上传附件…'
                                : targetOffline
                                  ? `⚫ ${activeCustomName || activeProfile.displayName} 已离线（指令与动作已拦截）`
                                  : targetSleeping
                                    ? `💤 ${activeCustomName || activeProfile.displayName} 休眠中（指令已拦截），请先唤醒…`
                                    : `给 ${activeCustomName || activeProfile.displayName} 发消息（支持粘贴截图 / 传文件）...`
                            }
                          />
                          {targetSleeping && onWakeNode ? (
                            <button
                              type="button"
                              className="btn btn-primary btn-sm"
                              onClick={() => void onWakeNode(activeNode.node_id)}
                            >
                              ☀️ 唤醒
                            </button>
                          ) : (
                            <button
                              type="submit"
                              className="btn btn-primary btn-sm"
                              disabled={
                                targetBlocked ||
                                uploadingMedia ||
                                (!chatInput.trim() && pendingAttachments.length === 0)
                              }
                            >
                              <Send size={13} />
                              发送
                            </button>
                          )}
                        </form>
                      </div>
                      );
                    })()}
                  </>
                ) : nodeSubTab === 'records' ? (
                  <AgentRecordsView
                    mode={mode}
                    node={activeNode}
                    spaces={spaces}
                    records={nodeRecords}
                    loading={nodeRecordsLoading}
                    hasMore={nodeRecordsHasMore}
                    nextBeforeSeq={nodeRecordsNextBeforeSeq}
                    messages={nodeMessages}
                    memoryCards={memoryCards}
                    activePhase={activePhaseByNode[activeNode.node_id]}
                    showRawCodes={showRawCodes}
                    onRefresh={(nid) => onRefreshNodeRecords?.(nid)}
                    onLoadMore={(nid, beforeSeq) => onLoadMoreNodeRecords?.(nid, beforeSeq)}
                  />
                ) : (
                  <NodeMetaEditor
                    node={activeNode}
                    nodes={nodes}
                    spaces={spaces}
                    relations={nodeRelationsMap[activeNode.node_id] ?? []}
                    showRawCodes={showRawCodes}
                    connectionProfile={agentProfilesMap[activeNode.node_id] ?? null}
                    onOpenConnectionKit={onOpenConnectionKit}
                    onPatchNodeMeta={onPatchNodeMeta}
                    onUpdateMetric={onUpdateMetric}
                    onToggleSpaceMembership={onToggleSpaceMembership}
                    onUpsertRelation={onUpsertRelation}
                    onReflectRelation={onReflectRelation}
                  />
                )}
              </>
              );
            })()}
          </div>
        )}

        {/* 2. GUARDRAILS & APPROVALS */}
        {openDrawer === 'guardrails' && (
          <GuardrailsView
            mode={mode}
            nodes={nodes}
            avatarBindings={avatarBindings}
            spritePacks={spritePacks}
            spriteClipUrls={spriteClipUrls}
            glbModels={glbModels}
            selectedNodeId={selectedNodeId}
            onSelectNode={onSelectNode}
            approvals={approvals}
            showRawCodes={showRawCodes}
            onResolveApproval={onResolveApproval}
            onPatchNodeMeta={onPatchNodeMeta}
            onOffboardNode={onOffboardNode}
            onDemoTriggerApproval={onDemoTriggerApproval}
            nodeSecurityMap={nodeSecurityMap}
            nodePricingMap={nodePricingMap}
            onSaveNodeSecurity={onSaveNodeSecurity}
            onSaveNodePricing={onSaveNodePricing}
          />
        )}

        {/* 3. MEMORY & EVOLUTION */}
        {openDrawer === 'memory' && (
          <MemoryView
            cards={memoryCards}
            proposals={proposals}
            nodes={nodes}
            showRawCodes={showRawCodes}
            hubUrl={hubUrl}
            token={token}
            worldSkills={worldSkills}
            onDeleteSkill={onDeleteSkill}
            onPatchCard={onPatchCard}
            onDeleteCard={onDeleteCard}
            onProposeEvolution={onProposeEvolution}
            onResolveProposal={onResolveProposal}
            onRollbackProposal={onRollbackProposal}
            onDeleteProposal={onDeleteProposal}
            onDistillKnowledge={onDistillKnowledge}
          />
        )}

        {/* 3.5 GOAL DAG BOARD & KNOWLEDGE DISTILLATION */}
        {openDrawer === 'goals' && onRefreshGoals && onCreateGoal && onAddSubtask && onAdvanceGoal && onDistillKnowledge && (
          <GoalsView
            mode={mode}
            hubUrl={hubUrl}
            token={token}
            goals={goals}
            nodes={nodes}
            spaces={spaces}
            memoryCards={memoryCards}
            showRawCodes={showRawCodes}
            worldDigest={worldDigest}
            onRefreshWorldDigest={onRefreshWorldDigest}
            onSetNodeBudgetOverride={onSetNodeBudgetOverride}
            worldArtifacts={worldArtifacts}
            onDeleteArtifact={onDeleteArtifact}
            onRefreshGoals={onRefreshGoals}
            onCreateGoal={onCreateGoal}
            onLaunchUnattendedMission={onLaunchUnattendedMission}
            onPlanGoal={onPlanGoal}
            scheduledTasks={scheduledTasks}
            onCreateRecurringGoal={onCreateRecurringGoal}
            onPatchSchedule={onPatchSchedule}
            onCancelSchedule={onCancelSchedule}
            onAddSubtask={onAddSubtask}
            onAdvanceGoal={onAdvanceGoal}
            onDistillKnowledge={onDistillKnowledge}
          />
        )}

        {/* 4. ENGINE SETTINGS, FLOWS & WORLD CLOCK */}
        {openDrawer === 'flows' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
            <FlowsView
              mode={mode}
              liveOnly={liveOnly}
              wsConnected={wsConnected}
              initialTab={initialSettingsTab}
              flows={flows}
              nodes={nodes}
              spaces={spaces}
              hubUrl={hubUrl}
              token={token}
              spec={spec}
              events={events}
              showRawCodes={showRawCodes}
              onCreateFlow={onCreateFlow}
              onDeleteFlow={onDeleteFlow}
              onSaveConnection={onSaveConnection}
              onDisconnectLive={onDisconnectLive}
              scheduledTasks={scheduledTasks}
              onCreateSchedule={onCreateSchedule}
              onPatchSchedule={onPatchSchedule}
              onCancelSchedule={onCancelSchedule}
              floorplan={floorplan}
              extSyncStatus={extSyncStatus}
              extDocVersion={extDocVersion}
              extLastSavedAt={extLastSavedAt}
              onForceSaveFloorplan={onForceSaveFloorplan}
              onReloadFloorplanFromEngine={onReloadFloorplanFromEngine}
              worldGuardrails={worldGuardrails}
              onToggleAutonomyPaused={onToggleAutonomyPaused}
              onToggleRequireIndependentVerify={onToggleRequireIndependentVerify}
              onSaveDailyCostLimits={onSaveDailyCostLimits}
              onRefreshGuardrails={onRefreshGuardrails}
              onSetNodeBudgetOverride={onSetNodeBudgetOverride}
              worldWebhooks={worldWebhooks}
              onSaveWebhooks={onSaveWebhooks}
              onTestWebhooks={onTestWebhooks}
              activeWorldSkinId={activeWorldSkinId}
              onChangeWorldSkin={onChangeWorldSkin}
              onTickWorldLaws={onTickWorldLaws}
              perspectiveMode={perspectiveMode}
              participantName={participantName}
              onChangePerspective={onChangePerspective}
            />
          </div>
        )}

        {/* 5. ROOM SHELL EXPANSION & COMPONENT PROPERTY INSPECTOR (BUILD MODE) */}
        {openDrawer === 'inspector' && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
            {selectedComponent && (
              <div className="drawer-subtabs" style={{ width: '100%' }}>
                <button
                  type="button"
                  className="subtab-btn"
                  style={{ flex: 1 }}
                  onClick={onClearSelectedComponent}
                >
                  整屋扩容
                </button>
                <button type="button" className="subtab-btn active" style={{ flex: 1 }}>
                  当前组件 · {getCatalogItem(selectedComponent.type).shortTag}
                </button>
              </div>
            )}

            {!selectedComponent ? (
              <>
                <div className="glass-card">
                  <div className="param-row">
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                      <Maximize2 size={14} className="accent-cyan" />
                      <span style={{ fontWeight: 700, fontSize: 13 }}>整屋面积与外墙扩容</span>
                    </div>
                    <span className="badge tone-blue mono">UNLIMITED</span>
                  </div>

                  {/* Current room area & tile grid summary */}
                  <div className="shell-metric-strip mono">
                    <div className="shell-metric-cell">
                      <span className="shell-metric-label">建筑尺寸 (px)</span>
                      <span className="shell-metric-val">
                        {floorplan.shell.w} × {floorplan.shell.h}
                      </span>
                    </div>
                    <div className="shell-metric-cell">
                      <span className="shell-metric-label">网格格数 (40px)</span>
                      <span className="shell-metric-val">
                        {Math.round(floorplan.shell.w / 40)} × {Math.round(floorplan.shell.h / 40)}{' '}
                        格
                      </span>
                    </div>
                    <div className="shell-metric-cell">
                      <span className="shell-metric-label">外墙原点 (X, Y)</span>
                      <span className="shell-metric-val">
                        {floorplan.shell.x}, {floorplan.shell.y}
                      </span>
                    </div>
                    <div className="shell-metric-cell">
                      <span className="shell-metric-label">估算面积</span>
                      <span className="shell-metric-val">
                        {Math.round(floorplan.shell.w / 40) * Math.round(floorplan.shell.h / 40)}{' '}
                        m²
                      </span>
                    </div>
                  </div>
                </div>

                {/* 4 Directional 1-Click Expansion Controls + FIT */}
                <div className="glass-card">
                  <div className="param-row">
                    <span style={{ fontWeight: 600, fontSize: 12 }}>一键方向扩建</span>
                    <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                      4向自由扩展无上限
                    </span>
                  </div>

                  <div className="expand-dir-grid">
                    <button
                      type="button"
                      className="btn btn-sm expand-dir-btn"
                      onClick={() => handleExpandShell('w')}
                      title="向左扩展外墙 240px（6 格）"
                    >
                      <ArrowLeft size={13} />
                      向左扩 +240
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm expand-dir-btn"
                      onClick={() => handleExpandShell('e')}
                      title="向右扩展外墙 240px（6 格）"
                    >
                      <ArrowRight size={13} />
                      向右扩 +240
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm expand-dir-btn"
                      onClick={() => handleExpandShell('n')}
                      title="向上扩展外墙 200px（5 格）"
                    >
                      <ArrowUp size={13} />
                      向上扩 +200
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm expand-dir-btn"
                      onClick={() => handleExpandShell('s')}
                      title="向下扩展外墙 200px（5 格）"
                    >
                      <ArrowDown size={13} />
                      向下扩 +200
                    </button>
                  </div>

                  <button
                    type="button"
                    className="btn btn-primary"
                    style={{ width: '100%' }}
                    onClick={onFitViewport}
                  >
                    <Maximize2 size={13} />
                    适配全图 (FIT)
                  </button>
                </div>

                {/* Direct Numeric Inputs: W, H, Entrance X */}
                <div className="glass-card">
                  <div className="param-row">
                    <span style={{ fontWeight: 600, fontSize: 12 }}>精确尺寸参数</span>
                    <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                      步进 40px · 无上限
                    </span>
                  </div>

                  <div className="geo-grid">
                    <label className="field-label">
                      <span className="mono">总宽度 W</span>
                      <input
                        type="number"
                        step={40}
                        min={MIN_SHELL_W}
                        className="input mono"
                        value={shellWInput}
                        onChange={(e) => {
                          setShellWInput(e.target.value);
                          commitShellWidth(e.target.value, false);
                        }}
                        onBlur={() => commitShellWidth(shellWInput, true)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') commitShellWidth(shellWInput, true);
                        }}
                      />
                    </label>
                    <label className="field-label">
                      <span className="mono">总高度 H</span>
                      <input
                        type="number"
                        step={40}
                        min={MIN_SHELL_H}
                        className="input mono"
                        value={shellHInput}
                        onChange={(e) => {
                          setShellHInput(e.target.value);
                          commitShellHeight(e.target.value, false);
                        }}
                        onBlur={() => commitShellHeight(shellHInput, true)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') commitShellHeight(shellHInput, true);
                        }}
                      />
                    </label>
                  </div>

                  <label className="field-label">
                    <span className="mono">
                      主入口 X ({floorplan.shell.x + 100} ~{' '}
                      {floorplan.shell.x + floorplan.shell.w - 100})
                    </span>
                    <input
                      type="number"
                      step={20}
                      min={floorplan.shell.x + 100}
                      max={floorplan.shell.x + floorplan.shell.w - 100}
                      className="input mono"
                      value={shellEntranceInput}
                      onChange={(e) => {
                        setShellEntranceInput(e.target.value);
                        commitShellEntrance(e.target.value, false);
                      }}
                      onBlur={() => commitShellEntrance(shellEntranceInput, true)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') commitShellEntrance(shellEntranceInput, true);
                      }}
                    />
                  </label>
                </div>

                <div className="empty-hint" style={{ padding: '10px 8px' }}>
                  在画布中直接拖拽外墙 4 条边与 4 个角的天蓝色手柄也可自由扩容（40px
                  网格吸附）；点击任意房间或家具组件即可编辑组件属性。
                </div>
              </>
            ) : (
              <>
                <div className="glass-card">
                  <div className="param-row" style={{ marginBottom: 10 }}>
                    <span className="badge tone-blue mono">
                      {getCatalogItem(selectedComponent.type).shortTag} · {selectedComponent.type}
                    </span>
                    <span className="mono" style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                      {selectedComponent.id}
                    </span>
                  </div>

                  <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
                    <label className="field-label">
                      <span>组件名称 (label)</span>
                      <input
                        className="input"
                        value={selectedComponent.label}
                        onChange={(e) =>
                          onUpdateComponent(selectedComponent.id, { label: e.target.value })
                        }
                      />
                    </label>

                    {/* Geometry X / Y / W / H */}
                    <div className="geo-grid">
                      {(
                        [
                          ['x', 'X'],
                          ['y', 'Y'],
                          ['w', 'W'],
                          ['h', 'H'],
                        ] as const
                      ).map(([field, label]) => (
                        <label key={field} className="field-label">
                          <span className="mono">{label}</span>
                          <input
                            type="number"
                            step={20}
                            className="input mono"
                            value={selectedComponent[field]}
                            onChange={(e) =>
                              onUpdateComponent(selectedComponent.id, {
                                [field]: Number(e.target.value) || 0,
                              })
                            }
                          />
                        </label>
                      ))}
                    </div>

                    {/* Rotation Selector (0°/90°/180°/270°) for rotatable furniture/equipment */}
                    {getCatalogItem(selectedComponent.type).rotatable && (
                      <div className="field-label">
                        <div className="param-row" style={{ marginBottom: 4 }}>
                          <span>组件朝向 (rotation · 快捷键 R)</span>
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => {
                              const nextRot = ((normalizeRotation(selectedComponent.rotation) + 90) %
                                360) as ComponentRotation;
                              onUpdateComponent(selectedComponent.id, { rotation: nextRot });
                            }}
                          >
                            <RotateCw size={11} />
                            顺时针 90°
                          </button>
                        </div>
                        <div className="rotation-grid">
                          {([0, 90, 180, 270] as ComponentRotation[]).map((deg) => {
                            const active = normalizeRotation(selectedComponent.rotation) === deg;
                            return (
                              <button
                                key={deg}
                                type="button"
                                className={`rot-pill mono ${active ? 'active' : ''}`}
                                onClick={() =>
                                  onUpdateComponent(selectedComponent.id, { rotation: deg })
                                }
                              >
                                {deg}°
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    )}

                    {/* Floor Material & Doorway Selector (room_zone) */}
                    {selectedComponent.type === 'room_zone' && (
                      <>
                        <div className="field-label">
                          <span>房间地板材质 (floor_material)</span>
                          <div className="material-grid">
                            {FLOOR_MATERIALS.map((mat) => {
                              const active = (selectedComponent.floor_material ?? 'wood') === mat.id;
                              return (
                                <button
                                  key={mat.id}
                                  type="button"
                                  className={`material-btn ${active ? 'active' : ''}`}
                                  onClick={() =>
                                    onUpdateComponent(selectedComponent.id, {
                                      floor_material: mat.id as FloorMaterial,
                                    })
                                  }
                                  title={mat.desc}
                                >
                                  <span
                                    className="material-swatch"
                                    style={{ background: mat.swatchLight }}
                                  />
                                  <span>{mat.name}</span>
                                </button>
                              );
                            })}
                          </div>
                        </div>

                        <div className="field-label">
                          <span>房间门洞方向 (door_side)</span>
                          <div className="rotation-grid">
                            {(
                              [
                                ['bottom', '下方'],
                                ['top', '上方'],
                                ['left', '左侧'],
                                ['right', '右侧'],
                              ] as const
                            ).map(([side, label]) => {
                              const currentSide =
                                typeof selectedComponent.custom_props?.door_side === 'string'
                                  ? selectedComponent.custom_props.door_side
                                  : 'bottom';
                              return (
                                <button
                                  key={side}
                                  type="button"
                                  className={`rot-pill ${currentSide === side ? 'active' : ''}`}
                                  onClick={() =>
                                    onUpdateComponent(selectedComponent.id, {
                                      custom_props: {
                                        ...(selectedComponent.custom_props ?? {}),
                                        door_side: side,
                                      },
                                    })
                                  }
                                >
                                  {label}
                                </button>
                              );
                            })}
                          </div>
                        </div>
                      </>
                    )}

                    {/* Lamp Floor Light Switch (`lamp_floor`) */}
                    {selectedComponent.type === 'lamp_floor' && (
                      <div className="switch-row">
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontSize: 12, fontWeight: 600 }}>氛围暖光开关 (lit)</div>
                          <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                            运行态直接点击落地灯也可随时开关并持久化
                          </div>
                        </div>
                        <button
                          type="button"
                          role="switch"
                          aria-checked={selectedComponent.custom_props?.lit !== false}
                          className={`toggle-switch ${
                            selectedComponent.custom_props?.lit !== false ? 'on' : ''
                          }`}
                          onClick={() => {
                            const nextLit = !(selectedComponent.custom_props?.lit !== false);
                            onUpdateComponent(selectedComponent.id, {
                              custom_props: {
                                ...(selectedComponent.custom_props ?? {}),
                                lit: nextLit,
                              },
                            });
                          }}
                        >
                          <span className="toggle-knob" />
                        </button>
                      </div>
                    )}

                    {/* Node Binding (workstation) */}
                    {selectedComponent.type === 'workstation' && (
                      <>
                        <label className="field-label">
                          <span>分配节点 (bind_node_id)</span>
                          <select
                            className="select mono"
                            value={selectedComponent.bind_node_id ?? ''}
                            onChange={(e) =>
                              onUpdateComponent(selectedComponent.id, {
                                bind_node_id: e.target.value || undefined,
                              })
                            }
                          >
                            <option value="">-- 空置工位 --</option>
                            {nodes.map((n) => (
                              <option key={n.node_id} value={n.node_id}>
                                {n.node_id} (
                                {avatarBindings[n.node_id]?.display_name ||
                                  getNodeDisplayProfile(n.node_id).shortName}
                                )
                              </option>
                            ))}
                          </select>
                        </label>

                        {/* Optional Q-Version Chibi Avatar Portrait & 1-Click Picker */}
                        {(() => {
                          const wsAvatar = resolveAvatarSelection(
                            selectedComponent.custom_props,
                            avatarBindings,
                            selectedComponent.bind_node_id,
                          );
                          const wsSpritePack = wsAvatar.spritePackId
                            ? (spritePackMap.get(wsAvatar.spritePackId) ?? null)
                            : null;
                          const wsGlbModel = wsAvatar.model3dId
                            ? (glbModelMap.get(wsAvatar.model3dId) ?? null)
                            : null;
                          const nodeProf = selectedComponent.bind_node_id
                            ? getNodeDisplayProfile(selectedComponent.bind_node_id)
                            : null;
                          const boundNode = selectedComponent.bind_node_id
                            ? nodes.find((n) => n.node_id === selectedComponent.bind_node_id)
                            : null;
                          return (
                            <div
                              ref={inspectorAvatarRef}
                              className={`inspector-avatar-box ${
                                avatarHighlightPulse ? 'highlight-pulse' : ''
                              }`}
                            >
                              <div className="inspector-avatar-preview-row">
                                <AvatarPortrait
                                  presetId={wsAvatar.presetId}
                                  customUrl={wsAvatar.customUrl}
                                  spritePack={wsSpritePack}
                                  spriteClipUrls={spriteClipUrls}
                                  model3dId={wsAvatar.model3dId}
                                  glbModelName={wsGlbModel?.name}
                                  alt={selectedComponent.label}
                                  monogram={
                                    wsAvatar.preset?.monogram || nodeProf?.avatarText || 'WS'
                                  }
                                  accent={
                                    wsAvatar.preset?.accent ||
                                    selectedComponent.accent ||
                                    '#0284C7'
                                  }
                                  size={56}
                                  pose={getChibiPoseForNodeState(
                                    boundNode?.lifecycle_state,
                                    boundNode?.reason_code,
                                  )}
                                  showBase={true}
                                  showHardwareWhenEmpty
                                />
                                <div style={{ minWidth: 0, flex: 1 }}>
                                  <div style={{ fontWeight: 700, fontSize: 12.5 }}>
                                    {wsGlbModel || wsAvatar.model3dId
                                      ? `3D 模型：${wsGlbModel?.name ?? wsAvatar.model3dId}`
                                      : wsSpritePack
                                        ? `动作包：${wsSpritePack.name}`
                                        : wsAvatar.preset
                                          ? wsAvatar.preset.name
                                          : wsAvatar.customUrl
                                            ? '已绑定自定义人物形象'
                                            : '无形象（纯硬件工位）'}
                                  </div>
                                  <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                                    {wsGlbModel || wsAvatar.model3dId
                                      ? '外部 .glb 真 3D 立体模型已实时绑定至工位'
                                      : wsSpritePack
                                        ? '12fps 本地精灵图动作包已实时绑定至工位'
                                        : wsAvatar.preset
                                          ? wsAvatar.preset.subtitle
                                          : wsAvatar.customUrl
                                            ? '透明背景立绘将自动立于转椅处'
                                            : '当前以极简现代硬件工位呈现'}
                                  </div>
                                </div>
                              </div>

                              <AvatarPicker
                                value={{
                                  avatar_preset_id: wsAvatar.presetId,
                                  custom_avatar_url: wsAvatar.customUrl,
                                  sprite_pack_id: wsAvatar.spritePackId,
                                  model_3d_id: wsAvatar.model3dId,
                                }}
                                onChange={(next) =>
                                  onUpdateWorkstationAvatar(selectedComponent.id, next)
                                }
                                compact
                                searchable={false}
                                heading="人物形象 / 3D 模型 / 动作包（可选）"
                                spritePacks={spritePacks}
                                spriteClipUrls={spriteClipUrls}
                                onOpenSpritePackManager={
                                  onOpenSpritePackManager
                                    ? (onSelect) =>
                                        onOpenSpritePackManager(onSelect, selectedComponent.label)
                                    : undefined
                                }
                                glbModels={glbModels}
                                glbModelUrls={glbModelUrls}
                                onImportGlbFile={onImportGlbFile}
                                onRotateGlbYaw={onRotateGlbYaw}
                                onDeleteGlbModel={onDeleteGlbModel}
                              />
                            </div>
                          );
                        })()}
                      </>
                    )}

                    {/* Space Binding (room_zone or meeting_table) */}
                    {(selectedComponent.type === 'room_zone' ||
                      selectedComponent.type === 'meeting_table') && (
                      <label className="field-label">
                        <span>绑定协作空间 (bind_space_id)</span>
                        <select
                          className="select mono"
                          value={selectedComponent.bind_space_id ?? ''}
                          onChange={(e) =>
                            onUpdateComponent(selectedComponent.id, {
                              bind_space_id: e.target.value || undefined,
                            })
                          }
                        >
                          <option value="">-- 仅空间分区（未绑定） --</option>
                          {spaces.map((s) => (
                            <option key={s.space_id} value={s.space_id}>
                              {s.space_id} (type={s.space_type})
                            </option>
                          ))}
                        </select>
                      </label>
                    )}

                    {/* Accent Swatches */}
                    <div className="field-label">
                      <span>强调色 (accent)</span>
                      <div className="swatch-row">
                        {ACCENT_PRESETS.map((hex) => (
                          <button
                            key={hex}
                            type="button"
                            className={`color-swatch ${selectedComponent.accent === hex ? 'active' : ''}`}
                            style={{ background: hex }}
                            onClick={() =>
                              onUpdateComponent(selectedComponent.id, { accent: hex })
                            }
                            title={hex}
                          />
                        ))}
                        <input
                          className="input mono"
                          style={{ width: 92, padding: '4px 8px', fontSize: 11.5 }}
                          value={selectedComponent.accent ?? ''}
                          onChange={(e) =>
                            onUpdateComponent(selectedComponent.id, { accent: e.target.value })
                          }
                          placeholder="#22D3EE"
                        />
                      </div>
                    </div>
                  </div>
                </div>

                {/* Arbitrary custom_props JSON editor */}
                <div className="glass-card">
                  <div className="param-row" style={{ marginBottom: 6 }}>
                    <span style={{ fontWeight: 600, fontSize: 12 }}>
                      扩展自定义属性 (custom_props JSON)
                    </span>
                    <button
                      type="button"
                      className="btn btn-primary btn-xs"
                      onClick={handleApplyCustomProps}
                    >
                      <Check size={11} />
                      应用 JSON
                    </button>
                  </div>
                  <textarea
                    className="textarea mono"
                    style={{ minHeight: 110, fontSize: 11.5 }}
                    value={propsJsonText}
                    onChange={(e) => setPropsJsonText(e.target.value)}
                  />
                  {propsJsonError && (
                    <div style={{ color: 'var(--accent-rose)', fontSize: 11.5, marginTop: 4 }}>
                      {propsJsonError}
                    </div>
                  )}
                </div>

                {/* Duplicate / Delete */}
                <div style={{ display: 'flex', gap: 8 }}>
                  <button
                    type="button"
                    className="btn"
                    style={{ flex: 1 }}
                    onClick={() => onDuplicateComponent(selectedComponent.id)}
                  >
                    <Copy size={13} />
                    复制组件
                  </button>
                  <button
                    type="button"
                    className="btn btn-rose"
                    style={{ flex: 1 }}
                    onClick={() => onDeleteComponent(selectedComponent.id)}
                  >
                    <Trash2 size={13} />
                    删除组件
                  </button>
                </div>
              </>
            )}
          </div>
        )}
      </div>
    </aside>
  );
}
