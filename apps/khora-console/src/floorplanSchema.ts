// First-Class Extensible Spatial Component Schema for Khora Architectural Room Floorplan
// Persisted as an opaque JSON document in `khorad` via `GET/PUT /v1/ext/ui.floorplan/default`

export const FLOORPLAN_EXT_NAMESPACE = 'ui.floorplan';
export const FLOORPLAN_EXT_KEY = 'default';
export const FLOORPLAN_LOCAL_STORAGE_KEY = 'khora_floorplan_v3';
const FLOORPLAN_LOCAL_STORAGE_KEY_V2 = 'khora_floorplan_v2';

export const MIN_SHELL_W = 560;
export const MIN_SHELL_H = 400;
export const SHELL_SNAP_UNIT = 40;

export function clampShellEntranceX(x: number, w: number, entranceX: number): number {
  const minE = x + 100;
  const maxE = x + w - 100;
  if (minE > maxE) return Math.round(x + w / 2);
  return Math.max(minE, Math.min(maxE, Math.round(entranceX)));
}

export type FloorMaterial = 'wood' | 'carpet' | 'tile' | 'tech';
export type ComponentRotation = 0 | 90 | 180 | 270;

export type FloorplanComponentType =
  | 'room_zone'       // Interior zoned room with real floor material, frosted glass partition & space binding
  | 'workstation'     // Modern top-down office desk + swivel chair + curved monitor + live agent nameplate
  | 'meeting_table'   // Sleek oval conference table + 6 swivel chairs + live handoff holographic hub
  | 'memory_vault'    // Glass-front hippocampal server/archive rack with hot/warm/cold telemetry
  | 'approval_beacon' // Security/reception guardrail console with amber op=404 pulse radar
  | 'lounge_sofa'     // Modern Scandinavian fabric sofa + coffee table + rug (interactive rest/wake)
  | 'plant_decor'     // Lush top-down potted monstera / fiddle-leaf fig architectural plant (interactive rustle)
  | 'coffee_bar'      // Modern top-down espresso counter + steam wisps + mug tray (interactive m_01 boost)
  | 'whiteboard'      // Standing studio glass memo board with sticky notes (interactive mem_scope=2 pin)
  | 'partition_wall'  // Architectural wood-slat & frosted-glass room divider (resizable & rotatable)
  | 'lamp_floor';     // Minimalist ambient floor lamp with toggleable warm radial glow pool

export interface FloorplanComponent {
  id: string;
  type: FloorplanComponentType;
  label: string;
  x: number;
  y: number;
  w: number;
  h: number;
  rotation?: ComponentRotation;
  floor_material?: FloorMaterial;
  bind_node_id?: string;
  bind_space_id?: string;
  accent?: string;
  custom_props?: Record<string, unknown>;
}

export interface FloorplanShell {
  x: number;
  y: number;
  w: number;
  h: number;
  entrance_x: number;
}

export interface FloorplanDocument {
  schema_version: 1;
  title: string;
  grid_size: number;
  shell: FloorplanShell;
  components: FloorplanComponent[];
}

export interface FloorMaterialMeta {
  id: FloorMaterial;
  name: string;
  swatchLight: string;
  swatchDark: string;
  desc: string;
}

export const FLOOR_MATERIALS: FloorMaterialMeta[] = [
  {
    id: 'wood',
    name: '原木地板',
    swatchLight: '#DFC5A2',
    swatchDark: '#47392C',
    desc: '北欧暖橡木错缝拼花地板，适合开放办公区',
  },
  {
    id: 'carpet',
    name: '商务地毯',
    swatchLight: '#C5D3E0',
    swatchDark: '#253347',
    desc: '现代岩蓝编织静音地毯砖，适合会议室与协作空间',
  },
  {
    id: 'tile',
    name: '灰白瓷砖',
    swatchLight: '#EAECEF',
    swatchDark: '#262E3B',
    desc: '哑光浅石材方砖，适合茶水休息区与接待前厅',
  },
  {
    id: 'tech',
    name: '机房地板',
    swatchLight: '#CFD6DF',
    swatchDark: '#1E2736',
    desc: '石墨灰架空防静电地板，适合中枢机房与记忆档案区',
  },
];

