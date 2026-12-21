// Fallout-Shelter-Style 2D Side-View Cutaway Multi-Floor Sanctuary Schema
// Persisted as an opaque JSON document in `khorad` via `GET/PUT /v1/ext/ui.shelter/default`
// and mirrored to `localStorage` under `khora_shelter_v1`. Zero Rust backend changes required.

export const SHELTER_EXT_NAMESPACE = 'ui.shelter';
export const SHELTER_EXT_KEY = 'default';
export const SHELTER_LOCAL_STORAGE_KEY = 'khora_shelter_v1';

// ==================== World-Space Layout Metrics (pixels) ====================

/** Width of 1 standard room slot unit */
export const SHELTER_SLOT_W = 240;
/** Width of the central elevator shaft connecting all floors */
export const SHELTER_ELEVATOR_W = 92;
/** Total floor-to-floor vertical pitch (room interior + structural slab) */
export const SHELTER_FLOOR_H = 196;
/** Architectural concrete/steel floor slab thickness */
export const SHELTER_SLAB_H = 18;
/** Thin dividing wall gap between adjacent rooms / shaft */
export const SHELTER_ROOM_GAP = 6;

/** Usable interior room height above the floor slab (178px) */
export const SHELTER_ROOM_INTERIOR_H = SHELTER_FLOOR_H - SHELTER_SLAB_H;
/** Outer building shell side padding */
export const SHELTER_OUTER_PAD_X = 28;
/** Top roof parapet / penthouse header height */
export const SHELTER_ROOF_H = 34;
/** Bottom structural foundation slab height */
export const SHELTER_FOUNDATION_H = 22;

// ==================== Core Types ====================

export type ShelterRoomKind =
  | 'office'    // 开放办公区（工位电脑桌）
  | 'meeting'   // 玻璃会议室（协作讨论/自动接力）
  | 'server'    // 中枢机房（海马体记忆柜）
  | 'approval'  // 安全审批室（门禁审批控台）
  | 'lounge'    // 茶水休息室（咖啡吧台/沙发）
  | 'bulletin'  // 任务公告展板（目标拆解/AI认领/进度看板）
  | 'lab';      // 独立研发室（可新建扩建）

export type ShelterWingSide = 'left' | 'right';

export interface ShelterRoom {
  id: string;
  floorIndex: number; // 0 = 1F (ground/main), 1 = 2F (upper), -1 = B1 (basement), 2 = 3F, etc.
  side: ShelterWingSide; // left or right wing of the central elevator shaft
  slotStart: number; // 0-based slot index outward from elevator (0 = directly adjacent to elevator!)
  slotSpan: number; // 1 or 2 (width in room units; 2-span = wide flagship room)
  kind: ShelterRoomKind;
  label: string;
  subtitle?: string;
  accent: string;
  bind_space_id?: string;
  capacity: number; // max comfortable resident spots
  lampOn?: boolean;
}

export interface ShelterDocument {
  schema_version: 1;
  title: string;
  /** Floors ordered top-to-bottom visually, stored by integer floorIndex (e.g. [1, 0]) */
  floors: number[];
  /** Max slot count on left & right wings (expandable infinitely) */
  leftSlots: number;
  rightSlots: number;
  rooms: ShelterRoom[];
  /** Which room each employee currently calls their home workstation room (nodeId -> roomId) */
  homeRoomByNode: Record<string, string>;
}

export interface ShelterRoomCatalogItem {
  kind: ShelterRoomKind;
  name: string;
  defaultSpan: number;
  defaultCapacity: number;
  accent: string;
  desc: string;
  icon: string;
}

export interface ShelterBounds {
  totalW: number;
  totalH: number;
  elevatorX: number;
  elevatorW: number;
  elevatorCenterX: number;
  leftWingX: number;
  leftWingW: number;
  rightWingX: number;
  rightWingW: number;
  roofH: number;
  foundationH: number;
  sortedFloors: number[];
  floorTopY: (floorIndex: number) => number;
  floorGroundY: (floorIndex: number) => number;
}

