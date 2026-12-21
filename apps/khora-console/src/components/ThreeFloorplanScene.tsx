import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import * as THREE from 'three';
import { Copy, RotateCw, Settings, Trash2 } from 'lucide-react';
import type {
  BlueprintFloorplanProps,
  EmployeeLocationKind,
  EmployeeLocationTarget,
} from './BlueprintFloorplan';
import {
  LIFECYCLE_DICT,
  PHASE_CODE_DICT,
  getNodeDisplayProfile,
  lookupEntry,
} from '../dictionary';
import { resolveAvatarSelection } from '../avatarPresets';
import {
  type SpriteActionPack,
  type SpriteActionSlot,
  makeClipUrlKey,
  resolvePackDisplayClip,
} from '../spritePacks';
import { getChibiPoseForNodeState } from './AvatarPicker';
import { buildFloorplanNavGrid, findFloorplanPath } from '../floorplanPathfinding';
import {
  MIN_SHELL_H,
  MIN_SHELL_W,
  SHELL_SNAP_UNIT,
  type FloorplanComponent,
  type FloorplanDocument,
  clampShellEntranceX,
  findContainingRoomZone,
  getCatalogItem,
  normalizeRotation,
  snapToGrid,
} from '../floorplanSchema';
import {
  WORLD_SCALE,
  type MonitorScreenState,
  buildFurnishingGroup,
  buildRoomZoneGroup,
  buildStudioShellGroup,
  buildWorkstationGroup,
  disposeObject3D,
} from '../three/studioModels';
import { StudioSpriteActor, type StudioActorVisualInput } from '../three/studioSpriteActor';
import type { GlbModelMeta } from '../three/glbModelStore';
import type { NodeMeta, PhaseCode, Space } from '../types';

export type CameraPresetKind =
  | '3d'
  | 'top'
  | 'fit'
  | 'orbit_left'
  | 'orbit_right'
  | 'zoom_in'
  | 'zoom_out'
  | 'zoom_reset';

export interface CameraPresetSignal {
  preset: CameraPresetKind;
  token: number;
}

export interface ThreeFloorplanSceneProps extends BlueprintFloorplanProps {
  cameraPresetSignal?: CameraPresetSignal | null;
  onCameraZoomPctChange?: (pct: number) => void;
}

interface Point2D {
  x: number;
  y: number;
}

interface DesiredActorSpec {
  nodeId: string;
  ws: FloorplanComponent;
  node?: NodeMeta;
  displayName: string;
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
  targetFacingRad: number;
  restPose: StudioActorVisualInput['pose'];
}

interface ActorWalkState {
  nodeId: string;
  x: number;
  y: number;
  targetX: number;
  targetY: number;
  facingRad: number;
  targetFacingRad: number;
  isMoving: boolean;
  waypoints: Point2D[];
  cumLengths: number[];
  totalLen: number;
  startTime: number;
  duration: number;
  travelLabel: string;
}

interface ActorDragInfo {
  nodeId: string;
  ws: FloorplanComponent;
  startClientX: number;
  startClientY: number;
  lastClientX: number;
  lastMoveTs: number;
  worldX: number;
  worldY: number;
  velX: number;
  active: boolean;
  hoveredKind: EmployeeLocationKind | null;
  hoveredZone: FloorplanComponent | null;
  hoveredCompId?: string;
  hoveredLabel?: string;
}

interface CameraSpherical {
  targetX: number;
  targetZ: number;
  azimuth: number;
  polar: number;
  distance: number;
}

type ShellEdge = 'n' | 's' | 'e' | 'w';

type PointerAction =
  | {
      kind: 'pan';
      startClientX: number;
      startClientY: number;
      lastGround: THREE.Vector3;
      moved: boolean;
      clickedComp: FloorplanComponent | null;
    }
  | {
      kind: 'orbit';
      button: number;
      startClientX: number;
      startClientY: number;
      startAzimuth: number;
      startPolar: number;
      moved: boolean;
    }
  | {
      kind: 'comp_move';
      comp: FloorplanComponent;
      startClientX: number;
      startClientY: number;
      grabOffsetX: number; // px
      grabOffsetY: number; // px
      prevZone: FloorplanComponent | null;
      moved: boolean;
      lastX: number;
      lastY: number;
    }
  | {
      kind: 'shell_resize';
      edge: ShellEdge;
      startClientX: number;
      startClientY: number;
      startGroundX: number; // px
      startGroundY: number; // px
      origShell: FloorplanDocument['shell'];
      moved: boolean;
      lastShell: FloorplanDocument['shell'];
    }
  | {
      kind: 'actor_drag';
      info: ActorDragInfo;
    };

interface AnimatedFlowEntry {
  curve: THREE.QuadraticBezierCurve3;
  orb: THREE.Mesh;
  isFiring: boolean;
}

const DEFAULT_HERO_AZIMUTH = -0.08;
const DEFAULT_HERO_POLAR = 0.94; // ~54 deg from vertical (~36 deg low Marvis architectural elevation)
const DEFAULT_HERO_DIST_FACTOR = 0.94;
const MIN_POLAR = 0.08;
const MAX_POLAR = 1.18;
const MIN_DISTANCE = 5.5;
const MAX_DISTANCE = 54;
const CAMERA_FOV = 36;
const GROUND_PLANE = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);