export interface ComponentCatalogItem {
  type: FloorplanComponentType;
  name: string;
  trayLabel: string;
  shortTag: string;
  defaultW: number;
  defaultH: number;
  minW: number;
  minH: number;
  defaultAccent: string;
  rotatable: boolean;
  desc: string;
}

export const COMPONENT_CATALOG: ComponentCatalogItem[] = [
  {
    type: 'room_zone',
    name: '划定区域',
    trayLabel: '划定区域',
    shortTag: 'ROOM',
    defaultW: 360,
    defaultH: 260,
    minW: 180,
    minH: 160,
    defaultAccent: '#0284C7',
    rotatable: false,
    desc: '划定室内房间与地板材质，绑定 space_id 后拖入办公位自动同步成员',
  },
  {
    type: 'workstation',
    name: '办公位',
    trayLabel: '办公位',
    shortTag: 'DESK',
    defaultW: 160,
    defaultH: 120,
    minW: 130,
    minH: 104,
    defaultAccent: '#0284C7',
    rotatable: true,
    desc: '现代顶视办公桌+人体工学椅+曲面屏，绑定 node_id 实时映射工作状态',
  },
  {
    type: 'meeting_table',
    name: '会议桌',
    trayLabel: '会议桌',
    shortTag: 'MEET',
    defaultW: 260,
    defaultH: 160,
    minW: 180,
    minH: 120,
    defaultAccent: '#0EA5E9',
    rotatable: true,
    desc: '椭圆胡桃木玻璃会议桌与 6 座转椅，支持绑定 space_id 并实时显示接力脉冲',
  },
  {
    type: 'memory_vault',
    name: '记忆机柜',
    trayLabel: '记忆机柜',
    shortTag: 'MEM',
    defaultW: 180,
    defaultH: 120,
    minW: 140,
    minH: 96,
    defaultAccent: '#7C3AED',
    rotatable: true,
    desc: '玻璃门海马体档案服务器机柜，展示热/温/冷记忆统计并点击进入记忆管理',
  },
  {
    type: 'approval_beacon',
    name: '审批控台',
    trayLabel: '审批控台',
    shortTag: 'GATE',
    defaultW: 160,
    defaultH: 120,
    minW: 130,
    minH: 96,
    defaultAccent: '#D97706',
    rotatable: true,
    desc: '安全门禁审批控制台，发生 op=404 高危拦截时触发琥珀色脉冲警示',
  },
  {
    type: 'lounge_sofa',
    name: '休息沙发',
    trayLabel: '休息沙发',
    shortTag: 'SOFA',
    defaultW: 200,
    defaultH: 140,
    minW: 140,
    minH: 100,
    defaultAccent: '#D97706',
    rotatable: true,
    desc: '现代布艺三人沙发与原木茶几组合（运行态点击可快速切换节点休眠/唤醒）',
  },
  {
    type: 'plant_decor',
    name: '绿植装饰',
    trayLabel: '绿植装饰',
    shortTag: 'PLANT',
    defaultW: 60,
    defaultH: 60,
    minW: 40,
    minH: 40,
    defaultAccent: '#059669',
    rotatable: true,
    desc: '室内盆栽绿植（龟背竹 / 琴叶榕，运行态点击触发叶片摇曳微动效）',
  },
  {
    type: 'coffee_bar',
    name: '咖啡吧台',
    trayLabel: '咖啡吧台',
    shortTag: 'CAFE',
    defaultW: 160,
    defaultH: 72,
    minW: 120,
    minH: 60,
    defaultAccent: '#B45309',
    rotatable: true,
    desc: '意式浓缩咖啡吧台（运行态点击触发全员咖啡续杯，活跃节点 m_01 指标 +15%）',
  },
  {
    type: 'whiteboard',
    name: '公告白板',
    trayLabel: '公告白板',
    shortTag: 'BOARD',
    defaultW: 140,
    defaultH: 64,
    minW: 100,
    minH: 48,
    defaultAccent: '#0EA5E9',
    rotatable: true,
    desc: '团队共享公告白板（运行态点击查看并钉选全局共享记忆 mem_scope=2）',
  },
  {
    type: 'partition_wall',
    name: '隔断墙',
    trayLabel: '隔断墙',
    shortTag: 'WALL',
    defaultW: 160,
    defaultH: 18,
    minW: 60,
    minH: 14,
    defaultAccent: '#64748B',
    rotatable: true,
    desc: '木格栅与磨砂玻璃室内隔断屏风，支持拉长与 90° 旋转自由划分私密工位与走道',
  },
  {
    type: 'lamp_floor',
    name: '落地灯',
    trayLabel: '落地灯',
    shortTag: 'LAMP',
    defaultW: 44,
    defaultH: 44,
    minW: 36,
    minH: 36,
    defaultAccent: '#F59E0B',
    rotatable: true,
    desc: '极简氛围落地灯（运行态点击可实时开关暖光氛围光晕并持久化状态）',
  },
];