export interface ShelterRoomRect {
  x: number;
  y: number;
  w: number;
  h: number;
  groundY: number;
  /** X coordinate of the doorway facing the central elevator shaft */
  doorX: number;
}

export interface ShelterBuildSlot extends ShelterRoomRect {
  floorIndex: number;
  side: ShelterWingSide;
  slotStart: number;
  /** Contiguous unoccupied slots outward from slotStart (1, 2, ...) */
  maxAvailableSpan: number;
}

export interface ShelterAnchorPoint {
  x: number;
  y: number;
  facing: 'left' | 'right';
}

// ==================== Room Catalog ====================

export const SHELTER_ROOM_CATALOG: ShelterRoomCatalogItem[] = [
  {
    kind: 'office',
    name: '开放办公区',
    defaultSpan: 2,
    defaultCapacity: 4,
    accent: '#059669',
    desc: '双倍宽敞主创工位与电脑桌阵列，适合日常编程与任务执行',
    icon: '💻',
  },
  {
    kind: 'meeting',
    name: '玻璃会议室',
    defaultSpan: 2,
    defaultCapacity: 6,
    accent: '#0284C7',
    desc: '全景玻璃长桌与白板，支持多智能体协作讨论与自动接力',
    icon: '🗓️',
  },
  {
    kind: 'server',
    name: '团队资料库',
    defaultSpan: 1,
    defaultCapacity: 2,
    accent: '#7C3AED',
    desc: '团队共享资料与个人海马体记忆索引，支持维护人溯源与冷热衰减',
    icon: '📚',
  },
  {
    kind: 'approval',
    name: '安全审批室',
    defaultSpan: 1,
    defaultCapacity: 2,
    accent: '#D97706',
    desc: '高危工具门禁控制台与琥珀警报灯，把控关键操作审批',
    icon: '🛡️',
  },
  {
    kind: 'lounge',
    name: '茶水休息室',
    defaultSpan: 1,
    defaultCapacity: 3,
    accent: '#EA580C',
    desc: '意式咖啡吧台与暖光布艺沙发，供智能体小憩充电恢复活力',
    icon: '☕',
  },
  {
    kind: 'bulletin',
    name: '任务公告展板',
    defaultSpan: 1,
    defaultCapacity: 2,
    accent: '#0284C7',
    desc: '实体墙面任务展板，直观呈现公告目标、AI 认领与实时进度，点击进入全屏任务看板',
    icon: '📌',
  },
  {
    kind: 'lab',
    name: '独立研发室',
    defaultSpan: 1,
    defaultCapacity: 2,
    accent: '#0891B2',
    desc: '可自由扩建的专项实验舱，适合原型验证与独立深度攻关',
    icon: '🧪',
  },
];

const VALID_ROOM_KINDS = new Set<ShelterRoomKind>(
  SHELTER_ROOM_CATALOG.map((item) => item.kind),
);

const CATALOG_BY_KIND = new Map<ShelterRoomKind, ShelterRoomCatalogItem>(
  SHELTER_ROOM_CATALOG.map((item) => [item.kind, item]),
);

export function getShelterRoomCatalogItem(kind: ShelterRoomKind): ShelterRoomCatalogItem {
  return CATALOG_BY_KIND.get(kind) ?? SHELTER_ROOM_CATALOG[0];
}

// ==================== Default Sanctuary ====================

