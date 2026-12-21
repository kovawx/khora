import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type {
  ActiveHandoff,
  ApprovalPendingPayload,
  BlueprintMode,
  EvolutionProposal,
  FlowEdge,
  MemoryCard,
  NodeMeta,
  PhaseCode,
  Space,
} from '../types';
import {
  LIFECYCLE_DICT,
  PHASE_CODE_DICT,
  getNodeDisplayProfile,
  lookupEntry,
} from '../dictionary';
import {
  type AvatarBindingsMap,
  type AvatarSpriteView,
  getAvatarSpriteViewUrl,
  resolveAvatarSelection,
} from '../avatarPresets';
import {
  type SpriteActionPack,
  type SpriteActionSlot,
  makeClipUrlKey,
  resolvePackDisplayClip,
} from '../spritePacks';
import type { GlbModelMeta } from '../three/glbModelStore';
import { SpriteSheetPlayer } from './SpriteSheetPlayer';
import { VinylChibiAvatar, type ChibiPose } from './VinylChibiAvatar';
import { getChibiPoseForNodeState } from './AvatarPicker';
import { buildFloorplanNavGrid, findFloorplanPath } from '../floorplanPathfinding';
import {
  MIN_SHELL_H,
  MIN_SHELL_W,
  SHELL_SNAP_UNIT,
  type FloorMaterial,
  type FloorplanComponent,
  type FloorplanDocument,
  clampShellEntranceX,
  findContainingRoomZone,
  getCatalogItem,
  normalizeRotation,
  snapToGrid,
} from '../floorplanSchema';

export interface ViewportState {
  tx: number;
  ty: number;
  zoom: number;
}

export type EmployeeLocationKind = 'workstation' | 'meeting' | 'coffee' | 'approval';

export interface EmployeeLocationTarget {
  kind: EmployeeLocationKind;
  targetCompId?: string;
  label?: string;
}

export type EmployeeLocationsMap = Record<string, EmployeeLocationTarget>;

interface Point2D {
  x: number;
  y: number;
}

interface TrailDot {
  x: number;
  y: number;
  ts: number;
}

export type ActorDirection = 'front' | 'back' | 'left' | 'right';

function directionFromDelta(
  segDx: number,
  segDy: number,
  fallback: ActorDirection,
): ActorDirection {
  if (Math.hypot(segDx, segDy) < 0.01) return fallback;
  if (Math.abs(segDx) >= Math.abs(segDy) * 0.65) {
    return segDx < 0 ? 'left' : 'right';
  }
  return segDy < 0 ? 'back' : 'front';
}

interface DesiredActorSpec {
  nodeId: string;
  ws: FloorplanComponent;
  node?: NodeMeta;
  displayName: string;
  monogram: string;
  accent: string;
  presetId: string;
  isBuiltIn: boolean;
  customUrl: string;
  spritePackId: string | null;
  model3dId: string | null;
  locKind: EmployeeLocationKind;
  travelLabel: string;
  targetX: number;
  targetY: number;
  targetDirection: ActorDirection;
  restPose: ChibiPose;
}

interface ActorAnimState {
  nodeId: string;
  x: number;
  y: number;
  targetX: number;
  targetY: number;
  targetDirection: ActorDirection;
  direction: ActorDirection;
  isMoving: boolean;
  waypoints: Point2D[];
  cumLengths: number[];
  totalLen: number;
  startTime: number;
  duration: number;
  trailDots: TrailDot[];
  lastTrailDist: number;
  travelLabel: string;
}

/**
 * Smooth trapezoid-velocity easing: gentle acceleration at start, steady natural walking stride
 * across the hallway (never slingshotting/teleporting in the middle!), gentle brake into seat.
 */
function smoothWalkProgress(rawT: number): number {
  const t = Math.max(0, Math.min(1, rawT));
  const ramp = 0.12;
  const cruise = 1 - ramp;
  if (t < ramp) {
    return (t * t) / (2 * ramp * (1 - ramp));
  }
  if (t > cruise) {
    const u = 1 - t;
    return 1 - (u * u) / (2 * ramp * (1 - ramp));
  }
  return (t - ramp * 0.5) / (1 - ramp);
}

function computePolylineCumLengths(waypoints: Point2D[]): { cumLengths: number[]; totalLen: number } {
  const cumLengths: number[] = [0];
  let total = 0;
  for (let i = 1; i < waypoints.length; i += 1) {
    total += Math.hypot(waypoints[i].x - waypoints[i - 1].x, waypoints[i].y - waypoints[i - 1].y);
    cumLengths.push(total);
  }
  return { cumLengths, totalLen: total };
}

function samplePolyline(
  waypoints: Point2D[],
  cumLengths: number[],
  dist: number,
): { x: number; y: number; segDx: number; segDy: number } {
  if (waypoints.length === 0) return { x: 0, y: 0, segDx: 0, segDy: 0 };
  if (waypoints.length === 1) {
    return { x: waypoints[0].x, y: waypoints[0].y, segDx: 0, segDy: 0 };
  }
  const lastIdx = waypoints.length - 1;
  if (dist <= 0) {
    return {
      x: waypoints[0].x,
      y: waypoints[0].y,
      segDx: waypoints[1].x - waypoints[0].x,
      segDy: waypoints[1].y - waypoints[0].y,
    };
  }
  const totalLen = cumLengths[lastIdx] ?? 0;
  if (dist >= totalLen || totalLen <= 0.0001) {
    const a = waypoints[lastIdx - 1];
    const b = waypoints[lastIdx];
    return { x: b.x, y: b.y, segDx: b.x - a.x, segDy: b.y - a.y };
  }

  for (let i = 1; i <= lastIdx; i += 1) {
    if (dist <= cumLengths[i]) {
      const segStart = cumLengths[i - 1];
      const segLen = Math.max(0.0001, cumLengths[i] - segStart);
      const t = (dist - segStart) / segLen;
      const a = waypoints[i - 1];
      const b = waypoints[i];
      return {
        x: a.x + (b.x - a.x) * t,
        y: a.y + (b.y - a.y) * t,
        segDx: b.x - a.x,
        segDy: b.y - a.y,
      };
    }
  }
  const a = waypoints[lastIdx - 1];
  const b = waypoints[lastIdx];
  return { x: b.x, y: b.y, segDx: b.x - a.x, segDy: b.y - a.y };
}

export interface InteractionFxSignal {
  id: string;
  compId: string;
  kind: 'coffee' | 'sofa' | 'plant' | 'lamp';
  color: string;
}

interface PlacementRipple {
  id: string;
  x: number;
  y: number;
  r: number;
  color: string;
}

interface AlignmentGuide {
  orientation: 'v' | 'h';
  coord: number;
  from: number;
  to: number;
  kind: 'edge' | 'center';
}

const ALIGN_TOLERANCE = 8;

export interface BlueprintFloorplanProps {
  theme: 'dark' | 'light';
  blueprintMode: BlueprintMode;
  floorplan: FloorplanDocument;
  viewport: ViewportState;
  animateCamera?: boolean;
  interactionFx?: InteractionFxSignal | null;
  onViewportChange: (next: ViewportState) => void;
  onCursorWorldMove: (x: number, y: number) => void;
  nodes: NodeMeta[];
  spaces: Space[];
  flows: FlowEdge[];
  approvals: ApprovalPendingPayload[];
  memoryCards: MemoryCard[];
  proposals: EvolutionProposal[];
  activePhaseByNode: Record<string, PhaseCode | undefined>;
  activeHandoff: ActiveHandoff | null;
  selectedComponentId: string | null;
  selectedNodeId: string | null;
  avatarBindings: AvatarBindingsMap;
  spritePacks?: SpriteActionPack[];
  spriteClipUrls?: Record<string, string>;
  glbModels?: GlbModelMeta[];
  glbModelUrls?: Record<string, string>;
  employeeLocations?: EmployeeLocationsMap;
  showRawCodes: boolean;
  onSelectNode?: (nodeId: string) => void;
  onSelectComponent: (comp: FloorplanComponent | null) => void;
  onActivateComponent: (comp: FloorplanComponent) => void;
  onDoubleClickComponent?: (comp: FloorplanComponent) => void;
  onContextMenuComponent?: (comp: FloorplanComponent, clientX: number, clientY: number) => void;
  onContextMenuCanvas?: (worldX: number, worldY: number, clientX: number, clientY: number) => void;
  onRotateComponent?: (compId: string) => void;
  onDuplicateComponent?: (compId: string) => void;
  onInspectComponent?: (comp: FloorplanComponent) => void;
  onDeleteComponent?: (compId: string) => void;
  onCommitComponentTransform: (
    compId: string,
    patch: Partial<Pick<FloorplanComponent, 'x' | 'y' | 'w' | 'h'>>,
    meta?: { droppedInZone?: FloorplanComponent | null; prevZone?: FloorplanComponent | null },
  ) => void;
  onCommitShellChange: (nextShell: FloorplanDocument['shell']) => void;
  onDropActorToLocation?: (
    nodeId: string,
    target: EmployeeLocationTarget,
    droppedZone?: FloorplanComponent | null,
  ) => void;
}

interface ActorDragState {
  nodeId: string;
  ws: FloorplanComponent;
  startClientX: number;
  startClientY: number;
  lastClientX: number;
  lastMoveTs: number;
  worldX: number;
  worldY: number;
  velX: number; // subtle horizontal velocity for playful pendulum tilt (-16..16 deg)
  active: boolean; // becomes true once dragged > 7px
  hoveredKind: EmployeeLocationKind | null;
  hoveredZone: FloorplanComponent | null;
  hoveredCompId?: string;
  hoveredLabel?: string;
}

const MIN_ZOOM = 0.18;
const MAX_ZOOM = 2.6;

type ShellResizeEdge = 'n' | 's' | 'e' | 'w' | 'nw' | 'ne' | 'sw' | 'se';

type DragInteraction =
  | {
      kind: 'pan';
      startClientX: number;
      startClientY: number;
      origTx: number;
      origTy: number;
    }
  | {
      kind: 'move';
      compId: string;
      compType: FloorplanComponent['type'];
      startClientX: number;
      startClientY: number;
      origX: number;
      origY: number;
      origW: number;
      origH: number;
      prevZone: FloorplanComponent | null;
      moved: boolean;
    }
  | {
      kind: 'resize';
      compId: string;
      compType: FloorplanComponent['type'];
      startClientX: number;
      startClientY: number;
      origW: number;
      origH: number;
      moved: boolean;
    }
  | {
      kind: 'shell_resize';
      edge: ShellResizeEdge;
      startClientX: number;
      startClientY: number;
      origShell: FloorplanDocument['shell'];
      moved: boolean;
    };

function getShellEdgeCursor(edge: ShellResizeEdge): string {
  if (edge === 'n' || edge === 's') return 'ns-resize';
  if (edge === 'e' || edge === 'w') return 'ew-resize';
  if (edge === 'nw' || edge === 'se') return 'nwse-resize';
  return 'nesw-resize';
}

interface StateVisual {
  accent: string;
  screenFill: string;
  screenGlow: string;
  chipText: string;
  chipBg: string;
  pulse: boolean;
  sleeping: boolean;
  offboarded: boolean;
  busy: boolean;
}

function getWorkstationVisual(
  node: NodeMeta | undefined,
  activePhase: PhaseCode | undefined,
  showRawCodes: boolean,
  isDark: boolean,
): StateVisual {
  if (!node) {
    return {
      accent: '#94A3B8',
      screenFill: isDark ? '#1E293B' : '#CBD5E1',
      screenGlow: 'transparent',
      chipText: '空置',
      chipBg: isDark ? 'rgba(148,163,184,0.16)' : 'rgba(148,163,184,0.18)',
      pulse: false,
      sleeping: false,
      offboarded: false,
      busy: false,
    };
  }
  const s = node.lifecycle_state;
  const r = node.reason_code;
  const rawCode = showRawCodes ? ` ${s}${r ? `:${r}` : ''}` : '';

  if (s === 1 && r === 201) {
    return {
      accent: '#E11D48',
      screenFill: '#FDA4AF',
      screenGlow: 'rgba(225,29,72,0.42)',
      chipText: `停损${rawCode}`,
      chipBg: isDark ? 'rgba(225,29,72,0.22)' : 'rgba(225,29,72,0.14)',
      pulse: true,
      sleeping: false,
      offboarded: false,
      busy: false,
    };
  }
  if (s === 3) {
    const phaseText =
      activePhase === 1
        ? '思考'
        : activePhase === 2
          ? '工具'
          : activePhase === 3
            ? '输出'
            : activePhase !== undefined
              ? lookupEntry(PHASE_CODE_DICT, activePhase).shortLabel || '执行'
              : '运行中';
    return {
      accent: '#0EA5E9',
      screenFill: '#38BDF8',
      screenGlow: 'rgba(14,165,233,0.45)',
      chipText: `${phaseText}${rawCode}`,
      chipBg: isDark ? 'rgba(14,165,233,0.24)' : 'rgba(14,165,233,0.14)',
      pulse: true,
      sleeping: false,
      offboarded: false,
      busy: true,
    };
  }
  if (s === 4) {
    return {
      accent: '#D97706',
      screenFill: '#FBBF24',
      screenGlow: 'rgba(245,158,11,0.46)',
      chipText: `待审批${rawCode}`,
      chipBg: isDark ? 'rgba(245,158,11,0.24)' : 'rgba(245,158,11,0.16)',
      pulse: true,
      sleeping: false,
      offboarded: false,
      busy: false,
    };
  }
  if (s === 5) {
    return {
      accent: '#7C3AED',
      screenFill: isDark ? '#1A1F35' : '#334155',
      screenGlow: 'rgba(124,58,237,0.22)',
      chipText: `休眠${rawCode}`,
      chipBg: isDark ? 'rgba(124,58,237,0.22)' : 'rgba(124,58,237,0.13)',
      pulse: false,
      sleeping: true,
      offboarded: false,
      busy: false,
    };
  }
  if (s === 6) {
    return {
      accent: '#64748B',
      screenFill: isDark ? '#181E2B' : '#475569',
      screenGlow: 'transparent',
      chipText: `离职${rawCode}`,
      chipBg: isDark ? 'rgba(100,116,139,0.2)' : 'rgba(100,116,139,0.15)',
      pulse: false,
      sleeping: false,
      offboarded: true,
      busy: false,
    };
  }
  if (s === 2) {
    return {
      accent: '#059669',
      screenFill: isDark ? '#0E3A47' : '#BAE6FD',
      screenGlow: 'rgba(5,150,105,0.24)',
      chipText: `就绪${rawCode}`,
      chipBg: isDark ? 'rgba(5,150,105,0.22)' : 'rgba(5,150,105,0.13)',
      pulse: false,
      sleeping: false,
      offboarded: false,
      busy: false,
    };
  }
  const entry = lookupEntry(LIFECYCLE_DICT, s);
  return {
    accent: '#E11D48',
    screenFill: '#FDA4AF',
    screenGlow: 'rgba(225,29,72,0.28)',
    chipText: `${entry.shortLabel || entry.label}${rawCode}`,
    chipBg: isDark ? 'rgba(225,29,72,0.2)' : 'rgba(225,29,72,0.12)',
    pulse: false,
    sleeping: false,
    offboarded: false,
    busy: false,
  };
}

function buildSmoothCurvePath(x1: number, y1: number, x2: number, y2: number, bend: number): string {
  const mx = (x1 + x2) / 2;
  const my = (y1 + y2) / 2;
  const dx = x2 - x1;
  const dy = y2 - y1;
  const len = Math.hypot(dx, dy) || 1;
  const nx = -dy / len;
  const ny = dx / len;
  const cx = mx + nx * bend;
  const cy = my + ny * bend;
  return `M ${x1} ${y1} Q ${cx} ${cy} ${x2} ${y2}`;
}

/** Reusable 2.5D volumetric ergonomic swivel office chair centered at (0,0), facing UP (-Y) */
function SwivelChair({
  x,
  y,
  rotate = 0,
  scale = 1,
  seatColor,
  backColor,
  frameColor,
}: {
  x: number;
  y: number;
  rotate?: number;
  scale?: number;
  seatColor: string;
  backColor: string;
  frameColor: string;
}) {
  return (
    <g transform={`translate(${x}, ${y}) rotate(${rotate}) scale(${scale})`}>
      {/* Soft 45° Ground Cast Shadow + Contact AO under 5-star base */}
      <ellipse cx={1.8} cy={5.5} rx={16.5} ry={13.5} fill="#0F172A" opacity={0.18} />
      <ellipse cx={0} cy={2.5} rx={13} ry={10} fill="#0F172A" opacity={0.14} />

      {/* 5-Star Brushed Metallic Base & Caster Wheels */}
      <g stroke={frameColor} strokeWidth={2.2} strokeLinecap="round" opacity={0.82}>
        <line x1={0} y1={1} x2={-14} y2={-11} />
        <line x1={0} y1={1} x2={14} y2={-11} />
        <line x1={0} y1={1} x2={-15.5} y2={10} />
        <line x1={0} y1={1} x2={15.5} y2={10} />
        <line x1={0} y1={1} x2={0} y2={17.5} />
      </g>
      {/* Metallic Base Specular Highlight */}
      <g stroke="#CBD5E1" strokeWidth={0.75} strokeLinecap="round" opacity={0.42}>
        <line x1={-4} y1={-3} x2={-13} y2={-10} />
        <line x1={4} y1={-3} x2={13} y2={-10} />
        <line x1={-5} y1={4} x2={-14} y2={9} />
        <line x1={5} y1={4} x2={14} y2={9} />
      </g>
      {/* Caster Wheel Caps */}
      <circle cx={-14.8} cy={-11.6} r={1.8} fill={frameColor} />
      <circle cx={14.8} cy={-11.6} r={1.8} fill={frameColor} />
      <circle cx={-16.2} cy={10.5} r={1.8} fill={frameColor} />
      <circle cx={16.2} cy={10.5} r={1.8} fill={frameColor} />
      <circle cx={0} cy={18} r={1.8} fill={frameColor} />

      {/* Sculpted Armrests (Extruded Lower Frame + Cushioned Top Pad) */}
      <rect x={-16.8} y={-8.5} width={4.6} height={16.5} rx={2.2} fill={frameColor} />
      <rect x={-16.2} y={-8} width={3.4} height={13.5} rx={1.6} fill={backColor} />
      <line x1={-14.8} y1={-6.5} x2={-14.8} y2={3.5} stroke="#FFFFFF" strokeOpacity={0.22} strokeWidth={0.8} strokeLinecap="round" />

      <rect x={12.2} y={-8.5} width={4.6} height={16.5} rx={2.2} fill={frameColor} />
      <rect x={12.8} y={-8} width={3.4} height={13.5} rx={1.6} fill={backColor} />
      <line x1={14.2} y1={-6.5} x2={14.2} y2={3.5} stroke="#FFFFFF" strokeOpacity={0.22} strokeWidth={0.8} strokeLinecap="round" />

      {/* 2.5D Seat Front Edge Extrusion Thickness */}
      <rect
        x={-13.2}
        y={-9}
        width={26.4}
        height={22.5}
        rx={7.2}
        fill={frameColor}
        opacity={0.92}
      />
      {/* Contoured Cushioned Seat with Soft Radial Volumetric Shading */}
      <rect
        x={-13}
        y={-12}
        width={26}
        height={22}
        rx={7}
        fill={seatColor}
        stroke={frameColor}
        strokeWidth={0.9}
      />
      <rect
        x={-12.4}
        y={-11.4}
        width={24.8}
        height={20.8}
        rx={6.5}
        fill="url(#chair-seat-sheen)"
        pointerEvents="none"
      />
      {/* Subtle Seat Bolster Seam & Top Highlight */}
      <path
        d="M -8.5 -8.2 Q 0 -10.8 8.5 -8.2"
        fill="none"
        stroke="#FFFFFF"
        strokeOpacity={0.32}
        strokeWidth={1.25}
        strokeLinecap="round"
      />
      <path
        d="M -9 3.5 Q 0 6.5 9 3.5"
        fill="none"
        stroke="#0F172A"
        strokeOpacity={0.2}
        strokeWidth={1}
        strokeLinecap="round"
      />

      {/* 2.5D Thick Curved Ergonomic Backrest Extrusion */}
      {/* Outer Vertical Spine Shell */}
      <path
        d="M -14.8 6.5 Q 0 17.5 14.8 6.5 L 13.6 15.2 Q 0 24.5 -13.6 15.2 Z"
        fill={frameColor}
      />
      {/* Cushioned Mesh Backrest Inner Face */}
      <path
        d="M -14.2 4.5 Q 0 14.8 14.2 4.5 L 13.2 11.4 Q 0 20.6 -13.2 11.4 Z"
        fill={backColor}
        stroke={frameColor}
        strokeWidth={0.8}
      />
      {/* Crisp Top Rim Specular Highlight along Backrest Crest */}
      <path
        d="M -12.6 5.6 Q 0 14.6 12.6 5.6"
        fill="none"
        stroke="#FFFFFF"
        strokeOpacity={0.34}
        strokeWidth={1.35}
        strokeLinecap="round"
      />
    </g>
  );
}