export const ACCENT_PRESETS = [
  '#0284C7',
  '#059669',
  '#7C3AED',
  '#D97706',
  '#E11D48',
  '#0EA5E9',
  '#64748B',
];

export function snapToGrid(value: number, gridSize = 20): number {
  if (gridSize <= 1) return Math.round(value);
  return Math.round(value / gridSize) * gridSize;
}

export function normalizeRotation(val: unknown): ComponentRotation {
  if (typeof val !== 'number' || !Number.isFinite(val)) return 0;
  const snapped = ((Math.round(val / 90) * 90) % 360 + 360) % 360;
  if (snapped === 90 || snapped === 180 || snapped === 270) return snapped;
  return 0;
}

export function getCatalogItem(type: FloorplanComponentType): ComponentCatalogItem {
  return COMPONENT_CATALOG.find((item) => item.type === type) ?? COMPONENT_CATALOG[0];
}

export function createDefaultFloorplan(): FloorplanDocument {
  return {
    schema_version: 1,
    title: 'KHORA STUDIO · 现代科技工作室平面图',
    grid_size: 20,
    shell: {
      x: 40,
      y: 40,
      w: 1180,
      h: 700,
      entrance_x: 790,
    },
    components: [
      // 1. Left-Top Zoned Room: Glass Conference Room (`carpet`, bound to `sp_team`)
      {
        id: 'zone_meeting',
        type: 'room_zone',
        label: '玻璃会议室',
        x: 60,
        y: 60,
        w: 500,
        h: 280,
        floor_material: 'carpet',
        bind_space_id: 'sp_team',
        accent: '#0284C7',
        custom_props: {
          door_side: 'bottom',
          subtitle: '协作讨论 · 自动接力空间',
        },
      },
      // 2. Top-Right Tech Zone: Server & Guardrail Room (`tech`)
      {
        id: 'zone_tech',
        type: 'room_zone',
        label: '中枢机房区',
        x: 740,
        y: 60,
        w: 460,
        h: 280,
        floor_material: 'tech',
        accent: '#6366F1',
        custom_props: {
          door_side: 'left',
          subtitle: '海马体档案 · 安全审批',
        },
      },
      // 3. Center/Bottom Open Office Zone (`wood`, bound to `sp_global`)
      {
        id: 'zone_office',
        type: 'room_zone',
        label: '开放办公区',
        x: 60,
        y: 380,
        w: 680,
        h: 340,
        floor_material: 'wood',
        bind_space_id: 'sp_global',
        accent: '#059669',
        custom_props: {
          door_side: 'right',
          subtitle: '主创研发工位区',
        },
      },
      // 4. Bottom-Right Lounge Zone (`tile`)
      {
        id: 'zone_lounge',
        type: 'room_zone',
        label: '茶水休息区',
        x: 840,
        y: 380,
        w: 360,
        h: 340,
        floor_material: 'tile',
        accent: '#D97706',
        custom_props: {
          door_side: 'left',
          subtitle: '咖啡社交与灵感休憩',
        },
      },

      // Conference Room Furnishings
      {
        id: 'meeting_main',
        type: 'meeting_table',
        label: '核心会议桌',
        x: 180,
        y: 120,
        w: 260,
        h: 160,
        rotation: 0,
        bind_space_id: 'sp_team',
        accent: '#0EA5E9',
        custom_props: { seats: 6, hub: 'FLOW-SYNC' },
      },
      {
        id: 'plant_meeting',
        type: 'plant_decor',
        label: '琴叶榕',
        x: 80,
        y: 260,
        w: 60,
        h: 60,
        rotation: 0,
        accent: '#059669',
        custom_props: { species: 'fiddle_fig' },
      },

      // Open Office Workstations (4 modern studio desks — 3 pre-bound to optional Q-version chibi presets + 1 pure hardware desk)
      {
        id: 'ws_deepseek',
        type: 'workstation',
        label: 'DeepSeek 架构官',
        x: 120,
        y: 420,
        w: 160,
        h: 120,
        rotation: 0,
        bind_node_id: 'n_deepseek',
        accent: '#0284C7',
        custom_props: { seat: 'A-01', role: '架构官', avatar_preset_id: 'deepseek' },
      },
      {
        id: 'ws_gpt',
        type: 'workstation',
        label: 'GPT / Codex',
        x: 420,
        y: 420,
        w: 160,
        h: 120,
        rotation: 0,
        bind_node_id: 'n_gpt',
        accent: '#059669',
        custom_props: { seat: 'A-02', role: '工程统筹', avatar_preset_id: 'gpt' },
      },
      {
        id: 'ws_claude',
        type: 'workstation',
        label: 'Claude 审计官',
        x: 120,
        y: 560,
        w: 160,
        h: 120,
        rotation: 0,
        bind_node_id: 'n_claude',
        accent: '#7C3AED',
        custom_props: { seat: 'B-01', role: '审计官', avatar_preset_id: 'claude' },
      },
      {
        id: 'ws_gemini',
        type: 'workstation',
        label: 'Gemini 多模态',
        x: 420,
        y: 560,
        w: 160,
        h: 120,
        rotation: 0,
        bind_node_id: 'n_gemini',
        accent: '#D97706',
        custom_props: { seat: 'B-02', role: '研究员', avatar_preset_id: 'none' },
      },

      // Tech Room Equipment
      {
        id: 'vault_hippo',
        type: 'memory_vault',
        label: '海马体记忆柜',
        x: 780,
        y: 140,
        w: 180,
        h: 120,
        rotation: 0,
        accent: '#7C3AED',
        custom_props: { rack: 'HIPPO-01' },
      },
      {
        id: 'beacon_guard',
        type: 'approval_beacon',
        label: '安全审批控台',
        x: 1000,
        y: 140,
        w: 160,
        h: 120,
        rotation: 0,
        accent: '#D97706',
        custom_props: { gate: 'OP-404' },
      },

      // Central Atrium Team Whiteboard (`mem_scope=2` shared notes)
      {
        id: 'board_team',
        type: 'whiteboard',
        label: '团队公告白板',
        x: 580,
        y: 80,
        w: 140,
        h: 64,
        rotation: 0,
        accent: '#0EA5E9',
        custom_props: { scope: 'global_memo' },
      },

      // Open Office Acoustic Wood-Slat Partition Wall & Ambient Floor Lamp
      {
        id: 'part_office',
        type: 'partition_wall',
        label: '木格栅隔断屏风',
        x: 280,
        y: 540,
        w: 160,
        h: 18,
        rotation: 90,
        accent: '#64748B',
        custom_props: { style: 'wood_slat_glass' },
      },
      {
        id: 'lamp_office',
        type: 'lamp_floor',
        label: '办公区落地灯',
        x: 660,
        y: 420,
        w: 44,
        h: 44,
        rotation: 0,
        accent: '#F59E0B',
        custom_props: { lit: true },
      },

      // Lounge Furnishings (Coffee Bar, Floor Lamp, Sofa & Botanicals)
      {
        id: 'cafe_main',
        type: 'coffee_bar',
        label: '意式咖啡吧台',
        x: 980,
        y: 400,
        w: 160,
        h: 72,
        rotation: 0,
        accent: '#B45309',
        custom_props: { roast: 'single_origin' },
      },
      {
        id: 'lamp_lounge',
        type: 'lamp_floor',
        label: '休憩区落地灯',
        x: 860,
        y: 540,
        w: 44,
        h: 44,
        rotation: 0,
        accent: '#F59E0B',
        custom_props: { lit: true },
      },
      {
        id: 'sofa_lounge',
        type: 'lounge_sofa',
        label: '休闲沙发茶几',
        x: 920,
        y: 540,
        w: 200,
        h: 140,
        rotation: 0,
        accent: '#D97706',
        custom_props: { style: 'scandi_fabric' },
      },
      {
        id: 'plant_lounge_1',
        type: 'plant_decor',
        label: '龟背竹',
        x: 860,
        y: 640,
        w: 60,
        h: 60,
        rotation: 90,
        accent: '#059669',
        custom_props: { species: 'monstera' },
      },
      {
        id: 'plant_lounge_2',
        type: 'plant_decor',
        label: '天堂鸟',
        x: 1140,
        y: 640,
        w: 60,
        h: 60,
        rotation: 180,
        accent: '#059669',
        custom_props: { species: 'bird_of_paradise' },
      },
    ],
  };
}

