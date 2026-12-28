import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties, MouseEvent as ReactMouseEvent, PointerEvent as ReactPointerEvent } from 'react';
import { Maximize2, Plus, X } from 'lucide-react';
import type {
  ActiveHandoff,
  ApprovalDecision,
  ApprovalPendingPayload,
  BlueprintMode,
  CreateGoalBody,
  CreateSubtaskBody,
  EvolutionProposal,
  FlowEdge,
  GoalWithSubtasks,
  MemoryCard,
  NodeMeta,
  PhaseCode,
  Space,
  WorldStimulusRequest,
} from '../types';
import { LIFECYCLE_DICT, PHASE_CODE_DICT, getNodeDisplayProfile, lookupEntry } from '../dictionary';
import {
  type AvatarBindingsMap,
  getAvatarPresetById,
  resolveAvatarSelection,
} from '../avatarPresets';
import {
  inferBuiltInPresetIdForFallback,
  isLowMemoryMobileBrowser,
} from '../mobileRuntime';
import {
  resolvePackClipVariant,
  type SpriteActionPack,
  type SpriteActionSlot,
} from '../spritePacks';
import type { EmployeeLocationsMap, ViewportState } from './BlueprintFloorplan';
import {
  SHELTER_FLOOR_H,
  SHELTER_ROOM_CATALOG,
  SHELTER_ROOM_INTERIOR_H,
  SHELTER_SLAB_H,
  type ShelterBuildSlot,
  type ShelterDocument,
  type ShelterRoom,
  type ShelterRoomKind,
  addFloorToShelter,
  addRoomToShelter,
  expandShelterWings,
  getEmptyBuildSlots,
  getFloorLabel,
  getFloorTitle,
  getRoomRect,
  getRoomSlotPositions,
  getShelterBounds,
  getShelterRoomCatalogItem,
  removeRoomFromShelter,
} from '../shelterSchema';
import { ShelterActor } from './ShelterActor';
import {
  InRoomMissionPopover,
  type InRoomMissionModalState,
} from './InRoomMissionPopover';
import type { PatchSubtaskBody, SubtaskProgressCheckpoint } from './TaskKanbanView';
import {
  getWorldSkin,
  type WorldArtifactItem,
  type WorldObjectLiveItem,
  type WorldSkinId,
} from '../worldSkins';
import './ShelterSanctuary.css';

export interface ShelterActionTrigger {
  id: number;
  nodeId: string;
  slot: SpriteActionSlot;
  durationMs?: number;
  quip?: string;
}

export interface StepAsideSignal {
  id: number;
  nodeId: string;
  direction: 'left' | 'right' | 'auto';
  awayFromNodeId?: string | null;
}

export interface ThoughtBubbleSignal {
  id: number;
  nodeId: string;
  text: string;
  kind: 'thought' | 'speech';
  durationMs?: number;
  streaming?: boolean;
  interactive?: boolean;
}

export interface ApproachNodeSignal {
  id: number;
  moverNodeId: string;
  targetNodeId: string;
  offsetPx?: number;
}

export interface ShelterSanctuaryProps {
  mode?: 'demo' | 'live';
  theme: 'dark' | 'light';
  blueprintMode: BlueprintMode;
  shelter: ShelterDocument;
  viewport: ViewportState;
  onViewportChange: (next: ViewportState) => void;
  nodes: NodeMeta[];
  spaces: Space[];
  flows: FlowEdge[];
  approvals: ApprovalPendingPayload[];
  memoryCards: MemoryCard[];
  proposals: EvolutionProposal[];
  activePhase?: number;
  activePhaseByNode: Record<string, PhaseCode | undefined>;
  activeHandoff: ActiveHandoff | null;
  selectedNodeId: string | null;
  avatarBindings: AvatarBindingsMap;
  spritePacks: SpriteActionPack[];
  spriteClipUrls: Record<string, string>;
  employeeLocations: EmployeeLocationsMap;
  showRawCodes: boolean;
  actionTrigger?: ShelterActionTrigger | null;
  onSpatialStimulus?: (req: WorldStimulusRequest) => void;
  stepAsideSignal?: StepAsideSignal | null;
  thoughtBubbleSignal?: ThoughtBubbleSignal | null;
  approachNodeSignal?: ApproachNodeSignal | null;
  onSelectNode: (nodeId: string | null) => void;
  onOpenNodeChat: (nodeId: string) => void;
  onOpenTeamFeed?: () => void;
  worldSkinId?: WorldSkinId;
  worldObjects?: WorldObjectLiveItem[];
  goals?: GoalWithSubtasks[];
  worldArtifacts?: WorldArtifactItem[];
  subtaskProgressMap?: Record<string, SubtaskProgressCheckpoint>;
  onPatchSubtask?: (subtaskId: string, patch: PatchSubtaskBody) => Promise<void>;
  onLaunchUnattendedMission?: (input: {
    goal: CreateGoalBody;
    initialSubtask?: CreateSubtaskBody;
    autoPlan?: boolean;
  }) => Promise<void>;
  onAdvanceGoal?: (goalId: string) => Promise<void>;
  onPlanGoal?: (goalId: string) => Promise<void>;
  onResolveApproval?: (approvalId: string, decision: ApprovalDecision) => Promise<void>;
  onOpenKanban?: (subtaskId?: string | null) => void;
  onSelectWorldObject?: (obj: WorldObjectLiveItem) => void;
  onOpenNodeRecords?: (nodeId: string) => void;
  onOpenRoomDrawer: (kind: ShelterRoomKind, room: ShelterRoom) => void;
  onDropActorToRoom: (nodeId: string, room: ShelterRoom) => void;
  onContextMenuActor: (nodeId: string, clientX: number, clientY: number) => void;
  onCommitShelterChange: (next: ShelterDocument, logText?: string) => void;
}

const MIN_ZOOM = 0.35;
const MAX_ZOOM = 2.2;
const WALK_SPEED_PX = 190;
const STROLL_SPEED_PX = 92;
const ELEVATOR_SPEED_PX = 240;
const ACTOR_SIZE_PX = 86;
const ELEVATOR_CABIN_H = 128;
const OCCLUSION_THRESHOLD_PX = 48;
const OCCLUSION_PAIR_COOLDOWN_MS = 6000;

// Cute cycling quips aligned with click variants (variantSeed % 4) & autonomous living sanctuary
const CLICK_QUIPS = [
  '👋 老板好！有什么吩咐~',
  '✨ 干劲满满，随时待命!',
  '😳 诶？！别突然戳我啦~',
  '😤 哼，再戳要加 Token 预算哦!',
] as const;

const CELEBRATE_QUIPS = [
  '🎉 任务搞定啦!',
  '✨ 漂亮交付!',
  '🏆 完美收工~',
  '🌟 Token 满血复活!',
] as const;

const PLAY_QUIPS = [
  '✨ 才艺时间!',
  '🎵 摸鱼放松一下',
  '🌟 灵感舞步!',
  '🎮 小玩一下充个电~',
] as const;

const THINKING_QUIPS = [
  '💭 正在深度思考...',
  '🤔 推演最优方案中',
  '💡 好像有新思路了!',
  '🧠 整理上下文记忆...',
] as const;

const LOUNGE_COFFEE_QUIPS = [
  '☕ 补一口 Token~',
  '🍦 吃口冰淇淋',
  '🧋 续杯冰美式~',
  '🍰 下午茶回血中',
] as const;

const ROOM_COFFEE_QUIPS = [
  '🧋 补充能量中~',
  '☕ 来口咖啡提提神',
  '🍵 喝口茶润润喉~',
  '🍪 偷吃块小饼干',
] as const;

const SLEEP_NAP_QUIPS = [
  '😴 眯一小会儿~',
  '💤 省电充能中...',
  '🌙 快速小憩一下~',
] as const;

interface ActorActionOverride {
  slot: SpriteActionSlot;
  until: number;
  quip?: string;
  source: 'click' | 'manual' | 'celebrate' | 'ambient';
}

export function computeFitShelterViewport(shelter: ShelterDocument): ViewportState {
  const bounds = getShelterBounds(shelter);
  const vw = typeof window !== 'undefined' ? window.innerWidth : 1440;
  const vh = typeof window !== 'undefined' ? window.innerHeight : 900;
  const padX = 110;
  const padTop = 104;
  const padBottom = 138;
  const availW = Math.max(360, vw - padX * 2);
  const availH = Math.max(280, vh - padTop - padBottom);
  const scale = Math.min(availW / (bounds.totalW + 84), availH / (bounds.totalH + 90), 1.12);
  const zoom = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, Number(scale.toFixed(3))));
  const tx = Math.round(vw / 2 - (bounds.totalW / 2) * zoom);
  const ty = Math.round(padTop + availH / 2 - (bounds.totalH / 2) * zoom);
  return { tx, ty, zoom };
}

interface ActorBubbleOverride {
  id: number;
  text: string;
  kind: 'thought' | 'speech';
  until: number;
  streaming?: boolean;
  interactive?: boolean;
}

interface MotionWaypoint {
  x: number;
  y: number;
  phase: 'walk' | 'elevator';
  floorLabel?: string;
  isStroll?: boolean;
  isStepAside?: boolean;
  skipOcclusionCheck?: boolean;
}

interface ActorMotionInternal {
  x: number;
  y: number;
  facing: 'left' | 'right';
  phase: 'idle' | 'walk' | 'elevator';
  isMoving: boolean;
  isStrolling: boolean;
  targetRoomId: string;
  targetX: number;
  targetY: number;
  assignedSlotX: number;
  assignedSlotY: number;
  defaultFacing: 'left' | 'right';
  waypoints: MotionWaypoint[];
  delayRemainingMs: number;
  elevatorFloorLabel: string;
}

interface ActorMotionDisplay {
  facing: 'left' | 'right';
  phase: 'idle' | 'walk' | 'elevator';
  isMoving: boolean;
  isStrolling: boolean;
  elevatorFloorLabel: string;
}

interface ActiveActorDrag {
  nodeId: string;
  pointerId: number;
  startClientX: number;
  startClientY: number;
  lastClientX: number;
  lastTime: number;
  isDragging: boolean;
  worldX: number;
  worldY: number;
  tiltDeg: number;
  hoveredRoomId: string | null;
}

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, v));
}

function getDropBannerText(room: ShelterRoom): string {
  if (room.kind === 'meeting') {
    const sp = room.bind_space_id ? ` · 加入 ${room.bind_space_id}` : '';
    return `松手放入 ${room.label}${sp}`;
  }
  if (room.kind === 'lounge') {
    return `松手去 ${room.label} 小憩充电`;
  }
  if (room.kind === 'bulletin') {
    return `松手派往 ${room.label} 查看/认领公告`;
  }
  if (room.kind === 'office' || room.kind === 'lab') {
    return `松手调岗至 ${room.label}`;
  }
  return `松手派驻至 ${room.label}`;
}

function getShortLifecycleLabel(
  node: NodeMeta,
  isStreamingBusy = false,
): { text: string; tone: string } {
  if ((node.lifecycle_state === 1 || node.lifecycle_state === 4) && node.reason_code === 201) {
    return { text: '欠费停损', tone: 'exhausted' };
  }
  if (isStreamingBusy && node.lifecycle_state === 2) {
    return { text: '执行中', tone: 'busy' };
  }
  switch (node.lifecycle_state) {
    case 2:
      return { text: '就绪', tone: 'ready' };
    case 3:
      return { text: '执行中', tone: 'busy' };
    case 4:
      return { text: '待审批', tone: 'blocked' };
    case 5:
      return { text: '休眠', tone: 'sleeping' };
    case 1:
      return { text: '离线', tone: 'exhausted' };
    default: {
      const entry = lookupEntry(LIFECYCLE_DICT, node.lifecycle_state);
      return { text: entry.label, tone: 'ready' };
    }
  }
}

// ==================== 6 Bespoke 2D Side-View Cutaway Room Interiors ====================

interface RoomInteriorArtProps {
  room: ShelterRoom;
  w: number;
  h: number;
  theme: 'dark' | 'light';
  hasBusyResident: boolean;
  meetingMemberCount: number;
  memoryTierCounts: { hot: number; warm: number; cold: number };
  pendingApprovalCount: number;
  flowCount: number;
}