export function createDefaultShelter(): ShelterDocument {
  return {
    schema_version: 1,
    title: 'Khora 多层工作楼',
    floors: [1, 0],
    leftSlots: 2,
    rightSlots: 2,
    rooms: [
      {
        id: 'room_meeting',
        floorIndex: 1,
        side: 'left',
        slotStart: 0,
        slotSpan: 2,
        kind: 'meeting',
        label: '玻璃会议室',
        subtitle: '协作讨论 · 自动接力',
        bind_space_id: 'sp_team',
        accent: '#0284C7',
        capacity: 6,
        lampOn: true,
      },
      {
        id: 'room_server',
        floorIndex: 1,
        side: 'right',
        slotStart: 0,
        slotSpan: 1,
        kind: 'server',
        label: '团队资料库',
        subtitle: '共享资料 · 记忆索引',
        accent: '#7C3AED',
        capacity: 2,
        lampOn: true,
      },
      {
        id: 'room_approval',
        floorIndex: 1,
        side: 'right',
        slotStart: 1,
        slotSpan: 1,
        kind: 'approval',
        label: '安全审批室',
        subtitle: '高危工具门禁',
        accent: '#D97706',
        capacity: 2,
        lampOn: true,
      },
      {
        id: 'room_office',
        floorIndex: 0,
        side: 'left',
        slotStart: 0,
        slotSpan: 2,
        kind: 'office',
        label: '开放办公区',
        subtitle: '主创研发工位',
        bind_space_id: 'sp_global',
        accent: '#059669',
        capacity: 4,
        lampOn: true,
      },
      {
        id: 'room_lounge',
        floorIndex: 0,
        side: 'right',
        slotStart: 0,
        slotSpan: 1,
        kind: 'lounge',
        label: '茶水休息室',
        subtitle: '意式咖啡与休憩',
        accent: '#EA580C',
        capacity: 3,
        lampOn: true,
      },
      {
        id: 'room_bulletin',
        floorIndex: 0,
        side: 'right',
        slotStart: 1,
        slotSpan: 1,
        kind: 'bulletin',
        label: '任务公告展板',
        subtitle: '公告目标与任务进度',
        accent: '#0284C7',
        capacity: 2,
        lampOn: true,
      },
    ],
    homeRoomByNode: {
      n_deepseek: 'room_office',
      n_gpt: 'room_office',
      n_claude: 'room_office',
      n_gemini: 'room_office',
    },
  };
}

// ==================== Geometry & Layout Helpers ====================

export function getFloorLabel(floorIndex: number): string {
  return floorIndex >= 0 ? `${floorIndex + 1}F` : `B${Math.abs(floorIndex)}`;
}

export function getFloorTitle(floorIndex: number): string {
  const code = getFloorLabel(floorIndex);
  if (floorIndex === 1) return `${code} 协作中枢层`;
  if (floorIndex === 0) return `${code} 核心研发层`;
  if (floorIndex > 1) return `${code} 高层扩展层`;
  return `${code} 地下扩展层`;
}

function getSortedFloors(floors: number[]): number[] {
  const unique = Array.from(
    new Set(
      floors
        .filter((f) => typeof f === 'number' && Number.isFinite(f))
        .map((f) => Math.round(f)),
    ),
  );
  if (unique.length === 0) return [1, 0];
  return unique.sort((a, b) => b - a);
}

function computeWingWidth(slotCount: number): number {
  const n = Math.max(1, Math.round(slotCount));
  return n * SHELTER_SLOT_W + (n - 1) * SHELTER_ROOM_GAP;
}

export function getShelterBounds(doc: ShelterDocument): ShelterBounds {
  const sortedFloors = getSortedFloors(doc.floors);
  const leftSlots = Math.max(1, Math.round(doc.leftSlots || 1));
  const rightSlots = Math.max(1, Math.round(doc.rightSlots || 1));

  const leftWingX = SHELTER_OUTER_PAD_X;
  const leftWingW = computeWingWidth(leftSlots);
  const elevatorX = leftWingX + leftWingW + SHELTER_ROOM_GAP;
  const elevatorW = SHELTER_ELEVATOR_W;
  const elevatorCenterX = elevatorX + elevatorW / 2;
  const rightWingX = elevatorX + elevatorW + SHELTER_ROOM_GAP;
  const rightWingW = computeWingWidth(rightSlots);

  const totalW = rightWingX + rightWingW + SHELTER_OUTER_PAD_X;
  const totalH =
    SHELTER_ROOF_H + sortedFloors.length * SHELTER_FLOOR_H + SHELTER_FOUNDATION_H;

  const rowIndexByFloor = new Map<number, number>();
  sortedFloors.forEach((f, idx) => {
    rowIndexByFloor.set(f, idx);
  });

  const floorTopY = (floorIndex: number): number => {
    const idx = rowIndexByFloor.get(floorIndex);
    if (idx !== undefined) {
      return SHELTER_ROOF_H + idx * SHELTER_FLOOR_H;
    }
    const topFloor = sortedFloors[0] ?? 0;
    return SHELTER_ROOF_H + (topFloor - floorIndex) * SHELTER_FLOOR_H;
  };

  const floorGroundY = (floorIndex: number): number => {
    return floorTopY(floorIndex) + SHELTER_ROOM_INTERIOR_H;
  };

  return {
    totalW,
    totalH,
    elevatorX,
    elevatorW,
    elevatorCenterX,
    leftWingX,
    leftWingW,
    rightWingX,
    rightWingW,
    roofH: SHELTER_ROOF_H,
    foundationH: SHELTER_FOUNDATION_H,
    sortedFloors,
    floorTopY,
    floorGroundY,
  };
}