export function createComponentTemplate(
  type: FloorplanComponentType,
  centerX: number,
  centerY: number,
  gridSize: number,
  indexHint: number,
): FloorplanComponent {
  const meta = getCatalogItem(type);
  const id = `${type.slice(0, 4)}_${Date.now().toString(36)}_${indexHint}`;
  const x = snapToGrid(centerX - meta.defaultW / 2, gridSize);
  const y = snapToGrid(centerY - meta.defaultH / 2, gridSize);

  const defaults: Record<FloorplanComponentType, Partial<FloorplanComponent>> = {
    room_zone: {
      label: `新建区域 ${indexHint}`,
      floor_material: 'wood',
      custom_props: { door_side: 'bottom' },
    },
    workstation: {
      label: `新办公位 ${indexHint}`,
      custom_props: { seat: `DESK-${indexHint}` },
    },
    meeting_table: {
      label: `会议桌 ${indexHint}`,
      custom_props: { seats: 6 },
    },
    memory_vault: {
      label: '海马体记忆柜',
      custom_props: { rack: `HIPPO-0${indexHint}` },
    },
    approval_beacon: {
      label: '安全审批控台',
      custom_props: { gate: 'OP-404' },
    },
    lounge_sofa: {
      label: '休闲沙发茶几',
      custom_props: { style: 'scandi_fabric' },
    },
    plant_decor: {
      label: '室内绿植',
      custom_props: { species: 'monstera' },
    },
    coffee_bar: {
      label: '意式咖啡吧台',
      custom_props: { roast: 'single_origin' },
    },
    whiteboard: {
      label: '团队公告白板',
      custom_props: { scope: 'global_memo' },
    },
    partition_wall: {
      label: '室内隔断屏风',
      custom_props: { style: 'wood_slat_glass' },
    },
    lamp_floor: {
      label: '氛围落地灯',
      custom_props: { lit: true },
    },
  };

  return {
    id,
    type,
    label: defaults[type].label ?? meta.name,
    x,
    y,
    w: meta.defaultW,
    h: meta.defaultH,
    rotation: 0,
    floor_material: defaults[type].floor_material,
    accent: meta.defaultAccent,
    custom_props: defaults[type].custom_props,
  };
}

