import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  Bell,
  Brain,
  Clock,
  Code2,
  Coffee,
  Copy,
  Home,
  Layers,
  Maximize2,
  MessageSquare,
  Minus,
  Moon,
  Pin,
  Plug,
  Plus,
  Radio,
  RotateCcw,
  RotateCw,
  Save,
  Settings,
  ShieldAlert,
  Sparkles,
  Sun,
  Target,
  Trash2,
  UserPlus,
  Users,
  Wrench,
  X,
} from 'lucide-react';
import type {
  ActiveHandoff,
  ApprovalDecision,
  ApprovalPendingPayload,
  BlueprintMode,
  ChatMessage,
  ConsoleMode,
  CreateGoalBody,
  CreateScheduledTaskBody,
  PatchScheduledTaskBody,
  CreateSubtaskBody,
  DistillMemoryReq,
  DrawerKind,
  Envelope,
  EvolutionProposal,
  ExtDocDeltaPayload,
  FlowEdge,
  GoalWithSubtasks,
  HudFeedItem,
  MemCardPatchPayload,
  MemoryCard,
  MetricDeltaPayload,
  NodeMeta,
  NodeMetaPatchPayload,
  NodePricing,
  NodeRecordItem,
  OffboardMemPolicy,
  PhaseCode,
  ProtocolEventItem,
  ProtocolSpec,
  RelationImpression,
  RelationUpsertBody,
  ScheduledTask,
  UsageStats,
  SecurityPolicy,
  Space,
  SpaceMemberPayload,
  StateChangePayload,
  SubtaskRecord,
  TurnPhaseTrace,
  TurnStreamPayload,
  WorldStimulusBroadcastPayload,
  WorldStimulusRequest,
} from './types';
import {
  ERR_CODE_DICT,
  LIFECYCLE_DICT,
  OP_CODE_DICT,
  PHASE_CODE_DICT,
  REASONING_EFFORT_DICT,
  REASON_DICT,
  STIMULUS_KIND_DICT,
  getNodeDisplayProfile,
  lookupEntry,
} from './dictionary';
import { KhoraApiError, KhoraRestClient, KhoraWsClient, normalizeBaseUrl } from './khoraClient';
import {
  DemoProtocolSimulator,
  buildDemoReflectionNote,
  createInitialDemoSnapshot,
} from './demoEngine';
import {
  FLOOR_MATERIALS,
  FLOORPLAN_EXT_KEY,
  FLOORPLAN_EXT_NAMESPACE,
  MIN_SHELL_H,
  MIN_SHELL_W,
  type ComponentRotation,
  type FloorMaterial,
  type FloorplanComponent,
  type FloorplanComponentType,
  type FloorplanDocument,
  clampShellEntranceX,
  createComponentTemplate,
  createDefaultFloorplan,
  getCatalogItem,
  loadLocalFloorplan,
  normalizeFloorplanDocument,
  normalizeRotation,
  saveLocalFloorplan,
  snapToGrid,
} from './floorplanSchema';
import {
  type EmployeeLocationKind,
  type EmployeeLocationTarget,
  type EmployeeLocationsMap,
  type InteractionFxSignal,
  type ViewportState,
} from './components/BlueprintFloorplan';
import {
  SHELTER_EXT_KEY,
  SHELTER_EXT_NAMESPACE,
  type ShelterDocument,
  type ShelterRoom,
  type ShelterRoomKind,
  addFloorToShelter,
  createDefaultShelter,
  expandShelterWings,
  loadLocalShelter,
  normalizeShelterDocument,
  saveLocalShelter,
} from './shelterSchema';
import {
  ShelterSanctuary,
  type ApproachNodeSignal,
  type ShelterActionTrigger,
  type StepAsideSignal,
  type ThoughtBubbleSignal,
  computeFitShelterViewport,
} from './components/ShelterSanctuary';

export type { EmployeeLocationKind, EmployeeLocationTarget, EmployeeLocationsMap };
import { HudEventFeed } from './components/HudEventFeed';
import { InspectorDrawer } from './components/InspectorDrawer';
import { WorkOverviewPanel } from './components/WorkOverviewPanel';
import { GuestVisitorModal } from './components/AccessShowcasePanel';
import { UsageAnalyticsView } from './components/UsageAnalyticsView';
import { HippocampusBrainView } from './components/HippocampusBrainView';
import { HumanInboxPopover, type HumanInboxItem } from './components/HumanInboxPopover';
import {
  TaskKanbanView,
  type PatchSubtaskBody,
  type SubtaskProgressCheckpoint,
} from './components/TaskKanbanView';
import type {
  HumanPerspectiveMode,
  SettingsSubTab,
  WorldGuardrailsSnapshot,
  WorldWebhookEndpoint,
} from './components/FlowsView';
import {
  buildDefaultWebhookRenderConfig,
  buildWorldManifestPayload,
  buildWorldObjectsPayload,
  getWorldSkin,
  type WorldArtifactItem,
  type WorldDigestSnapshot,
  type WorldObjectLiveItem,
  type WorldSkillPlaybook,
  type WorldSkinId,
} from './worldSkins';
import {
  AVATAR_BINDINGS_EXT_KEY,
  AVATAR_BINDINGS_EXT_NAMESPACE,
  type AvatarBindingsMap,
  loadLocalAvatarBindings,
  normalizeAvatarBindings,
  saveLocalAvatarBindings,
} from './avatarPresets';
import type { AvatarPickerValue } from './components/AvatarPicker';
import {
  RegisterEmployeeModal,
  type RegisterEmployeeInput,
  type RegisterEmployeeSubmitResult,
} from './components/RegisterEmployeeModal';
import {
  AGENT_PROFILES_EXT_KEY,
  AGENT_PROFILES_EXT_NAMESPACE,
  DEFAULT_AGENT_PROFILES,
  type AgentProfilesMap,
  accessKindToNodeKind,
  inferFallbackAgentProfile,
  loadLocalAgentProfiles,
  normalizeAgentProfiles,
  saveLocalAgentProfiles,
} from './agentProfiles';
import {
  type SpriteActionPack,
  type SpriteActionSlot,
  ensureSpritePackUrls,
  listSpritePacks,
} from './spritePacks';
import {
  SPRITE_BLOBS_EXT_NAMESPACE,
  SPRITE_PACKS_EXT_NAMESPACE,
  SPRITE_PACKS_MANIFEST_KEY,
  type ExtSyncTransport,
  type SpriteSyncMode,
  createDevExtTransport,
  createLiveExtTransport,
  probeDevExtSyncAvailable,
  pullSpritePacksFromTransport,
} from './spriteSync';
import {
  GLB_BLOBS_EXT_NAMESPACE,
  GLB_MODELS_EXT_NAMESPACE,
  GLB_MODELS_MANIFEST_KEY,
  type GlbModelMeta,
  deleteGlbModel,
  deleteGlbModelFromTransport,
  ensureAllGlbModelUrls,
  importGlbFileToStore,
  listGlbModels,
  pullGlbModelsFromTransport,
  pushGlbModelsManifest,
  saveGlbModelMeta,
  uploadGlbModelToTransport,
} from './three/glbModelStore';
import { SpritePackManagerModal } from './components/SpritePackManagerModal';
import { isLowMemoryMobileBrowser } from './mobileRuntime';

const LS_HUB_URL = 'khora_console_hub_url';
const LS_TOKEN = 'khora_console_token';
const LS_THEME = 'khora_floorplan_theme_v3';

function consumeAuthParamsFromUrl(): { token?: string; hub?: string } {
  if (typeof window === 'undefined') return {};
  try {
    const hashRaw = window.location.hash.startsWith('#')
      ? window.location.hash.slice(1)
      : window.location.hash;
    const hashParams = new URLSearchParams(hashRaw);
    const searchParams = new URLSearchParams(window.location.search);
    const urlToken = (hashParams.get('token') || searchParams.get('token') || '').trim();
    const urlHub = (hashParams.get('hub') || searchParams.get('hub') || '').trim();
    if (urlToken) {
      localStorage.setItem(LS_TOKEN, urlToken);
    }
    if (urlHub && (urlHub.startsWith('http://') || urlHub.startsWith('https://'))) {
      localStorage.setItem(LS_HUB_URL, urlHub.replace(/\/+$/, ''));
    }
    if (urlToken || urlHub) {
      window.history.replaceState(null, '', window.location.pathname);
    }
    return { token: urlToken || undefined, hub: urlHub || undefined };
  } catch {
    return {};
  }
}

const MAX_HISTORY_SNAPSHOTS = 40;

function cloneFloorplanDoc(doc: FloorplanDocument): FloorplanDocument {
  return {
    ...doc,
    shell: { ...doc.shell },
    components: doc.components.map((c) => ({
      ...c,
      custom_props: c.custom_props ? { ...c.custom_props } : undefined,
    })),
  };
}

type ContextMenuState =
  | { kind: 'component'; compId: string; x: number; y: number }
  | { kind: 'canvas'; worldX: number; worldY: number; x: number; y: number }
  | { kind: 'actor'; nodeId: string; x: number; y: number };

interface ToastItem {
  id: string;
  text: string;
  tone: 'cyan' | 'emerald' | 'amber' | 'rose';
}

interface NodeRecordsBucket {
  items: NodeRecordItem[];
  hasMore: boolean;
  nextBeforeSeq: number | null;
  loading: boolean;
}

function buildInitialNodeRecordsMap(
  initial: Record<string, NodeRecordItem[]>,
): Record<string, NodeRecordsBucket> {
  const out: Record<string, NodeRecordsBucket> = {};
  for (const [nodeId, items] of Object.entries(initial)) {
    out[nodeId] = {
      items: [...items],
      hasMore: false,
      nextBeforeSeq: null,
      loading: false,
    };
  }
  return out;
}

function mergeDedupeRecords(
  incoming: NodeRecordItem[],
  existing: NodeRecordItem[],
): NodeRecordItem[] {
  const byEventId = new Map<string, NodeRecordItem>();
  const turn204Seen = new Set<string>();

  for (const item of [...incoming, ...existing]) {
    if (byEventId.has(item.event_id)) continue;
    if (item.op === 204) {
      const tid = typeof item.payload.turn_id === 'string' ? item.payload.turn_id : '';
      if (tid) {
        if (turn204Seen.has(tid)) continue;
        turn204Seen.add(tid);
      }
    }
    byEventId.set(item.event_id, item);
  }

  return Array.from(byEventId.values()).sort((a, b) => {
    if (b.ts !== a.ts) return b.ts - a.ts;
    return b.seq_id - a.seq_id;
  });
}

function computeFitViewport(shell: FloorplanDocument['shell']): ViewportState {
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1440;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 900;
  const padX = 120;
  const padTop = 96;
  const padBottom = 132;
  const availW = Math.max(400, vw - padX * 2);
  const availH = Math.max(300, vh - padTop - padBottom);
  const scale = Math.min(availW / shell.w, availH / shell.h, 1.08);
  const zoom = Math.max(0.18, Math.min(2.6, Number(scale.toFixed(3))));
  const cx = shell.x + shell.w / 2;
  const cy = shell.y + shell.h / 2;
  const tx = Math.round(vw / 2 - cx * zoom);
  const ty = Math.round(padTop + availH / 2 - cy * zoom);
  return { tx, ty, zoom };
}

interface ParsedOp201Result {
  isSystemAction: boolean;
  displayContent: string;
  effectiveFromId: string;
  trigger_kind: ChatMessage['trigger_kind'];
  trigger_label: string;
  trigger_excerpt: string;
}

function parseIncomingOp201(fromRaw: string, contentRaw: string): ParsedOp201Result {
  const trimmed = contentRaw.trim();
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    try {
      const obj = JSON.parse(trimmed) as Record<string, unknown>;
      if (obj && typeof obj === 'object' && obj.world_rule === 'sensory_stimulus') {
        const src = String(obj.source_node_id ?? fromRaw ?? 'world');
        const facts =
          obj.facts && typeof obj.facts === 'object'
            ? (obj.facts as Record<string, unknown>)
            : {};
        const ev = String(facts.event ?? '').trim();
        const act = String(facts.action ?? '').trim();
        const cap = String(facts.caption ?? facts.note ?? facts.summary ?? '').trim();
        const room = String(obj.room_id ?? facts.room_id ?? '').trim();
        const objId = String(facts.object_id ?? '').trim();
        let summary = '';
        if (ev === 'peer_online') {
          const peer = String(facts.peer_node_id ?? src);
          summary = `⚡ 感知到同事 ${peer} 上线就绪`;
        } else if (ev === 'peer_offline') {
          const peer = String(facts.peer_node_id ?? src);
          summary = `⚡ 感知到同事 ${peer} 离线`;
        } else if (act) {
          summary = `⚡ 感知到 ${src} 执行动作「${act}」${cap ? `：${cap}` : ''}`;
        } else if (objId) {
          summary = `⚡ 感知到 ${src} 与场景物件「${objId}」互动${cap ? `：${cap}` : ''}`;
        } else if (ev) {
          summary = `⚡ 环境感知 (${ev}) · 来自 ${src}${cap ? `：${cap}` : ''}`;
        } else {
          summary = `⚡ 环境感知动态 · 来自 ${src}`;
        }
        if (room) summary += `（${room}）`;
        return {
          isSystemAction: true,
          displayContent: summary,
          effectiveFromId: src,
          trigger_kind: 'action',
          trigger_label: '因环境感知自主触发',
          trigger_excerpt: summary.replace(/^⚡\s*/, ''),
        };
      }
      if (
        obj &&
        typeof obj === 'object' &&
        (typeof obj.title === 'string' ||
          typeof obj.acceptance_criteria === 'string' ||
          typeof obj.subtask_id === 'string' ||
          typeof obj.goal_id === 'string')
      ) {
        const parts: string[] = [];
        if (typeof obj.title === 'string' && obj.title.trim()) {
          parts.push(`**${obj.title.trim()}**`);
        }
        if (typeof obj.description === 'string' && obj.description.trim()) {
          parts.push(obj.description.trim());
        } else if (typeof obj.instruction === 'string' && obj.instruction.trim()) {
          parts.push(obj.instruction.trim());
        } else if (typeof obj.message === 'string' && obj.message.trim()) {
          parts.push(obj.message.trim());
        }
        if (typeof obj.acceptance_criteria === 'string' && obj.acceptance_criteria.trim()) {
          parts.push(`验收标准：${obj.acceptance_criteria.trim()}`);
        }
        const readable = parts.length > 0 ? parts.join('\n') : trimmed;
        const excerpt = readable.replace(/\s+/g, ' ').slice(0, 64);
        return {
          isSystemAction: false,
          displayContent: readable,
          effectiveFromId: fromRaw,
          trigger_kind: 'goal',
          trigger_label: '因目标任务触发',
          trigger_excerpt: readable.length > 64 ? `${excerpt}…` : excerpt,
        };
      }
    } catch {
      // fall through to plain text parsing
    }
  }

  const excerpt = trimmed.length > 64 ? `${trimmed.slice(0, 64)}…` : trimmed;
  const isGoal =
    /\[?goal|goal_|st_\d|子任务|验收|subtask/i.test(trimmed) || fromRaw.startsWith('goal');
  const isSchedule = fromRaw.startsWith('sched');
  const isOperator =
    fromRaw === 'operator' ||
    fromRaw === 'client' ||
    fromRaw.startsWith('cli') ||
    fromRaw.startsWith('admin');
  const isPeer = !isGoal && !isSchedule && !isOperator;
  const trigger_kind: ChatMessage['trigger_kind'] = isGoal
    ? 'goal'
    : isSchedule
      ? 'schedule'
      : isPeer
        ? 'peer'
        : 'operator';
  const trigger_label = isGoal
    ? '因目标任务触发'
    : isSchedule
      ? '因定时任务触发'
      : isPeer
        ? `回应 ${fromRaw} 的呼叫`
        : '回复你的指令';
  return {
    isSystemAction: false,
    displayContent: trimmed,
    effectiveFromId: fromRaw,
    trigger_kind,
    trigger_label,
    trigger_excerpt: excerpt,
  };
}

const IS_CLOUD_LIVE_ONLY = !(
  (import.meta as unknown as { env?: { DEV?: boolean } }).env?.DEV ?? false
);

export default function App() {
  // Default to Bright Daytime Architectural Room Studio ('light')
  const [theme, setTheme] = useState<'dark' | 'light'>(() => {
    const saved = localStorage.getItem(LS_THEME);
    return saved === 'dark' ? 'dark' : 'light';
  });
  const sendDesktopNotice = useCallback((title: string, body: string) => {
    try {
      if (localStorage.getItem('khora_desktop_notify_v1') !== '1') return;
      if (typeof window === 'undefined' || !('Notification' in window)) return;
      if (Notification.permission !== 'granted') return;
      const n = new Notification(`Khora · ${title}`, { body, silent: false });
      n.onclick = () => {
        window.focus();
        n.close();
      };
    } catch {
      // ignore unsupported desktop notification environments
    }
  }, []);

  const [showRawCodes, setShowRawCodes] = useState(false);
  const [showDemoSimTools, setShowDemoSimTools] = useState(false);
  const [humanInboxOpen, setHumanInboxOpen] = useState(false);
  const [humanInboxItems, setHumanInboxItems] = useState<HumanInboxItem[]>(() => {
    try {
      const raw = localStorage.getItem('khora_human_inbox_v1');
      if (!raw) return [];
      const parsed = JSON.parse(raw);
      return Array.isArray(parsed) ? (parsed as HumanInboxItem[]).slice(0, 40) : [];
    } catch {
      return [];
    }
  });

  const pushHumanInboxItem = useCallback((item: Omit<HumanInboxItem, 'read'>) => {
    setHumanInboxItems((prev) => {
      if (prev.some((x) => x.id === item.id)) return prev;
      const next = [{ ...item, read: false }, ...prev].slice(0, 40);
      try {
        localStorage.setItem('khora_human_inbox_v1', JSON.stringify(next));
      } catch {}
      return next;
    });
  }, []);
  const [mode, setMode] = useState<ConsoleMode>(IS_CLOUD_LIVE_ONLY ? 'live' : 'demo');
  const [blueprintMode, setBlueprintMode] = useState<BlueprintMode>('run');
  const [openDrawer, setOpenDrawer] = useState<DrawerKind>(null);
  const [workspaceView, setWorkspaceView] = useState<'world' | 'overview' | 'kanban' | 'brain' | 'usage'>('world');
  const [usageRefreshSeq, setUsageRefreshSeq] = useState(0);
  const worldGuardrailsRef = useRef<WorldGuardrailsSnapshot | null>(null);
  const [kanbanFocus, setKanbanFocus] = useState<{
    subtaskId?: string | null;
    openQuickGoal?: boolean;
    seq: number;
  } | null>(null);
  const [settingsTab, setSettingsTab] = useState<SettingsSubTab>('connect');
  const [subtaskProgressMap, setSubtaskProgressMap] = useState<
    Record<string, SubtaskProgressCheckpoint>
  >({});
  const [worldGuardrails, setWorldGuardrails] = useState<WorldGuardrailsSnapshot | null>(null);
  worldGuardrailsRef.current = worldGuardrails;
  const [worldWebhooks, setWorldWebhooks] = useState<WorldWebhookEndpoint[]>([]);
  const [worldDigest, setWorldDigest] = useState<WorldDigestSnapshot | null>(null);
  const [worldObjects, setWorldObjects] = useState<WorldObjectLiveItem[]>([]);
  const [selectedWorldObjectId, setSelectedWorldObjectId] = useState<string | null>(null);
  const [worldObjNoteDraft, setWorldObjNoteDraft] = useState<string>('');
  const [worldObjTopicDraft, setWorldObjTopicDraft] = useState<string>('');
  const [worldObjFilter, setWorldObjFilter] = useState<string>('');
  const [worldObjBusy, setWorldObjBusy] = useState<boolean>(false);
  const [worldSkills, setWorldSkills] = useState<WorldSkillPlaybook[]>([]);
  const [worldArtifacts, setWorldArtifacts] = useState<WorldArtifactItem[]>([]);
  const [activeWorldSkinId, setActiveWorldSkinId] = useState<WorldSkinId>(() => {
    const saved = localStorage.getItem('khora_world_skin_v1');
    if (saved === 'starship-bridge' || saved === 'pixel-town' || saved === 'khora-studio-building') {
      return saved;
    }
    return 'khora-studio-building';
  });
  const activeWorldSkinIdRef = useRef<WorldSkinId>(activeWorldSkinId);
  activeWorldSkinIdRef.current = activeWorldSkinId;
  const [perspectiveMode, setPerspectiveMode] = useState<HumanPerspectiveMode>(() =>
    localStorage.getItem('khora_perspective_mode_v1') === 'participant' ? 'participant' : 'observer',
  );
  const [participantName, setParticipantName] = useState<string>(
    () => localStorage.getItem('khora_participant_name_v1') || '研究员',
  );
  const [liveAuthed, setLiveAuthed] = useState<boolean>(false);
  const [authGateUrl, setAuthGateUrl] = useState<string>('');
  const [authGateToken, setAuthGateToken] = useState<string>('');
  const [authGateError, setAuthGateError] = useState<string | null>(null);
  const [authGateBusy, setAuthGateBusy] = useState<boolean>(false);
  const urlAuthRef = useRef<{ token?: string; hub?: string } | null>(null);
  if (!urlAuthRef.current) {
    urlAuthRef.current = consumeAuthParamsFromUrl();
  }
  const [hubUrl, setHubUrl] = useState<string>(() => {
    if (urlAuthRef.current?.hub) return urlAuthRef.current.hub;
    const saved = localStorage.getItem(LS_HUB_URL);
    if (saved) return saved;
    if (typeof window !== 'undefined') {
      const { origin, port } = window.location;
      if (origin && origin.startsWith('http') && port !== '5173' && port !== '4173') {
        return origin;
      }
    }
    return 'http://127.0.0.1:18790';
  });
  const [token, setToken] = useState<string>(
    () => urlAuthRef.current?.token || localStorage.getItem(LS_TOKEN) || '',
  );
  const [wsConnected, setWsConnected] = useState(false);

  // Instant sandbox hydration
  const initialSnapRef = useRef<ReturnType<typeof createInitialDemoSnapshot> | null>(null);
  if (!initialSnapRef.current) {
    initialSnapRef.current = createInitialDemoSnapshot();
  }
  const initialSnap = initialSnapRef.current;

  // Floorplan Spatial Document State (persisted via `/v1/ext/ui.floorplan/default` + localStorage)
  const [floorplan, setFloorplan] = useState<FloorplanDocument>(
    () => loadLocalFloorplan() ?? createDefaultFloorplan(),
  );
  // 2D Fallout-Shelter Cutaway Multi-Floor Sanctuary State (persisted via `/v1/ext/ui.shelter/default` + localStorage)
  const [shelter, setShelter] = useState<ShelterDocument>(
    () => loadLocalShelter() ?? createDefaultShelter(),
  );
  const [shelterViewport, setShelterViewport] = useState<ViewportState>(() =>
    computeFitShelterViewport(loadLocalShelter() ?? createDefaultShelter()),
  );
  const [extDocVersion, setExtDocVersion] = useState<number>(1);
  const [extSyncStatus, setExtSyncStatus] = useState<'local' | 'saving' | 'synced' | 'error'>(
    'local',
  );
  const [extLastSavedAt, setExtLastSavedAt] = useState<number | null>(null);
  const [selectedComponentId, setSelectedComponentId] = useState<string | null>(null);
  const [viewport] = useState<ViewportState>(() =>
    computeFitViewport(floorplan.shell),
  );
  const [, setInteractionFx] = useState<InteractionFxSignal | null>(null);
  const [whiteboardModal, setWhiteboardModal] = useState<{ compId: string; label: string } | null>(
    null,
  );
  const [whiteboardInput, setWhiteboardInput] = useState<string>('');
  const [whiteboardSubmitting, setWhiteboardSubmitting] = useState<boolean>(false);
  const [undoStack, setUndoStack] = useState<FloorplanDocument[]>([]);
  const [redoStack, setRedoStack] = useState<FloorplanDocument[]>([]);
  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const [shelterActionTrigger, setShelterActionTrigger] = useState<ShelterActionTrigger | null>(
    null,
  );
  const [stepAsideSignal, setStepAsideSignal] = useState<StepAsideSignal | null>(null);
  const [thoughtBubbleSignal, setThoughtBubbleSignal] = useState<ThoughtBubbleSignal | null>(null);
  const [approachNodeSignal, setApproachNodeSignal] = useState<ApproachNodeSignal | null>(null);
  const [chatFocusSignal, setChatFocusSignal] = useState<number>(0);
  const [stageTalkInput, setStageTalkInput] = useState<string>('');
  const lastStreamBubbleAtRef = useRef<Record<string, number>>({});
  const [teamFeedFocusSignal, setTeamFeedFocusSignal] = useState<number>(0);
  const openTeamFeed = useCallback(() => {
    setOpenDrawer('chat');
    setTeamFeedFocusSignal((n) => n + 1);
  }, []);
  const [recordsFocusSignal, setRecordsFocusSignal] = useState<number>(0);
  const [metaFocusSignal, setMetaFocusSignal] = useState<number>(0);
  const [activeNodeSubTab, setActiveNodeSubTab] = useState<'terminal' | 'records' | 'params'>(
    'terminal',
  );
  const [avatarPickerFocusSignal, setAvatarPickerFocusSignal] = useState<number>(0);
  const [avatarBindings, setAvatarBindings] = useState<AvatarBindingsMap>(() =>
    loadLocalAvatarBindings(),
  );
  const [agentProfilesMap, setAgentProfilesMap] = useState<AgentProfilesMap>(() =>
    loadLocalAgentProfiles(),
  );
  const [employeeLocations, setEmployeeLocations] = useState<EmployeeLocationsMap>({});
  const [registerModal, setRegisterModal] = useState<{
    open: boolean;
    worldPos?: { x: number; y: number } | null;
    inspectNodeId?: string | null;
  }>({ open: false, worldPos: null, inspectNodeId: null });
  const [spritePacks, setSpritePacks] = useState<SpriteActionPack[]>([]);
  const [spriteClipUrls, setSpriteClipUrls] = useState<Record<string, string>>({});
  const [glbModels, setGlbModels] = useState<GlbModelMeta[]>([]);
  const [glbModelUrls, setGlbModelUrls] = useState<Record<string, string>>({});
  const [devSyncAvailable, setDevSyncAvailable] = useState<boolean>(false);
  const [isReadOnlyObserver, setIsReadOnlyObserver] = useState<boolean>(false);
  const [guestModalOpen, setGuestModalOpen] = useState<boolean>(false);
  const [spriteSyncMessage, setSpriteSyncMessage] = useState<string | null>(null);
  const [spritePackModal, setSpritePackModal] = useState<{
    open: boolean;
    initialPackId?: string | null;
    bindTargetLabel?: string | null;
    onBindPack?: ((packId: string) => void) | null;
  }>({ open: false });

  // Engine Domain State (in production cloud builds, start strictly clean with 0 fake sandbox data)
  const [spec, setSpec] = useState<ProtocolSpec | null>(() =>
    IS_CLOUD_LIVE_ONLY ? null : initialSnap.spec,
  );
  const [nodes, setNodes] = useState<NodeMeta[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.nodes,
  );
  const [spaces, setSpaces] = useState<Space[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.spaces,
  );
  const [memoryCards, setMemoryCards] = useState<MemoryCard[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.memoryCards,
  );
  const [approvals, setApprovals] = useState<ApprovalPendingPayload[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.approvals,
  );
  const [proposals, setProposals] = useState<EvolutionProposal[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.proposals,
  );
  const [flows, setFlows] = useState<FlowEdge[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.flows,
  );
  const [nodeSecurityMap, setNodeSecurityMap] = useState<Record<string, SecurityPolicy>>({});
  const [nodePricingMap, setNodePricingMap] = useState<Record<string, NodePricing>>({});
  const [scheduledTasks, setScheduledTasks] = useState<ScheduledTask[]>([]);
  const [goals, setGoals] = useState<GoalWithSubtasks[]>(() => {
    if (IS_CLOUD_LIVE_ONLY) return [];
    const nowSec = Math.floor(Date.now() / 1000);
    return [
      {
        goal: {
          goal_id: 'goal_demo_dag',
          space_id: initialSnap.spaces[1]?.space_id ?? initialSnap.spaces[0]?.space_id ?? 'sp_team',
          created_by: 'operator',
          objective: '交付多节点鉴权中间件并通过边界安全验收',
          acceptance_criteria: '越权拦截 403/2001 与过期令牌边界测试全绿',
          status: 0,
          max_retries: 2,
          distilled_card_id: null,
          created_at: nowSec - 180,
          updated_at: nowSec - 30,
        },
        subtasks: [
          {
            subtask_id: 'st_demo_1',
            goal_id: 'goal_demo_dag',
            space_id:
              initialSnap.spaces[1]?.space_id ?? initialSnap.spaces[0]?.space_id ?? 'sp_team',
            owner_node_id: initialSnap.nodes[0]?.node_id ?? 'n_dev',
            verifier_node_id: initialSnap.nodes[1]?.node_id ?? 'n_rev',
            depends_on: [],
            content: '实现 JWT 签名校验并补充时间偏移容错测试',
            status: 3,
            retries: 1,
            max_retries: 2,
            active_turn_id: 't_demo_verify',
            last_feedback: '首次验收打回：缺少 clock_skew > 30s 边界用例（已自愈重试）',
            result_summary: '已补充 clock_skew 边界单测并全绿',
            created_at: nowSec - 170,
            updated_at: nowSec - 25,
          },
          {
            subtask_id: 'st_demo_2',
            goal_id: 'goal_demo_dag',
            space_id:
              initialSnap.spaces[1]?.space_id ?? initialSnap.spaces[0]?.space_id ?? 'sp_team',
            owner_node_id: initialSnap.nodes[0]?.node_id ?? 'n_dev',
            verifier_node_id: null,
            depends_on: ['st_demo_1'],
            content: '打包发布并沉淀团队安全基线卡片',
            status: 0,
            retries: 0,
            max_retries: 2,
            active_turn_id: null,
            last_feedback: null,
            result_summary: null,
            created_at: nowSec - 165,
            updated_at: nowSec - 165,
          },
        ],
      },
    ];
  });
  const [nodeRelationsMap, setNodeRelationsMap] = useState<Record<string, RelationImpression[]>>(
    () => (IS_CLOUD_LIVE_ONLY ? {} : initialSnap.initialRelations),
  );
  const [messages, setMessages] = useState<ChatMessage[]>(() =>
    IS_CLOUD_LIVE_ONLY ? [] : initialSnap.initialMessages,
  );
  const [nodeRecordsMap, setNodeRecordsMap] = useState<Record<string, NodeRecordsBucket>>(() =>
    IS_CLOUD_LIVE_ONLY ? {} : buildInitialNodeRecordsMap(initialSnap.initialNodeRecords),
  );
  const [selectedNodeId, setSelectedNodeId] = useState<string>(() =>
    IS_CLOUD_LIVE_ONLY ? '' : (initialSnap.nodes[0]?.node_id ?? ''),
  );
  const [activePhaseByNode, setActivePhaseByNode] = useState<
    Record<string, PhaseCode | undefined>
  >({});
  const [activeTurnByNode, setActiveTurnByNode] = useState<
    Record<string, string | undefined>
  >({});
  const [activeHandoff, setActiveHandoff] = useState<ActiveHandoff | null>(null);
  const [toasts, setToasts] = useState<ToastItem[]>([]);

  const bootTs = Math.floor(Date.now() / 1000);
  const [events, setEvents] = useState<ProtocolEventItem[]>(() =>
    IS_CLOUD_LIVE_ONLY
      ? []
      : [
          {
            id: 'ev_boot_404',
            ts: bootTs,
            op: 404,
            seq: 99,
            summary: 'n_gemini 请求工具 shell.exec 审批 (apr_demo_01)',
            raw: { v: 1, op: 404, seq: 99, ts: bootTs, p: initialSnap.approvals[0] },
          },
        ],
  );

  const [hudFeed, setHudFeed] = useState<HudFeedItem[]>(() =>
    IS_CLOUD_LIVE_ONLY
      ? []
      : [
    {
      id: 'feed_boot_1',
      ts: bootTs,
      op: 404,
      text: '[n_gemini] 申请调用 shell.exec · 等待人工授权',
      tone: 'amber',
    },
    {
      id: 'feed_boot_2',
      ts: bootTs - 6,
      op: 401,
      text: '[n_claude] 进入低功耗休眠态 · 空闲超时 (5:101)',
      tone: 'violet',
    },
    {
      id: 'feed_boot_3',
      ts: bootTs - 14,
      op: 402,
      text: '[n_deepseek] 已进驻协作方盒 sp_team · 成员数 3',
      tone: 'cyan',
    },
    {
      id: 'feed_boot_4',
      ts: bootTs - 22,
      op: 406,
      text: '[floorplan] 现代工作室平面图已就绪 · ui.floorplan/default',
      tone: 'emerald',
    },
  ]);

  // Refs for stable callbacks
  const wsRef = useRef<KhoraWsClient>(new KhoraWsClient());
  const simRef = useRef<DemoProtocolSimulator>(new DemoProtocolSimulator());
  const handoffTimerRef = useRef<number | null>(null);
  const relayReturnTimerRef = useRef<number | null>(null);
  const extSaveTimerRef = useRef<number | null>(null);
  const shelterSaveTimerRef = useRef<number | null>(null);
  const lastPhaseBroadcastRef = useRef<Record<string, string>>({});
  const demoRecordSeqRef = useRef<number>(2000);
  const turnStreamCacheRef = useRef<
    Record<string, { spaceId: string; output: string; phases: TurnPhaseTrace[] }>
  >({});
  const openDrawerRef = useRef<DrawerKind>(openDrawer);
  openDrawerRef.current = openDrawer;
  const workspaceViewRef = useRef(workspaceView);
  workspaceViewRef.current = workspaceView;
  const eventsRingRef = useRef<ProtocolEventItem[]>([]);
  const lastEventsFlushAtRef = useRef<number>(0);
  const extReloadTimersRef = useRef<Record<string, number>>({});
  const activeNodeSubTabRef = useRef<'terminal' | 'records' | 'params'>(activeNodeSubTab);
  activeNodeSubTabRef.current = activeNodeSubTab;
  const selectedNodeIdRef = useRef<string>(selectedNodeId);
  selectedNodeIdRef.current = selectedNodeId;
  const flowsRef = useRef<FlowEdge[]>(flows);
  flowsRef.current = flows;
  const nodesRef = useRef<NodeMeta[]>(nodes);
  nodesRef.current = nodes;
  const modeRef = useRef<ConsoleMode>(mode);
  modeRef.current = mode;
  const hubUrlRef = useRef<string>(hubUrl);
  hubUrlRef.current = hubUrl;
  const tokenRef = useRef<string>(token);
  tokenRef.current = token;
  const extDocVersionRef = useRef<number>(extDocVersion);
  extDocVersionRef.current = extDocVersion;
  const floorplanRef = useRef<FloorplanDocument>(floorplan);
  floorplanRef.current = floorplan;
  const shelterRef = useRef<ShelterDocument>(shelter);
  shelterRef.current = shelter;
  const remoteShelterVersionRef = useRef<number>(0);
  const undoStackRef = useRef<FloorplanDocument[]>(undoStack);
  undoStackRef.current = undoStack;
  const redoStackRef = useRef<FloorplanDocument[]>(redoStack);
  redoStackRef.current = redoStack;
  const avatarBindingsRef = useRef<AvatarBindingsMap>(avatarBindings);
  avatarBindingsRef.current = avatarBindings;
  const agentProfilesRef = useRef<AgentProfilesMap>(agentProfilesMap);
  agentProfilesRef.current = agentProfilesMap;
  const avatarExtVersionRef = useRef<number>(1);
  const devSyncAvailableRef = useRef<boolean>(devSyncAvailable);
  devSyncAvailableRef.current = devSyncAvailable;
  const spriteManifestVersionRef = useRef<number>(0);
  const glbManifestVersionRef = useRef<number>(0);
  const remoteFloorplanVersionRef = useRef<number>(0);
  const remoteAvatarVersionRef = useRef<number>(0);
  const remoteAgentProfilesVersionRef = useRef<number>(0);
  const spriteSyncInFlightRef = useRef<boolean>(false);
  const glbSyncInFlightRef = useRef<boolean>(false);
  const glbModelsRef = useRef<GlbModelMeta[]>(glbModels);
  glbModelsRef.current = glbModels;

  const spriteSyncMode: SpriteSyncMode =
    mode === 'live' ? 'live' : devSyncAvailable ? 'dev' : 'local';

  const activeSpriteSyncTransport = useMemo<ExtSyncTransport | null>(() => {
    if (mode === 'live') {
      return createLiveExtTransport(new KhoraRestClient(hubUrl, token));
    }
    if (devSyncAvailable) {
      return createDevExtTransport();
    }
    return null;
  }, [mode, hubUrl, token, devSyncAvailable]);

  const getActiveSyncTransport = useCallback((): ExtSyncTransport | null => {
    if (modeRef.current === 'live') {
      return createLiveExtTransport(new KhoraRestClient(hubUrlRef.current, tokenRef.current));
    }
    if (devSyncAvailableRef.current) {
      return createDevExtTransport();
    }
    return null;
  }, []);

  const pushHudFeed = useCallback(
    (text: string, tone: HudFeedItem['tone'], op: number, ts?: number) => {
      const item: HudFeedItem = {
        id: `hud_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`,
        ts: ts || Math.floor(Date.now() / 1000),
        op,
        text,
        tone,
      };
      setHudFeed((prev) => [item, ...prev.slice(0, 79)]);
    },
    [],
  );

  const triggerInteractionFx = useCallback(
    (compId: string, kind: InteractionFxSignal['kind'], color: string) => {
      setInteractionFx({
        id: `fx_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`,
        compId,
        kind,
        color,
      });
    },
    [],
  );

  const pushToast = useCallback((text: string, tone: ToastItem['tone'] = 'cyan') => {
    const id = `${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
    setToasts((prev) => [...prev.slice(-2), { id, text, tone }]);
    window.setTimeout(() => {
      setToasts((prev) => prev.filter((t) => t.id !== id));
    }, 3200);
  }, []);

  const triggerHandoffBeam = useCallback(
    (fromNodeId: string, toNodeId: string, spaceId: string) => {
      if (handoffTimerRef.current !== null) {
        window.clearTimeout(handoffTimerRef.current);
      }
      setActiveHandoff({ fromNodeId, toNodeId, spaceId, ts: Date.now() });
      handoffTimerRef.current = window.setTimeout(() => {
        setActiveHandoff(null);
        handoffTimerRef.current = null;
      }, 3400);
    },
    [],
  );

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem(LS_THEME, theme);
  }, [theme]);

  // Hydrate user-imported Local Sprite-Sheet Action Packs & External .glb 3D Models from IndexedDB on mount
  // Skip eager multi-100MB 5K sprite-blob & GLB hydration on mobile/iOS WebKit to avoid Jetsam OOM crash loops.
  useEffect(() => {
    if (isLowMemoryMobileBrowser()) return;
    let active = true;
    void (async () => {
      const [packs, models] = await Promise.all([listSpritePacks(), listGlbModels()]);
      if (!active) return;
      setSpritePacks(packs);
      setGlbModels(models);
      if (packs.length > 0) {
        const urls = await ensureSpritePackUrls(packs);
        if (active) setSpriteClipUrls(urls);
      }
      if (models.length > 0) {
        const modelUrls = await ensureAllGlbModelUrls(models);
        if (active) setGlbModelUrls(modelUrls);
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  // Probe Vite dev multi-IP sync middleware once on mount (silently false in prod static builds)
  useEffect(() => {
    let active = true;
    void probeDevExtSyncAvailable().then((ok) => {
      if (!active) return;
      devSyncAvailableRef.current = ok;
      setDevSyncAvailable(ok);
    });
    return () => {
      active = false;
    };
  }, []);

  const syncSpritePacksNow = useCallback(
    async (opts?: { transport?: ExtSyncTransport | null; silent?: boolean; force?: boolean }) => {
      const transport = opts?.transport !== undefined ? opts.transport : getActiveSyncTransport();
      if (!transport) return;
      if (spriteSyncInFlightRef.current) return;
      spriteSyncInFlightRef.current = true;
      try {
        const localPacks = await listSpritePacks();
        const priorityPackIds = Array.from(
          new Set(
            Object.values(avatarBindingsRef.current)
              .map((b) => b?.sprite_pack_id)
              .filter((id): id is string => typeof id === 'string' && id.trim().length > 0),
          ),
        );
        const result = await pullSpritePacksFromTransport(transport, localPacks, {
          knownRemoteVersion: spriteManifestVersionRef.current,
          force: opts?.force,
          priorityPackIds,
          onProgress: (msg) => setSpriteSyncMessage(msg),
          onPartialReady: (partialPacks) => {
            setSpritePacks(partialPacks);
            void ensureSpritePackUrls(partialPacks).then((urls) => setSpriteClipUrls(urls));
          },
        });
        if (result.remoteVersion > 0) {
          spriteManifestVersionRef.current = Math.max(
            spriteManifestVersionRef.current,
            result.remoteVersion,
          );
        }
        if (result.changed) {
          setSpritePacks(result.packs);
          const urls = await ensureSpritePackUrls(result.packs);
          setSpriteClipUrls(urls);
          if (!opts?.silent) {
            pushHudFeed(
              transport.kind === 'live'
                ? `[studio] 已从引擎多端同步本地动作包 (${result.packs.length} 个)`
                : `[studio] 已多端同步本地动作包 (${result.packs.length} 个)`,
              'emerald',
              406,
            );
          }
        }
      } catch {
        // Silently degrade to local IndexedDB cache on transient sync errors
      } finally {
        setSpriteSyncMessage(null);
        spriteSyncInFlightRef.current = false;
      }
    },
    [getActiveSyncTransport, pushHudFeed],
  );

  const syncGlbModelsNow = useCallback(
    async (opts?: { transport?: ExtSyncTransport | null; silent?: boolean; force?: boolean }) => {
      const transport = opts?.transport !== undefined ? opts.transport : getActiveSyncTransport();
      if (!transport) return;
      if (glbSyncInFlightRef.current) return;
      glbSyncInFlightRef.current = true;
      try {
        const localModels = await listGlbModels();
        const result = await pullGlbModelsFromTransport(transport, localModels, {
          knownRemoteVersion: glbManifestVersionRef.current,
          force: opts?.force,
        });
        if (result.remoteVersion > 0) {
          glbManifestVersionRef.current = Math.max(
            glbManifestVersionRef.current,
            result.remoteVersion,
          );
        }
        if (result.changed) {
          setGlbModels(result.models);
          const urls = await ensureAllGlbModelUrls(result.models);
          setGlbModelUrls(urls);
          if (!opts?.silent) {
            pushHudFeed(
              transport.kind === 'live'
                ? `[studio] 已从引擎多端同步外部 3D 模型 (${result.models.length} 个)`
                : `[studio] 已多端同步外部 3D 模型 (${result.models.length} 个)`,
              'emerald',
              406,
            );
          }
        }
      } catch {
        // Silently degrade to local IndexedDB cache on transient sync errors
      } finally {
        glbSyncInFlightRef.current = false;
      }
    },
    [getActiveSyncTransport, pushHudFeed],
  );

  const handleImportGlbFile = useCallback(
    async (file: File): Promise<GlbModelMeta | null> => {
      try {
        const { meta, blob, url } = await importGlbFileToStore(file);
        let finalMeta = meta;
        const transport = getActiveSyncTransport();
        let syncedRemote = false;

        if (transport) {
          try {
            finalMeta = await uploadGlbModelToTransport(transport, meta, blob);
            const nextList = [
              finalMeta,
              ...glbModelsRef.current.filter((m) => m.id !== finalMeta.id),
            ].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
            const pushed = await pushGlbModelsManifest(transport, nextList);
            glbManifestVersionRef.current = Math.max(glbManifestVersionRef.current, pushed.version);
            setGlbModels(nextList);
            syncedRemote = true;
          } catch {
            // Fall back to local IndexedDB model even if remote upload transiently fails
            const nextList = [
              finalMeta,
              ...glbModelsRef.current.filter((m) => m.id !== finalMeta.id),
            ].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
            setGlbModels(nextList);
          }
        } else {
          const nextList = [
            finalMeta,
            ...glbModelsRef.current.filter((m) => m.id !== finalMeta.id),
          ].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
          setGlbModels(nextList);
        }

        setGlbModelUrls((prev) => ({ ...prev, [finalMeta.id]: url }));
        pushHudFeed(
          `[studio] 已导入外部 3D 模型「${finalMeta.name}」${syncedRemote ? '并同步至多端' : '（本地缓存）'}`,
          'emerald',
          406,
        );
        pushToast(
          syncedRemote
            ? `已导入 3D 模型「${finalMeta.name}」并完成多端同步`
            : `已导入 3D 模型「${finalMeta.name}」`,
          'emerald',
        );
        return finalMeta;
      } catch (err) {
        const msg = err instanceof Error ? err.message : '导入 .glb 模型失败';
        pushToast(msg, 'rose');
        throw err;
      }
    },
    [getActiveSyncTransport, pushHudFeed, pushToast],
  );

  const handleRotateGlbYaw = useCallback(
    (modelId: string) => {
      const target = glbModelsRef.current.find((m) => m.id === modelId);
      if (!target) return;
      const nextYaw = (((target.yawOffsetDeg ?? 0) + 90) % 360 + 360) % 360;
      const updated: GlbModelMeta = {
        ...target,
        yawOffsetDeg: nextYaw,
        updatedAt: Date.now(),
      };
      const nextList = glbModelsRef.current.map((m) => (m.id === modelId ? updated : m));
      setGlbModels(nextList);
      void (async () => {
        await saveGlbModelMeta(updated, true);
        const transport = getActiveSyncTransport();
        if (transport) {
          try {
            const pushed = await pushGlbModelsManifest(transport, nextList);
            glbManifestVersionRef.current = Math.max(glbManifestVersionRef.current, pushed.version);
          } catch {
            // ignore transient sync error
          }
        }
      })();
      pushToast(`3D 模型「${target.name}」正方向已旋转至 ${nextYaw}°`, 'cyan');
    },
    [getActiveSyncTransport, pushToast],
  );

  const handleDeleteGlbModel = useCallback(
    (modelId: string) => {
      const target = glbModelsRef.current.find((m) => m.id === modelId);
      if (!target) return;
      const remaining = glbModelsRef.current.filter((m) => m.id !== modelId);
      setGlbModels(remaining);
      setGlbModelUrls((prev) => {
        if (!(modelId in prev)) return prev;
        const next = { ...prev };
        delete next[modelId];
        return next;
      });

      void (async () => {
        await deleteGlbModel(modelId);
        const transport = getActiveSyncTransport();
        if (transport) {
          try {
            await deleteGlbModelFromTransport(transport, modelId, target.chunkCount ?? 1);
            const pushed = await pushGlbModelsManifest(transport, remaining);
            glbManifestVersionRef.current = Math.max(glbManifestVersionRef.current, pushed.version);
          } catch {
            // ignore transient cleanup failure
          }
        }
      })();
      pushHudFeed(`[studio] 已删除外部 3D 模型「${target.name}」`, 'amber', 406);
      pushToast(`已删除 3D 模型「${target.name}」`, 'amber');
    },
    [getActiveSyncTransport, pushHudFeed, pushToast],
  );

  const handleOpenSpritePackManager = useCallback(
    (onSelectPack?: (packId: string) => void, targetLabel?: string) => {
      setSpritePackModal({
        open: true,
        bindTargetLabel: targetLabel ?? null,
        onBindPack: onSelectPack ?? null,
      });
    },
    [],
  );

  const handleSpritePacksMutated = useCallback(
    (nextPacks: SpriteActionPack[], nextUrls?: Record<string, string>) => {
      setSpritePacks(nextPacks);
      if (nextUrls) {
        setSpriteClipUrls(nextUrls);
      } else {
        void ensureSpritePackUrls(nextPacks).then((hydrated) => {
          setSpriteClipUrls(hydrated);
        });
      }
    },
    [],
  );

  // Persist floorplan to localStorage + live `/v1/ext/ui.floorplan/default` or dev sync (debounced)
  const persistFloorplanDoc = useCallback(
    async (doc: FloorplanDocument, immediate = false) => {
      saveLocalFloorplan(doc);

      const execPersist = async () => {
        if (modeRef.current === 'live') {
          setExtSyncStatus('saving');
          try {
            const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
            const saved = await client.putExtDoc<FloorplanDocument>(
              FLOORPLAN_EXT_NAMESPACE,
              FLOORPLAN_EXT_KEY,
              doc,
            );
            remoteFloorplanVersionRef.current = saved.version;
            setExtDocVersion(saved.version);
            setExtSyncStatus('synced');
            setExtLastSavedAt(Date.now());
            pushHudFeed(
              `[floorplan] 平面图布局已同步至引擎 v${saved.version}`,
              'emerald',
              406,
            );
          } catch {
            setExtSyncStatus('error');
            pushToast('平面图同步 /v1/ext 失败，已保留本地副本', 'amber');
          }
          return;
        }

        if (devSyncAvailableRef.current) {
          setExtSyncStatus('saving');
          try {
            const devTransport = createDevExtTransport();
            const saved = await devTransport.put(FLOORPLAN_EXT_NAMESPACE, FLOORPLAN_EXT_KEY, doc);
            remoteFloorplanVersionRef.current = saved.version;
            setExtDocVersion(saved.version);
            setExtSyncStatus('synced');
            setExtLastSavedAt(Date.now());
            pushHudFeed(`[floorplan] 平面图布局已多端同步 v${saved.version}`, 'emerald', 406);
            return;
          } catch {
            // Silently fall back to pure local cache
          }
        }

        // Demo mode without dev sync: simulate version bump + op=406 ExtDocBroadcast
        const nextVer = extDocVersionRef.current + 1;
        setExtDocVersion(nextVer);
        setExtSyncStatus('local');
        setExtLastSavedAt(Date.now());
        pushHudFeed(`[floorplan] 平面图布局已保存至本地 v${nextVer}`, 'cyan', 406);
      };

      if (extSaveTimerRef.current !== null) {
        window.clearTimeout(extSaveTimerRef.current);
        extSaveTimerRef.current = null;
      }
      if (immediate) {
        await execPersist();
      } else {
        extSaveTimerRef.current = window.setTimeout(() => {
          extSaveTimerRef.current = null;
          void execPersist();
        }, 420);
      }
    },
    [pushHudFeed, pushToast],
  );

  const reloadFloorplanFromEngine = useCallback(
    async (targetUrl?: string, targetToken?: string, silent = false) => {
      const client = new KhoraRestClient(
        targetUrl ?? hubUrlRef.current,
        targetToken ?? tokenRef.current,
      );
      try {
        const extDoc = await client.getExtDoc<FloorplanDocument>(
          FLOORPLAN_EXT_NAMESPACE,
          FLOORPLAN_EXT_KEY,
        );
        const normalizedDoc = normalizeFloorplanDocument(extDoc.data);
        if (normalizedDoc) {
          setFloorplan(normalizedDoc);
          saveLocalFloorplan(normalizedDoc);
          remoteFloorplanVersionRef.current = extDoc.version;
          setExtDocVersion(extDoc.version);
          setExtSyncStatus('synced');
          setExtLastSavedAt(extDoc.updated_at * 1000);
          if (!silent) {
            pushHudFeed(
              `[floorplan] 已从引擎拉取空间平面图 v${extDoc.version}`,
              'emerald',
              406,
            );
          }
        }
      } catch (err) {
        // 4003 / 404 means not yet created on hub — keep current & allow PUT
        if (err instanceof KhoraApiError && (err.status === 404 || err.errCode === 4003)) {
          setExtSyncStatus('local');
          return;
        }
        if (!silent) {
          pushToast('拉取 /v1/ext/ui.floorplan/default 失败', 'amber');
        }
      }
    },
    [pushHudFeed, pushToast],
  );

  // Sync buffered raw protocol events whenever a drawer opens so Event Log is always up to date
  useEffect(() => {
    if (openDrawer !== null && eventsRingRef.current.length > 0) {
      setEvents([...eventsRingRef.current]);
    }
  }, [openDrawer]);

  // Publish this frontend's worldview manifest (`world.manifest/default`) & logical placement
  // (`world.placement/default`) to the headless engine so agents observe & trigger actions
  const reloadWorldObjectsAndSkills = useCallback(
    async (
      clientOverride?: KhoraRestClient,
      onlyNamespace?: 'world.objects' | 'world.skills' | 'world.artifacts' | 'world.subtask_progress',
      skipArtifacts = false,
    ) => {
      try {
        const client = clientOverride ?? new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const wantObjects = !onlyNamespace || onlyNamespace === 'world.objects';
        const wantSkills = !onlyNamespace || onlyNamespace === 'world.skills';
        const wantArtifacts =
          onlyNamespace === 'world.artifacts' || (!onlyNamespace && !skipArtifacts);
        const wantProgress = !onlyNamespace || onlyNamespace === 'world.subtask_progress';

        const [objsRes, skillsRes, artifactsRes, progressRes] = await Promise.allSettled([
          wantObjects
            ? client.getExtDoc<{ objects?: WorldObjectLiveItem[] }>('world.objects', 'default')
            : Promise.resolve(null),
          wantSkills ? client.listExtDocs<WorldSkillPlaybook>('world.skills') : Promise.resolve(null),
          wantArtifacts
            ? client.listExtDocs<WorldArtifactItem>('world.artifacts')
            : Promise.resolve(null),
          wantProgress
            ? client.listExtDocs<SubtaskProgressCheckpoint>('world.subtask_progress')
            : Promise.resolve(null),
        ]);
        if (wantObjects && objsRes.status === 'fulfilled' && Array.isArray(objsRes.value?.data?.objects)) {
          setWorldObjects(objsRes.value.data.objects);
        }
        if (wantSkills && skillsRes.status === 'fulfilled' && Array.isArray(skillsRes.value)) {
          setWorldSkills(
            skillsRes.value
              .map((doc) => doc.data)
              .filter((d): d is WorldSkillPlaybook => Boolean(d && d.skill_id && d.title))
              .sort((a, b) => (b.updated_at ?? 0) - (a.updated_at ?? 0)),
          );
        }
        if (wantArtifacts && artifactsRes.status === 'fulfilled' && Array.isArray(artifactsRes.value)) {
          setWorldArtifacts(
            artifactsRes.value
              .map((doc) => doc.data)
              .filter((d): d is WorldArtifactItem => Boolean(d && d.artifact_id && d.title))
              .sort((a, b) => (b.updated_at ?? 0) - (a.updated_at ?? 0)),
          );
        }
        if (wantProgress && progressRes.status === 'fulfilled' && Array.isArray(progressRes.value)) {
          const nextMap: Record<string, SubtaskProgressCheckpoint> = {};
          for (const doc of progressRes.value) {
            if (doc.data && doc.data.subtask_id) {
              nextMap[doc.data.subtask_id] = doc.data;
            }
          }
          setSubtaskProgressMap(nextMap);
        }
      } catch {
        // non-fatal world objects/skills/artifacts sync
      }
    },
    [],
  );

  const scheduleExtNamespaceReload = useCallback(
    (ns: 'world.objects' | 'world.skills' | 'world.artifacts' | 'world.subtask_progress') => {
      const existing = extReloadTimersRef.current[ns];
      if (existing) window.clearTimeout(existing);
      extReloadTimersRef.current[ns] = window.setTimeout(() => {
        delete extReloadTimersRef.current[ns];
        if (modeRef.current === 'live') {
          void reloadWorldObjectsAndSkills(undefined, ns);
        }
      }, 650);
    },
    [reloadWorldObjectsAndSkills],
  );

  const handleDeleteArtifact = useCallback(
    async (artifactId: string) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        await client.deleteExtDoc('world.artifacts', artifactId);
        setWorldArtifacts((prev) => prev.filter((a) => a.artifact_id !== artifactId));
        pushToast('🗑️ 已删除共享产物', 'amber');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '删除产物失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleTickWorldLaws = useCallback(async () => {
    if (modeRef.current !== 'live') {
      pushToast('请先连接云端引擎后推演世界法则', 'amber');
      return;
    }
    try {
      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
      const res = await client.tickWorldLaws(true);
      await reloadWorldObjectsAndSkills(client);
      pushToast(
        `⚙️ 世界法则 Tick 完成：生效 ${res.applied_laws?.length ?? 0} 条 · 触发预警 ${res.alerts_dispatched ?? 0} 次`,
        'cyan',
      );
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '推演世界法则失败', 'rose');
    }
  }, [pushToast, reloadWorldObjectsAndSkills]);

  const handleInteractWorldObject = useCallback(
    async (objectId: string, interaction: string) => {
      if (modeRef.current !== 'live') {
        pushToast('请先连接云端引擎后再与世界物体互动', 'amber');
        return;
      }
      setWorldObjBusy(true);
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const statePatch: Record<string, unknown> = {};
        if (worldObjTopicDraft.trim()) {
          statePatch.topic = worldObjTopicDraft.trim();
        }
        const actorName =
          perspectiveMode === 'participant' && participantName.trim()
            ? participantName.trim()
            : undefined;
        await client.interactWorldObject(objectId, {
          interaction,
          state_patch: Object.keys(statePatch).length > 0 ? statePatch : undefined,
          note: worldObjNoteDraft.trim() || undefined,
          actor_name: actorName,
        });
        setWorldObjNoteDraft('');
        setWorldObjTopicDraft('');
        await reloadWorldObjectsAndSkills(client);
        pushToast(`🧩 已更新世界物体「${objectId}」（同区空闲同事将实时感知）`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '操作世界物体失败', 'rose');
      } finally {
        setWorldObjBusy(false);
      }
    },
    [participantName, perspectiveMode, pushToast, reloadWorldObjectsAndSkills, worldObjNoteDraft, worldObjTopicDraft],
  );

  const handleDeleteSkill = useCallback(
    async (skillId: string) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        await client.deleteExtDoc('world.skills', skillId);
        setWorldSkills((prev) => prev.filter((s) => s.skill_id !== skillId));
        pushToast('🗑️ 已删除技能 Playbook', 'amber');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '删除技能失败', 'rose');
      }
    },
    [pushToast],
  );

  // strictly through the neutral engine contract with zero UI hardcoding in Rust.
  const publishStudioWorldManifest = useCallback(
    async (
      client: KhoraRestClient,
      doc: ShelterDocument,
      syncPlacement = true,
      skinIdOverride?: WorldSkinId,
      forceResetObjects = false,
    ) => {
      const skin = getWorldSkin(skinIdOverride ?? activeWorldSkinIdRef.current);
      const manifest = buildWorldManifestPayload(skin, doc);
      try {
        await client.putExtDoc('world.manifest', 'default', manifest);
        if (syncPlacement && doc.homeRoomByNode) {
          await client.putExtDoc('world.placement', 'default', {
            zone_by_node: doc.homeRoomByNode,
          });
        }
        let shouldSeedObjects = forceResetObjects;
        if (!shouldSeedObjects) {
          try {
            const existing = await client.getExtDoc<{ objects?: WorldObjectLiveItem[] }>(
              'world.objects',
              'default',
            );
            if (Array.isArray(existing.data?.objects) && existing.data.objects.length > 0) {
              setWorldObjects(existing.data.objects);
            } else {
              shouldSeedObjects = true;
            }
          } catch {
            shouldSeedObjects = true;
          }
        }
        if (shouldSeedObjects) {
          const objsPayload = buildWorldObjectsPayload(skin, doc);
          await client.putExtDoc('world.objects', 'default', objsPayload);
          setWorldObjects(objsPayload.objects as WorldObjectLiveItem[]);
        }
      } catch {
        // non-fatal best-effort worldview registration
      }
    },
    [],
  );

  const handleRefreshGuardrails = useCallback(async () => {
    if (modeRef.current !== 'live') return;
    try {
      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
      const [snap, whRes] = await Promise.all([
        client.getWorldGuardrails(),
        client.getWorldWebhooks().catch(() => ({ webhooks: [] })),
      ]);
      setWorldGuardrails(snap);
      setWorldWebhooks(whRes.webhooks ?? []);
    } catch {
      // ignore transient error
    }
  }, []);

  const handleRefreshWorldDigest = useCallback(async (hours = 24) => {
    if (modeRef.current !== 'live') return;
    try {
      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
      const snap = await client.getWorldDigest(hours);
      setWorldDigest(snap);
    } catch {
      // ignore transient digest error
    }
  }, []);

  const handleToggleAutonomyPaused = useCallback(
    async (paused: boolean) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const snap = await client.setAutonomyPaused(paused);
        setWorldGuardrails(snap);
        pushHudFeed(
          paused
            ? '[guardrails] 已暂停全员后台自主感知与自动反思（0 Token 保护）'
            : '[guardrails] 已恢复全员自主感知与反思运行',
          paused ? 'amber' : 'emerald',
          406,
        );
        pushToast(paused ? '⏸️ 已暂停全员自主感知（0 后台消耗）' : '▶️ 已恢复自主运行', paused ? 'amber' : 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '切换护栏开关失败', 'rose');
      }
    },
    [pushHudFeed, pushToast],
  );

  const handleToggleRequireIndependentVerify = useCallback(
    async (required: boolean) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const snap = await client.setWorldGuardrails({ require_independent_verify: required });
        setWorldGuardrails(snap);
        pushToast(
          required
            ? '🛡️ 已开启独立验收守卫（未指定验收者将自动晚绑定同行，杜绝自审）'
            : '已关闭强制独立验收守卫',
          required ? 'emerald' : 'amber',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '切换独立验收守卫失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleSaveDailyCostLimits = useCallback(
    async (softUsd: number, hardUsd: number) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const snap = await client.setWorldGuardrails({
          daily_cost_soft_usd: softUsd,
          daily_cost_hard_usd: hardUsd,
        });
        setWorldGuardrails(snap);
        pushToast(
          `💰 已保存每日花费护栏（软提醒 $${softUsd.toFixed(2)} / 硬暂停 $${hardUsd.toFixed(2)}）`,
          'emerald',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '保存花费护栏失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleToggleSensoryLlmDispatch = useCallback(
    async (enabled: boolean) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const snap = await client.setWorldGuardrails({ sensory_llm_dispatch: enabled });
        setWorldGuardrails(snap);
        pushToast(
          enabled
            ? '🔔 已开启环境感知自动唤醒（上线/靠近会自动唤醒大模型）'
            : '🔕 已关闭环境感知自动唤醒（仅响应你的指令、定时任务与真实协作交接）',
          enabled ? 'amber' : 'emerald',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '切换环境感知唤醒开关失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleFetchWorldUsage = useCallback(
    async (params: { granularity: 'hour' | 'day'; count: number }) => {
      if (modeRef.current !== 'live') return null;
      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
      return client.getWorldUsage(params);
    },
    [],
  );

  const handleSetNodeBudgetOverride = useCallback(
    async (nodeId: string, bypassed: boolean) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const res = await client.setNodeBudgetOverride(nodeId, bypassed);
        if (res.guardrails) {
          setWorldGuardrails(res.guardrails);
        }
        try {
          const digest = await client.getWorldDigest(24);
          setWorldDigest(digest);
        } catch {
          // non-fatal
        }
        setUsageRefreshSeq((s) => s + 1);
        pushToast(
          bypassed
            ? `🔓 已解除 ${nodeId} 今日预算熔断（已消耗计数完整保留）`
            : `🔒 已恢复 ${nodeId} 今日预算熔断限制（计数不变）`,
          bypassed ? 'emerald' : 'amber',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '切换节点预算熔断状态失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleUpdateNodeDailyBudget = useCallback(
    async (nodeId: string, tokenBudgetDaily: number) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        await client.patchNodeMeta(nodeId, { token_budget_daily: tokenBudgetDaily });
        const [freshNodes, freshGr] = await Promise.all([
          client.listNodes(),
          client.getWorldGuardrails(),
        ]);
        setNodes(freshNodes);
        setWorldGuardrails(freshGr);
        try {
          const digest = await client.getWorldDigest(24);
          setWorldDigest(digest);
        } catch {
          // non-fatal
        }
        setUsageRefreshSeq((s) => s + 1);
        pushToast(
          tokenBudgetDaily > 0
            ? `⚙️ 已更新 ${nodeId} 每日预算上限为 ${tokenBudgetDaily.toLocaleString()} tok`
            : `⚙️ 已将 ${nodeId} 每日预算设为不限 (∞)`,
          'emerald',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '更新每日预算上限失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleRecoverNode = useCallback(
    async (nodeId: string) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const recovered = await client.recoverNode(nodeId);
        setNodes((prev) => prev.map((n) => (n.node_id === nodeId ? recovered : n)));
        setUsageRefreshSeq((s) => s + 1);
        pushToast(`🔄 已强制恢复 ${nodeId} 入池（就绪态，无需重启脚本）`, 'emerald');
        pushHudFeed(`[${nodeId}] 🔄 已由管理员强制解除受阻/欠费停损并恢复入池`, 'emerald', 401);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `恢复 ${nodeId} 失败`, 'rose');
      }
    },
    [pushToast, pushHudFeed],
  );

  const [drainingNodeIds, setDrainingNodeIds] = useState<Record<string, boolean>>({});

  const refreshDrainingNodes = useCallback(async () => {
    if (modeRef.current !== 'live' || !tokenRef.current.trim()) return;
    try {
      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
      const docs = await client.listExtDocs('world.node_drain');
      const next: Record<string, boolean> = {};
      for (const doc of docs) {
        if (doc.data && (doc.data as Record<string, unknown>).draining === true) {
          next[doc.key] = true;
        }
      }
      setDrainingNodeIds(next);
    } catch {
      // Ignore if endpoint is not yet hydrated
    }
  }, []);

  useEffect(() => {
    if (mode === 'live' && liveAuthed) {
      void refreshDrainingNodes();
    }
  }, [mode, liveAuthed, refreshDrainingNodes, usageRefreshSeq]);

  const handleDrainNode = useCallback(
    async (nodeId: string) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const res = await client.drainNode(nodeId, { reason: 'leaving_office' });
        setDrainingNodeIds((prev) => ({ ...prev, [nodeId]: true }));
        setUsageRefreshSeq((s) => s + 1);
        const msg = res.immediately_drained
          ? `📦 ${nodeId} 已进入交接排空态（转出 ${res.reassigned_subtask_ids.length} 个排队任务、${res.reassigned_verification_ids.length} 个验收），当前无在跑任务，可安心合盖离线`
          : `📦 已向 ${nodeId} 发送提前交接信号（已转出 ${res.reassigned_subtask_ids.length} 个排队任务，正在催促交接 ${res.active_subtask_ids.length} 个在跑任务）`;
        pushToast(msg, 'amber');
        pushHudFeed(`[${nodeId}] ${msg}`, 'amber', 401);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `触发 ${nodeId} 提前交接失败`, 'rose');
      }
    },
    [pushToast, pushHudFeed],
  );

  const handleUndrainNode = useCallback(
    async (nodeId: string) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const res = await client.undrainNode(nodeId);
        setDrainingNodeIds((prev) => {
          const next = { ...prev };
          delete next[nodeId];
          return next;
        });
        setUsageRefreshSeq((s) => s + 1);
        pushToast(`▶️ ${nodeId} 已取消交接排空，恢复正常接单（派发 ${res.dispatched_count} 个就绪任务）`, 'emerald');
        pushHudFeed(`[${nodeId}] ▶️ 已恢复正常接单`, 'emerald', 401);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `恢复 ${nodeId} 接单失败`, 'rose');
      }
    },
    [pushToast, pushHudFeed],
  );

  const handleCancelNodeTurn = useCallback(
    async (nodeId: string) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const res = await client.cancelNodeTurn(nodeId, {
          reason: 'console_admin_abort',
          reset_subtask: true,
        });
        setNodes((prev) =>
          prev.map((n) => (n.node_id === nodeId ? { ...n, lifecycle_state: 2 } : n)),
        );
        setUsageRefreshSeq((s) => s + 1);
        pushToast(
          `⚡ 已中止 ${nodeId} 的 ${res.cancelled_turn_ids.length} 个忙碌回合，已恢复空闲并释放绑定任务`,
          'amber',
        );
        pushHudFeed(
          `[${nodeId}] ⚡ 管理员中止了卡住的回合 (${res.cancelled_turn_ids.join(', ') || 'none'})`,
          'amber',
          401,
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `中止 ${nodeId} 回合失败`, 'rose');
      }
    },
    [pushToast, pushHudFeed],
  );

  const handleUpdateNodePricing = useCallback(
    async (
      nodeId: string,
      pricing: {
        base_in_micros_per_1m: number;
        base_cached_in_micros_per_1m: number;
        base_out_micros_per_1m: number;
      },
    ) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        await client.putNodePricing(nodeId, { ...pricing, windows: [] });
        const freshGr = await client.getWorldGuardrails();
        setWorldGuardrails(freshGr);
        try {
          const digest = await client.getWorldDigest(24);
          setWorldDigest(digest);
        } catch {
          // non-fatal
        }
        setUsageRefreshSeq((s) => s + 1);
        pushToast(`💲 已更新 ${nodeId} 的 Token 计费单价`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `更新 ${nodeId} 单价失败`, 'rose');
      }
    },
    [pushToast],
  );

  const handleUpdateNodeDispatchWeight = useCallback(
    async (nodeId: string, weight: number) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const res = await client.setNodeDispatchWeight(nodeId, weight);
        setWorldGuardrails(res.guardrails);
        setUsageRefreshSeq((s) => s + 1);
        const tierLabel =
          res.dispatch_weight === 0
            ? '仅人工 (0)'
            : res.dispatch_weight <= 50
              ? `轻载 (${res.dispatch_weight})`
              : res.dispatch_weight >= 130
                ? `主力 (${res.dispatch_weight})`
                : `常规 (${res.dispatch_weight})`;
        pushToast(`⚖️ 已将 ${nodeId} 派单权重调整为 ${tierLabel}`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `调整 ${nodeId} 派单权重失败`, 'rose');
      }
    },
    [pushToast],
  );

  const handleUpdateNodeRuntimeControl = useCallback(
    async (
      nodeId: string,
      rcPatch: {
        reasoning_effort: number;
        model_override: string | null;
        service_tier?: string | null;
      },
    ) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const existing = nodes.find((x) => x.node_id === nodeId)?.runtime_control;
        const nextTier =
          rcPatch.service_tier !== undefined
            ? rcPatch.service_tier
            : (existing?.service_tier ?? null);
        const nextRc = {
          reasoning_effort: Math.max(0, Math.min(5, Math.round(rcPatch.reasoning_effort))) as
            | 0
            | 1
            | 2
            | 3
            | 4
            | 5,
          thinking_budget_tokens: existing?.thinking_budget_tokens ?? 0,
          model_override: rcPatch.model_override,
          active_model: rcPatch.model_override ?? existing?.active_model ?? null,
          service_tier: nextTier,
          cli_extra_args: existing?.cli_extra_args ?? [],
        };
        const updated = await client.patchNodeMeta(nodeId, { runtime_control: nextRc });
        setNodes((prev) => prev.map((x) => (x.node_id === nodeId ? updated : x)));
        setUsageRefreshSeq((s) => s + 1);
        const effLabel = lookupEntry(REASONING_EFFORT_DICT, rcPatch.reasoning_effort).shortLabel;
        pushToast(
          `🧠 已热推 ${nodeId}：思考强度 ${effLabel}${rcPatch.model_override ? ` · 模型 ${rcPatch.model_override}` : ''}${nextTier ? ` · 档位 ${nextTier}` : ''}`,
          'emerald',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `更新 ${nodeId} 模型与思考强度失败`, 'rose');
      }
    },
    [nodes, pushToast],
  );

  const handleSaveWebhooks = useCallback(
    async (next: WorldWebhookEndpoint[]) => {
      if (modeRef.current !== 'live') return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const baseConsoleUrl = hubUrlRef.current.replace(/\/+$/, '');
        const authedConsoleUrl = tokenRef.current
          ? `${baseConsoleUrl}/#token=${encodeURIComponent(tokenRef.current)}`
          : baseConsoleUrl;
        const saved = await client.putWorldWebhooks(
          next,
          buildDefaultWebhookRenderConfig(authedConsoleUrl),
        );
        setWorldWebhooks(saved.webhooks ?? next);
        pushToast(`🔔 已保存 ${next.length} 个外部通知 Webhook 端点（已启用中文卡片模板）`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '保存 Webhook 失败', 'rose');
      }
    },
    [pushToast],
  );

  const handleTestWebhooks = useCallback(async () => {
    if (modeRef.current !== 'live') return null;
    try {
      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
      const res = await client.testWorldWebhooks();
      const firstErr = res.results.find((r) => !r.ok)?.error;
      pushToast(
        res.ok
          ? `✅ 已向 ${res.count} 个 Webhook 发送测试通知`
          : `⚠️ Webhook 推送失败${firstErr ? `：${firstErr}` : '，请检查地址、加签密钥与网络'}`,
        res.ok ? 'emerald' : 'rose',
      );
      return res;
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '测试 Webhook 失败', 'rose');
      return null;
    }
  }, [pushToast]);

  const handleChangeWorldSkin = useCallback(
    async (nextSkinId: WorldSkinId) => {
      const skin = getWorldSkin(nextSkinId);
      setActiveWorldSkinId(nextSkinId);
      activeWorldSkinIdRef.current = nextSkinId;
      localStorage.setItem('khora_world_skin_v1', nextSkinId);
      const nextDoc: ShelterDocument = {
        ...shelterRef.current,
        title: skin.rooftopTitle,
        rooms: shelterRef.current.rooms.map((r) => ({
          ...r,
          label: skin.roomLabelsByKind[r.kind] ?? r.label,
        })),
      };
      setShelter(nextDoc);
      saveLocalShelter(nextDoc);
      if (modeRef.current === 'live') {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        await publishStudioWorldManifest(client, nextDoc, false, nextSkinId, true);
      } else {
        setWorldObjects(buildWorldObjectsPayload(skin, nextDoc).objects as WorldObjectLiveItem[]);
      }
      pushHudFeed(`[worldview] 已切换世界观为「${skin.name}」并热注册清单到引擎`, 'cyan', 406);
      pushToast(`🌍 已切换世界观：${skin.name}（在线 Agent 立即可感知新动作与区域）`, 'cyan');
    },
    [publishStudioWorldManifest, pushHudFeed, pushToast],
  );

  const handleChangePerspective = useCallback(
    (nextMode: HumanPerspectiveMode, nextName: string) => {
      setPerspectiveMode(nextMode);
      setParticipantName(nextName);
      localStorage.setItem('khora_perspective_mode_v1', nextMode);
      localStorage.setItem('khora_participant_name_v1', nextName);
    },
    [],
  );

  // Persist 2D Shelter document to localStorage + live `/v1/ext/ui.shelter/default` or Dev Sync
  const persistShelterDoc = useCallback(
    async (doc: ShelterDocument, immediate = false) => {
      saveLocalShelter(doc);

      const execPersist = async () => {
        if (modeRef.current === 'live') {
          setExtSyncStatus('saving');
          try {
            const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
            const saved = await client.putExtDoc<ShelterDocument>(
              SHELTER_EXT_NAMESPACE,
              SHELTER_EXT_KEY,
              doc,
            );
            void publishStudioWorldManifest(client, doc, true);
            remoteShelterVersionRef.current = saved.version;
            setExtDocVersion(saved.version);
            setExtSyncStatus('synced');
            setExtLastSavedAt(Date.now());
            pushHudFeed(`[shelter] 工作楼多层布局已同步至引擎 v${saved.version}`, 'emerald', 406);
          } catch {
            setExtSyncStatus('error');
            pushToast('工作楼布局同步失败，已保留本地副本', 'amber');
          }
          return;
        }

        if (devSyncAvailableRef.current) {
          setExtSyncStatus('saving');
          try {
            const devTransport = createDevExtTransport();
            const saved = await devTransport.put(SHELTER_EXT_NAMESPACE, SHELTER_EXT_KEY, doc);
            remoteShelterVersionRef.current = saved.version;
            setExtDocVersion(saved.version);
            setExtSyncStatus('synced');
            setExtLastSavedAt(Date.now());
            return;
          } catch {
            // Silently fall back to localStorage cache
          }
        }
      };

      if (shelterSaveTimerRef.current !== null) {
        window.clearTimeout(shelterSaveTimerRef.current);
        shelterSaveTimerRef.current = null;
      }
      if (immediate) {
        await execPersist();
      } else {
        shelterSaveTimerRef.current = window.setTimeout(() => {
          shelterSaveTimerRef.current = null;
          void execPersist();
        }, 420);
      }
    },
    [publishStudioWorldManifest, pushHudFeed, pushToast],
  );

  const reloadShelterFromEngine = useCallback(
    async (targetUrl?: string, targetToken?: string, silent = false) => {
      const client = new KhoraRestClient(
        targetUrl ?? hubUrlRef.current,
        targetToken ?? tokenRef.current,
      );
      try {
        const extDoc = await client.getExtDoc<ShelterDocument>(
          SHELTER_EXT_NAMESPACE,
          SHELTER_EXT_KEY,
        );
        const normalizedDoc = normalizeShelterDocument(extDoc.data);
        if (normalizedDoc) {
          let mergedDoc = normalizedDoc;
          let hadRemotePlacement = false;
          try {
            const placementDoc = await client.getExtDoc<{ zone_by_node?: Record<string, string> }>(
              'world.placement',
              'default',
            );
            const zmap = placementDoc.data?.zone_by_node;
            if (zmap && typeof zmap === 'object' && Object.keys(zmap).length > 0) {
              hadRemotePlacement = true;
              mergedDoc = {
                ...normalizedDoc,
                homeRoomByNode: { ...normalizedDoc.homeRoomByNode, ...zmap },
              };
            }
          } catch {
            // placement not yet initialized; we'll seed it below
          }
          setShelter(mergedDoc);
          saveLocalShelter(mergedDoc);
          remoteShelterVersionRef.current = extDoc.version;
          setExtDocVersion(extDoc.version);
          setExtSyncStatus('synced');
          setExtLastSavedAt(extDoc.updated_at * 1000);
          void publishStudioWorldManifest(client, mergedDoc, !hadRemotePlacement);
          if (!silent) {
            pushHudFeed(`[shelter] 已从引擎拉取多层工作楼布局 v${extDoc.version}`, 'emerald', 406);
          }
        }
      } catch (err) {
        if (err instanceof KhoraApiError && (err.status === 404 || err.errCode === 4003)) {
          return;
        }
      }
    },
    [publishStudioWorldManifest, pushHudFeed],
  );

  const handleCommitShelterChange = useCallback(
    (nextDoc: ShelterDocument, logText?: string) => {
      setShelter(nextDoc);
      void persistShelterDoc(nextDoc, false);
      if (logText) {
        pushHudFeed(logText, 'emerald', 406);
        pushToast(logText.replace(/^\[[^\]]+\]\s*/, ''), 'emerald');
      }
    },
    [persistShelterDoc, pushHudFeed, pushToast],
  );

  const handleResetShelter = useCallback(() => {
    const fresh = createDefaultShelter();
    setShelter(fresh);
    void persistShelterDoc(fresh, true);
    setShelterViewport(computeFitShelterViewport(fresh));
    pushHudFeed('[shelter] 已恢复默认 2D 多层工作楼布局', 'cyan', 406);
    pushToast('已恢复默认多层工作楼布局', 'cyan');
  }, [persistShelterDoc, pushHudFeed, pushToast]);

  // Auto-detect Read-Only Observer mode (`kho_*`) via `/v1/auth/me` whenever live credentials change
  useEffect(() => {
    if (mode !== 'live' || !hubUrl || !token) {
      setIsReadOnlyObserver(false);
      return;
    }
    let cancelled = false;
    const client = new KhoraRestClient(hubUrl, token);
    void client
      .getAuthMe()
      .then((me) => {
        if (!cancelled) {
          setIsReadOnlyObserver(Boolean(me.read_only_observer));
        }
      })
      .catch(() => {
        if (!cancelled) {
          setIsReadOnlyObserver(token.trim().startsWith('kho_'));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [mode, hubUrl, token]);

  // Persist optional frontend avatar bindings to localStorage + Live `/v1/ext/ui.avatars/default`
  // and mirror display_name into engine-authoritative `/v1/ext/world.identities/default`
  const persistAvatarBindings = useCallback(
    async (nextBindings: AvatarBindingsMap) => {
      saveLocalAvatarBindings(nextBindings);
      if (modeRef.current === 'live') {
        try {
          const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
          const saved = await client.putExtDoc<AvatarBindingsMap>(
            AVATAR_BINDINGS_EXT_NAMESPACE,
            AVATAR_BINDINGS_EXT_KEY,
            nextBindings,
          );
          avatarExtVersionRef.current = saved.version;
          remoteAvatarVersionRef.current = saved.version;
          // Mirror user-edited display_name into engine-owned world.identities/default
          try {
            let existing: Record<string, { display_name?: string; updated_at?: number }> = {};
            try {
              const idDoc = await client.getExtDoc<
                Record<string, { display_name?: string; updated_at?: number }>
              >('world.identities', 'default');
              if (idDoc.data && typeof idDoc.data === 'object') {
                existing = { ...idDoc.data };
              }
            } catch {
              // Not created yet
            }
            const nowSec = Math.floor(Date.now() / 1000);
            for (const [nid, binding] of Object.entries(nextBindings)) {
              const dn = binding?.display_name?.trim();
              if (dn) {
                existing[nid] = { ...(existing[nid] ?? {}), display_name: dn, updated_at: nowSec };
              }
            }
            await client.putExtDoc('world.identities', 'default', existing);
          } catch {
            // Best-effort sync
          }
        } catch {
          pushToast('形象绑定同步 /v1/ext/ui.avatars/default 失败，已保存在本地', 'amber');
        }
        return;
      }
      if (devSyncAvailableRef.current) {
        try {
          const devTransport = createDevExtTransport();
          const saved = await devTransport.put(
            AVATAR_BINDINGS_EXT_NAMESPACE,
            AVATAR_BINDINGS_EXT_KEY,
            nextBindings,
          );
          avatarExtVersionRef.current = saved.version;
          remoteAvatarVersionRef.current = saved.version;
        } catch {
          // Silently degrade to localStorage
        }
      }
    },
    [pushToast],
  );

  const reloadAvatarBindingsFromEngine = useCallback(
    async (targetUrl?: string, targetToken?: string, silent = true) => {
      const client = new KhoraRestClient(
        targetUrl ?? hubUrlRef.current,
        targetToken ?? tokenRef.current,
      );
      let merged: AvatarBindingsMap = { ...avatarBindingsRef.current };
      let loadedAny = false;
      try {
        const extDoc = await client.getExtDoc<AvatarBindingsMap>(
          AVATAR_BINDINGS_EXT_NAMESPACE,
          AVATAR_BINDINGS_EXT_KEY,
        );
        const normalized = normalizeAvatarBindings(extDoc.data);
        if (normalized) {
          merged = { ...normalized };
          avatarExtVersionRef.current = extDoc.version;
          remoteAvatarVersionRef.current = extDoc.version;
          loadedAny = true;
          if (!silent) {
            pushHudFeed(`[avatars] 已同步人物形象绑定 v${extDoc.version}`, 'cyan', 406);
          }
        }
      } catch (err) {
        if (!(err instanceof KhoraApiError && (err.status === 404 || err.errCode === 4003))) {
          // ignore transient fetch errors
        }
      }
      // Overlay engine-authoritative node display names from `world.identities/default`
      // (updated directly by Agents via `khora_evolve_self` or by operators).
      try {
        const idDoc = await client.getExtDoc<Record<string, unknown>>(
          'world.identities',
          'default',
        );
        if (idDoc.data && typeof idDoc.data === 'object') {
          for (const [nid, rawVal] of Object.entries(idDoc.data)) {
            const dn =
              typeof rawVal === 'string'
                ? rawVal.trim()
                : rawVal &&
                    typeof rawVal === 'object' &&
                    typeof (rawVal as { display_name?: unknown }).display_name === 'string'
                  ? (rawVal as { display_name: string }).display_name.trim()
                  : '';
            if (dn) {
              merged[nid] = { ...(merged[nid] ?? {}), display_name: dn };
              loadedAny = true;
            }
          }
        }
      } catch {
        // Optional ext doc not yet created
      }
      if (loadedAny) {
        setAvatarBindings(merged);
        saveLocalAvatarBindings(merged);
      }
    },
    [pushHudFeed],
  );

  // Persist Agent Connection Profiles to localStorage + Live `/v1/ext/ui.agent_profiles/default` or Dev Sync
  const persistAgentProfiles = useCallback(
    async (nextProfiles: AgentProfilesMap) => {
      saveLocalAgentProfiles(nextProfiles);
      if (modeRef.current === 'live') {
        try {
          const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
          const saved = await client.putExtDoc<AgentProfilesMap>(
            AGENT_PROFILES_EXT_NAMESPACE,
            AGENT_PROFILES_EXT_KEY,
            nextProfiles,
          );
          remoteAgentProfilesVersionRef.current = saved.version;
        } catch {
          pushToast('接入档案同步 /v1/ext/ui.agent_profiles/default 失败，已保存在本地', 'amber');
        }
        return;
      }
      if (devSyncAvailableRef.current) {
        try {
          const devTransport = createDevExtTransport();
          const saved = await devTransport.put(
            AGENT_PROFILES_EXT_NAMESPACE,
            AGENT_PROFILES_EXT_KEY,
            nextProfiles,
          );
          remoteAgentProfilesVersionRef.current = saved.version;
        } catch {
          // Silently degrade to localStorage
        }
      }
    },
    [pushToast],
  );

  const reloadAgentProfilesFromEngine = useCallback(
    async (targetUrl?: string, targetToken?: string, silent = true) => {
      const client = new KhoraRestClient(
        targetUrl ?? hubUrlRef.current,
        targetToken ?? tokenRef.current,
      );
      try {
        const extDoc = await client.getExtDoc<AgentProfilesMap>(
          AGENT_PROFILES_EXT_NAMESPACE,
          AGENT_PROFILES_EXT_KEY,
        );
        const normalized = normalizeAgentProfiles(extDoc.data);
        if (normalized) {
          const merged: AgentProfilesMap = { ...DEFAULT_AGENT_PROFILES, ...normalized };
          setAgentProfilesMap(merged);
          saveLocalAgentProfiles(merged);
          remoteAgentProfilesVersionRef.current = extDoc.version;
          if (!silent) {
            pushHudFeed(`[profiles] 已同步 Agent 接入档案 v${extDoc.version}`, 'cyan', 406);
          }
        }
      } catch (err) {
        if (err instanceof KhoraApiError && (err.status === 404 || err.errCode === 4003)) {
          return;
        }
      }
    },
    [pushHudFeed],
  );

  // Pull floorplan, avatar bindings, and sprite packs in Dev Sandbox multi-IP mode
  const pullDevSandboxDocs = useCallback(
    async (initial: boolean) => {
      if (modeRef.current !== 'demo' || !devSyncAvailableRef.current) return;
      const devTransport = createDevExtTransport();

      // 1. Floorplan sync
      try {
        const fpDoc = await devTransport.get(FLOORPLAN_EXT_NAMESPACE, FLOORPLAN_EXT_KEY);
        if (fpDoc) {
          if (initial || fpDoc.version > remoteFloorplanVersionRef.current) {
            const normalizedDoc = normalizeFloorplanDocument(fpDoc.data);
            if (normalizedDoc) {
              remoteFloorplanVersionRef.current = fpDoc.version;
              setFloorplan(normalizedDoc);
              saveLocalFloorplan(normalizedDoc);
              setExtDocVersion(fpDoc.version);
              setExtSyncStatus('synced');
              setExtLastSavedAt(fpDoc.updated_at * 1000);
              if (!initial) {
                pushHudFeed(`[floorplan] 已多端同步平面图布局 v${fpDoc.version}`, 'emerald', 406);
              }
            }
          }
        } else if (initial) {
          const localCustom = loadLocalFloorplan();
          if (localCustom) {
            const pushed = await devTransport.put(
              FLOORPLAN_EXT_NAMESPACE,
              FLOORPLAN_EXT_KEY,
              localCustom,
            );
            remoteFloorplanVersionRef.current = pushed.version;
            setExtDocVersion(pushed.version);
            setExtSyncStatus('synced');
            setExtLastSavedAt(Date.now());
          }
        }
      } catch {
        // ignore transient dev sync poll error
      }

      // 1b. 2D Shelter sync
      try {
        const shDoc = await devTransport.get(SHELTER_EXT_NAMESPACE, SHELTER_EXT_KEY);
        if (shDoc) {
          if (initial || shDoc.version > remoteShelterVersionRef.current) {
            const normalizedSh = normalizeShelterDocument(shDoc.data);
            if (normalizedSh) {
              remoteShelterVersionRef.current = shDoc.version;
              setShelter(normalizedSh);
              saveLocalShelter(normalizedSh);
              if (!initial) {
                pushHudFeed(`[shelter] 已多端同步 2D 工作楼布局 v${shDoc.version}`, 'emerald', 406);
              }
            }
          }
        } else if (initial) {
          const pushed = await devTransport.put(
            SHELTER_EXT_NAMESPACE,
            SHELTER_EXT_KEY,
            shelterRef.current,
          );
          remoteShelterVersionRef.current = pushed.version;
        }
      } catch {
        // ignore transient dev sync poll error
      }

      // 2. Avatar bindings sync
      try {
        const avDoc = await devTransport.get(
          AVATAR_BINDINGS_EXT_NAMESPACE,
          AVATAR_BINDINGS_EXT_KEY,
        );
        if (avDoc) {
          if (initial || avDoc.version > remoteAvatarVersionRef.current) {
            const normalized = normalizeAvatarBindings(avDoc.data);
            if (normalized) {
              remoteAvatarVersionRef.current = avDoc.version;
              avatarExtVersionRef.current = avDoc.version;
              setAvatarBindings(normalized);
              saveLocalAvatarBindings(normalized);
            }
          }
        } else if (initial && Object.keys(avatarBindingsRef.current).length > 0) {
          const pushed = await devTransport.put(
            AVATAR_BINDINGS_EXT_NAMESPACE,
            AVATAR_BINDINGS_EXT_KEY,
            avatarBindingsRef.current,
          );
          remoteAvatarVersionRef.current = pushed.version;
          avatarExtVersionRef.current = pushed.version;
        }
      } catch {
        // ignore transient dev sync poll error
      }

      // 2b. Agent connection profiles sync
      try {
        const profDoc = await devTransport.get(
          AGENT_PROFILES_EXT_NAMESPACE,
          AGENT_PROFILES_EXT_KEY,
        );
        if (profDoc) {
          if (initial || profDoc.version > remoteAgentProfilesVersionRef.current) {
            const normalized = normalizeAgentProfiles(profDoc.data);
            if (normalized) {
              const merged: AgentProfilesMap = { ...DEFAULT_AGENT_PROFILES, ...normalized };
              remoteAgentProfilesVersionRef.current = profDoc.version;
              setAgentProfilesMap(merged);
              saveLocalAgentProfiles(merged);
            }
          }
        } else if (initial && Object.keys(agentProfilesRef.current).length > 0) {
          const pushed = await devTransport.put(
            AGENT_PROFILES_EXT_NAMESPACE,
            AGENT_PROFILES_EXT_KEY,
            agentProfilesRef.current,
          );
          remoteAgentProfilesVersionRef.current = pushed.version;
        }
      } catch {
        // ignore transient dev sync poll error
      }

      // 3. Sprite packs & chunked blobs sync
      await syncSpritePacksNow({ transport: devTransport, silent: false, force: initial });

      // 4. External .glb 3D models & chunked blobs sync
      await syncGlbModelsNow({ transport: devTransport, silent: false, force: initial });
    },
    [pushHudFeed, syncGlbModelsNow, syncSpritePacksNow],
  );

  // Demo + Dev Sync: initial pull + 3000ms lightweight version check + window focus sync
  useEffect(() => {
    if (mode !== 'demo' || !devSyncAvailable) return;
    void pullDevSandboxDocs(true);

    const onFocus = () => {
      if (modeRef.current === 'demo' && devSyncAvailableRef.current) {
        void pullDevSandboxDocs(false);
      }
    };
    window.addEventListener('focus', onFocus);
    const timer = window.setInterval(() => {
      if (modeRef.current === 'demo' && devSyncAvailableRef.current) {
        void pullDevSandboxDocs(false);
      }
    }, 3000);

    return () => {
      window.removeEventListener('focus', onFocus);
      window.clearInterval(timer);
    };
  }, [mode, devSyncAvailable, pullDevSandboxDocs]);

  const appendNodeRecord = useCallback((nodeId: string, record: NodeRecordItem) => {
    setNodeRecordsMap((prev) => {
      const cur = prev[nodeId] ?? {
        items: [],
        hasMore: false,
        nextBeforeSeq: null,
        loading: false,
      };
      return {
        ...prev,
        [nodeId]: {
          ...cur,
          items: mergeDedupeRecords([record], cur.items),
        },
      };
    });
  }, []);

  const fetchNodeRecords = useCallback(
    async (
      nodeId: string,
      opts?: { beforeSeq?: number; append?: boolean; silent?: boolean },
    ) => {
      if (!nodeId) return;
      if (modeRef.current !== 'live') {
        if (!opts?.silent) {
          pushToast('已刷新沙箱思考与工作记录', 'cyan');
        }
        return;
      }
      setNodeRecordsMap((prev) => {
        const cur = prev[nodeId] ?? {
          items: [],
          hasMore: false,
          nextBeforeSeq: null,
          loading: false,
        };
        return { ...prev, [nodeId]: { ...cur, loading: true } };
      });
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const res = await client.listNodeRecords(nodeId, {
          beforeSeq: opts?.beforeSeq,
          limit: 50,
        });
        setNodeRecordsMap((prev) => {
          const cur = prev[nodeId] ?? {
            items: [],
            hasMore: false,
            nextBeforeSeq: null,
            loading: false,
          };
          const merged = opts?.append
            ? mergeDedupeRecords(res.records, cur.items)
            : mergeDedupeRecords(res.records, []);
          return {
            ...prev,
            [nodeId]: {
              items: merged,
              hasMore: Boolean(res.has_more),
              nextBeforeSeq: res.next_before_seq ?? null,
              loading: false,
            },
          };
        });
      } catch (err) {
        setNodeRecordsMap((prev) => {
          const cur = prev[nodeId] ?? {
            items: [],
            hasMore: false,
            nextBeforeSeq: null,
            loading: false,
          };
          return { ...prev, [nodeId]: { ...cur, loading: false } };
        });
        if (!opts?.silent) {
          pushToast(err instanceof Error ? err.message : '拉取节点工作记录失败', 'rose');
        }
      }
    },
    [pushToast],
  );

  const handleOpenNodeRecords = useCallback((nodeId: string) => {
    setSelectedNodeId(nodeId);
    setActiveNodeSubTab('records');
    setOpenDrawer('chat');
    setRecordsFocusSignal((n) => n + 1);
  }, []);

  const handleOpenNodeMeta = useCallback((nodeId: string) => {
    setSelectedNodeId(nodeId);
    setActiveNodeSubTab('params');
    setOpenDrawer('chat');
    setMetaFocusSignal((n) => n + 1);
  }, []);

  const handleOpenConnectionKit = useCallback((nodeId: string) => {
    setSelectedNodeId(nodeId);
    setRegisterModal({ open: true, worldPos: null, inspectNodeId: nodeId });
  }, []);

  useEffect(() => {
    if (mode !== 'live') return;
    if (openDrawer !== 'chat' || activeNodeSubTab !== 'records') return;
    if (!selectedNodeId) return;
    void fetchNodeRecords(selectedNodeId, { silent: true });
  }, [mode, openDrawer, activeNodeSubTab, selectedNodeId, fetchNodeRecords]);

  const loadDemoData = useCallback(() => {
    wsRef.current.disconnect();
    setWsConnected(false);
    simRef.current.clearAll();
    const snap = createInitialDemoSnapshot();
    setSpec(snap.spec);
    setNodes(snap.nodes);
    setSpaces(snap.spaces);
    setMemoryCards(snap.memoryCards);
    setApprovals(snap.approvals);
    setProposals(snap.proposals);
    setFlows(snap.flows);
    setMessages(snap.initialMessages);
    setNodeRecordsMap(buildInitialNodeRecordsMap(snap.initialNodeRecords));
    setNodeRelationsMap(snap.initialRelations);
    turnStreamCacheRef.current = {};
    setActivePhaseByNode({});
    setActiveTurnByNode({});
    setActiveHandoff(null);
    setSelectedNodeId(snap.nodes[0]?.node_id ?? '');
    remoteFloorplanVersionRef.current = 0;
    remoteShelterVersionRef.current = 0;
    remoteAvatarVersionRef.current = 0;
    remoteAgentProfilesVersionRef.current = 0;
    spriteManifestVersionRef.current = 0;
    glbManifestVersionRef.current = 0;
    setExtSyncStatus(devSyncAvailableRef.current ? 'synced' : 'local');
    setMode('demo');
    const now = Math.floor(Date.now() / 1000);
    setEvents([
      {
        id: `ev_demo_${now}`,
        ts: now,
        op: 404,
        seq: 99,
        summary: 'n_gemini 请求工具 shell.exec 审批 (apr_demo_01)',
        raw: { v: 1, op: 404, seq: 99, ts: now, p: snap.approvals[0] },
      },
    ]);
    pushHudFeed('[sandbox] 已切换至交互式蓝图沙箱', 'cyan', 900, now);
  }, [pushHudFeed]);

  const handleIncomingEnvelope = useCallback(
    (env: Envelope) => {
      const ts = env.ts || Math.floor(Date.now() / 1000);
      // Buffer protocol events in O(1) ref ring-buffer; only push into React state when a drawer
      // is actually visible (and throttled to <=2.5Hz) so high-frequency Op 403 token chunks
      // NEVER trigger 60Hz full-App React re-renders!
      const isStreamChunk = env.op === 403 && (env.p as TurnStreamPayload)?.event_kind === 0;
      if (!isStreamChunk || openDrawerRef.current !== null) {
        const summary = summarizeEnvelope(env);
        const item: ProtocolEventItem = {
          id: `${env.op}_${env.seq}_${Math.random().toString(36).slice(2, 6)}`,
          ts,
          op: env.op,
          seq: env.seq,
          summary,
          raw: env,
        };
        eventsRingRef.current = [item, ...eventsRingRef.current.slice(0, 79)];
        if (openDrawerRef.current !== null) {
          const nowMs = Date.now();
          if (nowMs - lastEventsFlushAtRef.current >= 400) {
            lastEventsFlushAtRef.current = nowMs;
            setEvents(eventsRingRef.current);
          }
        }
      }

      switch (env.op) {
        case 401: {
          const p = env.p as StateChangePayload;
          setNodes((prev) =>
            prev.map((n) =>
              n.node_id === p.node_id
                ? { ...n, lifecycle_state: p.next_state, reason_code: p.reason_code }
                : n,
            ),
          );
          // Reconcile any stale live-streaming UI state when a node leaves Busy/WaitingApproval
          // (e.g. if a WS disconnect caused the console to miss the TurnDone stream frame).
          if (p.next_state !== 3 && p.next_state !== 4) {
            setActivePhaseByNode((prev) => {
              if (prev[p.node_id] === undefined) return prev;
              const next = { ...prev };
              delete next[p.node_id];
              return next;
            });
            setActiveTurnByNode((prev) => {
              if (prev[p.node_id] === undefined) return prev;
              const next = { ...prev };
              delete next[p.node_id];
              return next;
            });
            setMessages((prev) => {
              if (!prev.some((m) => m.node_id === p.node_id && m.streaming)) return prev;
              return prev.map((m) =>
                m.node_id === p.node_id && m.streaming ? { ...m, streaming: false } : m,
              );
            });
          }
          if (p.prev_state === 4 && p.next_state !== 4) {
            setApprovals((prev) => prev.filter((a) => a.node_id !== p.node_id));
            if (modeRef.current === 'live') {
              const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
              void client.listApprovals().then((live) => setApprovals(live)).catch(() => {});
            }
          }

          const nextLabel = lookupEntry(LIFECYCLE_DICT, p.next_state).label;
          const reasonLabel = lookupEntry(REASON_DICT, p.reason_code).label;
          if (p.next_state === 1 && p.reason_code === 201) {
            pushHudFeed(`[${p.node_id}] 触发配额耗尽停损保护 (1:201)`, 'rose', 401, ts);
            pushToast(`${p.node_id} 触发配额耗尽停损 (1:201)`, 'rose');
          } else if (p.next_state === 3 && p.reason_code === 102) {
            const matchedEdge = flowsRef.current.find(
              (f) =>
                f.enabled &&
                f.to_node_id === p.node_id &&
                (!p.space_id || f.space_id === p.space_id),
            );
            if (matchedEdge) {
              triggerHandoffBeam(
                matchedEdge.from_node_id,
                matchedEdge.to_node_id,
                matchedEdge.space_id,
              );
              pushHudFeed(
                `[${matchedEdge.from_node_id} → ${p.node_id}] 触发自动接力 · 已唤醒休眠节点`,
                'emerald',
                401,
                ts,
              );
            } else {
              pushHudFeed(`[${p.node_id}] 事件唤醒并开始执行任务`, 'cyan', 401, ts);
            }
          } else if (p.next_state === 5) {
            pushHudFeed(`[${p.node_id}] 转入休眠态 · ${reasonLabel}`, 'violet', 401, ts);
          } else if (p.next_state === 6) {
            pushHudFeed(`[${p.node_id}] 已永久注销离职 (6:501)`, 'rose', 401, ts);
          } else if (p.next_state === 2) {
            pushHudFeed(`[${p.node_id}] 回合完成 · 返回待命就绪`, 'emerald', 401, ts);
          } else if (p.next_state === 3) {
            pushHudFeed(`[${p.node_id}] 开始执行任务 · 推理启动`, 'cyan', 401, ts);
          } else {
            pushHudFeed(
              `[${p.node_id}] 状态变更 → ${nextLabel}${p.reason_code ? ` (${reasonLabel})` : ''}`,
              'slate',
              401,
              ts,
            );
          }

          if (p.next_state === 5) {
            const shelterLounge = shelterRef.current.rooms.find((r) => r.kind === 'lounge');
            const fpCafe = floorplanRef.current.components.find(
              (c) => c.type === 'coffee_bar' || c.type === 'lounge_sofa',
            );
            setEmployeeLocations((prev) => ({
              ...prev,
              [p.node_id]: {
                kind: 'coffee',
                targetCompId: shelterLounge?.id ?? fpCafe?.id,
                label: '空闲休眠小憩',
              },
            }));
          } else if (p.prev_state === 5 && (p.next_state === 2 || p.next_state === 3)) {
            setEmployeeLocations((prev) => ({
              ...prev,
              [p.node_id]: { kind: 'workstation', label: '事件唤醒归位' },
            }));
          } else if (p.next_state === 4) {
            const approvalRoom = shelterRef.current.rooms.find((r) => r.kind === 'approval');
            setEmployeeLocations((prev) => ({
              ...prev,
              [p.node_id]: {
                kind: 'approval',
                targetCompId: approvalRoom?.id,
                label: '等待安全审批',
              },
            }));
          } else if (p.prev_state === 4 && (p.next_state === 2 || p.next_state === 3)) {
            setEmployeeLocations((prev) => ({
              ...prev,
              [p.node_id]: { kind: 'workstation', label: '返回工位' },
            }));
          }

          if (p.next_state !== 3) {
            setActivePhaseByNode((prev) => {
              if (prev[p.node_id] === undefined) return prev;
              const next = { ...prev };
              delete next[p.node_id];
              return next;
            });
            setActiveTurnByNode((prev) => {
              if (prev[p.node_id] === undefined) return prev;
              const next = { ...prev };
              delete next[p.node_id];
              return next;
            });
          } else if (p.turn_id) {
            setActiveTurnByNode((prev) => {
              if (prev[p.node_id] === p.turn_id) return prev;
              return { ...prev, [p.node_id]: p.turn_id };
            });
          }

          if (modeRef.current === 'demo') {
            const seqId = demoRecordSeqRef.current++;
            appendNodeRecord(p.node_id, {
              seq_id: seqId,
              event_id: `demo_104_${seqId}`,
              space_id: p.space_id ?? null,
              actor_id: p.node_id,
              op: 104,
              payload: {
                prev_state: p.prev_state,
                next_state: p.next_state,
                reason_code: p.reason_code,
                ...(p.turn_id ? { turn_id: p.turn_id } : {}),
              },
              ts,
            });
          }
          break;
        }
        case 402: {
          const p = env.p as SpaceMemberPayload;
          setSpaces((prev) =>
            prev.map((sp) => {
              if (sp.space_id !== p.space_id) return sp;
              const nextMembers =
                p.action === 1
                  ? Array.from(new Set([...sp.member_ids, p.node_id]))
                  : sp.member_ids.filter((m) => m !== p.node_id);
              return { ...sp, member_ids: nextMembers };
            }),
          );
          if (p.action === 1) {
            const boundRoom = shelterRef.current.rooms.find(
              (r) => r.bind_space_id === p.space_id,
            );
            if (boundRoom) {
              if (boundRoom.kind === 'meeting') {
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: {
                    kind: 'meeting',
                    targetCompId: boundRoom.id,
                    label: `前往 ${boundRoom.label}`,
                  },
                }));
              } else if (boundRoom.kind === 'lounge') {
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: {
                    kind: 'coffee',
                    targetCompId: boundRoom.id,
                    label: `前往 ${boundRoom.label}`,
                  },
                }));
              } else if (boundRoom.kind === 'approval') {
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: {
                    kind: 'approval',
                    targetCompId: boundRoom.id,
                    label: `前往 ${boundRoom.label}`,
                  },
                }));
              } else {
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: {
                    kind: 'workstation',
                    targetCompId: boundRoom.id,
                    label: `驻留 ${boundRoom.label}`,
                  },
                }));
              }
            } else {
              const lowerSpace = p.space_id.toLowerCase();
              if (
                lowerSpace.includes('meeting') ||
                lowerSpace.includes('conf') ||
                lowerSpace.includes('war')
              ) {
                const shelterMeeting = shelterRef.current.rooms.find((r) => r.kind === 'meeting');
                const fpMeeting = floorplanRef.current.components.find(
                  (c) => c.type === 'meeting_table',
                );
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: {
                    kind: 'meeting',
                    targetCompId: shelterMeeting?.id ?? fpMeeting?.id,
                    label: `前往 ${p.space_id}`,
                  },
                }));
              } else if (
                lowerSpace.includes('lounge') ||
                lowerSpace.includes('coffee') ||
                lowerSpace.includes('rest') ||
                lowerSpace.includes('break')
              ) {
                const shelterLounge = shelterRef.current.rooms.find((r) => r.kind === 'lounge');
                const fpCafe = floorplanRef.current.components.find(
                  (c) => c.type === 'coffee_bar' || c.type === 'lounge_sofa',
                );
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: {
                    kind: 'coffee',
                    targetCompId: shelterLounge?.id ?? fpCafe?.id,
                    label: `前往 ${p.space_id}`,
                  },
                }));
              } else {
                setEmployeeLocations((prev) => ({
                  ...prev,
                  [p.node_id]: { kind: 'workstation', label: `驻留 ${p.space_id}` },
                }));
              }
            }
          } else if (p.action === 2) {
            const boundRoom = shelterRef.current.rooms.find(
              (r) => r.bind_space_id === p.space_id,
            );
            const lowerSpace = p.space_id.toLowerCase();
            setEmployeeLocations((prev) => {
              const cur = prev[p.node_id];
              if (!cur) return prev;
              const matchesBound =
                boundRoom &&
                (cur.targetCompId === boundRoom.id ||
                  (boundRoom.kind === 'meeting' && cur.kind === 'meeting') ||
                  (boundRoom.kind === 'lounge' && cur.kind === 'coffee') ||
                  (boundRoom.kind === 'approval' && cur.kind === 'approval'));
              const matchesName =
                !boundRoom &&
                ((cur.kind === 'meeting' &&
                  (lowerSpace.includes('meeting') ||
                    lowerSpace.includes('conf') ||
                    lowerSpace.includes('war'))) ||
                  (cur.kind === 'coffee' &&
                    (lowerSpace.includes('lounge') ||
                      lowerSpace.includes('coffee') ||
                      lowerSpace.includes('rest') ||
                      lowerSpace.includes('break'))));
              if (!matchesBound && !matchesName) return prev;
              return {
                ...prev,
                [p.node_id]: { kind: 'workstation', label: '返回工位' },
              };
            });
          }
          pushHudFeed(
            `[${p.node_id}] ${p.action === 1 ? '进入' : '退出'}协作方盒 ${p.space_id} · 成员 ${p.member_count}`,
            'cyan',
            402,
            ts,
          );
          break;
        }
        case 403: {
          const p = env.p as TurnStreamPayload;
          // Emit concise phase-change headlines without flooding HUD on every token chunk
          const phaseKey = `${p.turn_id}:${p.phase_code}:${p.event_kind}`;
          if (p.event_kind === 0 && lastPhaseBroadcastRef.current[p.node_id] !== phaseKey) {
            lastPhaseBroadcastRef.current[p.node_id] = phaseKey;
            if (p.phase_code === 1 || p.phase_code === 2 || p.phase_code === 3) {
              const ph = lookupEntry(PHASE_CODE_DICT, p.phase_code).label;
              pushHudFeed(`[${p.node_id}] 执行中 · ${ph}`, 'cyan', 403, ts);
            }
          }

          // When a turn streams in a meeting-bound space, walk that employee into the meeting room automatically
          if (p.event_kind === 0 && p.space_id) {
            const meetingRoom = shelterRef.current.rooms.find(
              (r) => r.bind_space_id === p.space_id && r.kind === 'meeting',
            );
            if (meetingRoom) {
              setEmployeeLocations((prev) => {
                const cur = prev[p.node_id];
                if (cur?.kind === 'meeting' && cur.targetCompId === meetingRoom.id) {
                  return prev;
                }
                return {
                  ...prev,
                  [p.node_id]: {
                    kind: 'meeting',
                    targetCompId: meetingRoom.id,
                    label: `前往 ${meetingRoom.label}`,
                  },
                };
              });
            }
          }

          setActivePhaseByNode((prev) => {
            if (p.event_kind === 1) {
              if (prev[p.node_id] === undefined) return prev;
              const next = { ...prev };
              delete next[p.node_id];
              return next;
            }
            if (prev[p.node_id] === p.phase_code) return prev;
            return { ...prev, [p.node_id]: p.phase_code };
          });
          if (p.turn_id && p.turn_id !== 'mcp') {
            setActiveTurnByNode((prev) => {
              if (p.event_kind === 1) {
                if (prev[p.node_id] !== p.turn_id) return prev;
                const next = { ...prev };
                delete next[p.node_id];
                return next;
              }
              if (prev[p.node_id] === p.turn_id) return prev;
              return { ...prev, [p.node_id]: p.turn_id };
            });
          }
          // Track streaming phase traces for live Demo/SQLite record updates (O(1) ref mutation)
          const cache = turnStreamCacheRef.current[p.turn_id] ?? {
            spaceId: p.space_id,
            output: '',
            phases: [],
          };
          const isNewCacheTurn = !turnStreamCacheRef.current[p.turn_id];
          if (p.delta) {
            if (p.phase_code === 0) {
              cache.output = p.event_kind === 1 ? p.delta || cache.output : cache.output + p.delta;
            } else {
              const lastPhase = cache.phases[cache.phases.length - 1];
              if (lastPhase && lastPhase.phase_code === p.phase_code) {
                if (lastPhase.content.length < 4096) {
                  const needsNewline =
                    p.phase_code === 2 &&
                    lastPhase.content.length > 0 &&
                    !lastPhase.content.endsWith('\n') &&
                    !p.delta.startsWith('\n');
                  lastPhase.content += needsNewline ? `\n${p.delta}` : p.delta;
                }
              } else {
                cache.phases.push({ phase_code: p.phase_code, content: p.delta });
              }
            }
          }
          turnStreamCacheRef.current[p.turn_id] = cache;

          // Throttle React `setMessages` re-renders during rapid live token bursts (~6Hz) while
          // still flushing immediately on first chunk, Done frames, and khora_speak ('mcp') frames.
          const isMcpFrame = p.turn_id === 'mcp';
          const isDoneFrame = p.event_kind === 1;
          const nowMsgMs = Date.now();
          const lastMsgFlushKey = `__msg_${p.node_id}_${p.turn_id}`;
          const lastMsgFlush = lastStreamBubbleAtRef.current[lastMsgFlushKey] ?? 0;
          const chatVisible =
            openDrawerRef.current === 'chat' || workspaceViewRef.current === 'overview';
          const msgThrottleMs = chatVisible ? 180 : 1200;
          const shouldFlushMessages =
            isMcpFrame || isDoneFrame || isNewCacheTurn || nowMsgMs - lastMsgFlush >= msgThrottleMs;
          if (shouldFlushMessages) {
            lastStreamBubbleAtRef.current[lastMsgFlushKey] = nowMsgMs;
            const snapshotOutput = cache.output;
            const snapshotPhases = cache.phases.map((ph) => ({
              phase_code: ph.phase_code,
              text: ph.content,
            }));
            setMessages((prev) => {
              const isMcpSpeak = p.turn_id === 'mcp';
              const idx = isMcpSpeak
                ? -1
                : prev.findIndex(
                    (m) =>
                      m.role === 'assistant' &&
                      m.node_id === p.node_id &&
                      m.turn_id === p.turn_id &&
                      !m.id.startsWith('hist_') &&
                      (m.streaming || Math.abs(ts - m.ts) <= 600),
                  );
              if (idx === -1) {
                const mentionedPeerMatch = isMcpSpeak
                  ? p.delta.match(/@(n_[a-zA-Z0-9_-]+)/)
                  : null;
                const newMsgId = isMcpSpeak
                  ? `msg_mcp_${p.node_id}_${ts}_${Math.random().toString(36).slice(2, 6)}`
                  : `msg_live_${p.node_id}_${p.turn_id}_${ts}_${Math.random().toString(36).slice(2, 6)}`;
                const newMsg: ChatMessage = {
                  id: newMsgId,
                  turn_id: p.turn_id,
                  space_id: p.space_id,
                  node_id: p.node_id,
                  role: 'assistant',
                  target_node_id: mentionedPeerMatch ? mentionedPeerMatch[1] : undefined,
                  trigger_kind: isMcpSpeak ? 'peer' : undefined,
                  trigger_label: isMcpSpeak ? '主动向同事发言' : undefined,
                  content: isMcpSpeak ? p.delta : snapshotOutput,
                  phases: isMcpSpeak
                    ? p.delta
                      ? [{ phase_code: p.phase_code, text: p.delta }]
                      : []
                    : snapshotPhases,
                  streaming: p.event_kind === 0,
                  usage: p.usage,
                  ts,
                };
                if (!isMcpSpeak && modeRef.current === 'live') {
                  const lookupTurnId = p.turn_id;
                  const lookupNodeId = p.node_id;
                  void (async () => {
                    try {
                      const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
                      const recRes = await client.listNodeRecords(lookupNodeId, { limit: 8 });
                      const reqRec = recRes.records.find(
                        (r) =>
                          r.op === 201 &&
                          (String(r.payload.turn_id ?? '') === lookupTurnId ||
                            Math.abs(r.ts - ts) <= 30),
                      );
                      if (!reqRec) return;
                      const fromRaw = String(reqRec.payload.from_id ?? 'operator');
                      const contentRaw = String(reqRec.payload.content ?? '').trim();
                      const parsed = parseIncomingOp201(fromRaw, contentRaw);
                      setMessages((curr) =>
                        curr.map((m) =>
                          m.id === newMsgId
                            ? {
                                ...m,
                                from_id: parsed.effectiveFromId,
                                trigger_kind: parsed.trigger_kind,
                                trigger_label: parsed.trigger_label,
                                trigger_excerpt: parsed.trigger_excerpt || undefined,
                              }
                            : m,
                        ),
                      );
                    } catch {
                      // non-fatal best-effort cause enrichment
                    }
                  })();
                }
                return [...prev, newMsg];
              }
              const existing = prev[idx];
              const updated: ChatMessage = {
                ...existing,
                content: snapshotOutput || existing.content,
                phases: snapshotPhases.length > 0 ? snapshotPhases : existing.phases,
                streaming: p.event_kind === 0,
                usage: p.usage ?? existing.usage,
              };
              const clone = [...prev];
              clone[idx] = updated;
              return clone;
            });
          }

          // Live Visual Dialogue: stream phase_code=0 tokens directly onto the 2D character's speech bubble
          // ONLY when 2D world is visible and throttled to ~5Hz so token bursts never stall UI!
          if (p.event_kind === 0 && workspaceViewRef.current === 'world') {
            const nowMs = Date.now();
            const lastPush = lastStreamBubbleAtRef.current[p.node_id] ?? 0;
            if (p.phase_code === 0 && cache.output.trim()) {
              if (nowMs - lastPush >= 200) {
                lastStreamBubbleAtRef.current[p.node_id] = nowMs;
                const liveClean = cache.output
                  .replace(/<(think|thought|reasoning)>[\s\S]*?<\/\1>/gi, '')
                  .replace(/<(think|thought|reasoning)>[\s\S]*$/gi, '')
                  .trim();
                if (liveClean) {
                  const displayStream =
                    liveClean.length > 420 ? `…${liveClean.slice(-420)}` : liveClean;
                  setThoughtBubbleSignal({
                    id: nowMs + Math.random(),
                    nodeId: p.node_id,
                    text: displayStream,
                    kind: 'speech',
                    streaming: true,
                    interactive: true,
                    durationMs: 30000,
                  });
                }
              }
            } else if ((p.phase_code === 1 || p.phase_code === 2) && !cache.output.trim()) {
              if (nowMs - lastPush >= 400) {
                lastStreamBubbleAtRef.current[p.node_id] = nowMs;
                setThoughtBubbleSignal({
                  id: nowMs + Math.random(),
                  nodeId: p.node_id,
                  text: p.phase_code === 2 ? '🔧 正在查看/执行工具…' : '💭 正在组织语言…',
                  kind: 'thought',
                  durationMs: 15000,
                });
              }
            }
          }

          if (modeRef.current === 'demo' && p.event_kind === 0 && p.phase_code === 2 && p.delta) {
            const reqSeq = demoRecordSeqRef.current++;
            const resSeq = demoRecordSeqRef.current++;
            const matchedTool = p.delta.match(
              /\b(khora\.[a-z_]+|web\.search|script\.clean_csv|audit\.static|audit\.verify|cargo\.test|mem\.search|fs\.read|git\.diff)\b/,
            );
            const toolName = matchedTool ? matchedTool[1] : 'flow.verify';
            appendNodeRecord(p.node_id, {
              seq_id: reqSeq,
              event_id: `demo_207_${reqSeq}`,
              space_id: p.space_id,
              actor_id: p.node_id,
              op: 207,
              payload: {
                turn_id: p.turn_id,
                tool_id: toolName,
                args: { space_id: p.space_id, detail: p.delta },
              },
              ts,
            });
            appendNodeRecord(p.node_id, {
              seq_id: resSeq,
              event_id: `demo_208_${resSeq}`,
              space_id: p.space_id,
              actor_id: p.node_id,
              op: 208,
              payload: {
                turn_id: p.turn_id,
                tool_id: toolName,
                status_code: 0,
                result: { ok: true, summary: p.delta },
              },
              ts,
            });
          }

          if (p.event_kind === 1) {
            const finished = turnStreamCacheRef.current[p.turn_id];
            delete turnStreamCacheRef.current[p.turn_id];
            const finalRaw = (finished?.output || (p.phase_code === 0 ? p.delta : '') || '').trim();
            if (finalRaw) {
              const strippedOutput = finalRaw
                .replace(/<(think|thought|reasoning)>[\s\S]*?<\/\1>/gi, '')
                .trim();
              // Suppress robotic internal audit / sensory status logs from popping as 2D speech bubbles
              const isInternalMetaReport =
                /感官刺激|overlap_ratio|distance_px|peer_online|khora_step_aside|本轮只做了|本轮收到|重放判定|artifact_get|HEAD\s+[0-9a-f]{7}/i.test(
                  strippedOutput.slice(0, 140),
                );
              if (strippedOutput && !isInternalMetaReport) {
                const readableText = strippedOutput
                  .replace(/^#+\s*/gm, '')
                  .replace(/\*\*/g, '')
                  .trim();
                if (readableText) {
                  const spokenText =
                    readableText.length > 420 ? `${readableText.slice(0, 420)}…` : readableText;
                  setThoughtBubbleSignal({
                    id: Date.now() + Math.random(),
                    nodeId: p.node_id,
                    text: spokenText,
                    kind: 'speech',
                    streaming: false,
                    interactive: true,
                    durationMs: 18000,
                  });
                }
              }
            }
            if (modeRef.current === 'demo' && finished) {
              const seqId = demoRecordSeqRef.current++;
              appendNodeRecord(p.node_id, {
                seq_id: seqId,
                event_id: `demo_204_${p.turn_id}`,
                space_id: finished.spaceId,
                actor_id: p.node_id,
                op: 204,
                payload: {
                  turn_id: p.turn_id,
                  status_code: p.status_code ?? 0,
                  output: finished.output,
                  usage: p.usage,
                  phases: finished.phases,
                },
                ts,
              });
            } else if (
              modeRef.current === 'live' &&
              openDrawerRef.current === 'chat' &&
              activeNodeSubTabRef.current === 'records' &&
              selectedNodeIdRef.current === p.node_id
            ) {
              void fetchNodeRecords(p.node_id, { silent: true });
            }
          }
          break;
        }
        case 404: {
          const p = env.p as ApprovalPendingPayload;
          setApprovals((prev) =>
            prev.some((a) => a.approval_id === p.approval_id) ? prev : [p, ...prev],
          );
          sendDesktopNotice(
            `待人工审批 · ${p.node_id}`,
            `请求调用高危工具 ${p.tool_id}，等待您批准或拒绝`,
          );
          const approvalRoom = shelterRef.current.rooms.find((r) => r.kind === 'approval');
          setEmployeeLocations((prev) => ({
            ...prev,
            [p.node_id]: {
              kind: 'approval',
              targetCompId: approvalRoom?.id,
              label: '等待安全审批',
            },
          }));
          if (modeRef.current === 'demo') {
            const seqId = demoRecordSeqRef.current++;
            appendNodeRecord(p.node_id, {
              seq_id: seqId,
              event_id: `demo_404_${p.approval_id}`,
              space_id: p.space_id ?? null,
              actor_id: p.node_id,
              op: 404,
              payload: p as unknown as Record<string, unknown>,
              ts,
            });
          } else if (
            openDrawerRef.current === 'chat' &&
            activeNodeSubTabRef.current === 'records' &&
            selectedNodeIdRef.current === p.node_id
          ) {
            void fetchNodeRecords(p.node_id, { silent: true });
          }
          pushHudFeed(`[${p.node_id}] 申请调用 ${p.tool_id} · 等待人工放行`, 'amber', 404, ts);
          pushToast(`高危操作待审批：${p.node_id} → ${p.tool_id}`, 'amber');
          break;
        }
        case 405: {
          const p = env.p as MetricDeltaPayload;
          setNodes((prev) =>
            prev.map((n) =>
              n.node_id === p.node_id
                ? { ...n, metrics: { ...n.metrics, [p.metric_id]: p.next_value } }
                : n,
            ),
          );
          pushHudFeed(
            `[${p.node_id}] 指标 ${p.metric_id} 波动 ${Math.round(p.prev_value * 100)}% → ${Math.round(p.next_value * 100)}%`,
            'slate',
            405,
            ts,
          );
          break;
        }
        case 406: {
          const p = env.p as ExtDocDeltaPayload;
          if (p.namespace === FLOORPLAN_EXT_NAMESPACE && p.key === FLOORPLAN_EXT_KEY) {
            if (p.deleted) {
              pushHudFeed(`[floorplan] 远端蓝图文档已删除 · 保持本地视图`, 'amber', 406, ts);
            } else if (
              p.version > remoteFloorplanVersionRef.current &&
              modeRef.current === 'live'
            ) {
              pushHudFeed(
                `[floorplan] 收到多端同步广播 v${p.version} · 正在刷新平面图`,
                'emerald',
                406,
                ts,
              );
              void reloadFloorplanFromEngine(undefined, undefined, true);
            }
          } else if (
            p.namespace === 'world.guardrails' &&
            p.key === 'default'
          ) {
            if (modeRef.current === 'live') {
              void handleRefreshGuardrails();
            }
          } else if (
            p.namespace === 'world.objects' ||
            p.namespace === 'world.skills' ||
            p.namespace === 'world.artifacts' ||
            p.namespace === 'world.subtask_progress'
          ) {
            if (modeRef.current === 'live') {
              scheduleExtNamespaceReload(p.namespace);
            }
          } else if (
            p.namespace === 'world.placement' &&
            p.key === 'default'
          ) {
            if (!p.deleted && modeRef.current === 'live') {
              void (async () => {
                try {
                  const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
                  const placementDoc = await client.getExtDoc<{
                    zone_by_node?: Record<string, string>;
                  }>('world.placement', 'default');
                  const zmap = placementDoc.data?.zone_by_node;
                  if (zmap && typeof zmap === 'object') {
                    setShelter((prev) => ({
                      ...prev,
                      homeRoomByNode: { ...prev.homeRoomByNode, ...zmap },
                    }));
                  }
                } catch {
                  // ignore transient placement sync error
                }
              })();
            }
          } else if (
            p.namespace === SHELTER_EXT_NAMESPACE &&
            p.key === SHELTER_EXT_KEY
          ) {
            if (!p.deleted && p.version > remoteShelterVersionRef.current && modeRef.current === 'live') {
              pushHudFeed(
                `[shelter] 收到工作楼布局同步广播 v${p.version}`,
                'emerald',
                406,
                ts,
              );
              void reloadShelterFromEngine(undefined, undefined, true);
            }
          } else if (
            p.namespace === AVATAR_BINDINGS_EXT_NAMESPACE &&
            p.key === AVATAR_BINDINGS_EXT_KEY
          ) {
            if (!p.deleted && p.version > remoteAvatarVersionRef.current && modeRef.current === 'live') {
              void reloadAvatarBindingsFromEngine(undefined, undefined, true);
            }
          } else if (p.namespace === 'world.identities' && p.key === 'default') {
            if (!p.deleted && modeRef.current === 'live') {
              pushHudFeed(`[identity] 节点显示名已同步 v${p.version}`, 'cyan', 406, ts);
              void reloadAvatarBindingsFromEngine(undefined, undefined, true);
            }
          } else if (
            p.namespace === AGENT_PROFILES_EXT_NAMESPACE &&
            p.key === AGENT_PROFILES_EXT_KEY
          ) {
            if (
              !p.deleted &&
              p.version > remoteAgentProfilesVersionRef.current &&
              modeRef.current === 'live'
            ) {
              void reloadAgentProfilesFromEngine(undefined, undefined, true);
            }
          } else if (
            p.namespace === SPRITE_PACKS_EXT_NAMESPACE &&
            p.key === SPRITE_PACKS_MANIFEST_KEY
          ) {
            if (
              !isLowMemoryMobileBrowser() &&
              !p.deleted &&
              p.version > spriteManifestVersionRef.current &&
              modeRef.current === 'live'
            ) {
              void syncSpritePacksNow({ force: true, silent: false });
            }
          } else if (p.namespace === SPRITE_BLOBS_EXT_NAMESPACE) {
            // Chunked sprite blob uploads are consumed via manifest version updates; skip noisy HUD lines
          } else if (
            p.namespace === GLB_MODELS_EXT_NAMESPACE &&
            p.key === GLB_MODELS_MANIFEST_KEY
          ) {
            if (
              !isLowMemoryMobileBrowser() &&
              !p.deleted &&
              p.version > glbManifestVersionRef.current &&
              modeRef.current === 'live'
            ) {
              void syncGlbModelsNow({ force: true, silent: false });
            }
          } else if (p.namespace === GLB_BLOBS_EXT_NAMESPACE) {
            // Chunked GLB blob uploads are consumed via manifest version updates; skip noisy HUD lines
          } else {
            pushHudFeed(
              `[ext] 文档 ${p.namespace}/${p.key} ${p.deleted ? '已删除' : `更新至 v${p.version}`}`,
              'slate',
              406,
              ts,
            );
          }
          break;
        }
        case 407: {
          const p = env.p as WorldStimulusBroadcastPayload;
          const targetId = p.target_node_id;
          if (!targetId) break;

          const seqId = demoRecordSeqRef.current++;
          appendNodeRecord(targetId, {
            seq_id: seqId,
            event_id: p.event_id || `ws_407_${seqId}`,
            space_id: null,
            actor_id: targetId,
            op: 407,
            payload: p as unknown as Record<string, unknown>,
            ts,
          });

          const data = p.data ?? {};
          if (p.trajectory_kind === 'inner_thought') {
            const rawThought =
              typeof data.thought === 'string'
                ? data.thought
                : typeof data.text === 'string'
                  ? data.text
                  : typeof data.content === 'string'
                    ? data.content
                    : '';
            const trimmedThought = rawThought.trim();
            if (trimmedThought) {
              setThoughtBubbleSignal({
                id: Date.now() + Math.random(),
                nodeId: targetId,
                text: trimmedThought,
                kind: 'thought',
                durationMs: 5600,
              });
              const snippet =
                trimmedThought.length > 34 ? `${trimmedThought.slice(0, 34)}…` : trimmedThought;
              pushHudFeed(`[${targetId}] 💭 内心独白：「${snippet}」`, 'violet', 407, ts);
            }
          } else if (p.trajectory_kind === 'step_aside') {
            const rawDir = typeof data.direction === 'string' ? data.direction : 'auto';
            const direction: 'left' | 'right' | 'auto' =
              rawDir === 'left' || rawDir === 'right' ? rawDir : 'auto';
            const awayFromNodeId =
              typeof data.away_from_node_id === 'string'
                ? data.away_from_node_id
                : (p.source_node_id ?? null);
            setStepAsideSignal({
              id: Date.now() + Math.random(),
              nodeId: targetId,
              direction,
              awayFromNodeId,
            });
            pushHudFeed(
              `[${targetId}] 🦶 自主挪位避让${awayFromNodeId ? ` ${awayFromNodeId}` : ''}`,
              'emerald',
              407,
              ts,
            );
          } else if (p.trajectory_kind === 'agent_action') {
            const rawAction =
              typeof data.action === 'string' ? data.action.trim().toLowerCase() : 'idle';
            const slotMap: Record<string, SpriteActionSlot> = {
              idle: 'idle',
              working: 'working',
              thinking: 'thinking',
              celebrate: 'celebrate',
              walking: 'walking',
              sleeping: 'sleeping',
              sleep: 'sleeping',
              blocked: 'blocked',
              click: 'click',
              greet: 'click',
              wave: 'click',
              coffee: 'coffee',
              rest: 'coffee',
              play: 'play',
              slack: 'play',
              slacking: 'play',
              speaking: 'click',
            };
            const slot: SpriteActionSlot = slotMap[rawAction] ?? 'idle';
            const roomId =
              typeof data.zone_id === 'string' && data.zone_id.trim()
                ? data.zone_id.trim()
                : typeof data.room_id === 'string' && data.room_id.trim()
                  ? data.room_id.trim()
                  : typeof p.room_id === 'string' && p.room_id.trim()
                    ? p.room_id.trim()
                    : null;
            const caption = typeof data.caption === 'string' ? data.caption.trim() : '';
            const durationSec =
              typeof data.duration_sec === 'number' && Number.isFinite(data.duration_sec)
                ? Math.max(2, Math.min(60, data.duration_sec))
                : 12;

            if (roomId && shelterRef.current.rooms.some((r) => r.id === roomId)) {
              setShelter((prev) => ({
                ...prev,
                homeRoomByNode: {
                  ...prev.homeRoomByNode,
                  [targetId]: roomId,
                },
              }));
            }
            if (slot !== 'idle') {
              setShelterActionTrigger({
                id: Date.now() + Math.random(),
                nodeId: targetId,
                slot,
                durationMs: durationSec * 1000,
                quip: caption,
              });
            } else if (caption) {
              setThoughtBubbleSignal({
                id: Date.now() + Math.random(),
                nodeId: targetId,
                text: caption,
                kind: 'speech',
                durationMs: Math.min(durationSec * 1000, 7000),
              });
            }
            const roomObj = roomId
              ? shelterRef.current.rooms.find((r) => r.id === roomId)
              : null;
            const actionSummary = `🎭 自主动作：${rawAction}${roomObj ? ` → ${roomObj.label}` : ''}${caption ? ` · 「${caption.slice(0, 48)}」` : ''}`;
            setMessages((prev) => [
              ...prev,
              {
                id: `act_${targetId}_${ts}_${Math.random().toString(36).slice(2, 6)}`,
                space_id: 'sp_global',
                node_id: targetId,
                role: 'system',
                trigger_kind: 'action',
                content: actionSummary,
                ts,
              },
            ]);
            pushHudFeed(`[${targetId}] ${actionSummary}`, 'cyan', 407, ts);
          } else if (p.trajectory_kind === 'handoff_loop_reminder') {
            const fromId =
              typeof data.from_node_id === 'string'
                ? data.from_node_id
                : (p.source_node_id ?? 'agent');
            const toId =
              typeof data.to_node_id === 'string' ? data.to_node_id : targetId;
            const pairBounces =
              typeof data.pair_bounces === 'number' ? data.pair_bounces : 0;
            const recentHops =
              typeof data.recent_space_hops === 'number' ? data.recent_space_hops : pairBounces;
            const msg = `⚠️ 检测到高频协作往返（${fromId} ↔ ${toId}，10 分钟内往返 ${pairBounces} 次 / 空间共 ${recentHops} 跳），引擎未拦截，仅提醒留意是否需要介入`;
            pushToast(msg, 'amber');
            pushHudFeed(msg, 'amber', 407, ts);
            sendDesktopNotice(`高频协作往返提醒（${fromId} ↔ ${toId}）`, msg);
            pushHumanInboxItem({
              id: p.event_id || `loop_${ts}_${fromId}_${toId}`,
              kind: 'handoff_loop_reminder',
              title: `高频协作往返：${fromId} ↔ ${toId}（未拦截）`,
              message: `10 分钟内往返 ${pairBounces} 次 / 空间共 ${recentHops} 跳，引擎未阻断，仅提醒留意是否需要介入`,
              nodeId: fromId,
              urgency: 'attention',
              ts,
            });
          } else if (p.trajectory_kind === 'human_notice') {
            const fromId =
              typeof data.from_node_id === 'string' ? data.from_node_id : targetId;
            const title =
              typeof data.title === 'string' && data.title.trim() ? data.title.trim() : 'Agent 提醒';
            const message =
              typeof data.message === 'string' ? data.message.trim() : '';
            const urgencyRaw =
              typeof data.urgency === 'string' ? data.urgency : 'info';
            const urgency: 'info' | 'attention' | 'urgent' =
              urgencyRaw === 'urgent'
                ? 'urgent'
                : urgencyRaw === 'attention'
                  ? 'attention'
                  : 'info';
            const tone: 'rose' | 'amber' | 'cyan' =
              urgency === 'urgent' ? 'rose' : urgency === 'attention' ? 'amber' : 'cyan';
            const icon = urgency === 'urgent' ? '🚨' : urgency === 'attention' ? '🔔' : '💬';
            const fullText = `${icon} [${fromId}] ${title}${message ? `：${message}` : ''}`;
            pushToast(fullText, tone);
            pushHudFeed(fullText, tone, 407, ts);
            sendDesktopNotice(`${fromId} · ${title}`, message || title);
            pushHumanInboxItem({
              id: p.event_id || `notice_${ts}_${fromId}`,
              kind: 'human_notice',
              title: `${fromId} · ${title}`,
              message,
              nodeId: fromId,
              urgency,
              ts,
            });
          } else {
            const stimCode = typeof p.stimulus_kind === 'number' ? p.stimulus_kind : 0;
            const stimEntry = lookupEntry(STIMULUS_KIND_DICT, stimCode, '刺激');
            pushHudFeed(
              `[${targetId}] 👁️ 感知${stimEntry.label}${p.source_node_id ? ` · 来自 ${p.source_node_id}` : ''}`,
              'amber',
              407,
              ts,
            );
          }
          break;
        }
        case 304: {
          if (modeRef.current === 'live') {
            const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
            void client
              .listMemoryCards({ includeCold: true })
              .then((cards) => setMemoryCards(cards))
              .catch(() => {
                // ignore refresh race
              });
          }
          break;
        }
        case 999: {
          const errCode = (env.p as { err_code?: number })?.err_code;
          if (typeof errCode === 'number') {
            const entry = lookupEntry(ERR_CODE_DICT, errCode);
            pushHudFeed(`[engine] 协议拦截 · ${entry.label} (${errCode})`, 'rose', 999, ts);
            pushToast(`协议错误：${entry.label} (${errCode})`, 'rose');
          }
          break;
        }
      }
    },
    [
      appendNodeRecord,
      fetchNodeRecords,
      pushHudFeed,
      pushToast,
      reloadAgentProfilesFromEngine,
      reloadAvatarBindingsFromEngine,
      reloadFloorplanFromEngine,
      reloadShelterFromEngine,
      syncGlbModelsNow,
      syncSpritePacksNow,
      triggerHandoffBeam,
    ],
  );

  const connectLive = useCallback(
    async (targetUrl: string, targetToken: string, silentFallback: boolean): Promise<boolean> => {
      const normalized = normalizeBaseUrl(targetUrl);
      const client = new KhoraRestClient(normalized, targetToken);
      try {
        const fetchedSpec = await client.probeSpec();
        if (!targetToken.trim()) {
          if (IS_CLOUD_LIVE_ONLY) {
            setSpec(fetchedSpec);
            setLiveAuthed(false);
            setAuthGateUrl(normalized);
            setAuthGateError('请填写有效访问令牌（kha_... 或 khc_...）');
            return false;
          }
          if (silentFallback) {
            loadDemoData();
            return false;
          }
          setSpec(fetchedSpec);
          setSettingsTab('connect');
          setOpenDrawer('flows');
          pushToast('已探测到 khorad，请填写有效 Bearer Token 后连接', 'amber');
          return false;
        }

        const [fetchedNodes, fetchedSpaces, fetchedCards, fetchedFlows] = await Promise.all([
          client.listNodes(),
          client.listSpaces(),
          client.listMemoryCards({ includeCold: true }),
          client.listFlows(),
        ]);

        let fetchedProposals: EvolutionProposal[] = [];
        try {
          fetchedProposals = await client.listProposals();
        } catch {
          // Client role may not access admin-only proposals
        }

        let fetchedSchedules: ScheduledTask[] = [];
        try {
          fetchedSchedules = await client.listScheduledTasks();
        } catch {
          // ignore if unavailable
        }

        let fetchedGoals: GoalWithSubtasks[] = [];
        try {
          const rawGoals = await client.listGoals();
          fetchedGoals = await Promise.all(
            rawGoals.map((g) => client.getGoalDetail(g.goal_id)),
          );
        } catch {
          // ignore if unavailable
        }

        const nextSecMap: Record<string, SecurityPolicy> = {};
        const nextPriceMap: Record<string, NodePricing> = {};
        const nextRelMap: Record<string, RelationImpression[]> = {};
        await Promise.all(
          fetchedNodes.map(async (node) => {
            const [secRes, priceRes, relRes] = await Promise.allSettled([
              client.getNodeSecurity(node.node_id),
              client.getNodePricing(node.node_id),
              client.listNodeRelations(node.node_id),
            ]);
            if (secRes.status === 'fulfilled') nextSecMap[node.node_id] = secRes.value;
            if (priceRes.status === 'fulfilled') nextPriceMap[node.node_id] = priceRes.value;
            if (relRes.status === 'fulfilled') nextRelMap[node.node_id] = relRes.value;
          }),
        );

        simRef.current.clearAll();
        setSpec(fetchedSpec);
        setNodes(fetchedNodes);
        setSpaces(fetchedSpaces);
        setMemoryCards(fetchedCards);
        setFlows(fetchedFlows);
        setProposals(fetchedProposals);
        setScheduledTasks(fetchedSchedules);
        setGoals(fetchedGoals);
        setNodeSecurityMap(nextSecMap);
        setNodePricingMap(nextPriceMap);
        setNodeRelationsMap(nextRelMap);
        let fetchedApprovals: ApprovalPendingPayload[] = [];
        try {
          fetchedApprovals = await client.listApprovals();
        } catch {
          fetchedApprovals = [];
        }
        setApprovals(fetchedApprovals);
        setNodeRecordsMap({});
        turnStreamCacheRef.current = {};
        setSelectedNodeId((prev) =>
          fetchedNodes.some((n) => n.node_id === prev) ? prev : (fetchedNodes[0]?.node_id ?? ''),
        );
        setMode('live');
        // Clear sandbox demo seed messages & HUD feed so live console starts strictly clean
        setMessages((prev) => prev.filter((m) => !m.id.startsWith('demo_') && !m.id.startsWith('msg_demo_')));
        setHudFeed([]);

        // Hydrate recent multi-agent conversation & causality history from SQLite so users always see WHY they started chatting!
        void (async () => {
          try {
            const perNodeResults = await Promise.all(
              fetchedNodes.map(async (n) => {
                try {
                  const res = await client.listNodeRecords(n.node_id, { limit: 35 });
                  return { nodeId: n.node_id, records: res.records };
                } catch {
                  return { nodeId: n.node_id, records: [] as NodeRecordItem[] };
                }
              }),
            );
            const triggerByNodeTurn = new Map<
              string,
              Array<{
                ts: number;
                from_id: string;
                trigger_kind: ChatMessage['trigger_kind'];
                trigger_label: string;
                trigger_excerpt: string;
              }>
            >();
            const hydrated: ChatMessage[] = [];
            const seenIds = new Set<string>();

            // Pass 1: index all op=201 triggers and emit clean trigger messages
            for (const { nodeId, records } of perNodeResults) {
              for (const rec of records) {
                if (rec.op !== 201) continue;
                const p = rec.payload;
                const fromRaw = String(p.from_id ?? 'operator');
                const targetRaw = String(p.target_node_id ?? nodeId);
                const contentRaw = String(p.content ?? '').trim();
                const turnId = typeof p.turn_id === 'string' ? p.turn_id : '';
                if (!contentRaw) continue;
                const parsed = parseIncomingOp201(fromRaw, contentRaw);
                if (turnId) {
                  const key = `${targetRaw}:${turnId}`;
                  const arr = triggerByNodeTurn.get(key) ?? [];
                  arr.push({
                    ts: rec.ts,
                    from_id: parsed.effectiveFromId,
                    trigger_kind: parsed.trigger_kind,
                    trigger_label: parsed.trigger_label,
                    trigger_excerpt: parsed.trigger_excerpt,
                  });
                  triggerByNodeTurn.set(key, arr);
                }
                const msgId = `hist_201_${rec.event_id}`;
                if (seenIds.has(msgId)) continue;
                seenIds.add(msgId);
                hydrated.push({
                  id: msgId,
                  turn_id: turnId || undefined,
                  space_id: rec.space_id || 'sp_global',
                  node_id: targetRaw,
                  role: parsed.isSystemAction ? 'system' : 'user',
                  from_id: parsed.effectiveFromId,
                  target_node_id: targetRaw,
                  trigger_kind: parsed.trigger_kind,
                  trigger_label: parsed.trigger_label,
                  content: parsed.displayContent,
                  ts: rec.ts,
                });
              }
            }

            const findTriggerForReply = (nId: string, tId: string, replyTs: number) => {
              if (!tId) return undefined;
              const list = triggerByNodeTurn.get(`${nId}:${tId}`);
              if (!list || list.length === 0) return undefined;
              let best: (typeof list)[number] | undefined;
              let bestDiff = Infinity;
              for (const item of list) {
                const diff = Math.abs(replyTs - item.ts);
                if (diff <= 600 && diff < bestDiff) {
                  best = item;
                  bestDiff = diff;
                }
              }
              return best;
            };

            // Pass 2: emit op=204 replies, op=403 khora_speak public messages, and op=407 actions
            for (const { nodeId, records } of perNodeResults) {
              for (const rec of records) {
                if (rec.op === 204) {
                  const p = rec.payload;
                  const turnId = typeof p.turn_id === 'string' ? p.turn_id : '';
                  const output = String(p.output ?? '').trim();
                  if (!output) continue;
                  // Always key historical replies by globally unique event_id so hub restarts
                  // resetting turn_seq (t_1, t_2...) never silently drop replies.
                  const msgId = `hist_204_${rec.event_id}`;
                  if (seenIds.has(msgId)) continue;
                  seenIds.add(msgId);
                  const trig = findTriggerForReply(nodeId, turnId, rec.ts);
                  const rawPhases = Array.isArray(p.phases) ? p.phases : [];
                  const phases = rawPhases
                    .map((ph: unknown) => {
                      if (!ph || typeof ph !== 'object') return null;
                      const obj = ph as Record<string, unknown>;
                      const code = typeof obj.phase_code === 'number' ? obj.phase_code : 0;
                      const txt = String(obj.content ?? obj.text ?? '');
                      return txt ? { phase_code: code as PhaseCode, text: txt } : null;
                    })
                    .filter((x): x is { phase_code: PhaseCode; text: string } => x !== null);
                  const usageObj =
                    p.usage && typeof p.usage === 'object'
                      ? (p.usage as UsageStats)
                      : undefined;
                  hydrated.push({
                    id: msgId,
                    turn_id: turnId || undefined,
                    space_id: rec.space_id || 'sp_global',
                    node_id: nodeId,
                    role: 'assistant',
                    from_id: trig?.from_id,
                    trigger_kind: trig?.trigger_kind,
                    trigger_label: trig?.trigger_label,
                    trigger_excerpt: trig?.trigger_excerpt,
                    content: output,
                    phases,
                    usage: usageObj,
                    ts: rec.ts,
                  });
                } else if (rec.op === 403) {
                  const p = rec.payload;
                  const delta = String(p.delta ?? '').trim();
                  const turnId = String(p.turn_id ?? '');
                  const eventKind = typeof p.event_kind === 'number' ? p.event_kind : 0;
                  if (!delta || (turnId !== 'mcp' && eventKind !== 1)) continue;
                  const msgId = `hist_403_${rec.event_id}`;
                  if (seenIds.has(msgId)) continue;
                  seenIds.add(msgId);
                  hydrated.push({
                    id: msgId,
                    space_id: rec.space_id || String(p.space_id ?? 'sp_global'),
                    node_id: String(p.node_id ?? nodeId),
                    role: 'assistant',
                    trigger_kind: 'peer',
                    trigger_label: '公开发言 (khora_speak)',
                    content: delta,
                    ts: rec.ts,
                  });
                } else if (rec.op === 407) {
                  const p = rec.payload;
                  if (String(p.trajectory_kind ?? '') !== 'agent_action') continue;
                  const dataObj =
                    p.data && typeof p.data === 'object'
                      ? (p.data as Record<string, unknown>)
                      : {};
                  const act = String(dataObj.action ?? 'action');
                  const cap = String(dataObj.caption ?? dataObj.note ?? '').trim();
                  const rm = String(dataObj.room_id ?? p.room_id ?? '').trim();
                  const msgId = `hist_407_${rec.event_id}`;
                  if (seenIds.has(msgId)) continue;
                  seenIds.add(msgId);
                  hydrated.push({
                    id: msgId,
                    space_id: 'sp_global',
                    node_id: nodeId,
                    role: 'system',
                    trigger_kind: 'action',
                    content: `🎭 自主动作：${act}${rm ? ` → ${rm}` : ''}${cap ? ` · 「${cap.slice(0, 48)}」` : ''}`,
                    ts: rec.ts,
                  });
                }
              }
            }

            if (hydrated.length > 0) {
              hydrated.sort((a, b) => a.ts - b.ts);
              const trimmed = hydrated.slice(-120);
              setMessages((prev) => {
                const existingIds = new Set(prev.map((m) => m.id));
                const merged = [
                  ...trimmed.filter((m) => {
                    if (existingIds.has(m.id)) return false;
                    if (m.turn_id) {
                      const dupLive = prev.some(
                        (p) =>
                          p.role === m.role &&
                          p.node_id === m.node_id &&
                          p.turn_id === m.turn_id &&
                          Math.abs(p.ts - m.ts) <= 180,
                      );
                      if (dupLive) return false;
                    }
                    return true;
                  }),
                  ...prev,
                ];
                merged.sort((a, b) => a.ts - b.ts);
                return merged.slice(-150);
              });
            }
          } catch {
            // non-fatal history hydration
          }
        })();

        // Reset remote sync cursors when switching into a live hub session
        remoteFloorplanVersionRef.current = 0;
        remoteShelterVersionRef.current = 0;
        remoteAvatarVersionRef.current = 0;
        remoteAgentProfilesVersionRef.current = 0;
        spriteManifestVersionRef.current = 0;
        glbManifestVersionRef.current = 0;

        // Load lightweight persisted layout & avatar metadata first (< 4 KB), then connect WS immediately!
        // Defer multi-MB `world.artifacts` out of initial connect burst to keep mobile auth fast and low-RAM.
        const isMobileClient = isLowMemoryMobileBrowser();
        const liveTransport = createLiveExtTransport(client);
        await Promise.all([
          reloadShelterFromEngine(normalized, targetToken, false),
          reloadFloorplanFromEngine(normalized, targetToken, false),
          reloadAvatarBindingsFromEngine(normalized, targetToken, true),
          reloadAgentProfilesFromEngine(normalized, targetToken, true),
          client.getWorldGuardrails().then((snap) => setWorldGuardrails(snap)).catch(() => {}),
          client.getWorldWebhooks().then((wh) => setWorldWebhooks(wh.webhooks ?? [])).catch(() => {}),
          client.getWorldDigest(24).then((snap) => setWorldDigest(snap)).catch(() => {}),
          reloadWorldObjectsAndSkills(client, undefined, true),
        ]);

        wsRef.current.connect(normalized, targetToken, {
          onOpen: () => {
            setWsConnected(true);
            pushHudFeed(`[khorad] 已建立实时 WS 遥测链路 (${normalized})`, 'emerald', 900);
          },
          onClose: () => {
            setWsConnected(false);
            pushHudFeed('[khorad] WS 链路已断开', 'amber', 999);
          },
          onError: () => setWsConnected(false),
          onEnvelope: handleIncomingEnvelope,
        });

        // Sync heavy multi-MB sprite packs, 3D GLB assets & artifacts only on desktop;
        // mobile browsers use lightweight 512x512 built-in 3-pose rigs & lazy on-demand artifacts
        // so iOS WebKit never hits Jetsam OOM kills right after authenticating.
        if (!isMobileClient) {
          void reloadWorldObjectsAndSkills(client, 'world.artifacts');
          void syncSpritePacksNow({
            transport: liveTransport,
            silent: false,
            force: true,
          });
          void syncGlbModelsNow({
            transport: liveTransport,
            silent: false,
            force: true,
          });
        }

        setLiveAuthed(true);
        setAuthGateError(null);
        if (!silentFallback) {
          pushToast(`已直连 khorad (${normalized})`, 'emerald');
        }
        return true;
      } catch (err) {
        if (IS_CLOUD_LIVE_ONLY) {
          setLiveAuthed(false);
          const msg = err instanceof KhoraApiError ? err.message : '无法连接目标 khorad 引擎或令牌无效';
          setAuthGateError(msg);
          if (!silentFallback) {
            pushToast(msg, 'rose');
          }
          return false;
        }
        if (silentFallback) {
          loadDemoData();
          return false;
        }
        const msg = err instanceof KhoraApiError ? err.message : '无法连接目标 khorad 引擎';
        pushToast(msg, 'rose');
        return false;
      }
    },
    [
      handleIncomingEnvelope,
      loadDemoData,
      appendNodeRecord,
      fetchNodeRecords,
      pushHudFeed,
      pushToast,
      reloadAgentProfilesFromEngine,
      reloadAvatarBindingsFromEngine,
      reloadFloorplanFromEngine,
      reloadShelterFromEngine,
      syncGlbModelsNow,
      syncSpritePacksNow,
    ],
  );

  // Auto-connect if token already stored
  useEffect(() => {
    if (token.trim()) {
      void connectLive(hubUrl, token, true);
    }
    const ws = wsRef.current;
    const sim = simRef.current;
    return () => {
      ws.disconnect();
      sim.clearAll();
      if (handoffTimerRef.current !== null) window.clearTimeout(handoffTimerRef.current);
      if (relayReturnTimerRef.current !== null) window.clearTimeout(relayReturnTimerRef.current);
      if (extSaveTimerRef.current !== null) window.clearTimeout(extSaveTimerRef.current);
      if (shelterSaveTimerRef.current !== null) window.clearTimeout(shelterSaveTimerRef.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Central Floorplan Document Mutation with 40-Step Undo / Redo History Stack
  const commitFloorplanDoc = useCallback(
    (nextDoc: FloorplanDocument, opts?: { immediate?: boolean; skipHistory?: boolean }) => {
      if (!opts?.skipHistory) {
        const snapshot = cloneFloorplanDoc(floorplanRef.current);
        setUndoStack((prev) => [...prev.slice(-(MAX_HISTORY_SNAPSHOTS - 1)), snapshot]);
        setRedoStack([]);
      }
      setFloorplan(nextDoc);
      void persistFloorplanDoc(nextDoc, opts?.immediate ?? false);
    },
    [persistFloorplanDoc],
  );

  const handleUndo = useCallback(() => {
    const stack = undoStackRef.current;
    if (stack.length === 0) return;
    const prevDoc = stack[stack.length - 1];
    const currentSnap = cloneFloorplanDoc(floorplanRef.current);
    setUndoStack((prev) => prev.slice(0, -1));
    setRedoStack((prev) => [...prev.slice(-(MAX_HISTORY_SNAPSHOTS - 1)), currentSnap]);
    setFloorplan(prevDoc);
    setSelectedComponentId((sel) =>
      sel && prevDoc.components.some((c) => c.id === sel) ? sel : null,
    );
    void persistFloorplanDoc(prevDoc, false);
    pushToast('已撤销上一步', 'cyan');
  }, [persistFloorplanDoc, pushToast]);

  const handleRedo = useCallback(() => {
    const stack = redoStackRef.current;
    if (stack.length === 0) return;
    const nextDoc = stack[stack.length - 1];
    const currentSnap = cloneFloorplanDoc(floorplanRef.current);
    setRedoStack((prev) => prev.slice(0, -1));
    setUndoStack((prev) => [...prev.slice(-(MAX_HISTORY_SNAPSHOTS - 1)), currentSnap]);
    setFloorplan(nextDoc);
    setSelectedComponentId((sel) =>
      sel && nextDoc.components.some((c) => c.id === sel) ? sel : null,
    );
    void persistFloorplanDoc(nextDoc, false);
    pushToast('已重做', 'cyan');
  }, [persistFloorplanDoc, pushToast]);

  const handleUpdateComponent = useCallback(
    (compId: string, patch: Partial<FloorplanComponent>) => {
      const nextDoc: FloorplanDocument = {
        ...floorplanRef.current,
        components: floorplanRef.current.components.map((c) =>
          c.id === compId ? { ...c, ...patch } : c,
        ),
      };
      commitFloorplanDoc(nextDoc);
    },
    [commitFloorplanDoc],
  );

  // Sync optional avatar change for a node (from Chat Drawer) -> updates nodeBindings + bound workstations
  const handleUpdateNodeAvatar = useCallback(
    (nodeId: string, next: AvatarPickerValue) => {
      const prev = avatarBindingsRef.current;
      const nextBinding = {
        ...prev[nodeId],
        avatar_preset_id: next.avatar_preset_id,
        ...(next.custom_avatar_url
          ? { custom_avatar_url: next.custom_avatar_url }
          : { custom_avatar_url: undefined }),
        ...(next.sprite_pack_id
          ? { sprite_pack_id: next.sprite_pack_id }
          : { sprite_pack_id: undefined }),
        ...(next.model_3d_id
          ? { model_3d_id: next.model_3d_id }
          : { model_3d_id: undefined }),
      };
      const nextMap: AvatarBindingsMap = {
        ...prev,
        [nodeId]: nextBinding,
      };
      setAvatarBindings(nextMap);
      void persistAvatarBindings(nextMap);

      const curDoc = floorplanRef.current;
      let changed = false;
      const nextComponents = curDoc.components.map((c) => {
        if (c.type !== 'workstation' || c.bind_node_id !== nodeId) return c;
        changed = true;
        const props = { ...(c.custom_props ?? {}) };
        props.avatar_preset_id = next.avatar_preset_id;
        if (next.custom_avatar_url) {
          props.custom_avatar_url = next.custom_avatar_url;
        } else {
          delete props.custom_avatar_url;
        }
        if (next.sprite_pack_id) {
          props.sprite_pack_id = next.sprite_pack_id;
        } else {
          delete props.sprite_pack_id;
        }
        if (next.model_3d_id) {
          props.model_3d_id = next.model_3d_id;
        } else {
          delete props.model_3d_id;
        }
        return { ...c, custom_props: props };
      });
      if (changed) {
        commitFloorplanDoc({ ...curDoc, components: nextComponents });
      }
      pushToast(
        next.model_3d_id
          ? `${nodeId} 已绑定外部 .glb 真 3D 模型`
          : next.sprite_pack_id
            ? `${nodeId} 已绑定动态动作包`
            : next.avatar_preset_id === 'none'
              ? `${nodeId} 已切换为纯硬件工位（无形象）`
              : `${nodeId} 人物形象已更新`,
        'cyan',
      );
    },
    [commitFloorplanDoc, persistAvatarBindings, pushToast],
  );

  // Sync optional avatar change for a workstation (from Component Inspector) -> updates custom_props + nodeBindings
  const handleUpdateWorkstationAvatar = useCallback(
    (compId: string, next: AvatarPickerValue) => {
      const curDoc = floorplanRef.current;
      const target = curDoc.components.find((c) => c.id === compId);
      if (!target) return;

      const props = { ...(target.custom_props ?? {}) };
      props.avatar_preset_id = next.avatar_preset_id;
      if (next.custom_avatar_url) {
        props.custom_avatar_url = next.custom_avatar_url;
      } else {
        delete props.custom_avatar_url;
      }
      if (next.sprite_pack_id) {
        props.sprite_pack_id = next.sprite_pack_id;
      } else {
        delete props.sprite_pack_id;
      }
      if (next.model_3d_id) {
        props.model_3d_id = next.model_3d_id;
      } else {
        delete props.model_3d_id;
      }
      handleUpdateComponent(compId, { custom_props: props });

      if (target.bind_node_id) {
        const nodeId = target.bind_node_id;
        const prev = avatarBindingsRef.current;
        const nextMap: AvatarBindingsMap = {
          ...prev,
          [nodeId]: {
            ...prev[nodeId],
            avatar_preset_id: next.avatar_preset_id,
            ...(next.custom_avatar_url
              ? { custom_avatar_url: next.custom_avatar_url }
              : { custom_avatar_url: undefined }),
            ...(next.sprite_pack_id
              ? { sprite_pack_id: next.sprite_pack_id }
              : { sprite_pack_id: undefined }),
            ...(next.model_3d_id
              ? { model_3d_id: next.model_3d_id }
              : { model_3d_id: undefined }),
          },
        };
        setAvatarBindings(nextMap);
        void persistAvatarBindings(nextMap);
      }
      pushToast(
        next.model_3d_id
          ? `${target.label} 已绑定外部 .glb 真 3D 模型`
          : next.sprite_pack_id
            ? `${target.label} 已绑定动态动作包`
            : next.avatar_preset_id === 'none'
              ? `${target.label} 已切换为纯硬件工位`
              : `${target.label} 人物形象已更新`,
        'cyan',
      );
    },
    [handleUpdateComponent, persistAvatarBindings, pushToast],
  );

  // Register / Add Employee + Connection Profile + Provision Token + Auto-Spawn 2.5D Workstation
  const handleRegisterEmployee = useCallback(
    async (input: RegisterEmployeeInput): Promise<RegisterEmployeeSubmitResult> => {
      const curDoc = floorplanRef.current;
      const grid = curDoc.grid_size || 20;
      const wsMeta = getCatalogItem('workstation');
      const wsW = wsMeta.defaultW;
      const wsH = wsMeta.defaultH;
      const shell = curDoc.shell;

      const runtimeControl = {
        reasoning_effort: input.reasoningEffort,
        thinking_budget_tokens: input.thinkingBudgetTokens,
        model_override: null,
        cli_extra_args: input.cliExtraArgs,
      };
      const securityPolicy: SecurityPolicy = {
        tier: input.securityTier,
        tool_allowlist: ['fs.read', 'mem.search'],
        cmd_allowlist: [],
        approval_timeout_sec: 120,
        approval_timeout_action: 0,
      };
      const defaultFeatureFlags = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4);
      const defaultAllowedTools = ['fs.read', 'mem.search'];
      const defaultApprovalTools = ['shell.exec', 'net.send'];

      // 0. Save & sync Agent Connection Profile (`ui.agent_profiles/default`)
      const nextProfilesMap: AgentProfilesMap = {
        ...agentProfilesRef.current,
        [input.nodeId]: {
          ...input.connectionProfile,
          node_id: input.nodeId,
          updated_at: Math.floor(Date.now() / 1000),
        },
      };
      setAgentProfilesMap(nextProfilesMap);
      void persistAgentProfiles(nextProfilesMap);

      // 1. Save optional avatar binding & friendly display_name
      const nextMap: AvatarBindingsMap = {
        ...avatarBindingsRef.current,
        [input.nodeId]: {
          avatar_preset_id: input.avatarPresetId,
          ...(input.customAvatarUrl ? { custom_avatar_url: input.customAvatarUrl } : {}),
          ...(input.spritePackId ? { sprite_pack_id: input.spritePackId } : {}),
          ...(input.model3dId ? { model_3d_id: input.model3dId } : {}),
          display_name: input.displayName,
        },
      };
      setAvatarBindings(nextMap);
      void persistAvatarBindings(nextMap);

      // 2. Provision node in Live mode (POST /v1/nodes/provision) or create/update in Demo mode
      const existingNode = nodes.find((n) => n.node_id === input.nodeId);
      const targetSpace = spaces.find((s) => s.space_id === input.spaceId);
      let mintedToken: string | undefined;
      let wsNodePath: string | undefined;
      let mcpPath: string | undefined;

      if (mode === 'live') {
        const client = new KhoraRestClient(hubUrl, token);
        try {
          const prov = await client.provisionNode({
            node_id: input.nodeId,
            node_kind: accessKindToNodeKind(input.connectionProfile.access_kind),
            essence: input.essence,
            capability_note: input.capabilityNote.trim() || null,
            space_id: input.spaceId || null,
            feature_flags: defaultFeatureFlags,
            allowed_tools: defaultAllowedTools,
            approval_required_tools: defaultApprovalTools,
            runtime_control: runtimeControl,
            security_policy: securityPolicy,
          });
          mintedToken = prov.node_token;
          wsNodePath = prov.ws_node_path;
          mcpPath = prov.mcp_path;

          setNodes((prev) => {
            const exists = prev.some((n) => n.node_id === prov.node.node_id);
            return exists
              ? prev.map((n) => (n.node_id === prov.node.node_id ? prov.node : n))
              : [...prev, prov.node];
          });
          setNodeSecurityMap((prev) => ({
            ...prev,
            [prov.node.node_id]: securityPolicy,
          }));
          if (targetSpace && !targetSpace.member_ids.includes(input.nodeId)) {
            setSpaces((prev) =>
              prev.map((sp) =>
                sp.space_id === targetSpace.space_id
                  ? { ...sp, member_ids: Array.from(new Set([...sp.member_ids, input.nodeId])) }
                  : sp,
              ),
            );
          }
        } catch (err) {
          if (
            err instanceof KhoraApiError &&
            (err.status === 404 || err.status === 405 || err.status === 501)
          ) {
            pushToast('当前 khorad 版本暂未启用 /v1/nodes/provision，已保存接入档案与工位', 'amber');
            if (!existingNode) {
              const fallbackNode: NodeMeta = {
                node_id: input.nodeId,
                meta_version: 1,
                lifecycle_state: 0,
                reason_code: 0,
                feature_flags: defaultFeatureFlags,
                contract: {
                  cap_codes: [1001, 1002],
                  effective_ctx_tokens: 128000,
                  protocol_caps: 7,
                  allowed_tools: defaultAllowedTools,
                  approval_required_tools: defaultApprovalTools,
                  idle_sleep_sec: 900,
                  token_budget_daily: 200000,
                },
                empirical: {
                  tasks_total: 0,
                  tasks_ok: 0,
                  schema_retry_rate: 0,
                  avg_latency_ms: 480,
                },
                core_payload: {
                  essence: input.essence,
                  samples: [],
                },
                capability_note: input.capabilityNote.trim() || null,
                metrics: { m_01: 0.92 },
                metric_rules: [],
                runtime_control: runtimeControl,
              };
              setNodes((prev) => [...prev, fallbackNode]);
            }
          } else {
            throw err;
          }
        }
      } else {
        if (!existingNode) {
          const createdNode: NodeMeta = {
            node_id: input.nodeId,
            meta_version: 1,
            lifecycle_state: 2,
            reason_code: 0,
            feature_flags: defaultFeatureFlags,
            contract: {
              cap_codes: [1001, 1002],
              effective_ctx_tokens: 128000,
              protocol_caps: 7,
              allowed_tools: defaultAllowedTools,
              approval_required_tools: defaultApprovalTools,
              idle_sleep_sec: 900,
              token_budget_daily: 200000,
            },
            empirical: {
              tasks_total: 0,
              tasks_ok: 0,
              schema_retry_rate: 0,
              avg_latency_ms: 480,
            },
            core_payload: {
              essence: input.essence,
              samples: [],
            },
            capability_note: input.capabilityNote.trim() || null,
            metrics: { m_01: 0.92 },
            metric_rules: [],
            runtime_control: runtimeControl,
          };
          setNodes((prev) => [...prev, createdNode]);
        } else {
          setNodes((prev) =>
            prev.map((n) =>
              n.node_id === input.nodeId
                ? {
                    ...n,
                    core_payload: {
                      ...n.core_payload,
                      essence: input.essence || n.core_payload.essence,
                    },
                    capability_note: input.capabilityNote.trim()
                      ? input.capabilityNote.trim()
                      : n.capability_note,
                    runtime_control: runtimeControl,
                  }
                : n,
            ),
          );
        }

        setNodeSecurityMap((prev) => ({
          ...prev,
          [input.nodeId]: securityPolicy,
        }));

        if (targetSpace && targetSpace.space_type === 1 && !targetSpace.member_ids.includes(input.nodeId)) {
          handleIncomingEnvelope(
            simRef.current.nextEnvelope(402, {
              space_id: targetSpace.space_id,
              space_type: targetSpace.space_type,
              node_id: input.nodeId,
              action: 1,
              member_count: targetSpace.member_ids.length + 1,
            }),
          );
        }
      }

      // 3. Pick a clean non-overlapping spawn position inside the target room_zone or room shell
      const existingWorkstations = curDoc.components.filter((c) => c.type === 'workstation');
      const overlapsExisting = (px: number, py: number) =>
        existingWorkstations.some(
          (w) => px < w.x + w.w + 12 && px + wsW + 12 > w.x && py < w.y + w.h + 12 && py + wsH + 12 > w.y,
        );

      let spawnX: number;
      let spawnY: number;

      if (registerModal.worldPos) {
        spawnX = snapToGrid(
          Math.max(shell.x + 20, Math.min(shell.x + shell.w - wsW - 20, registerModal.worldPos.x - wsW / 2)),
          grid,
        );
        spawnY = snapToGrid(
          Math.max(shell.y + 20, Math.min(shell.y + shell.h - wsH - 20, registerModal.worldPos.y - wsH / 2)),
          grid,
        );
      } else {
        const preferredZone =
          curDoc.components.find(
            (c) => c.type === 'room_zone' && c.bind_space_id === input.spaceId,
          ) ??
          curDoc.components.find((c) => c.id === 'zone_office') ??
          curDoc.components.find((c) => c.type === 'room_zone');

        const region = preferredZone
          ? {
              x: preferredZone.x + 20,
              y: preferredZone.y + 40,
              w: Math.max(wsW, preferredZone.w - 40),
              h: Math.max(wsH, preferredZone.h - 60),
            }
          : {
              x: shell.x + 40,
              y: shell.y + 40,
              w: Math.max(wsW, shell.w - 80),
              h: Math.max(wsH, shell.h - 80),
            };

        let found: { x: number; y: number } | null = null;
        for (let py = region.y; py <= region.y + region.h - wsH; py += 40) {
          for (let px = region.x; px <= region.x + region.w - wsW; px += 40) {
            const sx = snapToGrid(px, grid);
            const sy = snapToGrid(py, grid);
            if (!overlapsExisting(sx, sy)) {
              found = { x: sx, y: sy };
              break;
            }
          }
          if (found) break;
        }
        if (!found) {
          for (let py = shell.y + 40; py <= shell.y + shell.h - wsH - 20; py += 40) {
            for (let px = shell.x + 40; px <= shell.x + shell.w - wsW - 20; px += 40) {
              const sx = snapToGrid(px, grid);
              const sy = snapToGrid(py, grid);
              if (!overlapsExisting(sx, sy)) {
                found = { x: sx, y: sy };
                break;
              }
            }
            if (found) break;
          }
        }
        spawnX = found ? found.x : snapToGrid(region.x + 20, grid);
        spawnY = found ? found.y : snapToGrid(region.y + 20, grid);
      }

      const seatIndex = existingWorkstations.length + 1;
      const newWorkstation: FloorplanComponent = {
        id: `ws_${input.nodeId.replace(/[^a-zA-Z0-9_]/g, '')}_${Date.now().toString(36).slice(-4)}`,
        type: 'workstation',
        label: input.displayName,
        x: spawnX,
        y: spawnY,
        w: wsW,
        h: wsH,
        rotation: 0,
        bind_node_id: input.nodeId,
        accent: input.accent || wsMeta.defaultAccent,
        custom_props: {
          seat: `DESK-${String(seatIndex).padStart(2, '0')}`,
          avatar_preset_id: input.avatarPresetId,
          ...(input.customAvatarUrl ? { custom_avatar_url: input.customAvatarUrl } : {}),
          ...(input.spritePackId ? { sprite_pack_id: input.spritePackId } : {}),
          ...(input.model3dId ? { model_3d_id: input.model3dId } : {}),
        },
      };

      const nextDoc: FloorplanDocument = {
        ...curDoc,
        components: [...curDoc.components, newWorkstation],
      };
      commitFloorplanDoc(nextDoc);

      // 4. Also assign new employee to primary office room in 2D Shelter so they immediately walk in!
      const curShelter = shelterRef.current;
      const primaryOffice =
        curShelter.rooms.find((r) => r.kind === 'office') ?? curShelter.rooms[0];
      if (primaryOffice) {
        const nextShelter: ShelterDocument = {
          ...curShelter,
          homeRoomByNode: {
            ...curShelter.homeRoomByNode,
            [input.nodeId]: primaryOffice.id,
          },
        };
        setShelter(nextShelter);
        void persistShelterDoc(nextShelter, false);
      }

      setSelectedNodeId(input.nodeId);
      setSelectedComponentId(newWorkstation.id);

      pushHudFeed(`[studio] 新员工 ${input.nodeId} 已入驻工位`, 'emerald', 101);
      pushToast(`新员工 ${input.displayName} (${input.nodeId}) 已入驻并生成接入套件`, 'emerald');
      return { mintedToken, wsNodePath, mcpPath };
    },
    [
      commitFloorplanDoc,
      handleIncomingEnvelope,
      hubUrl,
      mode,
      nodes,
      persistAgentProfiles,
      persistAvatarBindings,
      persistShelterDoc,
      appendNodeRecord,
      fetchNodeRecords,
      pushHudFeed,
      pushToast,
      registerModal.worldPos,
      spaces,
      token,
    ],
  );

  const handleUpdateMetric = useCallback(
    async (nodeId: string, metricId: string, value: number) => {
      if (mode === 'live') {
        try {
          const client = new KhoraRestClient(hubUrl, token);
          const delta = await client.updateNodeMetric(nodeId, metricId, value);
          setNodes((prev) =>
            prev.map((n) =>
              n.node_id === nodeId
                ? { ...n, metrics: { ...n.metrics, [delta.metric_id]: delta.next_value } }
                : n,
            ),
          );
        } catch (err) {
          pushToast(err instanceof Error ? err.message : '更新指标失败', 'rose');
        }
        return;
      }
      const prevVal = nodes.find((n) => n.node_id === nodeId)?.metrics[metricId] ?? 0.8;
      handleIncomingEnvelope(
        simRef.current.nextEnvelope(405, {
          node_id: nodeId,
          metric_id: metricId,
          prev_value: prevVal,
          next_value: value,
        }),
      );
    },
    [handleIncomingEnvelope, hubUrl, mode, nodes, pushToast, token],
  );

  // Component Activation (Click)
  const handleActivateComponent = useCallback(
    (comp: FloorplanComponent) => {
      setContextMenu(null);
      if (blueprintMode === 'build') {
        setSelectedComponentId(comp.id);
        return;
      }
      if (comp.type === 'workstation' && comp.bind_node_id) {
        setSelectedNodeId(comp.bind_node_id);
        setOpenDrawer('chat');
      } else if (comp.type === 'memory_vault') {
        setOpenDrawer(null);
        setWorkspaceView('brain');
        if (modeRef.current === 'live') {
          void reloadWorldObjectsAndSkills();
        }
      } else if (comp.type === 'approval_beacon') {
        setOpenDrawer('guardrails');
      } else if (comp.type === 'meeting_table') {
        setOpenDrawer('flows');
      } else if (comp.type === 'coffee_bar') {
        const activeNodes = nodes.filter(
          (n) => n.lifecycle_state !== 6 && n.lifecycle_state !== 1,
        );
        triggerInteractionFx(comp.id, 'coffee', '#10B981');
        if (activeNodes.length === 0) {
          pushHudFeed('[cafe] 咖啡吧台已现磨浓缩 · 当前暂无可续杯的活跃成员', 'amber', 405);
          return;
        }
        for (const n of activeNodes) {
          const cur = n.metrics['m_01'] ?? 0.5;
          const next = Math.min(1, Number((cur + 0.15).toFixed(2)));
          void handleUpdateMetric(n.node_id, 'm_01', next);
        }
        pushHudFeed(
          `[cafe] 咖啡续杯完成 · 为 ${activeNodes.length} 位活跃成员提升 m_01 (+15%)`,
          'emerald',
          405,
        );
        pushToast(`☕ 咖啡续杯！已为 ${activeNodes.length} 位成员补充活力 +15%`, 'emerald');
      } else if (comp.type === 'whiteboard') {
        setWhiteboardModal({ compId: comp.id, label: comp.label });
      } else if (comp.type === 'lamp_floor') {
        const nextLit = !(comp.custom_props?.lit !== false);
        handleUpdateComponent(comp.id, {
          custom_props: {
            ...(comp.custom_props ?? {}),
            lit: nextLit,
          },
        });
        triggerInteractionFx(comp.id, 'lamp', nextLit ? '#F59E0B' : '#94A3B8');
        pushHudFeed(
          `[studio] ${comp.label} 已${nextLit ? '点亮暖光氛围' : '关闭灯光'}`,
          nextLit ? 'amber' : 'slate',
          406,
        );
      } else if (comp.type === 'lounge_sofa') {
        const selected = nodes.find((n) => n.node_id === selectedNodeId);
        const target =
          selected && (selected.lifecycle_state === 2 || selected.lifecycle_state === 5)
            ? selected
            : nodes.find((n) => n.lifecycle_state === 5 || n.lifecycle_state === 2);
        if (!target) {
          triggerInteractionFx(comp.id, 'sofa', '#94A3B8');
          pushHudFeed('[lounge] 休息沙发空闲中 · 当前暂无可切换休眠/就绪的节点', 'slate', 401);
          return;
        }
        const toSleep = target.lifecycle_state === 2;
        triggerInteractionFx(comp.id, 'sofa', toSleep ? '#7C3AED' : '#10B981');
        if (mode === 'demo') {
          handleIncomingEnvelope(
            simRef.current.nextEnvelope(401, {
              node_id: target.node_id,
              prev_state: target.lifecycle_state,
              next_state: toSleep ? 5 : 2,
              reason_code: toSleep ? 101 : 102,
            }),
          );
          pushToast(
            toSleep
              ? `${target.node_id} 已前往沙发小憩休眠 (5)`
              : `${target.node_id} 已从休息区唤醒就绪 (2)`,
            toSleep ? 'cyan' : 'emerald',
          );
        } else {
          pushHudFeed(
            `[lounge] ${target.node_id} 休息区状态检视 · 当前处于${toSleep ? '就绪 (2)' : '休眠 (5)'}`,
            toSleep ? 'violet' : 'emerald',
            401,
          );
          pushToast(`直连模式下请通过对话唤醒 ${target.node_id}`, 'cyan');
        }
      } else if (comp.type === 'plant_decor') {
        triggerInteractionFx(comp.id, 'plant', '#10B981');
        pushHudFeed(`[studio] 轻抚了 ${comp.label} · 绿叶沙沙作响`, 'emerald', 900);
      }
    },
    [
      blueprintMode,
      handleIncomingEnvelope,
      handleUpdateComponent,
      handleUpdateMetric,
      mode,
      nodes,
      appendNodeRecord,
      fetchNodeRecords,
      pushHudFeed,
      pushToast,
      selectedNodeId,
      triggerInteractionFx,
    ],
  );

  const handleCommitShellChange = useCallback(
    (nextShell: FloorplanDocument['shell']) => {
      const sx = Math.round(nextShell.x);
      const sy = Math.round(nextShell.y);
      const sw = Math.max(MIN_SHELL_W, Math.round(nextShell.w));
      const sh = Math.max(MIN_SHELL_H, Math.round(nextShell.h));
      const normalizedShell: FloorplanDocument['shell'] = {
        x: sx,
        y: sy,
        w: sw,
        h: sh,
        entrance_x: clampShellEntranceX(sx, sw, nextShell.entrance_x),
      };
      const nextDoc: FloorplanDocument = {
        ...floorplanRef.current,
        shell: normalizedShell,
      };
      commitFloorplanDoc(nextDoc);
      pushHudFeed(
        `[studio] 平面图总面积调整为 ${normalizedShell.w}×${normalizedShell.h} (${Math.round(normalizedShell.w / 40)}×${Math.round(normalizedShell.h / 40)}格)`,
        'cyan',
        406,
      );
    },
    [commitFloorplanDoc, pushHudFeed],
  );

  const handleRotateComponent = useCallback(
    (compId: string) => {
      const target = floorplanRef.current.components.find((c) => c.id === compId);
      if (!target || !getCatalogItem(target.type).rotatable) return;
      const nextRot = ((normalizeRotation(target.rotation) + 90) % 360) as ComponentRotation;
      handleUpdateComponent(compId, { rotation: nextRot });
      pushToast(`${target.label} 已旋转至 ${nextRot}°`, 'cyan');
    },
    [handleUpdateComponent, pushToast],
  );

  const handleSpawnComponent = useCallback(
    (type: FloorplanComponentType, worldPos?: { x: number; y: number }) => {
      const cur = floorplanRef.current;
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const worldCx = worldPos ? worldPos.x : (vw / 2 - viewport.tx) / viewport.zoom;
      const worldCy = worldPos ? worldPos.y : (vh / 2 - viewport.ty) / viewport.zoom;
      const newComp = createComponentTemplate(
        type,
        worldCx,
        worldCy,
        cur.grid_size || 20,
        cur.components.length + 1,
      );
      const nextDoc: FloorplanDocument = {
        ...cur,
        components: [...cur.components, newComp],
      };
      commitFloorplanDoc(nextDoc);
      setSelectedComponentId(newComp.id);
      if (blueprintMode === 'build') {
        setOpenDrawer('inspector');
      }
      pushToast(`已添加组件：${newComp.label}`, 'cyan');
    },
    [blueprintMode, commitFloorplanDoc, pushToast, viewport.tx, viewport.ty, viewport.zoom],
  );

  const handleDuplicateComponent = useCallback(
    (compId: string) => {
      const cur = floorplanRef.current;
      const src = cur.components.find((c) => c.id === compId);
      if (!src) return;
      const grid = cur.grid_size || 20;
      const clone: FloorplanComponent = {
        ...src,
        id: `${src.type.slice(0, 4)}_${Date.now().toString(36)}`,
        label: `${src.label} COPY`,
        x: snapToGrid(src.x + 40, grid),
        y: snapToGrid(src.y + 40, grid),
        custom_props: src.custom_props ? { ...src.custom_props } : undefined,
      };
      const nextDoc: FloorplanDocument = {
        ...cur,
        components: [...cur.components, clone],
      };
      commitFloorplanDoc(nextDoc);
      setSelectedComponentId(clone.id);
      pushToast(`已复制：${src.label}`, 'cyan');
    },
    [commitFloorplanDoc, pushToast],
  );

  const handleDeleteComponent = useCallback(
    (compId: string) => {
      const cur = floorplanRef.current;
      if (!cur.components.some((c) => c.id === compId)) return;
      const nextDoc: FloorplanDocument = {
        ...cur,
        components: cur.components.filter((c) => c.id !== compId),
      };
      commitFloorplanDoc(nextDoc);
      setSelectedComponentId((sel) => (sel === compId ? null : sel));
      setOpenDrawer((d) => (d === 'inspector' ? null : d));
      pushToast('组件已从平面图移除', 'amber');
    },
    [commitFloorplanDoc, pushToast],
  );

  // Pro-Grade Desktop Keyboard Shortcuts (strictly guarded against inputs/textareas/selects)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target;
      const isEditingField =
        target instanceof HTMLInputElement ||
        target instanceof HTMLTextAreaElement ||
        target instanceof HTMLSelectElement ||
        (target instanceof HTMLElement && target.isContentEditable);

      if (e.key === 'Escape') {
        if (contextMenu) {
          e.preventDefault();
          setContextMenu(null);
          return;
        }
        if (spritePackModal.open) {
          e.preventDefault();
          setSpritePackModal({ open: false });
          return;
        }
        if (registerModal.open) {
          e.preventDefault();
          setRegisterModal({ open: false, worldPos: null });
          return;
        }
        if (whiteboardModal) {
          e.preventDefault();
          setWhiteboardModal(null);
          return;
        }
        if (openDrawer) {
          e.preventDefault();
          setOpenDrawer(null);
          return;
        }
        if (selectedComponentId) {
          e.preventDefault();
          setSelectedComponentId(null);
        }
        return;
      }

      if (isEditingField) return;

      const mod = e.ctrlKey || e.metaKey;
      const lower = e.key.toLowerCase();

      // Undo: Ctrl+Z / Cmd+Z
      if (mod && !e.shiftKey && lower === 'z') {
        e.preventDefault();
        handleUndo();
        return;
      }

      // Redo: Ctrl+Y / Cmd+Y or Ctrl+Shift+Z / Cmd+Shift+Z
      if (mod && (lower === 'y' || (e.shiftKey && lower === 'z'))) {
        e.preventDefault();
        handleRedo();
        return;
      }

      if (mod || e.altKey) return;

      // Rotate selected component +90°: R
      if (lower === 'r' && selectedComponentId) {
        e.preventDefault();
        handleRotateComponent(selectedComponentId);
        return;
      }

      // BUILD-mode shortcuts on selected component
      if (blueprintMode === 'build' && selectedComponentId) {
        if (e.key === 'Delete' || e.key === 'Backspace') {
          e.preventDefault();
          handleDeleteComponent(selectedComponentId);
          return;
        }

        if (
          e.key === 'ArrowUp' ||
          e.key === 'ArrowDown' ||
          e.key === 'ArrowLeft' ||
          e.key === 'ArrowRight'
        ) {
          const comp = floorplanRef.current.components.find((c) => c.id === selectedComponentId);
          if (!comp) return;
          e.preventDefault();
          const step = e.shiftKey ? 40 : 20;
          const dx = e.key === 'ArrowLeft' ? -step : e.key === 'ArrowRight' ? step : 0;
          const dy = e.key === 'ArrowUp' ? -step : e.key === 'ArrowDown' ? step : 0;
          handleUpdateComponent(comp.id, { x: comp.x + dx, y: comp.y + dy });
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [
    blueprintMode,
    contextMenu,
    handleDeleteComponent,
    handleRedo,
    handleRotateComponent,
    handleUndo,
    handleUpdateComponent,
    openDrawer,
    registerModal.open,
    selectedComponentId,
    spritePackModal.open,
    whiteboardModal,
  ]);

  // Close context menu on any outside pointerdown or scroll/resize
  useEffect(() => {
    if (!contextMenu) return;
    const dismiss = () => setContextMenu(null);
    window.addEventListener('pointerdown', dismiss);
    window.addEventListener('resize', dismiss);
    return () => {
      window.removeEventListener('pointerdown', dismiss);
      window.removeEventListener('resize', dismiss);
    };
  }, [contextMenu]);

  // Engine Interaction Handlers (100% compatible with khorad)
  const handleSwitchMode = (target: ConsoleMode) => {
    if (target === mode) return;
    if (target === 'demo') {
      loadDemoData();
      pushToast('已切换至交互式体验沙箱', 'cyan');
    } else {
      void connectLive(hubUrl, token, false);
    }
  };

  // Reusable REST sync helper for chat history & node states (especially when WS is blocked/offline)
  const syncLiveChatViaRest = useCallback(
    async (targetNodeIds?: string[]) => {
      if (modeRef.current !== 'live' || !tokenRef.current.trim()) return;
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const fetchedNodes = await client.listNodes();
        setNodes(fetchedNodes);
        const inactiveNodeIds = new Set(
          fetchedNodes
            .filter((n) => n.lifecycle_state !== 3 && n.lifecycle_state !== 4)
            .map((n) => n.node_id),
        );
        if (inactiveNodeIds.size > 0) {
          setActivePhaseByNode((prev) => {
            let changed = false;
            const next = { ...prev };
            for (const nid of inactiveNodeIds) {
              if (next[nid] !== undefined) {
                delete next[nid];
                changed = true;
              }
            }
            return changed ? next : prev;
          });
          setActiveTurnByNode((prev) => {
            let changed = false;
            const next = { ...prev };
            for (const nid of inactiveNodeIds) {
              if (next[nid] !== undefined) {
                delete next[nid];
                changed = true;
              }
            }
            return changed ? next : prev;
          });
          setMessages((prev) => {
            if (!prev.some((m) => m.streaming && m.node_id && inactiveNodeIds.has(m.node_id))) {
              return prev;
            }
            return prev.map((m) =>
              m.streaming && m.node_id && inactiveNodeIds.has(m.node_id)
                ? { ...m, streaming: false }
                : m,
            );
          });
        }
        const idsToFetch =
          targetNodeIds && targetNodeIds.length > 0
            ? targetNodeIds
            : fetchedNodes.map((n) => n.node_id);
        const perNodeResults = await Promise.all(
          idsToFetch.map(async (nodeId) => {
            try {
              const res = await client.listNodeRecords(nodeId, { limit: 35 });
              return { nodeId, records: res.records };
            } catch {
              return { nodeId, records: [] as NodeRecordItem[] };
            }
          }),
        );
        const hydrated: ChatMessage[] = [];
        const seenIds = new Set<string>();
        const triggerByNodeTurn = new Map<
          string,
          Array<{
            ts: number;
            from_id: string;
            trigger_kind: ChatMessage['trigger_kind'];
            trigger_label: string;
            trigger_excerpt: string;
          }>
        >();

        for (const { nodeId, records } of perNodeResults) {
          for (const rec of records) {
            if (rec.op !== 201) continue;
            const p = rec.payload;
            const fromRaw = String(p.from_id ?? 'operator');
            const targetRaw = String(p.target_node_id ?? nodeId);
            const contentRaw = String(p.content ?? '').trim();
            const turnId = typeof p.turn_id === 'string' ? p.turn_id : '';
            if (!contentRaw) continue;
            const parsed = parseIncomingOp201(fromRaw, contentRaw);
            if (turnId) {
              const key = `${targetRaw}:${turnId}`;
              const arr = triggerByNodeTurn.get(key) ?? [];
              arr.push({
                ts: rec.ts,
                from_id: parsed.effectiveFromId,
                trigger_kind: parsed.trigger_kind,
                trigger_label: parsed.trigger_label,
                trigger_excerpt: parsed.trigger_excerpt,
              });
              triggerByNodeTurn.set(key, arr);
            }
            const msgId = `hist_201_${rec.event_id}`;
            if (seenIds.has(msgId)) continue;
            seenIds.add(msgId);
            hydrated.push({
              id: msgId,
              turn_id: turnId || undefined,
              space_id: rec.space_id || 'sp_global',
              node_id: targetRaw,
              role: parsed.isSystemAction ? 'system' : 'user',
              from_id: parsed.effectiveFromId,
              target_node_id: targetRaw,
              trigger_kind: parsed.trigger_kind,
              trigger_label: parsed.trigger_label,
              content: parsed.displayContent,
              ts: rec.ts,
            });
          }
        }
        const findTriggerForReply = (nId: string, tId: string, replyTs: number) => {
          if (!tId) return undefined;
          const list = triggerByNodeTurn.get(`${nId}:${tId}`);
          if (!list || list.length === 0) return undefined;
          let best: (typeof list)[number] | undefined;
          let bestDiff = Infinity;
          for (const item of list) {
            const diff = Math.abs(replyTs - item.ts);
            if (diff <= 600 && diff < bestDiff) {
              best = item;
              bestDiff = diff;
            }
          }
          return best;
        };
        for (const { nodeId, records } of perNodeResults) {
          for (const rec of records) {
            if (rec.op === 204) {
              const p = rec.payload;
              const turnId = typeof p.turn_id === 'string' ? p.turn_id : '';
              const output = String(p.output ?? '').trim();
              if (!output) continue;
              const msgId = `hist_204_${rec.event_id}`;
              if (seenIds.has(msgId)) continue;
              seenIds.add(msgId);
              const trig = findTriggerForReply(nodeId, turnId, rec.ts);
              const rawPhases = Array.isArray(p.phases) ? p.phases : [];
              const phases = rawPhases
                .map((ph: unknown) => {
                  if (!ph || typeof ph !== 'object') return null;
                  const obj = ph as Record<string, unknown>;
                  const code = typeof obj.phase_code === 'number' ? obj.phase_code : 0;
                  const txt = String(obj.content ?? obj.text ?? '');
                  return txt ? { phase_code: code as PhaseCode, text: txt } : null;
                })
                .filter((x): x is { phase_code: PhaseCode; text: string } => x !== null);
              hydrated.push({
                id: msgId,
                turn_id: turnId || undefined,
                space_id: rec.space_id || 'sp_global',
                node_id: nodeId,
                role: 'assistant',
                from_id: trig?.from_id,
                trigger_label: trig?.trigger_label,
                trigger_excerpt: trig?.trigger_excerpt,
                content: output,
                phases,
                usage: p.usage && typeof p.usage === 'object' ? (p.usage as UsageStats) : undefined,
                ts: rec.ts,
              });
            } else if (rec.op === 403) {
              const p = rec.payload;
              const delta = String(p.delta ?? '').trim();
              const turnId = String(p.turn_id ?? '');
              const eventKind = typeof p.event_kind === 'number' ? p.event_kind : 0;
              if (!delta || (turnId !== 'mcp' && eventKind !== 1)) continue;
              const msgId = `hist_403_${rec.event_id}`;
              if (seenIds.has(msgId)) continue;
              seenIds.add(msgId);
              hydrated.push({
                id: msgId,
                space_id: rec.space_id || String(p.space_id ?? 'sp_global'),
                node_id: String(p.node_id ?? nodeId),
                role: 'assistant',
                trigger_kind: 'peer',
                trigger_label: '公开发言 (khora_speak)',
                content: delta,
                ts: rec.ts,
              });
            }
          }
        }
        if (hydrated.length > 0) {
          setMessages((prev) => {
            const existingIds = new Set(prev.map((m) => m.id));
            const additions = hydrated.filter((m) => {
              if (existingIds.has(m.id)) return false;
              if (m.role === 'user') {
                const dupLocalUser = prev.some(
                  (p) =>
                    p.role === 'user' &&
                    p.node_id === m.node_id &&
                    p.content.trim() === m.content.trim() &&
                    Math.abs(p.ts - m.ts) <= 15,
                );
                if (dupLocalUser) return false;
              }
              if (m.turn_id) {
                const dupTurn = prev.some(
                  (p) =>
                    p.role === m.role &&
                    p.node_id === m.node_id &&
                    p.turn_id === m.turn_id &&
                    Math.abs(p.ts - m.ts) <= 180,
                );
                if (dupTurn) return false;
              }
              return true;
            });
            if (additions.length === 0) return prev;
            // For HTTP-fallback sessions (no WS), pop newly arrived recent assistant replies right onto the 2D character!
            const nowSec = Math.floor(Date.now() / 1000);
            const freshReply = [...additions]
              .filter(
                (m) =>
                  m.role === 'assistant' &&
                  nowSec - m.ts <= 45 &&
                  m.content.trim().length > 0 &&
                  !/感官刺激|overlap_ratio|peer_online|khora_step_aside/i.test(m.content.slice(0, 140)),
              )
              .sort((a, b) => b.ts - a.ts)[0];
            if (freshReply) {
              const cleanReply = freshReply.content
                .replace(/<(think|thought|reasoning)>[\s\S]*?<\/\1>/gi, '')
                .replace(/^#+\s*/gm, '')
                .replace(/\*\*/g, '')
                .trim();
              if (cleanReply) {
                setThoughtBubbleSignal({
                  id: Date.now() + Math.random(),
                  nodeId: freshReply.node_id,
                  text: cleanReply.length > 420 ? `${cleanReply.slice(0, 420)}…` : cleanReply,
                  kind: 'speech',
                  streaming: false,
                  interactive: true,
                  durationMs: 18000,
                });
              }
            }
            const merged = [...prev, ...additions].sort((a, b) => a.ts - b.ts);
            return merged.slice(-150);
          });
        }
      } catch {
        // non-fatal poll
      }
    },
    [],
  );

  // Automatic REST fallback polling when WS is unavailable so chat & node state still stay live
  useEffect(() => {
    if (mode !== 'live' || wsConnected || !liveAuthed) return;
    const intervalMs = openDrawer === 'chat' ? 3500 : 12000;
    const timer = window.setInterval(() => {
      void syncLiveChatViaRest();
    }, intervalMs);
    return () => window.clearInterval(timer);
  }, [mode, wsConnected, liveAuthed, openDrawer, syncLiveChatViaRest]);

  const handleWakeNode = useCallback(
    async (nodeId: string) => {
      if (modeRef.current !== 'live') {
        setNodes((prev) =>
          prev.map((n) => (n.node_id === nodeId ? { ...n, lifecycle_state: 2, reason_code: 102 } : n)),
        );
        pushToast(`☀️ 已唤醒 ${nodeId}`, 'emerald');
        return;
      }
      try {
        const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
        const woken = await client.wakeNode(nodeId);
        setNodes((prev) => prev.map((n) => (n.node_id === nodeId ? woken : n)));
        pushToast(`☀️ 已唤醒 ${nodeId}，当前已就绪`, 'emerald');
        pushHudFeed(`[${nodeId}] ☀️ 已被人工唤醒进入就绪态`, 'emerald', 401);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : `唤醒 ${nodeId} 失败`, 'rose');
      }
    },
    [pushToast, pushHudFeed],
  );

  const handleWakeAllSleeping = useCallback(async () => {
    const sleeping = nodesRef.current.filter((n) => n.lifecycle_state === 5);
    if (sleeping.length === 0) {
      pushToast('当前没有处于休眠状态的员工', 'cyan');
      return;
    }
    if (modeRef.current !== 'live') {
      setNodes((prev) =>
        prev.map((n) => (n.lifecycle_state === 5 ? { ...n, lifecycle_state: 2, reason_code: 102 } : n)),
      );
      pushToast(`☀️ 已唤醒 ${sleeping.length} 位休眠员工`, 'emerald');
      return;
    }
    const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
    const results = await Promise.allSettled(sleeping.map((n) => client.wakeNode(n.node_id)));
    const wokenMap = new Map<string, NodeMeta>();
    for (const r of results) {
      if (r.status === 'fulfilled') wokenMap.set(r.value.node_id, r.value);
    }
    if (wokenMap.size > 0) {
      setNodes((prev) => prev.map((n) => wokenMap.get(n.node_id) ?? n));
      pushToast(`☀️ 已唤醒 ${wokenMap.size} 位休眠员工`, 'emerald');
      pushHudFeed(`[studio] ☀️ 已一键唤醒 ${wokenMap.size} 位休眠员工`, 'emerald', 401);
    } else {
      pushToast('唤醒休眠员工失败，请检查引擎连接', 'rose');
    }
  }, [pushToast, pushHudFeed]);

  const handleSendChat = (spaceId: string, nodeId: string, text: string) => {
    const trimmedCmd = text.trim();
    const newCmdMatch = trimmedCmd.match(/^\/(?:new|reset|clear)(?:\s+(.+))?$/i);
    if (newCmdMatch) {
      const explicitArg = newCmdMatch[1]?.trim();
      const isAutoRoute = !nodeId || nodeId === '__auto__';
      const targetNodeId = explicitArg || (isAutoRoute ? undefined : nodeId);
      const effectiveSpace = spaceId || 'sp_zero';
      pushHudFeed(
        `[/new] 开启新对话 · ${targetNodeId ?? '全部在线员工'} @ ${effectiveSpace}`,
        'emerald',
        407,
      );
      if (mode === 'live') {
        void (async () => {
          try {
            const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
            const res = await client.startNewSession(effectiveSpace, targetNodeId);
            const resetLabel = targetNodeId
              ? targetNodeId
              : res.reset_nodes.length > 0
                ? res.reset_nodes.join(', ')
                : effectiveSpace;
            pushToast(`✨ 已开启新对话（已重置 ${resetLabel} 的会话与上下文）`, 'emerald');
            setMessages((prev) => [
              ...prev,
              {
                id: `sys_new_${Date.now()}_${Math.random().toString(36).slice(2, 5)}`,
                space_id: effectiveSpace,
                node_id: targetNodeId ?? '__auto__',
                role: 'assistant',
                trigger_kind: 'system',
                trigger_label: '新对话分界线',
                content: `✨ 已开启新对话（已清空上下文历史并通知 ${resetLabel} 重置会话）`,
                ts: Math.floor(Date.now() / 1000),
              },
            ]);
          } catch (err) {
            pushToast(
              err instanceof Error ? `新开对话失败：${err.message}` : '新开对话失败，请检查引擎连接',
              'rose',
            );
          }
        })();
      } else {
        pushToast('✨ 已开启新对话（本地演示会话已重置）', 'emerald');
      }
      return;
    }

    const isAutoRoute = !nodeId || nodeId === '__auto__';
    if (isAutoRoute) {
      const userMsg: ChatMessage = {
        id: `u_${Date.now()}_${Math.random().toString(36).slice(2, 5)}`,
        space_id: spaceId,
        node_id: '__auto__',
        role: 'user',
        from_id: 'operator',
        trigger_kind: 'operator',
        trigger_label: '智能路由指令',
        content: text,
        ts: Math.floor(Date.now() / 1000),
      };
      setMessages((prev) => [...prev, userMsg]);
      pushHudFeed(`[operator → 🧠 JEV 自动路由] 下发指令 @ ${spaceId}`, 'cyan', 201);
      if (mode === 'live') {
        void (async () => {
          try {
            const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
            const ack = await client.sendClientInputHttp(spaceId, undefined, text);
            const routedNode = ack.node_id || 'agent';
            setSelectedNodeId(routedNode);
            setNodes((prev) =>
              prev.map((n) => (n.node_id === routedNode ? { ...n, lifecycle_state: 3, reason_code: 102 } : n)),
            );
            pushToast(
              `🧠 引擎已智能路由至 ${routedNode}${ack.turn_id ? ` (${ack.turn_id})` : ''}`,
              'cyan',
            );
            window.setTimeout(() => void syncLiveChatViaRest([routedNode]), 2500);
          } catch (err) {
            pushToast(
              err instanceof Error ? `智能路由失败：${err.message}` : '智能路由失败，请检查引擎连接与在线节点',
              'rose',
            );
          }
        })();
      }
      return;
    }
    // Strictly intercept commands targeting Offline or Sleeping nodes
    const targetNode = nodesRef.current.find((n) => n.node_id === nodeId);
    const targetName = targetNode
      ? avatarBindingsRef.current[nodeId]?.display_name ||
        getNodeDisplayProfile(nodeId, targetNode.core_payload.essence).shortName
      : nodeId;
    if (targetNode?.lifecycle_state === 1) {
      pushToast(`⚫ ${targetName} 已离线，指令已拦截（请先在对应机器拉起守护进程）`, 'amber');
      return;
    }
    if (targetNode?.lifecycle_state === 5) {
      pushToast(`💤 ${targetName} 处于休眠状态，指令已拦截，请先点击「☀️ 唤醒」`, 'amber');
      return;
    }
    // Immediate visual feedback directly on the 2D character
    setThoughtBubbleSignal({
      id: Date.now() + Math.random(),
      nodeId,
      text: '💭 收到，正在想怎么回你…',
      kind: 'thought',
      durationMs: 22000,
    });
    const userMsg: ChatMessage = {
      id: `u_${Date.now()}_${Math.random().toString(36).slice(2, 5)}`,
      space_id: spaceId,
      node_id: nodeId,
      role: 'user',
      from_id: 'operator',
      target_node_id: nodeId,
      trigger_kind: 'operator',
      trigger_label: '你的指令',
      content: text,
      ts: Math.floor(Date.now() / 1000),
    };
    setMessages((prev) => [...prev, userMsg]);
    pushHudFeed(`[operator → ${nodeId}] 下发指令 @ ${spaceId}`, 'cyan', 201);

    if (mode === 'live') {
      const seq = wsRef.current.sendClientInput(spaceId, nodeId, text);
      if (seq === null) {
        // Automatic HTTP REST fallback when WS is disconnected (e.g. proxy/VPN environments)
        void (async () => {
          try {
            const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
            const ack = await client.sendClientInputHttp(spaceId, nodeId, text);
            setNodes((prev) =>
              prev.map((n) => (n.node_id === nodeId ? { ...n, lifecycle_state: 3, reason_code: 102 } : n)),
            );
            pushToast(
              `已通过 HTTP 通道派发给 ${nodeId}${ack.turn_id ? ` (${ack.turn_id})` : ''}，正在同步回复…`,
              'cyan',
            );
            window.setTimeout(() => void syncLiveChatViaRest([nodeId]), 2500);
          } catch (err) {
            pushToast(
              err instanceof Error ? `发送失败：${err.message}` : 'HTTP 发送失败，请检查引擎连接与节点在线状态',
              'rose',
            );
          }
        })();
      }
      return;
    }

    const node = nodes.find((n) => n.node_id === nodeId);
    if (!node) return;
    const reqSeq = demoRecordSeqRef.current++;
    appendNodeRecord(nodeId, {
      seq_id: reqSeq,
      event_id: `demo_201_${reqSeq}`,
      space_id: spaceId,
      actor_id: nodeId,
      op: 201,
      payload: {
        target_node_id: nodeId,
        from_id: 'operator',
        content: text,
      },
      ts: userMsg.ts,
    });
    if (node.lifecycle_state === 1 || node.lifecycle_state === 4 || node.lifecycle_state === 6) {
      const errCode = node.lifecycle_state === 6 ? 3001 : 3002;
      handleIncomingEnvelope(simRef.current.nextEnvelope(999, { err_code: errCode }));
      return;
    }

    simRef.current.simulateTurn({
      spaceId,
      node,
      prompt: text,
      flows,
      allNodes: nodes,
      onEnvelope: handleIncomingEnvelope,
      onHandoff: (fromId, toId, spId) => {
        const hoSeq = demoRecordSeqRef.current++;
        appendNodeRecord(toId, {
          seq_id: hoSeq,
          event_id: `demo_201_handoff_${hoSeq}`,
          space_id: spId,
          actor_id: toId,
          op: 201,
          payload: {
            target_node_id: toId,
            from_id: fromId,
            content: `[FlowEdge 自动接力] 收到上游 ${fromId} 结论并自动唤醒复核。`,
          },
          ts: Math.floor(Date.now() / 1000),
        });
        triggerHandoffBeam(fromId, toId, spId);
      },
      onHandoffComplete: (fromId, toId, spId, promptText) => {
        const nowSec = Math.floor(Date.now() / 1000);
        setNodeRelationsMap((prev) => {
          const next = { ...prev };
          const pairs: Array<[string, string]> = [
            [toId, fromId],
            [fromId, toId],
          ];
          for (const [srcId, tgtId] of pairs) {
            const srcNode = nodes.find((n) => n.node_id === srcId);
            if (srcNode && (srcNode.feature_flags & (1 << 1)) === 0) continue;
            const list = next[srcId] ?? [];
            const existing = list.find((r) => r.target_node_id === tgtId) ?? null;
            const reflected = buildDemoReflectionNote(srcId, tgtId, existing, promptText);
            const updatedRel: RelationImpression = {
              source_node_id: srcId,
              target_node_id: tgtId,
              affinity: reflected.affinity,
              note: reflected.note,
              updated_at: nowSec,
            };
            next[srcId] = [...list.filter((r) => r.target_node_id !== tgtId), updatedRel];
          }
          return next;
        });
        const reflSeq = demoRecordSeqRef.current++;
        appendNodeRecord(toId, {
          seq_id: reflSeq,
          event_id: `demo_reflect_${reflSeq}`,
          space_id: spId,
          actor_id: toId,
          op: 105,
          payload: {
            world_rule: 'relation_reflection',
            source_node_id: toId,
            target_node_id: fromId,
            note: `接力协作完成，已按世界规则自动总结对 ${fromId} 的合作印象`,
          },
          ts: nowSec,
        });
        pushHudFeed(
          `[world-rule] 接力完成 · ${toId} 与 ${fromId} 按世界规则自动总结合作印象`,
          'emerald',
          105,
          nowSec,
        );
      },
    });
  };

  const handlePinWhiteboardNote = async (e: React.FormEvent) => {
    e.preventDefault();
    const summary = whiteboardInput.trim();
    if (!summary) return;
    setWhiteboardSubmitting(true);
    const now = Math.floor(Date.now() / 1000);
    try {
      if (mode === 'live') {
        const seq = wsRef.current.sendMemWrite({
          mem_scope: 2,
          summary,
          entity_ids: ['whiteboard', 'studio'],
          source_event_ids: [],
          importance: 0.9,
        });
        if (seq === null) {
          pushToast('WebSocket 未连接，无法写入全局共享记忆 (op=303)', 'rose');
          return;
        }
        // Optimistic preview card until op=304 triggers live refresh
        const tempCard: MemoryCard = {
          card_id: `mc_wb_${Date.now().toString(36)}`,
          mem_scope: 2,
          owner_id: 'mem_global',
          mem_tier: 0,
          pinned: true,
          summary,
          entity_ids: ['whiteboard', 'studio'],
          source_event_ids: [],
          importance: 0.9,
          heat_score: 0.95,
          recall_count: 1,
          created_at: now,
          last_recalled_at: now,
        };
        setMemoryCards((prev) => [tempCard, ...prev]);
        setWhiteboardInput('');
        pushHudFeed(`[whiteboard] 已钉选全局公告 (op=303 · mem_scope=2) · ${summary}`, 'cyan', 303, now);
        pushToast('已写入全局共享记忆 (op=303)', 'emerald');
        return;
      }

      const demoCard: MemoryCard = {
        card_id: `mc_global_${Date.now().toString(36)}`,
        mem_scope: 2,
        owner_id: 'mem_global',
        mem_tier: 0,
        pinned: true,
        summary,
        entity_ids: ['whiteboard', 'studio'],
        source_event_ids: [],
        importance: 0.9,
        heat_score: 0.96,
        recall_count: 1,
        created_at: now,
        last_recalled_at: now,
      };
      setMemoryCards((prev) => [demoCard, ...prev]);
      setWhiteboardInput('');
      pushHudFeed(`[whiteboard] 已钉选全局公告 (mem_scope=2) · ${summary}`, 'cyan', 303, now);
      pushToast('公告已钉选至全局共享记忆 (mem_scope=2)', 'emerald');
    } finally {
      setWhiteboardSubmitting(false);
    }
  };

  const handleResolveApproval = async (approvalId: string, decision: ApprovalDecision) => {
    const apr = approvals.find((a) => a.approval_id === approvalId);
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        await client.resolveApproval(approvalId, decision);
        setApprovals((prev) => prev.filter((a) => a.approval_id !== approvalId));
        pushHudFeed(`[guardrail] 审批 ${approvalId} 已决议 (${decision})`, 'emerald', 209);
        if (
          apr &&
          openDrawerRef.current === 'chat' &&
          activeNodeSubTabRef.current === 'records' &&
          selectedNodeIdRef.current === apr.node_id
        ) {
          void fetchNodeRecords(apr.node_id, { silent: true });
        }
      } catch (err) {
        if (err instanceof KhoraApiError && (err.errCode === 1003 || err.status === 404)) {
          const client = new KhoraRestClient(hubUrl, token);
          try {
            const fresh = await client.listApprovals();
            setApprovals(fresh);
          } catch {
            setApprovals((prev) => prev.filter((a) => a.approval_id !== approvalId));
          }
          pushToast('该审批已处理或已过期，已自动同步最新审批列表', 'amber');
        } else {
          pushToast(err instanceof Error ? err.message : '审批操作失败', 'rose');
        }
      }
      return;
    }
    setApprovals((prev) => prev.filter((a) => a.approval_id !== approvalId));
    if (apr) {
      const decSeq = demoRecordSeqRef.current++;
      appendNodeRecord(apr.node_id, {
        seq_id: decSeq,
        event_id: `demo_209_${decSeq}`,
        space_id: apr.space_id ?? null,
        actor_id: apr.node_id,
        op: 209,
        payload: {
          approval_id: approvalId,
          decision,
          node_id: apr.node_id,
          tool_id: apr.tool_id,
        },
        ts: Math.floor(Date.now() / 1000),
      });
      handleIncomingEnvelope(
        simRef.current.nextEnvelope(401, {
          node_id: apr.node_id,
          space_id: apr.space_id,
          prev_state: 4,
          next_state: 2,
          reason_code: 0,
          turn_id: apr.turn_id,
        }),
      );
      pushHudFeed(
        `[${apr.node_id}] ${decision === 0 ? '高危工具已被驳回' : '已放行工具调用'} · ${apr.tool_id}`,
        decision === 0 ? 'amber' : 'emerald',
        209,
      );
    }
  };

  const handlePatchNodeMeta = async (nodeId: string, patch: NodeMetaPatchPayload) => {
    const rc = patch.runtime_control;
    const effortEntry = rc ? lookupEntry(REASONING_EFFORT_DICT, rc.reasoning_effort) : null;
    const effortSuffix = effortEntry
      ? `${effortEntry.label} · ${effortEntry.shortLabel ?? effortEntry.code}`
      : '';
    const isRuntimeOnly =
      Boolean(rc) &&
      patch.core_payload === undefined &&
      patch.capability_note === undefined &&
      patch.feature_flags === undefined &&
      patch.allowed_tools === undefined &&
      patch.approval_required_tools === undefined &&
      patch.idle_sleep_sec === undefined &&
      patch.token_budget_daily === undefined &&
      patch.metric_rules === undefined;

    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const updated = await client.patchNodeMeta(nodeId, patch);
        setNodes((prev) => prev.map((n) => (n.node_id === nodeId ? updated : n)));
        if (isRuntimeOnly && rc && effortEntry) {
          pushHudFeed(
            `[meta] ${nodeId} 推理强度已热推更新：${effortSuffix}`,
            'violet',
            105,
          );
          pushToast(`${nodeId} 推理策略已热推（${effortSuffix} · v${updated.meta_version}）`, 'emerald');
        } else {
          pushHudFeed(`[${nodeId}] 全量 Meta 已保存并热推 · meta_v${updated.meta_version}`, 'emerald', 105);
          pushToast(`${nodeId} 全量 Meta 已热推 (v${updated.meta_version})`, 'emerald');
        }
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '热推节点配置失败', 'rose');
      }
      return;
    }

    let nextMetaVersion = 1;
    setNodes((prev) =>
      prev.map((n) => {
        if (n.node_id !== nodeId) return n;
        nextMetaVersion = n.meta_version + 1;
        return {
          ...n,
          meta_version: nextMetaVersion,
          feature_flags: patch.feature_flags ?? n.feature_flags,
          core_payload: patch.core_payload
            ? {
                essence: patch.core_payload.essence,
                samples: [...patch.core_payload.samples],
              }
            : n.core_payload,
          capability_note:
            patch.capability_note !== undefined ? patch.capability_note : n.capability_note,
          runtime_control: patch.runtime_control ?? n.runtime_control,
          metric_rules: patch.metric_rules
            ? patch.metric_rules.map((r) => ({ ...r }))
            : n.metric_rules,
          contract: {
            ...n.contract,
            allowed_tools: patch.allowed_tools
              ? [...patch.allowed_tools]
              : n.contract.allowed_tools,
            approval_required_tools: patch.approval_required_tools
              ? [...patch.approval_required_tools]
              : n.contract.approval_required_tools,
            idle_sleep_sec: patch.idle_sleep_sec ?? n.contract.idle_sleep_sec,
            token_budget_daily: patch.token_budget_daily ?? n.contract.token_budget_daily,
          },
        };
      }),
    );

    const recSeq = demoRecordSeqRef.current++;
    appendNodeRecord(nodeId, {
      seq_id: recSeq,
      event_id: `demo_105_${recSeq}`,
      space_id: null,
      actor_id: nodeId,
      op: 105,
      payload: {
        meta_version: nextMetaVersion,
        ...(patch.feature_flags !== undefined ? { feature_flags: patch.feature_flags } : {}),
        ...(patch.core_payload
          ? {
              essence: patch.core_payload.essence,
              samples_count: patch.core_payload.samples.length,
            }
          : {}),
        ...(patch.capability_note !== undefined ? { capability_note: patch.capability_note } : {}),
        ...(patch.allowed_tools !== undefined ? { allowed_tools: patch.allowed_tools } : {}),
        ...(patch.approval_required_tools !== undefined
          ? { approval_required_tools: patch.approval_required_tools }
          : {}),
        ...(patch.idle_sleep_sec !== undefined ? { idle_sleep_sec: patch.idle_sleep_sec } : {}),
        ...(patch.token_budget_daily !== undefined
          ? { token_budget_daily: patch.token_budget_daily }
          : {}),
        ...(patch.metric_rules !== undefined ? { metric_rules: patch.metric_rules } : {}),
        ...(rc ? { runtime_control: rc } : {}),
      },
      ts: Math.floor(Date.now() / 1000),
    });

    if (isRuntimeOnly && rc && effortEntry) {
      const extras = [
        rc.thinking_budget_tokens > 0 ? `预算 ${rc.thinking_budget_tokens}t` : '',
        rc.model_override ? `模型 ${rc.model_override}` : '',
        rc.cli_extra_args && rc.cli_extra_args.length > 0
          ? `CLI ${rc.cli_extra_args.join(' ')}`
          : '',
      ]
        .filter(Boolean)
        .join(' · ');
      pushHudFeed(
        `[meta] ${nodeId} 推理强度已热推更新：${effortSuffix}${extras ? ` (${extras})` : ''}`,
        'violet',
        105,
      );
      pushToast(`已热推 ${nodeId} 推理策略：${effortSuffix}`, 'emerald');
    } else {
      pushHudFeed(
        `[${nodeId}] 全量 Meta 已保存并触发 op=105 热推 (v${nextMetaVersion})`,
        'emerald',
        105,
      );
      pushToast(`已保存 ${nodeId} 全量 Meta (v${nextMetaVersion})`, 'emerald');
    }
  };

  const handleOffboardNode = async (
    nodeId: string,
    policy: OffboardMemPolicy,
    targetNodeId?: string,
  ) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const res = await client.offboardNode(nodeId, {
          offboard_mem_policy: policy,
          ...(targetNodeId ? { target_node_id: targetNodeId } : {}),
        });
        setNodes((prev) =>
          prev.map((n) =>
            n.node_id === nodeId
              ? { ...n, lifecycle_state: res.lifecycle_state, reason_code: res.reason_code }
              : n,
          ),
        );
        pushHudFeed(`[${nodeId}] 已执行离职注销 · 影响记忆 ${res.affected_cards} 张`, 'amber', 106);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '离职注销失败', 'rose');
      }
      return;
    }
    handleIncomingEnvelope(
      simRef.current.nextEnvelope(401, {
        node_id: nodeId,
        prev_state: 2,
        next_state: 6,
        reason_code: 501,
      }),
    );
    if (policy === 2) {
      setMemoryCards((prev) => prev.filter((c) => !(c.mem_scope === 0 && c.owner_id === nodeId)));
    } else if (policy === 0) {
      setMemoryCards((prev) =>
        prev.map((c) => (c.mem_scope === 0 && c.owner_id === nodeId ? { ...c, mem_tier: 2 } : c)),
      );
    }
  };

  const handlePatchCard = async (cardId: string, patch: MemCardPatchPayload) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const updated = await client.patchMemoryCard(cardId, patch);
        setMemoryCards((prev) => prev.map((c) => (c.card_id === cardId ? updated : c)));
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '更新记忆卡片失败', 'rose');
      }
      return;
    }
    setMemoryCards((prev) =>
      prev.map((c) =>
        c.card_id === cardId
          ? {
              ...c,
              mem_tier: patch.mem_tier ?? c.mem_tier,
              pinned: patch.pinned ?? c.pinned,
              heat_score: patch.mem_tier === 0 ? Math.max(c.heat_score, 0.85) : c.heat_score,
            }
          : c,
      ),
    );
    pushHudFeed(`[memory] 记忆卡片 ${cardId} 分层状态已更新`, 'violet', 305);
  };

  const handleDeleteCard = async (cardId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        await client.deleteMemoryCard(cardId);
        setMemoryCards((prev) => prev.filter((c) => c.card_id !== cardId));
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '删除记忆卡片失败', 'rose');
      }
      return;
    }
    setMemoryCards((prev) => prev.filter((c) => c.card_id !== cardId));
    pushHudFeed(`[memory] 已移除记忆卡片 ${cardId}`, 'amber', 305);
  };

  const handleProposeEvolution = async (nodeId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const liveTarget = nodes.find((n) => n.node_id === nodeId);
        // Pillar 1: Prefer real brain-driven self-reflection when the node is online & idle
        // so the agent itself distills lessons and calls khora_evolve_self (no string concatenation!).
        if (liveTarget && liveTarget.lifecycle_state === 2) {
          const refRes = await client.triggerNodeReflection(nodeId, 'manual_reflection');
          if (refRes.dispatched) {
            pushHudFeed(
              `[world-rule] 已唤醒 ${nodeId} 进入大脑自主反思与演化回合`,
              'emerald',
              105,
            );
            pushToast(
              `🧠 已唤醒 ${nodeId} 自主反思（完成后将自动调用 khora_evolve_self 写入成长记录）`,
              'emerald',
            );
            return;
          }
        }
        const created = await client.proposeEvolution(nodeId, true);
        setProposals((prev) => [created, ...prev]);
        if (created.status_code === 1) {
          const freshNodes = await client.listNodes();
          setNodes(freshNodes);
          pushHudFeed(
            `[world-rule] ${nodeId} 已按记忆自主成长并热推生效 (${created.proposal_id})`,
            'emerald',
            105,
          );
          pushToast(`🌍 ${nodeId} 已按记忆自主成长并热推生效，随时支持一键回滚`, 'emerald');
        } else {
          pushHudFeed(`[evolution] ${nodeId} 生成人设演化草案 ${created.proposal_id}`, 'violet', 105);
        }
      } catch (err) {
        pushToast(
          err instanceof Error ? err.message : '自主成长触发失败（请确认已开启「记忆自主成长」世界规则）',
          'rose',
        );
      }
      return;
    }
    const target = nodes.find((n) => n.node_id === nodeId);
    if (!target || (target.feature_flags & (1 << 2)) === 0) {
      pushToast('权限不足 (2001)：请先为该节点启用「记忆自主成长」世界规则 (Bit 2)', 'rose');
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    const prevEssence = target.core_payload.essence;
    const growthAddons = [
      '已融合热区私有记忆共识，交付前自动核验最小改动集与边界异常。',
      '已沉淀近期协作经验，接力交接时优先附带可复现验证命令与风险摘要。',
      '已提炼高频复盘规律，优先保证协议契约严格对齐与零回归交付。',
    ];
    const addon = growthAddons[proposals.length % growthAddons.length];
    const baseEssence = prevEssence.replace(/（已(?:融合|沉淀|提炼)[^）]*）$/u, '');
    const proposedEssence = `${baseEssence}（${addon}）`;
    const ep: EvolutionProposal = {
      proposal_id: `ep_${Date.now().toString(36)}`,
      node_id: nodeId,
      proposed_essence: proposedEssence,
      previous_essence: prevEssence,
      source_card_ids: memoryCards
        .filter((c) => (c.mem_scope === 0 && c.owner_id === nodeId) || c.mem_tier === 0)
        .slice(0, 3)
        .map((c) => c.card_id),
      status_code: 1,
      created_at: nowSec,
    };
    setProposals((prev) => [ep, ...prev]);
    setNodes((prev) =>
      prev.map((n) =>
        n.node_id === nodeId
          ? {
              ...n,
              meta_version: n.meta_version + 1,
              core_payload: { ...n.core_payload, essence: proposedEssence },
            }
          : n,
      ),
    );
    const evoSeq = demoRecordSeqRef.current++;
    appendNodeRecord(nodeId, {
      seq_id: evoSeq,
      event_id: `demo_105_evo_${evoSeq}`,
      space_id: null,
      actor_id: nodeId,
      op: 105,
      payload: {
        world_rule: 'autonomous_evolution',
        proposal_id: ep.proposal_id,
        meta_version: target.meta_version + 1,
        proposed_essence: proposedEssence,
        previous_essence: prevEssence,
      },
      ts: nowSec,
    });
    pushHudFeed(
      `[world-rule] ${nodeId} 按热区记忆自主成长并热推生效 (${ep.proposal_id} · op=105)`,
      'emerald',
      105,
      nowSec,
    );
    pushToast(`🌍 ${nodeId} 已按记忆自主成长并热推生效 (v${target.meta_version + 1})`, 'emerald');
  };

  const handleRollbackProposal = async (proposalId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const updated = await client.rollbackEvolutionProposal(proposalId);
        setProposals((prev) => prev.map((p) => (p.proposal_id === proposalId ? updated : p)));
        const freshNodes = await client.listNodes();
        setNodes(freshNodes);
        pushHudFeed(
          `[world-rule] 已回滚 ${updated.node_id} 成长记录 ${proposalId} 并热推 op=105`,
          'amber',
          105,
        );
        pushToast(`↩ 已回滚 ${updated.node_id} 至上一版内核并热推生效`, 'amber');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '回滚成长记录失败', 'rose');
      }
      return;
    }
    const target = proposals.find((p) => p.proposal_id === proposalId);
    if (!target || !target.previous_essence) {
      pushToast('该记录无上一版内核快照，无法回滚', 'amber');
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    const restoredEssence = target.previous_essence;
    setProposals((prev) =>
      prev.map((p) => (p.proposal_id === proposalId ? { ...p, status_code: 2 } : p)),
    );
    setNodes((prev) =>
      prev.map((n) =>
        n.node_id === target.node_id
          ? {
              ...n,
              meta_version: n.meta_version + 1,
              core_payload: { ...n.core_payload, essence: restoredEssence },
            }
          : n,
      ),
    );
    const rbSeq = demoRecordSeqRef.current++;
    appendNodeRecord(target.node_id, {
      seq_id: rbSeq,
      event_id: `demo_105_rb_${rbSeq}`,
      space_id: null,
      actor_id: target.node_id,
      op: 105,
      payload: {
        world_rule: 'evolution_rollback',
        proposal_id: proposalId,
        restored_essence: restoredEssence,
      },
      ts: nowSec,
    });
    pushHudFeed(
      `[world-rule] 已回滚 ${target.node_id} 成长记录 ${proposalId} · 恢复上一版内核 (op=105)`,
      'amber',
      105,
      nowSec,
    );
    pushToast(`↩ 已回滚 ${target.node_id} 至上一版内核并热推生效`, 'amber');
  };

  const handleDeleteProposal = async (proposalId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        await client.deleteProposal(proposalId);
        setProposals((prev) => prev.filter((p) => p.proposal_id !== proposalId));
        pushHudFeed(`[world-rule] 已删除记忆自主成长记录 ${proposalId}`, 'amber', 105);
        pushToast(`已删除成长记录 ${proposalId}`, 'amber');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '删除成长记录失败', 'rose');
      }
      return;
    }
    setProposals((prev) => prev.filter((p) => p.proposal_id !== proposalId));
    pushToast(`已删除成长记录 ${proposalId}`, 'amber');
  };

  const handleResolveProposal = async (proposalId: string, decision: 0 | 1) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const updated = await client.resolveProposal(proposalId, decision);
        setProposals((prev) => prev.map((p) => (p.proposal_id === proposalId ? updated : p)));
        if (decision === 1) {
          const freshNodes = await client.listNodes();
          setNodes(freshNodes);
        }
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '处理演化提案失败', 'rose');
      }
      return;
    }
    const target = proposals.find((p) => p.proposal_id === proposalId);
    setProposals((prev) =>
      prev.map((p) =>
        p.proposal_id === proposalId ? { ...p, status_code: decision === 1 ? 1 : 2 } : p,
      ),
    );
    if (decision === 1 && target) {
      setNodes((prev) =>
        prev.map((n) =>
          n.node_id === target.node_id
            ? {
                ...n,
                meta_version: n.meta_version + 1,
                core_payload: { ...n.core_payload, essence: target.proposed_essence },
              }
            : n,
        ),
      );
      pushHudFeed(`[evolution] 批准 ${proposalId} · 已热推新内核至 ${target.node_id}`, 'emerald', 105);
    }
  };

  const handleCreateFlow = async (edge: FlowEdge) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const saved = await client.createFlow(edge);
        setFlows((prev) => [...prev.filter((f) => f.flow_id !== saved.flow_id), saved]);
        pushHudFeed(`[flow] 新建接力总线 ${saved.from_node_id} → ${saved.to_node_id}`, 'cyan', 900);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '创建接力规则失败', 'rose');
      }
      return;
    }
    setFlows((prev) => [...prev, edge]);
    pushHudFeed(`[flow] 新建接力总线 ${edge.from_node_id} → ${edge.to_node_id}`, 'cyan', 900);
  };

  const handleDeleteFlow = async (flowId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        await client.deleteFlow(flowId);
        setFlows((prev) => prev.filter((f) => f.flow_id !== flowId));
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '删除接力规则失败', 'rose');
      }
      return;
    }
    setFlows((prev) => prev.filter((f) => f.flow_id !== flowId));
    pushHudFeed(`[flow] 移除接力规则 ${flowId}`, 'amber', 900);
  };

  const handleDisconnectLive = useCallback(() => {
    wsRef.current.disconnect();
    setWsConnected(false);
    setLiveAuthed(false);
    setToken('');
    setAuthGateToken('');
    setAuthGateError(null);
    localStorage.removeItem(LS_TOKEN);
    setNodes([]);
    setSpaces([]);
    setMessages([]);
    setHudFeed([]);
    setOpenDrawer(null);
    pushToast('已清空令牌并断开引擎连接', 'amber');
  }, [pushToast]);

  const handleSaveConnection = async (nextUrl: string, nextToken: string) => {
    const normalized = normalizeBaseUrl(nextUrl);
    setHubUrl(normalized);
    setToken(nextToken);
    localStorage.setItem(LS_HUB_URL, normalized);
    localStorage.setItem(LS_TOKEN, nextToken);
    await connectLive(normalized, nextToken, false);
  };

  const handleSaveNodeSecurity = async (nodeId: string, policy: SecurityPolicy) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const saved = await client.putNodeSecurity(nodeId, policy);
        setNodeSecurityMap((prev) => ({ ...prev, [nodeId]: saved }));
        pushToast(`已热推 ${nodeId} 安全分级 (tier=${saved.tier})`, 'emerald');
        pushHudFeed(`[${nodeId}] 安全分级已更新并热推 op=105 (tier=${saved.tier})`, 'cyan', 105);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '保存安全分级失败', 'rose');
      }
      return;
    }
    setNodeSecurityMap((prev) => ({ ...prev, [nodeId]: policy }));
    pushToast(`已更新 ${nodeId} 安全分级 (沙箱)`, 'emerald');
  };

  const handleSaveNodePricing = async (nodeId: string, pricing: NodePricing) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const saved = await client.putNodePricing(nodeId, pricing);
        setNodePricingMap((prev) => ({ ...prev, [nodeId]: saved }));
        pushToast(`已保存 ${nodeId} 分时定价表`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '保存定价表失败', 'rose');
      }
      return;
    }
    setNodePricingMap((prev) => ({ ...prev, [nodeId]: pricing }));
    pushToast(`已保存 ${nodeId} 分时定价表 (沙箱)`, 'emerald');
  };

  const handleCreateSchedule = async (body: CreateScheduledTaskBody) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const created = await client.createScheduledTask(body);
        setScheduledTasks((prev) => [...prev, created]);
        pushToast(`已创建定时任务 (${created.owner_node_id})`, 'emerald');
        pushHudFeed(
          `[schedule] 新建排期 → ${created.owner_node_id} (${created.space_id})`,
          'amber',
          900,
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '创建定时任务失败', 'rose');
      }
      return;
    }
    const nowTs = Math.floor(Date.now() / 1000);
    const localTask: ScheduledTask = {
      task_id: `sched_demo_${Date.now().toString(36)}`,
      space_id: body.space_id,
      owner_node_id: body.owner_node_id,
      created_by: 'operator',
      content: body.content,
      start_at_ts: body.start_at_ts ?? nowTs + (body.delay_sec ?? 60),
      repeat_interval_sec: body.repeat_interval_sec,
      enabled: true,
      last_run_ts: null,
      created_at: nowTs,
    };
    setScheduledTasks((prev) => [...prev, localTask]);
    pushToast(`已创建定时任务 (${localTask.owner_node_id})`, 'emerald');
  };

  const handlePatchSchedule = async (taskId: string, body: PatchScheduledTaskBody) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const updated = await client.patchScheduledTask(taskId, body);
        setScheduledTasks((prev) => prev.map((t) => (t.task_id === taskId ? updated : t)));
        const isToggleOnly =
          typeof body.enabled === 'boolean' &&
          body.content === undefined &&
          body.start_at_ts === undefined &&
          body.delay_sec === undefined &&
          body.repeat_interval_sec === undefined &&
          body.owner_node_id === undefined;
        pushToast(
          isToggleOnly
            ? updated.enabled
              ? '定时任务已启用'
              : '定时任务已暂停'
            : '定时任务已更新',
          'cyan',
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '更新定时任务失败', 'rose');
      }
      return;
    }
    setScheduledTasks((prev) =>
      prev.map((t) => (t.task_id === taskId ? { ...t, ...body } : t)),
    );
  };

  const handleCancelSchedule = async (taskId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        await client.cancelScheduledTask(taskId);
        setScheduledTasks((prev) => prev.filter((t) => t.task_id !== taskId));
        pushToast('已取消定时任务', 'amber');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '取消定时任务失败', 'rose');
      }
      return;
    }
    setScheduledTasks((prev) => prev.filter((t) => t.task_id !== taskId));
  };

  const handlePlanGoal = async (goalId: string) => {
    if (mode !== 'live') return;
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const res = await client.planGoal(goalId);
      pushToast(`🧠 已派发 ${res.planner_node_id} 自动拆解目标 DAG`, 'emerald');
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '自动拆解 DAG 失败', 'rose');
    }
  };

  const handlePatchSubtask = async (subtaskId: string, patch: PatchSubtaskBody) => {
    if (mode !== 'live') {
      pushToast('请先连接云端引擎后进行改派或更新进度', 'amber');
      return;
    }
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const updated = await client.patchSubtask(subtaskId, patch);
      setGoals((prev) =>
        prev.map((bundle) => ({
          ...bundle,
          subtasks: bundle.subtasks.map((s) => (s.subtask_id === subtaskId ? updated : s)),
        })),
      );
      if (patch.progress_pct !== undefined || patch.stage_note !== undefined) {
        void reloadWorldObjectsAndSkills();
      }
      if (patch.reset_to_ready) {
        pushToast(
          `🔄 已重排子任务 ${subtaskId}${updated.owner_node_id ? ` → ${updated.owner_node_id}` : '（等待自组织认领）'}`,
          'emerald',
        );
      } else if (patch.owner_node_id !== undefined) {
        pushToast(
          `🧭 已改派 ${subtaskId} → ${updated.owner_node_id || '自动自组织认领'}`,
          'emerald',
        );
      } else {
        pushToast(`✅ 已更新子任务 ${subtaskId}`, 'emerald');
      }
      void handleRefreshGoals();
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '更新子任务失败', 'rose');
    }
  };

  // Auto-sync Kanban board every 15s while open & visible in live mode (WS Op 406 already pushes deltas).
  useEffect(() => {
    if (workspaceView !== 'kanban' || mode !== 'live') return;
    const timer = window.setInterval(() => {
      if (document.hidden) return;
      void handleRefreshGoals();
      void reloadWorldObjectsAndSkills(undefined, 'world.subtask_progress');
    }, 15000);
    return () => window.clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspaceView, mode]);

  const handleCreateRecurringGoal = async (input: {
    space_id: string;
    objective: string;
    acceptance_criteria?: string;
    repeat_interval_sec: number;
    owner_node_id?: string;
  }) => {
    await handleCreateSchedule({
      space_id: input.space_id,
      owner_node_id: input.owner_node_id || nodes[0]?.node_id || 'auto',
      content: JSON.stringify({
        kind: 'recurring_goal',
        objective: input.objective,
        acceptance_criteria: input.acceptance_criteria,
        auto_plan: true,
      }),
      delay_sec: input.repeat_interval_sec,
      repeat_interval_sec: input.repeat_interval_sec,
    });
  };

  const handleRefreshGoals = async () => {
    if (mode !== 'live') {
      pushToast('沙箱目标看板已同步', 'cyan');
      return;
    }
    try {
      const client = new KhoraRestClient(hubUrl, token);
      const [rawGoals, latestCards] = await Promise.all([
        client.listGoals(),
        client.listMemoryCards({ includeCold: true }),
      ]);
      const details = await Promise.all(rawGoals.map((g) => client.getGoalDetail(g.goal_id)));
      setGoals(details);
      setMemoryCards(latestCards);
    } catch (err) {
      pushToast(err instanceof Error ? err.message : '刷新目标看板失败', 'rose');
    }
  };

  const handleCreateGoal = async (body: CreateGoalBody) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const created = await client.createGoal(body);
        setGoals((prev) => [...prev, { goal: created, subtasks: [] }]);
        pushToast(`已创建目标：${created.goal_id}`, 'emerald');
        pushHudFeed(`[goal] 新建目标 ${created.goal_id} (${created.space_id})`, 'cyan', 900);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '创建目标失败', 'rose');
      }
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    const demoGoalId = body.goal_id || `goal_demo_${Date.now().toString(36)}`;
    setGoals((prev) => [
      ...prev,
      {
        goal: {
          goal_id: demoGoalId,
          space_id: body.space_id,
          created_by: 'operator',
          objective: body.objective,
          acceptance_criteria: body.acceptance_criteria ?? null,
          status: 0,
          max_retries: body.max_retries ?? 2,
          distilled_card_id: null,
          created_at: nowSec,
          updated_at: nowSec,
        },
        subtasks: [],
      },
    ]);
    pushToast(`已创建目标：${demoGoalId} (沙箱)`, 'emerald');
  };

  const handleLaunchUnattendedMission = async (input: {
    goal: CreateGoalBody;
    initialSubtask?: CreateSubtaskBody;
    autoPlan?: boolean;
  }) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        if (worldGuardrails?.autonomy_paused) {
          const resumed = await client.setAutonomyPaused(false);
          setWorldGuardrails(resumed);
        }
        const created = await client.createGoal(input.goal);
        if (input.autoPlan) {
          const planned = await client.planGoal(created.goal_id);
          pushToast(
            `🧠 一句话目标已派发 Planner (${planned.planner_node_id}) 自动拆解 DAG`,
            'emerald',
          );
        } else if (input.initialSubtask) {
          await client.createGoalSubtask(created.goal_id, input.initialSubtask);
        }
        const detail = await client.getGoalDetail(created.goal_id);
        setGoals((prev) => [detail, ...prev.filter((g) => g.goal.goal_id !== created.goal_id)]);
        pushToast(`🎯 已启动无人值守目标：${created.objective.slice(0, 28)}`, 'emerald');
        pushHudFeed(`[unattended] 无人值守目标已下发：${created.objective.slice(0, 40)}`, 'cyan', 900);
        void handleRefreshWorldDigest(24);
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '启动无人值守目标失败', 'rose');
      }
      return;
    }
    await handleCreateGoal(input.goal);
  };

  const handleAddSubtask = async (goalId: string, body: CreateSubtaskBody) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        await client.createGoalSubtask(goalId, body);
        const detail = await client.getGoalDetail(goalId);
        setGoals((prev) => prev.map((g) => (g.goal.goal_id === goalId ? detail : g)));
        pushToast(`已追加子任务并触发 DAG 调度 (${goalId})`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '追加子任务失败', 'rose');
      }
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    setGoals((prev) =>
      prev.map((bundle) => {
        if (bundle.goal.goal_id !== goalId) return bundle;
        const deps = body.depends_on ?? [];
        const depsDone = deps.every(
          (d) => bundle.subtasks.find((s) => s.subtask_id === d)?.status === 4,
        );
        const st: SubtaskRecord = {
          subtask_id: body.subtask_id || `st_${Date.now().toString(36)}`,
          goal_id: goalId,
          space_id: bundle.goal.space_id,
          owner_node_id: body.owner_node_id ?? null,
          verifier_node_id: body.verifier_node_id ?? null,
          depends_on: deps,
          content: body.content,
          status: depsDone ? 2 : 0,
          retries: 0,
          max_retries: body.max_retries ?? bundle.goal.max_retries,
          active_turn_id: depsDone ? `t_demo_${Date.now().toString(36)}` : null,
          last_feedback: null,
          result_summary: null,
          created_at: nowSec,
          updated_at: nowSec,
        };
        return { ...bundle, subtasks: [...bundle.subtasks, st] };
      }),
    );
    pushToast(`已追加子任务 (沙箱)`, 'emerald');
  };

  const handleAdvanceGoal = async (goalId: string) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const detail = await client.advanceGoalBoard(goalId);
        setGoals((prev) => prev.map((g) => (g.goal.goal_id === goalId ? detail : g)));
        if (detail.goal.distilled_card_id) {
          const latestCards = await client.listMemoryCards({ includeCold: true });
          setMemoryCards(latestCards);
        }
        pushToast(`已推进目标调度：${goalId}`, 'cyan');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '推进目标调度失败', 'rose');
      }
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    let newlyDistilled: MemoryCard | null = null;
    setGoals((prev) =>
      prev.map((bundle) => {
        if (bundle.goal.goal_id !== goalId) return bundle;
        const nextSubtasks = bundle.subtasks.map((s) => ({ ...s }));
        const target = nextSubtasks.find((s) => s.status !== 4);
        if (target) {
          if (target.status === 0 || target.status === 1) {
            target.status = 2;
          } else if (target.status === 2 && target.verifier_node_id) {
            target.status = 3;
            target.result_summary = target.result_summary || 'demo_ready_for_review';
          } else {
            target.status = 4;
            target.last_feedback = target.verifier_node_id ? 'lgtm (沙箱验收通过)' : target.last_feedback;
            target.result_summary = target.result_summary || 'demo_done';
          }
          target.updated_at = nowSec;
        }
        // Unlock dependent subtasks whose deps are now Done
        for (const st of nextSubtasks) {
          if (
            st.status === 0 &&
            st.depends_on.every((d) => nextSubtasks.find((x) => x.subtask_id === d)?.status === 4)
          ) {
            st.status = 2;
            st.updated_at = nowSec;
          }
        }
        const allDone = nextSubtasks.length > 0 && nextSubtasks.every((s) => s.status === 4);
        let distilledId = bundle.goal.distilled_card_id ?? null;
        if (allDone && !distilledId) {
          distilledId = `c_distill_${Date.now().toString(36)}`;
          newlyDistilled = {
            card_id: distilledId,
            mem_scope: 1,
            owner_id: bundle.goal.space_id,
            mem_tier: 0,
            pinned: true,
            summary: `[goal:${bundle.goal.goal_id}] ${bundle.goal.objective}`,
            entity_ids: ['distilled', bundle.goal.goal_id],
            source_event_ids: nextSubtasks.map((s) => s.subtask_id),
            importance: 0.95,
            heat_score: 0.95,
            recall_count: 0,
            created_at: nowSec,
            last_recalled_at: nowSec,
          };
        }
        return {
          goal: {
            ...bundle.goal,
            status: allDone ? 2 : bundle.goal.status,
            distilled_card_id: distilledId,
            updated_at: nowSec,
          },
          subtasks: nextSubtasks,
        };
      }),
    );
    if (newlyDistilled) {
      const cardToAdd = newlyDistilled;
      setMemoryCards((prev) => [cardToAdd, ...prev]);
      pushToast(`目标 ${goalId} 已完成并自动沉淀置顶知识卡`, 'emerald');
    } else {
      pushToast(`已推进沙箱 DAG 一步 (${goalId})`, 'cyan');
    }
  };

  const handleDistillKnowledge = async (req: DistillMemoryReq) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const outcome = await client.distillKnowledge(req);
        const latestCards = await client.listMemoryCards({ includeCold: true });
        setMemoryCards(latestCards);
        if (outcome.created_card_ids.length > 0) {
          pushToast(
            `知识沉淀完成：新增 ${outcome.created_card_ids.length} 张置顶长期知识卡`,
            'emerald',
          );
          pushHudFeed(
            `[distill] 知识沉淀完成 +${outcome.created_card_ids.length} cards`,
            'violet',
            303,
          );
        } else {
          pushToast(
            outcome.skipped_existing > 0
              ? `已是最新（幂等跳过 ${outcome.skipped_existing} 组已沉淀卡片）`
              : '暂无满足高权高频条件（importance ≥ 0.85 且 recall ≥ 2 / pinned）的卡片组',
            'amber',
          );
        }
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '长期知识沉淀失败', 'rose');
      }
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    const id = `c_distill_demo_${Date.now().toString(36)}`;
    const demoCard: MemoryCard = {
      card_id: id,
      mem_scope: req.promote_global ? 2 : 1,
      owner_id: req.promote_global ? 'global' : (req.space_id || 'sp_team'),
      mem_tier: 0,
      pinned: true,
      summary: `[distilled] 跨轮高频经验已提炼并置顶 (${req.space_id || 'all_spaces'})`,
      entity_ids: ['distilled', 'architecture'],
      source_event_ids: memoryCards.slice(0, 2).map((c) => c.card_id),
      importance: 0.95,
      heat_score: 0.95,
      recall_count: 0,
      created_at: nowSec,
      last_recalled_at: nowSec,
    };
    setMemoryCards((prev) => [demoCard, ...prev]);
    pushToast(`知识沉淀完成（沙箱）：新增 ${id}`, 'emerald');
  };

  const handleUpsertRelation = async (
    nodeId: string,
    targetNodeId: string,
    body: RelationUpsertBody,
  ) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const saved = await client.upsertNodeRelation(nodeId, targetNodeId, body);
        setNodeRelationsMap((prev) => {
          const list = (prev[nodeId] ?? []).filter((r) => r.target_node_id !== targetNodeId);
          return { ...prev, [nodeId]: [...list, saved] };
        });
        pushToast(`已更新 ${nodeId} → ${targetNodeId} 关系印象`, 'emerald');
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '更新关系印象失败', 'rose');
      }
      return;
    }
    const saved: RelationImpression = {
      source_node_id: nodeId,
      target_node_id: targetNodeId,
      affinity: body.affinity,
      note: body.note,
      updated_at: Math.floor(Date.now() / 1000),
    };
    setNodeRelationsMap((prev) => {
      const list = (prev[nodeId] ?? []).filter((r) => r.target_node_id !== targetNodeId);
      return { ...prev, [nodeId]: [...list, saved] };
    });
    pushToast(`已更新 ${nodeId} → ${targetNodeId} 关系印象 (沙箱)`, 'emerald');
  };

  const handleReflectRelation = async (nodeId: string, targetNodeId: string) => {
    const sharedSpace = spaces.find(
      (sp) => sp.member_ids.includes(nodeId) && sp.member_ids.includes(targetNodeId),
    );
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        const res = await client.reflectNodeRelation(
          nodeId,
          targetNodeId,
          sharedSpace?.space_id,
        );
        setNodeRelationsMap((prev) => {
          const list = (prev[nodeId] ?? []).filter((r) => r.target_node_id !== targetNodeId);
          return { ...prev, [nodeId]: [...list, res.relation] };
        });
        pushHudFeed(
          `[world-rule] 引擎已通知 ${nodeId} 复盘与 ${targetNodeId} 的合作印象${res.dispatched ? '（已派发至在线节点）' : ''}`,
          'emerald',
          105,
        );
        pushToast(
          `🌍 已按世界规则触发 ${nodeId} → ${targetNodeId} 合作印象复盘`,
          'emerald',
        );
      } catch (err) {
        pushToast(
          err instanceof Error
            ? err.message
            : '触发合作复盘失败（请确认已开启「合作自动印象总结」世界规则）',
          'rose',
        );
      }
      return;
    }

    const sourceNode = nodes.find((n) => n.node_id === nodeId);
    if (sourceNode && (sourceNode.feature_flags & (1 << 1)) === 0) {
      pushToast('权限不足 (2001)：请先为该节点启用「合作自动印象总结」世界规则 (Bit 1)', 'rose');
      return;
    }
    const nowSec = Math.floor(Date.now() / 1000);
    const existing =
      (nodeRelationsMap[nodeId] ?? []).find((r) => r.target_node_id === targetNodeId) ?? null;
    const reflected = buildDemoReflectionNote(nodeId, targetNodeId, existing);
    const saved: RelationImpression = {
      source_node_id: nodeId,
      target_node_id: targetNodeId,
      affinity: reflected.affinity,
      note: reflected.note,
      updated_at: nowSec,
    };
    setNodeRelationsMap((prev) => {
      const list = (prev[nodeId] ?? []).filter((r) => r.target_node_id !== targetNodeId);
      return { ...prev, [nodeId]: [...list, saved] };
    });
    const reflSeq = demoRecordSeqRef.current++;
    appendNodeRecord(nodeId, {
      seq_id: reflSeq,
      event_id: `demo_reflect_${reflSeq}`,
      space_id: sharedSpace?.space_id ?? null,
      actor_id: nodeId,
      op: 105,
      payload: {
        world_rule: 'relation_reflection',
        source_node_id: nodeId,
        target_node_id: targetNodeId,
        affinity: saved.affinity,
        note: saved.note,
      },
      ts: nowSec,
    });
    pushHudFeed(
      `[world-rule] ${nodeId} 已完成对 ${targetNodeId} 的合作复盘 (${saved.affinity >= 0 ? '+' : ''}${saved.affinity.toFixed(2)})`,
      'emerald',
      105,
      nowSec,
    );
    pushToast(`🌍 ${nodeId} 已按世界规则自主更新对 ${targetNodeId} 的合作印象`, 'emerald');
  };

  const handleToggleSpaceMembership = async (spaceId: string, nodeId: string, join: boolean) => {
    if (mode === 'live') {
      try {
        const client = new KhoraRestClient(hubUrl, token);
        if (join) {
          await client.joinSpace(spaceId, nodeId);
        } else {
          await client.leaveSpace(spaceId, nodeId);
        }
        setSpaces((prev) =>
          prev.map((sp) => {
            if (sp.space_id !== spaceId) return sp;
            const nextMembers = join
              ? Array.from(new Set([...sp.member_ids, nodeId]))
              : sp.member_ids.filter((m) => m !== nodeId);
            return { ...sp, member_ids: nextMembers };
          }),
        );
      } catch (err) {
        pushToast(err instanceof Error ? err.message : '更新空间成员失败', 'rose');
      }
      return;
    }
    setSpaces((prev) =>
      prev.map((sp) => {
        if (sp.space_id !== spaceId) return sp;
        const nextMembers = join
          ? Array.from(new Set([...sp.member_ids, nodeId]))
          : sp.member_ids.filter((m) => m !== nodeId);
        return { ...sp, member_ids: nextMembers };
      }),
    );
  };

  // Employee Movement & Meeting Controls (Workstation <-> Meeting Room <-> Coffee Bar)
  const handleMoveEmployee = useCallback(
    (nodeId: string, kind: EmployeeLocationKind, targetCompId?: string) => {
      const curDoc = floorplanRef.current;
      if (kind === 'meeting') {
        const meeting =
          (targetCompId
            ? curDoc.components.find((c) => c.id === targetCompId && c.type === 'meeting_table')
            : undefined) ?? curDoc.components.find((c) => c.type === 'meeting_table');
        const shelterMeeting = shelterRef.current.rooms.find((r) => r.kind === 'meeting');
        if (!meeting && !shelterMeeting) {
          pushToast('当前尚未建造会议室或会议桌，请先在建造模式添加', 'amber');
          return;
        }
        setEmployeeLocations((prev) => ({
          ...prev,
          [nodeId]: {
            kind: 'meeting',
            targetCompId: shelterMeeting?.id ?? meeting?.id,
            label: '前往会议室',
          },
        }));
        pushHudFeed(`[studio] ${nodeId} 正在前往会议室`, 'cyan', 402);
        return;
      }

      if (kind === 'coffee') {
        const cafe =
          (targetCompId
            ? curDoc.components.find(
                (c) =>
                  c.id === targetCompId && (c.type === 'coffee_bar' || c.type === 'lounge_sofa'),
              )
            : undefined) ??
          curDoc.components.find((c) => c.type === 'coffee_bar') ??
          curDoc.components.find((c) => c.type === 'lounge_sofa');
        const shelterLounge = shelterRef.current.rooms.find((r) => r.kind === 'lounge');
        if (!cafe && !shelterLounge) {
          pushToast('当前尚未建造茶水休息室或咖啡吧台', 'amber');
          return;
        }
        setEmployeeLocations((prev) => ({
          ...prev,
          [nodeId]: {
            kind: 'coffee',
            targetCompId: shelterLounge?.id ?? cafe?.id,
            label: '去茶水间',
          },
        }));
        pushHudFeed(`[studio] ${nodeId} 前往茶水间小憩`, 'amber', 402);
        return;
      }

      if (kind === 'approval') {
        const approvalRoom = shelterRef.current.rooms.find((r) => r.kind === 'approval');
        setEmployeeLocations((prev) => ({
          ...prev,
          [nodeId]: {
            kind: 'approval',
            targetCompId: targetCompId ?? approvalRoom?.id,
            label: '等待安全审批',
          },
        }));
        pushHudFeed(`[studio] ${nodeId} 前往安全审批室`, 'amber', 404);
        return;
      }

      setEmployeeLocations((prev) => ({
        ...prev,
        [nodeId]: { kind: 'workstation', label: '返回工位' },
      }));
      pushHudFeed(`[studio] ${nodeId} 正在返回各自工位`, 'emerald', 402);
    },
    [pushHudFeed, pushToast],
  );

  // 2D Fallout-Shelter Direct Pick-Up & Drop into Any Room (`抓人拖房间`)
  const handleDropActorToRoom = useCallback(
    async (nodeId: string, room: ShelterRoom) => {
      const node = nodes.find((n) => n.node_id === nodeId);
      const profile = getNodeDisplayProfile(nodeId, node?.core_payload.essence);
      const displayName =
        avatarBindingsRef.current[nodeId]?.display_name || profile.shortName || nodeId;

      if (room.kind === 'meeting') {
        setEmployeeLocations((prev) => ({
          ...prev,
          [nodeId]: { kind: 'meeting', targetCompId: room.id, label: `前往${room.label}` },
        }));

        let recruitedSpaceId: string | null = null;
        const bindSpaceId = room.bind_space_id || 'sp_team';
        const targetSp = spaces.find(
          (s) => s.space_id === bindSpaceId && s.space_type === 1,
        );
        if (targetSp && !targetSp.member_ids.includes(nodeId)) {
          recruitedSpaceId = targetSp.space_id;
          if (mode === 'live') {
            try {
              const client = new KhoraRestClient(hubUrl, token);
              await client.joinSpace(targetSp.space_id, nodeId);
              setSpaces((prev) =>
                prev.map((sp) =>
                  sp.space_id === targetSp.space_id
                    ? { ...sp, member_ids: Array.from(new Set([...sp.member_ids, nodeId])) }
                    : sp,
                ),
              );
            } catch (err) {
              recruitedSpaceId = null;
              pushToast(err instanceof Error ? err.message : '自动加入协作方盒失败', 'amber');
            }
          } else {
            handleIncomingEnvelope(
              simRef.current.nextEnvelope(402, {
                space_id: targetSp.space_id,
                space_type: targetSp.space_type,
                node_id: nodeId,
                action: 1,
                member_count: targetSp.member_ids.length + 1,
              }),
            );
            if (node && node.lifecycle_state === 5) {
              handleIncomingEnvelope(
                simRef.current.nextEnvelope(401, {
                  node_id: nodeId,
                  space_id: targetSp.space_id,
                  prev_state: 5,
                  next_state: 2,
                  reason_code: 102,
                }),
              );
            }
          }
        }

        const extra = recruitedSpaceId ? ` · 已加入 ${recruitedSpaceId}` : '';
        pushHudFeed(`[studio] 已将 ${displayName} 提起放入 ${room.label}${extra}`, 'emerald', 402);
        pushToast(`已将 ${displayName} 放入 ${room.label}${extra}`, 'emerald');
        return;
      }

      if (room.kind === 'lounge') {
        setEmployeeLocations((prev) => ({
          ...prev,
          [nodeId]: { kind: 'coffee', targetCompId: room.id, label: `去${room.label}` },
        }));
        pushHudFeed(`[studio] 已将 ${displayName} 提起放入 ${room.label} 小憩`, 'amber', 402);
        pushToast(`☕ 已将 ${displayName} 放入 ${room.label}`, 'amber');
        return;
      }

      if (room.kind === 'bulletin') {
        // Move actor visually to the Mission Bulletin room AND claim/assign the top queued task!
        const curShelter = shelterRef.current;
        const nextShelter: ShelterDocument = {
          ...curShelter,
          homeRoomByNode: {
            ...curShelter.homeRoomByNode,
            [nodeId]: room.id,
          },
        };
        setShelter(nextShelter);
        void persistShelterDoc(nextShelter, false);
        setEmployeeLocations((prev) => ({
          ...prev,
          [nodeId]: { kind: 'workstation', label: `在${room.label}` },
        }));

        const allSubtasks = goals.flatMap((g) => g.subtasks);
        const targetSubtask =
          allSubtasks.find((s) => (s.status === 0 || s.status === 1) && s.owner_node_id !== nodeId) ??
          allSubtasks.find((s) => s.status === 0 || s.status === 1) ??
          allSubtasks.find((s) => s.status !== 4 && s.owner_node_id !== nodeId) ??
          null;
        if (targetSubtask) {
          await handlePatchSubtask(targetSubtask.subtask_id, { owner_node_id: nodeId });
          setThoughtBubbleSignal({
            id: Date.now() + Math.random(),
            nodeId,
            text: `📌 收到！已认领「${targetSubtask.content.slice(0, 12)}…」`,
            kind: 'speech',
            durationMs: 4200,
          });
          pushHudFeed(
            `[bulletin] 已将 ${displayName} 拖至展板 · 自动指派认领 ${targetSubtask.subtask_id}`,
            'emerald',
            406,
          );
          pushToast(`📌 已指派 ${displayName} 认领「${targetSubtask.content.slice(0, 22)}」`, 'emerald');
        } else {
          const unsplitGoal = goals.find((g) => g.goal.status === 0 && g.subtasks.length === 0);
          if (unsplitGoal) {
            await handlePlanGoal(unsplitGoal.goal.goal_id);
            pushToast(`📌 ${displayName} 已抵达展板并拆解待办目标`, 'cyan');
          } else {
            pushToast(`📌 已派 ${displayName} 前往任务公告展板待命`, 'cyan');
          }
        }
        return;
      }

      // Office, Lab, Server, or Approval -> persist room assignment in shelter.homeRoomByNode
      const curShelter = shelterRef.current;
      const nextShelter: ShelterDocument = {
        ...curShelter,
        homeRoomByNode: {
          ...curShelter.homeRoomByNode,
          [nodeId]: room.id,
        },
      };
      setShelter(nextShelter);
      void persistShelterDoc(nextShelter, false);
      setEmployeeLocations((prev) => ({
        ...prev,
        [nodeId]: { kind: 'workstation', label: `回到${room.label}` },
      }));

      if (room.kind === 'office' || room.kind === 'lab') {
        pushHudFeed(`[studio] 已将 ${displayName} 调岗至 ${room.label}`, 'cyan', 402);
        pushToast(`已将 ${displayName} 调岗至 ${room.label}`, 'cyan');
      } else {
        pushHudFeed(`[studio] 已派驻 ${displayName} 前往 ${room.label}`, 'cyan', 402);
        pushToast(`已派驻 ${displayName} 前往 ${room.label}`, 'cyan');
      }
    },
    [
      handleIncomingEnvelope,
      hubUrl,
      mode,
      nodes,
      persistShelterDoc,
      appendNodeRecord,
      fetchNodeRecords,
      pushHudFeed,
      pushToast,
      spaces,
      token,
    ],
  );

  // Clicking a Shelter Room opens its corresponding console drawer or triggers cafe refill
  const handleOpenRoomDrawer = useCallback(
    (kind: ShelterRoomKind, room: ShelterRoom) => {
      if (kind === 'server') {
        setOpenDrawer(null);
        setWorkspaceView('brain');
        if (modeRef.current === 'live') {
          void reloadWorldObjectsAndSkills();
        }
      } else if (kind === 'approval') {
        setOpenDrawer('guardrails');
      } else if (kind === 'meeting') {
        setOpenDrawer('flows');
      } else if (kind === 'bulletin') {
        setOpenDrawer(null);
        setWorkspaceView('kanban');
        if (modeRef.current === 'live') {
          void handleRefreshGoals();
        }
      } else if (kind === 'lounge') {
        const activeNodes = nodes.filter(
          (n) => n.lifecycle_state !== 6 && n.lifecycle_state !== 1,
        );
        if (activeNodes.length === 0) {
          pushHudFeed(`[cafe] ${room.label}已现磨浓缩 · 当前暂无活跃成员`, 'amber', 405);
          return;
        }
        for (const n of activeNodes) {
          const cur = n.metrics['m_01'] ?? 0.5;
          const next = Math.min(1, Number((cur + 0.15).toFixed(2)));
          void handleUpdateMetric(n.node_id, 'm_01', next);
        }
        pushHudFeed(
          `[cafe] ${room.label}续杯完成 · 为 ${activeNodes.length} 位活跃成员补充活力 m_01 (+15%)`,
          'emerald',
          405,
        );
        pushToast(`☕ 咖啡续杯！已为 ${activeNodes.length} 位成员补充活力 +15%`, 'emerald');
      }
    },
    [handleUpdateMetric, nodes, pushHudFeed, pushToast],
  );

  const handleContextMenuActor = useCallback(
    (nodeId: string, clientX: number, clientY: number) => {
      setSelectedNodeId(nodeId);
      setContextMenu({ kind: 'actor', nodeId, x: clientX, y: clientY });
    },
    [],
  );

  const handleGatherAllToMeeting = useCallback(
    (targetMeetingId?: string) => {
      if (relayReturnTimerRef.current !== null) {
        window.clearTimeout(relayReturnTimerRef.current);
        relayReturnTimerRef.current = null;
      }
      const curDoc = floorplanRef.current;
      const meeting =
        (targetMeetingId
          ? curDoc.components.find((c) => c.id === targetMeetingId && c.type === 'meeting_table')
          : undefined) ?? curDoc.components.find((c) => c.type === 'meeting_table');
      const shelterMeetingRoom = shelterRef.current.rooms.find((r) => r.kind === 'meeting');
      if (!meeting && !shelterMeetingRoom) {
        pushToast('当前尚未建造会议室或会议桌，请先在建造模式添加', 'amber');
        return;
      }

      const activeNodeIds = nodes
        .filter((n) => n.lifecycle_state !== 6)
        .map((n) => n.node_id);

      if (activeNodeIds.length === 0) {
        pushToast('当前没有可召集的在职员工', 'amber');
        return;
      }

      setEmployeeLocations((prev) => {
        const next: EmployeeLocationsMap = { ...prev };
        for (const nid of activeNodeIds) {
          next[nid] = {
            kind: 'meeting',
            targetCompId: shelterMeetingRoom?.id ?? meeting?.id,
            label: '前往会议室',
          };
        }
        return next;
      });
      pushHudFeed('[studio] 已召集全员前往会议室开会', 'cyan', 402);
      pushToast(`🗣️ 已召集 ${activeNodeIds.length} 位成员前往会议室`, 'cyan');
    },
    [nodes, pushHudFeed, pushToast],
  );

  const handleDismissMeeting = useCallback(() => {
    if (relayReturnTimerRef.current !== null) {
      window.clearTimeout(relayReturnTimerRef.current);
      relayReturnTimerRef.current = null;
    }
    setEmployeeLocations((prev) => {
      const next: EmployeeLocationsMap = { ...prev };
      for (const key of Object.keys(next)) {
        if (next[key]?.kind === 'meeting') {
          next[key] = { kind: 'workstation', label: '返回工位' };
        }
      }
      for (const comp of floorplanRef.current.components) {
        if (comp.type === 'workstation' && comp.bind_node_id) {
          const cur = next[comp.bind_node_id];
          if (cur && cur.kind !== 'workstation') {
            next[comp.bind_node_id] = { kind: 'workstation', label: '返回工位' };
          }
        }
      }
      return next;
    });
    pushHudFeed('[studio] 会议结束，全员正在返回各自工位', 'emerald', 402);
    pushToast('🪑 散会！全员正在步行返回各自工位', 'emerald');
  }, [pushHudFeed, pushToast]);

  // Demo autonomous collaboration triggers in bottom dock (Scenario A & Scenario B)
  const applyDemoScenarioReflections = (
    spaceId: string,
    topic: string,
    pairs: Array<[string, string]>,
  ) => {
    const nowSec = Math.floor(Date.now() / 1000);
    setNodeRelationsMap((prev) => {
      const next = { ...prev };
      for (const [srcId, tgtId] of pairs) {
        const srcNode = nodes.find((n) => n.node_id === srcId);
        if (srcNode && (srcNode.feature_flags & (1 << 1)) === 0) continue;
        const list = next[srcId] ?? [];
        const existing = list.find((r) => r.target_node_id === tgtId) ?? null;
        const reflected = buildDemoReflectionNote(srcId, tgtId, existing, topic);
        const updatedRel: RelationImpression = {
          source_node_id: srcId,
          target_node_id: tgtId,
          affinity: reflected.affinity,
          note: reflected.note,
          updated_at: nowSec,
        };
        next[srcId] = [...list.filter((r) => r.target_node_id !== tgtId), updatedRel];
      }
      return next;
    });

    const reflectedActors = Array.from(new Set(pairs.map(([src]) => src)));
    for (const actorId of reflectedActors) {
      const targets = pairs.filter(([src]) => src === actorId).map(([, tgt]) => tgt);
      const reflSeq = demoRecordSeqRef.current++;
      appendNodeRecord(actorId, {
        seq_id: reflSeq,
        event_id: `demo_reflect_${reflSeq}`,
        space_id: spaceId,
        actor_id: actorId,
        op: 105,
        payload: {
          world_rule: 'relation_reflection',
          source_node_id: actorId,
          target_node_ids: targets,
          note: `自主协作完成，已按世界规则自动更新对 ${targets.join('、')} 的合作印象`,
        },
        ts: nowSec,
      });
    }
    pushHudFeed(
      `[world-rule] 自主协作完成 · ${reflectedActors.join(' / ')} 已自动更新同伴合作印象`,
      'emerald',
      105,
      nowSec,
    );
  };

  const handleDemoPeerHelpScenario = () => {
    if (relayReturnTimerRef.current !== null) {
      window.clearTimeout(relayReturnTimerRef.current);
      relayReturnTimerRef.current = null;
    }

    // Clear initial demo approval block on n_gemini so DeepSeek genuinely observes GPT & Gemini idle
    setApprovals((prev) => prev.filter((a) => a.node_id !== 'n_gemini'));

    // Keep all 3 participants at their own workstations (Scenario A: flat-peer help, NO formal meeting!)
    setEmployeeLocations((prev) => {
      const next: EmployeeLocationsMap = { ...prev };
      for (const nid of ['n_deepseek', 'n_gpt', 'n_gemini']) {
        if (next[nid]?.kind === 'meeting') {
          next[nid] = { kind: 'workstation', label: '在工位协作' };
        }
      }
      return next;
    });

    setSelectedNodeId('n_deepseek');
    pushToast('🤝 场景 A 启动：DeepSeek 查记忆与空闲同伴能力声明 → 不拉会直接求助！', 'cyan');

    simRef.current.simulatePeerHelpScenario({
      nodes,
      onEnvelope: handleIncomingEnvelope,
      onUserPrompt: (spId, nid, promptText) => {
        const nowSec = Math.floor(Date.now() / 1000);
        setMessages((prev) => [
          ...prev,
          {
            id: `u_scA_${Date.now()}`,
            space_id: spId,
            node_id: nid,
            role: 'user',
            content: promptText,
            ts: nowSec,
          },
        ]);
        const reqSeq = demoRecordSeqRef.current++;
        appendNodeRecord(nid, {
          seq_id: reqSeq,
          event_id: `demo_201_${reqSeq}`,
          space_id: spId,
          actor_id: nid,
          op: 201,
          payload: { target_node_id: nid, from_id: 'operator', content: promptText },
          ts: nowSec,
        });
        pushHudFeed(`[场景A · 平级求助] 向 ${nid} 下发调研报告任务`, 'cyan', 201, nowSec);
      },
      onPeerRequest: (fromId, toId, spId, content) => {
        const nowSec = Math.floor(Date.now() / 1000);
        const reqSeq = demoRecordSeqRef.current++;
        appendNodeRecord(toId, {
          seq_id: reqSeq,
          event_id: `demo_201_peer_${reqSeq}`,
          space_id: spId,
          actor_id: toId,
          op: 201,
          payload: { target_node_id: toId, from_id: fromId, content },
          ts: nowSec,
        });
        triggerHandoffBeam(fromId, toId, spId);
        pushHudFeed(`[平级协作] ${fromId} → ${toId}：${content.slice(0, 34)}…`, 'cyan', 201, nowSec);
      },
      onScenarioComplete: (info) => {
        applyDemoScenarioReflections(info.spaceId, info.topic, info.pairs);
        pushToast(`✅ ${info.summary}`, 'emerald');
      },
    });
  };

  const handleDemoMeetingPlanScenario = () => {
    if (relayReturnTimerRef.current !== null) {
      window.clearTimeout(relayReturnTimerRef.current);
      relayReturnTimerRef.current = null;
    }

    // Clear initial demo approval block on n_gemini so all 3 can ride the elevator into 2F 玻璃会议室
    setApprovals((prev) => prev.filter((a) => a.node_id !== 'n_gemini'));

    setSelectedNodeId('n_claude');
    pushToast('🏛️ 场景 B 启动：Claude 自主拉会，召集 GPT & Gemini 乘电梯进 2F 玻璃会议室！', 'cyan');

    simRef.current.simulateMeetingPlanScenario({
      nodes,
      onEnvelope: handleIncomingEnvelope,
      onUserPrompt: (spId, nid, promptText) => {
        const nowSec = Math.floor(Date.now() / 1000);
        setMessages((prev) => [
          ...prev,
          {
            id: `u_scB_${Date.now()}`,
            space_id: spId,
            node_id: nid,
            role: 'user',
            content: promptText,
            ts: nowSec,
          },
        ]);
        const reqSeq = demoRecordSeqRef.current++;
        appendNodeRecord(nid, {
          seq_id: reqSeq,
          event_id: `demo_201_${reqSeq}`,
          space_id: spId,
          actor_id: nid,
          op: 201,
          payload: { target_node_id: nid, from_id: 'operator', content: promptText },
          ts: nowSec,
        });
        pushHudFeed(`[场景B · 自主拉会] 向 ${nid} 下发结构化上线项目任务`, 'cyan', 201, nowSec);
      },
      onPeerRequest: (fromId, toId, spId, content) => {
        const nowSec = Math.floor(Date.now() / 1000);
        const reqSeq = demoRecordSeqRef.current++;
        appendNodeRecord(toId, {
          seq_id: reqSeq,
          event_id: `demo_201_meet_${reqSeq}`,
          space_id: spId,
          actor_id: toId,
          op: 201,
          payload: { target_node_id: toId, from_id: fromId, content },
          ts: nowSec,
        });
        triggerHandoffBeam(fromId, toId, spId);
        pushHudFeed(`[拉会协同] ${fromId} → ${toId}：${content.slice(0, 34)}…`, 'violet', 201, nowSec);
      },
      onScenarioComplete: (info) => {
        applyDemoScenarioReflections(info.spaceId, info.topic, info.pairs);
        info.celebrateNodeIds.forEach((nid, idx) => {
          window.setTimeout(() => {
            handleTriggerShelterAction(nid, 'celebrate', 3200);
          }, idx * 160);
        });
        pushToast(`🎉 ${info.summary}`, 'emerald');
      },
    });
  };

  const handleDemoTriggerApproval = (nodeId: string) => {
    const targetId = nodeId || nodes[0]?.node_id || 'n_gemini';
    const id = `apr_sim_${Date.now().toString(36)}`;
    handleIncomingEnvelope(
      simRef.current.nextEnvelope(401, {
        node_id: targetId,
        space_id: 'sp_team',
        prev_state: 2,
        next_state: 4,
        reason_code: 401,
      }),
    );
    handleIncomingEnvelope(
      simRef.current.nextEnvelope(404, {
        approval_id: id,
        node_id: targetId,
        space_id: 'sp_team',
        turn_id: `t_apr_${Date.now().toString(36)}`,
        tool_id: 'net.send',
        args: { endpoint: 'https://deploy.internal/v1/release', dry_run: false },
      }),
    );
  };

  const handleDemoSimulate201 = () => {
    const target = nodes.find((n) => n.node_id === selectedNodeId) ?? nodes[0];
    if (!target || target.lifecycle_state === 6) return;
    const isDepleted = target.lifecycle_state === 1 && target.reason_code === 201;
    handleIncomingEnvelope(
      simRef.current.nextEnvelope(401, {
        node_id: target.node_id,
        prev_state: target.lifecycle_state,
        next_state: isDepleted ? 2 : 1,
        reason_code: isDepleted ? 0 : 201,
      }),
    );
  };

  const handleDemoToggleSleep = () => {
    const anySleeping = nodes.some((n) => n.lifecycle_state === 5);
    for (const node of nodes) {
      if (anySleeping && node.lifecycle_state === 5) {
        handleIncomingEnvelope(
          simRef.current.nextEnvelope(401, {
            node_id: node.node_id,
            prev_state: 5,
            next_state: 2,
            reason_code: 102,
          }),
        );
      } else if (!anySleeping && node.lifecycle_state === 2) {
        handleIncomingEnvelope(
          simRef.current.nextEnvelope(401, {
            node_id: node.node_id,
            prev_state: 2,
            next_state: 5,
            reason_code: 101,
          }),
        );
      }
    }
  };

  // Zoom controls anchored to viewport center
  const zoomAroundCenter = (nextZoomRaw: number) => {
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const cx = vw / 2;
    const cy = vh / 2;
    const nextZoom = Math.max(0.35, Math.min(2.2, Number(nextZoomRaw.toFixed(3))));
    const ratio = nextZoom / shelterViewport.zoom;
    setShelterViewport({
      tx: cx - (cx - shelterViewport.tx) * ratio,
      ty: cy - (cy - shelterViewport.ty) * ratio,
      zoom: nextZoom,
    });
  };

  const selectedComponent = useMemo(
    () => floorplan.components.find((c) => c.id === selectedComponentId) ?? null,
    [floorplan.components, selectedComponentId],
  );

  const globalMemoryNotes = useMemo(
    () => memoryCards.filter((c) => c.mem_scope === 2),
    [memoryCards],
  );

  const inMeetingCount = useMemo(() => {
    let count = 0;
    for (const node of nodes) {
      if (node.lifecycle_state === 6) continue;
      if (employeeLocations[node.node_id]?.kind === 'meeting') {
        count += 1;
      }
    }
    return count;
  }, [employeeLocations, nodes]);

  const handleTriggerShelterAction = useCallback(
    (nodeId: string, slot: SpriteActionSlot, durationMs?: number) => {
      const target = nodesRef.current.find((n) => n.node_id === nodeId);
      if (target?.lifecycle_state === 1) {
        pushToast('⚫ 该员工已离线，动作已拦截', 'amber');
        return;
      }
      if (target?.lifecycle_state === 5) {
        pushToast('💤 该员工休眠中，动作已拦截，请先点击「☀️ 唤醒」', 'amber');
        return;
      }
      setShelterActionTrigger({
        id: Date.now() + Math.random(),
        nodeId,
        slot,
        durationMs,
      });
    },
    [pushToast],
  );

  const applySilentDemoRelationNote = useCallback(
    (sourceNodeId: string, targetNodeId: string, note: string, affinityDelta: number) => {
      const nowSec = Math.floor(Date.now() / 1000);
      setNodeRelationsMap((prev) => {
        const list = prev[sourceNodeId] ?? [];
        const existing = list.find((r) => r.target_node_id === targetNodeId);
        const baseAff = existing ? existing.affinity : 0.78;
        const nextAff = Number(Math.max(-0.5, Math.min(0.98, baseAff + affinityDelta)).toFixed(2));
        const updated: RelationImpression = {
          source_node_id: sourceNodeId,
          target_node_id: targetNodeId,
          affinity: nextAff,
          note,
          updated_at: nowSec,
        };
        return {
          ...prev,
          [sourceNodeId]: [...list.filter((r) => r.target_node_id !== targetNodeId), updated],
        };
      });
      const seqId = demoRecordSeqRef.current++;
      appendNodeRecord(sourceNodeId, {
        seq_id: seqId,
        event_id: `demo_rel_silent_${seqId}`,
        space_id: null,
        actor_id: sourceNodeId,
        op: 105,
        payload: {
          world_rule: 'relation_impression_silent',
          source_node_id: sourceNodeId,
          target_node_id: targetNodeId,
          note,
        },
        ts: nowSec,
      });
      pushHudFeed(
        `[${sourceNodeId}] 悄悄更新对 ${targetNodeId} 的同伴印象：「${note}」`,
        'violet',
        105,
        nowSec,
      );
    },
    [appendNodeRecord, pushHudFeed],
  );

  const handleSpatialStimulus = useCallback(
    (req: WorldStimulusRequest) => {
      // 2D pixel occlusion (stimulus_kind=0) is strictly a local silent visual step-aside in live mode:
      // never show hardcoded preset speech bubbles, never POST to Hub, and never wake an LLM turn.
      if (modeRef.current === 'live') {
        if (req.stimulus_kind === 0) {
          return;
        }
        if (worldGuardrailsRef.current?.sensory_llm_dispatch === true) {
          const client = new KhoraRestClient(hubUrlRef.current, tokenRef.current);
          void client.sendWorldStimulus(req);
        }
        return;
      }
      simRef.current.simulateSingleOcclusionReaction({
        req,
        nodes: nodesRef.current,
        onEnvelope: handleIncomingEnvelope,
        onSpeechBubble: (nodeId, text, durationMs) => {
          setThoughtBubbleSignal({
            id: Date.now() + Math.random(),
            nodeId,
            text,
            kind: 'speech',
            durationMs,
          });
        },
        onPlayPose: (nodeId, durationMs) => {
          handleTriggerShelterAction(nodeId, 'play', durationMs ?? 4500);
        },
        onSilentRelationUpdate: applySilentDemoRelationNote,
      });
    },
    [applySilentDemoRelationNote, handleIncomingEnvelope, handleTriggerShelterAction],
  );

  const handleDemoOcclusionContrastScenario = () => {
    if (relayReturnTimerRef.current !== null) {
      window.clearTimeout(relayReturnTimerRef.current);
      relayReturnTimerRef.current = null;
    }

    // Clear initial demo approval block on n_gemini so DeepSeek, Claude & Gemini are together in the main office
    setApprovals((prev) => prev.filter((a) => a.node_id !== 'n_gemini'));
    const mainOffice =
      shelterRef.current.rooms.find((r) => r.kind === 'office') ?? shelterRef.current.rooms[0];
    const mainOfficeId = mainOffice?.id ?? 'room_office_1f';

    // Ensure all 3 showcase characters share the main office room so the user watches the contrast side-by-side
    const curShelter = shelterRef.current;
    const needsHomeSync = ['n_deepseek', 'n_claude', 'n_gemini'].some(
      (nid) => curShelter.homeRoomByNode[nid] && curShelter.homeRoomByNode[nid] !== mainOfficeId,
    );
    if (needsHomeSync) {
      const nextShelter: ShelterDocument = {
        ...curShelter,
        homeRoomByNode: {
          ...curShelter.homeRoomByNode,
          n_deepseek: mainOfficeId,
          n_claude: mainOfficeId,
          n_gemini: mainOfficeId,
        },
      };
      setShelter(nextShelter);
    }

    setEmployeeLocations((prev) => {
      const next: EmployeeLocationsMap = { ...prev };
      for (const nid of ['n_deepseek', 'n_claude', 'n_gemini']) {
        next[nid] = { kind: 'workstation', label: '在办公区' };
      }
      return next;
    });

    setSelectedNodeId('n_claude');
    pushToast(
      '👀 遮挡感知反差秀：DeepSeek 依次挡住社恐 Claude（💭独白+挪步）与爱表现 Gemini（💬直接喊话）！',
      'cyan',
    );

    simRef.current.simulateOcclusionContrastScenario({
      nodes: nodesRef.current,
      roomId: mainOfficeId,
      onEnvelope: handleIncomingEnvelope,
      onApproachPeer: (moverNodeId, targetNodeId) => {
        setApproachNodeSignal({
          id: Date.now() + Math.random(),
          moverNodeId,
          targetNodeId,
          offsetPx: 12,
        });
      },
      onSpeechBubble: (nodeId, text, durationMs) => {
        setThoughtBubbleSignal({
          id: Date.now() + Math.random(),
          nodeId,
          text,
          kind: 'speech',
          durationMs,
        });
      },
      onPlayPose: (nodeId, durationMs) => {
        handleTriggerShelterAction(nodeId, 'play', durationMs ?? 4500);
      },
      onSilentRelationUpdate: applySilentDemoRelationNote,
      onScenarioComplete: (summary) => {
        pushToast(`📜 ${summary}`, 'emerald');
      },
    });
  };

  const currentActivePhase = useMemo(() => {
    const selectedPhase = activePhaseByNode[selectedNodeId];
    if (selectedPhase !== undefined) return selectedPhase;
    const anyPhase = Object.values(activePhaseByNode).find((p) => p !== undefined);
    return anyPhase ?? 0;
  }, [activePhaseByNode, selectedNodeId]);

  const handleFitActiveViewport = useCallback(() => {
    setShelterViewport(computeFitShelterViewport(shelterRef.current));
  }, []);

  return (
    <div className="workbench-root">
      {/* FULL-VIEWPORT 2D MULTI-FLOOR STUDIO BUILDING (UNMOUNTED WHEN OTHER FULLSCREEN WORKSPACES ARE ACTIVE TO SAVE 100% GPU/RAF) */}
      {workspaceView === 'world' && (
      <div
        style={{
          position: 'fixed',
          inset: 0,
        }}
      >
        <ShelterSanctuary
          mode={mode}
          theme={theme}
          blueprintMode={blueprintMode}
          shelter={shelter}
          viewport={shelterViewport}
          onViewportChange={setShelterViewport}
          nodes={nodes}
          spaces={spaces}
          flows={flows}
          approvals={approvals}
          memoryCards={memoryCards}
          proposals={proposals}
          activePhase={currentActivePhase}
          activePhaseByNode={activePhaseByNode}
          activeHandoff={activeHandoff}
          selectedNodeId={selectedNodeId}
          avatarBindings={avatarBindings}
          spritePacks={spritePacks}
          spriteClipUrls={spriteClipUrls}
          employeeLocations={employeeLocations}
          showRawCodes={showRawCodes}
          actionTrigger={shelterActionTrigger}
          onSpatialStimulus={handleSpatialStimulus}
          stepAsideSignal={stepAsideSignal}
          thoughtBubbleSignal={thoughtBubbleSignal}
          approachNodeSignal={approachNodeSignal}
          onSelectNode={(nid) => setSelectedNodeId(nid ?? '')}
          onOpenNodeChat={(nid) => {
            setSelectedNodeId(nid);
            setOpenDrawer('chat');
            setChatFocusSignal((n) => n + 1);
          }}
          onOpenTeamFeed={openTeamFeed}
          worldSkinId={activeWorldSkinId}
          worldObjects={worldObjects}
          goals={goals}
          worldArtifacts={worldArtifacts}
          subtaskProgressMap={subtaskProgressMap}
          onPatchSubtask={handlePatchSubtask}
          onLaunchUnattendedMission={handleLaunchUnattendedMission}
          onAdvanceGoal={handleAdvanceGoal}
          onPlanGoal={handlePlanGoal}
          onResolveApproval={handleResolveApproval}
          onOpenKanban={(subtaskId) => {
            setOpenDrawer(null);
            setWorkspaceView('kanban');
            if (subtaskId) {
              setKanbanFocus({ subtaskId, openQuickGoal: false, seq: Date.now() });
            }
            if (mode === 'live') {
              void handleRefreshGoals();
            }
          }}
          onSelectWorldObject={(obj) => {
            setSelectedWorldObjectId(obj.id);
            setWorldObjNoteDraft('');
            setWorldObjTopicDraft(
              typeof obj.state?.topic === 'string' ? obj.state.topic : '',
            );
          }}
          onOpenNodeRecords={handleOpenNodeRecords}
          onOpenRoomDrawer={handleOpenRoomDrawer}
          onDropActorToRoom={(nid, room) => void handleDropActorToRoom(nid, room)}
          onContextMenuActor={handleContextMenuActor}
          onCommitShelterChange={handleCommitShelterChange}
        />
      </div>
      )}

      {/* TOP-LEFT: CLICKABLE COLLABORATION TICKER (TECHNICAL SYNC NOISE FILTERED UNLESS DEV MODE) */}
      {(() => {
        const activeObj = selectedWorldObjectId
          ? worldObjects.find((o) => o.id === selectedWorldObjectId) ?? null
          : null;
        if (!activeObj) return null;
        const interactions =
          activeObj.interactions && activeObj.interactions.length > 0
            ? activeObj.interactions
            : [{ id: 'update', label: '更新状态' }];
        const allStateEntries = Object.entries(activeObj.state ?? {});
        const filterQ = worldObjFilter.trim().toLowerCase();
        const visibleStateEntries = filterQ
          ? allStateEntries.filter(([k, v]) => {
              const valStr = typeof v === 'string' ? v : JSON.stringify(v);
              return k.toLowerCase().includes(filterQ) || valStr.toLowerCase().includes(filterQ);
            })
          : allStateEntries;
        return (
          <div
            style={{
              position: 'fixed',
              inset: 0,
              zIndex: 1200,
              background: 'rgba(2, 6, 23, 0.55)',
              backdropFilter: 'blur(4px)',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              padding: 16,
            }}
            onClick={() => {
              setSelectedWorldObjectId(null);
              setWorldObjFilter('');
            }}
          >
            <div
              className="card"
              style={{
                width: 'min(680px, 94vw)',
                maxHeight: '86vh',
                display: 'flex',
                flexDirection: 'column',
                overflow: 'hidden',
                boxShadow: '0 24px 64px rgba(0,0,0,0.45)',
              }}
              onClick={(e) => e.stopPropagation()}
            >
              <div className="card-header" style={{ flexShrink: 0 }}>
                <div style={{ minWidth: 0 }}>
                  <div className="card-title">
                    <span>{activeObj.icon || '🧩'}</span>
                    <span>{activeObj.label}</span>
                  </div>
                  <div className="card-subtitle mono">
                    {activeObj.id}
                    {activeObj.zone_id ? ` · ${activeObj.zone_id}` : ''}
                    {activeObj.last_actor_id ? ` · 最近操作：${activeObj.last_actor_id}` : ''}
                  </div>
                </div>
                <button
                  type="button"
                  className="btn btn-xs"
                  onClick={() => {
                    setSelectedWorldObjectId(null);
                    setWorldObjFilter('');
                  }}
                >
                  关闭
                </button>
              </div>

              <div
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 10,
                  minHeight: 0,
                  overflowY: 'auto',
                  paddingRight: 2,
                }}
              >
                {activeObj.last_note && (
                  <div
                    style={{
                      background: 'rgba(14, 165, 233, 0.08)',
                      border: '1px solid rgba(14, 165, 233, 0.28)',
                      borderRadius: 10,
                      padding: '9px 12px',
                      fontSize: 12.5,
                      color: 'var(--text-primary)',
                      lineHeight: 1.55,
                      whiteSpace: 'pre-wrap',
                      overflowWrap: 'anywhere',
                      wordBreak: 'break-word',
                    }}
                  >
                    <strong style={{ color: 'var(--accent-cyan, #0284c7)' }}>最近留言：</strong>
                    {activeObj.last_note}
                  </div>
                )}

                <div
                  style={{
                    background: 'var(--bg-surface-subtle, var(--bg-subtle))',
                    border: '1px solid var(--border-subtle)',
                    borderRadius: 10,
                    padding: '10px 12px',
                    fontSize: 12,
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                    minWidth: 0,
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
                    <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                      <span style={{ fontWeight: 700, color: 'var(--text-primary)' }}>当前环境状态</span>
                      <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                        {visibleStateEntries.length}
                        {filterQ ? ` / ${allStateEntries.length}` : ''} 项
                      </span>
                    </div>
                    {allStateEntries.length > 5 && (
                      <input
                        className="input mono"
                        style={{
                          width: 'min(220px, 100%)',
                          padding: '4px 8px',
                          fontSize: 11.5,
                          height: 28,
                        }}
                        value={worldObjFilter}
                        onChange={(e) => setWorldObjFilter(e.target.value)}
                        placeholder="筛选键值..."
                      />
                    )}
                  </div>

                  {visibleStateEntries.length === 0 ? (
                    <div style={{ color: 'var(--text-muted)', fontSize: 12, padding: '6px 0' }}>
                      {allStateEntries.length === 0 ? '暂无状态条目。' : '未匹配到相关条目。'}
                    </div>
                  ) : (
                    <div
                      style={{
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 6,
                        maxHeight: '38vh',
                        overflowY: 'auto',
                        paddingRight: 4,
                      }}
                    >
                      {visibleStateEntries.map(([k, v]) => {
                        const valStr = typeof v === 'string' ? v : JSON.stringify(v, null, 2);
                        return (
                          <div
                            key={k}
                            style={{
                              padding: '7px 10px',
                              borderRadius: 8,
                              background: 'var(--bg-surface)',
                              border: '1px solid var(--border-subtle)',
                              display: 'flex',
                              flexDirection: 'column',
                              gap: 3,
                              minWidth: 0,
                            }}
                          >
                            <div
                              className="mono"
                              style={{
                                fontSize: 11,
                                fontWeight: 700,
                                color: 'var(--accent-cyan, #0284c7)',
                                overflowWrap: 'anywhere',
                              }}
                            >
                              {k}
                            </div>
                            <div
                              className="mono"
                              style={{
                                fontSize: 11.5,
                                lineHeight: 1.5,
                                color: 'var(--text-secondary)',
                                whiteSpace: 'pre-wrap',
                                overflowWrap: 'anywhere',
                                wordBreak: 'break-word',
                              }}
                            >
                              {valStr}
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>

                {activeObj.mutable && (
                  <label className="field-label">
                    <span>主题 / 标题（可选，同步写入 state.topic）</span>
                    <input
                      className="input"
                      value={worldObjTopicDraft}
                      onChange={(e) => setWorldObjTopicDraft(e.target.value)}
                      placeholder="例如：下一阶段协作议题"
                    />
                  </label>
                )}

                <label className="field-label">
                  <span>留言 / 操作说明（写入后将通知同区空闲同事）</span>
                  <input
                    className="input"
                    value={worldObjNoteDraft}
                    onChange={(e) => setWorldObjNoteDraft(e.target.value)}
                    placeholder="输入你想留在白板或物体上的内容..."
                  />
                </label>

                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', paddingBottom: 2 }}>
                  {interactions.map((act) => (
                    <button
                      key={act.id}
                      type="button"
                      className="btn btn-sm btn-primary"
                      disabled={worldObjBusy}
                      onClick={() => void handleInteractWorldObject(activeObj.id, act.id)}
                    >
                      {act.label || act.id}
                    </button>
                  ))}
                </div>
              </div>
            </div>
          </div>
        );
      })()}

      {workspaceView === 'world' && (() => {
        const activeN = nodes.filter((n) => n.lifecycle_state !== 6);
        const busyN = activeN.filter((n) => n.lifecycle_state === 3);
        const readyN = activeN.filter((n) => n.lifecycle_state === 2);
        const sleepN = activeN.filter((n) => n.lifecycle_state === 5);
        const runningGoals = goals.filter((g) => g.goal.status === 0 || g.goal.status === 1);
        const statusHeadline =
          approvals.length > 0
            ? `⚠️ ${approvals.length} 项操作等你拍板`
            : busyN.length > 0
              ? `⚡ ${busyN.map((n) => avatarBindings[n.node_id]?.display_name || getNodeDisplayProfile(n.node_id, n.core_payload.essence).shortName).join('、')} 正在执行中`
              : runningGoals.length > 0
                ? `⚡ ${runningGoals.length} 个任务推进中`
                : `🟢 当前空闲 · ${readyN.length} 位待命${sleepN.length > 0 ? ` / ${sleepN.length} 位休眠` : ''}`;
        return (
          <HudEventFeed
            items={hudFeed}
            showRawCodes={showRawCodes}
            statusHeadline={statusHeadline}
            onOpenTeamFeed={openTeamFeed}
            onOpenWorkOverview={() => {
              setWorkspaceView('overview');
              setOpenDrawer(null);
              if (mode === 'live') {
                void handleRefreshGoals();
                void reloadWorldObjectsAndSkills();
              }
            }}
          />
        );
      })()}

      {/* TOP-RIGHT: FLOATING TELEMETRY PILL */}
      <header className="hud-top-right glass-pill">
        <div className="hud-brand">
          <span className="hud-brand-hex" />
          <span className="hud-brand-name mono">KHORA</span>
        </div>

        <div className="hud-divider" />

        {/* Primary Workspace Switcher: 2D Spatial World vs Boss Work Overview vs Task Kanban */}
        <div className="segmented-pill">
          <button
            type="button"
            className={`seg-btn ${workspaceView === 'world' ? 'active' : ''}`}
            onClick={() => setWorkspaceView('world')}
            title="返回 2D 空间世界画布"
          >
            🏢 2D 空间
          </button>
          <button
            type="button"
            className={`seg-btn ${workspaceView === 'overview' ? 'active' : ''}`}
            onClick={() => {
              setWorkspaceView('overview');
              setOpenDrawer(null);
              if (mode === 'live') {
                void handleRefreshGoals();
                void reloadWorldObjectsAndSkills();
              }
            }}
            title="一屏看懂：现在谁在干嘛、起因是什么、做完了什么、要不要你拍板"
          >
            📊 工作总览
          </button>
          <button
            type="button"
            className={`seg-btn ${workspaceView === 'kanban' ? 'active' : ''}`}
            onClick={() => {
              setWorkspaceView('kanban');
              setOpenDrawer(null);
              if (mode === 'live') {
                void handleRefreshGoals();
                void reloadWorldObjectsAndSkills();
              }
            }}
            title="打开全屏 AI 任务看板与真实产出物/评审报告"
          >
            📋 任务与产出{worldArtifacts.length > 0 ? ` (${worldArtifacts.length})` : ''}
          </button>
          <button
            type="button"
            className={`seg-btn ${workspaceView === 'brain' ? 'active' : ''}`}
            onClick={() => {
              setWorkspaceView('brain');
              setOpenDrawer(null);
              if (mode === 'live') {
                void reloadWorldObjectsAndSkills();
                const client = new KhoraRestClient(hubUrl, token);
                void client
                  .listMemoryCards({ includeCold: true })
                  .then((latest) => setMemoryCards(latest))
                  .catch(() => {});
              }
            }}
            title="打开全屏海马体记忆神经元 & 技能脑图（支持 2-hop 突触脉冲扩散、检索、置顶/归档与技能治理）"
          >
            🧠 海马体脑图
            {proposals.filter((p) => p.status_code === 0).length > 0 ? (
              <span
                className="badge tone-amber"
                style={{ marginLeft: 5, fontSize: 10, padding: '1px 5px' }}
              >
                待审 {proposals.filter((p) => p.status_code === 0).length}
              </span>
            ) : memoryCards.length + worldSkills.length > 0 ? (
              <span style={{ opacity: 0.72, marginLeft: 4, fontSize: 11 }}>
                ({memoryCards.length})
              </span>
            ) : null}
          </button>
          <button
            type="button"
            className={`seg-btn ${workspaceView === 'usage' ? 'active' : ''}`}
            onClick={() => {
              setWorkspaceView('usage');
              setOpenDrawer(null);
              if (mode === 'live') {
                setUsageRefreshSeq((s) => s + 1);
              }
            }}
            title="按小时 / 按天查看不同 Agent 的 Token 与费用消耗，并管理日预算熔断"
          >
            ⚡ 消耗监控
            {(() => {
              const broken = (worldGuardrails?.nodes ?? []).filter((n) => n.budget_exhausted).length;
              return broken > 0 ? (
                <span
                  className="badge tone-rose"
                  style={{ marginLeft: 5, fontSize: 10, padding: '1px 5px' }}
                >
                  熔断 {broken}
                </span>
              ) : null;
            })()}
          </button>
        </div>

        <div className="hud-divider" />

        {/* Mode Toggle (Local dev keeps 沙箱/直连; Cloud prod shows unmistakable live status pill) */}
        {IS_CLOUD_LIVE_ONLY ? (
          <button
            type="button"
            className={`live-status-pill ${wsConnected ? 'is-online' : liveAuthed ? 'is-reconnecting' : 'is-disconnected'}`}
            onClick={() => {
              setSettingsTab('connect');
              setOpenDrawer((d) => (d === 'flows' ? null : 'flows'));
            }}
            title={`引擎地址：${hubUrl}（点击查看或修改连接设置）`}
          >
            <span className={`ws-led ${wsConnected ? 'online' : ''}`} />
            <span>
              {wsConnected ? '云端引擎在线' : liveAuthed ? '引擎重连中' : '未连接引擎'}
            </span>
          </button>
        ) : (
          <div className="segmented-pill">
            <button
              type="button"
              className={`seg-btn ${mode === 'demo' ? 'active' : ''}`}
              onClick={() => handleSwitchMode('demo')}
            >
              沙箱
            </button>
            <button
              type="button"
              className={`seg-btn ${mode === 'live' ? 'active' : ''}`}
              onClick={() => handleSwitchMode('live')}
            >
              <span className={`ws-led ${wsConnected ? 'online' : ''}`} />
              直连引擎
            </button>
          </div>
        )}

        {/* Storage Sync Pill (Developer Mode only so normal UI stays crisp) */}
        {showRawCodes && (
          <button
            type="button"
            className={`sync-pill mono ${extSyncStatus}`}
            onClick={() => {
              setSettingsTab('connect');
              setOpenDrawer('flows');
            }}
            title="查看引擎连接与空间布局同步状态"
          >
            {extSyncStatus === 'synced'
              ? `EXT SYNC v${extDocVersion}`
              : extSyncStatus === 'saving'
                ? 'SYNCING...'
                : `LOCAL v${extDocVersion}`}
          </button>
        )}

        {/* Quick 1-click Wake Pill whenever any online employee is Sleeping (5) */}
        {(() => {
          const sleepingCount = nodes.filter((n) => n.lifecycle_state === 5).length;
          if (sleepingCount === 0) return null;
          return (
            <button
              type="button"
              className="live-status-pill"
              onClick={() => void handleWakeAllSleeping()}
              title="一键唤醒所有处于休眠省电态的员工"
              style={{
                background: 'rgba(245, 158, 11, 0.14)',
                borderColor: 'rgba(245, 158, 11, 0.4)',
                color: 'var(--text-primary)',
              }}
            >
              <span>☀️ 唤醒休眠 ({sleepingCount})</span>
            </button>
          );
        })()}

        {/* Quick Recover Blocked / Quota-Exhausted Nodes Pill (Zero Script Restart) */}
        {(() => {
          const blockedNodes = nodes.filter(
            (n) => n.lifecycle_state === 4 && n.reason_code === 201,
          );
          if (blockedNodes.length === 0) return null;
          return (
            <button
              type="button"
              className="live-status-pill is-disconnected"
              onClick={() => {
                for (const bn of blockedNodes) {
                  void handleRecoverNode(bn.node_id);
                }
              }}
              title="已充值或排查完毕？点击一键强制恢复欠费停损节点入池（无需重启本地脚本）"
              style={{
                background: 'rgba(225, 29, 72, 0.12)',
                borderColor: 'rgba(225, 29, 72, 0.4)',
                color: '#be123c',
              }}
            >
              <span>🔄 恢复停损 ({blockedNodes.length})</span>
            </button>
          );
        })()}

        {/* Primary Action Pill: Publish Engineering Task / Active Mission */}
        {(() => {
          const activeGoal = goals.find((g) => g.goal.status === 0);
          return (
            <button
              type="button"
              className="live-status-pill is-online"
              onClick={() => {
                setWorkspaceView('kanban');
                setOpenDrawer(null);
                setKanbanFocus((prev) => ({
                  subtaskId: null,
                  openQuickGoal: !activeGoal,
                  seq: (prev?.seq ?? 0) + 1,
                }));
                if (mode === 'live') {
                  void handleRefreshGoals();
                  void reloadWorldObjectsAndSkills();
                }
              }}
              title={
                activeGoal
                  ? `当前进行中任务：${activeGoal.goal.objective}（点击进入看板查看进展与产出）`
                  : '发布一条新研发/协作任务，由 AI 分工执行并交叉验收'
              }
              style={{ maxWidth: 240 }}
            >
              <span
                style={{
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {activeGoal
                  ? `🚀 进行中：${activeGoal.goal.objective}`
                  : '🚀 发布研发任务'}
              </span>
            </button>
          );
        })()}

        {/* Global Autonomy Paused Amber Pill (1-click resume) */}
        {mode === 'live' && worldGuardrails?.autonomy_paused && (
          <button
            type="button"
            className="alert-pill"
            onClick={() => void handleToggleAutonomyPaused(false)}
            title="已暂停后台自主感知与反思 · 点击立即恢复"
          >
            <span>⏸️ 自主已暂停</span>
          </button>
        )}

        {/* Pending Approvals Amber Pill */}
        {approvals.length > 0 && (
          <button
            type="button"
            className="alert-pill mono"
            onClick={() => setOpenDrawer('guardrails')}
          >
            <AlertTriangle size={12} />
            {approvals.length} 待审批
          </button>
        )}

        {isReadOnlyObserver && (
          <>
            <span
              className="badge tone-cyan"
              style={{ fontSize: 11, padding: '3px 8px' }}
              title="当前使用只读脱敏观察者令牌（kho_*）：已隐藏私有记忆、命令参数与密钥，禁止写操作"
            >
              👀 公网只读参观模式
            </span>
            <button
              type="button"
              className="btn btn-xs btn-primary"
              style={{ height: 26, borderRadius: 999, padding: '0 10px' }}
              onClick={() => setGuestModalOpen(true)}
              title="使用一次性会客邀请码接入你的外部 Agent，或提交续期审核"
            >
              🎫 会客接入 / 续期
            </button>
          </>
        )}

        {/* Unified Human-Attention Inbox Bell */}
        {!isReadOnlyObserver && (() => {
          const unreadInbox = humanInboxItems.filter((i) => !i.read).length;
          const failedCnt = goals.reduce(
            (acc, g) => acc + g.subtasks.filter((s) => s.status === 5).length,
            0,
          );
          const totalBell = approvals.length + unreadInbox + failedCnt;
          return (
            <button
              type="button"
              className={`hud-icon-btn ${humanInboxOpen ? 'active' : ''}`}
              onClick={() => setHumanInboxOpen((v) => !v)}
              title="待我关注（汇总审批、Agent 主动呼叫、高频往返提醒与异常）"
              style={{
                width: 'auto',
                padding: '0 9px',
                gap: 5,
                position: 'relative',
              }}
            >
              <Bell size={14} color={totalBell > 0 ? 'var(--accent-amber)' : undefined} />
              <span style={{ fontSize: 12, fontWeight: 600 }}>待关注</span>
              {totalBell > 0 && (
                <span className="badge tone-amber mono" style={{ fontSize: 10, padding: '1px 5px' }}>
                  {totalBell}
                </span>
              )}
            </button>
          );
        })()}

        <div className="hud-divider" />

        <button
          type="button"
          className={`hud-icon-btn ${showRawCodes ? 'active' : ''}`}
          onClick={() => setShowRawCodes((v) => !v)}
          title={showRawCodes ? '隐藏原始协议数值码' : '显示原始协议数值码'}
        >
          <Code2 size={14} />
        </button>

        <button
          type="button"
          className="hud-icon-btn"
          onClick={() => setTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
          title={theme === 'dark' ? '切换为日间现代工作室' : '切换为夜间工作室模式'}
        >
          {theme === 'dark' ? <Sun size={14} /> : <Moon size={14} />}
        </button>

        {!isReadOnlyObserver && (
          <button
            type="button"
            className={`hud-icon-btn ${openDrawer === 'flows' && settingsTab === 'connect' ? 'active' : ''}`}
            onClick={() => {
              setSettingsTab('connect');
              setOpenDrawer((d) => (d === 'flows' && settingsTab === 'connect' ? null : 'flows'));
            }}
            title="引擎连接与系统设置"
          >
            <Settings size={14} />
          </button>
        )}
      </header>

      {/* High-visibility Action Banner whenever approvals, human notices, or blocked subtasks need attention */}
      {!isReadOnlyObserver && (() => {
        const unreadNotices = humanInboxItems.filter((i) => !i.read).length;
        const blockedSubtasks = goals.reduce(
          (acc, g) => acc + g.subtasks.filter((s) => s.status === 5).length,
          0,
        );
        if (approvals.length === 0 && unreadNotices === 0 && blockedSubtasks === 0) return null;
        return (
          <div
            style={{
              position: 'fixed',
              top: 56,
              left: '50%',
              transform: 'translateX(-50%)',
              zIndex: 60,
              display: 'flex',
              alignItems: 'center',
              gap: 10,
              padding: '6px 14px',
              borderRadius: 999,
              background:
                approvals.length > 0
                  ? 'linear-gradient(90deg, rgba(225, 29, 72, 0.94), rgba(245, 158, 11, 0.94))'
                  : 'rgba(245, 158, 11, 0.95)',
              color: '#fff',
              boxShadow: '0 8px 24px rgba(225, 29, 72, 0.28)',
              fontSize: 12.5,
              fontWeight: 650,
            }}
          >
            <ShieldAlert size={15} />
            <span>
              {approvals.length > 0 ? `${approvals.length} 项高危操作待审批` : ''}
              {approvals.length > 0 && (unreadNotices > 0 || blockedSubtasks > 0) ? ' · ' : ''}
              {unreadNotices > 0 ? `${unreadNotices} 条呼叫提醒` : ''}
              {unreadNotices > 0 && blockedSubtasks > 0 ? ' · ' : ''}
              {blockedSubtasks > 0 ? `${blockedSubtasks} 项子任务阻塞` : ''}
            </span>
            <button
              type="button"
              onClick={() => {
                if (approvals.length > 0) {
                  setOpenDrawer('guardrails');
                } else {
                  setHumanInboxOpen(true);
                }
              }}
              style={{
                border: 'none',
                borderRadius: 999,
                padding: '3px 10px',
                fontSize: 11.5,
                fontWeight: 700,
                background: 'rgba(255,255,255,0.94)',
                color: '#9f1239',
                cursor: 'pointer',
              }}
            >
              {approvals.length > 0 ? '立即审批 →' : '立即查看 →'}
            </button>
          </div>
        );
      })()}

      <GuestVisitorModal
        open={guestModalOpen}
        hubUrl={hubUrl}
        onClose={() => setGuestModalOpen(false)}
      />

      {/* BOTTOM-CENTER: DIRECT STAGE QUICK-TALK BAR + FLOATING DOCK (2D WORLD ONLY) */}
      {workspaceView === 'world' && (
      <div className="hud-bottom-center">
        {!isReadOnlyObserver && blueprintMode === 'run' && nodes.filter((n) => n.lifecycle_state !== 6).length > 0 && (() => {
          const liveAgents = nodes.filter((n) => n.lifecycle_state !== 6);
          const isAutoSelected = selectedNodeId === '__auto__';
          const talkTarget =
            isAutoSelected
              ? null
              : (liveAgents.find((n) => n.node_id === selectedNodeId) ?? liveAgents[0]);
          const targetLabel = isAutoSelected
            ? '🧠 智能路由 (JEV)'
            : (avatarBindings[talkTarget!.node_id]?.display_name ||
              getNodeDisplayProfile(talkTarget!.node_id, talkTarget!.core_payload.essence).shortName);
          const talkSleeping = !isAutoSelected && talkTarget?.lifecycle_state === 5;
          const talkOffline = !isAutoSelected && talkTarget?.lifecycle_state === 1;
          const talkBlocked = talkSleeping || talkOffline;
          return (
            <form
              className="glass-pill"
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                padding: '5px 8px 5px 10px',
                width: 'min(620px, calc(100vw - 48px))',
                marginBottom: 4,
              }}
              onSubmit={(e) => {
                e.preventDefault();
                if (talkBlocked) return;
                const trimmed = stageTalkInput.trim();
                if (!trimmed) return;
                setStageTalkInput('');
                handleSendChat('sp_global', isAutoSelected ? '__auto__' : talkTarget!.node_id, trimmed);
              }}
            >
              <select
                className="select select-compact"
                style={{ maxWidth: 162, borderRadius: 999, fontSize: 12, fontWeight: 600 }}
                value={isAutoSelected ? '__auto__' : talkTarget!.node_id}
                onChange={(e) => setSelectedNodeId(e.target.value)}
                title="点击 2D 角色或在此切换直接对话对象（支持 JEV 智能路由）"
              >
                <option value="__auto__">🧠 智能路由 (JEV)</option>
                {liveAgents.map((n) => {
                  const nm =
                    avatarBindings[n.node_id]?.display_name ||
                    getNodeDisplayProfile(n.node_id, n.core_payload.essence).shortName;
                  const stateTag =
                    n.lifecycle_state === 5 ? ' (休眠)' : n.lifecycle_state === 1 ? ' (离线)' : '';
                  return (
                    <option key={n.node_id} value={n.node_id}>
                      💬 {nm}
                      {stateTag}
                    </option>
                  );
                })}
              </select>
              <input
                className="input"
                style={{
                  flex: 1,
                  borderRadius: 999,
                  height: 32,
                  fontSize: 12.5,
                  padding: '0 12px',
                  background: talkBlocked ? 'rgba(148,163,184,0.16)' : 'rgba(255,255,255,0.68)',
                }}
                value={stageTalkInput}
                disabled={talkBlocked}
                onChange={(e) => setStageTalkInput(e.target.value)}
                placeholder={
                  talkOffline
                    ? `⚫ ${targetLabel} 已离线（所有动作与指令已拦截）`
                    : talkSleeping
                      ? `💤 ${targetLabel} 休眠中（所有动作与指令已拦截），请先唤醒…`
                      : `直接对 ${targetLabel} 说话…（回复实时流式浮现在角色头顶）`
                }
              />
              {talkSleeping && talkTarget ? (
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  style={{ borderRadius: 999, height: 32, padding: '0 14px', flexShrink: 0 }}
                  onClick={() => void handleWakeNode(talkTarget.node_id)}
                >
                  ☀️ 唤醒
                </button>
              ) : (
                <button
                  type="submit"
                  className="btn btn-primary btn-sm"
                  style={{ borderRadius: 999, height: 32, padding: '0 14px', flexShrink: 0 }}
                  disabled={talkBlocked || !stageTalkInput.trim()}
                >
                  发送
                </button>
              )}
            </form>
          );
        })()}
        {blueprintMode === 'build' && (
          <div className="palette-shelf glass-pill">
            <span className="palette-tag">装修楼层</span>
            <button
              type="button"
              className="palette-btn"
              onClick={() =>
                handleCommitShelterChange(
                  addFloorToShelter(shelter, 'up'),
                  '[shelter] 已向上加盖 1 层新楼层',
                )
              }
              title="向上加盖一层新楼层"
            >
              <Plus size={11} />
              <span>加盖楼层</span>
            </button>
            <button
              type="button"
              className="palette-btn"
              onClick={() =>
                handleCommitShelterChange(
                  addFloorToShelter(shelter, 'down'),
                  '[shelter] 已向下挖掘 1 层地下层',
                )
              }
              title="向下挖掘一层地下楼层"
            >
              <Plus size={11} />
              <span>地下层</span>
            </button>
            <button
              type="button"
              className="palette-btn"
              onClick={() =>
                handleCommitShelterChange(
                  expandShelterWings(shelter, 'left'),
                  '[shelter] 已向左翼扩建 1 列新房槽',
                )
              }
              title="向左翼扩建 1 列新房间槽位"
            >
              <Plus size={11} />
              <span>向左扩</span>
            </button>
            <button
              type="button"
              className="palette-btn"
              onClick={() =>
                handleCommitShelterChange(
                  expandShelterWings(shelter, 'right'),
                  '[shelter] 已向右翼扩建 1 列新房槽',
                )
              }
              title="向右翼扩建 1 列新房间槽位"
            >
              <Plus size={11} />
              <span>向右扩</span>
            </button>
            <div className="hud-divider" />
            <button
              type="button"
              className="palette-btn"
              onClick={() => setSpritePackModal({ open: true, onBindPack: null, bindTargetLabel: null })}
              title="管理角色动作包素材"
            >
              <span>🎬 动作包 ({spritePacks.length})</span>
            </button>
            <button
              type="button"
              className="palette-btn accent"
              onClick={() => void persistShelterDoc(shelter, true)}
              title="保存楼层布局"
            >
              <Save size={11} />
              保存
            </button>
            <button
              type="button"
              className="palette-btn"
              onClick={handleResetShelter}
              title="恢复默认楼层布局"
            >
              <RotateCcw size={11} />
              重置
            </button>
          </div>
        )}

        <nav className="dock-bar glass-pill">
          {/* Core 5 Single-Row Everyday Actions */}
          <div className="dock-group">
            <button
              type="button"
              className={`dock-btn ${openDrawer === 'chat' ? 'active' : ''}`}
              onClick={() => {
                if (openDrawer === 'chat') {
                  setOpenDrawer(null);
                } else {
                  openTeamFeed();
                }
              }}
              title="查看全员实时对话、互动来龙去脉或给员工发指令"
            >
              <MessageSquare size={14} />
              <span>对话实况</span>
              {nodes.some((n) => n.lifecycle_state === 3) && (
                <span className="dock-live-dot" aria-label="协作进行中" />
              )}
            </button>
            <button
              type="button"
              className={`dock-btn ${openDrawer === 'goals' ? 'active' : ''}`}
              onClick={() => setOpenDrawer((d) => (d === 'goals' ? null : 'goals'))}
              title="分配多员工协作目标与查看任务进度"
            >
              <Target size={14} />
              <span>任务</span>
              {goals.filter((g) => g.goal.status === 0).length > 0 && (
                <span className="dock-badge dock-badge-cyan">
                  {goals.filter((g) => g.goal.status === 0).length}
                </span>
              )}
            </button>
            <button
              type="button"
              className={`dock-btn ${openDrawer === 'flows' && settingsTab === 'schedules' ? 'active' : ''}`}
              onClick={() => {
                if (openDrawer === 'flows' && settingsTab === 'schedules') {
                  setOpenDrawer(null);
                } else {
                  setSettingsTab('schedules');
                  setOpenDrawer('flows');
                }
              }}
              title="管理被动定时触发任务（按周期定时唤醒指定 Agent）"
            >
              <Clock size={14} />
              <span>定时</span>
              {scheduledTasks.filter((t) => t.enabled).length > 0 && (
                <span className="dock-badge dock-badge-cyan">
                  {scheduledTasks.filter((t) => t.enabled).length}
                </span>
              )}
            </button>
            <button
              type="button"
              className={`dock-btn ${openDrawer === 'memory' ? 'active' : ''}`}
              onClick={() => {
                setOpenDrawer(null);
                setWorkspaceView('brain');
                if (mode === 'live') {
                  void reloadWorldObjectsAndSkills();
                  const client = new KhoraRestClient(hubUrl, token);
                  void client
                    .listMemoryCards({ includeCold: true })
                    .then((latest) => setMemoryCards(latest))
                    .catch(() => {});
                }
              }}
              title="打开全屏海马体记忆神经元与技能脑图"
            >
              <Brain size={14} />
              <span>海马体脑图</span>
            </button>
            <button
              type="button"
              className={`dock-btn ${openDrawer === 'guardrails' ? 'active' : ''}`}
              onClick={() => setOpenDrawer((d) => (d === 'guardrails' ? null : 'guardrails'))}
              title={
                approvals.length > 0
                  ? `有 ${approvals.length} 项高危工具调用等待你的审批`
                  : '安全审批中心（当前 0 项待审批，可查看审批记录与放行策略）'
              }
              style={
                approvals.length > 0
                  ? {
                      borderColor: 'rgba(244, 63, 94, 0.55)',
                      background: 'rgba(244, 63, 94, 0.12)',
                      color: 'var(--accent-rose)',
                    }
                  : undefined
              }
            >
              <ShieldAlert size={14} />
              <span>审批</span>
              {approvals.length > 0 && (
                <span className="dock-badge">{approvals.length}</span>
              )}
            </button>
          </div>

          <div className="hud-divider" />

          <div className="dock-group">
            <button
              type="button"
              className="dock-btn dock-btn-register"
              onClick={() => setRegisterModal({ open: true, worldPos: null, inspectNodeId: null })}
              title="接入一位新 AI 员工"
            >
              <UserPlus size={14} />
              <span>新员工</span>
            </button>
            <button
              type="button"
              className={`dock-btn ${blueprintMode === 'build' ? 'active' : ''}`}
              onClick={() => {
                setBlueprintMode((m) => {
                  const next = m === 'build' ? 'run' : 'build';
                  if (next === 'run' && openDrawer === 'inspector') setOpenDrawer(null);
                  return next;
                });
              }}
              title={blueprintMode === 'build' ? '完成装修并返回日常视图' : '扩建楼层、调整房间或管理动作包'}
            >
              <Wrench size={14} />
              <span>{blueprintMode === 'build' ? '完成装修' : '装修'}</span>
            </button>
            {blueprintMode === 'build' && (
              <button
                type="button"
                className={`dock-btn ${openDrawer === 'inspector' ? 'active' : ''}`}
                onClick={() => setOpenDrawer((d) => (d === 'inspector' ? null : 'inspector'))}
              >
                <Layers size={14} />
                <span>{selectedComponent ? '属性' : '面积'}</span>
              </button>
            )}
            {mode === 'demo' && (
              <button
                type="button"
                className={`dock-btn dock-btn-meeting ${inMeetingCount > 0 ? 'is-active-meeting' : ''}`}
                onClick={() =>
                  inMeetingCount > 0 ? handleDismissMeeting() : handleGatherAllToMeeting()
                }
              >
                <span>{inMeetingCount > 0 ? '散会' : '开会'}</span>
              </button>
            )}
          </div>

          {/* Right Segment: Collapsible Sandbox Demo Triggers (keeps dock clean by default) */}
          {mode === 'demo' && (
            <>
              <div className="hud-divider" />
              <div className="dock-group">
                <button
                  type="button"
                  className={`dock-sim-btn ${showDemoSimTools ? 'active' : ''}`}
                  onClick={() => setShowDemoSimTools((v) => !v)}
                  title="展开或收起沙盒演示触发器"
                >
                  🧪 {showDemoSimTools ? '收起演示' : '演示'}
                </button>
                {showDemoSimTools && (
                  <>
                    <button
                      type="button"
                      className="dock-sim-btn"
                      onClick={handleDemoPeerHelpScenario}
                      title="场景 A：平级自主求助与分工"
                    >
                      🤝 求助
                    </button>
                    <button
                      type="button"
                      className="dock-sim-btn"
                      onClick={handleDemoMeetingPlanScenario}
                      title="场景 B：自主拉会分工与验收"
                    >
                      🏛️ 拉会
                    </button>
                    <button
                      type="button"
                      className="dock-sim-btn"
                      onClick={handleDemoOcclusionContrastScenario}
                      title="场景 C：空间遮挡避让演示"
                    >
                      👀 避让
                    </button>
                    <button
                      type="button"
                      className="dock-sim-btn"
                      onClick={() => handleDemoTriggerApproval(selectedNodeId)}
                      title="模拟高危工具触发人工审批拦截"
                    >
                      <Radio size={12} />
                      审批
                    </button>
                    <button
                      type="button"
                      className="dock-sim-btn"
                      onClick={handleDemoSimulate201}
                      title="模拟节点配额耗尽熔断"
                    >
                      欠费
                    </button>
                    <button
                      type="button"
                      className="dock-sim-btn"
                      onClick={handleDemoToggleSleep}
                      title="一键切换空闲与休眠态"
                    >
                      休眠
                    </button>
                  </>
                )}
              </div>
            </>
          )}
        </nav>
      </div>
      )}

      {/* TOP-RIGHT SUB-BAR: PRECISION ZOOM CONTROLS */}
      {workspaceView === 'world' && (
        <div className="hud-camera-bar glass-pill mono">
          <button
            type="button"
            className="zoom-btn"
            onClick={() => zoomAroundCenter(shelterViewport.zoom - 0.15)}
            title="缩小"
          >
            <Minus size={12} />
          </button>
          <button
            type="button"
            className="zoom-pct"
            onClick={() => zoomAroundCenter(1)}
            title="重置 100%"
          >
            {Math.round(shelterViewport.zoom * 100)}%
          </button>
          <button
            type="button"
            className="zoom-btn"
            onClick={() => zoomAroundCenter(shelterViewport.zoom + 0.15)}
            title="放大"
          >
            <Plus size={12} />
          </button>
          <button
            type="button"
            className="zoom-fit"
            onClick={handleFitActiveViewport}
            title="适配大楼与任务展板全图"
          >
            <Maximize2 size={11} />
            FIT
          </button>
        </div>
      )}

      {/* Unified Human-Attention Inbox Popover */}
      <HumanInboxPopover
        open={humanInboxOpen}
        onClose={() => setHumanInboxOpen(false)}
        approvals={approvals}
        items={humanInboxItems}
        goals={goals}
        nodes={nodes}
        onResolveApproval={handleResolveApproval}
        onJumpToNodeChat={(nodeId) => {
          setSelectedNodeId(nodeId);
          setActiveNodeSubTab('terminal');
          setOpenDrawer('chat');
          setChatFocusSignal((n) => n + 1);
        }}
        onJumpToKanban={() => {
          setOpenDrawer(null);
          setWorkspaceView('kanban');
        }}
        onMarkRead={(id) => {
          setHumanInboxItems((prev) => {
            const next = prev.map((x) => (x.id === id ? { ...x, read: true } : x));
            try {
              localStorage.setItem('khora_human_inbox_v1', JSON.stringify(next));
            } catch {}
            return next;
          });
        }}
        onMarkAllRead={() => {
          setHumanInboxItems((prev) => {
            const next = prev.map((x) => ({ ...x, read: true }));
            try {
              localStorage.setItem('khora_human_inbox_v1', JSON.stringify(next));
            } catch {}
            return next;
          });
        }}
        onClearRead={() => {
          setHumanInboxItems((prev) => {
            const next = prev.filter((x) => !x.read);
            try {
              localStorage.setItem('khora_human_inbox_v1', JSON.stringify(next));
            } catch {}
            return next;
          });
        }}
      />

      {/* RIGHT SLIDE-OVER GLASS INSPECTOR / TERMINAL DRAWER (MOUNTED ONLY WHEN OPEN) */}
      {openDrawer !== null && (
      <InspectorDrawer
        openDrawer={openDrawer}
        onClose={() => setOpenDrawer(null)}
        onSwitchDrawer={setOpenDrawer}
        mode={mode}
        liveOnly={IS_CLOUD_LIVE_ONLY}
        wsConnected={wsConnected}
        initialSettingsTab={settingsTab}
        onDisconnectLive={handleDisconnectLive}
        nodes={nodes}
        spaces={spaces}
        flows={flows}
        approvals={approvals}
        memoryCards={memoryCards}
        proposals={proposals}
        messages={messages}
        events={events}
        spec={spec}
        hubUrl={hubUrl}
        token={token}
        showRawCodes={showRawCodes}
        selectedNodeId={selectedNodeId}
        onSelectNode={setSelectedNodeId}
        activePhaseByNode={activePhaseByNode}
        chatFocusSignal={chatFocusSignal}
        teamFeedFocusSignal={teamFeedFocusSignal}
        initialNodeSubTab={activeNodeSubTab}
        recordsFocusSignal={recordsFocusSignal}
        metaFocusSignal={metaFocusSignal}
        onNodeSubTabChange={setActiveNodeSubTab}
        nodeRecords={nodeRecordsMap[selectedNodeId]?.items ?? []}
        nodeRecordsLoading={Boolean(nodeRecordsMap[selectedNodeId]?.loading)}
        nodeRecordsHasMore={Boolean(nodeRecordsMap[selectedNodeId]?.hasMore)}
        nodeRecordsNextBeforeSeq={nodeRecordsMap[selectedNodeId]?.nextBeforeSeq ?? null}
        onRefreshNodeRecords={(nid) => fetchNodeRecords(nid, { silent: false })}
        onLoadMoreNodeRecords={(nid, beforeSeq) =>
          fetchNodeRecords(nid, { beforeSeq, append: true, silent: false })
        }
        avatarBindings={avatarBindings}
        avatarPickerFocusSignal={avatarPickerFocusSignal}
        spritePacks={spritePacks}
        spriteClipUrls={spriteClipUrls}
        onOpenSpritePackManager={handleOpenSpritePackManager}
        glbModels={glbModels}
        glbModelUrls={glbModelUrls}
        onImportGlbFile={handleImportGlbFile}
        onRotateGlbYaw={handleRotateGlbYaw}
        onDeleteGlbModel={handleDeleteGlbModel}
        onUpdateNodeAvatar={handleUpdateNodeAvatar}
        onUpdateWorkstationAvatar={handleUpdateWorkstationAvatar}
        floorplan={floorplan}
        extDocVersion={extDocVersion}
        extSyncStatus={extSyncStatus}
        extLastSavedAt={extLastSavedAt}
        onReloadFloorplanFromEngine={() => reloadFloorplanFromEngine(undefined, undefined, false)}
        onForceSaveFloorplan={() => persistFloorplanDoc(floorplan, true)}
        worldGuardrails={worldGuardrails}
        onToggleAutonomyPaused={handleToggleAutonomyPaused}
        onToggleRequireIndependentVerify={handleToggleRequireIndependentVerify}
        onSaveDailyCostLimits={handleSaveDailyCostLimits}
        onRefreshGuardrails={handleRefreshGuardrails}
        onSetNodeBudgetOverride={handleSetNodeBudgetOverride}
        worldWebhooks={worldWebhooks}
        onSaveWebhooks={handleSaveWebhooks}
        onTestWebhooks={handleTestWebhooks}
        activeWorldSkinId={activeWorldSkinId}
        onChangeWorldSkin={handleChangeWorldSkin}
        onTickWorldLaws={handleTickWorldLaws}
        worldSkills={worldSkills}
        onDeleteSkill={handleDeleteSkill}
        perspectiveMode={perspectiveMode}
        participantName={participantName}
        onChangePerspective={handleChangePerspective}
        onCommitShellChange={handleCommitShellChange}
        onFitViewport={handleFitActiveViewport}
        onClearSelectedComponent={() => setSelectedComponentId(null)}
        selectedComponent={selectedComponent}
        onUpdateComponent={handleUpdateComponent}
        onDuplicateComponent={handleDuplicateComponent}
        onDeleteComponent={handleDeleteComponent}
        onSendChat={handleSendChat}
        onWakeNode={handleWakeNode}
        onRecoverNode={handleRecoverNode}
        onCancelNodeTurn={handleCancelNodeTurn}
        onDrainNode={handleDrainNode}
        onUndrainNode={handleUndrainNode}
        drainingNodeIds={drainingNodeIds}
        onWakeAllSleeping={handleWakeAllSleeping}
        onUpdateMetric={handleUpdateMetric}
        onResolveApproval={handleResolveApproval}
        onPatchNodeMeta={handlePatchNodeMeta}
        onOffboardNode={handleOffboardNode}
        onDemoTriggerApproval={handleDemoTriggerApproval}
        onPatchCard={handlePatchCard}
        onDeleteCard={handleDeleteCard}
        onProposeEvolution={handleProposeEvolution}
        onResolveProposal={handleResolveProposal}
        onRollbackProposal={handleRollbackProposal}
        onDeleteProposal={handleDeleteProposal}
        onCreateFlow={handleCreateFlow}
        onDeleteFlow={handleDeleteFlow}
        onSaveConnection={handleSaveConnection}
        agentProfilesMap={agentProfilesMap}
        onOpenConnectionKit={handleOpenConnectionKit}
        nodeSecurityMap={nodeSecurityMap}
        nodePricingMap={nodePricingMap}
        scheduledTasks={scheduledTasks}
        nodeRelationsMap={nodeRelationsMap}
        onSaveNodeSecurity={handleSaveNodeSecurity}
        onSaveNodePricing={handleSaveNodePricing}
        onCreateSchedule={handleCreateSchedule}
        onPatchSchedule={handlePatchSchedule}
        onCancelSchedule={handleCancelSchedule}
        onUpsertRelation={handleUpsertRelation}
        onReflectRelation={handleReflectRelation}
        onToggleSpaceMembership={handleToggleSpaceMembership}
        goals={goals}
        worldDigest={worldDigest}
        onRefreshWorldDigest={handleRefreshWorldDigest}
        worldArtifacts={worldArtifacts}
        onDeleteArtifact={handleDeleteArtifact}
        onRefreshGoals={handleRefreshGoals}
        onCreateGoal={handleCreateGoal}
        onLaunchUnattendedMission={handleLaunchUnattendedMission}
        onPlanGoal={handlePlanGoal}
        onCreateRecurringGoal={handleCreateRecurringGoal}
        onAddSubtask={handleAddSubtask}
        onAdvanceGoal={handleAdvanceGoal}
        onDistillKnowledge={handleDistillKnowledge}
      />
      )}

      {/* FULLSCREEN HUMAN-READABLE BOSS WORK OVERVIEW */}
      {workspaceView === 'overview' && (
        <WorkOverviewPanel
          nodes={nodes}
          goals={goals}
          messages={messages}
          approvals={approvals}
          worldArtifacts={worldArtifacts}
          avatarBindings={avatarBindings}
          worldGuardrails={worldGuardrails}
          onToggleSensoryLlmDispatch={handleToggleSensoryLlmDispatch}
          onWakeNode={handleWakeNode}
          onWakeAllSleeping={handleWakeAllSleeping}
          onOpenNodeChat={(nid) => {
            setSelectedNodeId(nid);
            setWorkspaceView('world');
            setOpenDrawer('chat');
            setChatFocusSignal((n) => n + 1);
          }}
          onOpenKanban={(subtaskId) => {
            setWorkspaceView('kanban');
            if (subtaskId) {
              setKanbanFocus({ subtaskId, openQuickGoal: false, seq: Date.now() });
            }
          }}
          onOpenQuickGoal={() => {
            setWorkspaceView('kanban');
            setKanbanFocus({ subtaskId: null, openQuickGoal: true, seq: Date.now() });
          }}
          onResolveApproval={handleResolveApproval}
        />
      )}

      {/* FULLSCREEN DEDICATED AI TASK KANBAN WORKSPACE (100% OPAQUE, ZERO 2D BLEED-THROUGH) */}
      {workspaceView === 'kanban' && (
        <div
          style={{
            position: 'fixed',
            inset: 0,
            paddingTop: 68,
            boxSizing: 'border-box',
            zIndex: 26,
            background: 'var(--bg-canvas)',
            display: 'flex',
            flexDirection: 'column',
          }}
        >
          <TaskKanbanView
            mode={mode}
            goals={goals}
            nodes={nodes}
            spaces={spaces}
            avatarBindings={avatarBindings}
            activePhaseByNode={activePhaseByNode}
            activeTurnByNode={activeTurnByNode}
            worldArtifacts={worldArtifacts}
            subtaskProgressMap={subtaskProgressMap}
            onRefreshGoals={handleRefreshGoals}
            onAdvanceGoal={handleAdvanceGoal}
            onLaunchUnattendedMission={handleLaunchUnattendedMission}
            onAddSubtask={handleAddSubtask}
            onPatchSubtask={handlePatchSubtask}
            onPlanGoal={handlePlanGoal}
            focusRequest={kanbanFocus}
          />
        </div>
      )}

      {/* FULLSCREEN HIPPOCAMPUS NEURAL MEMORY & SKILL MIND-MAP WORKSPACE */}
      {workspaceView === 'brain' && (
        <HippocampusBrainView
          cards={memoryCards}
          proposals={proposals}
          nodes={nodes}
          avatarBindings={avatarBindings}
          showRawCodes={showRawCodes}
          hubUrl={mode === 'live' ? hubUrl : undefined}
          token={mode === 'live' ? token : undefined}
          worldSkills={worldSkills}
          onDeleteSkill={handleDeleteSkill}
          onPatchCard={handlePatchCard}
          onDeleteCard={handleDeleteCard}
          onProposeEvolution={handleProposeEvolution}
          onResolveProposal={handleResolveProposal}
          onRollbackProposal={handleRollbackProposal}
          onDeleteProposal={handleDeleteProposal}
          onDistillKnowledge={handleDistillKnowledge}
          onOpenNodeInspector={(nid) => {
            setSelectedNodeId(nid);
            setWorkspaceView('world');
            setOpenDrawer('chat');
            setMetaFocusSignal((n) => n + 1);
          }}
        />
      )}

      {/* FULLSCREEN HOURLY / DAILY AGENT USAGE ANALYTICS & CIRCUIT BREAKER WORKSPACE */}
      {workspaceView === 'usage' && (
        <UsageAnalyticsView
          mode={mode}
          nodes={nodes}
          avatarBindings={avatarBindings}
          onFetchUsage={handleFetchWorldUsage}
          onSetBudgetOverride={handleSetNodeBudgetOverride}
          onUpdateDailyBudget={handleUpdateNodeDailyBudget}
          onRecoverNode={handleRecoverNode}
          onUpdatePricing={handleUpdateNodePricing}
          onUpdateDispatchWeight={handleUpdateNodeDispatchWeight}
          onUpdateRuntimeControl={handleUpdateNodeRuntimeControl}
          onOpenNodeInspector={(nid) => {
            setSelectedNodeId(nid);
            setWorkspaceView('world');
            setOpenDrawer('chat');
            setMetaFocusSignal((n) => n + 1);
          }}
          refreshSeq={usageRefreshSeq}
        />
      )}

      {/* EMPLOYEE REGISTRATION & 3-MODE LAUNCH KIT MODAL */}
      <RegisterEmployeeModal
        open={registerModal.open}
        mode={mode}
        hubUrl={hubUrl}
        authToken={token}
        nodes={nodes}
        spaces={spaces}
        spawnWorldPos={registerModal.worldPos}
        inspectNode={
          registerModal.inspectNodeId
            ? (nodes.find((n) => n.node_id === registerModal.inspectNodeId) ?? null)
            : null
        }
        inspectProfile={
          registerModal.inspectNodeId
            ? (agentProfilesMap[registerModal.inspectNodeId] ??
                inferFallbackAgentProfile(registerModal.inspectNodeId))
            : null
        }
        inspectDisplayName={
          registerModal.inspectNodeId
            ? avatarBindings[registerModal.inspectNodeId]?.display_name ||
              getNodeDisplayProfile(
                registerModal.inspectNodeId,
                nodes.find((n) => n.node_id === registerModal.inspectNodeId)?.core_payload.essence,
              ).displayName
            : null
        }
        spritePacks={spritePacks}
        spriteClipUrls={spriteClipUrls}
        onOpenSpritePackManager={(onSelectPack) =>
          handleOpenSpritePackManager(onSelectPack, '新入职员工')
        }
        glbModels={glbModels}
        glbModelUrls={glbModelUrls}
        onImportGlbFile={handleImportGlbFile}
        onRotateGlbYaw={handleRotateGlbYaw}
        onDeleteGlbModel={handleDeleteGlbModel}
        onClose={() => setRegisterModal({ open: false, worldPos: null, inspectNodeId: null })}
        onSubmit={handleRegisterEmployee}
      />

      {/* LOCAL SPRITE-SHEET ACTION PACK STUDIO MODAL (MULTI-DEVICE /V1/EXT + INDEXEDDB) */}
      <SpritePackManagerModal
        open={spritePackModal.open}
        packs={spritePacks}
        clipUrls={spriteClipUrls}
        initialPackId={spritePackModal.initialPackId}
        bindTargetLabel={spritePackModal.bindTargetLabel}
        syncMode={spriteSyncMode}
        syncTransport={activeSpriteSyncTransport}
        externalSyncMessage={spriteSyncMessage}
        onManifestSynced={(ver) => {
          spriteManifestVersionRef.current = Math.max(spriteManifestVersionRef.current, ver);
        }}
        onRequestManualSync={async () => {
          if (modeRef.current === 'demo' && devSyncAvailableRef.current) {
            await pullDevSandboxDocs(true);
          } else {
            await syncSpritePacksNow({ force: true, silent: false });
          }
        }}
        onClose={() => setSpritePackModal({ open: false })}
        onPacksMutated={handleSpritePacksMutated}
        onBindPack={spritePackModal.onBindPack}
        onNotify={pushToast}
      />

      {/* SLEEK INLINE WHITEBOARD MEMO MODAL (mem_scope = 2 GLOBAL SHARED MEMORY) */}
      {whiteboardModal && (
        <div
          className="modal-backdrop"
          role="dialog"
          aria-modal="true"
          aria-label={whiteboardModal.label}
          onClick={() => setWhiteboardModal(null)}
        >
          <div className="modal-card whiteboard-modal" onClick={(e) => e.stopPropagation()}>
            <div className="whiteboard-modal-head">
              <div>
                <div className="whiteboard-modal-title">
                  <Pin size={14} className="accent-cyan" />
                  <span>{whiteboardModal.label}</span>
                  <span className="badge tone-blue mono">mem_scope=2</span>
                </div>
                <div className="card-subtitle">
                  团队全局共享记忆公告板 · 所有节点均可检索共识
                </div>
              </div>
              <button
                type="button"
                className="icon-btn"
                onClick={() => setWhiteboardModal(null)}
                title="关闭白板 (Esc)"
              >
                <X size={15} />
              </button>
            </div>

            <div className="whiteboard-notes-list">
              {globalMemoryNotes.length === 0 ? (
                <div className="empty-hint">
                  白板当前空置，输入下方 1 行团队公告即可钉选至全局共享记忆。
                </div>
              ) : (
                globalMemoryNotes.map((card, idx) => (
                  <div
                    key={card.card_id}
                    className={`whiteboard-note-item note-stripe-${idx % 4}`}
                  >
                    <div className="whiteboard-note-text">{card.summary}</div>
                    <div className="whiteboard-note-meta mono">
                      <span>{card.card_id}</span>
                      <span>
                        {card.pinned ? 'PINNED · ' : ''}
                        {new Date(card.created_at * 1000).toLocaleTimeString()}
                      </span>
                    </div>
                  </div>
                ))
              )}
            </div>

            <form className="whiteboard-form" onSubmit={(e) => void handlePinWhiteboardNote(e)}>
              <input
                className="input"
                style={{ flex: 1 }}
                autoFocus
                maxLength={140}
                value={whiteboardInput}
                onChange={(e) => setWhiteboardInput(e.target.value)}
                placeholder="输入 1 行团队公告并钉选至 mem_scope=2 (op=303)..."
              />
              <button
                type="submit"
                className="btn btn-primary btn-sm"
                disabled={!whiteboardInput.trim() || whiteboardSubmitting}
              >
                <Pin size={12} />
                钉选公告
              </button>
            </form>
          </div>
        </div>
      )}

      {/* RIGHT-CLICK FROSTED-GLASS CONTEXT MENU (CLAMPED INSIDE VIEWPORT) */}
      {contextMenu && (() => {
        const vw = typeof window !== 'undefined' ? window.innerWidth : 1440;
        const vh = typeof window !== 'undefined' ? window.innerHeight : 900;
        const menuW = 248;
        const menuH = contextMenu.kind === 'actor' ? 556 : 454;
        const left = Math.max(10, Math.min(vw - menuW - 10, contextMenu.x));
        const top = Math.max(10, Math.min(vh - menuH - 10, contextMenu.y));

        if (contextMenu.kind === 'actor') {
          const targetNode = nodes.find((n) => n.node_id === contextMenu.nodeId);
          const profile = getNodeDisplayProfile(
            contextMenu.nodeId,
            targetNode?.core_payload.essence,
          );
          const actorName =
            avatarBindings[contextMenu.nodeId]?.display_name ||
            profile.shortName ||
            contextMenu.nodeId;
          const curLocKind: EmployeeLocationKind =
            employeeLocations[contextMenu.nodeId]?.kind ?? 'workstation';
          const runAndCloseActor = (fn: () => void) => {
            fn();
            setContextMenu(null);
          };

          const quickPerformActions: Array<{
            slot: SpriteActionSlot;
            icon: string;
            label: string;
            durationMs: number;
            hint: string;
          }> = [
            { slot: 'celebrate', icon: '🎉', label: '庆祝', durationMs: 6500, hint: '欢呼撒花庆祝 6.5s' },
            { slot: 'play', icon: '✨', label: '才艺', durationMs: 6500, hint: '连续点击轮播才艺动作（如蓝鲸现世/优雅舞/宅舞）' },
            { slot: 'thinking', icon: '🤔', label: '思考', durationMs: 6500, hint: '进入深度思考动作 6.5s' },
            { slot: 'coffee', icon: '☕', label: '干饭', durationMs: 6500, hint: '喝咖啡/吃零食补充能量 6.5s' },
            { slot: 'click', icon: '👋', label: '互动', durationMs: 6500, hint: '连续点击轮播 4 种戳一戳互动反应' },
            { slot: 'sleeping', icon: '😴', label: '小憩', durationMs: 7000, hint: '眯眼打盹小憩 7s' },
          ];

          return (
            <div
              className="ctx-menu glass-pill"
              role="menu"
              style={{ left: `${left}px`, top: `${top}px` }}
              onPointerDown={(e) => e.stopPropagation()}
              onContextMenu={(e) => e.preventDefault()}
            >
              <div className="ctx-menu-header">
                <span className="ctx-menu-title">{actorName}</span>
                <span className="ctx-menu-tag mono">{contextMenu.nodeId}</span>
              </div>
              <button
                type="button"
                className="ctx-menu-item primary"
                onClick={() =>
                  runAndCloseActor(() => handleOpenNodeRecords(contextMenu.nodeId))
                }
              >
                <Brain size={13} />
                <span>📜 查看生命轨迹</span>
              </button>
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() =>
                  runAndCloseActor(() => handleOpenNodeMeta(contextMenu.nodeId))
                }
              >
                <Settings size={13} />
                <span>⚙️ 管理员工 Meta</span>
              </button>
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() =>
                  runAndCloseActor(() => handleOpenConnectionKit(contextMenu.nodeId))
                }
              >
                <Plug size={13} />
                <span>🔌 接入与启动命令</span>
              </button>
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() =>
                  runAndCloseActor(() => {
                    setSelectedNodeId(contextMenu.nodeId);
                    setOpenDrawer('chat');
                    setChatFocusSignal((n) => n + 1);
                  })
                }
              >
                <MessageSquare size={13} />
                <span>打开对话终端</span>
              </button>
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() =>
                  runAndCloseActor(() => {
                    if (drainingNodeIds[contextMenu.nodeId]) {
                      void handleUndrainNode(contextMenu.nodeId);
                    } else {
                      void handleDrainNode(contextMenu.nodeId);
                    }
                  })
                }
              >
                <span>{drainingNodeIds[contextMenu.nodeId] ? '▶️ 恢复接单（取消交接排空）' : '📦 提前交接 / 准备下班离线'}</span>
              </button>
              <div className="ctx-menu-sep" />
              {targetNode?.lifecycle_state === 5 ? (
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() => runAndCloseActor(() => void handleWakeNode(contextMenu.nodeId))}
                >
                  <Sun size={13} />
                  <span>☀️ 唤醒员工（当前休眠 · 动作与指令已拦截）</span>
                </button>
              ) : targetNode?.lifecycle_state === 1 ? (
                <div style={{ padding: '6px 12px', fontSize: 11.5, opacity: 0.72 }}>
                  ⚫ 当前已离线 · 所有动作与指令已拦截
                </div>
              ) : (
                <div className="ctx-action-section">
                  <div className="ctx-material-label">🎭 立即表演动作</div>
                  <div className="ctx-action-grid">
                    {quickPerformActions.map((act) => (
                      <button
                        key={act.slot}
                        type="button"
                        className="ctx-action-pill"
                        title={act.hint}
                        onClick={() =>
                          runAndCloseActor(() =>
                            handleTriggerShelterAction(
                              contextMenu.nodeId,
                              act.slot,
                              act.durationMs,
                            ),
                          )
                        }
                      >
                        <span className="ctx-action-icon">{act.icon}</span>
                        <span>{act.label}</span>
                      </button>
                    ))}
                  </div>
                </div>
              )}
              <div className="ctx-menu-sep" />
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() =>
                  runAndCloseActor(() => {
                    setSelectedNodeId(contextMenu.nodeId);
                    setOpenDrawer('chat');
                    setAvatarPickerFocusSignal((n) => n + 1);
                  })
                }
              >
                <Sparkles size={13} />
                <span>更换人物形象 / 动作包</span>
              </button>
              <div className="ctx-menu-sep" />
              {curLocKind !== 'meeting' && (
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndCloseActor(() => handleMoveEmployee(contextMenu.nodeId, 'meeting'))
                  }
                >
                  <Users size={13} />
                  <span>前往玻璃会议室</span>
                </button>
              )}
              {curLocKind !== 'coffee' && (
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndCloseActor(() => handleMoveEmployee(contextMenu.nodeId, 'coffee'))
                  }
                >
                  <Coffee size={13} />
                  <span>去茶水休息室小憩</span>
                </button>
              )}
              {curLocKind !== 'workstation' && (
                <button
                  type="button"
                  className="ctx-menu-item primary"
                  onClick={() =>
                    runAndCloseActor(() => handleMoveEmployee(contextMenu.nodeId, 'workstation'))
                  }
                >
                  <Home size={13} />
                  <span>回到办公区工位</span>
                </button>
              )}
            </div>
          );
        }

        if (contextMenu.kind === 'canvas') {
          const spawnAt = (type: FloorplanComponentType) => {
            handleSpawnComponent(type, { x: contextMenu.worldX, y: contextMenu.worldY });
            setContextMenu(null);
          };
          return (
            <div
              className="ctx-menu glass-pill"
              role="menu"
              style={{ left: `${left}px`, top: `${top}px` }}
              onPointerDown={(e) => e.stopPropagation()}
              onContextMenu={(e) => e.preventDefault()}
            >
              <div className="ctx-menu-header mono">
                画布操作 · ({contextMenu.worldX}, {contextMenu.worldY})
              </div>
              <button
                type="button"
                className="ctx-menu-item primary"
                onClick={() => {
                  setRegisterModal({
                    open: true,
                    worldPos: { x: contextMenu.worldX, y: contextMenu.worldY },
                  });
                  setContextMenu(null);
                }}
              >
                <UserPlus size={13} />
                <span>+ 注册/添加新员工</span>
              </button>
              <div className="ctx-menu-sep" />
              <button type="button" className="ctx-menu-item" onClick={() => spawnAt('workstation')}>
                <Plus size={13} />
                <span>在此处添加办公位</span>
              </button>
              <button type="button" className="ctx-menu-item" onClick={() => spawnAt('room_zone')}>
                <Layers size={13} />
                <span>在此处划定区域</span>
              </button>
              <button type="button" className="ctx-menu-item" onClick={() => spawnAt('coffee_bar')}>
                <Sparkles size={13} />
                <span>在此处添加咖啡吧台</span>
              </button>
              <button type="button" className="ctx-menu-item" onClick={() => spawnAt('lamp_floor')}>
                <Sun size={13} />
                <span>在此处添加落地灯</span>
              </button>
              <div className="ctx-menu-sep" />
              <button
                type="button"
                className="ctx-menu-item"
                onClick={() => {
                  handleFitActiveViewport();
                  setContextMenu(null);
                }}
              >
                <Maximize2 size={13} />
                <span>适配全图 (FIT)</span>
              </button>
            </div>
          );
        }

        const comp = floorplan.components.find((c) => c.id === contextMenu.compId);
        if (!comp) return null;
        const meta = getCatalogItem(comp.type);
        const isInteractiveFurnishing =
          comp.type === 'coffee_bar' ||
          comp.type === 'lounge_sofa' ||
          comp.type === 'plant_decor' ||
          comp.type === 'lamp_floor' ||
          comp.type === 'whiteboard' ||
          comp.type === 'memory_vault' ||
          comp.type === 'approval_beacon' ||
          comp.type === 'meeting_table';

        const runAndClose = (fn: () => void) => {
          fn();
          setContextMenu(null);
        };

        return (
          <div
            className="ctx-menu glass-pill"
            role="menu"
            style={{ left: `${left}px`, top: `${top}px` }}
            onPointerDown={(e) => e.stopPropagation()}
            onContextMenu={(e) => e.preventDefault()}
          >
            <div className="ctx-menu-header">
              <span className="ctx-menu-title">{comp.label}</span>
              <span className="ctx-menu-tag mono">{meta.shortTag}</span>
            </div>

            {comp.type === 'workstation' && (() => {
              const boundNodeId = comp.bind_node_id;
              const boundNode = boundNodeId ? nodes.find((n) => n.node_id === boundNodeId) : null;
              const canWalk = Boolean(boundNodeId && (!boundNode || boundNode.lifecycle_state !== 6));
              const curLocKind: EmployeeLocationKind = boundNodeId
                ? (employeeLocations[boundNodeId]?.kind ?? 'workstation')
                : 'workstation';

              return (
              <>
                {comp.bind_node_id && (
                  <>
                    <button
                      type="button"
                      className="ctx-menu-item primary"
                      onClick={() =>
                        runAndClose(() => handleOpenNodeRecords(comp.bind_node_id!))
                      }
                    >
                      <Brain size={13} />
                      <span>🧠 查看思考与记录</span>
                    </button>
                    <button
                      type="button"
                      className="ctx-menu-item"
                      onClick={() =>
                        runAndClose(() => handleOpenNodeMeta(comp.bind_node_id!))
                      }
                    >
                      <Settings size={13} />
                      <span>⚙️ 管理员工 Meta</span>
                    </button>
                  </>
                )}
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndClose(() => {
                      if (comp.bind_node_id) setSelectedNodeId(comp.bind_node_id);
                      setOpenDrawer('chat');
                      setChatFocusSignal((n) => n + 1);
                    })
                  }
                >
                  <MessageSquare size={13} />
                  <span>打开对话终端</span>
                </button>
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndClose(() => {
                      setSelectedComponentId(comp.id);
                      setOpenDrawer('inspector');
                      setAvatarPickerFocusSignal((n) => n + 1);
                    })
                  }
                >
                  <Sparkles size={13} />
                  <span>更换人物形象</span>
                </button>
                {canWalk && boundNodeId && (
                  <>
                    <div className="ctx-menu-sep" />
                    {curLocKind !== 'meeting' && (
                      <button
                        type="button"
                        className="ctx-menu-item"
                        onClick={() =>
                          runAndClose(() => handleMoveEmployee(boundNodeId, 'meeting'))
                        }
                      >
                        <Users size={13} />
                        <span>前往会议室</span>
                      </button>
                    )}
                    {curLocKind !== 'coffee' && (
                      <button
                        type="button"
                        className="ctx-menu-item"
                        onClick={() =>
                          runAndClose(() => handleMoveEmployee(boundNodeId, 'coffee'))
                        }
                      >
                        <Coffee size={13} />
                        <span>去茶水间休息</span>
                      </button>
                    )}
                    {curLocKind !== 'workstation' && (
                      <button
                        type="button"
                        className="ctx-menu-item primary"
                        onClick={() =>
                          runAndClose(() => handleMoveEmployee(boundNodeId, 'workstation'))
                        }
                      >
                        <Home size={13} />
                        <span>回到工位</span>
                      </button>
                    )}
                    <div className="ctx-menu-sep" />
                  </>
                )}
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() => runAndClose(() => handleRotateComponent(comp.id))}
                >
                  <RotateCw size={13} />
                  <span>旋转 90°</span>
                  <span className="ctx-kbd mono">R</span>
                </button>
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() => runAndClose(() => handleDuplicateComponent(comp.id))}
                >
                  <Copy size={13} />
                  <span>复制工位</span>
                </button>
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndClose(() => {
                      setSelectedComponentId(comp.id);
                      setOpenDrawer('inspector');
                    })
                  }
                >
                  <Settings size={13} />
                  <span>属性与绑定</span>
                </button>
                <div className="ctx-menu-sep" />
                <button
                  type="button"
                  className="ctx-menu-item danger"
                  onClick={() => runAndClose(() => handleDeleteComponent(comp.id))}
                >
                  <Trash2 size={13} />
                  <span>删除组件</span>
                  <span className="ctx-kbd mono">Del</span>
                </button>
              </>
              );
            })()}

            {comp.type === 'room_zone' && (
              <>
                <div className="ctx-material-section">
                  <div className="ctx-material-label">切换材质</div>
                  <div className="ctx-material-pills">
                    {FLOOR_MATERIALS.map((mat) => {
                      const active = (comp.floor_material ?? 'wood') === mat.id;
                      const shortName =
                        mat.id === 'wood'
                          ? '原木'
                          : mat.id === 'carpet'
                            ? '地毯'
                            : mat.id === 'tile'
                              ? '瓷砖'
                              : '机房';
                      return (
                        <button
                          key={mat.id}
                          type="button"
                          className={`ctx-mat-pill ${active ? 'active' : ''}`}
                          onClick={() =>
                            runAndClose(() => {
                              handleUpdateComponent(comp.id, {
                                floor_material: mat.id as FloorMaterial,
                              });
                              pushToast(`${comp.label} 已切换为${mat.name}`, 'cyan');
                            })
                          }
                        >
                          <span
                            className="ctx-mat-dot"
                            style={{
                              background: theme === 'dark' ? mat.swatchDark : mat.swatchLight,
                            }}
                          />
                          {shortName}
                        </button>
                      );
                    })}
                  </div>
                </div>
                <div className="ctx-menu-sep" />
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() => runAndClose(() => handleDuplicateComponent(comp.id))}
                >
                  <Copy size={13} />
                  <span>复制区域</span>
                </button>
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndClose(() => {
                      setSelectedComponentId(comp.id);
                      setOpenDrawer('inspector');
                    })
                  }
                >
                  <Settings size={13} />
                  <span>属性与绑定</span>
                </button>
                <div className="ctx-menu-sep" />
                <button
                  type="button"
                  className="ctx-menu-item danger"
                  onClick={() => runAndClose(() => handleDeleteComponent(comp.id))}
                >
                  <Trash2 size={13} />
                  <span>删除区域</span>
                  <span className="ctx-kbd mono">Del</span>
                </button>
              </>
            )}

            {comp.type !== 'workstation' && comp.type !== 'room_zone' && (
              <>
                {mode === 'demo' && comp.type === 'meeting_table' && (
                  <>
                    <button
                      type="button"
                      className="ctx-menu-item primary"
                      onClick={() => runAndClose(() => handleGatherAllToMeeting(comp.id))}
                    >
                      <Users size={13} />
                      <span>召集全员开会</span>
                    </button>
                    <button
                      type="button"
                      className="ctx-menu-item"
                      onClick={() => runAndClose(() => handleDismissMeeting())}
                    >
                      <Home size={13} />
                      <span>散会回工位</span>
                    </button>
                    <div className="ctx-menu-sep" />
                  </>
                )}
                {blueprintMode === 'run' && isInteractiveFurnishing && (
                  <button
                    type="button"
                    className="ctx-menu-item primary"
                    onClick={() => runAndClose(() => handleActivateComponent(comp))}
                  >
                    <Sparkles size={13} />
                    <span>触发互动</span>
                  </button>
                )}
                {meta.rotatable && (
                  <button
                    type="button"
                    className="ctx-menu-item"
                    onClick={() => runAndClose(() => handleRotateComponent(comp.id))}
                  >
                    <RotateCw size={13} />
                    <span>旋转 90°</span>
                    <span className="ctx-kbd mono">R</span>
                  </button>
                )}
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() => runAndClose(() => handleDuplicateComponent(comp.id))}
                >
                  <Copy size={13} />
                  <span>复制组件</span>
                </button>
                <button
                  type="button"
                  className="ctx-menu-item"
                  onClick={() =>
                    runAndClose(() => {
                      setSelectedComponentId(comp.id);
                      setOpenDrawer('inspector');
                    })
                  }
                >
                  <Settings size={13} />
                  <span>属性检查</span>
                </button>
                <div className="ctx-menu-sep" />
                <button
                  type="button"
                  className="ctx-menu-item danger"
                  onClick={() => runAndClose(() => handleDeleteComponent(comp.id))}
                >
                  <Trash2 size={13} />
                  <span>删除组件</span>
                  <span className="ctx-kbd mono">Del</span>
                </button>
              </>
            )}
          </div>
        );
      })()}

      {/* CLOUD LIVE-ONLY AUTH ONBOARDING GATE (shown on new devices before token is saved) */}
      {IS_CLOUD_LIVE_ONLY && !liveAuthed && (
        <div className="live-auth-backdrop" role="dialog" aria-modal="true" aria-label="连接 Khora 云端引擎">
          <div className="live-auth-card">
            <div className="live-auth-head">
              <div style={{ display: 'flex', alignItems: 'center', gap: 9 }}>
                <span className="hud-brand-hex" />
                <div className="live-auth-title">连接 Khora 云端工作室</div>
              </div>
              <span className="badge tone-emerald">云端直连</span>
            </div>

            <div className="live-auth-sub">
              输入管理员或访客访问令牌，即可同步多楼层工作楼布局、员工状态与实时协作对话。
            </div>

            <form
              onSubmit={(e) => {
                e.preventDefault();
                const targetUrl = (authGateUrl || hubUrl).trim();
                const targetTok = authGateToken.trim();
                if (!targetTok) {
                  setAuthGateError('请粘贴访问令牌（kha_... 或 khc_...）');
                  return;
                }
                setAuthGateBusy(true);
                setAuthGateError(null);
                void handleSaveConnection(targetUrl, targetTok).finally(() => {
                  setAuthGateBusy(false);
                });
              }}
              style={{ display: 'flex', flexDirection: 'column', gap: 10 }}
            >
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                <span>Hub 地址（支持任意跨域 IP / 域名直连，留空跟随当前访问地址）</span>
                <input
                  className="input mono"
                  value={authGateUrl || hubUrl}
                  onChange={(e) => setAuthGateUrl(e.target.value)}
                  placeholder="http://127.0.0.1:18780"
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 12 }}>
                <span>访问令牌（Admin 令牌 kha_... 可添加与管理员工）</span>
                <input
                  type="password"
                  className="input mono"
                  autoFocus
                  value={authGateToken}
                  onChange={(e) => setAuthGateToken(e.target.value)}
                  placeholder="粘贴 kha_... 或 khc_... 访问令牌"
                />
              </label>

              {authGateError && <div className="live-auth-error">{authGateError}</div>}

              <button
                type="submit"
                className="btn btn-primary"
                disabled={authGateBusy}
                style={{ justifyContent: 'center', marginTop: 2 }}
              >
                <Plug size={14} />
                {authGateBusy ? '正在验证并连接引擎...' : '连接并进入工作室'}
              </button>
            </form>

            <div className="settings-guide-box">
              <div className="settings-guide-title">🧭 接入后怎么用（3 步）</div>
              <ol className="settings-guide-list">
                <li>
                  <strong>查看/管理员工</strong>：点底部 <strong>「+ 添加员工」</strong> 可在线签发新 Agent（外部 CLI 或自有 API）。
                </li>
                <li>
                  <strong>实时交互</strong>：点工作楼里的员工即可对话、看思考轨迹和调整档案。
                </li>
                <li>
                  <strong>修改连接或定时任务</strong>：随时点右上角 ⚙️ 打开清晰的 3 标签设置面板。
                </li>
              </ol>
            </div>
          </div>
        </div>
      )}

      {/* SUBTLE FLOATING TOASTS */}
      {toasts.length > 0 && (
        <div className="toast-container">
          {toasts.map((t) => (
            <div key={t.id} className={`toast tone-${t.tone}`}>
              {t.text}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

function summarizeEnvelope(env: Envelope): string {
  const opLabel = lookupEntry(OP_CODE_DICT, env.op, 'OP').label;
  if (env.op === 401) {
    const p = env.p as StateChangePayload;
    const prev = lookupEntry(LIFECYCLE_DICT, p.prev_state).label;
    const next = lookupEntry(LIFECYCLE_DICT, p.next_state).label;
    const reason = lookupEntry(REASON_DICT, p.reason_code).label;
    return `${p.node_id}: ${prev} → ${next} (${reason})`;
  }
  if (env.op === 402) {
    const p = env.p as SpaceMemberPayload;
    return `${p.space_id}: ${p.node_id} ${p.action === 1 ? '加入' : '退出'} (成员数=${p.member_count})`;
  }
  if (env.op === 403) {
    const p = env.p as TurnStreamPayload;
    return `${p.node_id} @ ${p.space_id}: ${p.event_kind === 1 ? '回合结束' : `分片 phase=${p.phase_code}`}`;
  }
  if (env.op === 404) {
    const p = env.p as ApprovalPendingPayload;
    return `${p.node_id} 请求工具 ${p.tool_id} 审批 (${p.approval_id})`;
  }
  if (env.op === 405) {
    const p = env.p as MetricDeltaPayload;
    return `${p.node_id} 指标 ${p.metric_id}: ${p.prev_value} → ${p.next_value}`;
  }
  if (env.op === 406) {
    const p = env.p as ExtDocDeltaPayload;
    return `${p.namespace}/${p.key}: ${p.deleted ? '已删除' : `v${p.version}`}`;
  }
  if (env.op === 407) {
    const p = env.p as WorldStimulusBroadcastPayload;
    if (p.trajectory_kind === 'inner_thought') {
      return `${p.target_node_id} 💭 内心独白`;
    }
    if (p.trajectory_kind === 'step_aside') {
      return `${p.target_node_id} 🦶 自主挪位`;
    }
    if (p.trajectory_kind === 'agent_action') {
      const act = typeof p.data?.action === 'string' ? p.data.action : 'action';
      return `${p.target_node_id} 🎭 自主动作 (${act})`;
    }
    if (p.trajectory_kind === 'handoff_loop_reminder') {
      const fromId = p.source_node_id ?? 'agent';
      return `⚠️ 高频往返提醒 (${fromId} ↔ ${p.target_node_id} · 未拦截)`;
    }
    if (p.trajectory_kind === 'human_notice') {
      const title = typeof p.data?.title === 'string' ? p.data.title : 'Agent 通知';
      return `🔔 ${p.target_node_id} 主动提醒人类：${title}`;
    }
    const stim = lookupEntry(STIMULUS_KIND_DICT, p.stimulus_kind ?? 0, '刺激').label;
    return `${p.target_node_id} 👁️ ${stim}${p.source_node_id ? ` (${p.source_node_id})` : ''}`;
  }
  return opLabel;
}