function computeSlotRect(
  bounds: ShelterBounds,
  floorIndex: number,
  side: ShelterWingSide,
  slotStart: number,
  slotSpan: number,
): ShelterRoomRect {
  const span = Math.max(1, Math.round(slotSpan));
  const start = Math.max(0, Math.round(slotStart));
  const slotStep = SHELTER_SLOT_W + SHELTER_ROOM_GAP;
  const w = span * SHELTER_SLOT_W + (span - 1) * SHELTER_ROOM_GAP;
  const y = bounds.floorTopY(floorIndex);
  const h = SHELTER_ROOM_INTERIOR_H;
  const groundY = y + h;

  const doorInset = 26;
  if (side === 'right') {
    const x = bounds.rightWingX + start * slotStep;
    return { x, y, w, h, groundY, doorX: x + doorInset };
  }

  // Left wing grows outward to the left from the central elevator shaft
  const rightEdge = bounds.elevatorX - SHELTER_ROOM_GAP - start * slotStep;
  const x = rightEdge - w;
  return { x, y, w, h, groundY, doorX: x + w - doorInset };
}

export function getRoomRect(doc: ShelterDocument, room: ShelterRoom): ShelterRoomRect {
  const bounds = getShelterBounds(doc);
  return computeSlotRect(bounds, room.floorIndex, room.side, room.slotStart, room.slotSpan);
}

function buildOccupiedSlotSet(rooms: ShelterRoom[]): Set<string> {
  const occupied = new Set<string>();
  for (const room of rooms) {
    const span = Math.max(1, Math.round(room.slotSpan));
    for (let offset = 0; offset < span; offset += 1) {
      occupied.add(`${room.floorIndex}:${room.side}:${room.slotStart + offset}`);
    }
  }
  return occupied;
}

export function getEmptyBuildSlots(doc: ShelterDocument): ShelterBuildSlot[] {
  const bounds = getShelterBounds(doc);
  const occupied = buildOccupiedSlotSet(doc.rooms);
  const leftSlots = Math.max(1, Math.round(doc.leftSlots || 1));
  const rightSlots = Math.max(1, Math.round(doc.rightSlots || 1));
  const slots: ShelterBuildSlot[] = [];

  for (const floorIndex of bounds.sortedFloors) {
    const sides: Array<{ side: ShelterWingSide; count: number }> = [
      { side: 'left', count: leftSlots },
      { side: 'right', count: rightSlots },
    ];
    for (const { side, count } of sides) {
      for (let slotStart = 0; slotStart < count; slotStart += 1) {
        if (occupied.has(`${floorIndex}:${side}:${slotStart}`)) continue;
        let maxAvailableSpan = 1;
        while (
          slotStart + maxAvailableSpan < count &&
          !occupied.has(`${floorIndex}:${side}:${slotStart + maxAvailableSpan}`)
        ) {
          maxAvailableSpan += 1;
        }
        const rect = computeSlotRect(bounds, floorIndex, side, slotStart, 1);
        slots.push({
          floorIndex,
          side,
          slotStart,
          ...rect,
          maxAvailableSpan,
        });
      }
    }
  }

  return slots;
}

/**
 * Computes evenly spaced standing / workstation X anchors inside a room,
 * standing cleanly on the room's floor (`y = groundY`) with margins away from walls and doorway.
 */