const VALID_TYPES = new Set<string>([
  'room_zone',
  'workstation',
  'meeting_table',
  'memory_vault',
  'approval_beacon',
  'lounge_sofa',
  'plant_decor',
  'coffee_bar',
  'whiteboard',
  'partition_wall',
  'lamp_floor',
]);

const VALID_MATERIALS = new Set<string>(['wood', 'carpet', 'tile', 'tech']);

export function normalizeFloorplanDocument(raw: unknown): FloorplanDocument | null {
  if (!raw || typeof raw !== 'object') return null;
  const doc = raw as Partial<FloorplanDocument>;
  if (doc.schema_version !== 1) return null;
  if (
    !doc.shell ||
    typeof doc.shell.w !== 'number' ||
    !Number.isFinite(doc.shell.w) ||
    doc.shell.w <= 0 ||
    typeof doc.shell.h !== 'number' ||
    !Number.isFinite(doc.shell.h) ||
    doc.shell.h <= 0
  ) {
    return null;
  }
  if (!Array.isArray(doc.components)) return null;

  const components: FloorplanComponent[] = [];
  for (const item of doc.components) {
    if (!item || typeof item !== 'object') continue;
    const rawComp = item as unknown as Record<string, unknown>;
    let compType = String(rawComp.type ?? '');
    // Graceful migration from older v1 CAD blueprint schema types
    if (compType === 'flow_hub') compType = 'meeting_table';
    if (compType === 'infra_marker') compType = 'lounge_sofa';
    if (!VALID_TYPES.has(compType)) continue;

    const typed = compType as FloorplanComponentType;
    const rawMat = typeof rawComp.floor_material === 'string' ? rawComp.floor_material : undefined;
    const floor_material: FloorMaterial | undefined =
      typed === 'room_zone'
        ? rawMat && VALID_MATERIALS.has(rawMat)
          ? (rawMat as FloorMaterial)
          : 'wood'
        : undefined;

    components.push({
      id: typeof rawComp.id === 'string' ? rawComp.id : `comp_${components.length}`,
      type: typed,
      label: typeof rawComp.label === 'string' ? rawComp.label : getCatalogItem(typed).name,
      x: typeof rawComp.x === 'number' ? rawComp.x : 100,
      y: typeof rawComp.y === 'number' ? rawComp.y : 100,
      w: typeof rawComp.w === 'number' ? rawComp.w : getCatalogItem(typed).defaultW,
      h: typeof rawComp.h === 'number' ? rawComp.h : getCatalogItem(typed).defaultH,
      rotation: normalizeRotation(rawComp.rotation),
      floor_material,
      bind_node_id: typeof rawComp.bind_node_id === 'string' ? rawComp.bind_node_id : undefined,
      bind_space_id: typeof rawComp.bind_space_id === 'string' ? rawComp.bind_space_id : undefined,
      accent: typeof rawComp.accent === 'string' ? rawComp.accent : getCatalogItem(typed).defaultAccent,
      custom_props:
        rawComp.custom_props && typeof rawComp.custom_props === 'object' && !Array.isArray(rawComp.custom_props)
          ? (rawComp.custom_props as Record<string, unknown>)
          : undefined,
    });
  }

  const sx =
    typeof doc.shell.x === 'number' && Number.isFinite(doc.shell.x) ? Math.round(doc.shell.x) : 40;
  const sy =
    typeof doc.shell.y === 'number' && Number.isFinite(doc.shell.y) ? Math.round(doc.shell.y) : 40;
  const sw = Math.max(MIN_SHELL_W, Math.round(doc.shell.w));
  const sh = Math.max(MIN_SHELL_H, Math.round(doc.shell.h));
  const rawEntranceX =
    typeof doc.shell.entrance_x === 'number' && Number.isFinite(doc.shell.entrance_x)
      ? doc.shell.entrance_x
      : sx + sw / 2;

  return {
    schema_version: 1,
    title: typeof doc.title === 'string' ? doc.title : 'KHORA STUDIO · 现代科技工作室平面图',
    grid_size: typeof doc.grid_size === 'number' && doc.grid_size >= 10 ? doc.grid_size : 20,
    shell: {
      x: sx,
      y: sy,
      w: sw,
      h: sh,
      entrance_x: clampShellEntranceX(sx, sw, rawEntranceX),
    },
    components,
  };
}