function smoothWalkProgress(rawT: number): number {
  const t = Math.max(0, Math.min(1, rawT));
  const ramp = 0.12;
  const cruise = 1 - ramp;
  if (t < ramp) return (t * t) / (2 * ramp * (1 - ramp));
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
  if (waypoints.length === 1) return { x: waypoints[0].x, y: waypoints[0].y, segDx: 0, segDy: 0 };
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

function computeFitDistance(
  shell: FloorplanDocument['shell'],
  aspect: number,
  polar: number,
): number {
  const sw = shell.w * WORLD_SCALE;
  const sd = shell.h * WORLD_SCALE;
  const vFovRad = (CAMERA_FOV * Math.PI) / 180;
  const tanHalfV = Math.tan(vFovRad / 2);
  const tanHalfH = tanHalfV * Math.max(0.75, aspect);

  // Project studio footprint cleanly into camera vertical & horizontal spans with generous margin
  const apparentDepth = sd * Math.cos(polar) + 2.6 * Math.sin(polar);
  const distForW = (sw * 0.56) / tanHalfH;
  const distForH = (apparentDepth * 0.62) / tanHalfV;
  const base = Math.max(distForW, distForH, 16);
  return Math.max(MIN_DISTANCE + 4, Math.min(MAX_DISTANCE - 4, base));
}

function resolveWorkstationStatusMeta(
  node: NodeMeta | undefined,
  phase: PhaseCode | undefined,
  showRawCodes: boolean,
): {
  screenState: MonitorScreenState;
  chipText: string;
  accent: string;
  tone: 'ready' | 'busy' | 'sleeping' | 'blocked' | 'exhausted' | 'offboarded';
} {
  if (!node) {
    return {
      screenState: 'ready',
      chipText: '待绑定',
      accent: '#64748B',
      tone: 'ready',
    };
  }
  const s = node.lifecycle_state;
  const raw = showRawCodes ? ` · ${s}` : '';
  if (s === 6) {
    return {
      screenState: 'offboarded',
      chipText: `已离职${raw}`,
      accent: '#64748B',
      tone: 'offboarded',
    };
  }
  if (s === 1 && node.reason_code === 201) {
    return {
      screenState: 'exhausted',
      chipText: showRawCodes ? '欠费停损 · 1:201' : '欠费停损',
      accent: '#E11D48',
      tone: 'exhausted',
    };
  }
  if (s === 4) {
    return {
      screenState: 'blocked',
      chipText: `待审批${raw}`,
      accent: '#D97706',
      tone: 'blocked',
    };
  }
  if (s === 5) {
    return {
      screenState: 'sleeping',
      chipText: `休眠${raw}`,
      accent: '#7C3AED',
      tone: 'sleeping',
    };
  }
  if (s === 3 || phase) {
    const phaseName = phase ? lookupEntry(PHASE_CODE_DICT, phase).shortLabel : '执行中';
    return {
      screenState: 'busy',
      chipText: `${phaseName || '执行中'}${raw}`,
      accent: '#0284C7',
      tone: 'busy',
    };
  }
  if (s === 2) {
    return {
      screenState: 'ready',
      chipText: `就绪${raw}`,
      accent: '#059669',
      tone: 'ready',
    };
  }
  const entry = lookupEntry(LIFECYCLE_DICT, s);
  return {
    screenState: 'exhausted',
    chipText: `${entry.shortLabel || entry.label}${raw}`,
    accent: '#E11D48',
    tone: 'exhausted',
  };
}

function buildShellResizeHandles(
  shell: FloorplanDocument['shell'],
  isDark: boolean,
): THREE.Group {
  const group = new THREE.Group();
  group.name = 'shell_resize_handles';

  const w = shell.w * WORLD_SCALE;
  const d = shell.h * WORLD_SCALE;
  const cx = (shell.x + shell.w * 0.5) * WORLD_SCALE;
  const cz = (shell.y + shell.h * 0.5) * WORLD_SCALE;

  const pillColor = isDark ? 0x38bdf8 : 0x0284c7;
  const handleMat = new THREE.MeshStandardMaterial({
    color: pillColor,
    emissive: new THREE.Color(pillColor),
    emissiveIntensity: isDark ? 0.9 : 0.45,
    roughness: 0.25,
    metalness: 0.2,
  });
  const glowMat = new THREE.MeshBasicMaterial({
    color: pillColor,
    transparent: true,
    opacity: isDark ? 0.34 : 0.22,
    depthWrite: false,
  });

  const specs: Array<{ edge: ShellEdge; x: number; z: number; lenX: number; lenZ: number }> = [
    { edge: 'n', x: cx, z: cz - d / 2 - 0.32, lenX: Math.min(2.6, w * 0.22), lenZ: 0.24 },
    { edge: 's', x: cx, z: cz + d / 2 + 0.32, lenX: Math.min(2.6, w * 0.22), lenZ: 0.24 },
    { edge: 'w', x: cx - w / 2 - 0.32, z: cz, lenX: 0.24, lenZ: Math.min(2.6, d * 0.28) },
    { edge: 'e', x: cx + w / 2 + 0.32, z: cz, lenX: 0.24, lenZ: Math.min(2.6, d * 0.28) },
  ];

  for (const s of specs) {
    const holder = new THREE.Group();
    holder.position.set(s.x, 0, s.z);

    const bar = new THREE.Mesh(new THREE.BoxGeometry(s.lenX, 0.14, s.lenZ), handleMat);
    bar.position.y = 0.09;
    bar.userData = { hitKind: 'shell_handle', edge: s.edge };
    holder.add(bar);

    // Generous invisible raycast collider so handles are effortless to grab from any 3D angle
    const pad = new THREE.Mesh(
      new THREE.BoxGeometry(s.lenX + 0.6, 0.55, s.lenZ + 0.6),
      new THREE.MeshBasicMaterial({ transparent: true, opacity: 0, depthWrite: false, colorWrite: false }),
    );
    pad.position.y = 0.24;
    pad.userData = { hitKind: 'shell_handle', edge: s.edge };
    holder.add(pad);

    const halo = new THREE.Mesh(new THREE.PlaneGeometry(s.lenX + 0.45, s.lenZ + 0.45), glowMat);
    halo.rotation.x = -Math.PI / 2;
    halo.position.y = 0.015;
    holder.add(halo);

    group.add(holder);
  }

  return group;
}

export function ThreeFloorplanScene({
  theme,
  blueprintMode,
  floorplan,
  onCursorWorldMove,
  nodes,
  spaces,
  flows,
  approvals,
  activePhaseByNode,
  activeHandoff,
  selectedComponentId,
  selectedNodeId,
  avatarBindings,
  spritePacks = [],
  spriteClipUrls = {},
  glbModels = [],
  glbModelUrls = {},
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
  cameraPresetSignal = null,
  onCameraZoomPctChange,
}: ThreeFloorplanSceneProps) {
  const isDark = theme === 'dark';

  const containerRef = useRef<HTMLDivElement | null>(null);
  const canvasHostRef = useRef<HTMLDivElement | null>(null);

  // Interactive UI states
  const [hoveredCompId, setHoveredCompId] = useState<string | null>(null);
  const [dropHighlightZoneId, setDropHighlightZoneId] = useState<string | null>(null);
  const [draftShell, setDraftShell] = useState<FloorplanDocument['shell'] | null>(null);
  const [actorDragUi, setActorDragUi] = useState<{
    nodeId: string;
    label: string;
    kind: EmployeeLocationKind;
  } | null>(null);
  const [cursorStyle, setCursorStyle] = useState<string>('grab');
  const [spacePressed, setSpacePressed] = useState(false);

  // Click poke reaction map for 12fps Sprite Packs
  const clickReactionMapRef = useRef<Map<string, number>>(new Map());
  const [, setClickReactionVer] = useState(0);

  const activeShell = draftShell ?? floorplan.shell;

  const zones = useMemo(
    () => floorplan.components.filter((c) => c.type === 'room_zone'),
    [floorplan.components],
  );
  const workstations = useMemo(
    () => floorplan.components.filter((c) => c.type === 'workstation'),
    [floorplan.components],
  );
  const furnishings = useMemo(
    () => floorplan.components.filter((c) => c.type !== 'room_zone' && c.type !== 'workstation'),
    [floorplan.components],
  );

  const compMap = useMemo(() => {
    const m = new Map<string, FloorplanComponent>();
    for (const c of floorplan.components) m.set(c.id, c);
    return m;
  }, [floorplan.components]);

  const nodeMap = useMemo(() => {
    const m = new Map<string, NodeMeta>();
    for (const n of nodes) m.set(n.node_id, n);
    return m;
  }, [nodes]);

  const spaceMap = useMemo(() => {
    const m = new Map<string, Space>();
    for (const sp of spaces) m.set(sp.space_id, sp);
    return m;
  }, [spaces]);

  const spritePackMap = useMemo(() => {
    const m = new Map<string, SpriteActionPack>();
    for (const p of spritePacks) m.set(p.id, p);
    return m;
  }, [spritePacks]);

  const glbModelMap = useMemo(() => {
    const m = new Map<string, GlbModelMeta>();
    for (const model of glbModels) m.set(model.id, model);
    return m;
  }, [glbModels]);

  const selectedComp = useMemo(
    () => (selectedComponentId ? compMap.get(selectedComponentId) ?? null : null),
    [compMap, selectedComponentId],
  );

  const navGrid = useMemo(
    () => buildFloorplanNavGrid(activeShell, floorplan.components),
    [activeShell, floorplan.components],
  );

  // Desired active actors (exact seat alignment with studioModels.ts 3D desks & meeting chairs)
  const desiredActors = useMemo<DesiredActorSpec[]>(() => {
    const firstMeeting = furnishings.find((c) => c.type === 'meeting_table') ?? null;
    const firstCoffee =
      furnishings.find((c) => c.type === 'coffee_bar') ??
      furnishings.find((c) => c.type === 'lounge_sofa') ??
      null;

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
      const hasGlbModel = Boolean(av.model3dId && glbModelUrls[av.model3dId]);
      if (!av.isBuiltIn && !av.customUrl && !hasSpritePack && !hasGlbModel) continue;
      seenNodes.add(nodeId);
      const loc: EmployeeLocationTarget = employeeLocations[nodeId] ?? { kind: 'workstation' };
      eligible.push({ ws, nodeId, node, av, loc });
    }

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
      [-44, 48],
      [8, 50],
      [58, 46],
      [-78, 18],
      [82, 18],
      [-18, 66],
    ];

    const sofaOffsets: Array<[number, number]> = [
      [-52, 20],
      [0, 22],
      [52, 20],
      [-86, 0],
      [86, 0],
    ];

    return eligible.map(({ ws, nodeId, node, av, loc }) => {
      const profile = getNodeDisplayProfile(nodeId, node?.core_payload.essence);
      const displayName = avatarBindings[nodeId]?.display_name || profile.shortName || ws.label;
      const accent = av.preset?.accent || ws.accent || profile.accentColor || '#0284C7';

      let locKind: EmployeeLocationKind = loc.kind;
      let targetX = 0;
      let targetY = 0;
      let targetFacingRad = 0;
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
          const fitScale = Math.min(table.w / 260, Math.max(0.7, (table.h - 14) / 146));
          const tableCx = table.x + table.w * 0.5;
          const tableCy = table.y + table.h * 0.5;
          const [lx, ly] = meetingOffsets[seatIdx % meetingOffsets.length];
          targetX = tableCx + (lx * Math.cos(rad) - ly * Math.sin(rad)) * fitScale;
          targetY = tableCy + (lx * Math.sin(rad) + ly * Math.cos(rad)) * fitScale;
          // Face cleanly toward the center of the meeting table
          targetFacingRad = Math.atan2(tableCx - targetX, -(tableCy - targetY));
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
          const cx = target.x + target.w * 0.5;
          const cy = target.y + target.h * 0.5;
          const offsets = target.type === 'coffee_bar' ? coffeeBarOffsets : sofaOffsets;
          const [lx, ly] = offsets[visitIdx % offsets.length];
          targetX = cx + lx * Math.cos(rad) - ly * Math.sin(rad);
          targetY = cy + lx * Math.sin(rad) + ly * Math.cos(rad);
          // Face outward/socializing toward South (+Z = PI)
          targetFacingRad = Math.PI;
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
        const rad = (normRot * Math.PI) / 180;
        const furnScale = Math.min(ws.w / 140, Math.max(0.7, (ws.h - 26) / 92), 1.15);
        const baseX = ws.x + ws.w * 0.5;
        const baseY = ws.y + ws.h * 0.5;
        // Exact match with buildWorkstationGroup chair at local z = +0.52m = +26px
        const chairOffset = 26 * furnScale;
        targetX = baseX - chairOffset * Math.sin(rad);
        targetY = baseY + chairOffset * Math.cos(rad);
        targetFacingRad = rad; // 0 = North (-Z), PI/2 = East (+X), PI = South (+Z), -PI/2 = West (-X)
        travelLabel = loc.label || '返回工位';
      }

      const livePose = getChibiPoseForNodeState(node?.lifecycle_state, node?.reason_code);
      const restPose: StudioActorVisualInput['pose'] =
        locKind === 'meeting' &&
        (node?.lifecycle_state === 2 || node?.lifecycle_state === 3 || !node)
          ? 'working'
          : livePose;

      return {
        nodeId,
        ws,
        node,
        displayName,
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
        targetFacingRad,
        restPose,
      };
    });
  }, [
    avatarBindings,
    employeeLocations,
    furnishings,
    glbModelUrls,
    nodeMap,
    spriteClipUrls,
    spritePackMap,
    workstations,
  ]);

  // Three.js persistent scene refs
  const rendererRef = useRef<THREE.WebGLRenderer | null>(null);
  const sceneRef = useRef<THREE.Scene | null>(null);
  const cameraRef = useRef<THREE.PerspectiveCamera | null>(null);
  const groundMeshRef = useRef<THREE.Mesh | null>(null);
  const hemiLightRef = useRef<THREE.HemisphereLight | null>(null);
  const keyLightRef = useRef<THREE.DirectionalLight | null>(null);
  const rimLightRef = useRef<THREE.DirectionalLight | null>(null);

  const shellGroupRef = useRef<THREE.Group | null>(null);
  const zonesGroupRef = useRef<THREE.Group | null>(null);
  const furnitureGroupRef = useRef<THREE.Group | null>(null);
  const handlesGroupRef = useRef<THREE.Group | null>(null);
  const flowsGroupRef = useRef<THREE.Group | null>(null);
  const actorsGroupRef = useRef<THREE.Group | null>(null);

  const compObjectMapRef = useRef<Map<string, THREE.Object3D>>(new Map());
  const actorInstancesRef = useRef<Map<string, StudioSpriteActor>>(new Map());
  const actorWalkStatesRef = useRef<Map<string, ActorWalkState>>(new Map());
  const animatedFlowsRef = useRef<AnimatedFlowEntry[]>([]);

  // Smooth damped spherical camera state
  const camCurrentRef = useRef<CameraSpherical>({
    targetX: (floorplan.shell.x + floorplan.shell.w * 0.5) * WORLD_SCALE,
    targetZ: (floorplan.shell.y + floorplan.shell.h * 0.5) * WORLD_SCALE,
    azimuth: DEFAULT_HERO_AZIMUTH,
    polar: DEFAULT_HERO_POLAR,
    distance: 25,
  });
  const camTargetRef = useRef<CameraSpherical>({ ...camCurrentRef.current });
  const fitDistanceRef = useRef<number>(25);
  const lastReportedZoomPctRef = useRef<number>(100);

  // Live overlay DOM refs (updated directly inside RAF for ZERO React re-renders per frame!)
  const zonePillDomRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const wsPillDomRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const actorBubbleDomRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const actorBubbleTextDomRef = useRef<Map<string, HTMLSpanElement>>(new Map());
  const buildToolbarDomRef = useRef<HTMLDivElement | null>(null);
  const dragBadgeDomRef = useRef<HTMLDivElement | null>(null);

  // Latest-props refs accessed by RAF & pointer handlers without tearing down WebGL
  const propsRef = useRef({
    isDark,
    blueprintMode,
    floorplan,
    activeShell,
    zones,
    workstations,
    furnishings,
    compMap,
    desiredActors,
    spritePackMap,
    spriteClipUrls,
    glbModelMap,
    glbModelUrls,
    selectedComp,
    selectedComponentId,
    selectedNodeId,
    spacePressed,
    onCursorWorldMove,
    onSelectNode,
    onSelectComponent,
    onActivateComponent,
    onDoubleClickComponent,
    onContextMenuComponent,
    onContextMenuCanvas,
    onCommitComponentTransform,
    onCommitShellChange,
    onDropActorToLocation,
    onCameraZoomPctChange,
  });
  propsRef.current = {
    isDark,
    blueprintMode,
    floorplan,
    activeShell,
    zones,
    workstations,
    furnishings,
    compMap,
    desiredActors,
    spritePackMap,
    spriteClipUrls,
    glbModelMap,
    glbModelUrls,
    selectedComp,
    selectedComponentId,
    selectedNodeId,
    spacePressed,
    onCursorWorldMove,
    onSelectNode,
    onSelectComponent,
    onActivateComponent,
    onDoubleClickComponent,
    onContextMenuComponent,
    onContextMenuCanvas,
    onCommitComponentTransform,
    onCommitShellChange,
    onDropActorToLocation,
    onCameraZoomPctChange,
  };

  const pointerActionRef = useRef<PointerAction | null>(null);
  const lastClickRef = useRef<{ compId: string; ts: number } | null>(null);
  const raycasterRef = useRef(new THREE.Raycaster());
  const ndcVecRef = useRef(new THREE.Vector2());

  // Spacebar hand-pan modifier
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

  // Resolve actor drop destination in RUN mode (matching BlueprintFloorplan.tsx semantics)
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
      const { zones: liveZones, furnishings: liveFurn } = propsRef.current;

      const pointInComp = (px: number, py: number, c: FloorplanComponent) =>
        px >= c.x && px <= c.x + c.w && py >= c.y && py <= c.y + c.h;

      const compCenterInZone = (comp: FloorplanComponent, zone: FloorplanComponent) => {
        const cx = comp.x + comp.w * 0.5;
        const cy = comp.y + comp.h * 0.5;
        return cx >= zone.x && cx <= zone.x + zone.w && cy >= zone.y && cy <= zone.y + zone.h;
      };

      const distToCompRect = (px: number, py: number, c: FloorplanComponent) => {
        const dx = Math.max(c.x - px, 0, px - (c.x + c.w));
        const dy = Math.max(c.y - py, 0, py - (c.y + c.h));
        return Math.hypot(dx, dy);
      };

      const findZoneForComp = (comp: FloorplanComponent): FloorplanComponent | null => {
        let best: FloorplanComponent | null = null;
        for (const z of liveZones) {
          if (compCenterInZone(comp, z)) {
            if (!best || z.w * z.h < best.w * best.h) best = z;
          }
        }
        return best;
      };

      let hitZone: FloorplanComponent | null = null;
      for (const z of liveZones) {
        if (pointInComp(wx, wy, z)) {
          if (!hitZone || z.w * z.h < hitZone.w * hitZone.h) hitZone = z;
        }
      }

      const meetingTables = liveFurn.filter((c) => c.type === 'meeting_table');
      const coffeeSpots = liveFurn.filter(
        (c) => c.type === 'coffee_bar' || c.type === 'lounge_sofa',
      );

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

      return {
        hoveredKind: 'workstation',
        hoveredZone: hitZone,
        hoveredCompId: undefined,
        hoveredLabel: '松手回到工位',
      };
    },
    [],
  );

  // Raycast helper: screen client coords -> y = 0 ground plane point (in Three.js meters)
  const intersectGroundPlane = useCallback((clientX: number, clientY: number): THREE.Vector3 | null => {
    const el = containerRef.current;
    const cam = cameraRef.current;
    if (!el || !cam) return null;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return null;
    ndcVecRef.current.set(
      ((clientX - rect.left) / rect.width) * 2 - 1,
      -((clientY - rect.top) / rect.height) * 2 + 1,
    );
    raycasterRef.current.setFromCamera(ndcVecRef.current, cam);
    const out = new THREE.Vector3();
    const hit = raycasterRef.current.ray.intersectPlane(GROUND_PLANE, out);
    return hit ? out : null;
  }, []);

  // ============================================================================
  // 1. Mount Core WebGL Scene, Studio Lighting, Infinite Cyclorama & RAF Loop
  // ============================================================================
  useEffect(() => {
    const host = canvasHostRef.current;
    const container = containerRef.current;
    if (!host || !container) return;

    const initW = Math.max(1, container.clientWidth);
    const initH = Math.max(1, container.clientHeight);
    const initAspect = initW / initH;

    const renderer = new THREE.WebGLRenderer({
      antialias: true,
      alpha: false,
      powerPreference: 'high-performance',
    });
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    renderer.setSize(initW, initH);
    renderer.shadowMap.enabled = true;
    renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    renderer.toneMappingExposure = 1.08;
    renderer.outputColorSpace = THREE.SRGBColorSpace;
    host.appendChild(renderer.domElement);
    rendererRef.current = renderer;

    const scene = new THREE.Scene();
    scene.background = new THREE.Color('#F4F6FA');
    scene.fog = new THREE.Fog('#F4F6FA', 44, 96);
    sceneRef.current = scene;

    const camera = new THREE.PerspectiveCamera(CAMERA_FOV, initAspect, 0.2, 180);
    cameraRef.current = camera;

    // Fit initial hero 3D camera around studio shell at lowered Marvis architectural elevation
    const sh = propsRef.current.floorplan.shell;
    const cx = (sh.x + sh.w * 0.5) * WORLD_SCALE;
    const cz = (sh.y + sh.h * 0.5) * WORLD_SCALE;
    const fitDist = computeFitDistance(sh, initAspect, DEFAULT_HERO_POLAR);
    const initDist = Math.max(MIN_DISTANCE + 2, fitDist * DEFAULT_HERO_DIST_FACTOR);
    fitDistanceRef.current = initDist;
    camCurrentRef.current = {
      targetX: cx,
      targetZ: cz,
      azimuth: DEFAULT_HERO_AZIMUTH,
      polar: DEFAULT_HERO_POLAR,
      distance: initDist,
    };
    camTargetRef.current = { ...camCurrentRef.current };

    // Infinite Cyclorama matte studio floor beneath the beveled architectural plinth
    const groundGeo = new THREE.PlaneGeometry(240, 240);
    const groundMat = new THREE.MeshStandardMaterial({
      color: '#F1F5F9',
      roughness: 0.92,
      metalness: 0.01,
    });
    const groundMesh = new THREE.Mesh(groundGeo, groundMat);
    groundMesh.rotation.x = -Math.PI / 2;
    groundMesh.position.set(cx, -0.285, cz);
    groundMesh.receiveShadow = true;
    scene.add(groundMesh);
    groundMeshRef.current = groundMesh;

    // 3-Point Apple-Studio Lighting Rig
    const hemiLight = new THREE.HemisphereLight('#FFFFFF', '#E2E8F0', 1.22);
    scene.add(hemiLight);
    hemiLightRef.current = hemiLight;

    const keyLight = new THREE.DirectionalLight('#FFFDF8', 1.38);
    keyLight.position.set(cx - 12, 22, cz + 14);
    keyLight.target.position.set(cx, 0, cz);
    keyLight.castShadow = true;
    keyLight.shadow.mapSize.set(2048, 2048);
    keyLight.shadow.radius = 4;
    keyLight.shadow.bias = -0.0004;
    keyLight.shadow.normalBias = 0.025;
    keyLight.shadow.camera.near = 2;
    keyLight.shadow.camera.far = 72;
    scene.add(keyLight);
    scene.add(keyLight.target);
    keyLightRef.current = keyLight;

    const rimLight = new THREE.DirectionalLight('#E0F2FE', 0.45);
    rimLight.position.set(cx + 15, 11, cz - 14);
    rimLight.target.position.set(cx, 0, cz);
    scene.add(rimLight);
    scene.add(rimLight.target);
    rimLightRef.current = rimLight;

    // Dedicated scene layer groups
    const shellGroup = new THREE.Group();
    shellGroup.name = 'layer_shell';
    const zonesGroup = new THREE.Group();
    zonesGroup.name = 'layer_zones';
    const furnitureGroup = new THREE.Group();
    furnitureGroup.name = 'layer_furniture';
    const handlesGroup = new THREE.Group();
    handlesGroup.name = 'layer_handles';
    const flowsGroup = new THREE.Group();
    flowsGroup.name = 'layer_flows';
    const actorsGroup = new THREE.Group();
    actorsGroup.name = 'layer_actors';

    scene.add(shellGroup, zonesGroup, furnitureGroup, handlesGroup, flowsGroup, actorsGroup);
    shellGroupRef.current = shellGroup;
    zonesGroupRef.current = zonesGroup;
    furnitureGroupRef.current = furnitureGroup;
    handlesGroupRef.current = handlesGroup;
    flowsGroupRef.current = flowsGroup;
    actorsGroupRef.current = actorsGroup;

    // Responsive ResizeObserver
    const ro = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      const w = Math.max(1, Math.round(entry.contentRect.width));
      const h = Math.max(1, Math.round(entry.contentRect.height));
      camera.aspect = w / h;
      camera.updateProjectionMatrix();
      renderer.setSize(w, h);
      fitDistanceRef.current = computeFitDistance(
        propsRef.current.activeShell,
        camera.aspect,
        camTargetRef.current.polar,
      );
    });
    ro.observe(container);

    // Unified 60fps RAF Loop: camera damping + A* actor walking + sprite ticks + flow orbs + projected overlays
    const projVec = new THREE.Vector3();
    const headVec = new THREE.Vector3();
    let rafId = 0;
    let lastTs = performance.now();
    const startTs = lastTs;

    const projectAndPlace = (
      el: HTMLElement | undefined | null,
      wx: number,
      wy: number,
      wz: number,
      viewW: number,
      viewH: number,
      anchorY: 'bottom' | 'center' = 'bottom',
    ) => {
      if (!el) return;
      projVec.set(wx, wy, wz).project(camera);
      if (projVec.z > 1 || projVec.z < -1) {
        el.style.opacity = '0';
        el.style.pointerEvents = 'none';
        return;
      }
      const sx = (projVec.x * 0.5 + 0.5) * viewW;
      const sy = (-projVec.y * 0.5 + 0.5) * viewH;
      el.style.opacity = '1';
      el.style.transform =
        anchorY === 'bottom'
          ? `translate3d(${sx.toFixed(1)}px, ${sy.toFixed(1)}px, 0) translate(-50%, -100%)`
          : `translate3d(${sx.toFixed(1)}px, ${sy.toFixed(1)}px, 0) translate(-50%, -50%)`;
    };

    const tick = (now: number) => {
      rafId = window.requestAnimationFrame(tick);
      const dtMs = Math.min(80, Math.max(0.5, now - lastTs));
      const dtSec = dtMs * 0.001;
      const elapsedSec = (now - startTs) * 0.001;
      lastTs = now;

      // 1. Damped Sims-3 Spherical Camera
      const cur = camCurrentRef.current;
      const tgt = camTargetRef.current;
      const damp = 1 - Math.exp(-10 * dtSec);
      cur.targetX += (tgt.targetX - cur.targetX) * damp;
      cur.targetZ += (tgt.targetZ - cur.targetZ) * damp;
      cur.azimuth += (tgt.azimuth - cur.azimuth) * damp;
      cur.polar += (tgt.polar - cur.polar) * damp;
      cur.distance += (tgt.distance - cur.distance) * damp;

      const sinP = Math.sin(cur.polar);
      const cosP = Math.cos(cur.polar);
      const sinA = Math.sin(cur.azimuth);
      const cosA = Math.cos(cur.azimuth);
      camera.position.set(
        cur.targetX + cur.distance * sinP * sinA,
        Math.max(0.8, cur.distance * cosP),
        cur.targetZ + cur.distance * sinP * cosA,
      );
      camera.lookAt(cur.targetX, 0, cur.targetZ);
      camera.updateMatrixWorld();

      // Report live zoom % smoothly when changed
      const zoomPct = Math.max(
        20,
        Math.min(400, Math.round((fitDistanceRef.current / Math.max(1, cur.distance)) * 100)),
      );
      if (zoomPct !== lastReportedZoomPctRef.current) {
        lastReportedZoomPctRef.current = zoomPct;
        propsRef.current.onCameraZoomPctChange?.(zoomPct);
      }

      // 2. Step A* Walking Actors & Update StudioSpriteActor Visuals
      const p = propsRef.current;
      const activeAction = pointerActionRef.current;
      const activeDragInfo =
        activeAction && activeAction.kind === 'actor_drag' && activeAction.info.active
          ? activeAction.info
          : null;

      // Settle drag pendulum tilt gently when cursor pauses mid-air
      if (activeDragInfo && now - activeDragInfo.lastMoveTs > 45 && Math.abs(activeDragInfo.velX) > 0.05) {
        activeDragInfo.velX *= Math.pow(0.08, dtSec);
        if (Math.abs(activeDragInfo.velX) < 0.08) activeDragInfo.velX = 0;
      }

      const nowWall = Date.now();
      const viewW = container.clientWidth;
      const viewH = container.clientHeight;

      for (const spec of p.desiredActors) {
        const actor = actorInstancesRef.current.get(spec.nodeId);
        const walk = actorWalkStatesRef.current.get(spec.nodeId);
        if (!actor || !walk) continue;

        const isDragged = activeDragInfo !== null && activeDragInfo.nodeId === spec.nodeId;

        if (isDragged) {
          walk.x = activeDragInfo.worldX;
          walk.y = activeDragInfo.worldY;
          walk.isMoving = false;
        } else if (walk.isMoving) {
          if (now >= walk.startTime) {
            const rawT = walk.duration <= 0 ? 1 : Math.min(1, (now - walk.startTime) / walk.duration);
            const easedT = smoothWalkProgress(rawT);
            const dist = easedT * walk.totalLen;
            const pt = samplePolyline(walk.waypoints, walk.cumLengths, dist);
            walk.x = pt.x;
            walk.y = pt.y;
            if (Math.hypot(pt.segDx, pt.segDy) > 0.05) {
              walk.facingRad = Math.atan2(pt.segDx, -pt.segDy);
            }
            if (rawT >= 1) {
              walk.x = walk.targetX;
              walk.y = walk.targetY;
              walk.facingRad = walk.targetFacingRad;
              walk.isMoving = false;
            }
          }
        }

        // Resolve Sprite Pack slot & camera-relative flipX
        const boundPack = spec.spritePackId ? (p.spritePackMap.get(spec.spritePackId) ?? null) : null;
        const clickUntil = clickReactionMapRef.current.get(spec.nodeId) ?? 0;
        const isClickReacting = Boolean(
          !isDragged &&
            clickUntil > nowWall &&
            boundPack?.clips.click &&
            p.spriteClipUrls[makeClipUrlKey(boundPack.id, 'click')],
        );

        let activePackSlot: SpriteActionSlot = 'idle';
        if (isDragged) {
          activePackSlot = 'drag';
        } else if (isClickReacting) {
          activePackSlot = 'click';
        } else if (walk.isMoving) {
          activePackSlot = 'walking';
        } else if (spec.locKind === 'coffee') {
          activePackSlot = 'coffee';
        } else if (spec.node?.lifecycle_state === 1 && spec.node?.reason_code === 201) {
          activePackSlot = 'exhausted';
        } else if (spec.node?.lifecycle_state === 4) {
          activePackSlot = 'blocked';
        } else if (spec.node?.lifecycle_state === 5) {
          activePackSlot = 'sleeping';
        } else if (spec.node?.lifecycle_state === 3 || spec.locKind === 'meeting') {
          activePackSlot = 'working';
        }

        const resolvedPackClip = boundPack
          ? resolvePackDisplayClip(boundPack, p.spriteClipUrls, activePackSlot)
          : null;
        const packOneShot = Boolean(!isDragged && resolvedPackClip && resolvedPackClip.slot === 'click');

        // Determine sprite-pack horizontal flip relative to current camera azimuth
        let packFlipX = false;
        if (resolvedPackClip && !isDragged) {
          const dotRight = Math.sin(walk.facingRad + cur.azimuth);
          const baseFacing = resolvedPackClip.clip.baseFacing ?? 'left';
          if (dotRight > 0.22) packFlipX = baseFacing === 'left';
          else if (dotRight < -0.22) packFlipX = baseFacing === 'right';
        }

        const isSeated =
          !isDragged &&
          !walk.isMoving &&
          (spec.locKind === 'workstation' || spec.locKind === 'meeting');

        const visualMode: StudioActorVisualInput['mode'] = isDragged
          ? 'dragged'
          : walk.isMoving
            ? 'walking'
            : isSeated
              ? 'seated'
              : 'standing';

        const visualPose: StudioActorVisualInput['pose'] = isDragged
          ? 'dragging'
          : walk.isMoving
            ? 'walking'
            : spec.restPose;

        actor.setWorldPosition(walk.x * WORLD_SCALE, walk.y * WORLD_SCALE);
        const glbModelMeta = spec.model3dId ? (p.glbModelMap.get(spec.model3dId) ?? null) : null;
        const glbModelUrl = spec.model3dId ? (p.glbModelUrls[spec.model3dId] ?? null) : null;
        actor.updateVisualInput({
          nodeId: spec.nodeId,
          presetId: spec.presetId,
          isBuiltIn: spec.isBuiltIn,
          customUrl: spec.customUrl,
          spritePack: boundPack,
          spriteClipUrls: p.spriteClipUrls,
          activePackSlot,
          packOneShot,
          packFlipX,
          model3dId: spec.model3dId,
          glbModelMeta,
          glbModelUrl,
          mode: visualMode,
          pose: visualPose,
          facingRad: walk.facingRad,
          dragTiltRad: isDragged ? -(activeDragInfo.velX * Math.PI) / 180 : 0,
          accent: spec.accent,
          isDark: p.isDark,
          onOneShotComplete: packOneShot
            ? () => {
                clickReactionMapRef.current.delete(spec.nodeId);
                setClickReactionVer((v) => v + 1);
              }
            : undefined,
        });
        actor.tick(dtMs, elapsedSec, cur.azimuth);

        // Project live status bubble directly above actor's head anchor
        const bubbleEl = actorBubbleDomRef.current.get(spec.nodeId);
        const bubbleTxtEl = actorBubbleTextDomRef.current.get(spec.nodeId);
        if (bubbleEl && bubbleTxtEl) {
          let label = '';
          let tone = 'neutral';
          if (isDragged) {
            label = '';
          } else if (walk.isMoving) {
            label = walk.travelLabel || '移动中';
            tone = 'cyan';
          } else if (spec.locKind === 'meeting' && (!spec.node || spec.node.lifecycle_state === 2 || spec.node.lifecycle_state === 3)) {
            label = '讨论中';
            tone = 'emerald';
          } else if (spec.locKind === 'coffee') {
            label = '☕ 小憩';
            tone = 'amber';
          } else if (spec.node?.lifecycle_state === 5) {
            label = 'Zzz';
            tone = 'violet';
          } else if (spec.node?.lifecycle_state === 4) {
            label = '待审批';
            tone = 'amber';
          } else if (spec.node?.lifecycle_state === 3) {
            label = '执行中';
            tone = 'cyan';
          }

          if (label) {
            if (bubbleTxtEl.textContent !== label) bubbleTxtEl.textContent = label;
            bubbleEl.dataset.tone = tone;
            actor.getHeadAnchorWorld(headVec);
            projectAndPlace(bubbleEl, headVec.x, headVec.y + 0.12, headVec.z, viewW, viewH);
          } else {
            bubbleEl.style.opacity = '0';
          }
        }

        // If this actor is being dragged, project the glowing drop-target badge above them
        if (isDragged && dragBadgeDomRef.current) {
          actor.getHeadAnchorWorld(headVec);
          projectAndPlace(dragBadgeDomRef.current, headVec.x, headVec.y + 0.22, headVec.z, viewW, viewH);
        }
      }

      // 3. Animate glowing Collaboration Flow Orbs along curved Bézier arcs
      for (let i = 0; i < animatedFlowsRef.current.length; i += 1) {
        const entry = animatedFlowsRef.current[i];
        const speed = entry.isFiring ? 0.85 : 0.24;
        const u = (elapsedSec * speed + i * 0.27) % 1;
        entry.curve.getPoint(u, entry.orb.position);
        const pulse = entry.isFiring ? 1 + 0.28 * Math.sin(elapsedSec * 9) : 0.85;
        entry.orb.scale.setScalar(pulse);
      }

      // 4. Project Zone Pills, Workstation Pills & BUILD Quick-Action Toolbar (0 React re-renders!)
      const activeMove =
        activeAction && activeAction.kind === 'comp_move' && activeAction.moved ? activeAction : null;

      for (const z of p.zones) {
        const el = zonePillDomRef.current.get(z.id);
        if (!el) continue;
        const zx = activeMove && activeMove.comp.id === z.id ? activeMove.lastX : z.x;
        const zy = activeMove && activeMove.comp.id === z.id ? activeMove.lastY : z.y;
        projectAndPlace(
          el,
          (zx + Math.min(z.w * 0.5, 95)) * WORLD_SCALE,
          1.18,
          (zy + 16) * WORLD_SCALE,
          viewW,
          viewH,
        );
      }

      for (const ws of p.workstations) {
        const el = wsPillDomRef.current.get(ws.id);
        if (!el) continue;
        const wxPx = activeMove && activeMove.comp.id === ws.id ? activeMove.lastX : ws.x;
        const wyPx = activeMove && activeMove.comp.id === ws.id ? activeMove.lastY : ws.y;
        const cxW = (wxPx + ws.w * 0.5) * WORLD_SCALE;
        const czW = (wyPx + ws.h * 0.5 + ws.h * 0.44) * WORLD_SCALE;
        projectAndPlace(el, cxW, 0.08, czW, viewW, viewH, 'center');
      }

      if (buildToolbarDomRef.current && p.blueprintMode === 'build' && p.selectedComp) {
        const sc = p.selectedComp;
        const sxPx = activeMove && activeMove.comp.id === sc.id ? activeMove.lastX : sc.x;
        const syPx = activeMove && activeMove.comp.id === sc.id ? activeMove.lastY : sc.y;
        const topY = sc.type === 'room_zone' ? 1.38 : sc.type === 'memory_vault' ? 1.95 : 1.62;
        projectAndPlace(
          buildToolbarDomRef.current,
          (sxPx + sc.w * 0.5) * WORLD_SCALE,
          topY,
          (syPx + sc.h * 0.5) * WORLD_SCALE,
          viewW,
          viewH,
        );
        buildToolbarDomRef.current.style.pointerEvents = 'auto';
      }

      renderer.render(scene, camera);
    };

    rafId = window.requestAnimationFrame(tick);

    return () => {
      window.cancelAnimationFrame(rafId);
      ro.disconnect();

      for (const actor of actorInstancesRef.current.values()) {
        actor.dispose();
      }
      actorInstancesRef.current.clear();
      actorWalkStatesRef.current.clear();
      compObjectMapRef.current.clear();
      animatedFlowsRef.current = [];

      disposeObject3D(scene);
      renderer.dispose();
      if (renderer.domElement.parentNode === host) {
        host.removeChild(renderer.domElement);
      }

      rendererRef.current = null;
      sceneRef.current = null;
      cameraRef.current = null;
      groundMeshRef.current = null;
      hemiLightRef.current = null;
      keyLightRef.current = null;
      rimLightRef.current = null;
      shellGroupRef.current = null;
      zonesGroupRef.current = null;
      furnitureGroupRef.current = null;
      handlesGroupRef.current = null;
      flowsGroupRef.current = null;
      actorsGroupRef.current = null;
    };
  }, []);

  // ============================================================================
  // 2. Sync Theme Palette & Studio Lighting
  // ============================================================================
  useEffect(() => {
    const scene = sceneRef.current;
    const renderer = rendererRef.current;
    const ground = groundMeshRef.current;
    const hemi = hemiLightRef.current;
    const key = keyLightRef.current;
    const rim = rimLightRef.current;
    if (!scene || !renderer || !ground || !hemi || !key || !rim) return;

    const bgHex = isDark ? '#0D1320' : '#F4F6FA';
    scene.background = new THREE.Color(bgHex);
    scene.fog = new THREE.Fog(bgHex, 44, 96);
    renderer.toneMappingExposure = isDark ? 1.04 : 1.08;

    const gMat = ground.material as THREE.MeshStandardMaterial;
    gMat.color.set(isDark ? '#0B111C' : '#F1F5F9');

    hemi.groundColor.set(isDark ? '#1E293B' : '#E2E8F0');
    hemi.intensity = isDark ? 0.56 : 1.22;
    key.intensity = isDark ? 0.95 : 1.38;
    rim.intensity = isDark ? 0.55 : 0.45;
  }, [isDark]);

  // ============================================================================
  // 3. Reconcile Studio Shell & Light Shadow Frustum
  // ============================================================================
  useEffect(() => {
    const group = shellGroupRef.current;
    const ground = groundMeshRef.current;
    const key = keyLightRef.current;
    const rim = rimLightRef.current;
    if (!group) return;

    while (group.children.length > 0) {
      const child = group.children[0];
      group.remove(child);
      disposeObject3D(child);
    }

    const shellObj = buildStudioShellGroup(activeShell, isDark);
    group.add(shellObj);

    // Center lights, ground cyclorama, and tight orthographic shadow frustum on activeShell
    const cx = (activeShell.x + activeShell.w * 0.5) * WORLD_SCALE;
    const cz = (activeShell.y + activeShell.h * 0.5) * WORLD_SCALE;
    const halfSpan = Math.max(activeShell.w, activeShell.h) * WORLD_SCALE * 0.62 + 4.5;

    if (ground) {
      ground.position.set(cx, -0.285, cz);
    }
    if (key) {
      key.position.set(cx - 12, 22, cz + 14);
      key.target.position.set(cx, 0, cz);
      key.target.updateMatrixWorld();
      key.shadow.camera.left = -halfSpan;
      key.shadow.camera.right = halfSpan;
      key.shadow.camera.top = halfSpan;
      key.shadow.camera.bottom = -halfSpan;
      key.shadow.camera.updateProjectionMatrix();
    }
    if (rim) {
      rim.position.set(cx + 15, 11, cz - 14);
      rim.target.position.set(cx, 0, cz);
      rim.target.updateMatrixWorld();
    }

    if (cameraRef.current) {
      fitDistanceRef.current = computeFitDistance(
        activeShell,
        cameraRef.current.aspect,
        camTargetRef.current.polar,
      );
    }
  }, [activeShell, isDark]);

  // ============================================================================
  // 4. Reconcile Room Zones
  // ============================================================================
  useEffect(() => {
    const group = zonesGroupRef.current;
    if (!group) return;

    for (const c of zones) compObjectMapRef.current.delete(c.id);
    while (group.children.length > 0) {
      const child = group.children[0];
      group.remove(child);
      disposeObject3D(child);
    }

    for (const zone of zones) {
      const isSelected = selectedComponentId === zone.id;
      const isDropHighlight = dropHighlightZoneId === zone.id;
      const obj = buildRoomZoneGroup(zone, isDark, isSelected, isDropHighlight);
      group.add(obj);
      compObjectMapRef.current.set(zone.id, obj);
    }
  }, [zones, isDark, selectedComponentId, dropHighlightZoneId]);

  // ============================================================================
  // 5. Reconcile Workstations & Furnishings
  // ============================================================================
  const hasApprovalAlert = approvals.length > 0;

  useEffect(() => {
    const group = furnitureGroupRef.current;
    if (!group) return;

    while (group.children.length > 0) {
      const child = group.children[0];
      const cid = child.userData?.compId as string | undefined;
      if (cid) compObjectMapRef.current.delete(cid);
      group.remove(child);
      disposeObject3D(child);
    }

    for (const ws of workstations) {
      const node = ws.bind_node_id ? nodeMap.get(ws.bind_node_id) : undefined;
      const phase = ws.bind_node_id ? activePhaseByNode[ws.bind_node_id] : undefined;
      const meta = resolveWorkstationStatusMeta(node, phase, showRawCodes);
      const isSelected =
        selectedComponentId === ws.id || (Boolean(ws.bind_node_id) && selectedNodeId === ws.bind_node_id);
      const obj = buildWorkstationGroup(ws, {
        isDark,
        screenState: meta.screenState,
        accent: ws.accent || meta.accent,
        isSelected,
        isHovered: hoveredCompId === ws.id,
      });
      group.add(obj);
      compObjectMapRef.current.set(ws.id, obj);
    }

    for (const comp of furnishings) {
      const lampOn =
        comp.type === 'lamp_floor'
          ? typeof comp.custom_props?.lit === 'boolean'
            ? comp.custom_props.lit
            : true
          : undefined;
      const obj = buildFurnishingGroup(comp, {
        isDark,
        isSelected: selectedComponentId === comp.id,
        lampOn,
        approvalAlert: comp.type === 'approval_beacon' ? hasApprovalAlert : false,
      });
      group.add(obj);
      compObjectMapRef.current.set(comp.id, obj);
    }
  }, [
    workstations,
    furnishings,
    nodeMap,
    activePhaseByNode,
    showRawCodes,
    selectedComponentId,
    selectedNodeId,
    hoveredCompId,
    isDark,
    hasApprovalAlert,
  ]);

  // ============================================================================
  // 6. Reconcile BUILD-Mode 3D Outer Wall Resize Handles
  // ============================================================================
  useEffect(() => {
    const group = handlesGroupRef.current;
    if (!group) return;

    while (group.children.length > 0) {
      const child = group.children[0];
      group.remove(child);
      disposeObject3D(child);
    }

    if (blueprintMode === 'build') {
      group.add(buildShellResizeHandles(activeShell, isDark));
    }
  }, [blueprintMode, activeShell, isDark]);

  // ============================================================================
  // 7. Reconcile 3D Collaboration Flow Arcs & Handoff Orbs
  // ============================================================================
  useEffect(() => {
    const group = flowsGroupRef.current;
    if (!group) return;

    while (group.children.length > 0) {
      const child = group.children[0];
      group.remove(child);
      disposeObject3D(child);
    }
    animatedFlowsRef.current = [];

    const wsByNode = new Map<string, FloorplanComponent>();
    for (const ws of workstations) {
      if (ws.bind_node_id) wsByNode.set(ws.bind_node_id, ws);
    }
    const tableBySpace = new Map<string, FloorplanComponent>();
    for (const f of furnishings) {
      if (f.type === 'meeting_table' && f.bind_space_id) {
        tableBySpace.set(f.bind_space_id, f);
      }
    }

    const enabledFlows = flows.filter((f) => f.enabled);
    enabledFlows.forEach((flow, idx) => {
      const fromWs = wsByNode.get(flow.from_node_id);
      const toWs = wsByNode.get(flow.to_node_id);
      if (!fromWs || !toWs) return;

      const isFiring =
        activeHandoff !== null &&
        activeHandoff.fromNodeId === flow.from_node_id &&
        activeHandoff.toNodeId === flow.to_node_id;

      const p0 = new THREE.Vector3(
        (fromWs.x + fromWs.w * 0.5) * WORLD_SCALE,
        1.18,
        (fromWs.y + fromWs.h * 0.5) * WORLD_SCALE,
      );
      const p2 = new THREE.Vector3(
        (toWs.x + toWs.w * 0.5) * WORLD_SCALE,
        1.18,
        (toWs.y + toWs.h * 0.5) * WORLD_SCALE,
      );

      const hubTable = tableBySpace.get(flow.space_id);
      const mid = new THREE.Vector3().addVectors(p0, p2).multiplyScalar(0.5);
      if (isFiring && hubTable) {
        mid.x = (hubTable.x + hubTable.w * 0.5) * WORLD_SCALE;
        mid.z = (hubTable.y + hubTable.h * 0.5) * WORLD_SCALE;
      } else {
        const bend = (idx % 2 === 0 ? 1 : -1) * 0.55;
        const dx = p2.x - p0.x;
        const dz = p2.z - p0.z;
        const len = Math.hypot(dx, dz) || 1;
        mid.x += (-dz / len) * bend;
        mid.z += (dx / len) * bend;
      }
      const span = p0.distanceTo(p2);
      mid.y = isFiring ? 2.15 + Math.min(1.4, span * 0.14) : 1.65 + Math.min(0.9, span * 0.08);

      const curve = new THREE.QuadraticBezierCurve3(p0, mid, p2);
      const tubeGeo = new THREE.TubeGeometry(curve, 36, isFiring ? 0.042 : 0.018, 8, false);
      const tubeColor = new THREE.Color(isFiring ? '#0EA5E9' : isDark ? '#38BDF8' : '#0284C7');
      const tubeMat = new THREE.MeshStandardMaterial({
        color: tubeColor,
        emissive: tubeColor,
        emissiveIntensity: isFiring ? 1.4 : isDark ? 0.45 : 0.25,
        transparent: true,
        opacity: isFiring ? 0.92 : isDark ? 0.28 : 0.22,
        roughness: 0.2,
        depthWrite: false,
      });
      const tubeMesh = new THREE.Mesh(tubeGeo, tubeMat);
      group.add(tubeMesh);

      const orbGeo = new THREE.SphereGeometry(isFiring ? 0.13 : 0.065, 14, 12);
      const orbColor = new THREE.Color(isFiring ? '#38BDF8' : '#0EA5E9');
      const orbMat = new THREE.MeshStandardMaterial({
        color: 0xffffff,
        emissive: orbColor,
        emissiveIntensity: isFiring ? 2.0 : 0.9,
        transparent: true,
        opacity: isFiring ? 0.98 : 0.55,
      });
      const orb = new THREE.Mesh(orbGeo, orbMat);
      curve.getPoint(0, orb.position);
      group.add(orb);

      animatedFlowsRef.current.push({ curve, orb, isFiring });
    });
  }, [flows, workstations, furnishings, activeHandoff, isDark]);

  // ============================================================================
  // 8. Reconcile 3D StudioSpriteActors & Doorway A* Pathfinding Targets
  // ============================================================================
  useEffect(() => {
    const actorsGroup = actorsGroupRef.current;
    if (!actorsGroup) return;

    const instances = actorInstancesRef.current;
    const walkStates = actorWalkStatesRef.current;
    const activeIds = new Set<string>();
    const now = performance.now();
    let newlyMovingIndex = 0;

    const activeAction = pointerActionRef.current;
    const draggedNodeId =
      activeAction && activeAction.kind === 'actor_drag' && activeAction.info.active
        ? activeAction.info.nodeId
        : null;
    const movingWsId =
      activeAction && activeAction.kind === 'comp_move' && activeAction.moved
        ? activeAction.comp.id
        : null;

    for (const spec of desiredActors) {
      activeIds.add(spec.nodeId);

      // Ensure Three.js StudioSpriteActor instance exists
      let actor = instances.get(spec.nodeId);
      if (!actor) {
        actor = new StudioSpriteActor(spec.nodeId);
        instances.set(spec.nodeId, actor);
        actorsGroup.add(actor.group);
      }

      // Sync A* walk state
      const cur = walkStates.get(spec.nodeId);
      if (draggedNodeId === spec.nodeId && cur) {
        continue;
      }

      if (!cur) {
        walkStates.set(spec.nodeId, {
          nodeId: spec.nodeId,
          x: spec.targetX,
          y: spec.targetY,
          targetX: spec.targetX,
          targetY: spec.targetY,
          facingRad: spec.targetFacingRad,
          targetFacingRad: spec.targetFacingRad,
          isMoving: false,
          waypoints: [{ x: spec.targetX, y: spec.targetY }],
          cumLengths: [0],
          totalLen: 0,
          startTime: now,
          duration: 0,
          travelLabel: spec.travelLabel,
        });
        actor.setWorldPosition(spec.targetX * WORLD_SCALE, spec.targetY * WORLD_SCALE);
        continue;
      }

      const targetDelta = Math.hypot(spec.targetX - cur.targetX, spec.targetY - cur.targetY);
      if (movingWsId === spec.ws.id && spec.locKind === 'workstation') {
        cur.x = spec.targetX;
        cur.y = spec.targetY;
        cur.targetX = spec.targetX;
        cur.targetY = spec.targetY;
        cur.facingRad = spec.targetFacingRad;
        cur.targetFacingRad = spec.targetFacingRad;
        cur.isMoving = false;
      } else if (targetDelta > 6) {
        const waypoints = findFloorplanPath(
          navGrid,
          { x: cur.x, y: cur.y },
          { x: spec.targetX, y: spec.targetY },
        );
        const { cumLengths, totalLen } = computePolylineCumLengths(waypoints);
        const duration = Math.max(600, Math.min(5800, Math.round((totalLen / 140) * 1000)));
        const staggerMs = newlyMovingIndex * 160;
        newlyMovingIndex += 1;

        cur.targetX = spec.targetX;
        cur.targetY = spec.targetY;
        cur.targetFacingRad = spec.targetFacingRad;
        if (waypoints.length >= 2) {
          cur.facingRad = Math.atan2(
            waypoints[1].x - waypoints[0].x,
            -(waypoints[1].y - waypoints[0].y),
          );
        }
        cur.waypoints = waypoints;
        cur.cumLengths = cumLengths;
        cur.totalLen = totalLen;
        cur.startTime = now + staggerMs;
        cur.duration = duration;
        cur.isMoving = true;
        cur.travelLabel = spec.travelLabel;
      } else {
        cur.targetFacingRad = spec.targetFacingRad;
        cur.targetX = spec.targetX;
        cur.targetY = spec.targetY;
        if (!cur.isMoving) {
          cur.x = spec.targetX;
          cur.y = spec.targetY;
          cur.facingRad = spec.targetFacingRad;
        }
      }
    }

    // Dispose removed actors cleanly
    for (const [id, actor] of Array.from(instances.entries())) {
      if (!activeIds.has(id)) {
        actorsGroup.remove(actor.group);
        actor.dispose();
        instances.delete(id);
        walkStates.delete(id);
      }
    }
  }, [desiredActors, navGrid]);

  // ============================================================================
  // 9. Handle Camera Preset Signals ('3d' | 'top' | 'fit' | 'orbit_left' | 'orbit_right' | zoom)
  // ============================================================================
  useEffect(() => {
    if (!cameraPresetSignal) return;
    const cam = cameraRef.current;
    const aspect = cam ? cam.aspect : 16 / 9;
    const sh = propsRef.current.activeShell;
    const cx = (sh.x + sh.w * 0.5) * WORLD_SCALE;
    const cz = (sh.y + sh.h * 0.5) * WORLD_SCALE;
    const tgt = camTargetRef.current;

    switch (cameraPresetSignal.preset) {
      case '3d': {
        tgt.targetX = cx;
        tgt.targetZ = cz;
        tgt.azimuth = DEFAULT_HERO_AZIMUTH;
        tgt.polar = DEFAULT_HERO_POLAR;
        const d = Math.max(
          MIN_DISTANCE + 2,
          computeFitDistance(sh, aspect, DEFAULT_HERO_POLAR) * DEFAULT_HERO_DIST_FACTOR,
        );
        fitDistanceRef.current = d;
        tgt.distance = d;
        break;
      }
      case 'top': {
        tgt.targetX = cx;
        tgt.targetZ = cz;
        tgt.azimuth = 0;
        tgt.polar = MIN_POLAR;
        const d = computeFitDistance(sh, aspect, MIN_POLAR);
        fitDistanceRef.current = d;
        tgt.distance = d;
        break;
      }
      case 'fit': {
        tgt.targetX = cx;
        tgt.targetZ = cz;
        const d = computeFitDistance(sh, aspect, tgt.polar);
        fitDistanceRef.current = d;
        tgt.distance = d;
        break;
      }
      case 'orbit_left': {
        tgt.azimuth -= Math.PI / 6;
        break;
      }
      case 'orbit_right': {
        tgt.azimuth += Math.PI / 6;
        break;
      }
      case 'zoom_in': {
        tgt.distance = Math.max(MIN_DISTANCE, tgt.distance * 0.82);
        break;
      }
      case 'zoom_out': {
        tgt.distance = Math.min(MAX_DISTANCE, tgt.distance * 1.22);
        break;
      }
      case 'zoom_reset': {
        tgt.distance = Math.max(MIN_DISTANCE, Math.min(MAX_DISTANCE, fitDistanceRef.current));
        break;
      }
    }
  }, [cameraPresetSignal]);

  // Smooth Wheel Zoom (non-passive listener so page never scrolls)
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const factor = Math.exp(e.deltaY * 0.00105);
      camTargetRef.current.distance = Math.max(
        MIN_DISTANCE,
        Math.min(MAX_DISTANCE, camTargetRef.current.distance * factor),
      );
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    return () => el.removeEventListener('wheel', onWheel);
  }, []);

  // ============================================================================
  // 10. Pointer Raycasting & Interaction State Machine (Orbit / Pan / Pick-Up Drag / BUILD Drag)
  // ============================================================================
  const raycastHitTargets = useCallback(
    (clientX: number, clientY: number) => {
      const el = containerRef.current;
      const cam = cameraRef.current;
      if (!el || !cam) {
        return {
          actorNodeId: null as string | null,
          shellEdge: null as ShellEdge | null,
          furnComp: null as FloorplanComponent | null,
          zoneComp: null as FloorplanComponent | null,
        };
      }
      const rect = el.getBoundingClientRect();
      ndcVecRef.current.set(
        ((clientX - rect.left) / rect.width) * 2 - 1,
        -((clientY - rect.top) / rect.height) * 2 + 1,
      );
      raycasterRef.current.setFromCamera(ndcVecRef.current, cam);

      // 1. Actors
      let actorNodeId: string | null = null;
      const actorMeshes: THREE.Object3D[] = [];
      for (const a of actorInstancesRef.current.values()) {
        if (a.group.visible && a.hitMesh.visible) actorMeshes.push(a.hitMesh);
      }
      if (actorMeshes.length > 0) {
        const hits = raycasterRef.current.intersectObjects(actorMeshes, false);
        if (hits.length > 0) {
          actorNodeId = (hits[0].object.userData?.nodeId as string) ?? null;
        }
      }

      // 2. Shell Resize Handles (BUILD mode)
      let shellEdge: ShellEdge | null = null;
      if (propsRef.current.blueprintMode === 'build' && handlesGroupRef.current) {
        const hits = raycasterRef.current.intersectObjects(handlesGroupRef.current.children, true);
        for (const h of hits) {
          if (h.object.userData?.hitKind === 'shell_handle' && h.object.userData?.edge) {
            shellEdge = h.object.userData.edge as ShellEdge;
            break;
          }
        }
      }

      // 3. Furniture & Workstations
      let furnComp: FloorplanComponent | null = null;
      if (furnitureGroupRef.current) {
        const hits = raycasterRef.current.intersectObjects(furnitureGroupRef.current.children, true);
        for (const h of hits) {
          const cid = h.object.userData?.compId as string | undefined;
          if (cid) {
            const c = propsRef.current.compMap.get(cid);
            if (c) {
              furnComp = c;
              break;
            }
          }
        }
      }

      // 4. Room Zones
      let zoneComp: FloorplanComponent | null = null;
      if (zonesGroupRef.current) {
        const hits = raycasterRef.current.intersectObjects(zonesGroupRef.current.children, true);
        for (const h of hits) {
          const cid = h.object.userData?.compId as string | undefined;
          if (cid) {
            const c = propsRef.current.compMap.get(cid);
            if (c) {
              zoneComp = c;
              break;
            }
          }
        }
      }

      return { actorNodeId, shellEdge, furnComp, zoneComp };
    },
    [],
  );

  const handlePointerDown = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      // Ignore clicks originating from the BUILD floating mini-toolbar buttons
      if ((e.target as HTMLElement)?.closest('.three-build-toolbar')) return;

      const el = containerRef.current;
      if (!el) return;
      el.setPointerCapture(e.pointerId);

      const p = propsRef.current;

      // Right-button: orbit on drag (>5px) or context menu on click (<=5px)
      if (e.button === 2) {
        pointerActionRef.current = {
          kind: 'orbit',
          button: 2,
          startClientX: e.clientX,
          startClientY: e.clientY,
          startAzimuth: camTargetRef.current.azimuth,
          startPolar: camTargetRef.current.polar,
          moved: false,
        };
        return;
      }

      // Middle-button OR Space + Left-button -> ground-plane pan
      if (e.button === 1 || (e.button === 0 && p.spacePressed)) {
        const ground = intersectGroundPlane(e.clientX, e.clientY);
        if (!ground) return;
        pointerActionRef.current = {
          kind: 'pan',
          startClientX: e.clientX,
          startClientY: e.clientY,
          lastGround: ground.clone(),
          moved: false,
          clickedComp: null,
        };
        setCursorStyle('grabbing');
        return;
      }

      if (e.button !== 0) return;

      // Alt + Left-button -> 3D Orbit & Tilt
      if (e.altKey) {
        pointerActionRef.current = {
          kind: 'orbit',
          button: 0,
          startClientX: e.clientX,
          startClientY: e.clientY,
          startAzimuth: camTargetRef.current.azimuth,
          startPolar: camTargetRef.current.polar,
          moved: false,
        };
        setCursorStyle('grabbing');
        return;
      }

      const hits = raycastHitTargets(e.clientX, e.clientY);
      const ground = intersectGroundPlane(e.clientX, e.clientY);

      if (p.blueprintMode === 'run') {
        // 1. Actor Pick-Up Drag (`提起人物拖动`) FIRST
        if (hits.actorNodeId) {
          const spec = p.desiredActors.find((a) => a.nodeId === hits.actorNodeId);
          const walk = actorWalkStatesRef.current.get(hits.actorNodeId);
          if (spec && walk) {
            pointerActionRef.current = {
              kind: 'actor_drag',
              info: {
                nodeId: spec.nodeId,
                ws: spec.ws,
                startClientX: e.clientX,
                startClientY: e.clientY,
                lastClientX: e.clientX,
                lastMoveTs: performance.now(),
                worldX: walk.x,
                worldY: walk.y,
                velX: 0,
                active: false,
                hoveredKind: null,
                hoveredZone: null,
              },
            };
            setCursorStyle('grabbing');
            return;
          }
        }

        // 2. Empty floor or furniture: pan on drag, activate/select on crisp click
        if (ground) {
          pointerActionRef.current = {
            kind: 'pan',
            startClientX: e.clientX,
            startClientY: e.clientY,
            lastGround: ground.clone(),
            moved: false,
            clickedComp: hits.furnComp ?? hits.zoneComp ?? null,
          };
          setCursorStyle(hits.furnComp ? 'pointer' : 'grabbing');
        }
        return;
      }

      // === BUILD MODE ===
      // 1. Outer Shell Resize Handles FIRST
      if (hits.shellEdge && ground) {
        pointerActionRef.current = {
          kind: 'shell_resize',
          edge: hits.shellEdge,
          startClientX: e.clientX,
          startClientY: e.clientY,
          startGroundX: ground.x / WORLD_SCALE,
          startGroundY: ground.z / WORLD_SCALE,
          origShell: { ...p.floorplan.shell },
          moved: false,
          lastShell: { ...p.floorplan.shell },
        };
        setCursorStyle(hits.shellEdge === 'n' || hits.shellEdge === 's' ? 'ns-resize' : 'ew-resize');
        return;
      }

      // 2. Drag Furniture / Room Zone on y=0 plane
      const targetComp = hits.furnComp ?? hits.zoneComp;
      if (targetComp && ground) {
        p.onSelectComponent(targetComp);
        if (targetComp.type === 'workstation' && targetComp.bind_node_id) {
          p.onSelectNode?.(targetComp.bind_node_id);
        }
        const prevZone =
          targetComp.type === 'workstation'
            ? findContainingRoomZone(targetComp, p.floorplan.components)
            : null;
        const gPxX = ground.x / WORLD_SCALE;
        const gPxY = ground.z / WORLD_SCALE;
        pointerActionRef.current = {
          kind: 'comp_move',
          comp: targetComp,
          startClientX: e.clientX,
          startClientY: e.clientY,
          grabOffsetX: gPxX - targetComp.x,
          grabOffsetY: gPxY - targetComp.y,
          prevZone,
          moved: false,
          lastX: targetComp.x,
          lastY: targetComp.y,
        };
        setCursorStyle('grabbing');
        return;
      }

      // 3. Empty floor in BUILD mode -> Pan or deselect
      if (ground) {
        pointerActionRef.current = {
          kind: 'pan',
          startClientX: e.clientX,
          startClientY: e.clientY,
          lastGround: ground.clone(),
          moved: false,
          clickedComp: null,
        };
        setCursorStyle('grabbing');
      }
    },
    [intersectGroundPlane, raycastHitTargets],
  );

  const handlePointerMove = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      const p = propsRef.current;
      const ground = intersectGroundPlane(e.clientX, e.clientY);
      if (ground) {
        p.onCursorWorldMove(Math.round(ground.x / WORLD_SCALE), Math.round(ground.z / WORLD_SCALE));
      }

      const action = pointerActionRef.current;
      if (!action) {
        // Lightweight hover cursor & workstation hover frame feedback
        const hits = raycastHitTargets(e.clientX, e.clientY);
        if (p.blueprintMode === 'build' && hits.shellEdge) {
          setCursorStyle(hits.shellEdge === 'n' || hits.shellEdge === 's' ? 'ns-resize' : 'ew-resize');
          if (hoveredCompId !== null) setHoveredCompId(null);
        } else if (p.blueprintMode === 'run' && hits.actorNodeId) {
          setCursorStyle(p.spacePressed ? 'grab' : 'grab');
          const spec = p.desiredActors.find((a) => a.nodeId === hits.actorNodeId);
          const nextId = spec?.ws.id ?? null;
          if (nextId !== hoveredCompId) setHoveredCompId(nextId);
        } else if (hits.furnComp) {
          setCursorStyle(p.spacePressed ? 'grab' : p.blueprintMode === 'build' ? 'move' : 'pointer');
          if (hits.furnComp.id !== hoveredCompId) setHoveredCompId(hits.furnComp.id);
        } else {
          setCursorStyle(p.spacePressed ? 'grab' : 'grab');
          if (hoveredCompId !== null) setHoveredCompId(null);
        }
        return;
      }

      if (action.kind === 'actor_drag') {
        const info = action.info;
        const dist = Math.hypot(e.clientX - info.startClientX, e.clientY - info.startClientY);
        if (!info.active && dist <= 7) return;
        if (!ground) return;

        const wx = ground.x / WORLD_SCALE;
        const wy = ground.z / WORLD_SCALE;

        if (!info.active) {
          info.active = true;
          const walk = actorWalkStatesRef.current.get(info.nodeId);
          if (walk) walk.isMoving = false;
          clickReactionMapRef.current.delete(info.nodeId);
        }

        const dxClient = e.clientX - info.lastClientX;
        info.velX = Math.max(-16, Math.min(16, info.velX * 0.52 + dxClient * 0.65));
        info.lastClientX = e.clientX;
        info.lastMoveTs = performance.now();
        info.worldX = wx;
        info.worldY = wy;

        const hit = resolveActorDropTarget(wx, wy);
        info.hoveredKind = hit.hoveredKind;
        info.hoveredZone = hit.hoveredZone;
        info.hoveredCompId = hit.hoveredCompId;
        info.hoveredLabel = hit.hoveredLabel;

        const nextZoneId = hit.hoveredZone?.id ?? null;
        if (nextZoneId !== dropHighlightZoneId) {
          setDropHighlightZoneId(nextZoneId);
        }
        setActorDragUi((prev) =>
          prev &&
          prev.nodeId === info.nodeId &&
          prev.label === hit.hoveredLabel &&
          prev.kind === hit.hoveredKind
            ? prev
            : { nodeId: info.nodeId, label: hit.hoveredLabel, kind: hit.hoveredKind },
        );
        return;
      }

      const dxScreen = e.clientX - action.startClientX;
      const dyScreen = e.clientY - action.startClientY;

      if (action.kind === 'orbit') {
        if (!action.moved && Math.hypot(dxScreen, dyScreen) > 5) {
          action.moved = true;
          setCursorStyle('grabbing');
        }
        if (action.moved) {
          camTargetRef.current.azimuth = action.startAzimuth - dxScreen * 0.0065;
          camTargetRef.current.polar = Math.max(
            MIN_POLAR,
            Math.min(MAX_POLAR, action.startPolar - dyScreen * 0.0055),
          );
        }
        return;
      }

      if (action.kind === 'pan') {
        if (!action.moved && Math.hypot(dxScreen, dyScreen) > 5) {
          action.moved = true;
          setCursorStyle('grabbing');
        }
        if (action.moved && ground) {
          const deltaX = action.lastGround.x - ground.x;
          const deltaZ = action.lastGround.z - ground.z;
          // Clamp per-step pan to prevent grazing-angle ray spikes
          const clampedX = Math.max(-2.5, Math.min(2.5, deltaX));
          const clampedZ = Math.max(-2.5, Math.min(2.5, deltaZ));
          camTargetRef.current.targetX += clampedX;
          camTargetRef.current.targetZ += clampedZ;
          action.lastGround.set(ground.x + clampedX, 0, ground.z + clampedZ);
        }
        return;
      }

      if (action.kind === 'comp_move') {
        if (!action.moved && Math.hypot(dxScreen, dyScreen) > 5) {
          action.moved = true;
        }
        if (!action.moved || !ground) return;

        const grid = p.floorplan.grid_size || 20;
        const gPxX = ground.x / WORLD_SCALE;
        const gPxY = ground.z / WORLD_SCALE;
        const nextX = snapToGrid(gPxX - action.grabOffsetX, grid);
        const nextY = snapToGrid(gPxY - action.grabOffsetY, grid);

        if (nextX !== action.lastX || nextY !== action.lastY) {
          action.lastX = nextX;
          action.lastY = nextY;

          // Directly translate the 3D group at 60fps without geometry rebuild!
          const obj = compObjectMapRef.current.get(action.comp.id);
          if (obj) {
            obj.position.set(
              (nextX + action.comp.w * 0.5) * WORLD_SCALE,
              0,
              (nextY + action.comp.h * 0.5) * WORLD_SCALE,
            );
          }

          // If moving a workstation, let its seated actor ride smoothly in the chair
          if (action.comp.type === 'workstation' && action.comp.bind_node_id) {
            const walk = actorWalkStatesRef.current.get(action.comp.bind_node_id);
            const loc = employeeLocations[action.comp.bind_node_id];
            if (walk && (!loc || loc.kind === 'workstation')) {
              const rot = normalizeRotation(action.comp.rotation);
              const rad = (rot * Math.PI) / 180;
              const furnScale = Math.min(
                action.comp.w / 140,
                Math.max(0.7, (action.comp.h - 26) / 92),
                1.15,
              );
              const chairOffset = 26 * furnScale;
              walk.x = nextX + action.comp.w * 0.5 - chairOffset * Math.sin(rad);
              walk.y = nextY + action.comp.h * 0.5 + chairOffset * Math.cos(rad);
              walk.targetX = walk.x;
              walk.targetY = walk.y;
              walk.isMoving = false;
            }
            const hitZone = findContainingRoomZone(
              { x: nextX, y: nextY, w: action.comp.w, h: action.comp.h },
              p.floorplan.components,
            );
            const nextZoneId = hitZone?.id ?? null;
            if (nextZoneId !== dropHighlightZoneId) setDropHighlightZoneId(nextZoneId);
          }
        }
        return;
      }

      if (action.kind === 'shell_resize') {
        if (!action.moved && Math.hypot(dxScreen, dyScreen) > 5) {
          action.moved = true;
        }
        if (!action.moved || !ground) return;

        const dxWorld = ground.x / WORLD_SCALE - action.startGroundX;
        const dyWorld = ground.z / WORLD_SCALE - action.startGroundY;
        const orig = action.origShell;
        let nextX = orig.x;
        let nextY = orig.y;
        let nextW = orig.w;
        let nextH = orig.h;

        if (action.edge === 'e') {
          nextW = Math.max(MIN_SHELL_W, snapToGrid(orig.w + dxWorld, SHELL_SNAP_UNIT));
        } else if (action.edge === 'w') {
          const rightWall = orig.x + orig.w;
          const rawX = snapToGrid(orig.x + dxWorld, SHELL_SNAP_UNIT);
          nextX = Math.min(rightWall - MIN_SHELL_W, rawX);
          nextW = rightWall - nextX;
        } else if (action.edge === 's') {
          nextH = Math.max(MIN_SHELL_H, snapToGrid(orig.h + dyWorld, SHELL_SNAP_UNIT));
        } else if (action.edge === 'n') {
          const bottomWall = orig.y + orig.h;
          const rawY = snapToGrid(orig.y + dyWorld, SHELL_SNAP_UNIT);
          nextY = Math.min(bottomWall - MIN_SHELL_H, rawY);
          nextH = bottomWall - nextY;
        }

        const nextShell: FloorplanDocument['shell'] = {
          x: nextX,
          y: nextY,
          w: nextW,
          h: nextH,
          entrance_x: clampShellEntranceX(nextX, nextW, orig.entrance_x),
        };
        if (
          nextShell.x !== action.lastShell.x ||
          nextShell.y !== action.lastShell.y ||
          nextShell.w !== action.lastShell.w ||
          nextShell.h !== action.lastShell.h
        ) {
          action.lastShell = nextShell;
          setDraftShell(nextShell);
        }
      }
    },
    [
      dropHighlightZoneId,
      employeeLocations,
      hoveredCompId,
      intersectGroundPlane,
      raycastHitTargets,
      resolveActorDropTarget,
    ],
  );

  const handlePointerUp = useCallback(
    (e: React.PointerEvent<HTMLDivElement>) => {
      const el = containerRef.current;
      if (el && el.hasPointerCapture(e.pointerId)) {
        el.releasePointerCapture(e.pointerId);
      }

      const action = pointerActionRef.current;
      pointerActionRef.current = null;
      setCursorStyle('grab');
      if (!action) return;

      const p = propsRef.current;

      // Right-click (< 5px drag) -> Context Menu
      if (action.kind === 'orbit') {
        if (!action.moved && action.button === 2) {
          const hits = raycastHitTargets(e.clientX, e.clientY);
          let ctxComp: FloorplanComponent | null = null;
          if (hits.actorNodeId) {
            const spec = p.desiredActors.find((a) => a.nodeId === hits.actorNodeId);
            if (spec) {
              ctxComp = spec.ws;
              p.onSelectNode?.(spec.nodeId);
            }
          }
          if (!ctxComp) ctxComp = hits.furnComp ?? hits.zoneComp;

          if (ctxComp && p.onContextMenuComponent) {
            p.onSelectComponent(ctxComp);
            p.onContextMenuComponent(ctxComp, e.clientX, e.clientY);
          } else if (p.onContextMenuCanvas) {
            const ground = intersectGroundPlane(e.clientX, e.clientY);
            const wx = ground ? Math.round(ground.x / WORLD_SCALE) : 400;
            const wy = ground ? Math.round(ground.z / WORLD_SCALE) : 300;
            p.onContextMenuCanvas(wx, wy, e.clientX, e.clientY);
          }
        }
        return;
      }

      // Pan ended (or crisp click on component / empty floor)
      if (action.kind === 'pan') {
        if (!action.moved) {
          if (action.clickedComp) {
            const comp = action.clickedComp;
            p.onSelectComponent(comp);
            if (comp.type === 'workstation' && comp.bind_node_id) {
              p.onSelectNode?.(comp.bind_node_id);
            }
            const now = performance.now();
            if (
              lastClickRef.current &&
              lastClickRef.current.compId === comp.id &&
              now - lastClickRef.current.ts < 330
            ) {
              lastClickRef.current = null;
              p.onDoubleClickComponent?.(comp);
            } else {
              lastClickRef.current = { compId: comp.id, ts: now };
              if (p.blueprintMode === 'run') {
                p.onActivateComponent(comp);
              }
            }
          } else {
            p.onSelectComponent(null);
            lastClickRef.current = null;
          }
        }
        return;
      }

      // RUN-Mode Actor Pick-Up Drag ended
      if (action.kind === 'actor_drag') {
        const info = action.info;
        setActorDragUi(null);
        setDropHighlightZoneId(null);

        if (!info.active) {
          // Short clean click on actor -> select + trigger click poke + double-click opens chat
          p.onSelectComponent(info.ws);
          p.onSelectNode?.(info.nodeId);

          const now = performance.now();
          if (
            lastClickRef.current &&
            lastClickRef.current.compId === info.ws.id &&
            now - lastClickRef.current.ts < 330
          ) {
            lastClickRef.current = null;
            p.onDoubleClickComponent?.(info.ws);
            return;
          }
          lastClickRef.current = { compId: info.ws.id, ts: now };

          const av = resolveAvatarSelection(info.ws.custom_props, avatarBindings, info.nodeId);
          const boundPack = av.spritePackId ? (p.spritePackMap.get(av.spritePackId) ?? null) : null;
          if (
            boundPack?.clips.click &&
            p.spriteClipUrls[makeClipUrlKey(boundPack.id, 'click')]
          ) {
            const clickClip = boundPack.clips.click;
            const durMs = Math.max(
              450,
              Math.min(
                8000,
                Math.round(
                  (Math.max(1, clickClip.frameCount) / Math.max(1, clickClip.fps || 12)) * 1000,
                ),
              ),
            );
            clickReactionMapRef.current.set(info.nodeId, Date.now() + durMs);
            setClickReactionVer((v) => v + 1);
          }
          return;
        }

        // Snap walk state origin to exact 3D drop point so actor glides cleanly into seat
        const walk = actorWalkStatesRef.current.get(info.nodeId);
        if (walk) {
          walk.x = info.worldX;
          walk.y = info.worldY;
          walk.targetX = info.worldX;
          walk.targetY = info.worldY;
          walk.isMoving = false;
        }

        const dropKind: EmployeeLocationKind = info.hoveredKind ?? 'workstation';
        const dropLabel =
          dropKind === 'meeting'
            ? '前往会议室'
            : dropKind === 'coffee'
              ? '去茶水间'
              : '返回工位';

        p.onDropActorToLocation?.(
          info.nodeId,
          {
            kind: dropKind,
            targetCompId: info.hoveredCompId,
            label: dropLabel,
          },
          info.hoveredZone,
        );
        return;
      }

      // BUILD-Mode Component Move ended
      if (action.kind === 'comp_move') {
        setDropHighlightZoneId(null);
        if (
          action.moved &&
          (action.lastX !== action.comp.x || action.lastY !== action.comp.y)
        ) {
          const droppedInZone =
            action.comp.type === 'workstation'
              ? findContainingRoomZone(
                  {
                    x: action.lastX,
                    y: action.lastY,
                    w: action.comp.w,
                    h: action.comp.h,
                  },
                  p.floorplan.components,
                )
              : null;
          p.onCommitComponentTransform(
            action.comp.id,
            { x: action.lastX, y: action.lastY },
            { droppedInZone, prevZone: action.prevZone },
          );
        }
        return;
      }

      // BUILD-Mode Shell Resize ended
      if (action.kind === 'shell_resize') {
        setDraftShell(null);
        if (
          action.moved &&
          (action.lastShell.x !== action.origShell.x ||
            action.lastShell.y !== action.origShell.y ||
            action.lastShell.w !== action.origShell.w ||
            action.lastShell.h !== action.origShell.h)
        ) {
          p.onCommitShellChange(action.lastShell);
        }
      }
    },
    [avatarBindings, intersectGroundPlane, raycastHitTargets],
  );

  const selectedCatalog = selectedComp ? getCatalogItem(selectedComp.type) : null;

  return (
    <div
      ref={containerRef}
      className={`three-stage-wrap ${blueprintMode === 'build' ? 'mode-build' : 'mode-run'}`}
      style={{ cursor: cursorStyle }}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerUp}
      onContextMenu={(e) => e.preventDefault()}
    >
      {/* Hardware-accelerated Three.js WebGL Viewport */}
      <div ref={canvasHostRef} className="three-canvas-host" />

      {/* Projected Frosted-Glass HTML Overlay Layer (Zero React re-render per frame!) */}
      <div className="three-overlay-layer">
        {/* Room Zone Minimalist Pills */}
        {zones.map((zone) => {
          const sp = zone.bind_space_id ? spaceMap.get(zone.bind_space_id) : undefined;
          const memberSuffix = sp ? ` · ${sp.space_id} (${sp.member_ids.length} 人)` : '';
          const isSelected = selectedComponentId === zone.id;
          const isDrop = dropHighlightZoneId === zone.id;
          return (
            <div
              key={`zpill_${zone.id}`}
              ref={(el) => {
                if (el) zonePillDomRef.current.set(zone.id, el);
                else zonePillDomRef.current.delete(zone.id);
              }}
              className={`three-zone-pill ${isSelected ? 'is-selected' : ''} ${isDrop ? 'is-drop' : ''}`}
              style={{ borderColor: isDrop || isSelected ? zone.accent || '#0284C7' : undefined }}
            >
              <span
                className="three-pill-dot"
                style={{ backgroundColor: zone.accent || '#0284C7' }}
              />
              <span>
                {zone.label}
                {memberSuffix}
              </span>
            </div>
          );
        })}

        {/* Workstation Minimalist Name & Status Pills */}
        {workstations.map((ws) => {
          const node = ws.bind_node_id ? nodeMap.get(ws.bind_node_id) : undefined;
          const phase = ws.bind_node_id ? activePhaseByNode[ws.bind_node_id] : undefined;
          const meta = resolveWorkstationStatusMeta(node, phase, showRawCodes);
          const profile = ws.bind_node_id
            ? getNodeDisplayProfile(ws.bind_node_id, node?.core_payload.essence)
            : null;
          const displayName =
            (ws.bind_node_id && avatarBindings[ws.bind_node_id]?.display_name) ||
            profile?.shortName ||
            ws.label;
          const isSelected =
            selectedComponentId === ws.id ||
            (Boolean(ws.bind_node_id) && selectedNodeId === ws.bind_node_id);

          return (
            <div
              key={`wspill_${ws.id}`}
              ref={(el) => {
                if (el) wsPillDomRef.current.set(ws.id, el);
                else wsPillDomRef.current.delete(ws.id);
              }}
              className={`three-ws-pill tone-${meta.tone} ${isSelected ? 'is-selected' : ''}`}
            >
              <span className="three-pill-dot" style={{ backgroundColor: meta.accent }} />
              <span className="three-ws-name">{displayName}</span>
              <span className="three-ws-sep">·</span>
              <span className="three-ws-status">{meta.chipText}</span>
            </div>
          );
        })}

        {/* Actor Floating Status Bubbles */}
        {desiredActors.map((spec) => (
          <div
            key={`abub_${spec.nodeId}`}
            ref={(el) => {
              if (el) actorBubbleDomRef.current.set(spec.nodeId, el);
              else actorBubbleDomRef.current.delete(spec.nodeId);
            }}
            className="three-actor-bubble"
            style={{ opacity: 0 }}
          >
            <span
              ref={(el) => {
                if (el) actorBubbleTextDomRef.current.set(spec.nodeId, el);
                else actorBubbleTextDomRef.current.delete(spec.nodeId);
              }}
            />
          </div>
        ))}

        {/* RUN-Mode Mid-Air Pick-Up Drop Target Badge */}
        {actorDragUi && (
          <div
            ref={dragBadgeDomRef}
            className={`three-drag-badge kind-${actorDragUi.kind}`}
            style={{ opacity: 0 }}
          >
            <span className="three-drag-badge-dot" />
            <span>{actorDragUi.label}</span>
          </div>
        )}

        {/* BUILD-Mode Floating Quick-Action Mini-Toolbar Above Selected 3D Component */}
        {blueprintMode === 'build' && selectedComp && (
          <div
            ref={buildToolbarDomRef}
            className="three-build-toolbar glass-pill"
            style={{ opacity: 0 }}
            onPointerDown={(e) => e.stopPropagation()}
          >
            {selectedCatalog?.rotatable && onRotateComponent && (
              <button
                type="button"
                className="three-tb-btn"
                onClick={() => onRotateComponent(selectedComp.id)}
                title="旋转 90° (R)"
              >
                <RotateCw size={12} />
                <span>旋转</span>
              </button>
            )}
            {onDuplicateComponent && (
              <button
                type="button"
                className="three-tb-btn"
                onClick={() => onDuplicateComponent(selectedComp.id)}
                title="复制组件"
              >
                <Copy size={12} />
                <span>复制</span>
              </button>
            )}
            {onInspectComponent && (
              <button
                type="button"
                className="three-tb-btn"
                onClick={() => onInspectComponent(selectedComp)}
                title="属性检查"
              >
                <Settings size={12} />
                <span>属性</span>
              </button>
            )}
            {onDeleteComponent && (
              <button
                type="button"
                className="three-tb-btn danger"
                onClick={() => onDeleteComponent(selectedComp.id)}
                title="删除组件 (Del)"
              >
                <Trash2 size={12} />
                <span>删除</span>
              </button>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