export function getRoomSlotPositions(
  doc: ShelterDocument,
  room: ShelterRoom,
  count: number,
): ShelterAnchorPoint[] {
  const n = Math.max(0, Math.round(count));
  if (n === 0) return [];

  const rect = getRoomRect(doc, room);
  const doorMargin = Math.min(54, rect.w * 0.22);
  const farWallMargin = Math.min(44, rect.w * 0.18);

  const minX =
    room.side === 'right' ? rect.x + doorMargin : rect.x + farWallMargin;
  const maxX =
    room.side === 'right' ? rect.x + rect.w - farWallMargin : rect.x + rect.w - doorMargin;

  const safeMin = Math.min(minX, maxX);
  const safeMax = Math.max(minX, maxX);
  const midX = (safeMin + safeMax) / 2;

  if (n === 1) {
    return [
      {
        x: Math.round(midX),
        y: rect.groundY,
        facing: room.side === 'left' ? 'right' : 'left',
      },
    ];
  }

  const points: ShelterAnchorPoint[] = [];
  for (let i = 0; i < n; i += 1) {
    const t = i / (n - 1);
    const x = Math.round(safeMin + t * (safeMax - safeMin));
    // Face inward toward room center / collaborators
    const facing: 'left' | 'right' = x <= midX ? 'right' : 'left';
    points.push({ x, y: rect.groundY, facing });
  }
  return points;
}

// ==================== Expansion & Mutation Helpers ====================

export function addFloorToShelter(
  doc: ShelterDocument,
  direction: 'up' | 'down',
): ShelterDocument {
  const sorted = getSortedFloors(doc.floors);
  const nextFloorIndex =
    direction === 'up'
      ? (sorted[0] ?? 0) + 1
      : (sorted[sorted.length - 1] ?? 0) - 1;
  const nextFloors = getSortedFloors([...sorted, nextFloorIndex]);
  return {
    ...doc,
    floors: nextFloors,
  };
}

export function expandShelterWings(
  doc: ShelterDocument,
  side: ShelterWingSide,
): ShelterDocument {
  if (side === 'left') {
    return {
      ...doc,
      leftSlots: Math.max(1, Math.round(doc.leftSlots || 1)) + 1,
    };
  }
  return {
    ...doc,
    rightSlots: Math.max(1, Math.round(doc.rightSlots || 1)) + 1,
  };
}

export interface AddRoomOptions {
  span?: number;
  label?: string;
  subtitle?: string;
  accent?: string;
  bind_space_id?: string;
  capacity?: number;
}

export function addRoomToShelter(
  doc: ShelterDocument,
  floorIndex: number,
  side: ShelterWingSide,
  slotStart: number,
  kind: ShelterRoomKind,
  options?: AddRoomOptions,
): ShelterDocument {
  const catalog = getShelterRoomCatalogItem(kind);
  const start = Math.max(0, Math.round(slotStart));
  const wingLimit = Math.max(
    1,
    Math.round(side === 'left' ? doc.leftSlots : doc.rightSlots),
  );
  if (start >= wingLimit) return doc;

  const occupied = buildOccupiedSlotSet(doc.rooms);
  if (occupied.has(`${floorIndex}:${side}:${start}`)) {
    return doc;
  }

  // Count how many contiguous empty slots exist starting from `start`
  let maxSpan = 1;
  while (
    start + maxSpan < wingLimit &&
    !occupied.has(`${floorIndex}:${side}:${start + maxSpan}`)
  ) {
    maxSpan += 1;
  }

  const desiredSpan = Math.max(1, Math.round(options?.span ?? catalog.defaultSpan));
  const effectiveSpan = Math.min(desiredSpan, maxSpan);

  const sameKindCount = doc.rooms.filter((r) => r.kind === kind).length;
  const defaultLabel =
    sameKindCount === 0 ? catalog.name : `${catalog.name} #${sameKindCount + 1}`;
  const defaultCapacity =
    effectiveSpan >= catalog.defaultSpan
      ? catalog.defaultCapacity
      : Math.max(2, Math.round((catalog.defaultCapacity * effectiveSpan) / catalog.defaultSpan));

  const id = `room_${kind}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 5)}`;

  const newRoom: ShelterRoom = {
    id,
    floorIndex: Math.round(floorIndex),
    side,
    slotStart: start,
    slotSpan: effectiveSpan,
    kind,
    label: options?.label?.trim() || defaultLabel,
    subtitle: options?.subtitle?.trim() || catalog.desc.slice(0, 14),
    accent: options?.accent?.trim() || catalog.accent,
    bind_space_id: options?.bind_space_id,
    capacity: Math.max(1, Math.round(options?.capacity ?? defaultCapacity)),
    lampOn: true,
  };

  const floors = getSortedFloors([...doc.floors, newRoom.floorIndex]);

  return {
    ...doc,
    floors,
    rooms: [...doc.rooms, newRoom],
  };
}