export function isValidFloorplanDocument(raw: unknown): raw is FloorplanDocument {
  return normalizeFloorplanDocument(raw) !== null;
}

export function loadLocalFloorplan(): FloorplanDocument | null {
  try {
    const rawV3 = localStorage.getItem(FLOORPLAN_LOCAL_STORAGE_KEY);
    if (rawV3) {
      const parsed: unknown = JSON.parse(rawV3);
      const doc = normalizeFloorplanDocument(parsed);
      if (!doc) return null;
      // Auto-migrate legacy duplicate ws_gpt + ws_codex -> unified GPT / Codex + Gemini slot
      const hasBothGptAndCodex =
        doc.components.some((c) => c.id === 'ws_gpt' && c.bind_node_id === 'n_gpt') &&
        doc.components.some((c) => c.id === 'ws_codex' && c.bind_node_id === 'n_codex');
      if (hasBothGptAndCodex) {
        const migrated: FloorplanDocument = {
          ...doc,
          components: doc.components.map((c) => {
            if (c.id === 'ws_gpt' && c.label === 'GPT 统筹官') {
              return { ...c, label: 'GPT / Codex' };
            }
            if (c.id === 'ws_codex' && c.bind_node_id === 'n_codex') {
              return {
                ...c,
                id: 'ws_gemini',
                label: 'Gemini 多模态',
                bind_node_id: 'n_gemini',
                custom_props: { ...(c.custom_props ?? {}), role: '研究员' },
              };
            }
            return c;
          }),
        };
        saveLocalFloorplan(migrated);
        return migrated;
      }
      return doc;
    }

    // Graceful one-time migration from khora_floorplan_v2 -> khora_floorplan_v3
    const rawV2 = localStorage.getItem(FLOORPLAN_LOCAL_STORAGE_KEY_V2);
    if (!rawV2) return null;
    const parsedV2: unknown = JSON.parse(rawV2);
    const normalized = normalizeFloorplanDocument(parsedV2);
    if (!normalized) return null;

    const hasV3Showcase = normalized.components.some(
      (c) =>
        c.type === 'coffee_bar' ||
        c.type === 'whiteboard' ||
        c.type === 'partition_wall' ||
        c.type === 'lamp_floor',
    );
    if (!hasV3Showcase) {
      const defaults = createDefaultFloorplan().components;
      const existingIds = new Set(normalized.components.map((c) => c.id));
      const extras = defaults.filter(
        (c) =>
          (c.type === 'coffee_bar' ||
            c.type === 'whiteboard' ||
            c.type === 'partition_wall' ||
            c.type === 'lamp_floor') &&
          !existingIds.has(c.id),
      );
      const migrated: FloorplanDocument = {
        ...normalized,
        components: [...normalized.components, ...extras],
      };
      saveLocalFloorplan(migrated);
      return migrated;
    }

    saveLocalFloorplan(normalized);
    return normalized;
  } catch {
    return null;
  }
}

export function saveLocalFloorplan(doc: FloorplanDocument): void {
  try {
    localStorage.setItem(FLOORPLAN_LOCAL_STORAGE_KEY, JSON.stringify(doc));
  } catch {
    // ignore quota errors
  }
}

export function findContainingRoomZone(
  comp: { x: number; y: number; w: number; h: number },
  components: FloorplanComponent[],
): FloorplanComponent | null {
  const cx = comp.x + comp.w / 2;
  const cy = comp.y + comp.h / 2;
  // Prefer smallest area room_zone if nested
  const matches = components
    .filter(
      (c) =>
        c.type === 'room_zone' &&
        cx >= c.x &&
        cx <= c.x + c.w &&
        cy >= c.y &&
        cy <= c.y + c.h,
    )
    .sort((a, b) => a.w * a.h - b.w * b.h);
  return matches[0] ?? null;
}