export function BlueprintFloorplan({
  theme,
  blueprintMode,
  floorplan,
  viewport,
  animateCamera = false,
  interactionFx = null,
  onViewportChange,
  onCursorWorldMove,
  nodes,
  spaces,
  flows,
  approvals,
  memoryCards,
  proposals,
  activePhaseByNode,
  activeHandoff,
  selectedComponentId,
  selectedNodeId,
  avatarBindings,
  spritePacks = [],
  spriteClipUrls = {},
  employeeLocations = {},
  showRawCodes,
  onSelectNode,
  onSelectComponent,
  onActivateComponent,
  onDoubleClickComponent,
  onContextMenuComponent,
  onContextMenuCanvas,
  onRotateComponent,
  onDuplicateComponent,
  onInspectComponent,
  onDeleteComponent,
  onCommitComponentTransform,
  onCommitShellChange,
  onDropActorToLocation,
}: BlueprintFloorplanProps) {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const [drag, setDrag] = useState<DragInteraction | null>(null);
  const [actorDrag, setActorDrag] = useState<ActorDragState | null>(null);
  const actorDragRef = useRef<ActorDragState | null>(null);
  actorDragRef.current = actorDrag;
  const [draftGeo, setDraftGeo] = useState<
    Record<string, Partial<Pick<FloorplanComponent, 'x' | 'y' | 'w' | 'h'>>>
  >({});
  const [draftShell, setDraftShell] = useState<FloorplanDocument['shell'] | null>(null);
  const [hoveredZoneId, setHoveredZoneId] = useState<string | null>(null);
  const [alignGuides, setAlignGuides] = useState<AlignmentGuide[]>([]);
  const [spacePressed, setSpacePressed] = useState(false);

  // Tactile FX states: placement ripples, spawn pop-ins, botanical rustle, mode sweep
  const [ripples, setRipples] = useState<PlacementRipple[]>([]);
  const [spawningIds, setSpawningIds] = useState<Set<string>>(() => new Set());
  const [rustlingPlantIds, setRustlingPlantIds] = useState<Set<string>>(() => new Set());
  const [modeSweepKey, setModeSweepKey] = useState<number>(0);
  const [isModeSweeping, setIsModeSweeping] = useState<boolean>(false);
  const [failedAvatarUrls, setFailedAvatarUrls] = useState<Set<string>>(() => new Set());
  const [brokenSpriteUrls, setBrokenSpriteUrls] = useState<Set<string>>(() => new Set());
  const [clickReactionMap, setClickReactionMap] = useState<
    Record<string, { until: number; token: number }>
  >({});
  const clickReactionTimersRef = useRef<Map<string, number>>(new Map());

  const clearActorClickReaction = useCallback((nodeId: string) => {
    const existingTimer = clickReactionTimersRef.current.get(nodeId);
    if (existingTimer !== undefined) {
      window.clearTimeout(existingTimer);
      clickReactionTimersRef.current.delete(nodeId);
    }
    setClickReactionMap((prev) => {
      if (!prev[nodeId]) return prev;
      const next = { ...prev };
      delete next[nodeId];
      return next;
    });
  }, []);

  const triggerActorClickReaction = useCallback(
    (nodeId: string, durationMs: number) => {
      const clampedDuration = Math.max(450, Math.min(8000, durationMs));
      const existingTimer = clickReactionTimersRef.current.get(nodeId);
      if (existingTimer !== undefined) {
        window.clearTimeout(existingTimer);
      }
      const now = Date.now();
      setClickReactionMap((prev) => ({
        ...prev,
        [nodeId]: { until: now + clampedDuration, token: (prev[nodeId]?.token ?? 0) + 1 },
      }));
      const timer = window.setTimeout(() => {
        clickReactionTimersRef.current.delete(nodeId);
        setClickReactionMap((prev) => {
          if (!prev[nodeId]) return prev;
          const next = { ...prev };
          delete next[nodeId];
          return next;
        });
      }, clampedDuration + 80);
      clickReactionTimersRef.current.set(nodeId, timer);
    },
    [],
  );

  useEffect(() => {
    const timers = clickReactionTimersRef.current;
    return () => {
      for (const t of timers.values()) {
        window.clearTimeout(t);
      }
      timers.clear();
    };
  }, []);

  const spritePackMap = useMemo(() => {
    const map = new Map<string, SpriteActionPack>();
    for (const p of spritePacks) map.set(p.id, p);
    return map;
  }, [spritePacks]);

  const handleAvatarImgError = useCallback((url: string) => {
    setFailedAvatarUrls((prev) => {
      if (prev.has(url)) return prev;
      const next = new Set(prev);
      next.add(url);
      return next;
    });
  }, []);

  const handleSpriteImgError = useCallback((url: string) => {
    setBrokenSpriteUrls((prev) => {
      if (prev.has(url)) return prev;
      const next = new Set(prev);
      next.add(url);
      return next;
    });
  }, []);

  const prevCompIdsRef = useRef<Set<string> | null>(null);
  const prevModeRef = useRef<BlueprintMode>(blueprintMode);
  const rotTrackerRef = useRef<Map<string, { raw: number; display: number }>>(new Map());

  const viewportRef = useRef(viewport);
  viewportRef.current = viewport;

  const spawnRipple = useCallback((x: number, y: number, r: number, color: string) => {
    const id = `rip_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
    setRipples((prev) => [...prev.slice(-8), { id, x, y, r, color }]);
    window.setTimeout(() => {
      setRipples((prev) => prev.filter((item) => item.id !== id));
    }, 540);
  }, []);

  // Track cumulative clockwise display angle so 270° -> 0° rotates smoothly +90°
  const getDisplayRotation = (compId: string, rawRot: number): number => {
    const tracker = rotTrackerRef.current;
    const prev = tracker.get(compId);
    if (!prev) {
      tracker.set(compId, { raw: rawRot, display: rawRot });
      return rawRot;
    }
    if (prev.raw !== rawRot) {
      let delta = rawRot - prev.raw;
      if (delta === -270) delta = 90;
      else if (delta === 270) delta = -90;
      const nextDisplay = prev.display + delta;
      tracker.set(compId, { raw: rawRot, display: nextDisplay });
      return nextDisplay;
    }
    return prev.display;
  };

  // Detect newly spawned components for pop-in scale + placement ripple
  useEffect(() => {
    const currentIds = new Set(floorplan.components.map((c) => c.id));
    if (prevCompIdsRef.current === null) {
      prevCompIdsRef.current = currentIds;
      return;
    }
    const added = floorplan.components.filter((c) => !prevCompIdsRef.current!.has(c.id));
    prevCompIdsRef.current = currentIds;

    if (added.length > 0 && added.length <= 3) {
      const addedIds = added.map((c) => c.id);
      setSpawningIds((prev) => {
        const next = new Set(prev);
        for (const id of addedIds) next.add(id);
        return next;
      });
      for (const c of added) {
        spawnRipple(
          c.x + c.w / 2,
          c.y + c.h / 2,
          Math.max(28, Math.min(54, Math.max(c.w, c.h) * 0.34)),
          c.accent || '#0EA5E9',
        );
      }
      window.setTimeout(() => {
        setSpawningIds((prev) => {
          const next = new Set(prev);
          for (const id of addedIds) next.delete(id);
          return next;
        });
      }, 480);
    }
  }, [floorplan.components, spawnRipple]);

  // RUN <-> BUILD Mode Transition Architectural Scanline Shimmer (360ms)
  useEffect(() => {
    if (prevModeRef.current === blueprintMode) return;
    prevModeRef.current = blueprintMode;
    setModeSweepKey((k) => k + 1);
    setIsModeSweeping(true);
    const timer = window.setTimeout(() => setIsModeSweeping(false), 380);
    return () => window.clearTimeout(timer);
  }, [blueprintMode]);

  // Respond to RUN-mode interactive furnishing triggers (coffee bar, sofa, plant, lamp)
  useEffect(() => {
    if (!interactionFx) return;
    const comp = floorplan.components.find((c) => c.id === interactionFx.compId);
    if (!comp) return;
    if (interactionFx.kind === 'plant') {
      setRustlingPlantIds((prev) => {
        const next = new Set(prev);
        next.add(comp.id);
        return next;
      });
      window.setTimeout(() => {
        setRustlingPlantIds((prev) => {
          const next = new Set(prev);
          next.delete(comp.id);
          return next;
        });
      }, 540);
    } else {
      const radius =
        interactionFx.kind === 'lamp'
          ? 36
          : interactionFx.kind === 'coffee'
            ? 46
            : Math.max(40, Math.min(58, comp.w * 0.28));
      spawnRipple(comp.x + comp.w / 2, comp.y + comp.h / 2, radius, interactionFx.color);
    }
  }, [interactionFx, floorplan.components, spawnRipple]);

  const isDark = theme === 'dark';

  // Crisp Sims-3 Architectural Daytime Studio (Light) & Evening Studio (Dark) palettes
  const pal = useMemo(
    () =>
      isDark
        ? {
            bg: '#0F141D',
            gridTile: 'rgba(148, 163, 184, 0.08)',
            gridSnap: 'rgba(148, 163, 184, 0.04)',
            hallwayFloor: '#182030',
            wallTop: '#293548',
            wallEdge: '#475569',
            wallInner: '#0B101A',
            glassFrame: '#64748B',
            glassPane: '#38BDF8',
            sunColor: '#60A5FA',
            sunOpacity: 0.06,
            partitionWall: 'rgba(203, 213, 225, 0.24)',
            partitionStroke: '#475569',
            doorLeaf: '#94A3B8',
            doorArc: 'rgba(148, 163, 184, 0.35)',
            deskTop: '#263347',
            deskEdge: '#475569',
            deskOak: '#5B4837',
            deskMat: '#1A2436',
            chairSeat: '#3B4D66',
            chairBack: '#1E293B',
            chairFrame: '#0F172A',
            walnutTable: '#4E3929',
            walnutEdge: '#6E523D',
            glassInlay: 'rgba(56, 189, 248, 0.14)',
            sofaFabric: '#3D4B5E',
            sofaCushion: '#4A5B72',
            sofaStroke: '#253142',
            pillowA: '#D97706',
            pillowB: '#0D9488',
            rugFill: '#1E2A3A',
            rugBorder: '#334155',
            rackBody: '#1F2937',
            rackEdge: '#475569',
            rackGlass: 'rgba(15, 23, 42, 0.72)',
            pillBg: 'rgba(15, 23, 42, 0.90)',
            pillBorder: 'rgba(148, 163, 184, 0.26)',
            zoneTagBg: 'rgba(15, 23, 42, 0.82)',
            textPrimary: '#F1F5F9',
            textSecondary: '#94A3B8',
            textMuted: '#64748B',
            potFill: '#B45309',
            potRim: '#D97706',
            leafDark: '#166534',
            leafMid: '#15803D',
            leafLight: '#22C55E',
            shadowOpacity: 0.42,
            flowIdle: 'rgba(56, 189, 248, 0.22)',
          }
        : {
            bg: '#E5EAF0',
            gridTile: 'rgba(100, 116, 139, 0.13)',
            gridSnap: 'rgba(100, 116, 139, 0.065)',
            hallwayFloor: '#F5F4F0',
            wallTop: '#FFFFFF',
            wallEdge: '#CBD5E1',
            wallInner: '#94A3B8',
            glassFrame: '#94A3B8',
            glassPane: '#7DD3FC',
            sunColor: '#FEF3C7',
            sunOpacity: 0.48,
            partitionWall: 'rgba(255, 255, 255, 0.86)',
            partitionStroke: '#94A3B8',
            doorLeaf: '#64748B',
            doorArc: 'rgba(100, 116, 139, 0.42)',
            deskTop: '#FFFFFF',
            deskEdge: '#CBD5E1',
            deskOak: '#D9B994',
            deskMat: '#E2E8F0',
            chairSeat: '#475569',
            chairBack: '#334155',
            chairFrame: '#1E293B',
            walnutTable: '#C8A27A',
            walnutEdge: '#9E7853',
            glassInlay: 'rgba(224, 242, 254, 0.65)',
            sofaFabric: '#CBD5E1',
            sofaCushion: '#E2E8F0',
            sofaStroke: '#94A3B8',
            pillowA: '#F59E0B',
            pillowB: '#14B8A6',
            rugFill: '#E2E8F0',
            rugBorder: '#CBD5E1',
            rackBody: '#334155',
            rackEdge: '#64748B',
            rackGlass: 'rgba(15, 23, 42, 0.82)',
            pillBg: 'rgba(255, 255, 255, 0.94)',
            pillBorder: 'rgba(148, 163, 184, 0.42)',
            zoneTagBg: 'rgba(255, 255, 255, 0.86)',
            textPrimary: '#0F172A',
            textSecondary: '#475569',
            textMuted: '#64748B',
            potFill: '#D97706',
            potRim: '#F59E0B',
            leafDark: '#166534',
            leafMid: '#16A34A',
            leafLight: '#4ADE80',
            shadowOpacity: 0.16,
            flowIdle: 'rgba(2, 132, 199, 0.18)',
          },
    [isDark],
  );

  // Spacebar hand-panning
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        e.code === 'Space' &&
        !(
          e.target instanceof HTMLInputElement ||
          e.target instanceof HTMLTextAreaElement ||
          e.target instanceof HTMLSelectElement
        )
      ) {
        setSpacePressed(true);
      }
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.code === 'Space') setSpacePressed(false);
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('keyup', onKeyUp);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('keyup', onKeyUp);
    };
  }, []);

  // Cursor-anchored smooth wheel zoom
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const rect = el.getBoundingClientRect();
      const sx = e.clientX - rect.left;
      const sy = e.clientY - rect.top;
      const cur = viewportRef.current;
      const factor = Math.exp(-e.deltaY * 0.0011);
      const nextZoom = Math.min(
        MAX_ZOOM,
        Math.max(MIN_ZOOM, Number((cur.zoom * factor).toFixed(4))),
      );
      const ratio = nextZoom / cur.zoom;
      const nextTx = sx - (sx - cur.tx) * ratio;
      const nextTy = sy - (sy - cur.ty) * ratio;
      onViewportChange({ tx: nextTx, ty: nextTy, zoom: nextZoom });
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, [onViewportChange]);

  const resolvedComponents = useMemo(() => {
    return floorplan.components.map((c) => {
      const override = draftGeo[c.id];
      return override ? { ...c, ...override } : c;
    });
  }, [floorplan.components, draftGeo]);

  const zones = useMemo(
    () => resolvedComponents.filter((c) => c.type === 'room_zone'),
    [resolvedComponents],
  );
  const workstations = useMemo(
    () => resolvedComponents.filter((c) => c.type === 'workstation'),
    [resolvedComponents],
  );
  const furnishings = useMemo(
    () => resolvedComponents.filter((c) => c.type !== 'room_zone' && c.type !== 'workstation'),
    [resolvedComponents],
  );
  const floorLamps = useMemo(
    () => resolvedComponents.filter((c) => c.type === 'lamp_floor'),
    [resolvedComponents],
  );
  const globalNoteCount = useMemo(
    () => memoryCards.filter((c) => c.mem_scope === 2).length,
    [memoryCards],
  );

  const nodeMap = useMemo(() => {
    const map = new Map<string, NodeMeta>();
    for (const n of nodes) map.set(n.node_id, n);
    return map;
  }, [nodes]);

  const spaceMap = useMemo(() => {
    const map = new Map<string, Space>();
    for (const sp of spaces) map.set(sp.space_id, sp);
    return map;
  }, [spaces]);

  const memStats = useMemo(() => {
    let hot = 0;
    let warm = 0;
    let cold = 0;
    for (const c of memoryCards) {
      if (c.mem_tier === 0) hot += 1;
      else if (c.mem_tier === 1) warm += 1;
      else cold += 1;
    }
    const pendingProposals = proposals.filter((p) => p.status_code === 0).length;
    return { hot, warm, cold, total: memoryCards.length, pendingProposals };
  }, [memoryCards, proposals]);

  // Resolve all active non-offboarded bound employees with avatars & their exact target world coords
  const desiredActors = useMemo<DesiredActorSpec[]>(() => {
    const firstMeeting = furnishings.find((c) => c.type === 'meeting_table') ?? null;
    const firstCoffee =
      furnishings.find((c) => c.type === 'coffee_bar') ??
      furnishings.find((c) => c.type === 'lounge_sofa') ??
      null;

    // Collect eligible bound workstations (one per node_id, skipping Offboarded & pure hardware)
    const seenNodes = new Set<string>();
    const eligible: Array<{
      ws: FloorplanComponent;
      nodeId: string;
      node?: NodeMeta;
      av: ReturnType<typeof resolveAvatarSelection>;
      loc: EmployeeLocationTarget;
    }> = [];

    for (const ws of workstations) {
      const nodeId = ws.bind_node_id;
      if (!nodeId || seenNodes.has(nodeId)) continue;
      const node = nodeMap.get(nodeId);
      if (node && node.lifecycle_state === 6) continue;
      const av = resolveAvatarSelection(ws.custom_props, avatarBindings, nodeId);
      const pack = av.spritePackId ? (spritePackMap.get(av.spritePackId) ?? null) : null;
      const hasSpritePack = Boolean(pack && resolvePackDisplayClip(pack, spriteClipUrls, 'idle'));
      if (!av.isBuiltIn && !av.customUrl && !hasSpritePack && !av.model3dId) continue;
      seenNodes.add(nodeId);
      const loc: EmployeeLocationTarget = employeeLocations[nodeId] ?? { kind: 'workstation' };
      eligible.push({ ws, nodeId, node, av, loc });
    }

    // Deterministic seat indexing per meeting table and coffee area
    const meetingSeatCounter = new Map<string, number>();
    const coffeeSeatCounter = new Map<string, number>();

    const meetingOffsets: Array<[number, number]> = [
      [-56, -50],
      [56, -50],
      [-56, 50],
      [56, 50],
      [0, -54],
      [0, 54],
      [-114, 0],
      [114, 0],
      [-94, -36],
      [94, -36],
      [-94, 36],
      [94, 36],
    ];

    const coffeeBarOffsets: Array<[number, number]> = [
      [-44, 46],
      [8, 48],
      [58, 44],
      [-78, 18],
      [82, 18],
      [-18, 66],
    ];

    const sofaOffsets: Array<[number, number]> = [
      [-52, 22],
      [0, 24],
      [52, 22],
      [-86, 0],
      [86, 0],
    ];

    return eligible.map(({ ws, nodeId, node, av, loc }) => {
      const profile = getNodeDisplayProfile(nodeId, node?.core_payload.essence);
      const displayName = avatarBindings[nodeId]?.display_name || profile.shortName || ws.label;
      const monogram = av.preset?.monogram || profile.avatarText;
      const accent = av.preset?.accent || ws.accent || profile.accentColor || '#0284C7';

      let locKind: EmployeeLocationKind = loc.kind;
      let targetX = 0;
      let targetY = 0;
      let targetDirection: ActorDirection = 'front';
      let travelLabel = loc.label || '返回工位';

      if (loc.kind === 'meeting') {
        const table =
          (loc.targetCompId
            ? furnishings.find((c) => c.id === loc.targetCompId && c.type === 'meeting_table')
            : undefined) ?? firstMeeting;

        if (table) {
          const seatIdx = meetingSeatCounter.get(table.id) ?? 0;
          meetingSeatCounter.set(table.id, seatIdx + 1);
          const rot = normalizeRotation(table.rotation);
          const rad = (rot * Math.PI) / 180;
          const fitScale = Math.min(table.w / 260, (table.h - 14) / 146);
          const tableCx = table.x + table.w / 2;
          const tableCy = table.y + table.h / 2 - 7;
          const [lx, ly] = meetingOffsets[seatIdx % meetingOffsets.length];
          targetX = tableCx + (lx * Math.cos(rad) - ly * Math.sin(rad)) * fitScale;
          targetY = tableCy + (lx * Math.sin(rad) + ly * Math.cos(rad)) * fitScale;
          if (targetY < tableCy - 18) {
            targetDirection = 'front';
          } else if (targetY > tableCy + 18) {
            targetDirection = 'back';
          } else if (targetX < tableCx) {
            targetDirection = 'right';
          } else {
            targetDirection = 'left';
          }
          travelLabel = loc.label || '前往会议室';
        } else {
          locKind = 'workstation';
        }
      } else if (loc.kind === 'coffee') {
        const target =
          (loc.targetCompId
            ? furnishings.find(
                (c) =>
                  c.id === loc.targetCompId &&
                  (c.type === 'coffee_bar' || c.type === 'lounge_sofa'),
              )
            : undefined) ?? firstCoffee;

        if (target) {
          const visitIdx = coffeeSeatCounter.get(target.id) ?? 0;
          coffeeSeatCounter.set(target.id, visitIdx + 1);
          const rot = normalizeRotation(target.rotation);
          const rad = (rot * Math.PI) / 180;
          const cx = target.x + target.w / 2;
          const cy = target.y + target.h / 2;
          const offsets = target.type === 'coffee_bar' ? coffeeBarOffsets : sofaOffsets;
          const [lx, ly] = offsets[visitIdx % offsets.length];
          targetX = cx + lx * Math.cos(rad) - ly * Math.sin(rad);
          targetY = cy + lx * Math.sin(rad) + ly * Math.cos(rad);
          targetDirection = 'front';
          travelLabel = loc.label || '去茶水间';
        } else {
          locKind = 'workstation';
        }
      } else if (loc.kind !== 'workstation') {
        locKind = 'workstation';
      }

      if (locKind === 'workstation') {
        const rot = normalizeRotation(ws.rotation);
        const normRot = ((rot % 360) + 360) % 360;
        const rad = (rot * Math.PI) / 180;
        const furnScale = Math.min(ws.w / 140, (ws.h - 26) / 92, 1.15);
        const baseX = ws.x + ws.w / 2;
        const baseY = ws.y + (ws.h - 26) / 2;
        const chairOffset = 26 * furnScale;
        targetX = baseX - chairOffset * Math.sin(rad);
        targetY = baseY + chairOffset * Math.cos(rad);
        targetDirection =
          normRot === 90
            ? 'right'
            : normRot === 180
              ? 'front'
              : normRot === 270
                ? 'left'
                : 'back';
        travelLabel = loc.label || '返回工位';
      }

      const livePose = getChibiPoseForNodeState(node?.lifecycle_state, node?.reason_code);
      const restPose: ChibiPose =
        locKind === 'meeting' &&
        (node?.lifecycle_state === 2 || node?.lifecycle_state === 3 || !node)
          ? 'working'
          : livePose;

      return {
        nodeId,
        ws,
        node,
        displayName,
        monogram,
        accent,
        presetId: av.presetId,
        isBuiltIn: av.isBuiltIn,
        customUrl: av.customUrl,
        spritePackId: av.spritePackId,
        model3dId: av.model3dId,
        locKind,
        travelLabel,
        targetX,
        targetY,
        targetDirection,
        restPose,
      };
    });
  }, [
    avatarBindings,
    employeeLocations,
    furnishings,
    nodeMap,
    spriteClipUrls,
    spritePackMap,
    workstations,
  ]);

  // Preload all 3 turnaround views (front / side / back) for active built-in presets
  useEffect(() => {
    const presetIds = new Set<string>();
    for (const actor of desiredActors) {
      if (actor.isBuiltIn && actor.presetId) {
        presetIds.add(actor.presetId);
      }
    }
    const views: AvatarSpriteView[] = ['front', 'side', 'back'];
    for (const pid of presetIds) {
      for (const view of views) {
        const img = new Image();
        img.src = getAvatarSpriteViewUrl(pid, view);
      }
    }
  }, [desiredActors]);

  // Track which workstation IDs have an active figurine actor (for hiding duplicate workstation Zzz)
  const actorNodeIdSet = useMemo(() => {
    const s = new Set<string>();
    for (const a of desiredActors) s.add(a.nodeId);
    return s;
  }, [desiredActors]);

  // Build memoized 16px architectural nav grid respecting every room_zone wall, 48px doorway, partition_wall & furniture
  const navGrid = useMemo(
    () => buildFloorplanNavGrid(draftShell ?? floorplan.shell, resolvedComponents),
    [draftShell, floorplan.shell, resolvedComponents],
  );

  // Smooth multi-waypoint 60fps direct-DOM actor walking engine (zero React SVG tree thrashing!)
  const actorStatesRef = useRef<Map<string, ActorAnimState>>(new Map());
  const actorDomRefs = useRef<Map<string, SVGGElement>>(new Map());
  const actorRafRef = useRef<number | null>(null);
  const [, setActorRenderTick] = useState<number>(0);

  const startActorRafLoop = useCallback(() => {
    if (actorRafRef.current !== null) return;
    const step = (now: number) => {
      let anyMoving = false;
      let needsReactSync = false;

      for (const a of actorStatesRef.current.values()) {
        if (actorDragRef.current?.active && actorDragRef.current.nodeId === a.nodeId) continue;
        if (!a.isMoving) continue;

        // Respect staggered departure delay without jumping
        if (now < a.startTime) {
          anyMoving = true;
          continue;
        }

        const rawT = a.duration <= 0 ? 1 : Math.min(1, (now - a.startTime) / a.duration);
        const easedT = smoothWalkProgress(rawT);
        const dist = easedT * a.totalLen;
        const pt = samplePolyline(a.waypoints, a.cumLengths, dist);
        const nextDir = directionFromDelta(pt.segDx, pt.segDy, a.direction);
        if (nextDir !== a.direction) {
          a.direction = nextDir;
          needsReactSync = true;
        }
        a.x = pt.x;
        a.y = pt.y;

        // Update SVG <g> transform directly at buttery 60 FPS without re-rendering 6000 lines of React!
        const domEl = actorDomRefs.current.get(a.nodeId);
        if (domEl) {
          domEl.setAttribute('transform', `translate(${pt.x.toFixed(1)}, ${pt.y.toFixed(1)})`);
        }

        if (dist - a.lastTrailDist >= 34 && rawT < 0.94) {
          a.lastTrailDist = dist;
          a.trailDots = [...a.trailDots.slice(-3), { x: pt.x, y: pt.y + 8, ts: now }];
          needsReactSync = true;
        } else if (a.trailDots.length > 0) {
          const filtered = a.trailDots.filter((d) => now - d.ts < 620);
          if (filtered.length !== a.trailDots.length) {
            a.trailDots = filtered;
            needsReactSync = true;
          }
        }

        if (rawT >= 1) {
          a.x = a.targetX;
          a.y = a.targetY;
          a.direction = a.targetDirection;
          a.isMoving = false;
          a.trailDots = [];
          if (domEl) {
            domEl.setAttribute('transform', `translate(${a.targetX.toFixed(1)}, ${a.targetY.toFixed(1)})`);
          }
          needsReactSync = true;
        } else {
          anyMoving = true;
        }
      }

      if (needsReactSync) {
        setActorRenderTick((t) => (t + 1) & 0x3fffffff);
      }

      if (anyMoving) {
        actorRafRef.current = window.requestAnimationFrame(step);
      } else {
        actorRafRef.current = null;
      }
    };
    actorRafRef.current = window.requestAnimationFrame(step);
  }, []);

  useEffect(() => {
    return () => {
      if (actorRafRef.current !== null) {
        window.cancelAnimationFrame(actorRafRef.current);
        actorRafRef.current = null;
      }
    };
  }, []);

  // Reconcile desired actor destinations with live animated state using real doorway A* pathfinding
  const activeDraggedActorId = actorDrag?.active ? actorDrag.nodeId : null;
  useEffect(() => {
    const map = actorStatesRef.current;
    const activeIds = new Set<string>();
    const now = performance.now();
    let needsAnim = false;
    let mutated = false;
    let newlyMovingIndex = 0;

    for (const spec of desiredActors) {
      activeIds.add(spec.nodeId);
      const cur = map.get(spec.nodeId);
      if (activeDraggedActorId === spec.nodeId && cur) {
        continue;
      }
      const isDraggingOwnerWs =
        drag !== null &&
        (drag.kind === 'move' || drag.kind === 'resize') &&
        drag.compId === spec.ws.id;

      if (!cur) {
        map.set(spec.nodeId, {
          nodeId: spec.nodeId,
          x: spec.targetX,
          y: spec.targetY,
          targetX: spec.targetX,
          targetY: spec.targetY,
          targetDirection: spec.targetDirection,
          direction: spec.targetDirection,
          isMoving: false,
          waypoints: [{ x: spec.targetX, y: spec.targetY }],
          cumLengths: [0],
          totalLen: 0,
          startTime: now,
          duration: 0,
          trailDots: [],
          lastTrailDist: 0,
          travelLabel: spec.travelLabel,
        });
        mutated = true;
        continue;
      }

      const targetDelta = Math.hypot(spec.targetX - cur.targetX, spec.targetY - cur.targetY);
      if (isDraggingOwnerWs && spec.locKind === 'workstation') {
        // Ride smoothly on chair while user drags workstation
        cur.x = spec.targetX;
        cur.y = spec.targetY;
        cur.targetX = spec.targetX;
        cur.targetY = spec.targetY;
        cur.targetDirection = spec.targetDirection;
        cur.direction = spec.targetDirection;
        cur.isMoving = false;
        cur.trailDots = [];
        mutated = true;
      } else if (targetDelta > 6) {
        const waypoints = findFloorplanPath(
          navGrid,
          { x: cur.x, y: cur.y },
          { x: spec.targetX, y: spec.targetY },
        );
        const { cumLengths, totalLen } = computePolylineCumLengths(waypoints);
        // Steady, readable Sims-3 walking speed (~140 world px/sec, no slingshot cap!)
        const duration = Math.max(600, Math.min(5800, Math.round((totalLen / 140) * 1000)));
        const staggerMs = newlyMovingIndex * 160;
        newlyMovingIndex += 1;

        cur.targetX = spec.targetX;
        cur.targetY = spec.targetY;
        cur.targetDirection = spec.targetDirection;
        if (waypoints.length >= 2) {
          cur.direction = directionFromDelta(
            waypoints[1].x - waypoints[0].x,
            waypoints[1].y - waypoints[0].y,
            cur.direction,
          );
        }
        cur.waypoints = waypoints;
        cur.cumLengths = cumLengths;
        cur.totalLen = totalLen;
        cur.startTime = now + staggerMs;
        cur.duration = duration;
        cur.isMoving = true;
        cur.trailDots = [{ x: cur.x, y: cur.y + 8, ts: now + staggerMs }];
        cur.lastTrailDist = 0;
        cur.travelLabel = spec.travelLabel;
        needsAnim = true;
        mutated = true;
      } else {
        cur.targetDirection = spec.targetDirection;
        if (!cur.isMoving) {
          cur.x = spec.targetX;
          cur.y = spec.targetY;
          cur.direction = spec.targetDirection;
        }
        cur.targetX = spec.targetX;
        cur.targetY = spec.targetY;
      }
    }

    for (const id of Array.from(map.keys())) {
      if (!activeIds.has(id)) {
        map.delete(id);
        mutated = true;
      }
    }

    if (needsAnim) {
      // Sync initial walking state/direction immediately, then drive position smoothly at 60fps via DOM ref
      setActorRenderTick((t) => (t + 1) & 0x3fffffff);
      startActorRafLoop();
    } else if (mutated) {
      setActorRenderTick((t) => (t + 1) & 0x3fffffff);
    }
  }, [activeDraggedActorId, desiredActors, drag, navGrid, startActorRafLoop]);

  // Smooth curved collaboration flow paths & active handoff pulse paths
  const flowRoutes = useMemo(() => {
    const wsByNode = new Map<string, FloorplanComponent>();
    for (const ws of workstations) {
      if (ws.bind_node_id) wsByNode.set(ws.bind_node_id, ws);
    }
    const tableBySpace = new Map<string, FloorplanComponent>();
    for (const item of furnishings) {
      if (item.type === 'meeting_table' && item.bind_space_id) {
        tableBySpace.set(item.bind_space_id, item);
      }
    }

    return flows
      .filter((f) => f.enabled)
      .map((f, idx) => {
        const fromWs = wsByNode.get(f.from_node_id);
        const toWs = wsByNode.get(f.to_node_id);
        if (!fromWs || !toWs) return null;
        const x1 = fromWs.x + fromWs.w / 2;
        const y1 = fromWs.y + fromWs.h / 2 - 8;
        const x2 = toWs.x + toWs.w / 2;
        const y2 = toWs.y + toWs.h / 2 - 8;
        const isFiring =
          activeHandoff !== null &&
          activeHandoff.fromNodeId === f.from_node_id &&
          activeHandoff.toNodeId === f.to_node_id;

        const hubTable = tableBySpace.get(f.space_id);
        const bend = (idx % 2 === 0 ? 1 : -1) * 34;
        const path =
          isFiring && hubTable
            ? `M ${x1} ${y1} Q ${hubTable.x + hubTable.w / 2} ${hubTable.y + hubTable.h / 2} ${x2} ${y2}`
            : buildSmoothCurvePath(x1, y1, x2, y2, bend);

        return { flow: f, path, isFiring };
      })
      .filter((item): item is NonNullable<typeof item> => item !== null);
  }, [flows, workstations, furnishings, activeHandoff]);

  const handleCanvasPointerDown = (e: React.PointerEvent<SVGSVGElement>) => {
    if (e.button !== 0 && e.button !== 1) return;
    if (e.button === 0 && !spacePressed) {
      const target = e.target as Element;
      if (!target.hasAttribute('data-pan-surface')) return;
    }
    e.currentTarget.setPointerCapture(e.pointerId);
    setDrag({
      kind: 'pan',
      startClientX: e.clientX,
      startClientY: e.clientY,
      origTx: viewport.tx,
      origTy: viewport.ty,
    });
    if (blueprintMode === 'build' && e.button === 0 && !spacePressed) {
      onSelectComponent(null);
    }
  };

  const handleComponentPointerDown = (
    e: React.PointerEvent<SVGGElement>,
    comp: FloorplanComponent,
  ) => {
    if (e.button !== 0 || spacePressed) return;
    e.stopPropagation();
    const canDrag = blueprintMode === 'build' || comp.type === 'workstation';
    if (!canDrag) {
      onActivateComponent(comp);
      return;
    }
    (e.currentTarget.ownerSVGElement ?? e.currentTarget).setPointerCapture(e.pointerId);
    const prevZone =
      comp.type === 'workstation' ? findContainingRoomZone(comp, floorplan.components) : null;
    setDrag({
      kind: 'move',
      compId: comp.id,
      compType: comp.type,
      startClientX: e.clientX,
      startClientY: e.clientY,
      origX: comp.x,
      origY: comp.y,
      origW: comp.w,
      origH: comp.h,
      prevZone,
      moved: false,
    });
  };

  const handleResizePointerDown = (
    e: React.PointerEvent<SVGGElement>,
    comp: FloorplanComponent,
  ) => {
    if (e.button !== 0 || blueprintMode !== 'build') return;
    e.stopPropagation();
    (e.currentTarget.ownerSVGElement ?? e.currentTarget).setPointerCapture(e.pointerId);
    setDrag({
      kind: 'resize',
      compId: comp.id,
      compType: comp.type,
      startClientX: e.clientX,
      startClientY: e.clientY,
      origW: comp.w,
      origH: comp.h,
      moved: false,
    });
  };

  const handleShellResizePointerDown = (
    e: React.PointerEvent<SVGGElement>,
    edge: ShellResizeEdge,
  ) => {
    if (e.button !== 0 || blueprintMode !== 'build' || spacePressed) return;
    e.stopPropagation();
    (e.currentTarget.ownerSVGElement ?? e.currentTarget).setPointerCapture(e.pointerId);
    setDrag({
      kind: 'shell_resize',
      edge,
      startClientX: e.clientX,
      startClientY: e.clientY,
      origShell: { ...floorplan.shell },
      moved: false,
    });
  };

  const handleSvgPointerMove = useCallback(
    (e: React.PointerEvent<SVGSVGElement>) => {
      const el = containerRef.current;
      if (el) {
        const rect = el.getBoundingClientRect();
        const wx = Math.round((e.clientX - rect.left - viewport.tx) / viewport.zoom);
        const wy = Math.round((e.clientY - rect.top - viewport.ty) / viewport.zoom);
        onCursorWorldMove(wx, wy);
      }

      if (!drag) return;
      const dxScreen = e.clientX - drag.startClientX;
      const dyScreen = e.clientY - drag.startClientY;

      if (drag.kind === 'pan') {
        onViewportChange({
          ...viewport,
          tx: drag.origTx + dxScreen,
          ty: drag.origTy + dyScreen,
        });
        return;
      }

      const movedNow = drag.moved || Math.hypot(dxScreen, dyScreen) > 5;
      if (!movedNow) return;

      const grid = floorplan.grid_size || 20;
      const dxWorld = dxScreen / viewport.zoom;
      const dyWorld = dyScreen / viewport.zoom;

      if (drag.kind === 'move') {
        const rawX = drag.origX + dxWorld;
        const rawY = drag.origY + dyWorld;

        // Smart Figma-Style Alignment Guides (compare edges & centers against peers within 8px)
        const peers = floorplan.components.filter((c) => c.id !== drag.compId);
        const myW = drag.origW;
        const myH = drag.origH;

        let bestXDist = ALIGN_TOLERANCE + 1;
        let snappedX: number | null = null;
        let bestYDist = ALIGN_TOLERANCE + 1;
        let snappedY: number | null = null;

        for (const peer of peers) {
          const peerXs: Array<{ val: number; isCenter: boolean }> = [
            { val: peer.x, isCenter: false },
            { val: peer.x + peer.w / 2, isCenter: true },
            { val: peer.x + peer.w, isCenter: false },
          ];
          const myXAnchors: Array<{ offset: number; isCenter: boolean }> = [
            { offset: 0, isCenter: false },
            { offset: myW / 2, isCenter: true },
            { offset: myW, isCenter: false },
          ];
          for (const pa of peerXs) {
            for (const ma of myXAnchors) {
              const candX = pa.val - ma.offset;
              const dist = Math.abs(rawX - candX);
              if (dist <= ALIGN_TOLERANCE && dist < bestXDist) {
                bestXDist = dist;
                snappedX = Math.round(candX);
              }
            }
          }

          const peerYs: Array<{ val: number; isCenter: boolean }> = [
            { val: peer.y, isCenter: false },
            { val: peer.y + peer.h / 2, isCenter: true },
            { val: peer.y + peer.h, isCenter: false },
          ];
          const myYAnchors: Array<{ offset: number; isCenter: boolean }> = [
            { offset: 0, isCenter: false },
            { offset: myH / 2, isCenter: true },
            { offset: myH, isCenter: false },
          ];
          for (const pa of peerYs) {
            for (const ma of myYAnchors) {
              const candY = pa.val - ma.offset;
              const dist = Math.abs(rawY - candY);
              if (dist <= ALIGN_TOLERANCE && dist < bestYDist) {
                bestYDist = dist;
                snappedY = Math.round(candY);
              }
            }
          }
        }

        const nextX = snappedX !== null ? snappedX : snapToGrid(rawX, grid);
        const nextY = snappedY !== null ? snappedY : snapToGrid(rawY, grid);

        // Collect all active alignment guide segments for visual feedback
        const guides: AlignmentGuide[] = [];
        const seenV = new Map<string, AlignmentGuide>();
        const seenH = new Map<string, AlignmentGuide>();

        const finalXAnchors = [
          { val: nextX, isCenter: false },
          { val: nextX + myW / 2, isCenter: true },
          { val: nextX + myW, isCenter: false },
        ];
        const finalYAnchors = [
          { val: nextY, isCenter: false },
          { val: nextY + myH / 2, isCenter: true },
          { val: nextY + myH, isCenter: false },
        ];

        for (const peer of peers) {
          const peerXs = [
            { val: peer.x, isCenter: false },
            { val: peer.x + peer.w / 2, isCenter: true },
            { val: peer.x + peer.w, isCenter: false },
          ];
          for (const fa of finalXAnchors) {
            for (const pa of peerXs) {
              if (Math.abs(fa.val - pa.val) <= 0.5) {
                const kind: 'edge' | 'center' = fa.isCenter || pa.isCenter ? 'center' : 'edge';
                const key = `${Math.round(pa.val * 2)}:${kind}`;
                const from = Math.min(nextY, peer.y) - 20;
                const to = Math.max(nextY + myH, peer.y + peer.h) + 20;
                const existing = seenV.get(key);
                if (existing) {
                  existing.from = Math.min(existing.from, from);
                  existing.to = Math.max(existing.to, to);
                } else {
                  seenV.set(key, { orientation: 'v', coord: pa.val, from, to, kind });
                }
              }
            }
          }

          const peerYs = [
            { val: peer.y, isCenter: false },
            { val: peer.y + peer.h / 2, isCenter: true },
            { val: peer.y + peer.h, isCenter: false },
          ];
          for (const fa of finalYAnchors) {
            for (const pa of peerYs) {
              if (Math.abs(fa.val - pa.val) <= 0.5) {
                const kind: 'edge' | 'center' = fa.isCenter || pa.isCenter ? 'center' : 'edge';
                const key = `${Math.round(pa.val * 2)}:${kind}`;
                const from = Math.min(nextX, peer.x) - 20;
                const to = Math.max(nextX + myW, peer.x + peer.w) + 20;
                const existing = seenH.get(key);
                if (existing) {
                  existing.from = Math.min(existing.from, from);
                  existing.to = Math.max(existing.to, to);
                } else {
                  seenH.set(key, { orientation: 'h', coord: pa.val, from, to, kind });
                }
              }
            }
          }
        }

        if (snappedX !== null) {
          for (const g of seenV.values()) guides.push(g);
        }
        if (snappedY !== null) {
          for (const g of seenH.values()) guides.push(g);
        }
        setAlignGuides(guides);

        if (!drag.moved) {
          setDrag((prev) => (prev && prev.kind === 'move' ? { ...prev, moved: true } : prev));
        }
        setDraftGeo((prev) => ({
          ...prev,
          [drag.compId]: { x: nextX, y: nextY },
        }));

        if (drag.compType === 'workstation') {
          const hitZone = findContainingRoomZone(
            { x: nextX, y: nextY, w: drag.origW, h: drag.origH },
            floorplan.components,
          );
          setHoveredZoneId(hitZone?.id ?? null);
        }
        return;
      }

      if (drag.kind === 'resize') {
        const cat = getCatalogItem(drag.compType);
        const nextW = Math.max(cat.minW, snapToGrid(drag.origW + dxWorld, grid));
        const nextH = Math.max(cat.minH, snapToGrid(drag.origH + dyWorld, grid));
        if (!drag.moved) {
          setDrag((prev) => (prev && prev.kind === 'resize' ? { ...prev, moved: true } : prev));
        }
        setDraftGeo((prev) => ({
          ...prev,
          [drag.compId]: { w: nextW, h: nextH },
        }));
        return;
      }

      if (drag.kind === 'shell_resize') {
        const orig = drag.origShell;
        let nextX = orig.x;
        let nextY = orig.y;
        let nextW = orig.w;
        let nextH = orig.h;

        const hasE = drag.edge.includes('e');
        const hasW = drag.edge.includes('w');
        const hasS = drag.edge.includes('s');
        const hasN = drag.edge.includes('n');

        if (hasE) {
          nextW = Math.max(MIN_SHELL_W, snapToGrid(orig.w + dxWorld, SHELL_SNAP_UNIT));
        }
        if (hasW) {
          const rightWall = orig.x + orig.w;
          const rawX = snapToGrid(orig.x + dxWorld, SHELL_SNAP_UNIT);
          nextX = Math.min(rightWall - MIN_SHELL_W, rawX);
          nextW = rightWall - nextX;
        }
        if (hasS) {
          nextH = Math.max(MIN_SHELL_H, snapToGrid(orig.h + dyWorld, SHELL_SNAP_UNIT));
        }
        if (hasN) {
          const bottomWall = orig.y + orig.h;
          const rawY = snapToGrid(orig.y + dyWorld, SHELL_SNAP_UNIT);
          nextY = Math.min(bottomWall - MIN_SHELL_H, rawY);
          nextH = bottomWall - nextY;
        }

        const nextEntranceX = clampShellEntranceX(nextX, nextW, orig.entrance_x);
        if (!drag.moved) {
          setDrag((prev) =>
            prev && prev.kind === 'shell_resize' ? { ...prev, moved: true } : prev,
          );
        }
        setDraftShell({
          x: nextX,
          y: nextY,
          w: nextW,
          h: nextH,
          entrance_x: nextEntranceX,
        });
      }
    },
    [drag, floorplan.components, floorplan.grid_size, onCursorWorldMove, onViewportChange, viewport],
  );

  const handleSvgPointerUp = useCallback(() => {
    if (!drag) return;
    if (drag.kind === 'move') {
      const comp = floorplan.components.find((c) => c.id === drag.compId);
      const patch = draftGeo[drag.compId];
      setDraftGeo((prev) => {
        if (!prev[drag.compId]) return prev;
        const clone = { ...prev };
        delete clone[drag.compId];
        return clone;
      });
      setHoveredZoneId(null);
      setAlignGuides([]);

      if (!drag.moved && comp) {
        onActivateComponent(comp);
      } else if (comp && patch && (patch.x !== comp.x || patch.y !== comp.y)) {
        const nextX = patch.x ?? comp.x;
        const nextY = patch.y ?? comp.y;
        const droppedInZone =
          comp.type === 'workstation'
            ? findContainingRoomZone(
                {
                  x: nextX,
                  y: nextY,
                  w: comp.w,
                  h: comp.h,
                },
                floorplan.components,
              )
            : null;
        onCommitComponentTransform(comp.id, patch, {
          droppedInZone,
          prevZone: drag.prevZone,
        });
        spawnRipple(
          nextX + comp.w / 2,
          nextY + comp.h / 2,
          Math.max(28, Math.min(54, Math.max(comp.w, comp.h) * 0.32)),
          comp.accent || '#0EA5E9',
        );
      }
    } else if (drag.kind === 'resize') {
      const comp = floorplan.components.find((c) => c.id === drag.compId);
      const patch = draftGeo[drag.compId];
      setDraftGeo((prev) => {
        if (!prev[drag.compId]) return prev;
        const clone = { ...prev };
        delete clone[drag.compId];
        return clone;
      });
      if (comp && patch && (patch.w !== comp.w || patch.h !== comp.h)) {
        onCommitComponentTransform(comp.id, patch);
      }
    } else if (drag.kind === 'shell_resize') {
      const finalShell = draftShell;
      setDraftShell(null);
      if (
        finalShell &&
        (finalShell.x !== drag.origShell.x ||
          finalShell.y !== drag.origShell.y ||
          finalShell.w !== drag.origShell.w ||
          finalShell.h !== drag.origShell.h ||
          finalShell.entrance_x !== drag.origShell.entrance_x)
      ) {
        onCommitShellChange(finalShell);
        const rx = drag.edge.includes('w')
          ? finalShell.x
          : drag.edge.includes('e')
            ? finalShell.x + finalShell.w
            : finalShell.x + finalShell.w / 2;
        const ry = drag.edge.includes('n')
          ? finalShell.y
          : drag.edge.includes('s')
            ? finalShell.y + finalShell.h
            : finalShell.y + finalShell.h / 2;
        spawnRipple(rx, ry, 48, '#0284C7');
      }
    }
    setAlignGuides([]);
    setDrag(null);
  }, [
    drag,
    draftGeo,
    draftShell,
    floorplan.components,
    onActivateComponent,
    onCommitComponentTransform,
    onCommitShellChange,
    spawnRipple,
  ]);

  // Direct RUN-Mode Character Pick-Up & Drag-and-Drop (`提起人物拖动`)
  const resolveActorDropTarget = useCallback(
    (
      wx: number,
      wy: number,
    ): {
      hoveredKind: EmployeeLocationKind;
      hoveredZone: FloorplanComponent | null;
      hoveredCompId?: string;
      hoveredLabel: string;
    } => {
      const pointInComp = (px: number, py: number, c: FloorplanComponent) =>
        px >= c.x && px <= c.x + c.w && py >= c.y && py <= c.y + c.h;

      const compCenterInZone = (comp: FloorplanComponent, zone: FloorplanComponent) => {
        const cx = comp.x + comp.w / 2;
        const cy = comp.y + comp.h / 2;
        return cx >= zone.x && cx <= zone.x + zone.w && cy >= zone.y && cy <= zone.y + zone.h;
      };

      const distToCompRect = (px: number, py: number, c: FloorplanComponent) => {
        const dx = Math.max(c.x - px, 0, px - (c.x + c.w));
        const dy = Math.max(c.y - py, 0, py - (c.y + c.h));
        return Math.hypot(dx, dy);
      };

      const findZoneForComp = (comp: FloorplanComponent): FloorplanComponent | null => {
        let best: FloorplanComponent | null = null;
        for (const z of zones) {
          if (compCenterInZone(comp, z)) {
            if (!best || z.w * z.h < best.w * best.h) best = z;
          }
        }
        return best;
      };

      // Find smallest room_zone containing cursor point (wx, wy)
      let hitZone: FloorplanComponent | null = null;
      for (const z of zones) {
        if (pointInComp(wx, wy, z)) {
          if (!hitZone || z.w * z.h < hitZone.w * hitZone.h) {
            hitZone = z;
          }
        }
      }

      const meetingTables = furnishings.filter((c) => c.type === 'meeting_table');
      const coffeeSpots = furnishings.filter(
        (c) => c.type === 'coffee_bar' || c.type === 'lounge_sofa',
      );

      // 1. Inside a room_zone containing a meeting_table OR within 110px of a meeting_table
      if (hitZone) {
        const tableInZone = meetingTables.find((t) => compCenterInZone(t, hitZone!));
        if (tableInZone) {
          return {
            hoveredKind: 'meeting',
            hoveredZone: hitZone,
            hoveredCompId: tableInZone.id,
            hoveredLabel: '松手放入会议室',
          };
        }
      }
      let nearestTable: { comp: FloorplanComponent; dist: number } | null = null;
      for (const t of meetingTables) {
        const d = distToCompRect(wx, wy, t);
        if (d <= 110 && (!nearestTable || d < nearestTable.dist)) {
          nearestTable = { comp: t, dist: d };
        }
      }
      if (nearestTable) {
        return {
          hoveredKind: 'meeting',
          hoveredZone: findZoneForComp(nearestTable.comp),
          hoveredCompId: nearestTable.comp.id,
          hoveredLabel: '松手放入会议室',
        };
      }

      // 2. Inside a room_zone containing coffee_bar/lounge_sofa OR within 100px of one
      if (hitZone) {
        const spotsInZone = coffeeSpots.filter((s) => compCenterInZone(s, hitZone!));
        if (spotsInZone.length > 0) {
          spotsInZone.sort((a, b) => distToCompRect(wx, wy, a) - distToCompRect(wx, wy, b));
          return {
            hoveredKind: 'coffee',
            hoveredZone: hitZone,
            hoveredCompId: spotsInZone[0].id,
            hoveredLabel: '松手去茶水间休息',
          };
        }
      }
      let nearestCoffee: { comp: FloorplanComponent; dist: number } | null = null;
      for (const s of coffeeSpots) {
        const d = distToCompRect(wx, wy, s);
        if (d <= 100 && (!nearestCoffee || d < nearestCoffee.dist)) {
          nearestCoffee = { comp: s, dist: d };
        }
      }
      if (nearestCoffee) {
        return {
          hoveredKind: 'coffee',
          hoveredZone: findZoneForComp(nearestCoffee.comp),
          hoveredCompId: nearestCoffee.comp.id,
          hoveredLabel: '松手去茶水间休息',
        };
      }

      // 3. Open office / own workstation / hallway -> return to workstation
      return {
        hoveredKind: 'workstation',
        hoveredZone: hitZone,
        hoveredCompId: undefined,
        hoveredLabel: '松手回到工位',
      };
    },
    [furnishings, zones],
  );

  // Cancel active actor drag if user leaves RUN mode
  useEffect(() => {
    if (blueprintMode !== 'run' && actorDragRef.current) {
      setActorDrag(null);
      actorDragRef.current = null;
    }
  }, [blueprintMode]);

  // Smoothly settle pendulum swing tilt back toward 0 deg when holding character still in mid-air
  const isActorDragActive = Boolean(actorDrag?.active);
  useEffect(() => {
    if (!isActorDragActive) return;
    const timer = window.setInterval(() => {
      const cur = actorDragRef.current;
      if (!cur || !cur.active) return;
      if (performance.now() - cur.lastMoveTs > 55 && Math.abs(cur.velX) > 0.15) {
        const decayed = Math.abs(cur.velX) < 0.45 ? 0 : cur.velX * 0.72;
        setActorDrag((prev) =>
          prev && prev.active ? { ...prev, velX: decayed } : prev,
        );
      }
    }, 36);
    return () => window.clearInterval(timer);
  }, [isActorDragActive]);

  // Window pointermove / pointerup listeners for direct character pick-up & drop
  const isActorDragTracking = actorDrag !== null;
  useEffect(() => {
    if (!isActorDragTracking) return;

    const onWindowPointerMove = (e: PointerEvent) => {
      const cur = actorDragRef.current;
      const el = containerRef.current;
      if (!cur || !el) return;

      const vp = viewportRef.current;
      const rect = el.getBoundingClientRect();
      const wx = (e.clientX - rect.left - vp.tx) / vp.zoom;
      const wy = (e.clientY - rect.top - vp.ty) / vp.zoom;
      onCursorWorldMove(Math.round(wx), Math.round(wy));

      const dist = Math.hypot(e.clientX - cur.startClientX, e.clientY - cur.startClientY);
      if (!cur.active && dist <= 7) {
        return;
      }

      if (!cur.active) {
        // Just lifted off the floor: halt any active walking tween & clear one-shot click poke
        const anim = actorStatesRef.current.get(cur.nodeId);
        if (anim) {
          anim.isMoving = false;
          anim.trailDots = [];
        }
        clearActorClickReaction(cur.nodeId);
      }

      const dxClient = e.clientX - cur.lastClientX;
      const nextVelX = Math.max(-16, Math.min(16, cur.velX * 0.52 + dxClient * 0.65));
      const hit = resolveActorDropTarget(wx, wy);

      const nextState: ActorDragState = {
        ...cur,
        active: true,
        lastClientX: e.clientX,
        lastMoveTs: performance.now(),
        worldX: wx,
        worldY: wy,
        velX: nextVelX,
        hoveredKind: hit.hoveredKind,
        hoveredZone: hit.hoveredZone,
        hoveredCompId: hit.hoveredCompId,
        hoveredLabel: hit.hoveredLabel,
      };
      actorDragRef.current = nextState;
      setActorDrag(nextState);
    };

    const onWindowPointerUp = () => {
      const cur = actorDragRef.current;
      actorDragRef.current = null;
      setActorDrag(null);
      if (!cur) return;

      if (!cur.active) {
        // Clean short click -> select component/node & trigger sprite-pack click poke reaction
        onSelectComponent(cur.ws);
        onSelectNode?.(cur.nodeId);
        const av = resolveAvatarSelection(cur.ws.custom_props, avatarBindings, cur.nodeId);
        const boundPack = av.spritePackId ? (spritePackMap.get(av.spritePackId) ?? null) : null;
        if (
          blueprintMode === 'run' &&
          boundPack?.clips.click &&
          spriteClipUrls[makeClipUrlKey(boundPack.id, 'click')]
        ) {
          const clickClip = boundPack.clips.click;
          const durMs = Math.round(
            (Math.max(1, clickClip.frameCount) / Math.max(1, clickClip.fps || 12)) * 1000,
          );
          triggerActorClickReaction(cur.nodeId, durMs);
        }
        return;
      }

      // Snap live actor animation origin to the exact drop point so it glides smoothly into its seat
      const anim = actorStatesRef.current.get(cur.nodeId);
      if (anim) {
        anim.x = cur.worldX;
        anim.y = cur.worldY;
        anim.targetX = cur.worldX;
        anim.targetY = cur.worldY;
        anim.isMoving = false;
        anim.trailDots = [];
      }
      const domEl = actorDomRefs.current.get(cur.nodeId);
      if (domEl) {
        domEl.setAttribute('transform', `translate(${cur.worldX.toFixed(1)}, ${cur.worldY.toFixed(1)})`);
      }

      const dropKind: EmployeeLocationKind = cur.hoveredKind ?? 'workstation';
      const dropLabel =
        dropKind === 'meeting'
          ? '前往会议室'
          : dropKind === 'coffee'
            ? '去茶水间'
            : '返回工位';
      const rippleColor =
        dropKind === 'meeting'
          ? '#10B981'
          : dropKind === 'coffee'
            ? '#F59E0B'
            : cur.ws.accent || '#0EA5E9';
      spawnRipple(cur.worldX, cur.worldY, 28, rippleColor);

      onDropActorToLocation?.(
        cur.nodeId,
        {
          kind: dropKind,
          targetCompId: cur.hoveredCompId,
          label: dropLabel,
        },
        cur.hoveredZone,
      );
    };

    window.addEventListener('pointermove', onWindowPointerMove);
    window.addEventListener('pointerup', onWindowPointerUp);
    window.addEventListener('pointercancel', onWindowPointerUp);
    return () => {
      window.removeEventListener('pointermove', onWindowPointerMove);
      window.removeEventListener('pointerup', onWindowPointerUp);
      window.removeEventListener('pointercancel', onWindowPointerUp);
    };
  }, [
    avatarBindings,
    blueprintMode,
    clearActorClickReaction,
    isActorDragTracking,
    onCursorWorldMove,
    onDropActorToLocation,
    onSelectComponent,
    onSelectNode,
    resolveActorDropTarget,
    spawnRipple,
    spriteClipUrls,
    spritePackMap,
    triggerActorClickReaction,
  ]);

  // 1-tile = 40px, snap = 20px
  const tileStep = 40 * viewport.zoom;
  const snapStep = 20 * viewport.zoom;
  const activeShell = draftShell ?? floorplan.shell;
  const patSuffix = isDark ? 'dark' : 'light';

  // Dynamic sunlit bay windows along the top wall scaled to activeShell.w
  const bayWindows = useMemo(() => {
    const margin = 80;
    const usableW = Math.max(240, activeShell.w - margin * 2);
    const count = Math.max(2, Math.floor((activeShell.w - 160) / 320));
    const gap = Math.min(84, Math.max(36, Math.round(usableW / (count * 5))));
    const winW = Math.max(
      100,
      Math.min(260, Math.floor((usableW - gap * (count - 1)) / count)),
    );
    const totalSpan = count * winW + (count - 1) * gap;
    const startX = activeShell.x + (activeShell.w - totalSpan) / 2;
    return Array.from({ length: count }, (_, idx) => ({
      x: Math.round(startX + idx * (winW + gap)),
      w: winW,
    }));
  }, [activeShell.x, activeShell.w]);

  // Keep outer-wall expansion handles & CAD readout readable even when zoomed out on huge campuses
  const handleScale = Math.max(1, Math.min(3.2, 0.9 / Math.max(0.18, viewport.zoom)));

  const cursorStyle =
    actorDrag?.active
      ? 'grabbing'
      : drag?.kind === 'pan' || spacePressed
        ? 'grabbing'
        : drag?.kind === 'move'
          ? 'move'
          : drag?.kind === 'resize'
            ? 'nwse-resize'
            : drag?.kind === 'shell_resize'
              ? getShellEdgeCursor(drag.edge)
              : 'grab';

  const floorFillFor = (mat?: FloorMaterial) => `url(#floor-${mat ?? 'wood'}-${patSuffix})`;

  return (
    <div ref={containerRef} className="blueprint-viewport" style={{ background: pal.bg }}>
      <svg
        className="blueprint-svg"
        style={{ cursor: cursorStyle }}
        onPointerDown={handleCanvasPointerDown}
        onPointerMove={handleSvgPointerMove}
        onPointerUp={handleSvgPointerUp}
        onPointerCancel={handleSvgPointerUp}
        onContextMenu={(e) => {
          if (!onContextMenuCanvas) return;
          e.preventDefault();
          const el = containerRef.current;
          if (!el) return;
          const rect = el.getBoundingClientRect();
          const wx = Math.round((e.clientX - rect.left - viewport.tx) / viewport.zoom);
          const wy = Math.round((e.clientY - rect.top - viewport.ty) / viewport.zoom);
          onContextMenuCanvas(wx, wy, e.clientX, e.clientY);
        }}
      >
        <defs>
          {/* Scale-synced 1-tile (40px) architectural canvas grid */}
          <pattern
            id="sims-tile-grid"
            width={tileStep}
            height={tileStep}
            patternUnits="userSpaceOnUse"
            x={viewport.tx % tileStep}
            y={viewport.ty % tileStep}
          >
            <path
              d={`M ${tileStep} 0 L 0 0 0 ${tileStep}`}
              fill="none"
              stroke={pal.gridTile}
              strokeWidth={1}
            />
          </pattern>

          {/* Half-tile (20px) snapping grid (visible in Build mode) */}
          <pattern
            id="sims-snap-grid"
            width={snapStep}
            height={snapStep}
            patternUnits="userSpaceOnUse"
            x={viewport.tx % snapStep}
            y={viewport.ty % snapStep}
          >
            <path
              d={`M ${snapStep} 0 L 0 0 0 ${snapStep}`}
              fill="none"
              stroke={pal.gridSnap}
              strokeWidth={1}
            />
          </pattern>

          {/* Interior Build Mode 40px Sims Tile Overlay */}
          <pattern id="sims-build-floor-grid" width={40} height={40} patternUnits="userSpaceOnUse">
            <path
              d="M 40 0 L 0 0 0 40"
              fill="none"
              stroke={isDark ? 'rgba(56,189,248,0.14)' : 'rgba(2,132,199,0.14)'}
              strokeWidth={0.8}
            />
          </pattern>

          {/* ================= REALISTIC FLOOR MATERIAL PATTERNS ================= */}
          {/* 1. WOOD: Warm Scandinavian Oak Planks (Light & Dark) */}
          <pattern id="floor-wood-light" width={96} height={48} patternUnits="userSpaceOnUse">
            <rect width={96} height={48} fill="#E9D6BB" />
            <rect x={0} y={0} width={96} height={16} fill="#ECDAC1" />
            <rect x={0} y={16} width={96} height={16} fill="#E5CFAF" />
            <rect x={0} y={32} width={96} height={16} fill="#EAD7BC" />
            {/* Staggered plank seams */}
            <path
              d="M 0 16 H 96 M 0 32 H 96 M 0 48 H 96 M 32 0 V 16 M 72 16 V 32 M 18 32 V 48 M 82 32 V 48"
              stroke="#C9AE8B"
              strokeWidth={0.85}
              strokeOpacity={0.75}
            />
            {/* Subtle warm oak woodgrain lines */}
            <path
              d="M 4 6 H 26 M 40 10 H 88 M 8 24 H 64 M 24 40 H 76"
              stroke="#D2B793"
              strokeWidth={0.7}
              strokeOpacity={0.45}
            />
          </pattern>

          <pattern id="floor-wood-dark" width={96} height={48} patternUnits="userSpaceOnUse">
            <rect width={96} height={48} fill="#362B22" />
            <rect x={0} y={0} width={96} height={16} fill="#3B2F25" />
            <rect x={0} y={16} width={96} height={16} fill="#332820" />
            <rect x={0} y={32} width={96} height={16} fill="#382C23" />
            <path
              d="M 0 16 H 96 M 0 32 H 96 M 0 48 H 96 M 32 0 V 16 M 72 16 V 32 M 18 32 V 48 M 82 32 V 48"
              stroke="#241C16"
              strokeWidth={0.9}
              strokeOpacity={0.85}
            />
            <path
              d="M 6 7 H 26 M 42 10 H 86 M 10 24 H 62 M 26 40 H 74"
              stroke="#4B3C2F"
              strokeWidth={0.7}
              strokeOpacity={0.5}
            />
          </pattern>

          {/* 2. CARPET: Modern Slate-Blue Woven Carpet Tiles (Light & Dark) */}
          <pattern id="floor-carpet-light" width={40} height={40} patternUnits="userSpaceOnUse">
            <rect width={40} height={40} fill="#CFDCE8" />
            <rect x={0} y={0} width={20} height={20} fill="#D4E0EC" />
            <rect x={20} y={20} width={20} height={20} fill="#D4E0EC" />
            {/* Fine woven fabric cross-texture */}
            <path
              d="M 0 4 H 40 M 0 12 H 40 M 0 24 H 40 M 0 32 H 40 M 6 0 V 40 M 16 0 V 40 M 26 0 V 40 M 36 0 V 40"
              stroke="#9FB3C8"
              strokeWidth={0.55}
              strokeOpacity={0.32}
            />
            <rect
              x={0}
              y={0}
              width={40}
              height={40}
              fill="none"
              stroke="#AEBFD1"
              strokeWidth={0.8}
              strokeOpacity={0.65}
            />
          </pattern>

          <pattern id="floor-carpet-dark" width={40} height={40} patternUnits="userSpaceOnUse">
            <rect width={40} height={40} fill="#1F2C3D" />
            <rect x={0} y={0} width={20} height={20} fill="#233245" />
            <rect x={20} y={20} width={20} height={20} fill="#233245" />
            <path
              d="M 0 6 H 40 M 0 16 H 40 M 0 26 H 40 M 0 36 H 40 M 6 0 V 40 M 26 0 V 40"
              stroke="#334863"
              strokeWidth={0.55}
              strokeOpacity={0.38}
            />
            <rect
              x={0}
              y={0}
              width={40}
              height={40}
              fill="none"
              stroke="#17202E"
              strokeWidth={0.9}
              strokeOpacity={0.85}
            />
          </pattern>

          {/* 3. TILE: Clean Matte Ceramic Stone Tiles (Light & Dark) */}
          <pattern id="floor-tile-light" width={40} height={40} patternUnits="userSpaceOnUse">
            <rect width={40} height={40} fill="#ECEEEB" />
            <rect x={1} y={1} width={38} height={38} rx={1.5} fill="#F2F3F0" />
            <path
              d="M 40 0 L 0 0 0 40"
              fill="none"
              stroke="#D5DAE0"
              strokeWidth={1.1}
            />
            <circle cx={14} cy={12} r={0.7} fill="#CBD5E1" opacity={0.5} />
            <circle cx={29} cy={27} r={0.8} fill="#CBD5E1" opacity={0.45} />
          </pattern>

          <pattern id="floor-tile-dark" width={40} height={40} patternUnits="userSpaceOnUse">
            <rect width={40} height={40} fill="#212936" />
            <rect x={1} y={1} width={38} height={38} rx={1.5} fill="#26303F" />
            <path
              d="M 40 0 L 0 0 0 40"
              fill="none"
              stroke="#161C26"
              strokeWidth={1.1}
            />
          </pattern>

          {/* 4. TECH: Graphite Raised-Floor Server Tiles (Light & Dark) */}
          <pattern id="floor-tech-light" width={40} height={40} patternUnits="userSpaceOnUse">
            <rect width={40} height={40} fill="#D4DBE4" />
            <rect x={2} y={2} width={36} height={36} rx={1} fill="#DCE2EA" />
            <path d="M 40 0 L 0 0 0 40" fill="none" stroke="#AEBAC9" strokeWidth={1.1} />
            {/* Corner lock screws & subtle raised-floor vents */}
            <circle cx={5} cy={5} r={1} fill="#94A3B8" />
            <circle cx={35} cy={5} r={1} fill="#94A3B8" />
            <circle cx={5} cy={35} r={1} fill="#94A3B8" />
            <circle cx={35} cy={35} r={1} fill="#94A3B8" />
            <path d="M 14 20 H 26 M 14 23 H 26" stroke="#94A3B8" strokeWidth={0.8} strokeOpacity={0.55} />
          </pattern>

          <pattern id="floor-tech-dark" width={40} height={40} patternUnits="userSpaceOnUse">
            <rect width={40} height={40} fill="#18202E" />
            <rect x={2} y={2} width={36} height={36} rx={1} fill="#1E2838" />
            <path d="M 40 0 L 0 0 0 40" fill="none" stroke="#0F1520" strokeWidth={1.2} />
            <circle cx={5} cy={5} r={1} fill="#334155" />
            <circle cx={35} cy={5} r={1} fill="#334155" />
            <circle cx={5} cy={35} r={1} fill="#334155" />
            <circle cx={35} cy={35} r={1} fill="#334155" />
            <path d="M 14 20 H 26 M 14 23 H 26" stroke="#334155" strokeWidth={0.8} strokeOpacity={0.7} />
          </pattern>

          {/* ================= 2.5D ARCHITECTURAL DIORAMA SHADOWS & VOLUMETRIC GRADIENTS ================= */}
          <filter id="shell-drop-shadow" x="-10%" y="-8%" width="122%" height="126%">
            <feDropShadow
              dx={0}
              dy={18}
              stdDeviation={18}
              floodColor="#090D16"
              floodOpacity={isDark ? 0.68 : 0.22}
            />
            <feDropShadow
              dx={6}
              dy={8}
              stdDeviation={6}
              floodColor="#0F172A"
              floodOpacity={isDark ? 0.45 : 0.14}
            />
          </filter>

          <filter id="furniture-shadow" x="-26%" y="-24%" width="158%" height="162%">
            <feDropShadow
              dx={3.2}
              dy={5.2}
              stdDeviation={3.6}
              floodColor="#0F172A"
              floodOpacity={isDark ? 0.48 : 0.22}
            />
          </filter>

          <filter id="prop-shadow" x="-30%" y="-30%" width="165%" height="165%">
            <feDropShadow
              dx={1.2}
              dy={2}
              stdDeviation={1.3}
              floodColor="#0F172A"
              floodOpacity={isDark ? 0.45 : 0.22}
            />
          </filter>

          <filter id="pill-shadow" x="-14%" y="-22%" width="128%" height="160%">
            <feDropShadow
              dx={0}
              dy={2.5}
              stdDeviation={2.6}
              floodColor="#0F172A"
              floodOpacity={isDark ? 0.5 : 0.14}
            />
          </filter>

          <filter id="soft-glow-blur" x="-40%" y="-40%" width="180%" height="180%">
            <feGaussianBlur stdDeviation={4.5} />
          </filter>

          {/* 2.5D Extruded Diorama Foundation Slab Front Face (14px below south wall) */}
          <linearGradient id="diorama-slab-front" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#334155' : '#CBD5E1'} />
            <stop offset="35%" stopColor={isDark ? '#1E293B' : '#94A3B8'} />
            <stop offset="100%" stopColor={isDark ? '#0B111E' : '#64748B'} />
          </linearGradient>

          {/* 2.5D Outer Wall Top Cap Subtle Bevel */}
          <linearGradient id="wall-cap-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#3B4B63' : '#FFFFFF'} />
            <stop offset="100%" stopColor={isDark ? '#253145' : '#E2E8F0'} />
          </linearGradient>

          {/* 2.5D North Interior Wall Elevation Band (22px tall) */}
          <linearGradient id="north-wall-elev" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#182234' : '#CBD5E1'} />
            <stop offset="18%" stopColor={isDark ? '#26344B' : '#F1F5F9'} />
            <stop offset="84%" stopColor={isDark ? '#1F2C40' : '#E2E8F0'} />
            <stop offset="100%" stopColor={isDark ? '#121A28' : '#CBD5E1'} />
          </linearGradient>

          {/* Frosted Glass Elevation Strip for room_zone Partitions */}
          <linearGradient id="zone-glass-elev" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#94A3B8' : '#FFFFFF'} stopOpacity={isDark ? 0.34 : 0.85} />
            <stop offset="55%" stopColor={isDark ? '#38BDF8' : '#BAE6FD'} stopOpacity={isDark ? 0.16 : 0.42} />
            <stop offset="100%" stopColor={isDark ? '#0F172A' : '#94A3B8'} stopOpacity={isDark ? 0.42 : 0.38} />
          </linearGradient>

          {/* Diagonal Glass Specular Glint Gradient */}
          <linearGradient id="glass-sheen-diag" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor="#FFFFFF" stopOpacity={0} />
            <stop offset="36%" stopColor="#FFFFFF" stopOpacity={0} />
            <stop offset="46%" stopColor="#FFFFFF" stopOpacity={isDark ? 0.24 : 0.52} />
            <stop offset="54%" stopColor="#FFFFFF" stopOpacity={0} />
            <stop offset="66%" stopColor="#FFFFFF" stopOpacity={isDark ? 0.12 : 0.3} />
            <stop offset="72%" stopColor="#FFFFFF" stopOpacity={0} />
            <stop offset="100%" stopColor="#FFFFFF" stopOpacity={0} />
          </linearGradient>

          {/* 2.5D Workstation Desk Top & 9px Extruded Front Face */}
          <linearGradient id="desk-top-grad" x1="0" y1="0" x2="0.1" y2="1">
            <stop offset="0%" stopColor={isDark ? '#33445E' : '#FFFFFF'} />
            <stop offset="55%" stopColor={isDark ? '#27354A' : '#F8FAFC'} />
            <stop offset="100%" stopColor={isDark ? '#1E2A3D' : '#EEF2F6'} />
          </linearGradient>
          <linearGradient id="desk-front-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#1B2538' : '#D6B792'} />
            <stop offset="45%" stopColor={isDark ? '#141D2D' : '#BD986E'} />
            <stop offset="100%" stopColor={isDark ? '#0B111C' : '#9B754B'} />
          </linearGradient>

          {/* 2.5D Walnut Conference Table Top & 10px Extruded Rim */}
          <linearGradient id="walnut-top-grad" x1="0" y1="0" x2="0.2" y2="1">
            <stop offset="0%" stopColor={isDark ? '#694D37' : '#D9B68E'} />
            <stop offset="50%" stopColor={isDark ? '#543D2B' : '#C59C71'} />
            <stop offset="100%" stopColor={isDark ? '#3F2D20' : '#AE845A'} />
          </linearGradient>
          <linearGradient id="walnut-front-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#3B291C' : '#966D47'} />
            <stop offset="100%" stopColor={isDark ? '#1F150E' : '#6A4A2D'} />
          </linearGradient>

          {/* 2.5D Server Rack Top & Perforated Front Face */}
          <linearGradient id="rack-top-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#334155' : '#475569'} />
            <stop offset="100%" stopColor={isDark ? '#1E293B' : '#334155'} />
          </linearGradient>
          <linearGradient id="rack-front-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#1E293B" />
            <stop offset="100%" stopColor="#090D16" />
          </linearGradient>
          <radialGradient id="rack-underglow" cx="50%" cy="55%" r="55%">
            <stop offset="0%" stopColor="#38BDF8" stopOpacity={isDark ? 0.34 : 0.2} />
            <stop offset="60%" stopColor="#6366F1" stopOpacity={isDark ? 0.14 : 0.08} />
            <stop offset="100%" stopColor="#38BDF8" stopOpacity={0} />
          </radialGradient>

          {/* 2.5D Espresso Machine Brushed Chrome & Oak Front Slats */}
          <linearGradient id="chrome-espresso-grad" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor={isDark ? '#64748B' : '#F8FAFC'} />
            <stop offset="38%" stopColor={isDark ? '#94A3B8' : '#FFFFFF'} />
            <stop offset="68%" stopColor={isDark ? '#334155' : '#CBD5E1'} />
            <stop offset="100%" stopColor={isDark ? '#1E293B' : '#94A3B8'} />
          </linearGradient>
          <linearGradient id="oak-front-fascia" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#543F2E' : '#C79F74'} />
            <stop offset="100%" stopColor={isDark ? '#2B1F16' : '#8D6741'} />
          </linearGradient>

          {/* 2.5D Swivel Chair Seat Radial Sheen */}
          <radialGradient id="chair-seat-sheen" cx="44%" cy="32%" r="65%">
            <stop offset="0%" stopColor="#FFFFFF" stopOpacity={0.22} />
            <stop offset="65%" stopColor="#FFFFFF" stopOpacity={0} />
            <stop offset="100%" stopColor="#0F172A" stopOpacity={0.28} />
          </radialGradient>

          {/* 2.5D Plush Sofa Fabric Shading */}
          <linearGradient id="sofa-back-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#556782' : '#E2E8F0'} />
            <stop offset="45%" stopColor={isDark ? '#3D4C63' : '#CBD5E1'} />
            <stop offset="100%" stopColor={isDark ? '#263244' : '#94A3B8'} />
          </linearGradient>
          <linearGradient id="sofa-seat-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#4F617A' : '#F1F5F9'} />
            <stop offset="70%" stopColor={isDark ? '#3E4F66' : '#DCE4EE'} />
            <stop offset="100%" stopColor={isDark ? '#2D3A4D' : '#BDC8D6'} />
          </linearGradient>
          <linearGradient id="sofa-apron-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor={isDark ? '#2A3648' : '#94A3B8'} />
            <stop offset="100%" stopColor={isDark ? '#17202E' : '#64748B'} />
          </linearGradient>

          {/* 2.5D Terracotta Planter Pot Gradient */}
          <linearGradient id="pot-body-grad" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor="#F59E0B" />
            <stop offset="42%" stopColor="#D97706" />
            <stop offset="100%" stopColor="#92400E" />
          </linearGradient>

          {/* 2.5D Brushed Brass Floor Lamp Base */}
          <linearGradient id="brass-base-grad" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor={isDark ? '#94A3B8' : '#FDE68A'} />
            <stop offset="45%" stopColor="#D97706" />
            <stop offset="100%" stopColor="#78350F" />
          </linearGradient>

          {/* Soft Warm Window Sunlight Gradient */}
          <linearGradient id="sunlight-beam" x1="0" y1="0" x2="0.22" y2="1">
            <stop offset="0%" stopColor={pal.sunColor} stopOpacity={isDark ? 0.1 : 0.56} />
            <stop offset="55%" stopColor={pal.sunColor} stopOpacity={isDark ? 0.04 : 0.22} />
            <stop offset="100%" stopColor={pal.sunColor} stopOpacity={0} />
          </linearGradient>

          {/* Inner Wall Top-Left Drop Shadow Gradient */}
          <linearGradient id="wall-inner-shade-top" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#0F172A" stopOpacity={isDark ? 0.44 : 0.16} />
            <stop offset="100%" stopColor="#0F172A" stopOpacity={0} />
          </linearGradient>
          <linearGradient id="wall-inner-shade-left" x1="0" y1="0" x2="1" y2="0">
            <stop offset="0%" stopColor="#0F172A" stopOpacity={isDark ? 0.36 : 0.12} />
            <stop offset="100%" stopColor="#0F172A" stopOpacity={0} />
          </linearGradient>

          {/* Warm Ambient Floor Lamp Radial Glow Gradients */}
          <radialGradient id="lamp-warm-glow-dark" cx="50%" cy="50%" r="50%">
            <stop offset="0%" stopColor="#FBBF24" stopOpacity={0.44} />
            <stop offset="35%" stopColor="#F59E0B" stopOpacity={0.22} />
            <stop offset="72%" stopColor="#D97706" stopOpacity={0.07} />
            <stop offset="100%" stopColor="#D97706" stopOpacity={0} />
          </radialGradient>
          <radialGradient id="lamp-warm-glow-light" cx="50%" cy="50%" r="50%">
            <stop offset="0%" stopColor="#FEF08A" stopOpacity={0.48} />
            <stop offset="40%" stopColor="#FDE047" stopOpacity={0.22} />
            <stop offset="76%" stopColor="#F59E0B" stopOpacity={0.07} />
            <stop offset="100%" stopColor="#F59E0B" stopOpacity={0} />
          </radialGradient>

          {/* RUN <-> BUILD Mode Transition Architectural Scanline Shimmer */}
          <linearGradient id="mode-sweep-grad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stopColor="#38BDF8" stopOpacity={0} />
            <stop offset="45%" stopColor="#38BDF8" stopOpacity={isDark ? 0.22 : 0.16} />
            <stop offset="52%" stopColor="#E0F2FE" stopOpacity={isDark ? 0.52 : 0.42} />
            <stop offset="60%" stopColor="#38BDF8" stopOpacity={isDark ? 0.2 : 0.14} />
            <stop offset="100%" stopColor="#38BDF8" stopOpacity={0} />
          </linearGradient>

          <clipPath id="studio-shell-clip">
            <rect
              x={activeShell.x}
              y={activeShell.y}
              width={activeShell.w}
              height={activeShell.h}
              rx={4}
            />
          </clipPath>

          {/* Flow Arrow Marker */}
          <marker
            id="flow-arrow-hot"
            viewBox="0 0 10 10"
            refX="7"
            refY="5"
            markerWidth="6"
            markerHeight="6"
            orient="auto-start-reverse"
          >
            <path d="M 0 1.5 L 8.5 5 L 0 8.5 z" fill="#10B981" />
          </marker>
        </defs>

        {/* Infinite Architectural Backdrop Grid (Pan Surface) */}
        <rect
          x={0}
          y={0}
          width="100%"
          height="100%"
          fill="url(#sims-snap-grid)"
          data-pan-surface="true"
          className="build-grid-layer"
          style={{ opacity: blueprintMode === 'build' ? 1 : 0 }}
        />
        <rect
          x={0}
          y={0}
          width="100%"
          height="100%"
          fill="url(#sims-tile-grid)"
          data-pan-surface="true"
        />

        {/* World Space Transform Layer (Smooth Camera Animation on Discrete Zoom/FIT) */}
        <g
          className={`world-camera-layer ${animateCamera ? 'is-animating' : ''}`}
          style={{
            transform: `translate(${viewport.tx}px, ${viewport.ty}px) scale(${viewport.zoom})`,
          }}
        >
          {/* ==================== ARCHITECTURAL OUTER SHELL (2.5D MINIATURE DIORAMA) ==================== */}
          <g className="studio-shell">
            {/* 2.5D Extruded Diorama Foundation Slab (14px visible base below south wall + ambient cast shadow) */}
            <g filter="url(#shell-drop-shadow)" pointerEvents="none">
              <rect
                x={activeShell.x - 12}
                y={activeShell.y - 12}
                width={activeShell.w + 24}
                height={activeShell.h + 38}
                rx={7}
                fill="url(#diorama-slab-front)"
                stroke={drag?.kind === 'shell_resize' ? '#38BDF8' : pal.wallEdge}
                strokeWidth={drag?.kind === 'shell_resize' ? 2 : 1.4}
              />
            </g>

            {/* Foundation Slab Front Chamfer Trim & Architectural Corner Seams */}
            <g pointerEvents="none">
              <line
                x1={activeShell.x - 11}
                y1={activeShell.y + activeShell.h + 12}
                x2={activeShell.x + activeShell.w + 11}
                y2={activeShell.y + activeShell.h + 12}
                stroke={isDark ? 'rgba(255,255,255,0.16)' : 'rgba(255,255,255,0.65)'}
                strokeWidth={1.2}
              />
              <line
                x1={activeShell.x - 11}
                y1={activeShell.y + activeShell.h + 24}
                x2={activeShell.x + activeShell.w + 11}
                y2={activeShell.y + activeShell.h + 24}
                stroke={isDark ? '#05080F' : '#475569'}
                strokeOpacity={0.5}
                strokeWidth={1.5}
              />
              {/* Left & Right Corner Vertical Bevel Seams on 14px Base */}
              <line
                x1={activeShell.x}
                y1={activeShell.y + activeShell.h + 12}
                x2={activeShell.x}
                y2={activeShell.y + activeShell.h + 26}
                stroke={isDark ? 'rgba(255,255,255,0.12)' : 'rgba(15,23,42,0.18)'}
                strokeWidth={1}
              />
              <line
                x1={activeShell.x + activeShell.w}
                y1={activeShell.y + activeShell.h + 12}
                x2={activeShell.x + activeShell.w}
                y2={activeShell.y + activeShell.h + 26}
                stroke={isDark ? 'rgba(255,255,255,0.12)' : 'rgba(15,23,42,0.18)'}
                strokeWidth={1}
              />
            </g>

            {/* Upper Structural Wall Cap Shell */}
            <rect
              x={activeShell.x - 12}
              y={activeShell.y - 12}
              width={activeShell.w + 24}
              height={activeShell.h + 24}
              rx={6}
              fill="url(#wall-cap-grad)"
              stroke={drag?.kind === 'shell_resize' ? '#38BDF8' : pal.wallEdge}
              strokeWidth={drag?.kind === 'shell_resize' ? 2 : 1.5}
              pointerEvents="none"
            />
            {/* Top Wall Cap Specular Rim Highlight */}
            <line
              x1={activeShell.x - 8}
              y1={activeShell.y - 11}
              x2={activeShell.x + activeShell.w + 8}
              y2={activeShell.y - 11}
              stroke="#FFFFFF"
              strokeOpacity={isDark ? 0.18 : 0.85}
              strokeWidth={1.2}
              pointerEvents="none"
            />

            {/* Interior Hallway / Studio Floor Slab */}
            <rect
              x={activeShell.x}
              y={activeShell.y}
              width={activeShell.w}
              height={activeShell.h}
              fill={pal.hallwayFloor}
              data-pan-surface="true"
            />

            {/* Subtle Build-Mode Sims Tile Grid on Hallway Floor (Smooth Fade) */}
            <rect
              x={activeShell.x}
              y={activeShell.y}
              width={activeShell.w}
              height={activeShell.h}
              fill="url(#sims-build-floor-grid)"
              pointerEvents="none"
              className="build-grid-layer"
              style={{ opacity: blueprintMode === 'build' ? 1 : 0 }}
            />

            {/* 2.5D NORTH INTERIOR WALL ELEVATION BAND (22px tall with subtle gradient & baseboard trim) */}
            <g pointerEvents="none">
              <rect
                x={activeShell.x}
                y={activeShell.y}
                width={activeShell.w}
                height={22}
                fill="url(#north-wall-elev)"
              />
              {/* Crisp Baseboard Trim Line along bottom of north interior wall */}
              <rect
                x={activeShell.x}
                y={activeShell.y + 19.5}
                width={activeShell.w}
                height={2.5}
                fill={isDark ? '#334155' : '#CBD5E1'}
              />
              <line
                x1={activeShell.x}
                y1={activeShell.y + 19.5}
                x2={activeShell.x + activeShell.w}
                y2={activeShell.y + 19.5}
                stroke={isDark ? 'rgba(255,255,255,0.14)' : 'rgba(255,255,255,0.85)'}
                strokeWidth={0.9}
              />
            </g>

            {/* Inner Architectural Wall Cast Shadows onto Interior Floor (below North wall & along West edge) */}
            <rect
              x={activeShell.x}
              y={activeShell.y + 22}
              width={activeShell.w}
              height={22}
              fill="url(#wall-inner-shade-top)"
              pointerEvents="none"
            />
            <rect
              x={activeShell.x}
              y={activeShell.y}
              width={20}
              height={activeShell.h}
              fill="url(#wall-inner-shade-left)"
              pointerEvents="none"
            />

            {/* Crisp Inner Perimeter Trim */}
            <rect
              x={activeShell.x}
              y={activeShell.y}
              width={activeShell.w}
              height={activeShell.h}
              fill="none"
              stroke={pal.wallEdge}
              strokeWidth={1.4}
              pointerEvents="none"
            />

            {/* TOP WALL: 2.5D Recessed Panoramic Bay Windows with Angled Glass Specular Streaks */}
            {bayWindows.map((win, idx) => (
              <g key={idx} pointerEvents="none">
                {/* Top wall glazing channel */}
                <rect
                  x={win.x}
                  y={activeShell.y - 11}
                  width={win.w}
                  height={10}
                  fill={isDark ? '#1E293B' : '#E0F2FE'}
                  stroke={pal.glassFrame}
                  strokeWidth={1}
                />
                <line
                  x1={win.x + 4}
                  y1={activeShell.y - 6}
                  x2={win.x + win.w - 4}
                  y2={activeShell.y - 6}
                  stroke={pal.glassPane}
                  strokeWidth={2.4}
                />
                {/* Recessed 2.5D Interior Window Frame on the 22px North Wall Elevation */}
                <rect
                  x={win.x + 2}
                  y={activeShell.y + 1.5}
                  width={win.w - 4}
                  height={15}
                  rx={1.5}
                  fill={isDark ? '#0F253D' : '#BAE6FD'}
                  fillOpacity={isDark ? 0.85 : 0.72}
                  stroke={pal.glassFrame}
                  strokeWidth={1.1}
                />
                {/* Angled Diagonal Glass Specular Glint Streaks */}
                <polygon
                  points={`${win.x + 16},${activeShell.y + 2} ${win.x + 32},${activeShell.y + 2} ${win.x + 22},${activeShell.y + 16} ${win.x + 6},${activeShell.y + 16}`}
                  fill="#FFFFFF"
                  opacity={isDark ? 0.14 : 0.52}
                />
                <polygon
                  points={`${win.x + 38},${activeShell.y + 2} ${win.x + 45},${activeShell.y + 2} ${win.x + 35},${activeShell.y + 16} ${win.x + 28},${activeShell.y + 16}`}
                  fill="#FFFFFF"
                  opacity={isDark ? 0.08 : 0.34}
                />
                <polygon
                  points={`${win.x + win.w * 0.56},${activeShell.y + 2} ${win.x + win.w * 0.56 + 18},${activeShell.y + 2} ${win.x + win.w * 0.56 + 8},${activeShell.y + 16} ${win.x + win.w * 0.56 - 10},${activeShell.y + 16}`}
                  fill="#FFFFFF"
                  opacity={isDark ? 0.12 : 0.44}
                />
                {/* Crisp Recessed Window Sill Ledge */}
                <rect
                  x={win.x}
                  y={activeShell.y + 16}
                  width={win.w}
                  height={2.8}
                  rx={0.8}
                  fill={isDark ? '#475569' : '#FFFFFF'}
                  stroke={pal.glassFrame}
                  strokeWidth={0.6}
                />
                {/* Window Mullions spanning cap + recessed pane */}
                <line
                  x1={win.x + win.w / 3}
                  y1={activeShell.y - 11}
                  x2={win.x + win.w / 3}
                  y2={activeShell.y + 17}
                  stroke={pal.glassFrame}
                  strokeWidth={1.5}
                />
                <line
                  x1={win.x + (win.w * 2) / 3}
                  y1={activeShell.y - 11}
                  x2={win.x + (win.w * 2) / 3}
                  y2={activeShell.y + 17}
                  stroke={pal.glassFrame}
                  strokeWidth={1.5}
                />
              </g>
            ))}

            {/* BOTTOM WALL: Realistic Double-Door Main Entrance + Threshold Step + Dual Swing Arcs */}
            <g pointerEvents="none">
              {/* Opening cut in 12px bottom structural wall */}
              <rect
                x={activeShell.entrance_x - 46}
                y={activeShell.y + activeShell.h - 2}
                width={92}
                height={15}
                fill={pal.hallwayFloor}
              />
              {/* Extruded Brushed Aluminum Entrance Step on 14px Diorama Slab */}
              <rect
                x={activeShell.entrance_x - 48}
                y={activeShell.y + activeShell.h + 12}
                width={96}
                height={14}
                rx={2}
                fill={isDark ? '#273449' : '#94A3B8'}
                stroke={isDark ? '#475569' : '#64748B'}
                strokeWidth={0.9}
              />
              <line
                x1={activeShell.entrance_x - 44}
                y1={activeShell.y + activeShell.h + 16}
                x2={activeShell.entrance_x + 44}
                y2={activeShell.y + activeShell.h + 16}
                stroke={isDark ? '#64748B' : '#E2E8F0'}
                strokeWidth={1.1}
              />
              {/* Brushed threshold plate */}
              <rect
                x={activeShell.entrance_x - 46}
                y={activeShell.y + activeShell.h}
                width={92}
                height={5}
                fill={pal.wallEdge}
                opacity={0.82}
              />
              {/* Left door leaf (swings inward) */}
              <line
                x1={activeShell.entrance_x - 46}
                y1={activeShell.y + activeShell.h}
                x2={activeShell.entrance_x - 46}
                y2={activeShell.y + activeShell.h - 44}
                stroke={pal.doorLeaf}
                strokeWidth={2.6}
                strokeLinecap="round"
              />
              <path
                d={`M ${activeShell.entrance_x - 46} ${activeShell.y + activeShell.h - 44} A 44 44 0 0 1 ${activeShell.entrance_x - 2} ${activeShell.y + activeShell.h}`}
                fill="none"
                stroke={pal.doorArc}
                strokeWidth={1.1}
                strokeDasharray="4 3"
              />
              {/* Right door leaf (swings inward) */}
              <line
                x1={activeShell.entrance_x + 46}
                y1={activeShell.y + activeShell.h}
                x2={activeShell.entrance_x + 46}
                y2={activeShell.y + activeShell.h - 44}
                stroke={pal.doorLeaf}
                strokeWidth={2.6}
                strokeLinecap="round"
              />
              <path
                d={`M ${activeShell.entrance_x + 46} ${activeShell.y + activeShell.h - 44} A 44 44 0 0 0 ${activeShell.entrance_x + 2} ${activeShell.y + activeShell.h}`}
                fill="none"
                stroke={pal.doorArc}
                strokeWidth={1.1}
                strokeDasharray="4 3"
              />
              <text
                x={activeShell.entrance_x}
                y={activeShell.y + activeShell.h + 44}
                textAnchor="middle"
                fill={pal.textMuted}
                fontSize={10}
                fontWeight={600}
                letterSpacing="0.14em"
              >
                主入口 · ENTRANCE
              </text>
            </g>

            {/* Subtle Studio Floorplan Title Footer (positioned cleanly below 14px extruded diorama base) */}
            <g pointerEvents="none" fontSize={10} fill={pal.textMuted}>
              <text
                x={activeShell.x}
                y={activeShell.y + activeShell.h + 44}
                fontWeight={600}
                letterSpacing="0.06em"
              >
                {floorplan.title}
              </text>
              <text
                x={activeShell.x + activeShell.w}
                y={activeShell.y + activeShell.h + 44}
                textAnchor="end"
                fontFamily="var(--font-mono)"
                fontSize={9.5}
              >
                {blueprintMode === 'build'
                  ? `拖拽外墙蓝柄自由扩容 · ${activeShell.w}×${activeShell.h} (${Math.round(activeShell.w / 40)}×${Math.round(activeShell.h / 40)}格)`
                  : `${Math.round(activeShell.w / 40)}×${Math.round(activeShell.h / 40)} 格 · 1 TILE = 1.0m`}
              </text>
            </g>
          </g>

          {/* ==================== LAYER 1: ZONED ROOMS (`room_zone`) ==================== */}
          {zones.map((zone) => {
            const boundSpace = zone.bind_space_id ? spaceMap.get(zone.bind_space_id) : undefined;
            const accent = zone.accent || '#0284C7';
            const isSelected = blueprintMode === 'build' && selectedComponentId === zone.id;
            const isDropHighlight =
              hoveredZoneId === zone.id ||
              Boolean(actorDrag?.active && actorDrag.hoveredZone?.id === zone.id);
            const doorSide =
              typeof zone.custom_props?.door_side === 'string'
                ? zone.custom_props.door_side
                : 'bottom';
            const memberLabel = boundSpace
              ? boundSpace.space_type === 2
                ? '全员'
                : `${boundSpace.member_ids.length} 人`
              : null;

            const tagText = `${zone.label}${zone.bind_space_id ? ` · ${zone.bind_space_id}` : ''}${
              memberLabel ? ` (${memberLabel})` : ''
            }`;
            const tagW = Math.min(zone.w - 24, Math.max(108, tagText.length * 8.4 + 26));
            const isZoneDragging =
              drag !== null &&
              (drag.kind === 'move' || drag.kind === 'resize') &&
              drag.compId === zone.id;

            return (
              <g
                key={zone.id}
                className={`room-zone-group ${isZoneDragging ? 'is-dragging' : 'cad-glide'}`}
                onPointerDown={(e) => handleComponentPointerDown(e, zone)}
                onDoubleClick={(e) => {
                  e.stopPropagation();
                  onDoubleClickComponent?.(zone);
                }}
                onContextMenu={(e) => {
                  if (!onContextMenuComponent) return;
                  e.preventDefault();
                  e.stopPropagation();
                  onContextMenuComponent(zone, e.clientX, e.clientY);
                }}
                style={{
                  transform: `translate(${zone.x}px, ${zone.y}px)`,
                  cursor: blueprintMode === 'build' ? 'move' : 'default',
                }}
              >
                {/* Realistic Interior Floor Material Fill */}
                <rect
                  x={0}
                  y={0}
                  width={zone.w}
                  height={zone.h}
                  rx={4}
                  fill={floorFillFor(zone.floor_material)}
                />

                {/* 2.5D Frosted Glass North Partition Wall Elevation Strip + Brushed Aluminum Floor Rail */}
                <g pointerEvents="none">
                  {/* Frosted glass vertical elevation strip along top inner wall */}
                  <rect
                    x={3}
                    y={1}
                    width={Math.max(0, zone.w - 6)}
                    height={10}
                    rx={1.5}
                    fill="url(#zone-glass-elev)"
                  />
                  {/* Diagonal glass specular reflection streaks */}
                  <rect
                    x={3}
                    y={1}
                    width={Math.max(0, zone.w - 6)}
                    height={10}
                    rx={1.5}
                    fill="url(#glass-sheen-diag)"
                  />
                  {/* Brushed aluminum base rail */}
                  <rect
                    x={2}
                    y={10.5}
                    width={Math.max(0, zone.w - 4)}
                    height={2.2}
                    fill={isDark ? '#475569' : '#94A3B8'}
                    opacity={0.75}
                  />
                  {/* Soft Interior Partition Wall Cast Shadows for 2.5D Depth */}
                  <rect
                    x={0}
                    y={12}
                    width={zone.w}
                    height={18}
                    fill="url(#wall-inner-shade-top)"
                  />
                  <rect
                    x={0}
                    y={0}
                    width={16}
                    height={zone.h}
                    rx={4}
                    fill="url(#wall-inner-shade-left)"
                  />
                  {/* 2.5D South Partition Glass Rim Thickness */}
                  <rect
                    x={2}
                    y={Math.max(0, zone.h - 7)}
                    width={Math.max(0, zone.w - 4)}
                    height={7}
                    rx={1.5}
                    fill="url(#zone-glass-elev)"
                    opacity={0.8}
                  />
                </g>

                {/* Build Mode Subtle Tile Grid Overlay inside Room (Smooth Fade) */}
                <rect
                  x={0}
                  y={0}
                  width={zone.w}
                  height={zone.h}
                  rx={4}
                  fill="url(#sims-build-floor-grid)"
                  pointerEvents="none"
                  className="build-grid-layer"
                  style={{ opacity: blueprintMode === 'build' ? 1 : 0 }}
                />

                {/* Drop Target Highlight Tint */}
                {isDropHighlight && (
                  <rect
                    x={2}
                    y={2}
                    width={zone.w - 4}
                    height={zone.h - 4}
                    rx={3}
                    fill={accent}
                    fillOpacity={0.14}
                    stroke={accent}
                    strokeWidth={2.2}
                    strokeDasharray="7 5"
                    pointerEvents="none"
                  />
                )}

                {/* Crisp Frosted Glass / Half-Wall Architectural Partition Border */}
                <rect
                  x={0}
                  y={0}
                  width={zone.w}
                  height={zone.h}
                  rx={4}
                  fill="none"
                  stroke={pal.partitionWall}
                  strokeWidth={6}
                  pointerEvents="none"
                />
                <rect
                  x={-2}
                  y={-2}
                  width={zone.w + 4}
                  height={zone.h + 4}
                  rx={5}
                  fill="none"
                  stroke={isSelected || isDropHighlight ? accent : pal.partitionStroke}
                  strokeWidth={isSelected ? 2.2 : 1.2}
                  pointerEvents="none"
                />
                {/* Frosted glass sheen line along partition */}
                <rect
                  x={1.5}
                  y={1.5}
                  width={Math.max(0, zone.w - 3)}
                  height={Math.max(0, zone.h - 3)}
                  rx={3}
                  fill="none"
                  stroke={accent}
                  strokeOpacity={isSelected ? 0.55 : 0.28}
                  strokeWidth={1.1}
                  pointerEvents="none"
                />

                {/* Clean Doorway Opening + Swing Arc on Partition Wall */}
                {doorSide === 'bottom' && zone.w > 130 && (
                  <g pointerEvents="none">
                    <rect
                      x={zone.w * 0.5 - 24}
                      y={zone.h - 4}
                      width={48}
                      height={8}
                      fill={floorFillFor(zone.floor_material)}
                    />
                    <line
                      x1={zone.w * 0.5 - 24}
                      y1={zone.h}
                      x2={zone.w * 0.5 - 24}
                      y2={zone.h - 34}
                      stroke={pal.doorLeaf}
                      strokeWidth={2}
                      strokeLinecap="round"
                    />
                    <path
                      d={`M ${zone.w * 0.5 - 24} ${zone.h - 34} A 34 34 0 0 1 ${zone.w * 0.5 + 10} ${zone.h}`}
                      fill="none"
                      stroke={pal.doorArc}
                      strokeWidth={1}
                      strokeDasharray="3 3"
                    />
                  </g>
                )}
                {doorSide === 'left' && zone.h > 130 && (
                  <g pointerEvents="none">
                    <rect
                      x={-4}
                      y={zone.h * 0.5 - 24}
                      width={8}
                      height={48}
                      fill={floorFillFor(zone.floor_material)}
                    />
                    <line
                      x1={0}
                      y1={zone.h * 0.5 - 24}
                      x2={34}
                      y2={zone.h * 0.5 - 24}
                      stroke={pal.doorLeaf}
                      strokeWidth={2}
                      strokeLinecap="round"
                    />
                    <path
                      d={`M 34 ${zone.h * 0.5 - 24} A 34 34 0 0 1 0 ${zone.h * 0.5 + 10}`}
                      fill="none"
                      stroke={pal.doorArc}
                      strokeWidth={1}
                      strokeDasharray="3 3"
                    />
                  </g>
                )}
                {doorSide === 'right' && zone.h > 130 && (
                  <g pointerEvents="none">
                    <rect
                      x={zone.w - 4}
                      y={zone.h * 0.5 - 24}
                      width={8}
                      height={48}
                      fill={floorFillFor(zone.floor_material)}
                    />
                    <line
                      x1={zone.w}
                      y1={zone.h * 0.5 - 24}
                      x2={zone.w - 34}
                      y2={zone.h * 0.5 - 24}
                      stroke={pal.doorLeaf}
                      strokeWidth={2}
                      strokeLinecap="round"
                    />
                    <path
                      d={`M ${zone.w - 34} ${zone.h * 0.5 - 24} A 34 34 0 0 0 ${zone.w} ${zone.h * 0.5 + 10}`}
                      fill="none"
                      stroke={pal.doorArc}
                      strokeWidth={1}
                      strokeDasharray="3 3"
                    />
                  </g>
                )}
                {doorSide === 'top' && zone.w > 130 && (
                  <g pointerEvents="none">
                    <rect
                      x={zone.w * 0.5 - 24}
                      y={-4}
                      width={48}
                      height={8}
                      fill={floorFillFor(zone.floor_material)}
                    />
                    <line
                      x1={zone.w * 0.5 - 24}
                      y1={0}
                      x2={zone.w * 0.5 - 24}
                      y2={34}
                      stroke={pal.doorLeaf}
                      strokeWidth={2}
                      strokeLinecap="round"
                    />
                    <path
                      d={`M ${zone.w * 0.5 - 24} 34 A 34 34 0 0 0 ${zone.w * 0.5 + 10} 0`}
                      fill="none"
                      stroke={pal.doorArc}
                      strokeWidth={1}
                      strokeDasharray="3 3"
                    />
                  </g>
                )}

                {/* Brushed Aluminum Corner Post Caps on 2.5D Glass Partition */}
                <g pointerEvents="none" fill={isDark ? '#64748B' : '#94A3B8'}>
                  <rect x={-3} y={-3} width={6} height={6} rx={1.5} />
                  <rect x={zone.w - 3} y={-3} width={6} height={6} rx={1.5} />
                  <rect x={-3} y={zone.h - 3} width={6} height={6} rx={1.5} />
                  <rect x={zone.w - 3} y={zone.h - 3} width={6} height={6} rx={1.5} />
                </g>

                {/* Subtle Architectural Corner Room Nameplate Pill */}
                <g transform="translate(12, 16)" pointerEvents="none">
                  <rect
                    x={0}
                    y={0}
                    width={tagW}
                    height={22}
                    rx={11}
                    fill={pal.zoneTagBg}
                    stroke={pal.pillBorder}
                    strokeWidth={0.9}
                  />
                  <circle cx={11} cy={11} r={3.5} fill={accent} />
                  <text
                    x={20}
                    y={14.5}
                    fill={pal.textPrimary}
                    fontSize={10.5}
                    fontWeight={600}
                  >
                    {tagText}
                  </text>
                </g>

                {/* Drop Hint Badge when dragging a workstation over this room */}
                {isDropHighlight && (
                  <g transform={`translate(${zone.w / 2}, ${zone.h - 22})`} pointerEvents="none">
                    <rect
                      x={-88}
                      y={-11}
                      width={176}
                      height={22}
                      rx={11}
                      fill={accent}
                    />
                    <text
                      y={3.5}
                      textAnchor="middle"
                      fill="#FFFFFF"
                      fontSize={10.5}
                      fontWeight={700}
                    >
                      松开分配至 {zone.bind_space_id || zone.label}
                    </text>
                  </g>
                )}

                {/* BUILD Mode Corner Resize Handle */}
                {blueprintMode === 'build' && (
                  <g
                    className="cad-resize-handle"
                    transform={`translate(${zone.w - 16}, ${zone.h - 16})`}
                    onPointerDown={(e) => handleResizePointerDown(e, zone)}
                  >
                    <rect
                      x={0}
                      y={0}
                      width={16}
                      height={16}
                      rx={4}
                      fill={pal.pillBg}
                      stroke={accent}
                      strokeWidth={1.4}
                    />
                    <path d="M 5 12 L 12 5 M 9 12 L 12 9" stroke={accent} strokeWidth={1.4} />
                  </g>
                )}
              </g>
            );
          })}

          {/* Warm Diagonal Window Sunlit Trapezoids spilling over Top Rooms & Floors */}
          <g pointerEvents="none">
            {bayWindows.map((win, idx) => (
              <g key={idx}>
                <polygon
                  points={`${win.x + 2},${activeShell.y + 18} ${win.x + win.w - 2},${activeShell.y + 18} ${win.x + win.w + 46},${activeShell.y + 162} ${win.x + 42},${activeShell.y + 162}`}
                  fill="url(#sunlight-beam)"
                />
                {/* Subtle mullion light split bars */}
                <line
                  x1={win.x + win.w / 3}
                  y1={activeShell.y + 18}
                  x2={win.x + win.w / 3 + 42}
                  y2={activeShell.y + 150}
                  stroke={isDark ? '#0F172A' : '#FFFFFF'}
                  strokeOpacity={isDark ? 0.08 : 0.16}
                  strokeWidth={2.5}
                />
                <line
                  x1={win.x + (win.w * 2) / 3}
                  y1={activeShell.y + 18}
                  x2={win.x + (win.w * 2) / 3 + 42}
                  y2={activeShell.y + 150}
                  stroke={isDark ? '#0F172A' : '#FFFFFF'}
                  strokeOpacity={isDark ? 0.08 : 0.16}
                  strokeWidth={2.5}
                />
              </g>
            ))}
          </g>

          {/* LAYER 1.5: AMBIENT FLOOR LAMP WARM RADIAL LIGHT POOLS */}
          <g className="studio-lamp-glows" pointerEvents="none">
            {floorLamps.map((lamp) => {
              const isLit = lamp.custom_props?.lit !== false;
              const isLampDragging =
                drag !== null &&
                (drag.kind === 'move' || drag.kind === 'resize') &&
                drag.compId === lamp.id;
              return (
                <g
                  key={`glow_${lamp.id}`}
                  className={isLampDragging ? 'is-dragging' : 'cad-glide'}
                  style={{
                    transform: `translate(${lamp.x + lamp.w / 2}px, ${lamp.y + lamp.h / 2}px)`,
                  }}
                >
                  <circle
                    r={isDark ? 128 : 108}
                    fill={isDark ? 'url(#lamp-warm-glow-dark)' : 'url(#lamp-warm-glow-light)'}
                    className="lamp-glow-pool"
                    style={{ opacity: isLit ? 1 : 0 }}
                  />
                </g>
              );
            })}
          </g>

          {/* ==================== LAYER 2: SMOOTH COLLABORATION FLOW ARCS ==================== */}
          <g className="studio-flows" pointerEvents="none">
            {flowRoutes.map(({ flow, path, isFiring }) => (
              <g key={flow.flow_id}>
                {isFiring && (
                  <path
                    d={path}
                    fill="none"
                    stroke="#10B981"
                    strokeWidth={7}
                    strokeOpacity={0.22}
                    strokeLinecap="round"
                  />
                )}
                <path
                  d={path}
                  fill="none"
                  stroke={isFiring ? '#10B981' : pal.flowIdle}
                  strokeWidth={isFiring ? 2.4 : 1.2}
                  strokeDasharray={isFiring ? '8 5' : '4 5'}
                  strokeLinecap="round"
                  markerEnd={isFiring ? 'url(#flow-arrow-hot)' : undefined}
                />
                {isFiring && (
                  <circle r={5.5} fill="#10B981" stroke="#FFFFFF" strokeWidth={1.5}>
                    <animateMotion dur="1.15s" repeatCount="indefinite" path={path} />
                  </circle>
                )}
              </g>
            ))}
          </g>

          {/* ==================== LAYER 3: FURNISHINGS & STUDIO EQUIPMENT ==================== */}
          {furnishings.map((item) => {
            const rot = normalizeRotation(item.rotation);
            const displayRot = getDisplayRotation(item.id, rot);
            const accent = item.accent || getCatalogItem(item.type).defaultAccent;
            const isSelected = blueprintMode === 'build' && selectedComponentId === item.id;
            const isActiveDrag =
              drag !== null &&
              (drag.kind === 'move' || drag.kind === 'resize') &&
              drag.compId === item.id;
            const isLifted =
              drag !== null && drag.kind === 'move' && drag.compId === item.id && drag.moved;
            const isSpawning = spawningIds.has(item.id);
            const isRustling = rustlingPlantIds.has(item.id);
            const cx = item.w / 2;
            const cy = item.h / 2;

            const innerFxClass = [
              isLifted ? 'cad-drag-lift' : '',
              isSpawning ? 'cad-spawn-pop' : '',
            ]
              .filter(Boolean)
              .join(' ');

            return (
              <g
                key={item.id}
                className={`cad-component ${isActiveDrag ? 'is-dragging' : 'cad-glide'}`}
                onPointerDown={(e) => handleComponentPointerDown(e, item)}
                onDoubleClick={(e) => {
                  e.stopPropagation();
                  onDoubleClickComponent?.(item);
                }}
                onContextMenu={(e) => {
                  if (!onContextMenuComponent) return;
                  e.preventDefault();
                  e.stopPropagation();
                  onContextMenuComponent(item, e.clientX, e.clientY);
                }}
                style={{
                  transform: `translate(${item.x}px, ${item.y}px)`,
                  cursor:
                    blueprintMode === 'build'
                      ? 'move'
                      : item.type === 'partition_wall'
                        ? 'default'
                        : 'pointer',
                }}
              >
                <g transform={`translate(${cx}, ${cy})`}>
                  <g className={innerFxClass}>
                    <g transform={`translate(${-cx}, ${-cy})`}>
                      {/* Build Mode Selection Outline (non-partition components) */}
                      {isSelected && item.type !== 'partition_wall' && (
                        <rect
                          x={-4}
                          y={-4}
                          width={item.w + 8}
                          height={item.h + 8}
                          rx={10}
                          fill={accent}
                          fillOpacity={0.07}
                          stroke={accent}
                          strokeWidth={1.8}
                          strokeDasharray="6 4"
                          pointerEvents="none"
                        />
                      )}

                      {/* 1. MEETING TABLE (`meeting_table`) */}
                      {item.type === 'meeting_table' && (() => {
                        const isHandoffActive =
                          activeHandoff !== null &&
                          (!item.bind_space_id || activeHandoff.spaceId === item.bind_space_id);
                        const boundSp = item.bind_space_id ? spaceMap.get(item.bind_space_id) : undefined;
                        const sx = item.w / 260;
                        const sy = (item.h - 14) / 146;
                        const fitScale = Math.min(sx, sy);

                        return (
                          <>
                            <g transform={`translate(${cx}, ${cy - 7})`} filter="url(#furniture-shadow)">
                              <g
                                className="cad-rot-group"
                                style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                              >
                                {/* 6 Volumetric 2.5D Ergonomic Swivel Chairs around Oval Table */}
                                <SwivelChair x={-56} y={-50} rotate={180} scale={0.86} seatColor={pal.chairSeat} backColor={pal.chairBack} frameColor={pal.chairFrame} />
                                <SwivelChair x={0} y={-52} rotate={180} scale={0.86} seatColor={pal.chairSeat} backColor={pal.chairBack} frameColor={pal.chairFrame} />
                                <SwivelChair x={56} y={-50} rotate={180} scale={0.86} seatColor={pal.chairSeat} backColor={pal.chairBack} frameColor={pal.chairFrame} />
                                <SwivelChair x={-56} y={50} rotate={0} scale={0.86} seatColor={pal.chairSeat} backColor={pal.chairBack} frameColor={pal.chairFrame} />
                                <SwivelChair x={0} y={52} rotate={0} scale={0.86} seatColor={pal.chairSeat} backColor={pal.chairBack} frameColor={pal.chairFrame} />
                                <SwivelChair x={56} y={50} rotate={0} scale={0.86} seatColor={pal.chairSeat} backColor={pal.chairBack} frameColor={pal.chairFrame} />

                                {/* Under-Table Contact AO & Recessed Pedestal Shadow */}
                                <rect
                                  x={-94}
                                  y={-22}
                                  width={190}
                                  height={68}
                                  rx={34}
                                  fill="#0F172A"
                                  opacity={isDark ? 0.42 : 0.16}
                                />

                                {/* 2.5D 10px Extruded Walnut Table Edge Thickness */}
                                <rect
                                  x={-98}
                                  y={-28}
                                  width={196}
                                  height={74}
                                  rx={36}
                                  fill="url(#walnut-front-grad)"
                                  stroke={pal.walnutEdge}
                                  strokeWidth={1.6}
                                />

                                {/* Sleek Stadium / Oval Rich Walnut Conference Tabletop */}
                                <rect
                                  x={-98}
                                  y={-38}
                                  width={196}
                                  height={74}
                                  rx={36}
                                  fill="url(#walnut-top-grad)"
                                  stroke={pal.walnutEdge}
                                  strokeWidth={1.8}
                                />
                                {/* Chamfered Top Rim Specular Highlight */}
                                <path
                                  d="M -66 -36.2 H 66"
                                  stroke="#FFFFFF"
                                  strokeOpacity={isDark ? 0.18 : 0.55}
                                  strokeWidth={1.2}
                                  strokeLinecap="round"
                                />

                                {/* Frosted Glass Center Inlay with Diagonal Specular Sheen */}
                                <rect
                                  x={-72}
                                  y={-22}
                                  width={144}
                                  height={42}
                                  rx={21}
                                  fill={pal.glassInlay}
                                  stroke={isHandoffActive ? '#10B981' : '#38BDF8'}
                                  strokeOpacity={isHandoffActive ? 0.78 : 0.42}
                                  strokeWidth={1.2}
                                />
                                <rect
                                  x={-71}
                                  y={-21}
                                  width={142}
                                  height={40}
                                  rx={20}
                                  fill="url(#glass-sheen-diag)"
                                  pointerEvents="none"
                                />

                                {/* Central Recessed Brushed-Metal Conference Hub Strip */}
                                <rect
                                  x={-52}
                                  y={-6}
                                  width={104}
                                  height={12}
                                  rx={6}
                                  fill={isDark ? '#1E293B' : '#94A3B8'}
                                  stroke={isDark ? '#475569' : '#64748B'}
                                  strokeWidth={0.9}
                                />
                                <rect
                                  x={-48}
                                  y={-3.5}
                                  width={96}
                                  height={7}
                                  rx={3.5}
                                  fill={isDark ? '#0F172A' : '#CBD5E1'}
                                />
                                {/* Recessed Port Connectors along Hub Strip */}
                                <rect x={-40} y={-1.5} width={8} height={3} rx={1} fill={isDark ? '#38BDF8' : '#475569'} opacity={0.75} />
                                <rect x={32} y={-1.5} width={8} height={3} rx={1} fill={isDark ? '#38BDF8' : '#475569'} opacity={0.75} />

                                {/* Tabletop Notebooks & 2.5D Ceramic Coffee Cups */}
                                <g filter="url(#prop-shadow)">
                                  <rect x={-58} y={-30} width={16} height={11} rx={1.5} fill="#F8FAFC" stroke="#CBD5E1" strokeWidth={0.6} />
                                  <line x1={-54} y1={-26} x2={-46} y2={-26} stroke="#94A3B8" strokeWidth={0.8} />
                                  <rect x={42} y={16} width={16} height={11} rx={1.5} fill="#F8FAFC" stroke="#CBD5E1" strokeWidth={0.6} />
                                  <line x1={46} y1={20} x2={54} y2={20} stroke="#94A3B8" strokeWidth={0.8} />
                                  <ellipse cx={-78} cy={-8} rx={4.2} ry={4.5} fill="#CBD5E1" />
                                  <circle cx={-78} cy={-10} r={4.1} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.7} />
                                  <circle cx={-78} cy={-10} r={2.4} fill="#78350F" />
                                  <ellipse cx={78} cy={12} rx={4.2} ry={4.5} fill="#CBD5E1" />
                                  <circle cx={78} cy={10} r={4.1} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.7} />
                                  <circle cx={78} cy={10} r={2.4} fill="#78350F" />
                                </g>

                                {/* Central Holographic Conference Hub */}
                                <g>
                                  {isHandoffActive && (
                                    <circle
                                      r={23}
                                      fill="none"
                                      stroke="#10B981"
                                      strokeWidth={2.2}
                                      className="radar-pulse-ring"
                                    />
                                  )}
                                  <circle
                                    r={14}
                                    fill={isHandoffActive ? 'rgba(16,185,129,0.28)' : 'rgba(14,165,233,0.18)'}
                                    stroke={isHandoffActive ? '#10B981' : '#0EA5E9'}
                                    strokeWidth={1.5}
                                  />
                                  <circle r={5.5} fill={isHandoffActive ? '#10B981' : '#0EA5E9'} />
                                  <circle cx={-1.5} cy={-1.5} r={1.8} fill="#FFFFFF" opacity={0.65} />
                                </g>
                              </g>
                            </g>

                            {/* Upright Compact Conference Table Pill */}
                            <g transform={`translate(${cx}, ${item.h - 11})`} filter="url(#pill-shadow)" pointerEvents="none">
                              <rect
                                x={-72}
                                y={-11}
                                width={144}
                                height={21}
                                rx={10.5}
                                fill={pal.pillBg}
                                stroke={isHandoffActive ? '#10B981' : pal.pillBorder}
                                strokeWidth={1}
                              />
                              <circle
                                cx={-58}
                                cy={-0.5}
                                r={3.2}
                                fill={isHandoffActive ? '#10B981' : '#0EA5E9'}
                              />
                              <text
                                x={4}
                                y={3}
                                textAnchor="middle"
                                fill={pal.textPrimary}
                                fontSize={10}
                                fontWeight={600}
                              >
                                {item.label}
                                {item.bind_space_id ? ` · ${item.bind_space_id}` : ''}
                                {boundSp ? ` (${boundSp.member_ids.length})` : ''}
                              </text>
                            </g>
                          </>
                        );
                      })()}

                      {/* 2. MEMORY VAULT (`memory_vault`) */}
                      {item.type === 'memory_vault' && (() => {
                        const fitScale = Math.min(item.w / 180, (item.h - 18) / 96);
                        return (
                          <>
                            <g transform={`translate(${cx}, ${cy - 10})`} filter="url(#furniture-shadow)">
                              <g
                                className="cad-rot-group"
                                style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                              >
                                {/* Cool Cyan Floor Underglow beneath Server Rack Plinth */}
                                <ellipse
                                  cx={0}
                                  cy={16}
                                  rx={82}
                                  ry={26}
                                  fill="url(#rack-underglow)"
                                  pointerEvents="none"
                                />

                                {/* 2.5D Extruded Server Rack Chassis: Top Roof + 18px Front Perforated Face */}
                                {/* Lower Front Plinth Base */}
                                <rect
                                  x={-74}
                                  y={-22}
                                  width={148}
                                  height={56}
                                  rx={6}
                                  fill="url(#rack-front-grad)"
                                  stroke="#334155"
                                  strokeWidth={1.4}
                                />
                                {/* Upper Brushed Metal Cabinet Top Surface */}
                                <rect
                                  x={-74}
                                  y={-36}
                                  width={148}
                                  height={48}
                                  rx={6}
                                  fill="url(#rack-top-grad)"
                                  stroke={pal.rackEdge}
                                  strokeWidth={1.5}
                                />
                                {/* Top Chamfer Rim Highlight */}
                                <line
                                  x1={-70}
                                  y1={-34.5}
                                  x2={70}
                                  y2={-34.5}
                                  stroke="#FFFFFF"
                                  strokeOpacity={0.25}
                                  strokeWidth={1}
                                />

                                {/* 3 Side-by-Side 2.5D Extruded Hippocampal Server Cabinets */}
                                {[-46, 0, 46].map((rxOff, idx) => {
                                  const ledColor = idx === 0 ? '#F43F5E' : idx === 1 ? '#10B981' : '#38BDF8';
                                  return (
                                    <g key={idx} transform={`translate(${rxOff}, 0)`}>
                                      {/* Top Surface Cooling Exhaust Grille */}
                                      <rect
                                        x={-20}
                                        y={-31}
                                        width={40}
                                        height={38}
                                        rx={3.5}
                                        fill={pal.rackGlass}
                                        stroke={pal.rackEdge}
                                        strokeWidth={0.9}
                                      />
                                      <line x1={-14} y1={-23} x2={14} y2={-23} stroke="#475569" strokeWidth={1.2} />
                                      <line x1={-14} y1={-17} x2={14} y2={-17} stroke="#475569" strokeWidth={1.2} />
                                      <line x1={-14} y1={-11} x2={14} y2={-11} stroke="#475569" strokeWidth={1.2} />
                                      <line x1={-14} y1={-5} x2={14} y2={-5} stroke="#475569" strokeWidth={1.2} />
                                      {/* Top Glass Diagonal Reflection */}
                                      <rect
                                        x={-19}
                                        y={-30}
                                        width={38}
                                        height={36}
                                        rx={3}
                                        fill="url(#glass-sheen-diag)"
                                        opacity={0.45}
                                      />

                                      {/* 18px Visible Vertical Front Perforated Rack Face */}
                                      <rect
                                        x={-20}
                                        y={12}
                                        width={40}
                                        height={18}
                                        rx={2}
                                        fill="#0B111E"
                                        stroke="#334155"
                                        strokeWidth={0.9}
                                      />
                                      {/* Horizontal Rack Unit (1U/2U) Perforated Vents */}
                                      <line x1={-16} y1={16} x2={16} y2={16} stroke="#334155" strokeWidth={1} strokeDasharray="2 2" />
                                      <line x1={-16} y1={20} x2={16} y2={20} stroke="#334155" strokeWidth={1} strokeDasharray="2 2" />
                                      <line x1={-16} y1={24} x2={16} y2={24} stroke="#334155" strokeWidth={1} strokeDasharray="2 2" />

                                      {/* Glowing Status LED Strip & Subtle Underglow along Front Rack Face */}
                                      <rect
                                        x={-15}
                                        y={26}
                                        width={30}
                                        height={3}
                                        rx={1.5}
                                        fill={ledColor}
                                        opacity={0.95}
                                      />
                                      <ellipse
                                        cx={0}
                                        cy={30}
                                        rx={16}
                                        ry={4}
                                        fill={ledColor}
                                        opacity={0.28}
                                      />
                                      {/* Tiny Activity Blinker Dots */}
                                      <circle cx={-13} cy={15} r={1.1} fill={ledColor} />
                                      <circle cx={-9} cy={15} r={1.1} fill="#94A3B8" opacity={0.7} />
                                    </g>
                                  );
                                })}
                              </g>
                            </g>

                            {/* Upright Live Memory Tier Pill */}
                            <g transform={`translate(${cx}, ${item.h - 12})`} filter="url(#pill-shadow)" pointerEvents="none">
                              <rect
                                x={-78}
                                y={-11}
                                width={156}
                                height={22}
                                rx={11}
                                fill={pal.pillBg}
                                stroke={memStats.pendingProposals > 0 ? '#7C3AED' : pal.pillBorder}
                                strokeWidth={1}
                              />
                              <text
                                x={0}
                                y={3.2}
                                textAnchor="middle"
                                fill={pal.textPrimary}
                                fontSize={10}
                                fontWeight={600}
                              >
                                热 {memStats.hot} · 温 {memStats.warm} · 冷 {memStats.cold}
                                {memStats.pendingProposals > 0 ? ` · 提案${memStats.pendingProposals}` : ''}
                              </text>
                            </g>
                          </>
                        );
                      })()}

                      {/* 3. APPROVAL BEACON (`approval_beacon`) */}
                      {item.type === 'approval_beacon' && (() => {
                        const hasAlert = approvals.length > 0;
                        const fitScale = Math.min(item.w / 160, (item.h - 18) / 96);
                        return (
                          <>
                            <g transform={`translate(${cx}, ${cy - 10})`} filter="url(#furniture-shadow)">
                              <g
                                className="cad-rot-group"
                                style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                              >
                                {/* Security Officer 2.5D Chair Behind Console */}
                                <SwivelChair
                                  x={0}
                                  y={26}
                                  rotate={0}
                                  scale={0.82}
                                  seatColor={pal.chairSeat}
                                  backColor={pal.chairBack}
                                  frameColor={pal.chairFrame}
                                />
                                {/* 2.5D Extruded Curved Front Fascia of Security Console Desk */}
                                <path
                                  d="M -60 -4 Q 0 -30 60 -4 L 58 14 Q 0 -10 -58 14 Z"
                                  fill="url(#desk-front-grad)"
                                  stroke={hasAlert ? '#D97706' : pal.deskEdge}
                                  strokeWidth={1.4}
                                />
                                {/* Subtle Glowing Security LED Trim Strip on Curved Front Fascia */}
                                <path
                                  d="M -46 6 Q 0 -13 46 6"
                                  fill="none"
                                  stroke={hasAlert ? '#F59E0B' : '#10B981'}
                                  strokeWidth={2}
                                  strokeLinecap="round"
                                  opacity={0.82}
                                />
                                {/* Curved Modern Reception / Security Console Top Slab */}
                                <path
                                  d="M -60 -10 Q 0 -36 60 -10 L 54 6 Q 0 -16 -54 6 Z"
                                  fill="url(#desk-top-grad)"
                                  stroke={hasAlert ? '#D97706' : pal.deskEdge}
                                  strokeWidth={1.7}
                                />
                                {/* Recessed Frosted Glass Display Top */}
                                <path
                                  d="M -44 -10 Q 0 -27 44 -10 L 40 -1 Q 0 -16 -40 -1 Z"
                                  fill={isDark ? 'rgba(15,23,42,0.72)' : 'rgba(224,242,254,0.75)'}
                                  stroke={hasAlert ? '#F59E0B' : '#38BDF8'}
                                  strokeOpacity={0.5}
                                  strokeWidth={0.9}
                                />
                                {/* Standing Tilted Dual Security Monitors */}
                                <g transform="rotate(-12 -24 -16)">
                                  <rect x={-36} y={-22} width={24} height={9} rx={2} fill="#0F172A" stroke="#334155" strokeWidth={0.8} />
                                  <rect x={-34} y={-20} width={20} height={5.5} rx={1.2} fill={hasAlert ? '#FBBF24' : '#38BDF8'} opacity={0.92} />
                                </g>
                                <g transform="rotate(12 24 -16)">
                                  <rect x={12} y={-22} width={24} height={9} rx={2} fill="#0F172A" stroke="#334155" strokeWidth={0.8} />
                                  <rect x={14} y={-20} width={20} height={5.5} rx={1.2} fill={hasAlert ? '#FBBF24' : '#38BDF8'} opacity={0.92} />
                                </g>
                                {/* Radar Ring */}
                                <g transform="translate(0, -17)">
                                  {hasAlert && (
                                    <circle
                                      r={23}
                                      fill="none"
                                      stroke="#F59E0B"
                                      strokeWidth={2.2}
                                      className="radar-pulse-ring"
                                    />
                                  )}
                                  <circle
                                    r={10}
                                    fill={hasAlert ? 'rgba(245,158,11,0.28)' : 'rgba(16,185,129,0.2)'}
                                    stroke={hasAlert ? '#F59E0B' : '#10B981'}
                                    strokeWidth={1.5}
                                  />
                                  <circle r={4} fill={hasAlert ? '#F59E0B' : '#10B981'} />
                                </g>
                              </g>
                            </g>

                            {/* Upright Compact Guardrail Pill */}
                            <g transform={`translate(${cx}, ${item.h - 12})`} filter="url(#pill-shadow)" pointerEvents="none">
                              <rect
                                x={-66}
                                y={-11}
                                width={132}
                                height={22}
                                rx={11}
                                fill={hasAlert ? (isDark ? 'rgba(120,53,15,0.92)' : '#FEF3C7') : pal.pillBg}
                                stroke={hasAlert ? '#F59E0B' : pal.pillBorder}
                                strokeWidth={1.1}
                              />
                              <circle
                                cx={-52}
                                cy={0}
                                r={3.5}
                                fill={hasAlert ? '#F59E0B' : '#10B981'}
                              />
                              <text
                                x={6}
                                y={3.5}
                                textAnchor="middle"
                                fill={hasAlert ? (isDark ? '#FDE68A' : '#92400E') : pal.textPrimary}
                                fontSize={10}
                                fontWeight={700}
                              >
                                {hasAlert ? `${approvals.length} 项待审批` : '审批门禁正常'}
                              </text>
                            </g>
                          </>
                        );
                      })()}

                      {/* 4. LOUNGE SOFA + COFFEE TABLE (`lounge_sofa`) */}
                      {item.type === 'lounge_sofa' && (() => {
                        const fitScale = Math.min(item.w / 200, item.h / 140);
                        return (
                          <g transform={`translate(${cx}, ${cy})`}>
                            <g
                              className="cad-rot-group"
                              style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                            >
                              {/* Soft Woven Area Rug with Border Trim & Subtle Fabric Weave */}
                              <rect
                                x={-92}
                                y={-60}
                                width={184}
                                height={120}
                                rx={12}
                                fill={pal.rugFill}
                                stroke={pal.rugBorder}
                                strokeWidth={1.4}
                                opacity={0.86}
                              />
                              <rect
                                x={-86}
                                y={-54}
                                width={172}
                                height={108}
                                rx={8}
                                fill="none"
                                stroke={pal.rugBorder}
                                strokeDasharray="3 3"
                                strokeWidth={1}
                                opacity={0.65}
                              />

                              <g filter="url(#furniture-shadow)">
                                {/* Plush 2.5D 3-Seat Modern Scandinavian Fabric Sofa */}
                                {/* Tapered Oak Feet peeking underneath front */}
                                <circle cx={-63} cy={6} r={3} fill={pal.walnutEdge} />
                                <circle cx={63} cy={6} r={3} fill={pal.walnutEdge} />
                                {/* Sofa Extruded Front Base Apron */}
                                <rect
                                  x={-72}
                                  y={-42}
                                  width={144}
                                  height={49}
                                  rx={9}
                                  fill="url(#sofa-apron-grad)"
                                  stroke={pal.sofaStroke}
                                  strokeWidth={1.2}
                                />
                                {/* Sofa Outer Frame Shell */}
                                <rect
                                  x={-72}
                                  y={-50}
                                  width={144}
                                  height={50}
                                  rx={10}
                                  fill="url(#sofa-back-grad)"
                                  stroke={pal.sofaStroke}
                                  strokeWidth={1.3}
                                />
                                {/* Thick Raised Backrest with Top Highlight & Inner Shadow */}
                                <rect
                                  x={-68}
                                  y={-49}
                                  width={136}
                                  height={16}
                                  rx={6}
                                  fill="url(#sofa-back-grad)"
                                  stroke={pal.sofaStroke}
                                  strokeWidth={0.9}
                                />
                                <line
                                  x1={-62}
                                  y1={-47}
                                  x2={62}
                                  y2={-47}
                                  stroke="#FFFFFF"
                                  strokeOpacity={isDark ? 0.2 : 0.65}
                                  strokeWidth={1.3}
                                  strokeLinecap="round"
                                />
                                {/* Left & Right Sculpted Raised Armrests (Outer + Top Highlight) */}
                                <rect x={-72} y={-48} width={13} height={48} rx={5.5} fill="url(#sofa-back-grad)" stroke={pal.sofaStroke} strokeWidth={1.1} />
                                <line x1={-67.5} y1={-43} x2={-67.5} y2={-5} stroke="#FFFFFF" strokeOpacity={isDark ? 0.16 : 0.55} strokeWidth={1.2} strokeLinecap="round" />
                                <rect x={59} y={-48} width={13} height={48} rx={5.5} fill="url(#sofa-back-grad)" stroke={pal.sofaStroke} strokeWidth={1.1} />
                                <line x1={63.5} y1={-43} x2={63.5} y2={-5} stroke="#FFFFFF" strokeOpacity={isDark ? 0.16 : 0.55} strokeWidth={1.2} strokeLinecap="round" />

                                {/* 3 Plump Stitched Seat Cushions with Soft Highlights */}
                                {[-57, -18, 21].map((cxOff, cIdx) => (
                                  <g key={cIdx}>
                                    <rect
                                      x={cxOff}
                                      y={-32}
                                      width={36}
                                      height={29}
                                      rx={6}
                                      fill="url(#sofa-seat-grad)"
                                      stroke={pal.sofaStroke}
                                      strokeWidth={0.85}
                                    />
                                    {/* Subtle cushion highlight & tufted stitch dimple */}
                                    <line
                                      x1={cxOff + 6}
                                      y1={-28.5}
                                      x2={cxOff + 30}
                                      y2={-28.5}
                                      stroke="#FFFFFF"
                                      strokeOpacity={isDark ? 0.14 : 0.52}
                                      strokeWidth={1.1}
                                      strokeLinecap="round"
                                    />
                                    <circle cx={cxOff + 18} cy={-17.5} r={1.2} fill={pal.sofaStroke} opacity={0.4} />
                                  </g>
                                ))}

                                {/* Contrasting Sculpted Throw Pillows with Drop Shadows */}
                                <g filter="url(#prop-shadow)">
                                  <rect
                                    x={-55}
                                    y={-35}
                                    width={17}
                                    height={14.5}
                                    rx={4.5}
                                    transform="rotate(-14 -46 -27)"
                                    fill={pal.pillowA}
                                    stroke="rgba(15,23,42,0.18)"
                                    strokeWidth={0.7}
                                  />
                                  <rect
                                    x={38}
                                    y={-35}
                                    width={17}
                                    height={14.5}
                                    rx={4.5}
                                    transform="rotate(12 46 -27)"
                                    fill={pal.pillowB}
                                    stroke="rgba(15,23,42,0.18)"
                                    strokeWidth={0.7}
                                  />
                                </g>

                                {/* 2.5D Glass & Oak Coffee Table in Front */}
                                {/* 7px Extruded Oak Rim Thickness */}
                                <rect
                                  x={-48}
                                  y={20}
                                  width={96}
                                  height={35}
                                  rx={10}
                                  fill="url(#walnut-front-grad)"
                                  stroke={pal.walnutEdge}
                                  strokeWidth={1}
                                />
                                {/* Coffee Table Top Frame */}
                                <rect
                                  x={-48}
                                  y={14}
                                  width={96}
                                  height={35}
                                  rx={10}
                                  fill="url(#walnut-top-grad)"
                                  stroke={pal.walnutEdge}
                                  strokeWidth={1.2}
                                />
                                {/* Inset Frosted Glass Top with Diagonal Specular Sheen */}
                                <rect
                                  x={-42}
                                  y={19}
                                  width={84}
                                  height={25}
                                  rx={6}
                                  fill={pal.glassInlay}
                                  stroke="#FFFFFF"
                                  strokeOpacity={isDark ? 0.16 : 0.55}
                                  strokeWidth={0.8}
                                />
                                <rect
                                  x={-42}
                                  y={19}
                                  width={84}
                                  height={25}
                                  rx={6}
                                  fill="url(#glass-sheen-diag)"
                                  pointerEvents="none"
                                />
                                {/* Magazine & 2 Ceramic Coffee Mugs */}
                                <g filter="url(#prop-shadow)">
                                  <rect x={-32} y={23} width={22} height={16} rx={2} fill="#FFFFFF" opacity={0.92} />
                                  <rect x={-29} y={26} width={16} height={4} rx={1} fill="#38BDF8" opacity={0.75} />
                                  <circle cx={14} cy={30} r={5} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.9} />
                                  <circle cx={14} cy={30} r={3} fill="#78350F" />
                                  <circle cx={30} cy={35} r={4.5} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.9} />
                                  <circle cx={30} cy={35} r={2.6} fill="#92400E" />
                                </g>
                              </g>
                            </g>
                          </g>
                        );
                      })()}

                      {/* 5. POTTED PLANT DECOR (`plant_decor`) */}
                      {item.type === 'plant_decor' && (() => {
                        const fitScale = Math.min(item.w, item.h) / 60;
                        return (
                          <g transform={`translate(${cx}, ${cy})`} filter="url(#furniture-shadow)">
                            <g
                              className="cad-rot-group"
                              style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                            >
                              <g className={isRustling ? 'plant-rustle-active' : undefined}>
                                {/* Floor Contact AO Shadow beneath Pot */}
                                <ellipse cx={2.5} cy={11} rx={16.5} ry={11} fill="#0F172A" opacity={isDark ? 0.42 : 0.2} />
                                {/* 2.5D Tapered Terracotta / Ceramic Planter Pot Body (Curved Lower Wall) */}
                                <path
                                  d="M -16 0 A 16 14 0 0 0 16 0 L 12.8 12.5 A 12.8 8.5 0 0 1 -12.8 12.5 Z"
                                  fill="url(#pot-body-grad)"
                                  stroke="#92400E"
                                  strokeWidth={1.1}
                                />
                                {/* Pot Upper Rim & Specular Highlight */}
                                <ellipse cx={0} cy={-1} rx={16.2} ry={13.8} fill="url(#pot-body-grad)" stroke={pal.potRim} strokeWidth={2.1} />
                                <path
                                  d="M -12 -9 A 14 11 0 0 1 11 -9.5"
                                  fill="none"
                                  stroke="#FEF3C7"
                                  strokeOpacity={0.55}
                                  strokeWidth={1.4}
                                  strokeLinecap="round"
                                />
                                {/* Rich Dark Potting Soil */}
                                <ellipse cx={0} cy={-1} rx={11.8} ry={9.8} fill="#3E2723" />
                                <ellipse cx={-3} cy={-3} rx={3} ry={2} fill="#5D4037" opacity={0.65} />

                                {/* Layered Overlapping 2.5D Monstera Leaves with Midrib Highlights */}
                                {/* Lower darker shadow foliage layer */}
                                {[22, 82, 142, 206, 266, 326].map((deg) => (
                                  <g key={`low_${deg}`} transform={`rotate(${deg})`}>
                                    <ellipse
                                      cx={0}
                                      cy={-15.5}
                                      rx={7.2}
                                      ry={12.5}
                                      fill={pal.leafDark}
                                      stroke="#052E16"
                                      strokeOpacity={0.35}
                                      strokeWidth={0.7}
                                    />
                                  </g>
                                ))}
                                {/* Upper bright sunlit foliage layer with crisp midrib veins */}
                                {[0, 56, 114, 174, 232, 294].map((deg, idx) => (
                                  <g key={`hi_${deg}`} transform={`rotate(${deg})`}>
                                    <ellipse
                                      cx={0}
                                      cy={-13.5}
                                      rx={idx % 2 === 0 ? 7.6 : 6.4}
                                      ry={idx % 2 === 0 ? 12.8 : 10.8}
                                      fill={idx % 2 === 0 ? pal.leafMid : pal.leafLight}
                                      opacity={0.95}
                                    />
                                    {/* Crisp midrib highlight + lateral leaf ribs */}
                                    <line
                                      x1={0}
                                      y1={-3}
                                      x2={0}
                                      y2={-23}
                                      stroke="#ECFDF5"
                                      strokeOpacity={0.58}
                                      strokeWidth={1}
                                      strokeLinecap="round"
                                    />
                                    <path
                                      d="M 0 -10 L -4 -14 M 0 -10 L 4 -14 M 0 -16 L -3.5 -19 M 0 -16 L 3.5 -19"
                                      stroke="#DCFCE7"
                                      strokeOpacity={0.36}
                                      strokeWidth={0.7}
                                      strokeLinecap="round"
                                    />
                                  </g>
                                ))}
                                <circle cx={0} cy={-1} r={3.6} fill={pal.leafLight} stroke={pal.leafDark} strokeWidth={0.7} />
                              </g>

                              {/* Floating Botanical Sparkles on RUN-mode click */}
                              {isRustling && (
                                <g pointerEvents="none">
                                  {[
                                    { x: -16, y: -22, r: 2.6, c: '#4ADE80' },
                                    { x: 18, y: -18, r: 2.2, c: '#A7F3D0' },
                                    { x: 22, y: 12, r: 2.4, c: '#34D399' },
                                    { x: -19, y: 15, r: 2.0, c: '#86EFAC' },
                                    { x: 2, y: -26, r: 2.1, c: '#FEF08A' },
                                  ].map((sp, sIdx) => (
                                    <circle
                                      key={sIdx}
                                      cx={sp.x}
                                      cy={sp.y}
                                      r={sp.r}
                                      fill={sp.c}
                                      className="plant-sparkle"
                                    />
                                  ))}
                                </g>
                              )}
                            </g>
                          </g>
                        );
                      })()}

                      {/* 6. MODERN ESPRESSO COFFEE BAR (`coffee_bar`) */}
                      {item.type === 'coffee_bar' && (() => {
                        const fitScale = Math.min(item.w / 160, (item.h - 14) / 58);
                        return (
                          <>
                            <g transform={`translate(${cx}, ${cy - 7})`} filter="url(#furniture-shadow)">
                              <g
                                className="cad-rot-group"
                                style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                              >
                                {/* 2.5D Oak Counter Front Wood-Slat Fascia (10px extruded front apron) */}
                                <rect
                                  x={-74}
                                  y={-15}
                                  width={148}
                                  height={49}
                                  rx={7}
                                  fill="url(#oak-front-fascia)"
                                  stroke={pal.walnutEdge}
                                  strokeWidth={1.3}
                                />
                                {/* Architectural Vertical Wood Slats along Front Apron */}
                                {Array.from({ length: 15 }).map((_, sIdx) => {
                                  const sxPos = -66 + sIdx * 9.4;
                                  return (
                                    <line
                                      key={sIdx}
                                      x1={sxPos}
                                      y1={23}
                                      x2={sxPos}
                                      y2={33}
                                      stroke={isDark ? '#1A120C' : '#6A4A2D'}
                                      strokeOpacity={0.48}
                                      strokeWidth={1.4}
                                    />
                                  );
                                })}

                                {/* Warm Walnut & Oak Espresso Countertop Slab */}
                                <rect
                                  x={-74}
                                  y={-26}
                                  width={148}
                                  height={48}
                                  rx={8}
                                  fill="url(#walnut-top-grad)"
                                  stroke={pal.walnutEdge}
                                  strokeWidth={1.6}
                                />
                                {/* Countertop Front Chamfer Highlight */}
                                <line
                                  x1={-68}
                                  y1={-24.5}
                                  x2={68}
                                  y2={-24.5}
                                  stroke="#FFFFFF"
                                  strokeOpacity={isDark ? 0.16 : 0.55}
                                  strokeWidth={1.1}
                                />
                                {/* Inner Light Oak Counter Inlay */}
                                <rect
                                  x={-68}
                                  y={-20}
                                  width={136}
                                  height={36}
                                  rx={5}
                                  fill={pal.deskOak}
                                  opacity={isDark ? 0.42 : 0.7}
                                />

                                {/* 2.5D Extruded Metallic Chrome Espresso Machine Body (Left) */}
                                <g filter="url(#prop-shadow)">
                                  {/* Extruded Metallic Front Face (Drip Tray & Group Heads) */}
                                  <rect
                                    x={-62}
                                    y={-10}
                                    width={54}
                                    height={26}
                                    rx={4}
                                    fill={isDark ? '#1E293B' : '#94A3B8'}
                                    stroke={isDark ? '#475569' : '#64748B'}
                                    strokeWidth={1}
                                  />
                                  {/* Stainless Steel Drip Tray Grille */}
                                  <rect x={-58} y={10} width={46} height={4.5} rx={1.5} fill="#1E293B" />
                                  {/* Upper Brushed Chrome Espresso Chassis */}
                                  <rect
                                    x={-62}
                                    y={-19}
                                    width={54}
                                    height={27}
                                    rx={4.5}
                                    fill="url(#chrome-espresso-grad)"
                                    stroke={isDark ? '#64748B' : '#94A3B8'}
                                    strokeWidth={1.2}
                                  />
                                  {/* Top Cup-Warmer Rail Tray with Stacked Tiny Espresso Cups */}
                                  <rect
                                    x={-57}
                                    y={-15.5}
                                    width={44}
                                    height={11.5}
                                    rx={2.5}
                                    fill={isDark ? '#1E293B' : '#CBD5E1'}
                                    stroke={isDark ? '#475569' : '#94A3B8'}
                                    strokeWidth={0.8}
                                  />
                                  <circle cx={-48} cy={-10} r={3.2} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.7} />
                                  <circle cx={-38} cy={-10} r={3.2} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.7} />
                                  <circle cx={-28} cy={-10} r={3.2} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.7} />
                                  {/* Glossy Specular Highlight across Chrome Top */}
                                  <line
                                    x1={-58}
                                    y1={-17.2}
                                    x2={-14}
                                    y2={-17.2}
                                    stroke="#FFFFFF"
                                    strokeOpacity={0.75}
                                    strokeWidth={1.3}
                                    strokeLinecap="round"
                                  />
                                  {/* Twin Portafilter Group Heads */}
                                  <circle cx={-45} cy={3} r={4.5} fill="#0F172A" stroke="#94A3B8" strokeWidth={1} />
                                  <line x1={-45} y1={7} x2={-45} y2={13} stroke="#1E293B" strokeWidth={2.2} strokeLinecap="round" />
                                  <circle cx={-25} cy={3} r={4.5} fill="#0F172A" stroke="#94A3B8" strokeWidth={1} />
                                  <line x1={-25} y1={7} x2={-25} y2={13} stroke="#1E293B" strokeWidth={2.2} strokeLinecap="round" />
                                  {/* Glowing Ready LED */}
                                  <circle cx={-13} cy={-10} r={2} fill="#10B981" />
                                </g>

                                {/* 2.5D Coffee Bean Grinder & Hopper (Center) */}
                                <g filter="url(#prop-shadow)">
                                  <ellipse cx={6} cy={-1} rx={10.5} ry={10.5} fill={isDark ? '#0F172A' : '#334155'} />
                                  <circle
                                    cx={6}
                                    cy={-5}
                                    r={10}
                                    fill={isDark ? '#1E293B' : '#475569'}
                                    stroke="#94A3B8"
                                    strokeWidth={1.1}
                                  />
                                  <circle cx={6} cy={-5} r={6.4} fill="#451A03" />
                                  <circle cx={4} cy={-7} r={1.5} fill="#78350F" />
                                  <circle cx={8} cy={-3} r={1.4} fill="#92400E" />
                                  <path d="M 1 -11 A 7 7 0 0 1 11 -11" fill="none" stroke="#FFFFFF" strokeOpacity={0.35} strokeWidth={1} />
                                </g>

                                {/* Ceramic Mug Tray (Right) */}
                                <rect
                                  x={24}
                                  y={-15}
                                  width={38}
                                  height={29}
                                  rx={4.5}
                                  fill={isDark ? '#1E293B' : '#F8FAFC'}
                                  stroke={pal.deskEdge}
                                  strokeWidth={1}
                                />
                                {/* 3 Freshly Poured 2.5D Espresso & Latte Cups */}
                                <g transform="translate(34, -5)" filter="url(#prop-shadow)">
                                  <circle r={4.8} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.8} />
                                  <circle r={3} fill="#78350F" />
                                  <circle r={1.1} fill="#FDE68A" />
                                </g>
                                <g transform="translate(50, -6)" filter="url(#prop-shadow)">
                                  <circle r={4.8} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.8} />
                                  <circle r={3} fill="#92400E" />
                                </g>
                                <g transform="translate(42, 6)" filter="url(#prop-shadow)">
                                  <circle r={4.4} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.8} />
                                  <circle r={2.6} fill="#451A03" />
                                </g>

                                {/* Rising Animated Steam Wisps */}
                                <g pointerEvents="none" opacity={0.78}>
                                  <path
                                    d="M -35 -1 Q -38 -7 -34 -12 Q -31 -16 -35 -21"
                                    fill="none"
                                    stroke={isDark ? '#E2E8F0' : '#FFFFFF'}
                                    strokeWidth={1.4}
                                    strokeLinecap="round"
                                    className="coffee-steam-wisp"
                                  />
                                  <path
                                    d="M 34 -10 Q 31 -15 35 -20 Q 38 -24 34 -28"
                                    fill="none"
                                    stroke={isDark ? '#E2E8F0' : '#FFFFFF'}
                                    strokeWidth={1.25}
                                    strokeLinecap="round"
                                    className="coffee-steam-wisp delay"
                                  />
                                </g>
                              </g>
                            </g>

                            {/* Upright Interactive Coffee Bar Badge */}
                            <g transform={`translate(${cx}, ${item.h - 9})`} filter="url(#pill-shadow)" pointerEvents="none">
                              <rect
                                x={-48}
                                y={-9.5}
                                width={96}
                                height={19}
                                rx={9.5}
                                fill={pal.pillBg}
                                stroke={pal.pillBorder}
                                strokeWidth={0.9}
                              />
                              <circle cx={-36} cy={0} r={2.8} fill="#D97706" />
                              <text
                                x={4}
                                y={3}
                                textAnchor="middle"
                                fill={pal.textPrimary}
                                fontSize={9.5}
                                fontWeight={600}
                              >
                                {item.label.slice(0, 7)}
                              </text>
                            </g>
                          </>
                        );
                      })()}

                      {/* 7. TEAM ANNOUNCEMENT WHITEBOARD (`whiteboard`) */}
                      {item.type === 'whiteboard' && (() => {
                        const fitScale = Math.min(item.w / 140, (item.h - 14) / 50);
                        const stickyColors = ['#FEF08A', '#BAE6FD', '#BBF7D0', '#FBCFE8', '#FDE68A'];
                        const stickyCount = Math.max(3, Math.min(5, globalNoteCount || 3));
                        return (
                          <>
                            <g transform={`translate(${cx}, ${cy - 7})`} filter="url(#furniture-shadow)">
                              <g
                                className="cad-rot-group"
                                style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                              >
                                {/* Aluminum Standing Easel / Caster Feet */}
                                <rect x={-58} y={-20} width={10} height={42} rx={3} fill={isDark ? '#334155' : '#64748B'} />
                                <rect x={48} y={-20} width={10} height={42} rx={3} fill={isDark ? '#334155' : '#64748B'} />

                                {/* 2.5D Extruded Whiteboard Lower Bezel Edge */}
                                <rect
                                  x={-62}
                                  y={-12}
                                  width={124}
                                  height={30}
                                  rx={4}
                                  fill={isDark ? '#0F172A' : '#94A3B8'}
                                />
                                {/* Crisp Frosted Glass / Enamel Whiteboard Slab */}
                                <rect
                                  x={-62}
                                  y={-17}
                                  width={124}
                                  height={29}
                                  rx={4}
                                  fill={isDark ? '#1E293B' : '#FFFFFF'}
                                  stroke={accent}
                                  strokeOpacity={0.75}
                                  strokeWidth={1.5}
                                />
                                {/* Glossy Diagonal Glass Reflection */}
                                <rect
                                  x={-61}
                                  y={-16}
                                  width={122}
                                  height={27}
                                  rx={3.5}
                                  fill="url(#glass-sheen-diag)"
                                  opacity={0.55}
                                  pointerEvents="none"
                                />

                                {/* Subtle Handwritten Lines */}
                                <line x1={-52} y1={-7} x2={-22} y2={-7} stroke={isDark ? '#64748B' : '#CBD5E1'} strokeWidth={1.5} strokeLinecap="round" />
                                <line x1={-52} y1={0} x2={-28} y2={0} stroke={isDark ? '#475569' : '#E2E8F0'} strokeWidth={1.3} strokeLinecap="round" />

                                {/* Colorful Mini Sticky-Note Squares with Micro Drop Shadows */}
                                <g filter="url(#prop-shadow)">
                                  {Array.from({ length: stickyCount }).map((_, idx) => (
                                    <rect
                                      key={idx}
                                      x={-14 + idx * 14}
                                      y={idx % 2 === 0 ? -11 : -7}
                                      width={10}
                                      height={10}
                                      rx={1.5}
                                      fill={stickyColors[idx % stickyColors.length]}
                                      stroke="rgba(15,23,42,0.14)"
                                      strokeWidth={0.6}
                                    />
                                  ))}
                                </g>

                                {/* Bottom Aluminum Marker Tray with Colored Markers & Felt Eraser */}
                                <rect
                                  x={-48}
                                  y={12}
                                  width={96}
                                  height={7}
                                  rx={2}
                                  fill={isDark ? '#334155' : '#CBD5E1'}
                                  stroke={isDark ? '#475569' : '#94A3B8'}
                                  strokeWidth={0.7}
                                />
                                <rect x={-36} y={14} width={12} height={2.8} rx={1.2} fill="#0EA5E9" />
                                <rect x={-20} y={14} width={12} height={2.8} rx={1.2} fill="#F43F5E" />
                                <rect x={-4} y={14} width={12} height={2.8} rx={1.2} fill="#10B981" />
                                <rect x={22} y={13.5} width={16} height={4} rx={1} fill={isDark ? '#64748B' : '#475569'} />
                              </g>
                            </g>

                            {/* Upright Compact Global Memo Count Pill */}
                            <g transform={`translate(${cx}, ${item.h - 9})`} filter="url(#pill-shadow)" pointerEvents="none">
                              <rect
                                x={-56}
                                y={-9.5}
                                width={112}
                                height={19}
                                rx={9.5}
                                fill={pal.pillBg}
                                stroke={pal.pillBorder}
                                strokeWidth={0.9}
                              />
                              <circle cx={-44} cy={0} r={2.8} fill="#0EA5E9" />
                              <text
                                x={4}
                                y={3}
                                textAnchor="middle"
                                fill={pal.textPrimary}
                                fontSize={9.5}
                                fontWeight={600}
                              >
                                公告白板 · {globalNoteCount} 条
                              </text>
                            </g>
                          </>
                        );
                      })()}

                      {/* 8. ARCHITECTURAL PARTITION WALL (`partition_wall`) */}
                      {item.type === 'partition_wall' && (() => {
                        const slatSpacing = 14;
                        const slatCount = Math.max(3, Math.floor((item.w - 20) / slatSpacing));
                        const halfW = item.w / 2;
                        const halfH = item.h / 2;
                        return (
                          <g transform={`translate(${cx}, ${cy})`}>
                            <g
                              className="cad-rot-group"
                              style={{ transform: `rotate(${displayRot}deg)` }}
                            >
                              {/* Rotated Build Selection Outline */}
                              {isSelected && (
                                <rect
                                  x={-halfW - 5}
                                  y={-halfH - 5}
                                  width={item.w + 10}
                                  height={item.h + 10}
                                  rx={6}
                                  fill={accent}
                                  fillOpacity={0.1}
                                  stroke={accent}
                                  strokeWidth={1.6}
                                  strokeDasharray="5 3"
                                  pointerEvents="none"
                                />
                              )}

                              <g filter="url(#furniture-shadow)">
                                {/* 45° Cast Floor Shadow Strip beneath Partition */}
                                <rect
                                  x={-halfW + 3}
                                  y={halfH - 2}
                                  width={item.w}
                                  height={11}
                                  rx={3}
                                  fill="#0F172A"
                                  opacity={isDark ? 0.38 : 0.16}
                                />
                                {/* 2.5D Vertical Depth Face (Frosted Glass & Wood Slat Elevation below Top Rim) */}
                                <rect
                                  x={-halfW}
                                  y={-halfH + 4}
                                  width={item.w}
                                  height={item.h + 5}
                                  rx={3.5}
                                  fill={isDark ? '#182233' : '#94A3B8'}
                                  stroke={isDark ? '#475569' : '#64748B'}
                                  strokeWidth={1}
                                />
                                {/* Frosted Glass Vertical Band on Depth Face */}
                                <rect
                                  x={-halfW + 7}
                                  y={halfH - 1}
                                  width={Math.max(8, item.w - 14)}
                                  height={7}
                                  rx={1.5}
                                  fill="url(#zone-glass-elev)"
                                />
                                {/* Top Structural Cap Rim */}
                                <rect
                                  x={-halfW}
                                  y={-halfH - 2}
                                  width={item.w}
                                  height={item.h}
                                  rx={4}
                                  fill={isDark ? '#253347' : '#F1F5F9'}
                                  stroke={isDark ? '#64748B' : '#94A3B8'}
                                  strokeWidth={1.2}
                                />
                                {/* Top Chamfer Specular Rim Highlight */}
                                <line
                                  x1={-halfW + 6}
                                  y1={-halfH - 0.8}
                                  x2={halfW - 6}
                                  y2={-halfH - 0.8}
                                  stroke="#FFFFFF"
                                  strokeOpacity={isDark ? 0.24 : 0.85}
                                  strokeWidth={1}
                                />
                                {/* Translucent Frosted Center Strip */}
                                <rect
                                  x={-halfW + 6}
                                  y={-halfH + 1}
                                  width={Math.max(8, item.w - 12)}
                                  height={Math.max(4, item.h - 6)}
                                  rx={2}
                                  fill={isDark ? 'rgba(56,189,248,0.24)' : 'rgba(224,242,254,0.88)'}
                                />
                                {/* Extruded Warm Architectural Oak Wood Slats (Top + Vertical Depth Face) */}
                                {Array.from({ length: slatCount }).map((_, idx) => {
                                  const sx =
                                    -halfW +
                                    10 +
                                    ((item.w - 20) * (idx + 0.5)) / slatCount;
                                  return (
                                    <g key={idx}>
                                      <rect
                                        x={sx - 2.4}
                                        y={halfH - 2}
                                        width={4.8}
                                        height={8}
                                        rx={1}
                                        fill="url(#oak-front-fascia)"
                                      />
                                      <rect
                                        x={sx - 2.4}
                                        y={-halfH - 1}
                                        width={4.8}
                                        height={item.h - 2}
                                        rx={1.5}
                                        fill={pal.deskOak}
                                        stroke={pal.walnutEdge}
                                        strokeWidth={0.6}
                                      />
                                    </g>
                                  );
                                })}
                                {/* Brushed Aluminum End Posts with 2.5D Height */}
                                <rect
                                  x={-halfW}
                                  y={-halfH - 2}
                                  width={7.5}
                                  height={item.h + 9}
                                  rx={2}
                                  fill={isDark ? '#475569' : '#64748B'}
                                />
                                <rect
                                  x={-halfW + 1}
                                  y={-halfH - 1}
                                  width={5.5}
                                  height={item.h - 1}
                                  rx={1.5}
                                  fill={isDark ? '#64748B' : '#94A3B8'}
                                />
                                <rect
                                  x={halfW - 7.5}
                                  y={-halfH - 2}
                                  width={7.5}
                                  height={item.h + 9}
                                  rx={2}
                                  fill={isDark ? '#475569' : '#64748B'}
                                />
                                <rect
                                  x={halfW - 6.5}
                                  y={-halfH - 1}
                                  width={5.5}
                                  height={item.h - 1}
                                  rx={1.5}
                                  fill={isDark ? '#64748B' : '#94A3B8'}
                                />
                              </g>
                            </g>
                          </g>
                        );
                      })()}

                      {/* 9. AMBIENT FLOOR LAMP (`lamp_floor`) */}
                      {item.type === 'lamp_floor' && (() => {
                        const isLit = item.custom_props?.lit !== false;
                        const fitScale = Math.min(item.w, item.h) / 44;
                        return (
                          <g transform={`translate(${cx}, ${cy})`} filter="url(#furniture-shadow)">
                            <g
                              className="cad-rot-group"
                              style={{ transform: `rotate(${displayRot}deg) scale(${fitScale})` }}
                            >
                              {/* Angled Ground Pole & Shade Cast Shadow */}
                              <line
                                x1={-4}
                                y1={7}
                                x2={12}
                                y2={13}
                                stroke="#0F172A"
                                strokeOpacity={isDark ? 0.42 : 0.18}
                                strokeWidth={2.8}
                                strokeLinecap="round"
                              />
                              <ellipse
                                cx={12}
                                cy={12}
                                rx={11}
                                ry={8.5}
                                fill="#0F172A"
                                opacity={isDark ? 0.34 : 0.14}
                              />

                              {/* 2.5D Weighted Brushed-Brass / Matte-Black Circular Floor Base */}
                              <ellipse cx={-5} cy={7} rx={11.2} ry={10.2} fill="#0F172A" opacity={0.85} />
                              <circle
                                cx={-5}
                                cy={5}
                                r={10.8}
                                fill="url(#brass-base-grad)"
                                stroke={isDark ? '#64748B' : '#92400E'}
                                strokeWidth={1.1}
                              />
                              <circle
                                cx={-5}
                                cy={5}
                                r={7.2}
                                fill={isDark ? '#1E293B' : '#334155'}
                                stroke="#D97706"
                                strokeOpacity={0.55}
                                strokeWidth={0.9}
                              />
                              {/* Minimalist Slender Articulated Brass Arm */}
                              <line
                                x1={-5}
                                y1={5}
                                x2={2}
                                y2={-3}
                                stroke="#F59E0B"
                                strokeWidth={2.5}
                                strokeLinecap="round"
                              />
                              <line
                                x1={-4.5}
                                y1={4.5}
                                x2={1.5}
                                y2={-2.5}
                                stroke="#FEF3C7"
                                strokeOpacity={0.55}
                                strokeWidth={0.9}
                                strokeLinecap="round"
                              />
                              {/* 2.5D Sculpted Translucent Linen Drum Shade (Extruded Outer Wall + Top Rim) */}
                              <ellipse
                                cx={2}
                                cy={1.5}
                                rx={14.2}
                                ry={12.8}
                                fill={isLit ? (isDark ? '#D97706' : '#FDE68A') : isDark ? '#0F172A' : '#94A3B8'}
                                stroke={isLit ? '#B45309' : pal.deskEdge}
                                strokeWidth={1.1}
                              />
                              <circle
                                cx={2}
                                cy={-3}
                                r={14}
                                fill={
                                  isLit
                                    ? isDark
                                      ? '#FEF3C7'
                                      : '#FFFBEB'
                                    : isDark
                                      ? '#1E293B'
                                      : '#CBD5E1'
                                }
                                stroke={isLit ? '#F59E0B' : pal.deskEdge}
                                strokeWidth={isLit ? 2 : 1.3}
                              />
                              {/* Inner Shade Diffuser & Warm Glowing Filament Core */}
                              <circle
                                cx={2}
                                cy={-3}
                                r={8}
                                fill={
                                  isLit
                                    ? '#FDE68A'
                                    : isDark
                                      ? '#334155'
                                      : '#94A3B8'
                                }
                                opacity={isLit ? 0.94 : 0.45}
                              />
                              <circle
                                cx={2}
                                cy={-3}
                                r={3.6}
                                fill={isLit ? '#F59E0B' : '#64748B'}
                              />
                              <circle cx={0.8} cy={-4.2} r={1.2} fill="#FFFFFF" opacity={isLit ? 0.85 : 0.2} />
                              {isLit && (
                                <circle
                                  cx={2}
                                  cy={-3}
                                  r={17.5}
                                  fill="none"
                                  stroke="#FBBF24"
                                  strokeOpacity={0.46}
                                  strokeWidth={1.2}
                                />
                              )}
                            </g>
                          </g>
                        );
                      })()}

                      {/* Build Mode Rotation Tag & Resize Handle */}
                      {isSelected && (
                        <g pointerEvents="none">
                          {rot !== 0 && (
                            <g transform={`translate(${item.w - 18}, -12)`}>
                              <rect x={-16} y={-8} width={32} height={16} rx={8} fill={accent} />
                              <text
                                y={3.2}
                                textAnchor="middle"
                                fill="#FFFFFF"
                                fontSize={9}
                                fontWeight={700}
                                fontFamily="var(--font-mono)"
                              >
                                {rot}°
                              </text>
                            </g>
                          )}
                        </g>
                      )}
                      {blueprintMode === 'build' && (
                        <g
                          className="cad-resize-handle"
                          transform={`translate(${item.w - 14}, ${item.h - 14})`}
                          onPointerDown={(e) => handleResizePointerDown(e, item)}
                        >
                          <rect
                            x={0}
                            y={0}
                            width={14}
                            height={14}
                            rx={3.5}
                            fill={pal.pillBg}
                            stroke={accent}
                            strokeWidth={1.2}
                          />
                          <path d="M 4 10.5 L 10.5 4 M 7.5 10.5 L 10.5 7.5" stroke={accent} strokeWidth={1.2} />
                        </g>
                      )}
                    </g>
                  </g>
                </g>
              </g>
            );
          })}

          {/* ==================== LAYER 4: MODERN OFFICE WORKSTATIONS (`workstation`) ==================== */}
          {workstations.map((ws) => {
            const node = ws.bind_node_id ? nodeMap.get(ws.bind_node_id) : undefined;
            const profile = ws.bind_node_id
              ? getNodeDisplayProfile(ws.bind_node_id, node?.core_payload.essence)
              : null;
            const activePhase = ws.bind_node_id ? activePhaseByNode[ws.bind_node_id] : undefined;
            const st = getWorkstationVisual(node, activePhase, showRawCodes, isDark);
            const rot = normalizeRotation(ws.rotation);
            const displayRot = getDisplayRotation(ws.id, rot);
            const isSelected =
              (blueprintMode === 'build' && selectedComponentId === ws.id) ||
              (blueprintMode === 'run' && selectedNodeId !== null && selectedNodeId === ws.bind_node_id);
            const isActiveDrag =
              drag !== null &&
              (drag.kind === 'move' || drag.kind === 'resize') &&
              drag.compId === ws.id;
            const isLifted =
              drag !== null && drag.kind === 'move' && drag.compId === ws.id && drag.moved;
            const isSpawning = spawningIds.has(ws.id);
            const metricVal = node?.metrics['m_01'] ?? 0;
            const metricPct = Math.max(0, Math.min(100, Math.round(metricVal * 100)));

            const cx = ws.w / 2;
            const cy = ws.h / 2;
            const furnCx = ws.w / 2;
            const furnCy = (ws.h - 26) / 2;
            const furnScale = Math.min(ws.w / 140, (ws.h - 26) / 92, 1.15);
            const pillW = Math.min(ws.w - 4, 152);
            const customDisplayName = ws.bind_node_id
              ? avatarBindings[ws.bind_node_id]?.display_name
              : undefined;
            const displayName = customDisplayName || profile?.shortName || ws.label;
            const hasDedicatedActor = Boolean(
              ws.bind_node_id && actorNodeIdSet.has(ws.bind_node_id),
            );

            const innerFxClass = [
              isLifted ? 'cad-drag-lift' : '',
              isSpawning ? 'cad-spawn-pop' : '',
            ]
              .filter(Boolean)
              .join(' ');

            return (
              <g
                key={ws.id}
                className={`cad-component cad-workstation ${isActiveDrag ? 'is-dragging' : 'cad-glide'}`}
                onPointerDown={(e) => handleComponentPointerDown(e, ws)}
                onDoubleClick={(e) => {
                  e.stopPropagation();
                  onDoubleClickComponent?.(ws);
                }}
                onContextMenu={(e) => {
                  if (!onContextMenuComponent) return;
                  e.preventDefault();
                  e.stopPropagation();
                  onContextMenuComponent(ws, e.clientX, e.clientY);
                }}
                style={{
                  transform: `translate(${ws.x}px, ${ws.y}px)`,
                  cursor: blueprintMode === 'build' ? 'move' : 'pointer',
                }}
              >
                <g transform={`translate(${cx}, ${cy})`}>
                  <g className={innerFxClass}>
                    <g transform={`translate(${-cx}, ${-cy})`}>
                      {/* Selection / Live Active Halo */}
                      {(isSelected || st.pulse) && (
                        <rect
                          x={-4}
                          y={-4}
                          width={ws.w + 8}
                          height={ws.h + 8}
                          rx={12}
                          fill={st.accent}
                          fillOpacity={isSelected ? 0.08 : 0.04}
                          stroke={st.accent}
                          strokeWidth={isSelected ? 2 : 1.4}
                          strokeDasharray={blueprintMode === 'build' && isSelected ? '6 4' : undefined}
                          pointerEvents="none"
                        />
                      )}

                      {/* HERO 2.5D VOLUMETRIC WORKSTATION: Extruded Desk + Standing Curved Monitor + 2.5D Swivel Chair + Tactile Props */}
                      <g transform={`translate(${furnCx}, ${furnCy})`} filter="url(#furniture-shadow)">
                        <g
                          className="cad-rot-group"
                          style={{ transform: `rotate(${displayRot}deg) scale(${furnScale})` }}
                        >
                          {/* Soft 45° Ground Contact AO Shadow beneath Desk & Chair */}
                          <rect
                            x={-46}
                            y={-22}
                            width={96}
                            height={40}
                            rx={8}
                            fill="#0F172A"
                            opacity={isDark ? 0.42 : 0.14}
                          />

                          {/* 2.5D Ergonomic Swivel Office Chair tucked cleanly in front of desk */}
                          <SwivelChair
                            x={0}
                            y={25}
                            rotate={0}
                            scale={0.96}
                            seatColor={st.offboarded ? '#64748B' : pal.chairSeat}
                            backColor={pal.chairBack}
                            frameColor={pal.chairFrame}
                          />

                          {/* Subtle Brushed Steel Desk Legs peeking underneath Extruded Front Edge */}
                          <rect x={-44} y={6} width={5.5} height={8.5} rx={1.5} fill={isDark ? '#334155' : '#64748B'} />
                          <rect x={38.5} y={6} width={5.5} height={8.5} rx={1.5} fill={isDark ? '#334155' : '#64748B'} />

                          {/* 2.5D Extruded Desk Front/Bottom Edge Thickness (9px darker front face) */}
                          <rect
                            x={-48}
                            y={-25}
                            width={96}
                            height={39}
                            rx={6}
                            fill="url(#desk-front-grad)"
                            stroke={isDark ? '#0F172A' : '#9E7853'}
                            strokeWidth={1.1}
                          />

                          {/* Extruded 2.5D Desk Top Surface Slab */}
                          <rect
                            x={-48}
                            y={-34}
                            width={96}
                            height={39}
                            rx={6}
                            fill="url(#desk-top-grad)"
                            stroke={isSelected ? st.accent : pal.deskEdge}
                            strokeWidth={1.5}
                          />
                          {/* Chamfered Top & Left Specular Edge Highlight */}
                          <path
                            d="M -44 -32.6 H 44"
                            stroke="#FFFFFF"
                            strokeOpacity={isDark ? 0.24 : 0.92}
                            strokeWidth={1.2}
                            strokeLinecap="round"
                          />
                          <line
                            x1={-46}
                            y1={4.6}
                            x2={46}
                            y2={4.6}
                            stroke={isDark ? 'rgba(255,255,255,0.14)' : 'rgba(255,255,255,0.72)'}
                            strokeWidth={0.9}
                          />
                          {/* Subtle Front Edge Drawer Seam Accent */}
                          <line
                            x1={-16}
                            y1={9.5}
                            x2={16}
                            y2={9.5}
                            stroke={isDark ? '#475569' : '#FFFFFF'}
                            strokeOpacity={0.35}
                            strokeWidth={1.1}
                            strokeLinecap="round"
                          />

                          {/* Stitched Wool-Felt Desk Mat + Mousepad */}
                          <rect
                            x={-28}
                            y={-12}
                            width={56}
                            height={15}
                            rx={3.5}
                            fill={pal.deskMat}
                            stroke={isDark ? '#334155' : '#CBD5E1'}
                            strokeWidth={0.7}
                          />

                          {/* Ambient Screen Reflection Glow cast onto Desk Surface in front of Monitor */}
                          {!st.offboarded && (
                            <ellipse
                              cx={0}
                              cy={-11}
                              rx={st.busy || st.pulse ? 30 : 22}
                              ry={st.busy || st.pulse ? 11.5 : 8}
                              fill={st.screenGlow !== 'transparent' ? st.screenGlow : st.screenFill}
                              opacity={st.busy || st.pulse ? 0.65 : st.sleeping ? 0.14 : 0.22}
                              filter="url(#soft-glow-blur)"
                              pointerEvents="none"
                            />
                          )}

                          {/* STANDING 2.5D CURVED / DUAL MONITOR (Vertical Elevation + Tilted Glowing Display Face!) */}
                          <g filter="url(#prop-shadow)">
                            {/* Brushed Aluminum Monitor Stand Base & Vertical Neck */}
                            <rect x={-10} y={-27} width={20} height={6} rx={2} fill={isDark ? '#64748B' : '#94A3B8'} />
                            <rect x={-3.5} y={-32} width={7} height={8} rx={1.2} fill={isDark ? '#475569' : '#64748B'} />
                            {/* Angled Dark Back Bezel / Top Housing */}
                            <path
                              d="M -29 -34 Q 0 -38 29 -34 L 27.5 -27.5 Q 0 -31.5 -27.5 -27.5 Z"
                              fill="#0F172A"
                              stroke="#334155"
                              strokeWidth={0.8}
                            />
                            {/* Tilted Standing Front Display Frame (Vertical 2.5D Elevation Face) */}
                            <path
                              d="M -27.5 -29 Q 0 -33 27.5 -29 L 26.2 -17.5 Q 0 -21.2 -26.2 -17.5 Z"
                              fill="#0B111E"
                              stroke="#1E293B"
                              strokeWidth={1}
                            />
                            {/* Glowing Tilted Curved Display Screen Face */}
                            <path
                              d="M -25.2 -27.6 Q 0 -31.3 25.2 -27.6 L 24.3 -19.2 Q 0 -22.7 -24.3 -19.2 Z"
                              fill={st.screenFill}
                              opacity={st.sleeping ? 0.42 : st.offboarded ? 0.25 : 0.94}
                            />
                            {/* Subtle Screen Glass Diagonal Sheen */}
                            <path
                              d="M -18 -29.2 L -8 -29.8 L -13 -20.5 L -21 -19.8 Z"
                              fill="#FFFFFF"
                              opacity={st.offboarded ? 0.08 : 0.26}
                            />

                            {/* Crisp Live Animated Code / Signal Lines on Standing Screen when Busy (lifecycle_state === 3) */}
                            {st.busy ? (
                              <g strokeLinecap="round">
                                <line
                                  x1={-20}
                                  y1={-25.8}
                                  x2={18}
                                  y2={-25.8}
                                  stroke="#FFFFFF"
                                  strokeOpacity={0.9}
                                  strokeWidth={1.35}
                                  strokeDasharray="7 5"
                                  className="monitor-scan-bar"
                                />
                                <line
                                  x1={-17}
                                  y1={-23.2}
                                  x2={21}
                                  y2={-23.2}
                                  stroke="#E0F2FE"
                                  strokeOpacity={0.85}
                                  strokeWidth={1.25}
                                  strokeDasharray="5 6"
                                  className="monitor-scan-bar-alt"
                                />
                                <line
                                  x1={-12}
                                  y1={-20.8}
                                  x2={14}
                                  y2={-20.8}
                                  stroke="#BAE6FD"
                                  strokeOpacity={0.78}
                                  strokeWidth={1.1}
                                  strokeDasharray="4 4"
                                  className="monitor-scan-bar"
                                />
                              </g>
                            ) : !st.offboarded && !st.sleeping ? (
                              /* Static Crisp UI Window Blocks when Ready/Pending */
                              <g opacity={0.48}>
                                <rect x={-19} y={-27.4} width={14} height={4.2} rx={0.9} fill="#FFFFFF" />
                                <rect x={-2} y={-27.8} width={20} height={4.4} rx={0.9} fill="#FFFFFF" opacity={0.7} />
                              </g>
                            ) : null}

                            {/* Tiny Sleep Standby LED */}
                            {st.sleeping && <circle cx={20} cy={-20.5} r={1.8} fill="#A78BFA" />}
                          </g>

                          {/* Tactile Sculpted Mechanical Keyboard with Keycap-Zone Shading & Shadow */}
                          <g filter="url(#prop-shadow)">
                            {/* Keyboard 2.5D Aluminum Case Edge */}
                            <rect
                              x={-18.5}
                              y={-7.2}
                              width={28.5}
                              height={8.2}
                              rx={1.8}
                              fill={isDark ? '#1E293B' : '#94A3B8'}
                            />
                            {/* Keyboard Top Deck */}
                            <rect
                              x={-18.5}
                              y={-8.5}
                              width={28.5}
                              height={7.4}
                              rx={1.6}
                              fill={isDark ? '#334155' : '#E2E8F0'}
                              stroke={isDark ? '#475569' : '#CBD5E1'}
                              strokeWidth={0.5}
                            />
                            {/* Keycap Zones: Esc Accent + Main Alpha Rows + Spacebar + Nav Cluster */}
                            <rect x={-17.2} y={-7.5} width={2.3} height={1.8} rx={0.4} fill={st.accent} />
                            <rect x={-14} y={-7.5} width={16.5} height={1.7} rx={0.4} fill={isDark ? '#64748B' : '#FFFFFF'} opacity={0.85} />
                            <rect x={-17.2} y={-5.1} width={19.7} height={1.7} rx={0.4} fill={isDark ? '#475569' : '#F8FAFC'} opacity={0.9} />
                            <rect x={-12.5} y={-2.8} width={11.5} height={1.4} rx={0.4} fill={isDark ? '#94A3B8' : '#CBD5E1'} />
                            <rect x={3.8} y={-7.5} width={4.8} height={6} rx={0.5} fill={isDark ? '#475569' : '#F1F5F9'} />
                          </g>

                          {/* Sleek Ergonomic Wireless Mouse */}
                          <g filter="url(#prop-shadow)">
                            <rect
                              x={14.8}
                              y={-7.5}
                              width={6}
                              height={8.6}
                              rx={3}
                              fill={isDark ? '#475569' : '#64748B'}
                              stroke={isDark ? '#64748B' : '#94A3B8'}
                              strokeWidth={0.5}
                            />
                            <line x1={17.8} y1={-6.4} x2={17.8} y2={-4.1} stroke={st.accent} strokeWidth={0.9} strokeLinecap="round" />
                          </g>

                          {/* Tiny 2.5D Terracotta Succulent Pot with Visible Height (Top-Left Corner) */}
                          <g transform="translate(-38, -23)" filter="url(#prop-shadow)">
                            {/* Terracotta pot lower curved body */}
                            <path d="M -5 0 A 5 4.2 0 0 0 5 0 L 4 5.2 A 4 2.8 0 0 1 -4 5.2 Z" fill="url(#pot-body-grad)" />
                            <ellipse cx={0} cy={0} rx={5.2} ry={4.2} fill="#F59E0B" stroke="#B45309" strokeWidth={0.7} />
                            <ellipse cx={0} cy={0} rx={3.8} ry={3} fill="#3E2723" />
                            {/* Layered Succulent Rosette */}
                            <circle cx={0} cy={-0.6} r={3.2} fill={pal.leafMid} />
                            <circle cx={-1.5} cy={-1.5} r={1.6} fill={pal.leafLight} />
                            <circle cx={1.6} cy={0.8} r={1.4} fill={pal.leafDark} />
                            <circle cx={0} cy={-0.6} r={1} fill="#BBF7D0" />
                          </g>

                          {/* Mini Articulated Metallic Desk Lamp (Top-Right Corner) */}
                          <g transform="translate(38, -26)" filter="url(#prop-shadow)">
                            <circle cx={0} cy={0} r={4.2} fill={isDark ? '#475569' : '#334155'} stroke="#94A3B8" strokeWidth={0.7} />
                            <line x1={0} y1={0} x2={-6} y2={4.5} stroke="#94A3B8" strokeWidth={1.5} strokeLinecap="round" />
                            <ellipse cx={-7} cy={5.2} rx={3.5} ry={2.4} transform="rotate(-32 -7 5.2)" fill={isDark ? '#CBD5E1' : '#475569'} />
                            {!st.sleeping && !st.offboarded && (
                              <circle cx={-8.5} cy={6.8} r={4} fill="#FDE68A" opacity={isDark ? 0.25 : 0.2} pointerEvents="none" />
                            )}
                          </g>

                          {/* Tiny 2.5D Ceramic Coffee Mug with Handle & Crema (Right Front Corner) */}
                          <g transform="translate(36, -10)" filter="url(#prop-shadow)">
                            {/* Mug handle */}
                            <path d="M 3.5 -1 Q 6.4 -1 6.4 1.2 Q 6.4 3.2 3.5 3" fill="none" stroke="#CBD5E1" strokeWidth={1.2} />
                            {/* Mug cylindrical side wall */}
                            <path d="M -4 0 A 4 3.4 0 0 0 4 0 L 3.8 3.6 A 3.8 2.4 0 0 1 -3.8 3.6 Z" fill="#CBD5E1" />
                            {/* Mug rim & espresso */}
                            <ellipse cx={0} cy={0} rx={4} ry={3.4} fill="#FFFFFF" stroke="#94A3B8" strokeWidth={0.7} />
                            <ellipse cx={0} cy={0} rx={2.5} ry={2.1} fill="#78350F" />
                            <ellipse cx={-0.7} cy={-0.5} rx={0.9} ry={0.6} fill="#FDE68A" opacity={0.7} />
                          </g>

                          {/* Offboarded (6): Packed 2.5D Cardboard Moving Box on Desk */}
                          {st.offboarded && (
                            <g transform="translate(-14, -22)" filter="url(#prop-shadow)">
                              <rect x={0} y={4} width={28} height={22} rx={2} fill="#B0895A" stroke="#785634" strokeWidth={0.9} />
                              <rect
                                x={0}
                                y={0}
                                width={28}
                                height={20}
                                rx={2}
                                fill="#D6B083"
                                stroke="#9A7248"
                                strokeWidth={1.1}
                              />
                              <line x1={0} y1={10} x2={28} y2={10} stroke="#9A7248" strokeWidth={1.2} />
                              <rect x={10} y={1} width={8} height={18} fill="#E7CAA5" opacity={0.75} />
                            </g>
                          )}
                        </g>
                      </g>

                      {/* Floating Sleeping Zzz glyph for unbound pure-hardware sleeping workstations */}
                      {st.sleeping && !hasDedicatedActor && (
                        <text
                          x={ws.w - 26}
                          y={19}
                          fill="#7C3AED"
                          fontSize={10.5}
                          fontWeight={800}
                          fontFamily="var(--font-mono)"
                          className="chibi-zzz-float"
                          pointerEvents="none"
                        >
                          Zzz
                        </text>
                      )}

                      {/* Upright Compact Nameplate Pill (Always Crisp & Readable at Any Rotation!) */}
                      <g
                        transform={`translate(${(ws.w - pillW) / 2}, ${ws.h - 26})`}
                        filter="url(#pill-shadow)"
                        pointerEvents="none"
                      >
                        <rect
                          x={0}
                          y={0}
                          width={pillW}
                          height={24}
                          rx={12}
                          fill={pal.pillBg}
                          stroke={isSelected || st.pulse ? st.accent : pal.pillBorder}
                          strokeWidth={isSelected || st.pulse ? 1.3 : 0.9}
                        />
                        {/* Glowing Status Dot */}
                        <circle cx={11} cy={10.5} r={3.5} fill={st.accent} />
                        {st.pulse && (
                          <circle
                            cx={11}
                            cy={10.5}
                            r={6}
                            fill="none"
                            stroke={st.accent}
                            strokeWidth={1.2}
                            className="radar-pulse-ring"
                          />
                        )}
                        {/* Bound Profile Name */}
                        <text
                          x={19}
                          y={14}
                          fill={pal.textPrimary}
                          fontSize={10.5}
                          fontWeight={700}
                        >
                          {displayName.length > 9 ? `${displayName.slice(0, 9)}…` : displayName}
                        </text>
                        {/* Active Phase / Status Mini Chip */}
                        <g transform={`translate(${pillW - 44}, 3.5)`}>
                          <rect x={0} y={0} width={38} height={14} rx={7} fill={st.chipBg} />
                          <text
                            x={19}
                            y={10}
                            textAnchor="middle"
                            fill={st.accent}
                            fontSize={8.5}
                            fontWeight={700}
                          >
                            {st.chipText.slice(0, 6)}
                          </text>
                        </g>
                        {/* Ultra-Slim m_01 Hairline Bar along Bottom Edge */}
                        <rect
                          x={12}
                          y={20}
                          width={pillW - 24}
                          height={2.2}
                          rx={1.1}
                          fill={isDark ? 'rgba(148,163,184,0.22)' : 'rgba(148,163,184,0.28)'}
                        />
                        <rect
                          x={12}
                          y={20}
                          width={Math.round(((pillW - 24) * metricPct) / 100)}
                          height={2.2}
                          rx={1.1}
                          fill={metricPct < 30 ? '#E11D48' : st.accent}
                        />
                      </g>

                      {/* Build Mode Rotation Badge & Resize Handle */}
                      {blueprintMode === 'build' && isSelected && rot !== 0 && (
                        <g transform={`translate(${ws.w - 18}, -10)`} pointerEvents="none">
                          <rect x={-16} y={-8} width={32} height={16} rx={8} fill={st.accent} />
                          <text
                            y={3.2}
                            textAnchor="middle"
                            fill="#FFFFFF"
                            fontSize={9}
                            fontWeight={700}
                            fontFamily="var(--font-mono)"
                          >
                            {rot}°
                          </text>
                        </g>
                      )}
                      {blueprintMode === 'build' && (
                        <g
                          className="cad-resize-handle"
                          transform={`translate(${ws.w - 14}, ${ws.h - 14})`}
                          onPointerDown={(e) => handleResizePointerDown(e, ws)}
                        >
                          <rect
                            x={0}
                            y={0}
                            width={14}
                            height={14}
                            rx={3.5}
                            fill={pal.pillBg}
                            stroke={st.accent}
                            strokeWidth={1.2}
                          />
                          <path d="M 4 10.5 L 10.5 4 M 7.5 10.5 L 10.5 7.5" stroke={st.accent} strokeWidth={1.2} />
                        </g>
                      )}
                    </g>
                  </g>
                </g>
              </g>
            );
          })}

          {/* ==================== LAYER 4.2: DEDICATED ANIMATED 2-HEAD 3-VIEW DIRECTIONAL ACTORS LAYER ==================== */}
          {desiredActors.length > 0 && (
            <g className="floorplan-actors-layer">
              {(() => {
                const nowMs = performance.now();
                const items = desiredActors
                  .map((spec) => {
                    const anim = actorStatesRef.current.get(spec.nodeId);
                    const isBeingDragged = Boolean(
                      actorDrag?.active && actorDrag.nodeId === spec.nodeId,
                    );
                    const x = isBeingDragged ? actorDrag!.worldX : anim ? anim.x : spec.targetX;
                    const y = isBeingDragged ? actorDrag!.worldY : anim ? anim.y : spec.targetY;
                    const direction: ActorDirection = isBeingDragged
                      ? 'front'
                      : anim
                        ? anim.direction
                        : spec.targetDirection;
                    const isMoving = isBeingDragged ? false : anim ? anim.isMoving : false;
                    const trailDots = isBeingDragged ? [] : anim ? anim.trailDots : [];
                    const travelLabel = anim ? anim.travelLabel : spec.travelLabel;
                    return {
                      spec,
                      x,
                      y,
                      direction,
                      isMoving,
                      trailDots,
                      travelLabel,
                      isBeingDragged,
                    };
                  })
                  .sort((a, b) => {
                    if (a.isBeingDragged !== b.isBeingDragged) return a.isBeingDragged ? 1 : -1;
                    return a.y - b.y;
                  });

                return items.map(
                  ({ spec, x, y, direction, isMoving, trailDots, travelLabel, isBeingDragged }) => {
                    const actorPose: ChibiPose = isMoving ? 'walking' : spec.restPose;
                    const spriteView: AvatarSpriteView = isBeingDragged
                      ? 'front'
                      : direction === 'front'
                        ? 'front'
                        : direction === 'back'
                          ? 'back'
                          : 'side';
                    const flipX = isBeingDragged ? false : direction === 'right';
                    const spriteUrl = spec.isBuiltIn
                      ? getAvatarSpriteViewUrl(spec.presetId, spriteView)
                      : '';
                    const spriteBroken = Boolean(spriteUrl && brokenSpriteUrls.has(spriteUrl));
                    const fallbackFacing: 'left' | 'right' =
                      direction === 'left' ? 'left' : 'right';

                    // Resolve optional Local Sprite-Sheet Animation Pack state slot
                    const boundSpritePack = spec.spritePackId
                      ? (spritePackMap.get(spec.spritePackId) ?? null)
                      : null;
                    const clickReaction = clickReactionMap[spec.nodeId];
                    const isClickReacting = Boolean(
                      !isBeingDragged &&
                        clickReaction &&
                        clickReaction.until > Date.now() &&
                        boundSpritePack?.clips.click &&
                        spriteClipUrls[makeClipUrlKey(boundSpritePack.id, 'click')],
                    );

                    let resolvedPackSlot: SpriteActionSlot = 'idle';
                    if (isBeingDragged) {
                      resolvedPackSlot = 'drag';
                    } else if (isClickReacting) {
                      resolvedPackSlot = 'click';
                    } else if (isMoving) {
                      resolvedPackSlot = 'walking';
                    } else if (spec.locKind === 'coffee') {
                      resolvedPackSlot = 'coffee';
                    } else if (
                      spec.node?.lifecycle_state === 1 &&
                      spec.node?.reason_code === 201
                    ) {
                      resolvedPackSlot = 'exhausted';
                    } else if (spec.node?.lifecycle_state === 4) {
                      resolvedPackSlot = 'blocked';
                    } else if (spec.node?.lifecycle_state === 5) {
                      resolvedPackSlot = 'sleeping';
                    } else if (spec.node?.lifecycle_state === 3 || spec.locKind === 'meeting') {
                      resolvedPackSlot = 'working';
                    } else {
                      resolvedPackSlot = 'idle';
                    }

                    const activePackClip = boundSpritePack
                      ? resolvePackDisplayClip(boundSpritePack, spriteClipUrls, resolvedPackSlot)
                      : null;
                    const packIsOneShot = Boolean(
                      !isBeingDragged && activePackClip && activePackClip.slot === 'click',
                    );
                    const packFlipX = (() => {
                      if (!activePackClip || isBeingDragged) return false;
                      const baseFacing = activePackClip.clip.baseFacing ?? 'left';
                      if (direction === 'right') return baseFacing === 'left';
                      if (direction === 'left') return baseFacing === 'right';
                      return false;
                    })();

                    const isSelectedActor =
                      selectedNodeId === spec.nodeId || selectedComponentId === spec.ws.id;
                    const isSeated =
                      !isBeingDragged &&
                      !isMoving &&
                      (spec.locKind === 'workstation' || spec.locKind === 'meeting');
                    const isSeatedBackView = isSeated && direction === 'back';
                    const isSeatedFrontView = isSeated && direction === 'front';
                    const isSeatedSideView =
                      isSeated && (direction === 'left' || direction === 'right');
                    const seatClipId = `actor-seat-clip-${spec.nodeId.replace(/[^a-zA-Z0-9_-]/g, '_')}`;
                    // Per-orientation seated alignment:
                    // - Back view (0° desk / south meeting chair): lower back tucked behind curved chair backrest (clipY = -2)
                    // - Front view (180° desk / north meeting chair): sit down against the actual desk/table edge so knees tuck under the desk (NO mid-air waist chop!)
                    // - Side view (90°/270°): full side profile tucked gently toward desk, zero leg clip
                    const seatOffsetX = isSeatedSideView ? (direction === 'right' ? 5 : -5) : 0;
                    const seatOffsetY = isSeatedBackView
                      ? 7
                      : isSeatedFrontView
                        ? spec.locKind === 'meeting'
                          ? 12
                          : 17
                        : isSeatedSideView
                          ? 4
                          : 0;
                    const seatClipBottomY = isSeatedBackView
                      ? -2
                      : isSeatedFrontView
                        ? spec.locKind === 'meeting'
                          ? 10
                          : 11.5
                        : null;
                    const useSeatClip = !isBeingDragged && seatClipBottomY !== null;
                    const isMeetingDiscussing =
                      !isBeingDragged &&
                      !isMoving &&
                      spec.locKind === 'meeting' &&
                      (!spec.node ||
                        spec.node.lifecycle_state === 2 ||
                        spec.node.lifecycle_state === 3);
                    const isCoffeeBreak = !isBeingDragged && !isMoving && spec.locKind === 'coffee';
                    const isAwayFromDesk =
                      !isBeingDragged && (isMoving || spec.locKind !== 'workstation');
                    const safeClipId = `actor-standee-clip-${spec.nodeId.replace(/[^a-zA-Z0-9_-]/g, '_')}`;
                    const customBroken = Boolean(
                      spec.customUrl && failedAvatarUrls.has(spec.customUrl),
                    );
                    const statusHaloColor = isBeingDragged
                      ? null
                      : actorPose === 'blocked'
                        ? '#F59E0B'
                        : actorPose === 'working'
                          ? isMeetingDiscussing
                            ? '#10B981'
                            : '#38BDF8'
                          : isSelectedActor
                            ? spec.accent
                            : null;
                    const dragTiltDeg = isBeingDragged
                      ? Math.max(-16, Math.min(16, actorDrag?.velX ?? 0))
                      : 0;
                    const renderY = isBeingDragged ? y - 14 : y;

                    return (
                      <g key={`actor_${spec.nodeId}`} className="floorplan-actor-bundle">
                        {/* Soft fading pastel footstep trail dots while walking between rooms */}
                        {isMoving && trailDots.length > 0 && (
                          <g pointerEvents="none">
                            {trailDots.map((dot, dIdx) => {
                              const age = Math.max(0, Math.min(1, (nowMs - dot.ts) / 560));
                              const opacity = Math.max(0.08, (1 - age) * 0.52);
                              const radius = 3.2 - age * 1.1;
                              return (
                                <circle
                                  key={`dot_${dIdx}_${Math.round(dot.ts)}`}
                                  cx={dot.x}
                                  cy={dot.y}
                                  r={Math.max(1.4, radius)}
                                  fill={spec.accent}
                                  opacity={opacity}
                                />
                              );
                            })}
                          </g>
                        )}

                        {/* Articulated 2-Head Nendoroid 3-View Sprite / Custom Standee Entity */}
                        <g
                          ref={(el) => {
                            if (el) actorDomRefs.current.set(spec.nodeId, el);
                            else actorDomRefs.current.delete(spec.nodeId);
                          }}
                          className={`floorplan-actor-entity ${isMoving ? 'is-walking' : ''} ${
                            isSelectedActor ? 'is-selected' : ''
                          } ${blueprintMode === 'run' && !spacePressed ? 'is-grabbable' : ''} ${
                            isBeingDragged ? 'is-being-dragged' : ''
                          }`.trim()}
                          transform={`translate(${x.toFixed(1)}, ${renderY.toFixed(1)})`}
                          style={{
                            cursor: isBeingDragged
                              ? 'grabbing'
                              : blueprintMode === 'run'
                                ? 'grab'
                                : 'pointer',
                          }}
                          onPointerDown={(e) => {
                            if (e.button !== 0 || spacePressed) return;
                            e.stopPropagation();
                            if (blueprintMode === 'run') {
                              const dragInit: ActorDragState = {
                                nodeId: spec.nodeId,
                                ws: spec.ws,
                                startClientX: e.clientX,
                                startClientY: e.clientY,
                                lastClientX: e.clientX,
                                lastMoveTs: performance.now(),
                                worldX: x,
                                worldY: y,
                                velX: 0,
                                active: false,
                                hoveredKind: null,
                                hoveredZone: null,
                              };
                              actorDragRef.current = dragInit;
                              setActorDrag(dragInit);
                              return;
                            }
                            onSelectComponent(spec.ws);
                            onSelectNode?.(spec.nodeId);
                          }}
                          onDoubleClick={(e) => {
                            e.stopPropagation();
                            onSelectNode?.(spec.nodeId);
                            onDoubleClickComponent?.(spec.ws);
                          }}
                          onContextMenu={(e) => {
                            if (!onContextMenuComponent) return;
                            e.preventDefault();
                            e.stopPropagation();
                            onSelectComponent(spec.ws);
                            onSelectNode?.(spec.nodeId);
                            onContextMenuComponent(spec.ws, e.clientX, e.clientY);
                          }}
                        >
                          {/* Floating floor shadow directly beneath lifted character to convey 3D height */}
                          {isBeingDragged && (
                            <ellipse
                              cx={0}
                              cy={24}
                              rx={14}
                              ry={5}
                              fill="rgba(15, 23, 42, 0.28)"
                              pointerEvents="none"
                            />
                          )}

                          {/* Live status / selection ambient glow under feet */}
                          {statusHaloColor && (
                            <ellipse
                              cx={0}
                              cy={8.5}
                              rx={isMoving ? 15.5 : 20}
                              ry={isMoving ? 5.6 : 7.2}
                              fill={statusHaloColor}
                              opacity={isSelectedActor ? 0.34 : 0.24}
                              filter="url(#soft-glow-blur)"
                              pointerEvents="none"
                            />
                          )}

                          <g
                            style={
                              isBeingDragged
                                ? {
                                    transform: `rotate(${dragTiltDeg.toFixed(1)}deg)`,
                                    transformOrigin: '0px -46px',
                                    transition: 'transform 60ms linear',
                                  }
                                : undefined
                            }
                          >
                            {activePackClip ? (
                              /* Live 12fps Local Sprite-Sheet Animation Pack Entity */
                              <g className="nendoroid-actor-root sprite-pack-actor-root">
                                {/* Transparent SVG hit-test box so pointerdown / pick-up drag never passes through <foreignObject> */}
                                <rect
                                  x={-28}
                                  y={-56}
                                  width={56}
                                  height={68}
                                  fill="transparent"
                                  pointerEvents="all"
                                />
                                {useSeatClip && seatClipBottomY !== null && (
                                  <defs>
                                    <clipPath id={seatClipId}>
                                      <rect
                                        x={-40}
                                        y={-72}
                                        width={80}
                                        height={72 + seatClipBottomY}
                                        rx={isSeatedBackView ? 10 : 0}
                                      />
                                    </clipPath>
                                  </defs>
                                )}
                                {/* Standing ambient floor shadow & halo (hidden when tucked into a chair or lifted) */}
                                {!isSeated && !isBeingDragged && (
                                  <>
                                    <ellipse
                                      cx={0}
                                      cy={8}
                                      rx={18}
                                      ry={6.8}
                                      fill="rgba(15, 23, 42, 0.22)"
                                      pointerEvents="none"
                                    />
                                    <ellipse
                                      cx={0}
                                      cy={8}
                                      rx={20.5}
                                      ry={7.6}
                                      fill={
                                        isDark
                                          ? 'rgba(226, 232, 240, 0.08)'
                                          : 'rgba(255, 255, 255, 0.42)'
                                      }
                                      stroke={statusHaloColor || spec.accent}
                                      strokeWidth={isSelectedActor ? 1.8 : 1.25}
                                      className={`nendoroid-floor-ring ${
                                        isSelectedActor ||
                                        actorPose === 'working' ||
                                        actorPose === 'blocked' ||
                                        packIsOneShot
                                          ? 'is-visible'
                                          : ''
                                      }`.trim()}
                                      pointerEvents="none"
                                    />
                                  </>
                                )}
                                <g clipPath={useSeatClip ? `url(#${seatClipId})` : undefined}>
                                  <g
                                    transform={
                                      seatOffsetX !== 0 || seatOffsetY !== 0
                                        ? `translate(${seatOffsetX}, ${seatOffsetY})`
                                        : undefined
                                    }
                                  >
                                    <foreignObject
                                      x={-36}
                                      y={-62}
                                      width={72}
                                      height={72}
                                      style={{ overflow: 'visible', pointerEvents: 'none' }}
                                    >
                                      <SpriteSheetPlayer
                                        key={
                                          packIsOneShot && clickReaction
                                            ? `click_${clickReaction.token}`
                                            : `${boundSpritePack?.id ?? 'pack'}`
                                        }
                                        src={activePackClip.url}
                                        clip={activePackClip.clip}
                                        width={72}
                                        height={72}
                                        playing
                                        flipX={packFlipX}
                                        useAutoCrop
                                        oneShot={packIsOneShot}
                                        onComplete={
                                          packIsOneShot
                                            ? () => clearActorClickReaction(spec.nodeId)
                                            : undefined
                                        }
                                      />
                                    </foreignObject>
                                  </g>
                                </g>
                                {/* Ergonomic chair backrest hugging the lower back when seated facing away */}
                                {isSeatedBackView && (
                                  <g pointerEvents="none">
                                    <path
                                      d="M -15.5 -6.5 Q 0 -10.5 15.5 -6.5 L 14.2 3.5 Q 0 7.5 -14.2 3.5 Z"
                                      fill={pal.chairBack}
                                      stroke={pal.chairFrame}
                                      strokeWidth={1.15}
                                    />
                                    <path
                                      d="M -12.5 -5.8 Q 0 -9.2 12.5 -5.8"
                                      fill="none"
                                      stroke="#FFFFFF"
                                      strokeOpacity={isDark ? 0.22 : 0.42}
                                      strokeWidth={1.1}
                                      strokeLinecap="round"
                                    />
                                  </g>
                                )}
                              </g>
                            ) : spec.isBuiltIn ? (
                              !spriteBroken ? (
                                /* Crisp 58x58 2-Head Nendoroid 3-View Directional PNG Sprite */
                                <g className="nendoroid-actor-root">
                                  {useSeatClip && seatClipBottomY !== null && (
                                    <defs>
                                      <clipPath id={seatClipId}>
                                        <rect
                                          x={-36}
                                          y={-68}
                                          width={72}
                                          height={68 + seatClipBottomY}
                                          rx={isSeatedBackView ? 10 : 0}
                                        />
                                      </clipPath>
                                    </defs>
                                  )}
                                  {/* Standing ambient floor shadow & halo (hidden when seated inside a chair or lifted) */}
                                  {!isSeated && !isBeingDragged && (
                                    <>
                                      <ellipse
                                        cx={0}
                                        cy={8}
                                        rx={17}
                                        ry={6.5}
                                        fill="rgba(15, 23, 42, 0.22)"
                                        pointerEvents="none"
                                      />
                                      <ellipse
                                        cx={0}
                                        cy={8}
                                        rx={19.5}
                                        ry={7.4}
                                        fill={
                                          isDark
                                            ? 'rgba(226, 232, 240, 0.08)'
                                            : 'rgba(255, 255, 255, 0.42)'
                                        }
                                        stroke={statusHaloColor || spec.accent}
                                        strokeWidth={isSelectedActor ? 1.8 : 1.25}
                                        className={`nendoroid-floor-ring ${
                                          isSelectedActor ||
                                          actorPose === 'working' ||
                                          actorPose === 'blocked'
                                            ? 'is-visible'
                                            : ''
                                        }`.trim()}
                                        pointerEvents="none"
                                      />
                                    </>
                                  )}
                                  {/* CSS motion wrapper (seated smoothly at real chair/desk line; full standing body when walking or lifted!) */}
                                  <g clipPath={useSeatClip ? `url(#${seatClipId})` : undefined}>
                                    <g
                                      transform={
                                        seatOffsetX !== 0 || seatOffsetY !== 0
                                          ? `translate(${seatOffsetX}, ${seatOffsetY})`
                                          : undefined
                                      }
                                    >
                                      <g
                                        className={`nendoroid-sprite-motion pose-${
                                          isBeingDragged ? 'dragging' : actorPose
                                        }`}
                                      >
                                        <g transform={flipX ? 'scale(-1, 1)' : undefined}>
                                          <image
                                            href={spriteUrl}
                                            x={-29}
                                            y={-50}
                                            width={58}
                                            height={58}
                                            preserveAspectRatio="xMidYMax meet"
                                            onError={() => handleSpriteImgError(spriteUrl)}
                                          />
                                        </g>
                                      </g>
                                    </g>
                                  </g>
                                  {/* Curved 3D ergonomic chair backrest hugging lower back when seated facing away */}
                                  {isSeatedBackView && (
                                    <g pointerEvents="none">
                                      <path
                                        d="M -15.5 -6.5 Q 0 -10.5 15.5 -6.5 L 14.2 3.5 Q 0 7.5 -14.2 3.5 Z"
                                        fill={pal.chairBack}
                                        stroke={pal.chairFrame}
                                        strokeWidth={1.15}
                                      />
                                      <path
                                        d="M -12.5 -5.8 Q 0 -9.2 12.5 -5.8"
                                        fill="none"
                                        stroke="#FFFFFF"
                                        strokeOpacity={isDark ? 0.22 : 0.42}
                                        strokeWidth={1.1}
                                        strokeLinecap="round"
                                      />
                                    </g>
                                  )}
                                </g>
                              ) : (
                                /* Automatic vector fallback if PNG fails to load */
                                <g transform="translate(0, 8) scale(0.39) translate(-60, -124)">
                                  <VinylChibiAvatar
                                    asSvgGroup={true}
                                    presetId={spec.presetId}
                                    pose={actorPose}
                                    facing={fallbackFacing}
                                    showBase={!isBeingDragged}
                                    uid={`fp_${spec.nodeId}`}
                                  />
                                </g>
                              )
                            ) : (
                              /* Matching 2.5D Matte-Acrylic Collectible Standee Token for custom uploaded images */
                              <g
                                className={`vinyl-actor-root pose-${
                                  isBeingDragged ? 'dragging' : actorPose
                                }`}
                              >
                                <defs>
                                  <clipPath id={safeClipId}>
                                    <circle cx={0} cy={-14} r={16.5} />
                                  </clipPath>
                                </defs>
                                {/* Cast shadow + frosted acrylic pedestal base */}
                                {!isBeingDragged && (
                                  <>
                                    <ellipse
                                      cx={0}
                                      cy={10.5}
                                      rx={15}
                                      ry={4.2}
                                      fill="#0F172A"
                                      opacity={0.22}
                                    />
                                    <ellipse
                                      cx={0}
                                      cy={8.2}
                                      rx={13.5}
                                      ry={4}
                                      fill={
                                        isDark
                                          ? 'rgba(226,232,240,0.22)'
                                          : 'rgba(255,255,255,0.88)'
                                      }
                                      stroke={spec.accent}
                                      strokeOpacity={0.55}
                                      strokeWidth={1.2}
                                    />
                                  </>
                                )}
                                <g className="vinyl-body-bob" style={{ transformOrigin: '0px 6px' }}>
                                  {/* Acrylic standee peg */}
                                  <rect
                                    x={-4}
                                    y={1.5}
                                    width={8}
                                    height={7}
                                    rx={2}
                                    fill={isDark ? '#CBD5E1' : '#E2E8F0'}
                                    stroke="#2B3445"
                                    strokeWidth={1}
                                  />
                                  {/* Frosted circular collectible token rim */}
                                  <circle
                                    cx={0}
                                    cy={-14}
                                    r={18.2}
                                    fill={isDark ? '#1E293B' : '#FFFFFF'}
                                    stroke={spec.accent}
                                    strokeWidth={2.2}
                                    filter="url(#prop-shadow)"
                                  />
                                  {spec.model3dId ? (
                                    <g>
                                      <text
                                        x={0}
                                        y={-15.5}
                                        textAnchor="middle"
                                        fontSize={12}
                                      >
                                        🧊
                                      </text>
                                      <text
                                        x={0}
                                        y={-3.5}
                                        textAnchor="middle"
                                        fill={spec.accent}
                                        fontSize={9}
                                        fontWeight={800}
                                        fontFamily="var(--font-mono)"
                                      >
                                        3D
                                      </text>
                                    </g>
                                  ) : spec.customUrl && !customBroken ? (
                                    <image
                                      href={spec.customUrl}
                                      x={-17}
                                      y={-31}
                                      width={34}
                                      height={34}
                                      preserveAspectRatio="xMidYMid slice"
                                      clipPath={`url(#${safeClipId})`}
                                      onError={() => handleAvatarImgError(spec.customUrl)}
                                    />
                                  ) : (
                                    <text
                                      x={0}
                                      y={-10}
                                      textAnchor="middle"
                                      fill={spec.accent}
                                      fontSize={12}
                                      fontWeight={800}
                                      fontFamily="var(--font-mono)"
                                    >
                                      {spec.monogram.slice(0, 2).toUpperCase()}
                                    </text>
                                  )}
                                  <circle
                                    cx={0}
                                    cy={-14}
                                    r={17.2}
                                    fill="none"
                                    stroke="#FFFFFF"
                                    strokeOpacity={0.55}
                                    strokeWidth={1}
                                  />
                                </g>
                              </g>
                            )}
                          </g>

                          {/* Glowing Drop-Target Pill while Lifted in Mid-Air */}
                          {isBeingDragged && actorDrag?.hoveredLabel && (
                            <g
                              transform="translate(0, -64)"
                              filter="url(#pill-shadow)"
                              pointerEvents="none"
                            >
                              <g className="actor-drag-badge">
                                {(() => {
                                  const badgeStroke =
                                    actorDrag.hoveredKind === 'meeting'
                                      ? '#10B981'
                                      : actorDrag.hoveredKind === 'coffee'
                                        ? '#F59E0B'
                                        : '#0EA5E9';
                                  const badgeBg =
                                    actorDrag.hoveredKind === 'meeting'
                                      ? isDark
                                        ? 'rgba(6, 78, 59, 0.95)'
                                        : 'rgba(236, 253, 245, 0.98)'
                                      : actorDrag.hoveredKind === 'coffee'
                                        ? isDark
                                          ? 'rgba(120, 53, 15, 0.95)'
                                          : 'rgba(255, 251, 235, 0.98)'
                                        : isDark
                                          ? 'rgba(12, 74, 110, 0.95)'
                                          : 'rgba(240, 249, 255, 0.98)';
                                  const badgeText =
                                    actorDrag.hoveredKind === 'meeting'
                                      ? isDark
                                        ? '#A7F3D0'
                                        : '#047857'
                                      : actorDrag.hoveredKind === 'coffee'
                                        ? isDark
                                          ? '#FDE68A'
                                          : '#B45309'
                                        : isDark
                                          ? '#BAE6FD'
                                          : '#0369A1';
                                  const pillWidth = Math.max(
                                    86,
                                    actorDrag.hoveredLabel.length * 10.5 + 26,
                                  );
                                  return (
                                    <>
                                      <rect
                                        x={-pillWidth / 2}
                                        y={-10}
                                        width={pillWidth}
                                        height={20}
                                        rx={10}
                                        fill={badgeBg}
                                        stroke={badgeStroke}
                                        strokeWidth={1.35}
                                      />
                                      <circle
                                        cx={-pillWidth / 2 + 10}
                                        cy={0}
                                        r={2.8}
                                        fill={badgeStroke}
                                      />
                                      <text
                                        x={5}
                                        y={3.2}
                                        textAnchor="middle"
                                        fill={badgeText}
                                        fontSize={9}
                                        fontWeight={700}
                                      >
                                        {actorDrag.hoveredLabel}
                                      </text>
                                    </>
                                  );
                                })()}
                              </g>
                            </g>
                          )}

                          {/* Floating Destination Capsule while Walking */}
                          {isMoving && (
                            <g
                              transform="translate(0, -56)"
                              filter="url(#pill-shadow)"
                              pointerEvents="none"
                            >
                              <rect
                                x={-34}
                                y={-9.5}
                                width={68}
                                height={18}
                                rx={9}
                                fill={isDark ? 'rgba(15, 23, 42, 0.92)' : 'rgba(255, 255, 255, 0.96)'}
                                stroke={spec.accent}
                                strokeWidth={1.1}
                              />
                              <circle cx={-25} cy={-0.5} r={2.5} fill={spec.accent} />
                              <text
                                x={4}
                                y={2.8}
                                textAnchor="middle"
                                fill={pal.textPrimary}
                                fontSize={8.5}
                                fontWeight={700}
                              >
                                {travelLabel.slice(0, 6)}
                              </text>
                            </g>
                          )}

                          {/* Soft Pulsing Speech Badge when Discussing around Meeting Table */}
                          {isMeetingDiscussing && (
                            <g
                              transform="translate(0, -56)"
                              filter="url(#pill-shadow)"
                              pointerEvents="none"
                            >
                              <g className="actor-meeting-badge">
                                <rect
                                  x={-26}
                                  y={-9}
                                  width={52}
                                  height={17}
                                  rx={8.5}
                                  fill={isDark ? 'rgba(6, 78, 59, 0.92)' : 'rgba(236, 253, 245, 0.96)'}
                                  stroke="#10B981"
                                  strokeWidth={1.1}
                                />
                                <circle cx={-17} cy={-0.5} r={2.4} fill="#10B981" />
                                <text
                                  x={4}
                                  y={2.6}
                                  textAnchor="middle"
                                  fill={isDark ? '#A7F3D0' : '#047857'}
                                  fontSize={8.5}
                                  fontWeight={700}
                                >
                                  讨论中
                                </text>
                              </g>
                            </g>
                          )}

                          {/* Cozy Coffee Break Badge at Tea/Coffee Area */}
                          {isCoffeeBreak && (
                            <g
                              transform="translate(0, -56)"
                              filter="url(#pill-shadow)"
                              pointerEvents="none"
                            >
                              <rect
                                x={-25}
                                y={-9}
                                width={50}
                                height={17}
                                rx={8.5}
                                fill={isDark ? 'rgba(120, 53, 15, 0.92)' : 'rgba(255, 251, 235, 0.96)'}
                                stroke="#F59E0B"
                                strokeWidth={1.1}
                              />
                              <text
                                x={0}
                                y={2.6}
                                textAnchor="middle"
                                fill={isDark ? '#FDE68A' : '#B45309'}
                                fontSize={8.5}
                                fontWeight={700}
                              >
                                ☕ 小憩
                              </text>
                            </g>
                          )}

                          {/* Floating Zzz when Sleeping */}
                          {!isBeingDragged && !isMoving && actorPose === 'sleeping' && (
                            <text
                              x={18}
                              y={-42}
                              fill="#7C3AED"
                              fontSize={10.5}
                              fontWeight={800}
                              fontFamily="var(--font-mono)"
                              className="chibi-zzz-float"
                              pointerEvents="none"
                            >
                              Zzz
                            </text>
                          )}

                          {/* Compact Floating Name Tag when away from Workstation (Meeting / Coffee / Walking) */}
                          {isAwayFromDesk && (
                            <g
                              transform="translate(0, 21)"
                              filter="url(#pill-shadow)"
                              pointerEvents="none"
                            >
                              <rect
                                x={-30}
                                y={-7.5}
                                width={60}
                                height={15}
                                rx={7.5}
                                fill={pal.pillBg}
                                stroke={isSelectedActor ? spec.accent : pal.pillBorder}
                                strokeWidth={0.9}
                              />
                              <text
                                x={0}
                                y={2.8}
                                textAnchor="middle"
                                fill={pal.textPrimary}
                                fontSize={8}
                                fontWeight={700}
                              >
                                {spec.displayName.length > 7
                                  ? `${spec.displayName.slice(0, 7)}…`
                                  : spec.displayName}
                              </text>
                            </g>
                          )}
                        </g>
                      </g>
                    );
                  },
                );
              })()}
            </g>
          )}

          {/* ==================== LAYER 4.5: OUTER-WALL & CORNER EXPANSION HANDLES (BUILD MODE) ==================== */}
          {blueprintMode === 'build' && (() => {
            const isShellDragging = drag?.kind === 'shell_resize';
            const activeEdge = isShellDragging ? drag.edge : null;
            const leftX = activeShell.x - 12;
            const rightX = activeShell.x + activeShell.w + 12;
            const topY = activeShell.y - 12;
            const bottomY = activeShell.y + activeShell.h + 12;
            const midX = activeShell.x + activeShell.w / 2;
            const midY = activeShell.y + activeShell.h / 2;
            const skyFill = isDark ? '#0284C7' : '#0284C7';
            const skyStroke = isDark ? '#7DD3FC' : '#38BDF8';

            const edgePills: Array<{
              edge: 'n' | 's' | 'e' | 'w';
              cx: number;
              cy: number;
              horiz: boolean;
              cursor: string;
            }> = [
              { edge: 'n', cx: midX, cy: topY, horiz: true, cursor: 'ns-resize' },
              { edge: 's', cx: midX, cy: bottomY, horiz: true, cursor: 'ns-resize' },
              { edge: 'w', cx: leftX, cy: midY, horiz: false, cursor: 'ew-resize' },
              { edge: 'e', cx: rightX, cy: midY, horiz: false, cursor: 'ew-resize' },
            ];

            const cornerHandles: Array<{
              edge: 'nw' | 'ne' | 'sw' | 'se';
              cx: number;
              cy: number;
              cursor: string;
            }> = [
              { edge: 'nw', cx: leftX, cy: topY, cursor: 'nwse-resize' },
              { edge: 'ne', cx: rightX, cy: topY, cursor: 'nesw-resize' },
              { edge: 'sw', cx: leftX, cy: bottomY, cursor: 'nesw-resize' },
              { edge: 'se', cx: rightX, cy: bottomY, cursor: 'nwse-resize' },
            ];

            // Compute floating CAD dimension pill anchor near the actively dragged edge/corner
            const readoutPos = activeEdge
              ? {
                  x: activeEdge.includes('e')
                    ? rightX + (activeEdge === 'e' ? 98 * handleScale : 0)
                    : activeEdge.includes('w')
                      ? leftX - (activeEdge === 'w' ? 98 * handleScale : 0)
                      : midX,
                  y: activeEdge.includes('n')
                    ? topY - 30 * handleScale
                    : activeEdge.includes('s')
                      ? bottomY + 34 * handleScale
                      : midY,
                }
              : null;

            const readoutText = `${activeShell.w} × ${activeShell.h} · ${Math.round(activeShell.w / 40)}×${Math.round(activeShell.h / 40)} 格`;

            return (
              <g className="studio-shell-handles">
                {/* Soft cyan expansion preview outline & ghost original shell during active outer-wall drag */}
                {isShellDragging && (
                  <g pointerEvents="none">
                    <rect
                      x={drag.origShell.x - 12}
                      y={drag.origShell.y - 12}
                      width={drag.origShell.w + 24}
                      height={drag.origShell.h + 24}
                      rx={6}
                      fill="none"
                      stroke={skyStroke}
                      strokeOpacity={0.38}
                      strokeWidth={1.4 * handleScale}
                      strokeDasharray={`${5 * handleScale} ${5 * handleScale}`}
                    />
                    <rect
                      x={leftX - 3}
                      y={topY - 3}
                      width={activeShell.w + 30}
                      height={activeShell.h + 30}
                      rx={9}
                      fill="rgba(56, 189, 248, 0.05)"
                      stroke="#38BDF8"
                      strokeWidth={2.2 * handleScale}
                      strokeDasharray={`${9 * handleScale} ${5 * handleScale}`}
                    />
                  </g>
                )}

                {/* 4 Midpoint Outer-Wall Drag Pills (N / S / E / W) */}
                {edgePills.map((item) => {
                  const isActive = activeEdge === item.edge;
                  const pillW = item.horiz ? 54 : 13;
                  const pillH = item.horiz ? 13 : 54;
                  return (
                    <g
                      key={item.edge}
                      className={`shell-expand-handle ${isActive ? 'active' : ''}`}
                      transform={`translate(${item.cx}, ${item.cy}) scale(${handleScale})`}
                      style={{ cursor: item.cursor }}
                      onPointerDown={(e) => handleShellResizePointerDown(e, item.edge)}
                    >
                      {/* Generous invisible hit area */}
                      <rect
                        x={-(pillW / 2) - 8}
                        y={-(pillH / 2) - 8}
                        width={pillW + 16}
                        height={pillH + 16}
                        fill="transparent"
                      />
                      {/* Tactile sky-blue architectural pill */}
                      <rect
                        x={-pillW / 2}
                        y={-pillH / 2}
                        width={pillW}
                        height={pillH}
                        rx={6.5}
                        fill={isActive ? '#38BDF8' : skyFill}
                        stroke={isActive ? '#E0F2FE' : skyStroke}
                        strokeWidth={1.5}
                        filter="url(#pill-shadow)"
                      />
                      {/* Center tactile grip lines */}
                      {item.horiz ? (
                        <g stroke="#FFFFFF" strokeWidth={1.5} strokeLinecap="round" opacity={0.92}>
                          <line x1={-10} y1={-2} x2={10} y2={-2} />
                          <line x1={-10} y1={2} x2={10} y2={2} />
                        </g>
                      ) : (
                        <g stroke="#FFFFFF" strokeWidth={1.5} strokeLinecap="round" opacity={0.92}>
                          <line x1={-2} y1={-10} x2={-2} y2={10} />
                          <line x1={2} y1={-10} x2={2} y2={10} />
                        </g>
                      )}
                    </g>
                  );
                })}

                {/* 4 Corner Outer-Wall Expansion Handles (NW / NE / SW / SE) */}
                {cornerHandles.map((corner) => {
                  const isActive = activeEdge === corner.edge;
                  return (
                    <g
                      key={corner.edge}
                      className={`shell-expand-handle ${isActive ? 'active' : ''}`}
                      transform={`translate(${corner.cx}, ${corner.cy}) scale(${handleScale})`}
                      style={{ cursor: corner.cursor }}
                      onPointerDown={(e) => handleShellResizePointerDown(e, corner.edge)}
                    >
                      <rect x={-16} y={-16} width={32} height={32} fill="transparent" />
                      <rect
                        x={-8}
                        y={-8}
                        width={16}
                        height={16}
                        rx={5}
                        fill={isActive ? '#38BDF8' : pal.pillBg}
                        stroke={isActive ? '#E0F2FE' : '#0284C7'}
                        strokeWidth={2}
                        filter="url(#pill-shadow)"
                      />
                      <circle
                        r={3}
                        fill={isActive ? '#FFFFFF' : '#38BDF8'}
                      />
                    </g>
                  );
                })}

                {/* Live Floating CAD Dimension Readout Pill during active outer-wall drag */}
                {isShellDragging && readoutPos && (
                  <g
                    transform={`translate(${readoutPos.x}, ${readoutPos.y}) scale(${handleScale})`}
                    pointerEvents="none"
                    filter="url(#pill-shadow)"
                  >
                    <rect
                      x={-86}
                      y={-14}
                      width={172}
                      height={28}
                      rx={14}
                      fill={isDark ? 'rgba(2, 132, 199, 0.96)' : '#0284C7'}
                      stroke="#7DD3FC"
                      strokeWidth={1.4}
                    />
                    <text
                      x={0}
                      y={4}
                      textAnchor="middle"
                      fill="#FFFFFF"
                      fontFamily="var(--font-mono)"
                      fontSize={11}
                      fontWeight={700}
                    >
                      {readoutText}
                    </text>
                  </g>
                )}
              </g>
            );
          })()}

          {/* ==================== LAYER 5: SIMS-3 PLACEMENT & INTERACTION RIPPLES ==================== */}
          {ripples.length > 0 && (
            <g pointerEvents="none">
              {ripples.map((rip) => (
                <g key={rip.id} transform={`translate(${rip.x}, ${rip.y})`}>
                  <circle
                    r={rip.r}
                    fill={rip.color}
                    fillOpacity={0.14}
                    stroke={rip.color}
                    strokeWidth={2.4}
                    className="placement-ripple-ring"
                  />
                  <circle
                    r={rip.r * 0.62}
                    fill="none"
                    stroke={rip.color}
                    strokeWidth={1.4}
                    className="placement-ripple-ring inner"
                  />
                </g>
              ))}
            </g>
          )}

          {/* ==================== LAYER 5.5: SMART FIGMA-STYLE ALIGNMENT SNAP GUIDES ==================== */}
          {alignGuides.length > 0 && (
            <g className="alignment-guides-layer" pointerEvents="none">
              {alignGuides.map((g, idx) => {
                const strokeColor =
                  g.kind === 'center'
                    ? isDark
                      ? '#F472B6'
                      : '#EC4899'
                    : isDark
                      ? '#38BDF8'
                      : '#0284C7';
                const invScale = 1 / Math.max(0.35, viewport.zoom);
                return g.orientation === 'v' ? (
                  <g key={`vg_${idx}`}>
                    <line
                      x1={g.coord}
                      y1={g.from}
                      x2={g.coord}
                      y2={g.to}
                      stroke={strokeColor}
                      strokeWidth={1.25 * invScale}
                      strokeDasharray={`${5 * invScale} ${3.5 * invScale}`}
                      opacity={0.92}
                    />
                    <circle cx={g.coord} cy={g.from} r={2.5 * invScale} fill={strokeColor} />
                    <circle cx={g.coord} cy={g.to} r={2.5 * invScale} fill={strokeColor} />
                  </g>
                ) : (
                  <g key={`hg_${idx}`}>
                    <line
                      x1={g.from}
                      y1={g.coord}
                      x2={g.to}
                      y2={g.coord}
                      stroke={strokeColor}
                      strokeWidth={1.25 * invScale}
                      strokeDasharray={`${5 * invScale} ${3.5 * invScale}`}
                      opacity={0.92}
                    />
                    <circle cx={g.from} cy={g.coord} r={2.5 * invScale} fill={strokeColor} />
                    <circle cx={g.to} cy={g.coord} r={2.5 * invScale} fill={strokeColor} />
                  </g>
                );
              })}
            </g>
          )}

          {/* ==================== LAYER 6: RUN <-> BUILD MODE TRANSITION SCANLINE SWEEP ==================== */}
          {isModeSweeping && (
            <g key={modeSweepKey} clipPath="url(#studio-shell-clip)" pointerEvents="none">
              <rect
                x={activeShell.x}
                y={activeShell.y - 120}
                width={activeShell.w}
                height={120}
                fill="url(#mode-sweep-grad)"
                className="mode-sweep-bar"
                style={{ '--sweep-distance': `${activeShell.h + 140}px` } as React.CSSProperties}
              />
            </g>
          )}
        </g>
      </svg>

      {/* FLOATING QUICK-ACTION MINI-TOOLBAR ABOVE SELECTED COMPONENT (BUILD MODE) */}
      {blueprintMode === 'build' && !drag && (() => {
        const selectedComp = selectedComponentId
          ? resolvedComponents.find((c) => c.id === selectedComponentId)
          : null;
        if (!selectedComp) return null;
        const vw = typeof window !== 'undefined' ? window.innerWidth : 1440;
        const vh = typeof window !== 'undefined' ? window.innerHeight : 900;
        const rawLeft = (selectedComp.x + selectedComp.w / 2) * viewport.zoom + viewport.tx;
        const rawTop = selectedComp.y * viewport.zoom + viewport.ty - 14;
        const clampedLeft = Math.max(136, Math.min(vw - 136, rawLeft));
        const clampedTop = Math.max(66, Math.min(vh - 134, rawTop));
        const isRotatable = getCatalogItem(selectedComp.type).rotatable;

        return (
          <div
            className="floating-comp-toolbar glass-pill"
            style={{
              left: `${Math.round(clampedLeft)}px`,
              top: `${Math.round(clampedTop)}px`,
            }}
            onPointerDown={(e) => e.stopPropagation()}
            onDoubleClick={(e) => e.stopPropagation()}
            onContextMenu={(e) => e.stopPropagation()}
          >
            {isRotatable && onRotateComponent && (
              <button
                type="button"
                className="float-tb-btn"
                onClick={() => onRotateComponent(selectedComp.id)}
                title="顺时针旋转 90° (快捷键 R)"
              >
                <span className="float-tb-glyph">↻</span>
                <span>旋转</span>
              </button>
            )}
            {onDuplicateComponent && (
              <button
                type="button"
                className="float-tb-btn"
                onClick={() => onDuplicateComponent(selectedComp.id)}
                title="复制组件"
              >
                <span className="float-tb-glyph">⧉</span>
                <span>复制</span>
              </button>
            )}
            {onInspectComponent && (
              <button
                type="button"
                className="float-tb-btn"
                onClick={() => onInspectComponent(selectedComp)}
                title="打开属性检查器 (或双击组件)"
              >
                <span className="float-tb-glyph">⚙</span>
                <span>属性</span>
              </button>
            )}
            {onDeleteComponent && (
              <button
                type="button"
                className="float-tb-btn danger"
                onClick={() => onDeleteComponent(selectedComp.id)}
                title="删除组件 (Delete / Backspace)"
              >
                <span className="float-tb-glyph">✕</span>
                <span>删除</span>
              </button>
            )}
          </div>
        );
      })()}
    </div>
  );
}