function RoomInteriorArt({
  room,
  w,
  h,
  theme,
  hasBusyResident,
  meetingMemberCount,
  memoryTierCounts,
  pendingApprovalCount,
  flowCount,
}: RoomInteriorArtProps) {
  const isDark = theme === 'dark';
  const floorY = h;
  const uid = room.id.replace(/[^a-zA-Z0-9_-]/g, '');

  if (room.kind === 'office') {
    const deskCount = Math.max(2, Math.min(4, room.slotSpan * 2));
    const deskW = 72;
    const marginX = 36;
    const usableW = Math.max(deskW, w - marginX * 2);
    const deskStep = deskCount > 1 ? (usableW - deskW) / (deskCount - 1) : 0;

    return (
      <svg
        className="shelter-room-svg"
        viewBox={`0 0 ${w} ${h}`}
        width={w}
        height={h}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={`off-wall-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#1e2736' : '#f8fafc'} />
            <stop offset="68%" stopColor={isDark ? '#192231' : '#f1f5f9'} />
            <stop offset="100%" stopColor={isDark ? '#251f1c' : '#e8dfd4'} />
          </linearGradient>
          <linearGradient id={`off-sky-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#0f1c38' : '#bae6fd'} />
            <stop offset="65%" stopColor={isDark ? '#1d2f4d' : '#e0f2fe'} />
            <stop offset="100%" stopColor={isDark ? '#283652' : '#fef3c7'} />
          </linearGradient>
          <linearGradient id={`off-shaft-${uid}`} x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor={isDark ? 'rgba(56,189,248,0.12)' : 'rgba(254,249,195,0.48)'} />
            <stop offset="100%" stopColor="rgba(255,255,255,0)" />
          </linearGradient>
          <radialGradient id={`off-lamp-${uid}`} cx="50%" cy="30%" r="60%">
            <stop offset="0%" stopColor={isDark ? 'rgba(251,191,36,0.34)' : 'rgba(253,224,71,0.22)'} />
            <stop offset="100%" stopColor="rgba(251,191,36,0)" />
          </radialGradient>
        </defs>

        {/* Wall backdrop */}
        <rect x="0" y="0" width={w} height={h} fill={`url(#off-wall-${uid})`} />

        {/* Panoramic city skyline window */}
        <rect
          x="26"
          y="26"
          width={w - 52}
          height="78"
          rx="4"
          fill={`url(#off-sky-${uid})`}
          stroke={isDark ? '#334155' : '#cbd5e1'}
          strokeWidth="2"
        />
        {/* Distant skyline silhouettes */}
        <g opacity={isDark ? 0.55 : 0.25} fill={isDark ? '#0b1325' : '#64748b'}>
          <rect x="38" y="64" width="24" height="40" />
          <rect x="68" y="50" width="28" height="54" />
          <rect x="104" y="68" width="20" height="36" />
          <rect x={w * 0.42} y="46" width="32" height="58" />
          <rect x={w * 0.52} y="58" width="26" height="46" />
          <rect x={w - 110} y="54" width="30" height="50" />
          <rect x={w - 72} y="66" width="24" height="38" />
        </g>
        {/* Window vertical mullions */}
        {Array.from({ length: Math.max(2, room.slotSpan * 2) }).map((_, i, arr) => {
          const mx = 26 + ((w - 52) * (i + 1)) / (arr.length + 1);
          return (
            <line
              key={i}
              x1={mx}
              y1="26"
              x2={mx}
              y2="104"
              stroke={isDark ? '#334155' : '#ffffff'}
              strokeWidth="2.5"
              opacity={isDark ? 0.85 : 0.9}
            />
          );
        })}
        {/* Diagonal daylight shaft */}
        <polygon
          points={`44,28 ${Math.min(w - 60, 170)},28 ${Math.min(w - 20, 240)},${floorY} 88,${floorY}`}
          fill={`url(#off-shaft-${uid})`}
        />

        {/* Warm wood wainscoting */}
        <rect
          x="0"
          y="112"
          width={w}
          height={h - 112}
          fill={isDark ? '#272220' : '#eadbc8'}
        />
        <line
          x1="0"
          y1="112"
          x2={w}
          y2="112"
          stroke={isDark ? '#443934' : '#d6bfa3'}
          strokeWidth="3"
        />
        {/* Subtle vertical wood paneling lines */}
        {Array.from({ length: Math.floor(w / 28) }).map((_, idx) => (
          <line
            key={idx}
            x1={idx * 28}
            y1="114"
            x2={idx * 28}
            y2={h}
            stroke={isDark ? 'rgba(0,0,0,0.22)' : 'rgba(146,115,82,0.14)'}
            strokeWidth="1"
          />
        ))}

        {/* Warm standing floor lamp at far corner */}
        <g transform={`translate(${w - 30}, 76)`}>
          <ellipse cx="0" cy="24" rx="44" ry="42" fill={`url(#off-lamp-${uid})`} />
          <line x1="0" y1="18" x2="0" y2="100" stroke={isDark ? '#64748b' : '#78716c'} strokeWidth="2.2" />
          <ellipse cx="0" cy="100" rx="10" ry="3" fill={isDark ? '#475569' : '#78716c'} />
          <polygon
            points="-10,18 10,18 6,4 -6,4"
            fill={isDark ? '#fde68a' : '#fef3c7'}
            stroke={isDark ? '#f59e0b' : '#d97706'}
            strokeWidth="1.2"
          />
        </g>

        {/* Potted Monstera Plant on left */}
        <g transform="translate(18, 128)">
          <path d="M6,32 L10,50 L22,50 L26,32 Z" fill={isDark ? '#9a5b3c' : '#d97757'} />
          <ellipse cx="16" cy="32" rx="10.5" ry="2.8" fill={isDark ? '#7c4328' : '#b85c3d'} />
          <path d="M16,32 C8,22 2,12 9,6 C15,10 17,22 16,32 Z" fill="#10b981" />
          <path d="M16,32 C24,20 31,14 26,5 C19,9 16,20 16,32 Z" fill="#059669" />
          <path d="M16,30 C13,18 15,6 19,2 C22,9 20,20 16,30 Z" fill="#34d399" />
        </g>

        {/* Side-view modern desks, curved monitors & ergonomic chairs */}
        {Array.from({ length: deskCount }).map((_, idx) => {
          const dx = marginX + idx * deskStep;
          const deskTopY = floorY - 40;
          return (
            <g key={idx} transform={`translate(${dx}, 0)`}>
              {/* Ergonomic side-view office chair behind desk */}
              <g transform={`translate(${deskW / 2 - 14}, ${floorY - 48})`}>
                <rect x="4" y="0" width="20" height="24" rx="5" fill={isDark ? '#334155' : '#cbd5e1'} />
                <rect x="2" y="23" width="24" height="5" rx="2.5" fill={isDark ? '#475569' : '#94a3b8'} />
                <line x1="14" y1="28" x2="14" y2="44" stroke={isDark ? '#64748b' : '#64748b'} strokeWidth="2.5" />
                <line x1="5" y1="45" x2="23" y2="45" stroke={isDark ? '#64748b' : '#64748b'} strokeWidth="2.5" />
              </g>

              {/* Desk legs & clean white tabletop */}
              <rect x="6" y={deskTopY + 5} width="4" height="35" fill={isDark ? '#475569' : '#94a3b8'} />
              <rect x={deskW - 10} y={deskTopY + 5} width="4" height="35" fill={isDark ? '#475569' : '#94a3b8'} />
              <rect
                x="0"
                y={deskTopY}
                width={deskW}
                height="6"
                rx="2"
                fill={isDark ? '#e2e8f0' : '#ffffff'}
                stroke={isDark ? '#64748b' : '#cbd5e1'}
                strokeWidth="1"
              />

              {/* Curved glowing monitor */}
              <rect
                x={deskW / 2 - 20}
                y={deskTopY - 26}
                width="40"
                height="22"
                rx="3"
                fill={isDark ? '#0b1220' : '#0f172a'}
                stroke={hasBusyResident ? '#38bdf8' : isDark ? '#475569' : '#64748b'}
                strokeWidth="1.5"
              />
              <rect
                x={deskW / 2 - 17}
                y={deskTopY - 23}
                width="34"
                height="16"
                rx="1.5"
                fill={hasBusyResident ? '#0c4a6e' : '#1e293b'}
              />
              {/* Animated code lines on monitor */}
              <rect
                x={deskW / 2 - 14}
                y={deskTopY - 20}
                width={hasBusyResident ? 22 : 14}
                height="2.2"
                rx="1"
                fill="#38bdf8"
                className={hasBusyResident ? 'shelter-svg-pulse' : ''}
              />
              <rect
                x={deskW / 2 - 14}
                y={deskTopY - 15.5}
                width={hasBusyResident ? 27 : 18}
                height="2.2"
                rx="1"
                fill="#34d399"
                opacity="0.9"
                className={hasBusyResident ? 'shelter-svg-pulse-alt' : ''}
              />
              <rect
                x={deskW / 2 - 14}
                y={deskTopY - 11}
                width={hasBusyResident ? 16 : 11}
                height="2.2"
                rx="1"
                fill="#a78bfa"
                opacity="0.85"
              />
              {/* Monitor stand */}
              <rect x={deskW / 2 - 3} y={deskTopY - 4} width="6" height="4" fill={isDark ? '#94a3b8' : '#64748b'} />
            </g>
          );
        })}

        {/* Recessed ceiling LED linear strips */}
        <rect x="44" y="4" width={w - 88} height="3" rx="1.5" fill={isDark ? '#38bdf8' : '#ffffff'} opacity={isDark ? 0.45 : 0.9} />
      </svg>
    );
  }

  if (room.kind === 'meeting') {
    const screenW = Math.min(200, w - 120);
    const screenX = (w - screenW) / 2;
    const tableW = Math.min(260, w - 92);
    const tableX = (w - tableW) / 2;

    return (
      <svg
        className="shelter-room-svg"
        viewBox={`0 0 ${w} ${h}`}
        width={w}
        height={h}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={`mtg-bg-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#122136' : '#f0f9ff'} />
            <stop offset="100%" stopColor={isDark ? '#0e1929' : '#e0f2fe'} />
          </linearGradient>
          <linearGradient id={`mtg-glow-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="rgba(14,165,233,0.22)" />
            <stop offset="100%" stopColor="rgba(14,165,233,0)" />
          </linearGradient>
        </defs>

        <rect x="0" y="0" width={w} height={h} fill={`url(#mtg-bg-${uid})`} />

        {/* Frosted glass partition mullions */}
        {Array.from({ length: Math.max(3, room.slotSpan * 3) }).map((_, i, arr) => {
          const gx = (w * (i + 1)) / (arr.length + 1);
          return (
            <line
              key={i}
              x1={gx}
              y1="0"
              x2={gx}
              y2={h}
              stroke={isDark ? 'rgba(148,163,184,0.14)' : 'rgba(2,132,199,0.14)'}
              strokeWidth="2"
            />
          );
        })}
        {/* Frosted modesty stripe */}
        <rect
          x="0"
          y="78"
          width={w}
          height="32"
          fill={isDark ? 'rgba(226,232,240,0.04)' : 'rgba(255,255,255,0.45)'}
        />

        {/* Hanging linear LED pendant light */}
        <line x1={w / 2 - 58} y1="0" x2={w / 2 - 58} y2="18" stroke={isDark ? '#64748b' : '#94a3b8'} strokeWidth="1.5" />
        <line x1={w / 2 + 58} y1="0" x2={w / 2 + 58} y2="18" stroke={isDark ? '#64748b' : '#94a3b8'} strokeWidth="1.5" />
        <rect x={w / 2 - 76} y="17" width="152" height="5" rx="2.5" fill={isDark ? '#e0f2fe' : '#ffffff'} stroke="#0284c7" strokeWidth="1" />
        <polygon points={`${w / 2 - 72},22 ${w / 2 + 72},22 ${w / 2 + 120},${h} ${w / 2 - 120},${h}`} fill={`url(#mtg-glow-${uid})`} />

        {/* Wall-mounted collaborative projection display */}
        <rect
          x={screenX}
          y="36"
          width={screenW}
          height="64"
          rx="6"
          fill={isDark ? '#071120' : '#0f172a'}
          stroke="#0ea5e9"
          strokeWidth="1.8"
        />
        <rect
          x={screenX + 5}
          y="41"
          width={screenW - 10}
          height="54"
          rx="3"
          fill={isDark ? '#0c213d' : '#102a49'}
        />
        <text
          x={w / 2}
          y="63"
          textAnchor="middle"
          fontSize="10.5"
          fontWeight="700"
          fill="#7dd3fc"
          fontFamily="ui-monospace, SFMono-Regular, monospace"
        >
          {`${room.bind_space_id ?? 'sp_team'} · ${meetingMemberCount} 人 · FLOW SYNC`}
        </text>
        {/* Mini flow nodes graph on projection display */}
        <g transform={`translate(${w / 2 - 54}, 76)`}>
          <circle cx="8" cy="4" r="4" fill="#38bdf8" />
          <line x1="12" y1="4" x2="46" y2="4" stroke="#34d399" strokeWidth="1.6" strokeDasharray="3 2" />
          <circle cx="52" cy="4" r="4" fill="#34d399" />
          <line x1="56" y1="4" x2="90" y2="4" stroke="#a78bfa" strokeWidth="1.6" strokeDasharray="3 2" />
          <circle cx="96" cy="4" r="4" fill="#a78bfa" />
          <text
            x="52"
            y="16"
            textAnchor="middle"
            fontSize="7.5"
            fill="#94a3b8"
            fontFamily="ui-monospace, monospace"
          >
            {`${flowCount} 条自动接力规则`}
          </text>
        </g>

        {/* Studio whiteboard with colorful sticky notes on right wall */}
        {w >= 320 && (
          <g transform={`translate(${w - 92}, 42)`}>
            <rect
              x="0"
              y="0"
              width="72"
              height="52"
              rx="3"
              fill={isDark ? '#1e293b' : '#ffffff'}
              stroke={isDark ? '#475569' : '#cbd5e1'}
              strokeWidth="1.5"
            />
            <rect x="7" y="8" width="14" height="14" rx="1.5" fill="#fde047" />
            <rect x="26" y="10" width="14" height="14" rx="1.5" fill="#67e8f9" />
            <rect x="46" y="8" width="14" height="14" rx="1.5" fill="#f9a8d4" />
            <rect x="12" y="28" width="14" height="14" rx="1.5" fill="#86efac" />
            <rect x="33" y="29" width="24" height="3" rx="1" fill={isDark ? '#64748b' : '#94a3b8'} />
            <rect x="33" y="36" width="18" height="3" rx="1" fill={isDark ? '#475569' : '#cbd5e1'} />
          </g>
        )}

        {/* Sleek side-view conference table & chairs */}
        <g transform={`translate(${tableX}, ${floorY - 40})`}>
          {/* Chairs behind table */}
          {[0.18, 0.4, 0.6, 0.82].map((ratio, idx) => (
            <g key={idx} transform={`translate(${tableW * ratio - 10}, -12)`}>
              <rect x="2" y="0" width="16" height="18" rx="4" fill={isDark ? '#334155' : '#94a3b8'} opacity="0.8" />
              <line x1="10" y1="18" x2="10" y2="50" stroke={isDark ? '#475569' : '#64748b'} strokeWidth="2" />
            </g>
          ))}
          {/* Tabletop */}
          <rect
            x="0"
            y="2"
            width={tableW}
            height="7"
            rx="3"
            fill={isDark ? '#cbd5e1' : '#ffffff'}
            stroke={isDark ? '#64748b' : '#94a3b8'}
            strokeWidth="1.2"
          />
          {/* Table sled legs */}
          <rect x="24" y="9" width="6" height="31" rx="2" fill={isDark ? '#475569' : '#64748b'} />
          <rect x={tableW - 30} y="9" width="6" height="31" rx="2" fill={isDark ? '#475569' : '#64748b'} />
          {/* Tabletop conference speakerphone */}
          <ellipse cx={tableW / 2} cy="2" rx="14" ry="3" fill="#0284c7" />
        </g>
      </svg>
    );
  }

  if (room.kind === 'server') {
    const rackCount = Math.max(3, room.slotSpan * 3);
    const rackW = 48;
    const totalRacksW = rackCount * rackW + (rackCount - 1) * 14;
    const startX = Math.max(18, (w - totalRacksW) / 2);

    return (
      <svg
        className="shelter-room-svg"
        viewBox={`0 0 ${w} ${h}`}
        width={w}
        height={h}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={`srv-bg-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#141328' : '#eef2ff'} />
            <stop offset="100%" stopColor={isDark ? '#0d111d' : '#e2e8f0'} />
          </linearGradient>
        </defs>

        <rect x="0" y="0" width={w} height={h} fill={`url(#srv-bg-${uid})`} />

        {/* Overhead cable tray */}
        <rect x="10" y="14" width={w - 20} height="6" rx="2" fill={isDark ? '#312e81' : '#c7d2fe'} />

        {/* Server Cabinets */}
        {Array.from({ length: rackCount }).map((_, idx) => {
          const rx = startX + idx * (rackW + 14);
          return (
            <g key={idx} transform={`translate(${rx}, 38)`}>
              <rect
                x="0"
                y="0"
                width={rackW}
                height={h - 38}
                rx="4"
                fill={isDark ? '#1e2438' : '#334155'}
                stroke={isDark ? '#4c1d95' : '#475569'}
                strokeWidth="1.5"
              />
              {/* 6 horizontal server blades with blinking LEDs */}
              {[0, 1, 2, 3, 4, 5].map((b) => {
                const by = 10 + b * 20;
                const ledColor =
                  b % 3 === 0 ? '#38bdf8' : b % 3 === 1 ? '#a78bfa' : '#34d399';
                return (
                  <g key={b} transform={`translate(5, ${by})`}>
                    <rect x="0" y="0" width={rackW - 10} height="13" rx="2" fill="#0f172a" />
                    <rect x="4" y="5" width="14" height="3" rx="1" fill="#334155" />
                    <circle
                      cx={rackW - 22}
                      cy="6.5"
                      r="2.1"
                      fill={ledColor}
                      className={(idx + b) % 2 === 0 ? 'shelter-svg-pulse' : 'shelter-svg-pulse-alt'}
                    />
                    <circle cx={rackW - 15} cy="6.5" r="1.7" fill="#64748b" />
                  </g>
                );
              })}
            </g>
          );
        })}

        {/* Compact live memory tier telemetry badge */}
        <g transform={`translate(${w - 134}, 24)`}>
          <rect
            x="0"
            y="0"
            width="124"
            height="20"
            rx="10"
            fill={isDark ? 'rgba(15,23,42,0.88)' : 'rgba(255,255,255,0.92)'}
            stroke={isDark ? '#7c3aed' : '#a78bfa'}
            strokeWidth="1"
          />
          <text
            x="62"
            y="13.5"
            textAnchor="middle"
            fontSize="9.5"
            fontWeight="700"
            fill={isDark ? '#ddd6fe' : '#5b21b6'}
            fontFamily="ui-monospace, monospace"
          >
            {`热 ${memoryTierCounts.hot} · 温 ${memoryTierCounts.warm} · 冷 ${memoryTierCounts.cold}`}
          </text>
        </g>
      </svg>
    );
  }

  if (room.kind === 'approval') {
    const hasAlert = pendingApprovalCount > 0;
    return (
      <svg
        className="shelter-room-svg"
        viewBox={`0 0 ${w} ${h}`}
        width={w}
        height={h}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={`apr-bg-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#241b14' : '#fffbeb'} />
            <stop offset="100%" stopColor={isDark ? '#18141a' : '#fef3c7'} />
          </linearGradient>
          <radialGradient id={`apr-beacon-${uid}`} cx="50%" cy="50%" r="50%">
            <stop offset="0%" stopColor={hasAlert ? 'rgba(245,158,11,0.58)' : 'rgba(16,185,129,0.28)'} />
            <stop offset="100%" stopColor="rgba(245,158,11,0)" />
          </radialGradient>
        </defs>

        <rect x="0" y="0" width={w} height={h} fill={`url(#apr-bg-${uid})`} />

        {/* Subtle caution stripe baseboard */}
        <rect x="0" y={h - 10} width={w} height="10" fill={isDark ? '#292018' : '#fde68a'} opacity="0.7" />

        {/* Glowing holographic security scanner arch */}
        <g transform={`translate(${w * 0.24}, 48)`}>
          <path
            d={`M0,${h - 48} L0,22 C0,8 12,0 26,0 L56,0 C70,0 82,8 82,22 L82,${h - 48}`}
            fill={hasAlert ? 'rgba(245,158,11,0.09)' : 'rgba(16,185,129,0.08)'}
            stroke={hasAlert ? '#f59e0b' : '#10b981'}
            strokeWidth="3.5"
          />
          <line
            x1="10"
            y1="44"
            x2="72"
            y2="44"
            stroke={hasAlert ? '#fbbf24' : '#34d399'}
            strokeWidth="1.5"
            strokeDasharray="4 3"
            className="shelter-svg-pulse"
          />
          <line
            x1="10"
            y1="78"
            x2="72"
            y2="78"
            stroke={hasAlert ? '#fbbf24' : '#34d399'}
            strokeWidth="1.5"
            strokeDasharray="4 3"
            opacity="0.7"
          />
        </g>

        {/* Security approval terminal desk */}
        <g transform={`translate(${w - 94}, ${h - 42})`}>
          <rect x="0" y="8" width="66" height="34" rx="3" fill={isDark ? '#334155' : '#475569'} />
          <rect x="6" y="-12" width="38" height="20" rx="3" fill="#0f172a" stroke={hasAlert ? '#f59e0b' : '#10b981'} strokeWidth="1.5" />
          <rect x="11" y="-7" width="20" height="3" rx="1" fill={hasAlert ? '#fbbf24' : '#34d399'} />
          <rect x="11" y="-1" width="28" height="2.5" rx="1" fill="#94a3b8" />
        </g>

        {/* Pulsing overhead amber alarm beacon */}
        <g transform={`translate(${w - 42}, 22)`}>
          <circle cx="0" cy="8" r="28" fill={`url(#apr-beacon-${uid})`} className={hasAlert ? 'shelter-svg-pulse' : ''} />
          <rect x="-10" y="-4" width="20" height="6" rx="2" fill="#475569" />
          <path
            d="M-7,2 L7,2 L5,13 C5,15 -5,15 -5,13 Z"
            fill={hasAlert ? '#f59e0b' : '#10b981'}
            className={hasAlert ? 'shelter-svg-pulse' : ''}
          />
        </g>

        {/* Live pending approvals badge */}
        {hasAlert && (
          <g transform={`translate(${w - 98}, 42)`}>
            <rect x="0" y="0" width="84" height="20" rx="10" fill="#d97706" />
            <text
              x="42"
              y="13.5"
              textAnchor="middle"
              fontSize="9.5"
              fontWeight="800"
              fill="#fffbeb"
              fontFamily="ui-monospace, monospace"
            >
              {`⚠ ${pendingApprovalCount} 待审批`}
            </text>
          </g>
        )}
      </svg>
    );
  }

  if (room.kind === 'lounge') {
    return (
      <svg
        className="shelter-room-svg"
        viewBox={`0 0 ${w} ${h}`}
        width={w}
        height={h}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={`lng-bg-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#271e19' : '#fff7ed'} />
            <stop offset="100%" stopColor={isDark ? '#1c1715' : '#ffedd5'} />
          </linearGradient>
          <radialGradient id={`lng-bulb-${uid}`} cx="50%" cy="40%" r="55%">
            <stop offset="0%" stopColor={isDark ? 'rgba(251,146,60,0.42)' : 'rgba(253,186,116,0.34)'} />
            <stop offset="100%" stopColor="rgba(251,146,60,0)" />
          </radialGradient>
        </defs>

        <rect x="0" y="0" width={w} height={h} fill={`url(#lng-bg-${uid})`} />

        {/* Warm cafe subway tile backsplash */}
        <g opacity={isDark ? 0.2 : 0.42} stroke={isDark ? '#78716c' : '#fdba74'} strokeWidth="1">
          {[42, 58, 74, 90, 106].map((ty) => (
            <line key={ty} x1="14" y1={ty} x2={w - 14} y2={ty} />
          ))}
        </g>

        {/* Hanging Edison bulbs */}
        {[w * 0.28, w * 0.68].map((bx, i) => (
          <g key={i} transform={`translate(${bx}, 0)`}>
            <line x1="0" y1="0" x2="0" y2="28" stroke={isDark ? '#78716c' : '#9a3412'} strokeWidth="1.5" />
            <circle cx="0" cy="34" r="24" fill={`url(#lng-bulb-${uid})`} />
            <circle cx="0" cy="32" r="5" fill="#fef08a" stroke="#f59e0b" strokeWidth="1.2" />
          </g>
        ))}

        {/* Floating wall shelf with mugs & small plant */}
        <g transform="translate(22, 58)">
          <rect x="0" y="14" width="74" height="4" rx="2" fill={isDark ? '#78350f' : '#c2410c'} />
          <rect x="10" y="5" width="9" height="9" rx="2" fill="#f8fafc" />
          <rect x="24" y="5" width="9" height="9" rx="2" fill="#fed7aa" />
          <circle cx="56" cy="8" r="6" fill="#10b981" />
          <rect x="51" y="9" width="10" height="5" rx="1" fill="#d97757" />
        </g>

        {/* Fluted oak espresso bar counter & chrome coffee machine */}
        <g transform={`translate(18, ${h - 46})`}>
          {/* Chrome espresso machine */}
          <rect x="12" y="-22" width="28" height="22" rx="3" fill={isDark ? '#94a3b8' : '#cbd5e1'} stroke="#475569" strokeWidth="1.2" />
          <rect x="16" y="-17" width="20" height="7" rx="1.5" fill="#1e293b" />
          <rect x="21" y="-7" width="8" height="7" rx="1" fill="#ffffff" />
          {/* Steam wisps */}
          <path d="M25,-26 C23,-30 27,-33 25,-37" stroke="#fb923c" strokeWidth="1.5" fill="none" strokeLinecap="round" className="shelter-svg-pulse" />
          {/* Countertop & fluted oak base */}
          <rect x="0" y="0" width="86" height="6" rx="2" fill={isDark ? '#f1f5f9' : '#ffffff'} />
          <rect x="3" y="6" width="80" height="40" rx="2" fill={isDark ? '#7c4328' : '#c98a5b'} />
          {[14, 24, 34, 44, 54, 64, 74].map((fx) => (
            <line key={fx} x1={fx} y1="6" x2={fx} y2="46" stroke="rgba(0,0,0,0.18)" strokeWidth="1.5" />
          ))}
        </g>

        {/* Plush 2D side-view lounge sofa with accent pillows */}
        <g transform={`translate(${w - 114}, ${h - 42})`}>
          <rect x="4" y="4" width="92" height="24" rx="8" fill={isDark ? '#9a3412' : '#ea580c'} />
          <rect x="0" y="16" width="14" height="22" rx="5" fill={isDark ? '#7c2d12' : '#c2410c'} />
          <rect x="86" y="16" width="14" height="22" rx="5" fill={isDark ? '#7c2d12' : '#c2410c'} />
          <rect x="10" y="20" width="80" height="16" rx="5" fill={isDark ? '#c2410c' : '#fb923c'} />
          {/* Accent pillows */}
          <rect x="16" y="10" width="16" height="13" rx="4" fill="#fef3c7" transform="rotate(-8 24 16)" />
          <rect x="66" y="10" width="16" height="13" rx="4" fill="#bae6fd" transform="rotate(8 74 16)" />
          {/* Wood sofa feet */}
          <rect x="10" y="36" width="5" height="6" rx="1" fill="#451a03" />
          <rect x="85" y="36" width="5" height="6" rx="1" fill="#451a03" />
        </g>
      </svg>
    );
  }

  if (room.kind === 'bulletin') {
    const bx = 12;
    const by = 48;
    const bw = Math.max(150, w - 24);
    const bh = 104;

    return (
      <svg
        className="shelter-room-svg"
        viewBox={`0 0 ${w} ${h}`}
        width={w}
        height={h}
        aria-hidden="true"
      >
        <defs>
          <linearGradient id={`bul-bg-${uid}`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#122036' : '#f0f9ff'} />
            <stop offset="100%" stopColor={isDark ? '#0d1729' : '#e0f2fe'} />
          </linearGradient>
          <radialGradient id={`bul-spot-${uid}`} cx="50%" cy="15%" r="60%">
            <stop offset="0%" stopColor={isDark ? 'rgba(56,189,248,0.22)' : 'rgba(255,255,255,0.72)'} />
            <stop offset="100%" stopColor="rgba(56,189,248,0)" />
          </radialGradient>
        </defs>

        {/* Architectural gallery room wall */}
        <rect x="0" y="0" width={w} height={h} fill={`url(#bul-bg-${uid})`} />

        {/* Subtle baseboard strip */}
        <rect
          x="0"
          y={h - 10}
          width={w}
          height="10"
          fill={isDark ? '#1e293b' : '#cbd5e1'}
          opacity="0.72"
        />

        {/* Overhead gallery track lighting rail + 3 spotlight cones */}
        <rect
          x="22"
          y="13"
          width={w - 44}
          height="3"
          rx="1.5"
          fill={isDark ? '#334155' : '#94a3b8'}
        />
        {[w * 0.25, w * 0.5, w * 0.75].map((sx, idx) => (
          <g key={idx} transform={`translate(${sx}, 16)`}>
            <polygon points="-24,34 24,34 5,2 -5,2" fill={`url(#bul-spot-${uid})`} />
            <rect x="-4" y="-1" width="8" height="5" rx="1.5" fill={isDark ? '#475569' : '#64748b'} />
            <circle cx="0" cy="4.5" r="2" fill="#fef08a" />
          </g>
        ))}

        {/* Framed Architectural Mission Exhibition Corkboard (interactive cards mount inside) */}
        <g transform={`translate(${bx}, ${by})`}>
          {/* Soft drop shadow */}
          <rect x="2" y="4" width={bw} height={bh} rx="7" fill="rgba(15,23,42,0.16)" />
          {/* Outer frame (brushed aluminum / walnut trim) */}
          <rect
            x="0"
            y="0"
            width={bw}
            height={bh}
            rx="7"
            fill={isDark ? '#334155' : '#b07d4f'}
            stroke={isDark ? '#475569' : '#855834'}
            strokeWidth="1.6"
          />
          {/* Recessed tactile corkboard / tactical pinboard surface */}
          <rect
            x="4"
            y="4"
            width={bw - 8}
            height={bh - 12}
            rx="4"
            fill={isDark ? '#162338' : '#f4ebd9'}
          />
          {/* Subtle pinboard grid dots */}
          {Array.from({ length: Math.floor((bw - 20) / 16) }).map((_, gx) =>
            [18, 36, 54, 72, 86].map((gy) => (
              <circle
                key={`${gx}-${gy}`}
                cx={14 + gx * 16}
                cy={gy}
                r="0.9"
                fill={isDark ? 'rgba(148,163,184,0.22)' : 'rgba(146,115,82,0.28)'}
              />
            )),
          )}
          {/* Bottom architectural marker/magnet rail */}
          <rect
            x="6"
            y={bh - 6}
            width={bw - 12}
            height="4"
            rx="1.5"
            fill={isDark ? '#475569' : '#92623a'}
          />
          <rect x="18" y={bh - 8.5} width="16" height="2.6" rx="1" fill="#0ea5e9" />
          <rect x="38" y={bh - 8.5} width="14" height="2.6" rx="1" fill="#f59e0b" />
          <circle cx={bw - 24} cy={bh - 7.2} r="2" fill="#10b981" />
          <circle cx={bw - 17} cy={bh - 7.2} r="2" fill="#8b5cf6" />
        </g>

        {/* Small studio potted plant on bottom-right corner */}
        <g transform={`translate(${w - 18}, ${h - 24})`}>
          <ellipse cx="0" cy="3" rx="6.5" ry="5" fill="#10b981" opacity="0.9" />
          <ellipse cx="-3.5" cy="1" rx="4" ry="5" fill="#059669" transform="rotate(-18 -3.5 1)" />
          <ellipse cx="3.5" cy="1" rx="4" ry="5" fill="#34d399" transform="rotate(18 3.5 1)" />
          <polygon points="-5.5,6 5.5,6 4,17 -4,17" fill={isDark ? '#475569' : '#d97706'} />
        </g>
      </svg>
    );
  }

  // Default: `lab` (独立研发室)
  return (
    <svg
      className="shelter-room-svg"
      viewBox={`0 0 ${w} ${h}`}
      width={w}
      height={h}
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={`lab-bg-${uid}`} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor={isDark ? '#0f222d' : '#ecfeff'} />
          <stop offset="100%" stopColor={isDark ? '#0c1824' : '#e0f2fe'} />
        </linearGradient>
      </defs>

      <rect x="0" y="0" width={w} height={h} fill={`url(#lab-bg-${uid})`} />

      {/* Tool pegboard on wall */}
      <g transform="translate(24, 38)">
        <rect
          x="0"
          y="0"
          width="74"
          height="52"
          rx="4"
          fill={isDark ? '#162c3a' : '#ffffff'}
          stroke={isDark ? '#0891b2' : '#a5f3fc'}
          strokeWidth="1.5"
        />
        {[12, 26, 40, 54, 64].map((px) =>
          [12, 26, 40].map((py) => (
            <circle key={`${px}-${py}`} cx={px} cy={py} r="1.4" fill={isDark ? '#38bdf8' : '#67e8f9'} opacity="0.6" />
          )),
        )}
        <rect x="12" y="15" width="22" height="5" rx="2" fill="#06b6d4" />
        <rect x="42" y="22" width="18" height="14" rx="2" fill="#0284c7" opacity="0.7" />
      </g>

      {/* Oscilloscope / live wave wall monitor */}
      <g transform={`translate(${w - 116}, 38)`}>
        <rect x="0" y="0" width="90" height="46" rx="5" fill="#0f172a" stroke="#06b6d4" strokeWidth="1.6" />
        <path
          d="M8,24 Q18,8 28,24 T48,24 T68,24 T82,24"
          fill="none"
          stroke="#22d3ee"
          strokeWidth="2"
          className="shelter-svg-pulse"
        />
        <line x1="8" y1="36" x2="54" y2="36" stroke="#34d399" strokeWidth="2" opacity="0.75" />
      </g>

      {/* R&D Lab Bench with dual monitors */}
      <g transform={`translate(${Math.max(24, w / 2 - 74)}, ${h - 42})`}>
        <rect x="0" y="4" width="148" height="6" rx="2" fill={isDark ? '#e2e8f0' : '#ffffff'} stroke="#0891b2" strokeWidth="1" />
        <rect x="10" y="10" width="5" height="32" fill="#475569" />
        <rect x="133" y="10" width="5" height="32" fill="#475569" />
        <rect x="26" y="-22" width="38" height="22" rx="3" fill="#0f172a" stroke="#22d3ee" strokeWidth="1.4" />
        <rect x="76" y="-22" width="38" height="22" rx="3" fill="#0f172a" stroke="#38bdf8" strokeWidth="1.4" />
        <rect x="31" y="-16" width="20" height="2.5" rx="1" fill="#22d3ee" />
        <rect x="81" y="-16" width="24" height="2.5" rx="1" fill="#34d399" />
      </g>
    </svg>
  );
}

// ==================== Main 2D Cutaway Shelter Sanctuary Component ====================

export function ShelterSanctuary({
  mode = 'demo',
  theme,
  blueprintMode,
  shelter,
  viewport,
  onViewportChange,
  nodes,
  spaces,
  flows,
  approvals,
  memoryCards,
  activePhase = 0,
  activePhaseByNode,
  activeHandoff,
  selectedNodeId,
  avatarBindings,
  spritePacks,
  spriteClipUrls,
  employeeLocations,
  showRawCodes,
  actionTrigger = null,
  onSpatialStimulus,
  stepAsideSignal = null,
  thoughtBubbleSignal = null,
  approachNodeSignal = null,
  onSelectNode,
  onOpenNodeChat,
  onOpenTeamFeed,
  worldSkinId = 'khora-studio-building',
  worldObjects = [],
  goals = [],
  worldArtifacts = [],
  subtaskProgressMap = {},
  onPatchSubtask,
  onLaunchUnattendedMission,
  onAdvanceGoal,
  onPlanGoal,
  onResolveApproval,
  onOpenKanban,
  onSelectWorldObject,
  onOpenNodeRecords,
  onOpenRoomDrawer,
  onDropActorToRoom,
  onContextMenuActor,
  onCommitShelterChange,
}: ShelterSanctuaryProps) {
  const stageRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<ViewportState>(viewport);
  viewportRef.current = viewport;
  const shelterRef = useRef<ShelterDocument>(shelter);
  shelterRef.current = shelter;
  const onSpatialStimulusRef = useRef(onSpatialStimulus);
  onSpatialStimulusRef.current = onSpatialStimulus;

  const bounds = useMemo(() => getShelterBounds(shelter), [shelter]);
  const emptyBuildSlots = useMemo(() => getEmptyBuildSlots(shelter), [shelter]);

  // Inline build-bay room picker popover
  const [activeBuildBayKey, setActiveBuildBayKey] = useState<string | null>(null);
  // In-room interactive Mission Card Inspector / Sticky-Note Composer modal
  const [inRoomModal, setInRoomModal] = useState<InRoomMissionModalState>(null);

  // Per-node variant seed (incremented on clicks, right-click actions, new turns & ambient actions)
  const [variantSeedByNode, setVariantSeedByNode] = useState<Record<string, number>>({});
  const variantSeedRef = useRef<Record<string, number>>(variantSeedByNode);
  variantSeedRef.current = variantSeedByNode;

  // Per-node timed action overrides (click reactions, right-click triggers, celebrations & autonomous life)
  const [overrideActionByNode, setOverrideActionByNode] = useState<
    Record<string, ActorActionOverride>
  >({});
  const overrideActionRef = useRef<Record<string, ActorActionOverride>>(overrideActionByNode);
  overrideActionRef.current = overrideActionByNode;

  // Per-node live inner thought (`💭`) vs. spoken speech (`💬`) bubble signal overrides
  const [thoughtBubbleByNode, setThoughtBubbleByNode] = useState<
    Record<string, ActorBubbleOverride>
  >({});
  const thoughtBubbleRef = useRef<Record<string, ActorBubbleOverride>>(thoughtBubbleByNode);
  thoughtBubbleRef.current = thoughtBubbleByNode;

  // Dynamic 2D foreground layer order so no character (like index-0 n_deepseek) is permanently buried behind peers!
  const layerSeqRef = useRef<number>(20);
  const [layerOrderByNode, setLayerOrderByNode] = useState<Record<string, number>>({});
  const bringNodeToFront = useCallback((nodeId: string) => {
    const next = (layerSeqRef.current += 1);
    setLayerOrderByNode((prev) => ({ ...prev, [nodeId]: next }));
  }, []);

  // Actor motion visual state (synced only when phase/facing/isMoving/isStrolling changes!)
  const [motionDisplayMap, setMotionDisplayMap] = useState<Record<string, ActorMotionDisplay>>({});

  // Live drag visual feedback state
  const [activeDragView, setActiveDragView] = useState<{
    nodeId: string;
    hoveredRoomId: string | null;
    tiltDeg: number;
  } | null>(null);

  // Refs for 60 FPS RAF engine & autonomous living sanctuary
  const motionMapRef = useRef<Map<string, ActorMotionInternal>>(new Map());
  const actorDomRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const elevatorCabinRef = useRef<HTMLDivElement | null>(null);
  const elevatorDirRef = useRef<HTMLSpanElement | null>(null);
  const elevatorFloorBadgeRef = useRef<HTMLSpanElement | null>(null);
  const elevatorCabinGroundYRef = useRef<number>(bounds.floorGroundY(0));
  const prevBuildingAnchorRef = useRef<{ elevX: number; ground0Y: number }>({
    elevX: bounds.elevatorCenterX,
    ground0Y: bounds.floorGroundY(0),
  });
  const dragRef = useRef<ActiveActorDrag | null>(null);
  const panRef = useRef<{
    pointerId: number;
    startClientX: number;
    startClientY: number;
    startTx: number;
    startTy: number;
    moved: boolean;
  } | null>(null);
  const lastClickTimeRef = useRef<{ nodeId: string; ts: number }>({ nodeId: '', ts: 0 });
  const hasAutoFitRef = useRef<boolean>(false);
  const nextAmbientAtRef = useRef<Map<string, number>>(new Map());
  const nextIdleRotateAtRef = useRef<Map<string, number>>(new Map());
  const prevBusyByNodeRef = useRef<Map<string, boolean>>(new Map());
  const prevHandoffRef = useRef<ActiveHandoff | null>(null);
  const lastActionTriggerIdRef = useRef<number>(0);
  const lastStepAsideIdRef = useRef<number>(0);
  const lastThoughtBubbleIdRef = useRef<number>(0);
  const lastApproachIdRef = useRef<number>(0);
  const occlusionCooldownRef = useRef<Map<string, number>>(new Map());

  // Auto-fit once on initial mount
  useEffect(() => {
    if (hasAutoFitRef.current) return;
    hasAutoFitRef.current = true;
    onViewportChange(computeFitShelterViewport(shelter));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Active non-offboarded employees
  const activeNodes = useMemo(
    () => nodes.filter((n) => n.lifecycle_state !== 6),
    [nodes],
  );

  const officeRoomCount = useMemo(
    () => shelter.rooms.filter((r) => r.kind === 'office').length,
    [shelter.rooms],
  );

  // Memory tier counts for Server Room badge
  const memoryTierCounts = useMemo(() => {
    let hot = 0;
    let warm = 0;
    let cold = 0;
    for (const c of memoryCards) {
      if (c.mem_tier === 0) hot += 1;
      else if (c.mem_tier === 1) warm += 1;
      else cold += 1;
    }
    return { hot, warm, cold };
  }, [memoryCards]);

  // Room rectangles map
  const roomRectsMap = useMemo(() => {
    const map = new Map<string, ReturnType<typeof getRoomRect>>();
    for (const room of shelter.rooms) {
      map.set(room.id, getRoomRect(shelter, room));
    }
    return map;
  }, [shelter]);

  // Resolve each employee's target room & slot position
  const actorAssignments = useMemo(() => {
    const fallbackRoom =
      shelter.rooms.find((r) => r.kind === 'office') ?? shelter.rooms[0] ?? null;

    const targetRoomByNode = new Map<string, ShelterRoom>();
    const occupantsByRoom = new Map<string, NodeMeta[]>();

    for (const node of activeNodes) {
      const loc = employeeLocations[node.node_id];
      let target: ShelterRoom | undefined;
      if (loc?.kind === 'meeting') {
        target =
          (loc.targetCompId
            ? shelter.rooms.find((r) => r.id === loc.targetCompId && r.kind === 'meeting')
            : undefined) ??
          shelter.rooms.find((r) => r.kind === 'meeting') ??
          fallbackRoom ??
          undefined;
      } else if (loc?.kind === 'coffee') {
        target =
          (loc.targetCompId
            ? shelter.rooms.find((r) => r.id === loc.targetCompId && r.kind === 'lounge')
            : undefined) ??
          shelter.rooms.find((r) => r.kind === 'lounge') ??
          fallbackRoom ??
          undefined;
      } else if (loc?.kind === 'approval') {
        target =
          (loc.targetCompId
            ? shelter.rooms.find((r) => r.id === loc.targetCompId && r.kind === 'approval')
            : undefined) ??
          shelter.rooms.find((r) => r.kind === 'approval') ??
          fallbackRoom ??
          undefined;
      } else {
        const homeId = shelter.homeRoomByNode[node.node_id];
        target =
          (homeId ? shelter.rooms.find((r) => r.id === homeId) : undefined) ??
          fallbackRoom ??
          undefined;
      }

      if (!target) continue;
      targetRoomByNode.set(node.node_id, target);
      const list = occupantsByRoom.get(target.id) ?? [];
      list.push(node);
      occupantsByRoom.set(target.id, list);
    }

    const slotByNode = new Map<
      string,
      { room: ShelterRoom; x: number; y: number; facing: 'left' | 'right' }
    >();

    for (const [roomId, occupants] of occupantsByRoom.entries()) {
      const room = shelter.rooms.find((r) => r.id === roomId);
      if (!room) continue;
      const anchors = getRoomSlotPositions(shelter, room, occupants.length);
      occupants.forEach((node, idx) => {
        const anchor = anchors[idx] ?? anchors[0];
        if (!anchor) return;
        slotByNode.set(node.node_id, {
          room,
          x: anchor.x,
          y: anchor.y,
          facing: anchor.facing,
        });
      });
    }

    return { targetRoomByNode, occupantsByRoom, slotByNode };
  }, [activeNodes, employeeLocations, shelter]);

  // Keep latest snapshots in refs for stable autonomous intervals & callbacks
  const activeNodesRef = useRef(activeNodes);
  activeNodesRef.current = activeNodes;
  const actorAssignmentsRef = useRef(actorAssignments);
  actorAssignmentsRef.current = actorAssignments;
  const roomRectsMapRef = useRef(roomRectsMap);
  roomRectsMapRef.current = roomRectsMap;
  const activePhaseByNodeRef = useRef(activePhaseByNode);
  activePhaseByNodeRef.current = activePhaseByNode;
  const avatarBindingsRef = useRef(avatarBindings);
  avatarBindingsRef.current = avatarBindings;
  const spritePacksRef = useRef(spritePacks);
  spritePacksRef.current = spritePacks;
  const spriteClipUrlsRef = useRef(spriteClipUrls);
  spriteClipUrlsRef.current = spriteClipUrls;

  // Resolve a cute speech quip (preferring sprite-pack variant actionLabel for play/celebrate when present)
  const resolveActionQuip = useCallback(
    (
      nodeId: string,
      slot: SpriteActionSlot,
      seed: number,
      roomKind?: ShelterRoomKind,
    ): string | undefined => {
      const idx = Math.abs(Math.floor(seed));
      if (slot === 'click') {
        return CLICK_QUIPS[idx % CLICK_QUIPS.length];
      }

      const selection = resolveAvatarSelection(null, avatarBindingsRef.current, nodeId);
      const pack = selection.spritePackId
        ? spritePacksRef.current.find((p) => p.id === selection.spritePackId)
        : undefined;
      const resolved = pack
        ? resolvePackClipVariant(pack, spriteClipUrlsRef.current, slot, idx)
        : null;
      const packLabel =
        resolved && resolved.slotUsed === slot && resolved.actionLabel?.trim()
          ? resolved.actionLabel.trim()
          : null;

      if (slot === 'play') {
        if (packLabel) return `✨ ${packLabel}`;
        return PLAY_QUIPS[idx % PLAY_QUIPS.length];
      }
      if (slot === 'celebrate') {
        if (packLabel && idx % 2 === 1) return `🎉 ${packLabel}`;
        return CELEBRATE_QUIPS[idx % CELEBRATE_QUIPS.length];
      }
      if (slot === 'thinking') {
        return THINKING_QUIPS[idx % THINKING_QUIPS.length];
      }
      if (slot === 'coffee') {
        const pool = roomKind === 'lounge' ? LOUNGE_COFFEE_QUIPS : ROOM_COFFEE_QUIPS;
        return pool[idx % pool.length];
      }
      if (slot === 'sleeping') {
        return SLEEP_NAP_QUIPS[idx % SLEEP_NAP_QUIPS.length];
      }
      return undefined;
    },
    [],
  );

  // Trigger a timed action override for a resident (increments variantSeed for cycling!)
  const triggerNodeOverride = useCallback(
    (
      nodeId: string,
      slot: SpriteActionSlot,
      durationMs: number,
      source: ActorActionOverride['source'],
      explicitQuip?: string,
    ) => {
      const nextSeed = (variantSeedRef.current[nodeId] ?? 0) + 1;
      const assignedRoomKind = actorAssignmentsRef.current.slotByNode.get(nodeId)?.room.kind;
      const quip =
        explicitQuip !== undefined
          ? explicitQuip
          : mode === 'live'
            ? ''
            : resolveActionQuip(nodeId, slot, nextSeed, assignedRoomKind);
      const until = Date.now() + durationMs;

      variantSeedRef.current = { ...variantSeedRef.current, [nodeId]: nextSeed };
      setVariantSeedByNode((prev) => ({ ...prev, [nodeId]: nextSeed }));

      const nextOverride: ActorActionOverride = { slot, until, quip, source };
      overrideActionRef.current = { ...overrideActionRef.current, [nodeId]: nextOverride };
      setOverrideActionByNode((prev) => ({ ...prev, [nodeId]: nextOverride }));

      // Stagger next autonomous ambient event so manual/click/celebrate animations breathe cleanly
      nextAmbientAtRef.current.set(
        nodeId,
        until + 9000 + Math.random() * 8000,
      );
      nextIdleRotateAtRef.current.set(
        nodeId,
        until + 10000 + Math.random() * 6000,
      );
    },
    [resolveActionQuip],
  );

  // Precise expiration timer: purges expired overrides right on schedule
  useEffect(() => {
    const entries = Object.entries(overrideActionByNode);
    if (entries.length === 0) return;

    const now = Date.now();
    let earliestUntil = Infinity;
    for (const [, ov] of entries) {
      if (ov.until < earliestUntil) earliestUntil = ov.until;
    }
    const delay = Math.max(40, earliestUntil - now + 24);
    const timer = window.setTimeout(() => {
      const ts = Date.now();
      setOverrideActionByNode((prev) => {
        let changed = false;
        const next: Record<string, ActorActionOverride> = {};
        for (const [nid, ov] of Object.entries(prev)) {
          if (ov.until > ts) {
            next[nid] = ov;
          } else {
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }, delay);

    return () => {
      window.clearTimeout(timer);
    };
  }, [overrideActionByNode]);

  // Handle right-click Quick Action Performers triggered from App.tsx context menu
  useEffect(() => {
    if (!actionTrigger) return;
    if (actionTrigger.id === lastActionTriggerIdRef.current) return;
    lastActionTriggerIdRef.current = actionTrigger.id;
    const targetNode = activeNodesRef.current.find((n) => n.node_id === actionTrigger.nodeId);
    if (
      targetNode &&
      (targetNode.lifecycle_state === 1 ||
        targetNode.lifecycle_state === 5 ||
        targetNode.lifecycle_state === 6)
    ) {
      return;
    }
    const dur =
      actionTrigger.durationMs ?? (actionTrigger.slot === 'sleeping' ? 7000 : 6500);
    triggerNodeOverride(
      actionTrigger.nodeId,
      actionTrigger.slot,
      dur,
      'manual',
      actionTrigger.quip,
    );
  }, [actionTrigger, triggerNodeOverride]);

  // Pure 2D Visual Separation on manual drag-and-drop (48px overlap in same room, 6s per-pair UI cooldown).
  // Never triggered by autonomous room moves/slot rearrangements; in live mode it only smoothly steps
  // stationary roommates aside visually (zero scripted bubbles, zero backend stimulus POST, zero LLM tokens).
  const checkSpatialOcclusionForMover = useCallback(
    (moverNodeId: string, preferredRoomId?: string) => {
      const moverMotion = motionMapRef.current.get(moverNodeId);
      if (!moverMotion) return;

      const resolvedRoomId =
        preferredRoomId ||
        moverMotion.targetRoomId ||
        actorAssignmentsRef.current.slotByNode.get(moverNodeId)?.room.id ||
        '';
      if (!resolvedRoomId) return;

      const roomObj = shelterRef.current.rooms.find((r) => r.id === resolvedRoomId);
      const roomRect = roomRectsMapRef.current.get(resolvedRoomId);
      const now = Date.now();

      // Track occupied X positions in this room so multiple occluded roommates dodge to distinct clear spots
      const occupiedXs: number[] = [moverMotion.x];
      for (const n of activeNodesRef.current) {
        if (n.node_id === moverNodeId) continue;
        const m = motionMapRef.current.get(n.node_id);
        if (!m) continue;
        const rId = m.targetRoomId || actorAssignmentsRef.current.slotByNode.get(n.node_id)?.room.id || '';
        if (rId === resolvedRoomId) {
          occupiedXs.push(m.targetX ?? m.x);
        }
      }

      let hitIdx = 0;
      for (const other of activeNodesRef.current) {
        if (other.node_id === moverNodeId) continue;
        // Skip offline, sleeping, or offboarded residents
        if (
          other.lifecycle_state === 1 ||
          other.lifecycle_state === 5 ||
          other.lifecycle_state === 6
        ) {
          continue;
        }
        // Skip if currently being dragged
        if (dragRef.current?.isDragging && dragRef.current.nodeId === other.node_id) {
          continue;
        }

        const otherMotion = motionMapRef.current.get(other.node_id);
        if (!otherMotion) continue;
        // Skip roommates that are already walking to another slot
        if (otherMotion.isMoving || otherMotion.waypoints.length > 0) continue;

        const otherRoomId =
          otherMotion.targetRoomId ||
          actorAssignmentsRef.current.slotByNode.get(other.node_id)?.room.id ||
          '';
        const sameRoom =
          otherRoomId === resolvedRoomId ||
          (Boolean(roomRect) &&
            Math.abs(otherMotion.y - moverMotion.y) < 16 &&
            otherMotion.x >= roomRect!.x - 6 &&
            otherMotion.x <= roomRect!.x + roomRect!.w + 6);
        if (!sameRoom) continue;

        const dist = Math.abs(otherMotion.x - moverMotion.x);
        if (dist >= OCCLUSION_THRESHOLD_PX) continue;

        const pairKey = `${moverNodeId}->${other.node_id}`;
        const lastAt = occlusionCooldownRef.current.get(pairKey) ?? 0;
        if (now - lastAt < OCCLUSION_PAIR_COOLDOWN_MS) continue;
        occlusionCooldownRef.current.set(pairKey, now);

        // Immediately compute a collision-free dodge X directly on motionMapRef (immune to React batching!)
        if (roomRect) {
          const minX = roomRect.x + 36;
          const maxX = roomRect.x + roomRect.w - 36;
          if (maxX - minX >= 24) {
            const prefDir =
              Math.abs(otherMotion.x - moverMotion.x) < 2
                ? otherMotion.x > (minX + maxX) / 2
                  ? -1
                  : 1
                : otherMotion.x >= moverMotion.x
                  ? 1
                  : -1;
            const candidates = [
              clamp(moverMotion.x + prefDir * 82, minX, maxX),
              clamp(moverMotion.x - prefDir * 82, minX, maxX),
              clamp(moverMotion.x + prefDir * 124, minX, maxX),
              clamp(moverMotion.x - prefDir * 124, minX, maxX),
              minX + 8,
              maxX - 8,
              (minX + maxX) / 2,
            ];
            let bestX = candidates[0];
            let bestClearance = -1;
            for (const cx of candidates) {
              if (Math.abs(cx - otherMotion.x) < 24) continue;
              let minSep = Infinity;
              for (const ox of occupiedXs) {
                if (Math.abs(ox - otherMotion.x) < 1) continue;
                minSep = Math.min(minSep, Math.abs(cx - ox));
              }
              if (minSep > bestClearance) {
                bestClearance = minSep;
                bestX = cx;
              }
            }
            occupiedXs.push(bestX);
            otherMotion.targetX = bestX;
            otherMotion.targetY = otherMotion.y;
            otherMotion.defaultFacing = bestX >= otherMotion.x ? 'right' : 'left';
            otherMotion.waypoints = [
              {
                x: bestX,
                y: otherMotion.y,
                phase: 'walk',
                isStroll: true,
                isStepAside: true,
                skipOcclusionCheck: true,
              },
            ];
            otherMotion.delayRemainingMs = 0;
          }
        }

        // In live mode, keep 2D overlap strictly a silent local visual dodge (no backend stimulus or preset script).
        const handler = mode !== 'live' ? onSpatialStimulusRef.current : undefined;
        if (!handler) continue;

        const overlapRatio = Number(
          Math.max(0.05, Math.min(1, 1 - dist / OCCLUSION_THRESHOLD_PX)).toFixed(2),
        );
        const payload = {
          target_node_id: other.node_id,
          source_node_id: moverNodeId,
          stimulus_kind: 0 as const,
          space_id: roomObj?.bind_space_id ?? null,
          room_id: resolvedRoomId,
          facts: {
            overlap_ratio: overlapRatio,
            distance_px: Math.round(dist),
          },
        };
        const delayMs = hitIdx * 55;
        hitIdx += 1;
        if (delayMs === 0) {
          handler(payload);
        } else {
          window.setTimeout(() => handler(payload), delayMs);
        }
      }
    },
    [mode],
  );

  // Precise expiration timer for live thought / speech bubble signals (zero flicker!)
  useEffect(() => {
    const entries = Object.entries(thoughtBubbleByNode);
    if (entries.length === 0) return;

    const now = Date.now();
    let earliestUntil = Infinity;
    for (const [, ov] of entries) {
      if (ov.until < earliestUntil) earliestUntil = ov.until;
    }
    const delay = Math.max(40, earliestUntil - now + 24);
    const timer = window.setTimeout(() => {
      const ts = Date.now();
      setThoughtBubbleByNode((prev) => {
        let changed = false;
        const next: Record<string, ActorBubbleOverride> = {};
        for (const [nid, ov] of Object.entries(prev)) {
          if (ov.until > ts) {
            next[nid] = ov;
          } else {
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }, delay);

    return () => {
      window.clearTimeout(timer);
    };
  }, [thoughtBubbleByNode]);

  // Handle Live Thought (`💭`) / Spoken Speech (`💬`) Bubble Signals from App.tsx
  useEffect(() => {
    if (!thoughtBubbleSignal) return;
    if (thoughtBubbleSignal.id === lastThoughtBubbleIdRef.current) return;
    lastThoughtBubbleIdRef.current = thoughtBubbleSignal.id;

    const text = thoughtBubbleSignal.text.trim();
    if (!text) return;
    const dur = thoughtBubbleSignal.durationMs ?? (thoughtBubbleSignal.streaming ? 30000 : 5200);
    const nextBubble: ActorBubbleOverride = {
      id: thoughtBubbleSignal.id,
      text,
      kind: thoughtBubbleSignal.kind,
      until: Date.now() + dur,
      streaming: thoughtBubbleSignal.streaming,
      interactive: thoughtBubbleSignal.interactive,
    };
    thoughtBubbleRef.current = {
      ...thoughtBubbleRef.current,
      [thoughtBubbleSignal.nodeId]: nextBubble,
    };
    setThoughtBubbleByNode((prev) => ({
      ...prev,
      [thoughtBubbleSignal.nodeId]: nextBubble,
    }));
  }, [thoughtBubbleSignal]);

  // Handle Smooth `step_aside` Repositioning (64-84px away, clamped inside current room floor bounds, STROLL_SPEED_PX)
  useEffect(() => {
    if (!stepAsideSignal) return;
    if (stepAsideSignal.id === lastStepAsideIdRef.current) return;
    lastStepAsideIdRef.current = stepAsideSignal.id;

    const motion = motionMapRef.current.get(stepAsideSignal.nodeId);
    if (!motion) return;

    const roomId =
      motion.targetRoomId ||
      actorAssignmentsRef.current.slotByNode.get(stepAsideSignal.nodeId)?.room.id ||
      '';
    const rect = roomRectsMapRef.current.get(roomId);
    if (!rect) return;

    const minX = rect.x + 34;
    const maxX = rect.x + rect.w - 34;
    if (maxX - minX < 24) return;

    const stepDist = 68 + Math.round(Math.random() * 14); // 68..82px within 64-84px window
    let dir: 1 | -1 = 1;
    if (stepAsideSignal.direction === 'left') {
      dir = -1;
    } else if (stepAsideSignal.direction === 'right') {
      dir = 1;
    } else {
      const awayMotion = stepAsideSignal.awayFromNodeId
        ? motionMapRef.current.get(stepAsideSignal.awayFromNodeId)
        : undefined;
      if (awayMotion) {
        if (Math.abs(motion.x - awayMotion.x) < 2) {
          dir = motion.x > (minX + maxX) / 2 ? -1 : 1;
        } else {
          dir = motion.x >= awayMotion.x ? 1 : -1;
        }
      } else {
        dir = motion.x > (minX + maxX) / 2 ? -1 : 1;
      }
    }

    let nextX = clamp(motion.x + dir * stepDist, minX, maxX);
    if (Math.abs(nextX - motion.x) < 30) {
      const altX = clamp(motion.x - dir * stepDist, minX, maxX);
      if (Math.abs(altX - motion.x) > Math.abs(nextX - motion.x)) {
        nextX = altX;
      }
    }

    motion.targetX = nextX;
    motion.targetY = motion.y;
    motion.defaultFacing = nextX >= motion.x ? 'right' : 'left';
    motion.waypoints = [
      {
        x: nextX,
        y: motion.y,
        phase: 'walk',
        isStroll: true,
        isStepAside: true,
      },
    ];
    motion.delayRemainingMs = 0;
  }, [stepAsideSignal]);

  // Handle Optional Approach Signal (used by Demo showcase to visibly walk mover right in front of target)
  useEffect(() => {
    if (!approachNodeSignal) return;
    if (approachNodeSignal.id === lastApproachIdRef.current) return;
    lastApproachIdRef.current = approachNodeSignal.id;

    const moverM = motionMapRef.current.get(approachNodeSignal.moverNodeId);
    const targetM = motionMapRef.current.get(approachNodeSignal.targetNodeId);
    if (!moverM || !targetM) return;

    const targetRoomId =
      targetM.targetRoomId ||
      actorAssignmentsRef.current.slotByNode.get(approachNodeSignal.targetNodeId)?.room.id ||
      '';
    const rect = roomRectsMapRef.current.get(targetRoomId);
    if (!rect) return;

    const offset = approachNodeSignal.offsetPx ?? 14;
    const minX = rect.x + 34;
    const maxX = rect.x + rect.w - 34;
    const side = moverM.x <= targetM.x ? -1 : 1;
    const destX = clamp(targetM.x + side * offset, minX, maxX);
    const destY = rect.groundY;
    const sameFloor = Math.abs(moverM.y - destY) < 10;

    moverM.targetRoomId = targetRoomId;
    moverM.targetX = destX;
    moverM.targetY = destY;
    moverM.defaultFacing = targetM.x >= destX ? 'right' : 'left';
    moverM.delayRemainingMs = 0;
    bringNodeToFront(approachNodeSignal.moverNodeId);
    if (sameFloor) {
      moverM.waypoints = [
        {
          x: destX,
          y: destY,
          phase: 'walk',
          isStroll: true,
          skipOcclusionCheck: true,
        },
      ];
    } else {
      moverM.waypoints = [
        { x: bounds.elevatorCenterX, y: moverM.y, phase: 'walk', skipOcclusionCheck: true },
        { x: bounds.elevatorCenterX, y: destY, phase: 'elevator', skipOcclusionCheck: true },
        { x: destX, y: destY, phase: 'walk', isStroll: true, skipOcclusionCheck: true },
      ];
    }
  }, [approachNodeSignal, bounds.elevatorCenterX]);

  // Rotate `working` variants on new turns & Auto-Celebrate (`3.8s`) when a busy turn completes cleanly
  useEffect(() => {
    const prevBusy = prevBusyByNodeRef.current;
    const seenIds = new Set<string>();

    for (const node of activeNodes) {
      const nid = node.node_id;
      seenIds.add(nid);
      const isBusy = node.lifecycle_state === 3 || activePhaseByNode[nid] !== undefined;
      const wasBusy = prevBusy.get(nid);

      if (wasBusy === false && isBusy) {
        // Rotate working variant (e.g. 写代码 / 忙碌点按) and clear passive ambient override
        const nextSeed = (variantSeedRef.current[nid] ?? 0) + 1;
        variantSeedRef.current = { ...variantSeedRef.current, [nid]: nextSeed };
        setVariantSeedByNode((prev) => ({ ...prev, [nid]: nextSeed }));
        if (overrideActionRef.current[nid]?.source === 'ambient') {
          setOverrideActionByNode((prev) => {
            if (!prev[nid]) return prev;
            const next = { ...prev };
            delete next[nid];
            return next;
          });
        }
      } else if (mode !== 'live' && wasBusy === true && !isBusy && node.lifecycle_state === 2) {
        // Sandbox demo only: auto-celebrate when a busy turn completes; in live mode actions come strictly from the agent
        triggerNodeOverride(nid, 'celebrate', 3800, 'celebrate');
      }

      prevBusy.set(nid, isBusy);
    }

    for (const existingId of Array.from(prevBusy.keys())) {
      if (!seenIds.has(existingId)) {
        prevBusy.delete(existingId);
      }
    }

    // Also celebrate cleanly when an active handoff completes (sandbox demo only)
    const prevHandoff = prevHandoffRef.current;
    if (
      mode !== 'live' &&
      prevHandoff &&
      (!activeHandoff || activeHandoff.fromNodeId !== prevHandoff.fromNodeId)
    ) {
      const fromNode = activeNodes.find((n) => n.node_id === prevHandoff.fromNodeId);
      const curOv = overrideActionRef.current[prevHandoff.fromNodeId];
      if (
        fromNode &&
        fromNode.lifecycle_state === 2 &&
        !(curOv && curOv.slot === 'celebrate' && curOv.until > Date.now())
      ) {
        triggerNodeOverride(prevHandoff.fromNodeId, 'celebrate', 3800, 'celebrate');
      }
    }
    prevHandoffRef.current = activeHandoff;
  }, [mode, activeNodes, activePhaseByNode, activeHandoff, triggerNodeOverride]);

  // Autonomous Living Sanctuary Loop
  // - In `live` mode: NEVER fake room moves or action overrides (actions & moves come strictly from real engine/agent events),
  //   ONLY gently rotate purely cosmetic idle sprite-clip variants (e.g. 悠闲哼歌 ↔ 超大伸懒腰 ↔ 东张西望) so idle characters stay lively.
  // - In sandbox demo mode: also trigger ambient coffee/play/stroll beats.
  useEffect(() => {
    if (mode === 'live') {
      // Clear any leftover sandbox ambient overrides when switching to live mode
      setOverrideActionByNode((prev) => {
        const next: Record<string, ActorActionOverride> = {};
        let changed = false;
        for (const [nid, ov] of Object.entries(prev)) {
          if (ov.source === 'ambient') {
            changed = true;
          } else {
            next[nid] = ov;
          }
        }
        return changed ? next : prev;
      });
    }
    const interval = window.setInterval(() => {
      const now = Date.now();
      const residents = activeNodesRef.current;
      const assignments = actorAssignmentsRef.current;
      const rects = roomRectsMapRef.current;
      let idleSeedPatch: Record<string, number> | null = null;

      for (const node of residents) {
        const nid = node.node_id;
        // Skip busy, sleeping, exhausted/offline, or blocked residents
        if (
          node.lifecycle_state === 1 ||
          node.lifecycle_state === 3 ||
          node.lifecycle_state === 4 ||
          node.lifecycle_state === 5 ||
          activePhaseByNodeRef.current[nid] !== undefined
        ) {
          continue;
        }
        // Skip dragged residents
        if (dragRef.current?.isDragging && dragRef.current.nodeId === nid) {
          continue;
        }
        // Skip currently walking / riding elevator
        const motion = motionMapRef.current.get(nid);
        if (motion && (motion.isMoving || motion.waypoints.length > 0)) {
          continue;
        }
        // Skip residents already in an active override
        const activeOv = overrideActionRef.current[nid];
        if (activeOv && activeOv.until > now) {
          continue;
        }

        // Stagger initial timestamps so residents don't all trigger at once
        let nextIdleAt = nextIdleRotateAtRef.current.get(nid);
        if (nextIdleAt === undefined) {
          nextIdleAt = now + 3800 + Math.random() * 5200;
          nextIdleRotateAtRef.current.set(nid, nextIdleAt);
        }

        if (mode === 'live') {
          // Pure cosmetic idle-clip rotation in live mode (every 9-14s)
          if (now >= nextIdleAt) {
            nextIdleRotateAtRef.current.set(nid, now + 9000 + Math.random() * 5000);
            const nextSeed = (variantSeedRef.current[nid] ?? 0) + 1;
            variantSeedRef.current = { ...variantSeedRef.current, [nid]: nextSeed };
            if (!idleSeedPatch) idleSeedPatch = {};
            idleSeedPatch[nid] = nextSeed;
          }
          continue;
        }

        let nextAt = nextAmbientAtRef.current.get(nid);
        if (nextAt === undefined) {
          nextAt = now + 2200 + Math.random() * 6800;
          nextAmbientAtRef.current.set(nid, nextAt);
        }

        const assigned = assignments.slotByNode.get(nid);
        if (!assigned) continue;

        if (now >= nextAt) {
          // Schedule next ambient beat 6.5-12.5s later so every AI feels lively & expressive
          nextAmbientAtRef.current.set(nid, now + 6500 + Math.random() * 6000);
          nextIdleRotateAtRef.current.set(nid, now + 8500 + Math.random() * 5000);

          if (assigned.room.kind === 'lounge') {
            // 茶水休息室: 55% coffee (4 variants) / 45% play (7 variants)
            if (Math.random() < 0.55) {
              triggerNodeOverride(nid, 'coffee', 6200, 'ambient');
            } else {
              triggerNodeOverride(nid, 'play', 6500, 'ambient');
            }
          } else {
            // 办公区 / 机房 / 会议室 / 研发室: 32% play, 22% thinking, 20% coffee, 26% gentle in-room stroll
            const r = Math.random();
            if (r < 0.32) {
              triggerNodeOverride(nid, 'play', 6500, 'ambient');
            } else if (r < 0.54) {
              triggerNodeOverride(nid, 'thinking', 5500, 'ambient');
            } else if (r < 0.74) {
              triggerNodeOverride(nid, 'coffee', 5800, 'ambient');
            } else {
              const rect = rects.get(assigned.room.id);
              if (rect && motion && rect.w >= 132) {
                const minX = rect.x + 42;
                const maxX = rect.x + rect.w - 42;
                let strollX = minX + Math.random() * Math.max(10, maxX - minX);
                for (let attempt = 0; attempt < 4; attempt += 1) {
                  if (Math.abs(strollX - motion.x) >= 34) break;
                  strollX = minX + Math.random() * Math.max(10, maxX - minX);
                }
                if (Math.abs(strollX - motion.x) < 20) {
                  const mid = (minX + maxX) / 2;
                  strollX = motion.x < mid ? maxX - 10 : minX + 10;
                }
                motion.defaultFacing = strollX >= motion.x ? 'right' : 'left';
                motion.waypoints = [
                  {
                    x: strollX,
                    y: motion.y,
                    phase: 'walk',
                    isStroll: true,
                  },
                ];
                motion.delayRemainingMs = 0;
                bringNodeToFront(node.node_id);
              }
            }
          }
          continue;
        }

        // Gentle idle variant cycling every 10-16s (cycles 5 aigengtu idle clips & 3 Mode B Live2D idles)
        if (now >= nextIdleAt) {
          nextIdleRotateAtRef.current.set(nid, now + 7000 + Math.random() * 4500);
          const nextSeed = (variantSeedRef.current[nid] ?? 0) + 1;
          variantSeedRef.current = { ...variantSeedRef.current, [nid]: nextSeed };
          if (!idleSeedPatch) idleSeedPatch = {};
          idleSeedPatch[nid] = nextSeed;
        }
      }

      if (idleSeedPatch) {
        const patch = idleSeedPatch;
        setVariantSeedByNode((prev) => ({ ...prev, ...patch }));
      }
    }, 2500);

    return () => {
      window.clearInterval(interval);
    };
  }, [mode, triggerNodeOverride]);

  // Plan multi-stage corridor + elevator paths whenever destinations change
  useEffect(() => {
    const map = motionMapRef.current;

    // Compensate for global coordinate shifts when expanding floors upward or expanding left wing
    const curElevX = bounds.elevatorCenterX;
    const curGround0Y = bounds.floorGroundY(0);
    const shiftX = curElevX - prevBuildingAnchorRef.current.elevX;
    const shiftY = curGround0Y - prevBuildingAnchorRef.current.ground0Y;
    if (Math.abs(shiftX) > 0.5 || Math.abs(shiftY) > 0.5) {
      prevBuildingAnchorRef.current = { elevX: curElevX, ground0Y: curGround0Y };
      elevatorCabinGroundYRef.current += shiftY;
      for (const m of map.values()) {
        m.x += shiftX;
        m.y += shiftY;
        m.targetX += shiftX;
        m.targetY += shiftY;
        m.assignedSlotX += shiftX;
        m.assignedSlotY += shiftY;
        m.waypoints = m.waypoints.map((w) => ({ ...w, x: w.x + shiftX, y: w.y + shiftY }));
      }
    }

    const validIds = new Set(activeNodes.map((n) => n.node_id));
    for (const key of Array.from(map.keys())) {
      if (!validIds.has(key)) {
        map.delete(key);
      }
    }

    let staggerIdx = 0;
    const nextDisplayUpdates: Record<string, ActorMotionDisplay> = {};
    let hasDisplayInit = false;

    for (const node of activeNodes) {
      const assigned = actorAssignments.slotByNode.get(node.node_id);
      if (!assigned) continue;

      const existing = map.get(node.node_id);
      if (!existing) {
        const init: ActorMotionInternal = {
          x: assigned.x,
          y: assigned.y,
          facing: assigned.facing,
          phase: 'idle',
          isMoving: false,
          isStrolling: false,
          targetRoomId: assigned.room.id,
          targetX: assigned.x,
          targetY: assigned.y,
          assignedSlotX: assigned.x,
          assignedSlotY: assigned.y,
          defaultFacing: assigned.facing,
          waypoints: [],
          delayRemainingMs: 0,
          elevatorFloorLabel: getFloorLabel(assigned.room.floorIndex),
        };
        map.set(node.node_id, init);
        nextDisplayUpdates[node.node_id] = {
          facing: init.facing,
          phase: 'idle',
          isMoving: false,
          isStrolling: false,
          elevatorFloorLabel: init.elevatorFloorLabel,
        };
        hasDisplayInit = true;
        continue;
      }

      // Don't interrupt active mouse drag or an active same-room step-aside dodge
      if (dragRef.current?.isDragging && dragRef.current.nodeId === node.node_id) {
        continue;
      }
      if (
        assigned.room.id === existing.targetRoomId &&
        existing.waypoints.some((w) => w.isStepAside)
      ) {
        existing.assignedSlotX = assigned.x;
        existing.assignedSlotY = assigned.y;
        continue;
      }

      const distToTarget = Math.hypot(
        assigned.x - existing.assignedSlotX,
        assigned.y - existing.assignedSlotY,
      );
      if (distToTarget > 2 || assigned.room.id !== existing.targetRoomId) {
        const sameFloor = Math.abs(existing.y - assigned.y) < 10;
        const waypoints: MotionWaypoint[] = [];
        const destFloorLabel = getFloorLabel(assigned.room.floorIndex);

        if (sameFloor) {
          waypoints.push({
            x: assigned.x,
            y: assigned.y,
            phase: 'walk',
            floorLabel: destFloorLabel,
          });
        } else {
          // 1. Walk to central elevator shaft on current floor
          waypoints.push({
            x: bounds.elevatorCenterX,
            y: existing.y,
            phase: 'walk',
          });
          // 2. Ride illuminated Glass Elevator vertically to target floor
          waypoints.push({
            x: bounds.elevatorCenterX,
            y: assigned.y,
            phase: 'elevator',
            floorLabel: destFloorLabel,
          });
          // 3. Walk out of elevator into destination room slot
          waypoints.push({
            x: assigned.x,
            y: assigned.y,
            phase: 'walk',
            floorLabel: destFloorLabel,
          });
        }

        existing.targetRoomId = assigned.room.id;
        existing.targetX = assigned.x;
        existing.targetY = assigned.y;
        existing.assignedSlotX = assigned.x;
        existing.assignedSlotY = assigned.y;
        existing.defaultFacing = assigned.facing;
        existing.waypoints = waypoints;
        existing.isStrolling = false;
        existing.delayRemainingMs = staggerIdx * 90;
        staggerIdx += 1;
      }
    }

    if (hasDisplayInit) {
      setMotionDisplayMap((prev) => ({ ...prev, ...nextDisplayUpdates }));
    }
  }, [activeNodes, actorAssignments, bounds]);

  // Adaptive 60 FPS / idle-sleep motion loop: runs at 60fps ONLY when an actor or elevator is
  // actively moving/dragging, and throttles to ~6Hz when everyone is stationary (eliminates idle GPU/CPU burn).
  useEffect(() => {
    let rafId = 0;
    let idleTimerId: number | null = null;
    let cancelled = false;
    let prevTs = performance.now();
    const lastActorTransform = new Map<string, string>();
    let lastCabinTransform = '';

    const scheduleStep = (active: boolean) => {
      if (cancelled) return;
      if (active) {
        rafId = window.requestAnimationFrame(step);
      } else {
        idleTimerId = window.setTimeout(() => {
          idleTimerId = null;
          if (!cancelled) {
            prevTs = performance.now();
            rafId = window.requestAnimationFrame(step);
          }
        }, 160);
      }
    };

    const step = (now: number) => {
      rafId = 0;
      if (cancelled) return;
      if (typeof document !== 'undefined' && document.hidden) {
        prevTs = now;
        scheduleStep(false);
        return;
      }
      const dtMs = Math.min(48, Math.max(0, now - prevTs));
      const dtSec = dtMs / 1000;
      prevTs = now;

      let displayChanged = false;
      let anyActiveMotion = Boolean(dragRef.current?.isDragging);
      const changedSnapshots: Record<string, ActorMotionDisplay> = {};

      let elevatorTargetGroundY: number | null = null;
      let elevatorRiderFloorLabel: string | null = null;

      for (const [nodeId, m] of motionMapRef.current.entries()) {
        if (m.waypoints.length > 0) anyActiveMotion = true;
        const isBeingDragged =
          dragRef.current?.isDragging && dragRef.current.nodeId === nodeId;

        if (!isBeingDragged) {
          const prevPhase = m.phase;
          const prevFacing = m.facing;
          const prevMoving = m.isMoving;
          const prevStrolling = m.isStrolling;
          const prevFloorLabel = m.elevatorFloorLabel;

          if (m.waypoints.length > 0) {
            if (m.delayRemainingMs > 0) {
              m.delayRemainingMs = Math.max(0, m.delayRemainingMs - dtMs);
            } else {
              const wp = m.waypoints[0];
              const dx = wp.x - m.x;
              const dy = wp.y - m.y;
              const dist = Math.hypot(dx, dy);
              const speed =
                wp.phase === 'elevator'
                  ? ELEVATOR_SPEED_PX
                  : wp.isStroll
                    ? STROLL_SPEED_PX
                    : WALK_SPEED_PX;
              const maxStep = speed * dtSec;

              if (wp.phase === 'walk' && Math.abs(dx) > 1.5) {
                m.facing = dx >= 0 ? 'right' : 'left';
              }

              if (dist <= maxStep || dist < 1.2) {
                m.x = wp.x;
                m.y = wp.y;
                m.waypoints.shift();
                if (m.waypoints.length === 0) {
                  m.phase = 'idle';
                  m.isMoving = false;
                  m.isStrolling = false;
                  m.facing = m.defaultFacing;
                } else {
                  const nextWp = m.waypoints[0];
                  m.phase = nextWp.phase;
                  m.isMoving = true;
                  m.isStrolling = Boolean(nextWp.isStroll);
                  if (nextWp.floorLabel) {
                    m.elevatorFloorLabel = nextWp.floorLabel;
                  }
                }
              } else {
                m.x += (dx / dist) * maxStep;
                m.y += (dy / dist) * maxStep;
                m.phase = wp.phase;
                m.isMoving = true;
                m.isStrolling = Boolean(wp.isStroll);
                if (wp.floorLabel) {
                  m.elevatorFloorLabel = wp.floorLabel;
                }
              }
            }
          } else {
            m.phase = 'idle';
            m.isMoving = false;
            m.isStrolling = false;
          }

          // Drive elevator cabin smoothly when riding or waiting to board
          if (m.phase === 'elevator') {
            elevatorTargetGroundY = m.y;
            elevatorRiderFloorLabel = m.elevatorFloorLabel;
          } else if (
            elevatorTargetGroundY === null &&
            m.waypoints.some((w) => w.phase === 'elevator')
          ) {
            elevatorTargetGroundY = m.y;
          }

          if (
            prevPhase !== m.phase ||
            prevFacing !== m.facing ||
            prevMoving !== m.isMoving ||
            prevStrolling !== m.isStrolling ||
            prevFloorLabel !== m.elevatorFloorLabel
          ) {
            displayChanged = true;
            changedSnapshots[nodeId] = {
              facing: m.facing,
              phase: m.phase,
              isMoving: m.isMoving,
              isStrolling: m.isStrolling,
              elevatorFloorLabel: m.elevatorFloorLabel,
            };
          }
        }

        // Apply transform ONLY when actor position actually changed (zero idle style invalidation)
        const domEl = actorDomRefs.current.get(nodeId);
        if (domEl) {
          const rx = isBeingDragged ? dragRef.current!.worldX : m.x;
          const ry = isBeingDragged ? dragRef.current!.worldY : m.y;
          const nextTf = `translate3d(${rx.toFixed(1)}px, ${ry.toFixed(1)}px, 0)`;
          if (lastActorTransform.get(nodeId) !== nextTf) {
            lastActorTransform.set(nodeId, nextTf);
            domEl.style.transform = nextTf;
          }
        }
      }

      // Smoothly move illuminated Elevator Cabin (skip DOM writes when stationary)
      const curCabinY = elevatorCabinGroundYRef.current;
      const desiredCabinY =
        elevatorTargetGroundY !== null ? elevatorTargetGroundY : curCabinY;
      const cabinDiff = desiredCabinY - curCabinY;
      let nextCabinY = curCabinY;
      let dirSymbol = '●';
      if (Math.abs(cabinDiff) > 0.6) {
        anyActiveMotion = true;
        const cabinStep = Math.min(Math.abs(cabinDiff), ELEVATOR_SPEED_PX * 1.15 * dtSec);
        nextCabinY = curCabinY + Math.sign(cabinDiff) * cabinStep;
        dirSymbol = cabinDiff < 0 ? '▲' : '▼';
      } else {
        nextCabinY = desiredCabinY;
      }
      elevatorCabinGroundYRef.current = nextCabinY;

      if (elevatorCabinRef.current) {
        const cabinTop = nextCabinY - bounds.roofH - ELEVATOR_CABIN_H;
        const nextCabinTf = `translate3d(0, ${cabinTop.toFixed(1)}px, 0)`;
        if (lastCabinTransform !== nextCabinTf) {
          lastCabinTransform = nextCabinTf;
          elevatorCabinRef.current.style.transform = nextCabinTf;
        }
      }
      if (elevatorDirRef.current && elevatorDirRef.current.textContent !== dirSymbol) {
        elevatorDirRef.current.textContent = dirSymbol;
      }
      if (elevatorFloorBadgeRef.current) {
        // Determine nearest floor label for cabin readout
        let nearestLabel = elevatorRiderFloorLabel ?? getFloorLabel(bounds.sortedFloors[0] ?? 0);
        if (!elevatorRiderFloorLabel) {
          let bestDist = Infinity;
          for (const f of bounds.sortedFloors) {
            const d = Math.abs(bounds.floorGroundY(f) - nextCabinY);
            if (d < bestDist) {
              bestDist = d;
              nearestLabel = getFloorLabel(f);
            }
          }
        }
        if (elevatorFloorBadgeRef.current.textContent !== nearestLabel) {
          elevatorFloorBadgeRef.current.textContent = nearestLabel;
        }
      }

      if (displayChanged) {
        setMotionDisplayMap((prev) => ({ ...prev, ...changedSnapshots }));
      }

      scheduleStep(anyActiveMotion || displayChanged);
    };

    rafId = window.requestAnimationFrame(step);
    return () => {
      cancelled = true;
      if (rafId) window.cancelAnimationFrame(rafId);
      if (idleTimerId !== null) window.clearTimeout(idleTimerId);
    };
  }, [bounds]);

  // Convert screen client coords -> shelter world coords
  const clientToWorld = useCallback((clientX: number, clientY: number) => {
    const stageRect = stageRef.current?.getBoundingClientRect();
    const sx = clientX - (stageRect?.left ?? 0);
    const sy = clientY - (stageRect?.top ?? 0);
    const vp = viewportRef.current;
    return {
      x: (sx - vp.tx) / vp.zoom,
      y: (sy - vp.ty) / vp.zoom,
    };
  }, []);

  // Hit-test world coords against shelter rooms
  const findRoomAtWorldPoint = useCallback(
    (wx: number, wy: number): ShelterRoom | null => {
      for (const room of shelter.rooms) {
        const rect = roomRectsMap.get(room.id);
        if (!rect) continue;
        if (
          wx >= rect.x - 6 &&
          wx <= rect.x + rect.w + 6 &&
          wy >= rect.y - 10 &&
          wy <= rect.y + rect.h + 14
        ) {
          return room;
        }
      }
      return null;
    },
    [roomRectsMap, shelter.rooms],
  );

  // Smooth mouse-wheel zoom anchored around cursor
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      const mx = e.clientX - rect.left;
      const my = e.clientY - rect.top;
      const vp = viewportRef.current;
      const factor = Math.exp(-e.deltaY * 0.0014);
      const nextZoom = clamp(Number((vp.zoom * factor).toFixed(3)), MIN_ZOOM, MAX_ZOOM);
      const ratio = nextZoom / vp.zoom;
      onViewportChange({
        tx: mx - (mx - vp.tx) * ratio,
        ty: my - (my - vp.ty) * ratio,
        zoom: nextZoom,
      });
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      el.removeEventListener('wheel', onWheel);
    };
  }, [onViewportChange]);

  // Global pointer move/up handlers for both Actor Pick-Up Drag & Background Pan
  useEffect(() => {
    const onPointerMove = (e: PointerEvent) => {
      const drag = dragRef.current;
      if (drag && e.pointerId === drag.pointerId) {
        const dx = e.clientX - drag.startClientX;
        const dy = e.clientY - drag.startClientY;
        const dist = Math.hypot(dx, dy);
        if (!drag.isDragging && dist > 7) {
          drag.isDragging = true;
          setActiveBuildBayKey(null);
          // Clear any active quip/override so drag state & drop prompt display cleanly
          if (overrideActionRef.current[drag.nodeId]) {
            setOverrideActionByNode((prev) => {
              if (!prev[drag.nodeId]) return prev;
              const next = { ...prev };
              delete next[drag.nodeId];
              return next;
            });
          }
        }
        if (drag.isDragging) {
          const world = clientToWorld(e.clientX, e.clientY);
          const now = performance.now();
          const dt = Math.max(8, now - drag.lastTime);
          const vx = ((e.clientX - drag.lastClientX) / dt) * 16;
          drag.lastClientX = e.clientX;
          drag.lastTime = now;
          drag.worldX = world.x;
          // Hang character cleanly from cursor near head/collar
          drag.worldY = world.y + ACTOR_SIZE_PX * 0.62;
          drag.tiltDeg = clamp(drag.tiltDeg * 0.6 + vx * 0.85, -18, 18);

          const hovered = findRoomAtWorldPoint(world.x, world.y);
          const hoveredId = hovered?.id ?? null;
          drag.hoveredRoomId = hoveredId;

          const domEl = actorDomRefs.current.get(drag.nodeId);
          if (domEl) {
            domEl.style.transform = `translate3d(${drag.worldX.toFixed(1)}px, ${drag.worldY.toFixed(1)}px, 0)`;
          }
          setActiveDragView({
            nodeId: drag.nodeId,
            hoveredRoomId: hoveredId,
            tiltDeg: Number(drag.tiltDeg.toFixed(1)),
          });
        }
        return;
      }

      const pan = panRef.current;
      if (pan && e.pointerId === pan.pointerId) {
        const dx = e.clientX - pan.startClientX;
        const dy = e.clientY - pan.startClientY;
        if (Math.hypot(dx, dy) > 4) {
          pan.moved = true;
        }
        onViewportChange({
          ...viewportRef.current,
          tx: pan.startTx + dx,
          ty: pan.startTy + dy,
        });
      }
    };

    const onPointerUp = (e: PointerEvent) => {
      const drag = dragRef.current;
      if (drag && e.pointerId === drag.pointerId) {
        dragRef.current = null;
        setActiveDragView(null);

        if (drag.isDragging) {
          const world = clientToWorld(e.clientX, e.clientY);
          const hoveredRoom = findRoomAtWorldPoint(world.x, world.y);
          const motion = motionMapRef.current.get(drag.nodeId);

          if (hoveredRoom) {
            const rect = roomRectsMap.get(hoveredRoom.id);
            if (motion && rect) {
              const droppedX = clamp(world.x, rect.x + 28, rect.x + rect.w - 28);
              motion.x = droppedX;
              motion.y = rect.groundY;
              const droppedInSameRoom = motion.targetRoomId === hoveredRoom.id;
              if (droppedInSameRoom) {
                // Keep actor right where dropped in the same room so dragging onto a peer triggers organic occlusion
                motion.targetX = droppedX;
                motion.targetY = rect.groundY;
                motion.waypoints = [];
                motion.phase = 'idle';
                motion.isMoving = false;
                motion.isStrolling = false;
                motion.delayRemainingMs = 0;
              } else {
                motion.targetRoomId = hoveredRoom.id;
                motion.targetX = droppedX;
                motion.targetY = rect.groundY;
                motion.waypoints = [];
                motion.phase = 'idle';
                motion.isMoving = false;
                motion.isStrolling = false;
              }
            }
            onDropActorToRoom(drag.nodeId, hoveredRoom);
            checkSpatialOcclusionForMover(drag.nodeId, hoveredRoom.id);
          } else if (motion) {
            // Dropped outside any room -> snap smoothly back to current room slot
            motion.x = motion.targetX;
            motion.y = motion.targetY;
            motion.waypoints = [];
            motion.phase = 'idle';
            motion.isMoving = false;
          }
        } else {
          // Short click -> select + cycle variantSeed & trigger 3.2s click reaction with cute quip; double-click -> open records dossier!
          const now = Date.now();
          const prev = lastClickTimeRef.current;
          const isDoubleClick = prev.nodeId === drag.nodeId && now - prev.ts < 340;
          lastClickTimeRef.current = { nodeId: drag.nodeId, ts: now };

          onSelectNode(drag.nodeId);
          if (mode !== 'live') {
            triggerNodeOverride(drag.nodeId, 'click', 3200, 'click');
          }

          if (isDoubleClick && !onOpenNodeRecords) {
            onOpenNodeChat(drag.nodeId);
          }
        }
        return;
      }

      const pan = panRef.current;
      if (pan && e.pointerId === pan.pointerId) {
        const wasClick = !pan.moved;
        panRef.current = null;
        if (wasClick) {
          setActiveBuildBayKey(null);
        }
      }
    };

    window.addEventListener('pointermove', onPointerMove);
    window.addEventListener('pointerup', onPointerUp);
    window.addEventListener('pointercancel', onPointerUp);
    return () => {
      window.removeEventListener('pointermove', onPointerMove);
      window.removeEventListener('pointerup', onPointerUp);
      window.removeEventListener('pointercancel', onPointerUp);
    };
  }, [
    checkSpatialOcclusionForMover,
    clientToWorld,
    findRoomAtWorldPoint,
    onDropActorToRoom,
    onOpenNodeChat,
    onOpenNodeRecords,
    onSelectNode,
    onViewportChange,
    roomRectsMap,
    triggerNodeOverride,
  ]);

  const handleStagePointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0 && e.button !== 1) return;
    panRef.current = {
      pointerId: e.pointerId,
      startClientX: e.clientX,
      startClientY: e.clientY,
      startTx: viewport.tx,
      startTy: viewport.ty,
      moved: false,
    };
  };

  const handleActorPointerDown = (
    e: ReactPointerEvent<HTMLDivElement>,
    nodeId: string,
  ) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    bringNodeToFront(nodeId);

    const m = motionMapRef.current.get(nodeId);
    const assigned = actorAssignments.slotByNode.get(nodeId);
    const startX = m?.x ?? assigned?.x ?? 0;
    const startY = m?.y ?? assigned?.y ?? 0;

    if (blueprintMode === 'build') {
      // In BUILD mode, click selects employee without initiating drag
      onSelectNode(nodeId);
      return;
    }

    const clickedNode = activeNodesRef.current.find((n) => n.node_id === nodeId);
    if (
      clickedNode &&
      (clickedNode.lifecycle_state === 1 ||
        clickedNode.lifecycle_state === 5 ||
        clickedNode.lifecycle_state === 6)
    ) {
      // Offline / Sleeping employees do not react to clicks, drags, or physical actions
      onSelectNode(nodeId);
      return;
    }

    dragRef.current = {
      nodeId,
      pointerId: e.pointerId,
      startClientX: e.clientX,
      startClientY: e.clientY,
      lastClientX: e.clientX,
      lastTime: performance.now(),
      isDragging: false,
      worldX: startX,
      worldY: startY,
      tiltDeg: 0,
      hoveredRoomId: null,
    };
  };

  const handleActorContextMenu = (e: ReactMouseEvent<HTMLDivElement>, nodeId: string) => {
    e.preventDefault();
    e.stopPropagation();
    onSelectNode(nodeId);
    onContextMenuActor(nodeId, e.clientX, e.clientY);
  };

  const handleActorDoubleClick = (e: ReactMouseEvent<HTMLDivElement>, nodeId: string) => {
    e.stopPropagation();
    onSelectNode(nodeId);
    if (onOpenNodeRecords) {
      onOpenNodeRecords(nodeId);
    } else {
      onOpenNodeChat(nodeId);
    }
  };

  // Expansion & Room Building actions
  const handleBuildRoomInSlot = (slot: ShelterBuildSlot, kind: ShelterRoomKind) => {
    const catalog = getShelterRoomCatalogItem(kind);
    const next = addRoomToShelter(
      shelter,
      slot.floorIndex,
      slot.side,
      slot.slotStart,
      kind,
      kind === 'meeting' ? { bind_space_id: 'sp_team' } : undefined,
    );
    setActiveBuildBayKey(null);
    if (next !== shelter) {
      onCommitShelterChange(
        next,
        `[shelter] 在 ${getFloorLabel(slot.floorIndex)} 扩建了新房间「${catalog.name}」`,
      );
    }
  };

  const handleDeleteRoom = (e: ReactMouseEvent, room: ShelterRoom) => {
    e.stopPropagation();
    if (room.kind === 'office' && officeRoomCount <= 1) return;
    const next = removeRoomFromShelter(shelter, room.id);
    if (next !== shelter) {
      onCommitShelterChange(next, `[shelter] 已拆除房间「${room.label}」`);
    }
  };

  const handleAddFloor = (direction: 'up' | 'down') => {
    const next = addFloorToShelter(shelter, direction);
    const topF = next.floors[0];
    const botF = next.floors[next.floors.length - 1];
    const label = getFloorLabel(direction === 'up' ? topF : botF);
    onCommitShelterChange(
      next,
      `[shelter] 已${direction === 'up' ? '向上加盖' : '向下挖掘'}新楼层 ${label}`,
    );
  };

  const handleExpandWing = (side: 'left' | 'right') => {
    const next = expandShelterWings(shelter, side);
    onCommitShelterChange(
      next,
      `[shelter] 已向${side === 'left' ? '左翼' : '右翼'}扩建 1 列新房槽`,
    );
  };

  const topFloor = bounds.sortedFloors[0] ?? 1;
  const bottomFloor = bounds.sortedFloors[bounds.sortedFloors.length - 1] ?? 0;

  // Compute handoff beam coordinates if active
  const handoffLine = useMemo(() => {
    if (!activeHandoff) return null;
    const fromSlot = actorAssignments.slotByNode.get(activeHandoff.fromNodeId);
    const toSlot = actorAssignments.slotByNode.get(activeHandoff.toNodeId);
    if (!fromSlot || !toSlot) return null;
    const fromM = motionMapRef.current.get(activeHandoff.fromNodeId);
    const toM = motionMapRef.current.get(activeHandoff.toNodeId);
    return {
      x1: fromM?.x ?? fromSlot.x,
      y1: (fromM?.y ?? fromSlot.y) - 46,
      x2: toM?.x ?? toSlot.x,
      y2: (toM?.y ?? toSlot.y) - 46,
    };
  }, [activeHandoff, actorAssignments]);

  const hoveredDropRoom = activeDragView?.hoveredRoomId
    ? shelter.rooms.find((r) => r.id === activeDragView.hoveredRoomId) ?? null
    : null;

  const activeSkin = useMemo(() => getWorldSkin(worldSkinId), [worldSkinId]);

  const bulletinData = useMemo(() => {
    let running = 0;
    let review = 0;
    let queued = 0;
    let done = 0;
    let failed = 0;
    const cards: Array<{
      id: string;
      goalId: string;
      title: string;
      ownerLabel: string;
      status: number;
      pct: number;
      rank: number;
      isGoalDraft: boolean;
      stageNote?: string;
    }> = [];

    const resolveShortOwner = (nid?: string | null): string => {
      if (!nid) return '待领';
      const n = nodes.find((x) => x.node_id === nid);
      return (
        avatarBindings[nid]?.display_name ||
        getNodeDisplayProfile(nid, n?.core_payload.essence).shortName ||
        nid
      );
    };

    for (const bundle of goals) {
      if (bundle.goal.status === 0 && bundle.subtasks.length === 0) {
        queued += 1;
        cards.push({
          id: bundle.goal.goal_id,
          goalId: bundle.goal.goal_id,
          title: bundle.goal.objective,
          ownerLabel: '待拆解',
          status: 1,
          pct: 8,
          rank: 3,
          isGoalDraft: true,
        });
      }
      for (const st of bundle.subtasks) {
        const prog = subtaskProgressMap[st.subtask_id];
        const pct =
          st.status === 4
            ? 100
            : typeof prog?.progress_pct === 'number'
              ? prog.progress_pct
              : st.status === 3
                ? 88
                : st.status === 2
                  ? 45
                  : st.status === 1
                    ? 12
                    : 5;
        if (st.status === 2) running += 1;
        else if (st.status === 3) review += 1;
        else if (st.status === 4) done += 1;
        else if (st.status === 5) failed += 1;
        else queued += 1;

        const rank =
          st.status === 2
            ? 0
            : st.status === 3
              ? 1
              : st.status === 5
                ? 2
                : st.status === 1
                  ? 3
                  : st.status === 0
                    ? 4
                    : 5;
        cards.push({
          id: st.subtask_id,
          goalId: bundle.goal.goal_id,
          title: st.content,
          ownerLabel: resolveShortOwner(st.owner_node_id),
          status: st.status,
          pct,
          rank,
          isGoalDraft: false,
          stageNote: prog?.stage_note || st.result_summary || undefined,
        });
      }
    }

    cards.sort((a, b) => a.rank - b.rank);
    return {
      total: cards.length,
      running,
      review,
      queued,
      done,
      failed,
      cards,
    };
  }, [avatarBindings, goals, nodes, subtaskProgressMap]);

  return (
    <div
      ref={stageRef}
      className={`shelter-stage ${blueprintMode === 'build' ? 'mode-build' : 'mode-run'} ${
        activeDragView ? 'is-dragging-actor' : ''
      }`}
      data-theme={theme}
      data-world-skin={activeSkin.id}
      style={
        {
          '--skin-accent': activeSkin.visualTheme.accent,
          '--skin-roof-bg': activeSkin.visualTheme.roofBg,
          '--skin-building-border': activeSkin.visualTheme.buildingBorder,
          '--skin-slab-bg': activeSkin.visualTheme.slabBg,
          '--skin-canvas-tint': activeSkin.visualTheme.canvasTint,
        } as CSSProperties
      }
      onPointerDown={handleStagePointerDown}
    >
      <div
        className="shelter-world"
        style={{
          transform: `translate3d(${viewport.tx}px, ${viewport.ty}px, 0) scale(${viewport.zoom})`,
        }}
      >
        {/* BUILD MODE: TOP / BOTTOM / LEFT / RIGHT EXPANSION STRIPS */}
        {blueprintMode === 'build' && (
          <>
            <button
              type="button"
              className="shelter-expand-btn expand-top"
              style={{ width: bounds.totalW }}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => handleAddFloor('up')}
              title="向上加盖一层新楼层"
            >
              <Plus size={13} />
              <span>向上加盖新楼层 ({getFloorLabel(topFloor + 1)})</span>
            </button>

            <button
              type="button"
              className="shelter-expand-btn expand-bottom"
              style={{ top: bounds.totalH + 14, width: bounds.totalW }}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => handleAddFloor('down')}
              title="向下挖掘一层新的地下楼层"
            >
              <Plus size={13} />
              <span>向下挖掘地下层 ({getFloorLabel(bottomFloor - 1)})</span>
            </button>

            <button
              type="button"
              className="shelter-expand-btn expand-left"
              style={{ height: bounds.totalH - bounds.roofH - bounds.foundationH, top: bounds.roofH }}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => handleExpandWing('left')}
              title="向左翼扩建一列新建筑槽位"
            >
              <Plus size={13} />
              <span>向左扩建</span>
            </button>

            <button
              type="button"
              className="shelter-expand-btn expand-right"
              style={{
                left: bounds.totalW + 14,
                height: bounds.totalH - bounds.roofH - bounds.foundationH,
                top: bounds.roofH,
              }}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => handleExpandWing('right')}
              title="向右翼扩建一列新建筑槽位"
            >
              <Plus size={13} />
              <span>向右扩建</span>
            </button>
          </>
        )}

        {/* ARCHITECTURAL CUTAWAY BUILDING SHELL */}
        <div
          className="shelter-building"
          style={{
            width: bounds.totalW,
            height: bounds.totalH,
          }}
        >
          {/* Rooftop Parapet Strip */}
          <div className="shelter-roof" style={{ height: bounds.roofH }}>
            <div className="shelter-roof-accent-bar" />
            <div className="shelter-roof-title mono">
              <span className="shelter-roof-led" />
              <span>{getWorldSkin(worldSkinId).rooftopTitle}</span>
            </div>
            {(() => {
              const workingNodes = activeNodes.filter((n) => n.lifecycle_state === 3);
              if (workingNodes.length === 0 || !onOpenTeamFeed) return null;
              return (
                <button
                  type="button"
                  className="shelter-roof-live-pill"
                  onPointerDown={(e) => e.stopPropagation()}
                  onClick={() => onOpenTeamFeed()}
                  title="点击查看实时对话与协作实况"
                >
                  <span className="shelter-roof-live-dot" />
                  <span>{workingNodes.length} 位同事正在协作 · 查看实况</span>
                </button>
              );
            })()}
            <div className="shelter-roof-stats mono">
              <span>{bounds.sortedFloors.length}F</span>
              <span>·</span>
              <span>{shelter.rooms.length} 房间</span>
              <span>·</span>
              <span>{activeNodes.length} 在职</span>
            </div>
          </div>

          {/* Floor Slabs & Floor Level Tags */}
          {bounds.sortedFloors.map((floorIndex) => {
            const slabTop = bounds.floorGroundY(floorIndex);
            const floorTop = bounds.floorTopY(floorIndex);
            return (
              <div key={`floor-struct-${floorIndex}`}>
                {/* Left exterior floor level badge */}
                <div
                  className="shelter-floor-tag mono"
                  style={{ top: floorTop + 14 }}
                  title={getFloorTitle(floorIndex)}
                >
                  {getFloorLabel(floorIndex)}
                </div>
                {/* Heavy structural concrete/steel slab */}
                <div
                  className="shelter-floor-slab"
                  style={{
                    top: slabTop,
                    height: SHELTER_SLAB_H,
                  }}
                >
                  <span className="shelter-slab-floor-code mono">
                    {getFloorTitle(floorIndex)}
                  </span>
                </div>
              </div>
            );
          })}

          {/* Central Animated Glass Elevator Shaft */}
          <div
            className="shelter-elevator-shaft"
            style={{
              left: bounds.elevatorX,
              top: bounds.roofH,
              width: bounds.elevatorW,
              height: bounds.sortedFloors.length * SHELTER_FLOOR_H,
            }}
          >
            <div className="shelter-elevator-rail rail-left" />
            <div className="shelter-elevator-rail rail-right" />
            <div className="shelter-elevator-cable" />

            {/* Per-floor elevator doors & floor badges */}
            {bounds.sortedFloors.map((floorIndex) => {
              const relTop = bounds.floorTopY(floorIndex) - bounds.roofH;
              return (
                <div
                  key={`elev-land-${floorIndex}`}
                  className="shelter-elevator-landing"
                  style={{ top: relTop, height: SHELTER_ROOM_INTERIOR_H }}
                >
                  <div className="shelter-elevator-floor-pill mono">
                    {getFloorLabel(floorIndex)}
                  </div>
                  <div className="shelter-elevator-doors">
                    <span className="shelter-elevator-door left" />
                    <span className="shelter-elevator-door right" />
                  </div>
                </div>
              );
            })}

            {/* Live Illuminated Moving Elevator Cabin (60 FPS transform) */}
            <div
              ref={elevatorCabinRef}
              className="shelter-elevator-cabin"
              style={{
                height: ELEVATOR_CABIN_H,
                transform: `translate3d(0, ${(
                  bounds.floorGroundY(0) -
                  bounds.roofH -
                  ELEVATOR_CABIN_H
                ).toFixed(1)}px, 0)`,
              }}
            >
              <div className="shelter-cabin-header mono">
                <span ref={elevatorDirRef} className="shelter-cabin-dir">
                  ●
                </span>
                <span ref={elevatorFloorBadgeRef} className="shelter-cabin-floor">
                  1F
                </span>
              </div>
              <div className="shelter-cabin-ceiling-led" />
              <div className="shelter-cabin-glass" />
              <div className="shelter-cabin-floor-bar" />
            </div>
          </div>

          {/* 6 Bespoke Cutaway Rooms */}
          {shelter.rooms.map((room) => {
            const rect = roomRectsMap.get(room.id);
            if (!rect) return null;
            const occupants = actorAssignments.occupantsByRoom.get(room.id) ?? [];
            const hasBusyResident = occupants.some((n) => n.lifecycle_state === 3);
            const boundSpace = room.bind_space_id
              ? spaces.find((s) => s.space_id === room.bind_space_id)
              : null;
            const meetingMemberCount =
              room.kind === 'meeting'
                ? Math.max(occupants.length, boundSpace?.member_ids.length ?? 0)
                : occupants.length;
            const isDropTarget = activeDragView?.hoveredRoomId === room.id;
            const canDelete =
              blueprintMode === 'build' &&
              !(room.kind === 'office' && officeRoomCount <= 1);
            const isInteractiveRoom =
              blueprintMode === 'run' &&
              (room.kind === 'server' ||
                room.kind === 'approval' ||
                room.kind === 'meeting' ||
                room.kind === 'lounge' ||
                room.kind === 'bulletin');

            const headerSub =
              room.kind === 'meeting'
                ? `${room.bind_space_id ?? 'sp_team'} (${occupants.length} 人)`
                : room.kind === 'approval' && approvals.length > 0
                  ? `${approvals.length} 待审批`
                  : room.kind === 'bulletin'
                    ? bulletinData.total > 0
                      ? `${bulletinData.total} 张公告`
                      : '待贴公告'
                    : `${occupants.length}/${room.capacity}`;

            return (
              <div
                key={room.id}
                className={`shelter-room kind-${room.kind} ${
                  isDropTarget ? 'is-drop-target' : ''
                } ${isInteractiveRoom ? 'is-clickable' : ''}`}
                style={
                  {
                    left: rect.x,
                    top: rect.y,
                    width: rect.w,
                    height: rect.h,
                    '--room-accent': room.accent,
                  } as CSSProperties
                }
                onClick={(e) => {
                  if (blueprintMode !== 'run') return;
                  if (activeDragView) return;
                  e.stopPropagation();
                  setActiveBuildBayKey(null);
                  if (isInteractiveRoom) {
                    onOpenRoomDrawer(room.kind, room);
                  }
                }}
              >
                <RoomInteriorArt
                  room={room}
                  w={rect.w}
                  h={rect.h}
                  theme={theme}
                  hasBusyResident={hasBusyResident}
                  meetingMemberCount={meetingMemberCount}
                  memoryTierCounts={memoryTierCounts}
                  pendingApprovalCount={approvals.length}
                  flowCount={flows.filter((f) => f.enabled).length}
                />

                {/* Top recessed ceiling shadow */}
                <div className="shelter-room-ceiling-shadow" />

                {/* Clean top-left glass header pill */}
                <div className="shelter-room-header">
                  <span
                    className="shelter-room-dot"
                    style={{ background: room.accent }}
                  />
                  <span className="shelter-room-name">{room.label}</span>
                  <span className="shelter-room-meta mono">{headerSub}</span>
                </div>

                {/* INTERACTIVE IN-ROOM CORKBOARD MISSION WALL (`room.kind === 'bulletin'`) */}
                {room.kind === 'bulletin' && blueprintMode === 'run' && (
                  <>
                    <div
                      className="room-bulletin-topbar"
                      onPointerDown={(e) => e.stopPropagation()}
                    >
                      <span className="room-bulletin-stat-pill mono">
                        {`执${bulletinData.running} · 验${bulletinData.review} · 待${bulletinData.queued}`}
                      </span>
                      <button
                        type="button"
                        className="room-bulletin-mini-btn is-add"
                        onClick={(ev) => {
                          ev.stopPropagation();
                          setInRoomModal({ kind: 'composer' });
                        }}
                        title="在展板上直接贴一条新任务公告"
                      >
                        <Plus size={10} />
                      </button>
                      <button
                        type="button"
                        className="room-bulletin-mini-btn"
                        onClick={(ev) => {
                          ev.stopPropagation();
                          onOpenKanban?.(null);
                        }}
                        title="展开全屏任务看板"
                      >
                        <Maximize2 size={9} />
                      </button>
                    </div>

                    <div
                      className="room-bulletin-cards-layer"
                      onPointerDown={(e) => e.stopPropagation()}
                      onWheel={(e) => e.stopPropagation()}
                    >
                      {bulletinData.cards.map((card) => {
                        const tone =
                          card.status === 2
                            ? 'running'
                            : card.status === 3
                              ? 'review'
                              : card.status === 4
                                ? 'done'
                                : card.status === 5
                                  ? 'failed'
                                  : 'queued';
                        return (
                          <button
                            key={card.id}
                            type="button"
                            className={`room-sticky-card tone-${tone}`}
                            onClick={(ev) => {
                              ev.stopPropagation();
                              setInRoomModal(
                                card.isGoalDraft
                                  ? { kind: 'goal_draft', goalId: card.goalId }
                                  : { kind: 'subtask', subtaskId: card.id },
                              );
                            }}
                            title={`${card.title}\n负责：${card.ownerLabel} · 进度 ${card.pct}%${card.stageNote ? `\n进展：${card.stageNote}` : ''}\n点击直接在此处查看、改派 AI 或更新进度`}
                          >
                            <span className="room-sticky-tack" />
                            <span className="room-sticky-title">{card.title}</span>
                            <span className="room-sticky-meta">
                              <span className="room-sticky-owner">{card.ownerLabel}</span>
                              <span className="room-sticky-bar">
                                <span
                                  className="room-sticky-bar-fill"
                                  style={{ width: `${Math.max(8, card.pct)}%` }}
                                />
                              </span>
                              <span className="room-sticky-pct mono">{card.pct}%</span>
                            </span>
                          </button>
                        );
                      })}

                      <button
                        type="button"
                        className="room-sticky-add"
                        onClick={(ev) => {
                          ev.stopPropagation();
                          setInRoomModal({ kind: 'composer' });
                        }}
                        title="点击在展板上贴一张新任务公告"
                      >
                        <Plus size={10} />
                        <span>贴新任务</span>
                      </button>
                    </div>
                  </>
                )}

                {/* INTERACTIVE IN-ROOM PROPS FOR OTHER ROOMS */}
                {room.kind === 'approval' && blueprintMode === 'run' && approvals.length > 0 && (
                  <div
                    className="room-prop-bar is-approval"
                    onPointerDown={(e) => e.stopPropagation()}
                  >
                    <span className="room-prop-tag mono" title={`${approvals[0].node_id} 申请调用 ${approvals[0].tool_id}`}>
                      {approvals[0].node_id} · {approvals[0].tool_id}
                    </span>
                    <div className="room-prop-btn-row">
                      <button
                        type="button"
                        className="room-prop-btn tone-approve"
                        onClick={(ev) => {
                          ev.stopPropagation();
                          void onResolveApproval?.(approvals[0].approval_id, 1);
                        }}
                        title="直接在审批室放行此操作"
                      >
                        ✓ 批准
                      </button>
                      <button
                        type="button"
                        className="room-prop-btn tone-reject"
                        onClick={(ev) => {
                          ev.stopPropagation();
                          void onResolveApproval?.(approvals[0].approval_id, 0);
                        }}
                        title="直接在审批室拦截拒绝此操作"
                      >
                        ✕ 拒绝
                      </button>
                    </div>
                  </div>
                )}

                {room.kind === 'lounge' && blueprintMode === 'run' && (
                  <button
                    type="button"
                    className="room-hotspot-pill is-coffee"
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={(ev) => {
                      ev.stopPropagation();
                      onOpenRoomDrawer('lounge', room);
                    }}
                    title="点击咖啡机为全体在职 AI 成员续杯补活力 (+15%)"
                  >
                    ☕ 冲咖啡 +15%
                  </button>
                )}

                {room.kind === 'meeting' && blueprintMode === 'run' && (
                  <div
                    className="room-hotspot-group is-meeting"
                    onPointerDown={(e) => e.stopPropagation()}
                  >
                    {onOpenTeamFeed && (
                      <button
                        type="button"
                        className="room-hotspot-pill"
                        onClick={(ev) => {
                          ev.stopPropagation();
                          onOpenTeamFeed();
                        }}
                        title="打开团队群聊实况"
                      >
                        💬 群聊实况
                      </button>
                    )}
                    <button
                      type="button"
                      className="room-hotspot-pill"
                      onClick={(ev) => {
                        ev.stopPropagation();
                        onOpenRoomDrawer('meeting', room);
                      }}
                      title="配置多智能体协作接力规则"
                    >
                      ⚡ 协作流
                    </button>
                  </div>
                )}

                {room.kind === 'server' && blueprintMode === 'run' && (
                  <button
                    type="button"
                    className="room-hotspot-pill is-server"
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={(ev) => {
                      ev.stopPropagation();
                      onOpenRoomDrawer('server', room);
                    }}
                    title="打开团队资料库与员工海马体记忆面板"
                  >
                    📚 查阅资料
                  </button>
                )}

                {/* Live Declarative World Objects inside this zone */}
                {(() => {
                  const zoneObjects = worldObjects.filter((obj) => obj.zone_id === room.id);
                  if (zoneObjects.length === 0) return null;
                  return (
                    <div
                      className="shelter-room-objects"
                      onPointerDown={(e) => e.stopPropagation()}
                    >
                      {zoneObjects.map((obj) => {
                        const entries = Object.entries(obj.state ?? {}).slice(0, 2);
                        const summary =
                          obj.last_note ||
                          entries
                            .map(([k, v]) => `${k}:${typeof v === 'string' ? v.slice(0, 14) : String(v)}`)
                            .join(' · ');
                        return (
                          <button
                            key={obj.id}
                            type="button"
                            className="shelter-world-obj-pill is-clickable"
                            onClick={(ev) => {
                              ev.stopPropagation();
                              onSelectWorldObject?.(obj);
                            }}
                            title={`${obj.label} (${obj.id}) · 点击查看状态或互动\n${JSON.stringify(obj.state, null, 2)}${obj.last_actor_id ? `\n最近操作: ${obj.last_actor_id} (${obj.last_interaction ?? ''})` : ''}`}
                          >
                            <span>{obj.icon || '🧩'}</span>
                            <strong>{obj.label}</strong>
                            {summary && <span className="shelter-world-obj-state">{summary}</span>}
                          </button>
                        );
                      })}
                    </div>
                  );
                })()}

                {/* BUILD mode quick delete button */}
                {canDelete && (
                  <button
                    type="button"
                    className="shelter-room-del-btn"
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={(e) => handleDeleteRoom(e, room)}
                    title={`拆除 ${room.label}`}
                    aria-label={`拆除 ${room.label}`}
                  >
                    <X size={12} />
                  </button>
                )}

                {/* Drop target banner when dragging an employee over this room */}
                {isDropTarget && (
                  <div className="shelter-room-drop-banner">
                    {getDropBannerText(room)}
                  </div>
                )}
              </div>
            );
          })}

          {/* 1-Click Empty Build Bays (only visible in 装修/build mode so default view stays crisp) */}
          {blueprintMode === 'build' && emptyBuildSlots.map((slot) => {
            const slotKey = `${slot.floorIndex}:${slot.side}:${slot.slotStart}`;
            const isPickerOpen = activeBuildBayKey === slotKey;

            return (
              <div
                key={slotKey}
                className={`shelter-build-bay ${
                  blueprintMode === 'build' ? 'is-prominent' : 'is-subtle'
                } ${isPickerOpen ? 'is-picker-open' : ''}`}
                style={{
                  left: slot.x,
                  top: slot.y,
                  width: slot.w,
                  height: slot.h,
                }}
                onPointerDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  setActiveBuildBayKey((prev) => (prev === slotKey ? null : slotKey));
                }}
              >
                <div className="shelter-build-bay-inner">
                  <span className="shelter-build-bay-plus">
                    <Plus size={16} />
                  </span>
                  <span className="shelter-build-bay-label">扩建房间</span>
                  <span className="shelter-build-bay-sub mono">
                    {getFloorLabel(slot.floorIndex)} ·{' '}
                    {slot.side === 'left' ? '左翼' : '右翼'}
                    {slot.maxAvailableSpan >= 2 ? ' · 可建双格' : ''}
                  </span>
                </div>

                {isPickerOpen && (
                  <div
                    className="shelter-room-picker-popover glass-pill"
                    onPointerDown={(e) => e.stopPropagation()}
                    onClick={(e) => e.stopPropagation()}
                  >
                    <div className="shelter-picker-head">
                      <span>选择要建造的房间</span>
                      <button
                        type="button"
                        className="shelter-picker-close"
                        onClick={() => setActiveBuildBayKey(null)}
                      >
                        <X size={12} />
                      </button>
                    </div>
                    <div className="shelter-picker-grid">
                      {SHELTER_ROOM_CATALOG.map((item) => {
                        const effectiveSpan = Math.min(
                          item.defaultSpan,
                          slot.maxAvailableSpan,
                        );
                        return (
                          <button
                            key={item.kind}
                            type="button"
                            className="shelter-picker-item"
                            onClick={() => handleBuildRoomInSlot(slot, item.kind)}
                            title={item.desc}
                          >
                            <span className="shelter-picker-icon">{item.icon}</span>
                            <span className="shelter-picker-text">
                              <strong>{item.name}</strong>
                              <span className="mono">{effectiveSpan} 格宽</span>
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            );
          })}

          {/* Active Handoff Energy Arc Overlay */}
          {handoffLine && (
            <svg
              className="shelter-handoff-svg"
              width={bounds.totalW}
              height={bounds.totalH}
              viewBox={`0 0 ${bounds.totalW} ${bounds.totalH}`}
              aria-hidden="true"
            >
              <path
                d={`M ${handoffLine.x1} ${handoffLine.y1} Q ${(handoffLine.x1 + handoffLine.x2) / 2} ${
                  Math.min(handoffLine.y1, handoffLine.y2) - 48
                } ${handoffLine.x2} ${handoffLine.y2}`}
                fill="none"
                stroke="#38bdf8"
                strokeWidth="3"
                strokeDasharray="6 5"
                className="shelter-handoff-path"
              />
            </svg>
          )}

          {/* LIVE 2D ACTORS LAYER (60 FPS Direct Transform + Pick-Up Drag-and-Drop) */}
          <div className="shelter-actors-layer">
            {activeNodes.map((node, actorIdx) => {
              const assigned = actorAssignments.slotByNode.get(node.node_id);
              if (!assigned) return null;

              const selection = resolveAvatarSelection(null, avatarBindings, node.node_id);
              const profile = getNodeDisplayProfile(node.node_id, node.core_payload.essence);
              const displayName =
                avatarBindings[node.node_id]?.display_name ||
                profile.shortName ||
                node.node_id;
              const mobileLightweightMode = isLowMemoryMobileBrowser();
              const mobileFallbackPresetId = mobileLightweightMode
                ? inferBuiltInPresetIdForFallback(
                    selection.presetId,
                    selection.spritePackId,
                    node.node_id,
                  )
                : null;
              const effectivePresetId = mobileFallbackPresetId ?? selection.presetId;
              const effectiveIsBuiltIn = Boolean(mobileFallbackPresetId) || selection.isBuiltIn;
              const preset = getAvatarPresetById(effectivePresetId);
              const accent = preset?.accent || profile.accentColor || '#0284C7';
              const autoPackId =
                !mobileLightweightMode &&
                selection.isBuiltIn &&
                selection.presetId &&
                selection.presetId !== 'none'
                  ? `sp_aigengtu_${selection.presetId}`
                  : null;
              const spritePack = mobileLightweightMode
                ? null
                : (selection.spritePackId
                    ? spritePacks.find((p) => p.id === selection.spritePackId)
                    : null) ??
                  (autoPackId ? spritePacks.find((p) => p.id === autoPackId) : null) ??
                  null;

              const motionDisp = motionDisplayMap[node.node_id] ?? {
                facing: assigned.facing,
                phase: 'idle' as const,
                isMoving: false,
                isStrolling: false,
                elevatorFloorLabel: getFloorLabel(assigned.room.floorIndex),
              };
              const isDragged = activeDragView?.nodeId === node.node_id;
              const dragTiltDeg = isDragged ? activeDragView?.tiltDeg ?? 0 : 0;
              // Stagger initial idle variant per resident so idle characters start naturally crouched (0) or seated (1),
              // then independently rotate through humming, stretching, crouching & sitting over time!
              const variantSeed = (variantSeedByNode[node.node_id] ?? 0) + (actorIdx % 2);
              const rawOverride = overrideActionByNode[node.node_id];
              const isBusyNode =
                node.lifecycle_state === 3 || activePhaseByNode[node.node_id] !== undefined;
              const activeOverride =
                rawOverride &&
                rawOverride.until > Date.now() &&
                !(isBusyNode && rawOverride.source === 'ambient')
                  ? rawOverride
                  : null;

              const nodePhase =
                activePhaseByNode[node.node_id] ??
                (node.lifecycle_state === 3 && activePhase
                  ? (activePhase as PhaseCode)
                  : undefined);

              // Exact 12-state mapping: Offline & Sleeping strictly lock the actor into lying/resting pose
              // and block all overrides, ambient actions, and movement visuals until woken/online.
              const isNodeOffline = node.lifecycle_state === 1;
              const isNodeSleeping = node.lifecycle_state === 5;
              let stateSlot: SpriteActionSlot = 'idle';
              if ((isNodeOffline || node.lifecycle_state === 4) && node.reason_code === 201) {
                stateSlot = 'exhausted';
              } else if (isNodeOffline || isNodeSleeping) {
                stateSlot = 'sleeping';
              } else if (isDragged) {
                stateSlot = 'drag';
              } else if (motionDisp.isMoving && motionDisp.phase === 'walk') {
                stateSlot = 'walking';
              } else if (motionDisp.isMoving && motionDisp.phase === 'elevator') {
                stateSlot = 'idle';
              } else if (node.lifecycle_state === 4) {
                stateSlot = 'blocked';
              } else if (activeOverride) {
                stateSlot = activeOverride.slot;
              } else if (isBusyNode) {
                stateSlot = nodePhase === 1 ? 'thinking' : 'working';
              } else if (assigned.room.kind === 'lounge') {
                stateSlot = 'coffee';
              } else if (assigned.room.kind === 'meeting') {
                stateSlot = 'working';
              } else {
                stateSlot = 'idle';
              }

              // Contextual head bubble vs. live thought/speech bubble vs. cute floating speechQuip (mutually exclusive -> zero overlap!)
              const rawThoughtBubble = thoughtBubbleByNode[node.node_id];
              const activeThoughtBubble =
                rawThoughtBubble && rawThoughtBubble.until > Date.now() ? rawThoughtBubble : null;

              let bubbleText: string | null = null;
              let bubbleTone: 'cyan' | 'emerald' | 'amber' | 'violet' | 'pink' = 'cyan';
              let speechQuip: string | null = null;
              let quipKind: 'speech' | 'thought' = 'speech';

              if (isDragged) {
                bubbleText = hoveredDropRoom
                  ? `松手放入 ${hoveredDropRoom.label}`
                  : '拖到任意房间松手';
                bubbleTone = hoveredDropRoom?.kind === 'lounge' ? 'amber' : 'emerald';
              } else if (motionDisp.isMoving && motionDisp.phase === 'elevator') {
                bubbleText = `乘电梯 ${motionDisp.elevatorFloorLabel}`;
                bubbleTone = 'cyan';
              } else if (activeThoughtBubble) {
                speechQuip = activeThoughtBubble.text;
                quipKind = activeThoughtBubble.kind;
              } else if (
                motionDisp.isMoving &&
                motionDisp.phase === 'walk' &&
                !motionDisp.isStrolling
              ) {
                bubbleText = `前往 ${assigned.room.label}`;
                bubbleTone = 'cyan';
              } else if (activeOverride?.quip) {
                speechQuip = activeOverride.quip;
                quipKind = 'speech';
              } else if (nodePhase !== undefined) {
                const ph = lookupEntry(PHASE_CODE_DICT, nodePhase);
                bubbleText = ph.label;
                bubbleTone = nodePhase === 1 ? 'violet' : 'cyan';
              } else if (assigned.room.kind === 'approval' && node.lifecycle_state === 4) {
                bubbleText = '等待审批';
                bubbleTone = 'amber';
              } else if (assigned.room.kind === 'meeting') {
                bubbleText = '讨论中';
                bubbleTone = 'emerald';
              } else if (assigned.room.kind === 'lounge') {
                bubbleText = '☕ 小憩';
                bubbleTone = 'amber';
              }

              const lifeInfo = getShortLifecycleLabel(node, isBusyNode);
              const isSelected = selectedNodeId === node.node_id;
              const initPos = motionMapRef.current.get(node.node_id);
              const initX = initPos?.x ?? assigned.x;
              const initY = initPos?.y ?? assigned.y;
              const layerOrder = layerOrderByNode[node.node_id] ?? 10;
              // Pure 2D physical depth: ONLY actively dragged actors jump to top.
              // Standing/walking actors strictly follow last-moved/last-interacted `layerOrder`
              // so a thought bubble or selection on an occluded peer NEVER teleports them in front of the occluder!
              const actorZIndex = isDragged ? 100000 : 20 + layerOrder;

              return (
                <div
                  key={node.node_id}
                  ref={(el) => {
                    if (el) {
                      actorDomRefs.current.set(node.node_id, el);
                    } else {
                      actorDomRefs.current.delete(node.node_id);
                    }
                  }}
                  className={`shelter-actor-slot ${isSelected ? 'is-selected' : ''} ${
                    isDragged ? 'is-dragged' : ''
                  } ${motionDisp.phase === 'elevator' ? 'in-elevator' : ''} ${
                    speechQuip ? 'has-quip' : ''
                  } state-${stateSlot}`}
                  style={{
                    transform: `translate3d(${initX.toFixed(1)}px, ${initY.toFixed(1)}px, 0)`,
                    zIndex: actorZIndex,
                  }}
                  onPointerDown={(e) => handleActorPointerDown(e, node.node_id)}
                  onDoubleClick={(e) => handleActorDoubleClick(e, node.node_id)}
                  onContextMenu={(e) => handleActorContextMenu(e, node.node_id)}
                  title={
                    isNodeOffline
                      ? `${displayName} · 已离线（所有动作与指令已拦截，请在对应机器拉起守护进程）`
                      : isNodeSleeping
                        ? `${displayName} · 休眠中（所有动作、感知与指令已拦截，请先点击「☀️ 唤醒」）`
                        : blueprintMode === 'run'
                          ? `${displayName} · 点击选中 · 拖拽可跨楼层放入房间或靠近同伴 · 双击查看生命轨迹 · 右键表演动作`
                          : `${displayName} (${node.node_id}) · 双击查看生命轨迹`
                  }
                >
                  {bubbleText && !isNodeOffline && !isNodeSleeping && (
                    <div className={`shelter-actor-bubble tone-${bubbleTone}`}>
                      {bubbleText}
                    </div>
                  )}

                  <ShelterActor
                    nodeId={node.node_id}
                    displayName={displayName}
                    accent={accent}
                    presetId={effectivePresetId}
                    isBuiltIn={effectiveIsBuiltIn}
                    customUrl={selection.customUrl}
                    spritePack={spritePack}
                    spriteClipUrls={spriteClipUrls}
                    stateSlot={
                      !isNodeOffline && !isNodeSleeping && activeThoughtBubble?.streaming
                        ? 'click'
                        : stateSlot
                    }
                    facing={motionDisp.facing}
                    size={ACTOR_SIZE_PX}
                    isSelected={isSelected}
                    isDragged={isDragged}
                    isOffline={isNodeOffline}
                    dragTiltDeg={dragTiltDeg}
                    variantSeed={variantSeed}
                    speechQuip={isNodeOffline || isNodeSleeping ? null : speechQuip}
                    quipKind={quipKind}
                    quipStreaming={!isNodeOffline && !isNodeSleeping && Boolean(activeThoughtBubble?.streaming)}
                    quipInteractive={
                      !isNodeOffline &&
                      !isNodeSleeping &&
                      Boolean(activeThoughtBubble?.interactive || activeThoughtBubble?.streaming)
                    }
                    onDismissQuip={() => {
                      setThoughtBubbleByNode((prev) => {
                        if (!prev[node.node_id]) return prev;
                        const next = { ...prev };
                        delete next[node.node_id];
                        thoughtBubbleRef.current = next;
                        return next;
                      });
                    }}
                    onExpandQuip={() => onOpenNodeChat(node.node_id)}
                  />

                  <div className={`shelter-actor-nameplate tone-${lifeInfo.tone}`}>
                    <span className="shelter-nameplate-dot" />
                    <span className="shelter-nameplate-name">{displayName}</span>
                    <span className="shelter-nameplate-sep">·</span>
                    <span className="shelter-nameplate-status">
                      {lifeInfo.text}
                      {showRawCodes && node.lifecycle_state !== 2
                        ? ` (${node.lifecycle_state})`
                        : ''}
                    </span>
                  </div>
                </div>
              );
            })}
          </div>

          {/* Bottom Structural Foundation */}
          <div
            className="shelter-foundation"
            style={{ height: bounds.foundationH }}
          >
            <span className="shelter-foundation-stripe" />
            <span className="shelter-foundation-label">
              {getWorldSkin(worldSkinId).foundationHint}
            </span>
            <span className="shelter-foundation-stripe" />
          </div>
        </div>
      </div>

      {/* IN-ROOM INTERACTIVE MISSION CARD INSPECTOR & STICKY-NOTE COMPOSER */}
      <InRoomMissionPopover
        modal={inRoomModal}
        onClose={() => setInRoomModal(null)}
        goals={goals}
        nodes={nodes}
        spaces={spaces}
        avatarBindings={avatarBindings}
        activePhaseByNode={activePhaseByNode}
        worldArtifacts={worldArtifacts}
        subtaskProgressMap={subtaskProgressMap}
        onPatchSubtask={onPatchSubtask}
        onLaunchUnattendedMission={onLaunchUnattendedMission}
        onAdvanceGoal={onAdvanceGoal}
        onPlanGoal={onPlanGoal}
        onExpandKanban={(subtaskId) => onOpenKanban?.(subtaskId)}
      />
    </div>
  );
}