export function removeRoomFromShelter(
  doc: ShelterDocument,
  roomId: string,
): ShelterDocument {
  const nextRooms = doc.rooms.filter((r) => r.id !== roomId);
  if (nextRooms.length === doc.rooms.length) return doc;

  const fallbackRoomId =
    nextRooms.find((r) => r.kind === 'office')?.id ?? nextRooms[0]?.id;

  const nextHome: Record<string, string> = {};
  for (const [nodeId, assignedRoomId] of Object.entries(doc.homeRoomByNode)) {
    if (assignedRoomId !== roomId) {
      nextHome[nodeId] = assignedRoomId;
    } else if (fallbackRoomId) {
      nextHome[nodeId] = fallbackRoomId;
    }
  }

  return {
    ...doc,
    rooms: nextRooms,
    homeRoomByNode: nextHome,
  };
}

// ==================== Normalization & Local Persistence ====================

export function normalizeShelterDocument(raw: unknown): ShelterDocument | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const rec = raw as Record<string, unknown>;
  if (!Array.isArray(rec.floors) || !Array.isArray(rec.rooms)) return null;

  const rawFloors = rec.floors
    .filter((f): f is number => typeof f === 'number' && Number.isFinite(f))
    .map((f) => Math.round(f));
  if (rawFloors.length === 0) return null;

  let leftSlots =
    typeof rec.leftSlots === 'number' && Number.isFinite(rec.leftSlots)
      ? Math.max(1, Math.min(16, Math.round(rec.leftSlots)))
      : 2;
  let rightSlots =
    typeof rec.rightSlots === 'number' && Number.isFinite(rec.rightSlots)
      ? Math.max(1, Math.min(16, Math.round(rec.rightSlots)))
      : 2;

  const seenIds = new Set<string>();
  const occupied = new Set<string>();
  const rooms: ShelterRoom[] = [];
  const floorSet = new Set<number>(rawFloors);

  for (const item of rec.rooms) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue;
    const r = item as Record<string, unknown>;
    const id = typeof r.id === 'string' && r.id.trim() ? r.id.trim() : '';
    if (!id || seenIds.has(id)) continue;

    const kindRaw = typeof r.kind === 'string' ? (r.kind.trim() as ShelterRoomKind) : 'office';
    const kind: ShelterRoomKind = VALID_ROOM_KINDS.has(kindRaw) ? kindRaw : 'office';
    const catalog = getShelterRoomCatalogItem(kind);

    const floorIndex =
      typeof r.floorIndex === 'number' && Number.isFinite(r.floorIndex)
        ? Math.round(r.floorIndex)
        : 0;
    const side: ShelterWingSide = r.side === 'right' ? 'right' : 'left';
    const slotStart =
      typeof r.slotStart === 'number' && Number.isFinite(r.slotStart)
        ? Math.max(0, Math.round(r.slotStart))
        : 0;
    const slotSpan =
      typeof r.slotSpan === 'number' && Number.isFinite(r.slotSpan)
        ? Math.max(1, Math.min(4, Math.round(r.slotSpan)))
        : catalog.defaultSpan;

    // Skip colliding rooms so corrupted snapshots never overlap visually
    let collides = false;
    for (let offset = 0; offset < slotSpan; offset += 1) {
      if (occupied.has(`${floorIndex}:${side}:${slotStart + offset}`)) {
        collides = true;
        break;
      }
    }
    if (collides) continue;

    for (let offset = 0; offset < slotSpan; offset += 1) {
      occupied.add(`${floorIndex}:${side}:${slotStart + offset}`);
    }

    seenIds.add(id);
    floorSet.add(floorIndex);
    if (side === 'left') {
      leftSlots = Math.max(leftSlots, slotStart + slotSpan);
    } else {
      rightSlots = Math.max(rightSlots, slotStart + slotSpan);
    }

    rooms.push({
      id,
      floorIndex,
      side,
      slotStart,
      slotSpan,
      kind,
      label:
        typeof r.label === 'string' && r.label.trim() ? r.label.trim() : catalog.name,
      subtitle:
        typeof r.subtitle === 'string' && r.subtitle.trim()
          ? r.subtitle.trim()
          : undefined,
      accent:
        typeof r.accent === 'string' && r.accent.trim()
          ? r.accent.trim()
          : catalog.accent,
      bind_space_id:
        typeof r.bind_space_id === 'string' && r.bind_space_id.trim()
          ? r.bind_space_id.trim()
          : undefined,
      capacity:
        typeof r.capacity === 'number' && Number.isFinite(r.capacity)
          ? Math.max(1, Math.round(r.capacity))
          : catalog.defaultCapacity,
      lampOn: typeof r.lampOn === 'boolean' ? r.lampOn : true,
    });
  }

  // Auto-populate the dedicated Mission Bulletin room into the default empty 1F right bay
  // for existing persisted layouts that predate the bulletin room kind.
  const hasBulletinRoom = rooms.some((r) => r.kind === 'bulletin');
  if (
    !hasBulletinRoom &&
    floorSet.has(0) &&
    rightSlots >= 2 &&
    !occupied.has('0:right:1') &&
    !seenIds.has('room_bulletin')
  ) {
    occupied.add('0:right:1');
    seenIds.add('room_bulletin');
    rooms.push({
      id: 'room_bulletin',
      floorIndex: 0,
      side: 'right',
      slotStart: 1,
      slotSpan: 1,
      kind: 'bulletin',
      label: '任务公告展板',
      subtitle: '公告目标与任务进度',
      accent: '#0284C7',
      capacity: 2,
      lampOn: true,
    });
  }

  const validRoomIds = new Set(rooms.map((r) => r.id));
  const homeRoomByNode: Record<string, string> = {};
  if (
    rec.homeRoomByNode &&
    typeof rec.homeRoomByNode === 'object' &&
    !Array.isArray(rec.homeRoomByNode)
  ) {
    for (const [nodeId, roomId] of Object.entries(
      rec.homeRoomByNode as Record<string, unknown>,
    )) {
      if (
        nodeId.trim() &&
        typeof roomId === 'string' &&
        validRoomIds.has(roomId.trim())
      ) {
        homeRoomByNode[nodeId.trim()] = roomId.trim();
      }
    }
  }

  return {
    schema_version: 1,
    title:
      typeof rec.title === 'string' && rec.title.trim()
        ? rec.title.trim()
        : 'Khora 多层工作楼',
    floors: getSortedFloors(Array.from(floorSet)),
    leftSlots,
    rightSlots,
    rooms,
    homeRoomByNode,
  };
}

export function loadLocalShelter(): ShelterDocument {
  try {
    const raw = localStorage.getItem(SHELTER_LOCAL_STORAGE_KEY);
    if (!raw) return createDefaultShelter();
    const parsed: unknown = JSON.parse(raw);
    const normalized = normalizeShelterDocument(parsed);
    return normalized ?? createDefaultShelter();
  } catch {
    return createDefaultShelter();
  }
}

export function saveLocalShelter(doc: ShelterDocument): void {
  try {
    localStorage.setItem(SHELTER_LOCAL_STORAGE_KEY, JSON.stringify(doc));
  } catch {
    // ignore storage quota errors
  }
}
