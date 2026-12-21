// Universal Commercial-Safe Local Sprite-Sheet Engine & IndexedDB Store
// Zero third-party copyrighted assets bundled. All user-imported sprite sheets
// (e.g. 640×360 transparent WebP / PNG 2D grids) stay strictly local in IndexedDB.

export type SpriteActionSlot =
  | 'idle'
  | 'working'
  | 'thinking'
  | 'celebrate'
  | 'walking'
  | 'sleeping'
  | 'exhausted'
  | 'blocked'
  | 'click'
  | 'coffee'
  | 'play'
  | 'drag';

export const SPRITE_ACTION_SLOTS: SpriteActionSlot[] = [
  'idle',
  'working',
  'thinking',
  'celebrate',
  'walking',
  'sleeping',
  'exhausted',
  'blocked',
  'click',
  'coffee',
  'play',
  'drag',
];

export interface SpriteActionSlotMeta {
  slot: SpriteActionSlot;
  label: string;
  hint: string;
  desc: string;
  badgeColor: string;
  color: string;
  oneShot?: boolean;
}

export const SPRITE_ACTION_SLOT_META: Record<SpriteActionSlot, SpriteActionSlotMeta> = {
  idle: {
    slot: 'idle',
    label: '待机',
    hint: '就绪站立 / 呼吸待机',
    desc: '就绪站立 / 呼吸待机',
    badgeColor: '#059669',
    color: '#059669',
  },
  working: {
    slot: 'working',
    label: '工作中',
    hint: '写代码 / 推理 / 会议讨论',
    desc: '写代码 / 推理 / 会议讨论',
    badgeColor: '#0284C7',
    color: '#0284C7',
  },
  thinking: {
    slot: 'thinking',
    label: '思考推演',
    hint: '深度推理、冒泡思索或检索上下文',
    desc: '深度推理、冒泡思索或检索上下文',
    badgeColor: '#0EA5E9',
    color: '#0EA5E9',
  },
  celebrate: {
    slot: 'celebrate',
    label: '雀跃庆祝',
    hint: '任务交付、演进通过或好消息庆祝',
    desc: '任务交付、演进通过或好消息庆祝',
    badgeColor: '#F43F5E',
    color: '#F43F5E',
    oneShot: true,
  },
  walking: {
    slot: 'walking',
    label: '移动',
    hint: '跨区步行 / 奔跑（自动左右镜像）',
    desc: '跨区步行 / 奔跑（自动左右镜像）',
    badgeColor: '#0EA5E9',
    color: '#0EA5E9',
  },
  sleeping: {
    slot: 'sleeping',
    label: '休眠',
    hint: '低功耗休眠 / 打盹',
    desc: '低功耗休眠 / 打盹',
    badgeColor: '#7C3AED',
    color: '#7C3AED',
  },
  exhausted: {
    slot: 'exhausted',
    label: '欠费停损',
    hint: '余额不足 / 停损 (1:201)',
    desc: '余额不足 / 停损 (1:201)',
    badgeColor: '#E11D48',
    color: '#E11D48',
  },
  blocked: {
    slot: 'blocked',
    label: '待审批',
    hint: '高危工具待审批 / 警报',
    desc: '高危工具待审批 / 警报',
    badgeColor: '#D97706',
    color: '#D97706',
  },
  click: {
    slot: 'click',
    label: '点击互动',
    hint: '戳一戳回应（单次播放后自动回切）',
    desc: '戳一戳回应（单次播放后自动回切）',
    badgeColor: '#EC4899',
    color: '#EC4899',
    oneShot: true,
  },
  coffee: {
    slot: 'coffee',
    label: '茶水间',
    hint: '吃喝休闲 / 咖啡小憩',
    desc: '吃喝休闲 / 咖啡小憩',
    badgeColor: '#B45309',
    color: '#B45309',
  },
  play: {
    slot: 'play',
    label: '才艺摸鱼',
    hint: '才艺展示、召唤特效、跳舞或日常摸鱼',
    desc: '才艺展示、召唤特效、跳舞或日常摸鱼',
    badgeColor: '#A855F7',
    color: '#A855F7',
  },
  drag: {
    slot: 'drag',
    label: '提起拖拽',
    hint: '鼠标提起拖动时悬空播放',
    desc: '鼠标提起拖动时悬空播放',
    badgeColor: '#EC4899',
    color: '#EC4899',
  },
};

export interface SpriteCropBox {
  x: number; // normalized 0..1 within a single frame
  y: number;
  w: number;
  h: number;
}

export interface SpriteSheetClipMeta {
  fileName: string;
  mimeType: string;
  naturalWidth: number;
  naturalHeight: number;
  cols: number;
  rows: number;
  frameCount: number;
  fps: number; // default 12
  loop: boolean;
  /** Optional facing direction of the raw walking sprite ('left' | 'right'), defaults to 'left' so moving right mirrors it */
  baseFacing?: 'left' | 'right';
  /** Optional trimmed loop window [startFrame, endFrame] inclusive to skip standing intro/outro frames */
  startFrame?: number;
  endFrame?: number;
  /** When true, smoothly ping-pong between startFrame and endFrame (ideal for seated/crouched idle poses) */
  pingPong?: boolean;
  /** Auto-detected tight non-transparent bounding box inside a single cell so 16:9 sheets don't look tiny on the floorplan */
  crop?: SpriteCropBox;
  /** Unique revision stamp set when a Blob is saved/uploaded for multi-device chunk sync */
  blobRev?: string;
  /** Number of 512KB binary chunks uploaded to remote ext store */
  chunkCount?: number;
}

export function makeBlobRev(blobSize: number): string {
  return `${Date.now().toString(36)}_${Math.max(0, Math.round(blobSize))}_${Math.random().toString(36).slice(2, 6)}`;
}

export interface SpriteActionPack {
  id: string;
  name: string;
  authorNote?: string;
  createdAt: number;
  updatedAt: number;
  clips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta>>;
  extraClips?: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>>;
}

export type SpritePackMeta = SpriteActionPack;

export type SpritePackUrls = Partial<Record<SpriteActionSlot, string>> & Record<string, string>;

export interface DetectedGridResult {
  cols: number;
  rows: number;
  frameCount: number;
  fps: number;
}

function gcd(a: number, b: number): number {
  let x = Math.abs(Math.round(a));
  let y = Math.abs(Math.round(b));
  while (y !== 0) {
    const t = x % y;
    x = y;
    y = t;
  }
  return x || 1;
}

/**
 * Smart Auto-Grid Detector for transparent 2D sprite sheets:
 * 1. Exact 640×360 cells (e.g. 5120×5400 = 8×15 = 120 frames @ 12fps)
 * 2. Half-res 320×180 cells
 * 3. Square frame grids (512, 384, 256, 192, 128, 96, 64 or gcd near-square)
 * 4. Horizontal strip
 * 5. Safe fallback 1×1
 */
export function detectSpriteSheetGrid(width: number, height: number): DetectedGridResult {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));

  // 1. Exact 640×360 cells (standard 16:9 pet sprite-sheet grid)
  if (w % 640 === 0 && h % 360 === 0) {
    const cols = w / 640;
    const rows = h / 360;
    if (cols >= 1 && rows >= 1 && cols * rows >= 2) {
      return { cols, rows, frameCount: cols * rows, fps: 12 };
    }
  }

  // 2. Half-res 320×180 cells
  if (w % 320 === 0 && h % 180 === 0) {
    const cols = w / 320;
    const rows = h / 180;
    if (cols >= 1 && rows >= 1 && cols * rows >= 2) {
      return { cols, rows, frameCount: cols * rows, fps: 12 };
    }
  }

  // 3. Square frame grids using common cell sizes
  const squareSizes = [512, 384, 256, 192, 128, 96, 64];
  for (const cell of squareSizes) {
    if (w % cell === 0 && h % cell === 0) {
      const cols = w / cell;
      const rows = h / cell;
      if (cols >= 1 && cols <= 24 && rows >= 1 && rows <= 24 && cols * rows >= 2) {
        return { cols, rows, frameCount: cols * rows, fps: 12 };
      }
    }
  }

  // 3b. General GCD square grid detection
  const g = gcd(w, h);
  if (g >= 48) {
    const cols = w / g;
    const rows = h / g;
    if (cols >= 1 && cols <= 24 && rows >= 1 && rows <= 24 && cols * rows >= 2) {
      return { cols, rows, frameCount: cols * rows, fps: 12 };
    }
  }

  // 3c. Near-square grid search (e.g. 4×3, 4×4, 6×4, 8×8 where width/height isn't exact power-of-2)
  if (w >= 256 && h >= 256) {
    let best: { cols: number; rows: number; score: number } | null = null;
    for (let cols = 2; cols <= 16; cols += 1) {
      for (let rows = 1; rows <= 16; rows += 1) {
        if (cols * rows < 2) continue;
        const cw = w / cols;
        const ch = h / rows;
        if (cw < 48 || ch < 48) continue;
        if (Math.abs(cw - Math.round(cw)) > 0.01 || Math.abs(ch - Math.round(ch)) > 0.01) continue;
        const ratio = cw / ch;
        // Prefer 16:9 or 1:1 cells
        const distSquare = Math.abs(ratio - 1);
        const dist169 = Math.abs(ratio - 16 / 9);
        const dist = Math.min(distSquare, dist169);
        if (dist < 0.04) {
          const score = dist + Math.abs(cols * rows - 24) * 0.0001;
          if (!best || score < best.score) {
            best = { cols, rows, score };
          }
        }
      }
    }
    if (best) {
      return { cols: best.cols, rows: best.rows, frameCount: best.cols * best.rows, fps: 12 };
    }
  }

  // 4. Horizontal strip
  if (w >= h * 1.8) {
    const ratio = w / h;
    const nearest = Math.round(ratio);
    if (nearest >= 2 && Math.abs(ratio - nearest) < 0.08) {
      return { cols: nearest, rows: 1, frameCount: nearest, fps: 12 };
    }
  }

  // 5. Safe fallback
  return { cols: 1, rows: 1, frameCount: 1, fps: 12 };
}

/**
 * Smart Filename-to-Slot Matcher supporting Chinese & English keywords.
 */
export function guessSlotFromFilename(fileName: string): SpriteActionSlot | null {
  const base = fileName.replace(/\.[^.]+$/, '').toLowerCase();
  const rules: Array<[SpriteActionSlot, RegExp]> = [
    ['thinking', /思考|推演|思索|冒泡|碎碎念|(?<![a-z])(?:think|thinking|ponder|bubble)(?![a-z])/i],
    ['celebrate', /庆祝|烟花|撒花|欢呼|胜利|(?<![a-z])(?:celebrate|celebrating|cheer|cheering|win|yay|firework)(?![a-z])/i],
    ['play', /跳舞|舞|现世|泡泡|吉他|提琴|撸猫|魔术|秋千|才艺|玩耍|玩|摸鱼|(?<![a-z])(?:dance|dancing|play|playing|guitar|violin|magic|swing|talent)(?![a-z])/i],
    ['drag', /拖拽|悬空|拎起|提起|抓起|(?<![a-z])(?:drag|dragging|lift|dangle|pickup|grab)(?![a-z])/i],
    ['exhausted', /余额|欠费|破产|吃token|token|哭|饿|晕|停损|(?<![a-z])(?:quota|exhaust|exhausted|cry|empty|hungry|dizzy)(?![a-z])/i],
    ['blocked', /审批|惊|问号|警告|提醒|阻塞|拦截|(?<![a-z])(?:block|blocked|alert|warn|wait|shock|guard)(?![a-z])/i],
    ['sleeping', /睡|休眠|打盹|休息|晚安|困|(?<![a-z])(?:sleep|sleeping|nap|rest|bed|zzz|doze)(?![a-z])/i],
    ['coffee', /吃|喝|茶|咖啡|零食|蛋糕|奶茶|(?<![a-z])(?:eat|eating|drink|coffee|snack|tea|cafe)(?![a-z])/i],
    ['walking', /移动|奔跑|走路|踏步|跑|走|散步|(?<![a-z])(?:walk|walking|run|running|move|step|jog)(?![a-z])/i],
    ['working', /工作|写代码|代码|敲键盘|办公|学习|打字|(?<![a-z])(?:work|working|code|coding|type|typing|study|busy)(?![a-z])/i],
    ['click', /点击|回应|招手|挥手|开心|笑|摸头|互动|(?<![a-z])(?:click|tap|wave|happy|poke|react)(?![a-z])/i],
    ['idle', /待机|呼吸|休闲|站立|默认|(?<![a-z])(?:idle|stand|breath|breathing|default)(?![a-z])/i],
  ];
  for (const [slot, re] of rules) {
    if (re.test(base)) return slot;
  }
  return null;
}

function loadImageFromObjectUrl(url: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error('无法解码图片文件，请确认是有效的 PNG / WebP / GIF 图片'));
    img.src = url;
  });
}

function scanAlphaBounds(
  data: Uint8ClampedArray,
  w: number,
  h: number,
  alphaThreshold = 14,
): { minX: number; minY: number; maxX: number; maxY: number } | null {
  let minX = w;
  let minY = h;
  let maxX = -1;
  let maxY = -1;
  for (let y = 0; y < h; y += 1) {
    const rowOffset = y * w * 4;
    for (let x = 0; x < w; x += 1) {
      if (data[rowOffset + x * 4 + 3] > alphaThreshold) {
        if (x < minX) minX = x;
        if (x > maxX) maxX = x;
        if (y < minY) minY = y;
        if (y > maxY) maxY = y;
      }
    }
  }
  if (maxX < minX || maxY < minY) return null;
  return { minX, minY, maxX, maxY };
}

/**
 * Fast Offscreen Canvas Auto-Analyzer (< 40ms even for 5120×5400 WebP):
 * - Auto-detects (cols, rows, frameCount, fps)
 * - Trims completely blank transparent trailing cells in the last row
 * - Computes tight normalized non-transparent crop box across up to 8 sampled frames
 */
export async function analyzeSpriteSheetBlob(
  blob: Blob,
  fileName: string,
  slotHint?: SpriteActionSlot | null,
): Promise<SpriteSheetClipMeta> {
  const url = URL.createObjectURL(blob);
  try {
    const img = await loadImageFromObjectUrl(url);
    const naturalWidth = img.naturalWidth || 1;
    const naturalHeight = img.naturalHeight || 1;
    const detected = detectSpriteSheetGrid(naturalWidth, naturalHeight);
    const { cols, rows, fps } = detected;
    const totalCells = cols * rows;
    const cellW = naturalWidth / cols;
    const cellH = naturalHeight / rows;

    // Scale sampled cell down to max 160px wide so scanning is blazing fast
    const sampleScale = Math.min(1, 160 / Math.max(1, cellW));
    const sampleW = Math.max(4, Math.round(cellW * sampleScale));
    const sampleH = Math.max(4, Math.round(cellH * sampleScale));

    const canvas = document.createElement('canvas');
    canvas.width = sampleW;
    canvas.height = sampleH;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });

    let trimmedFrameCount = totalCells;
    let crop: SpriteCropBox | undefined;

    if (ctx) {
      const readCell = (frameIdx: number) => {
        const col = frameIdx % cols;
        const row = Math.floor(frameIdx / cols);
        ctx.clearRect(0, 0, sampleW, sampleH);
        ctx.drawImage(
          img,
          col * cellW,
          row * cellH,
          cellW,
          cellH,
          0,
          0,
          sampleW,
          sampleH,
        );
        return ctx.getImageData(0, 0, sampleW, sampleH).data;
      };

      // 1. Check trailing cells in the last row backwards to trim empty cells
      if (totalCells > 1) {
        const lastRowStart = Math.max(1, (rows - 1) * cols);
        let idx = totalCells - 1;
        while (idx >= lastRowStart) {
          const bounds = scanAlphaBounds(readCell(idx), sampleW, sampleH, 12);
          if (bounds !== null) break;
          trimmedFrameCount = idx;
          idx -= 1;
        }
        trimmedFrameCount = Math.max(1, trimmedFrameCount);
      }

      // 2. Sample up to 8 evenly-spaced frames for union non-transparent bounding box
      const sampleCount = Math.min(8, trimmedFrameCount);
      let unionMinX = sampleW;
      let unionMinY = sampleH;
      let unionMaxX = -1;
      let unionMaxY = -1;

      for (let s = 0; s < sampleCount; s += 1) {
        const frameIdx =
          sampleCount === 1
            ? 0
            : Math.min(
                trimmedFrameCount - 1,
                Math.round((s * (trimmedFrameCount - 1)) / (sampleCount - 1)),
              );
        const b = scanAlphaBounds(readCell(frameIdx), sampleW, sampleH, 16);
        if (b) {
          if (b.minX < unionMinX) unionMinX = b.minX;
          if (b.minY < unionMinY) unionMinY = b.minY;
          if (b.maxX > unionMaxX) unionMaxX = b.maxX;
          if (b.maxY > unionMaxY) unionMaxY = b.maxY;
        }
      }

      if (unionMaxX >= unionMinX && unionMaxY >= unionMinY) {
        const rawW = (unionMaxX - unionMinX + 1) / sampleW;
        const rawH = (unionMaxY - unionMinY + 1) / sampleH;
        const padX = Math.max(0.03, rawW * 0.06);
        const padY = Math.max(0.03, rawH * 0.06);
        const cx = Math.max(0, unionMinX / sampleW - padX);
        const cy = Math.max(0, unionMinY / sampleH - padY);
        const right = Math.min(1, (unionMaxX + 1) / sampleW + padX);
        const bottom = Math.min(1, (unionMaxY + 1) / sampleH + padY);
        const cw = Math.max(0.08, right - cx);
        const ch = Math.max(0.08, bottom - cy);
        crop = {
          x: Number(cx.toFixed(4)),
          y: Number(cy.toFixed(4)),
          w: Number(cw.toFixed(4)),
          h: Number(ch.toFixed(4)),
        };
      }
    }

    const effectiveSlot = slotHint ?? guessSlotFromFilename(fileName);
    const isOneShot = effectiveSlot ? Boolean(SPRITE_ACTION_SLOT_META[effectiveSlot]?.oneShot) : false;

    return {
      fileName,
      mimeType: blob.type || 'image/webp',
      naturalWidth,
      naturalHeight,
      cols,
      rows,
      frameCount: trimmedFrameCount,
      fps,
      loop: !isOneShot,
      baseFacing: 'left',
      crop,
      blobRev: makeBlobRev(blob.size),
    };
  } finally {
    URL.revokeObjectURL(url);
  }
}

// ==================== IndexedDB Persistence (`khora_sprite_packs_v1`) ====================

const IDB_NAME = 'khora_sprite_packs_v1';
const IDB_VERSION = 1;
const STORE_PACKS = 'packs';
const STORE_BLOBS = 'blobs';

interface BlobRecord {
  key: string; // `${packId}:${slot}` (variant 0) or `${packId}:${slot}:v${variantIdx}` (variant >= 1)
  blob: Blob;
}

export function spriteBlobKey(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): string {
  const idx = Math.max(0, Math.floor(variantIdx));
  return idx === 0 ? `${packId}:${slot}` : `${packId}:${slot}:v${idx}`;
}

export function spriteUrlKey(
  slot: SpriteActionSlot,
  variantIdx = 0,
): string {
  const idx = Math.max(0, Math.floor(variantIdx));
  return idx === 0 ? slot : `${slot}:v${idx}`;
}

export function makeClipUrlKey(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): string {
  return spriteBlobKey(packId, slot, variantIdx);
}

let dbPromise: Promise<IDBDatabase> | null = null;

function openSpriteDb(): Promise<IDBDatabase> {
  if (dbPromise) return dbPromise;
  dbPromise = new Promise((resolve, reject) => {
    if (typeof indexedDB === 'undefined') {
      reject(new Error('当前浏览器不支持 IndexedDB 本地存储'));
      return;
    }
    const req = indexedDB.open(IDB_NAME, IDB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_PACKS)) {
        db.createObjectStore(STORE_PACKS, { keyPath: 'id' });
      }
      if (!db.objectStoreNames.contains(STORE_BLOBS)) {
        db.createObjectStore(STORE_BLOBS, { keyPath: 'key' });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => {
      dbPromise = null;
      reject(req.error ?? new Error('打开本地动作包数据库失败'));
    };
  });
  return dbPromise;
}

function idbReqToPromise<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error('IndexedDB 操作失败'));
  });
}

function txDone(tx: IDBTransaction): Promise<void> {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error('IndexedDB 事务失败'));
    tx.onabort = () => reject(tx.error ?? new Error('IndexedDB 事务中止'));
  });
}

// In-memory ObjectURL cache keyed by `spriteBlobKey(packId, slot, variantIdx)`
const clipUrlCache = new Map<string, string>();

export function getCachedClipUrl(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): string | null {
  return clipUrlCache.get(spriteBlobKey(packId, slot, variantIdx)) ?? null;
}

export function invalidateCachedClipUrl(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): void {
  const key = spriteBlobKey(packId, slot, variantIdx);
  const existing = clipUrlCache.get(key);
  if (existing) {
    URL.revokeObjectURL(existing);
    clipUrlCache.delete(key);
  }
}

export function revokePackUrls(packId: string): void {
  const prefix = `${packId}:`;
  for (const [key, url] of Array.from(clipUrlCache.entries())) {
    if (key.startsWith(prefix)) {
      URL.revokeObjectURL(url);
      clipUrlCache.delete(key);
    }
  }
}

export async function listSpritePacks(): Promise<SpriteActionPack[]> {
  try {
    const db = await openSpriteDb();
    const tx = db.transaction(STORE_PACKS, 'readonly');
    const store = tx.objectStore(STORE_PACKS);
    const items = await idbReqToPromise<SpriteActionPack[]>(store.getAll());
    return (items ?? []).sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
  } catch {
    return [];
  }
}

export const loadAllSpritePacks = listSpritePacks;

export async function saveSpritePack(
  pack: SpriteActionPack,
  preserveTimestamp?: boolean,
): Promise<SpriteActionPack>;
export async function saveSpritePack(
  pack: SpriteActionPack,
  blobs?: Partial<Record<SpriteActionSlot, Blob>>,
  extraBlobs?: Partial<Record<SpriteActionSlot, Blob[]>>,
  preserveTimestamp?: boolean,
): Promise<SpriteActionPack>;
export async function saveSpritePack(
  pack: SpriteActionPack,
  preserveOrBlobs?: boolean | Partial<Record<SpriteActionSlot, Blob>>,
  extraBlobs?: Partial<Record<SpriteActionSlot, Blob[]>>,
  preserveTimestampArg = false,
): Promise<SpriteActionPack> {
  const preserveTimestamp =
    typeof preserveOrBlobs === 'boolean' ? preserveOrBlobs : preserveTimestampArg;
  const primaryBlobs =
    preserveOrBlobs && typeof preserveOrBlobs === 'object' ? preserveOrBlobs : undefined;

  if (primaryBlobs) {
    for (const slot of SPRITE_ACTION_SLOTS) {
      const blob = primaryBlobs[slot];
      if (blob) {
        await saveSpriteClipBlob(pack.id, slot, blob, 0);
      }
    }
  }

  if (extraBlobs) {
    for (const slot of SPRITE_ACTION_SLOTS) {
      const list = extraBlobs[slot];
      if (!Array.isArray(list)) continue;
      for (let i = 0; i < list.length; i += 1) {
        const blob = list[i];
        if (blob) {
          await saveSpriteClipBlob(pack.id, slot, blob, i + 1);
        }
      }
    }
  }

  const db = await openSpriteDb();
  const nextPack: SpriteActionPack = {
    ...pack,
    updatedAt: preserveTimestamp ? pack.updatedAt : Date.now(),
  };
  const tx = db.transaction(STORE_PACKS, 'readwrite');
  tx.objectStore(STORE_PACKS).put(nextPack);
  await txDone(tx);
  return nextPack;
}

export async function deleteSpritePack(packId: string): Promise<void> {
  const db = await openSpriteDb();
  const tx = db.transaction([STORE_PACKS, STORE_BLOBS], 'readwrite');
  tx.objectStore(STORE_PACKS).delete(packId);
  const blobStore = tx.objectStore(STORE_BLOBS);
  // Delete all primary and extra variant blobs matching `${packId}:*`
  blobStore.delete(IDBKeyRange.bound(`${packId}:`, `${packId}:\uffff`));
  await txDone(tx);
  revokePackUrls(packId);
}

export async function saveSpriteClipBlob(
  packId: string,
  slot: SpriteActionSlot,
  blob: Blob,
  variantIdx = 0,
): Promise<string> {
  const db = await openSpriteDb();
  const key = spriteBlobKey(packId, slot, variantIdx);
  const tx = db.transaction(STORE_BLOBS, 'readwrite');
  const rec: BlobRecord = { key, blob };
  tx.objectStore(STORE_BLOBS).put(rec);
  await txDone(tx);
  invalidateCachedClipUrl(packId, slot, variantIdx);
  const url = URL.createObjectURL(blob);
  clipUrlCache.set(key, url);
  return url;
}

export async function getSpriteClipBlob(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): Promise<Blob | null> {
  const db = await openSpriteDb();
  const key = spriteBlobKey(packId, slot, variantIdx);
  const tx = db.transaction(STORE_BLOBS, 'readonly');
  const rec = await idbReqToPromise<BlobRecord | undefined>(tx.objectStore(STORE_BLOBS).get(key));
  return rec?.blob ?? null;
}

export async function deleteSpriteClipBlob(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): Promise<void> {
  const db = await openSpriteDb();
  const key = spriteBlobKey(packId, slot, variantIdx);
  const tx = db.transaction(STORE_BLOBS, 'readwrite');
  tx.objectStore(STORE_BLOBS).delete(key);
  await txDone(tx);
  invalidateCachedClipUrl(packId, slot, variantIdx);
}

async function resolveOrLoadBlobUrl(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): Promise<string | null> {
  const key = spriteBlobKey(packId, slot, variantIdx);
  const cached = clipUrlCache.get(key);
  if (cached) return cached;
  const blob = await getSpriteClipBlob(packId, slot, variantIdx);
  if (!blob) return null;
  const url = URL.createObjectURL(blob);
  clipUrlCache.set(key, url);
  return url;
}

export async function loadAllSpritePackClipUrls(
  pack: SpriteActionPack,
): Promise<Record<string, string>> {
  const result: Record<string, string> = {};
  for (const slot of SPRITE_ACTION_SLOTS) {
    if (pack.clips?.[slot]) {
      const url = await resolveOrLoadBlobUrl(pack.id, slot, 0);
      if (url) {
        result[spriteBlobKey(pack.id, slot, 0)] = url;
      }
    }
    const extras = pack.extraClips?.[slot];
    if (Array.isArray(extras) && extras.length > 0) {
      for (let i = 0; i < extras.length; i += 1) {
        if (!extras[i]) continue;
        const vIdx = i + 1;
        const url = await resolveOrLoadBlobUrl(pack.id, slot, vIdx);
        if (url) {
          result[spriteBlobKey(pack.id, slot, vIdx)] = url;
        }
      }
    }
  }
  return result;
}

export async function loadSpritePackUrls(pack: SpriteActionPack): Promise<SpritePackUrls> {
  const result: SpritePackUrls = {};
  for (const slot of SPRITE_ACTION_SLOTS) {
    if (pack.clips?.[slot]) {
      const url = await resolveOrLoadBlobUrl(pack.id, slot, 0);
      if (url) {
        result[spriteUrlKey(slot, 0)] = url;
      }
    }
    const extras = pack.extraClips?.[slot];
    if (Array.isArray(extras) && extras.length > 0) {
      for (let i = 0; i < extras.length; i += 1) {
        if (!extras[i]) continue;
        const vIdx = i + 1;
        const url = await resolveOrLoadBlobUrl(pack.id, slot, vIdx);
        if (url) {
          result[spriteUrlKey(slot, vIdx)] = url;
        }
      }
    }
  }
  return result;
}

export async function ensureSpritePackUrls(
  packs: SpriteActionPack[],
): Promise<Record<string, string>> {
  const merged: Record<string, string> = {};
  for (const pack of packs) {
    const urls = await loadAllSpritePackClipUrls(pack);
    Object.assign(merged, urls);
  }
  return merged;
}

export interface ResolvedPackClip {
  clip: SpriteSheetClipMeta;
  url: string;
  slotUsed: SpriteActionSlot;
  variantIndex: number;
  variantCount: number;
  actionLabel: string;
}

export function formatClipActionLabel(
  fileName: string,
  fallbackSlot?: SpriteActionSlot,
): string {
  let label = (fileName || '')
    .replace(/\.(webp|png|gif|jpe?g|avif)$/i, '')
    .trim();
  label = label
    .replace(
      /^(?:工作状态|点击回应|待机状态|移动状态|休眠状态|余额不足|余额|状态|动作|互动|日常|才艺|摸鱼|khorabot)[\s\-_：:]+/i,
      '',
    )
    .trim();
  if (!label && fallbackSlot) {
    return SPRITE_ACTION_SLOT_META[fallbackSlot]?.label ?? fallbackSlot;
  }
  return label || '动作';
}

function lookupClipUrl(
  packId: string,
  urls: SpritePackUrls | Record<string, string> | undefined,
  slot: SpriteActionSlot,
  variantIdx = 0,
): string | null {
  const fullKey = spriteBlobKey(packId, slot, variantIdx);
  const shortKey = spriteUrlKey(slot, variantIdx);
  return urls?.[fullKey] ?? urls?.[shortKey] ?? getCachedClipUrl(packId, slot, variantIdx) ?? null;
}

export function resolvePackClipVariant(
  pack: SpritePackMeta | null | undefined,
  urls: SpritePackUrls | Record<string, string> | undefined,
  slot: SpriteActionSlot,
  variantSeed = 0,
): ResolvedPackClip | null {
  if (!pack) return null;

  let baseOrder: SpriteActionSlot[];
  if (slot === 'thinking') {
    baseOrder = ['thinking', 'working', 'idle'];
  } else if (slot === 'celebrate') {
    baseOrder = ['celebrate', 'click', 'idle'];
  } else if (slot === 'play') {
    baseOrder = ['play', 'click', 'idle'];
  } else if (slot === 'coffee') {
    baseOrder = ['coffee', 'idle'];
  } else if (slot === 'drag') {
    baseOrder = ['drag', 'click', 'idle'];
  } else {
    baseOrder = [slot, 'idle'];
  }

  const candidateOrder: SpriteActionSlot[] = [...baseOrder, ...SPRITE_ACTION_SLOTS];
  const visited = new Set<SpriteActionSlot>();

  for (const s of candidateOrder) {
    if (visited.has(s)) continue;
    visited.add(s);

    const variants: Array<{ clip: SpriteSheetClipMeta; url: string }> = [];
    const primaryClip = pack.clips?.[s];
    if (primaryClip) {
      const primaryUrl = lookupClipUrl(pack.id, urls, s, 0);
      if (primaryUrl) {
        variants.push({ clip: primaryClip, url: primaryUrl });
      }
    }

    const extras = pack.extraClips?.[s];
    if (Array.isArray(extras) && extras.length > 0) {
      for (let i = 0; i < extras.length; i += 1) {
        const extraClip = extras[i];
        if (!extraClip) continue;
        const extraUrl = lookupClipUrl(pack.id, urls, s, i + 1);
        if (extraUrl) {
          variants.push({ clip: extraClip, url: extraUrl });
        }
      }
    }

    if (variants.length > 0) {
      let pool = variants;

      // 1. For walking: always prefer genuine side-running clips ('奔跑') over stiff floating ('漂浮踏步')
      //    and apply exact measured pure-run frame windows [startFrame..endFrame] to eliminate dead standing intro/outro!
      if (s === 'walking') {
        const runningOnly = pool.filter((v) => v.clip.fileName?.includes('奔跑'));
        if (runningOnly.length > 0) {
          pool = runningOnly;
        }
        const runWindows: Record<string, { startFrame: number; endFrame: number }> = {
          sp_aigengtu_deepseek: { startFrame: 20, endFrame: 52 },
          sp_aigengtu_gpt: { startFrame: 38, endFrame: 66 },
          sp_aigengtu_claude: { startFrame: 40, endFrame: 68 },
          sp_aigengtu_gemini: { startFrame: 38, endFrame: 66 },
          sp_aigengtu_qwen: { startFrame: 44, endFrame: 70 },
        };
        const win = runWindows[pack.id];
        if (win) {
          pool = pool.map((v) =>
            v.clip.fileName?.includes('奔跑') && v.clip.startFrame === undefined
              ? { ...v, clip: { ...v.clip, startFrame: win.startFrame, endFrame: win.endFrame } }
              : v,
          );
        }
      }

      // 2. For idle on official aigengtu packs:
      //    - Apply visually-verified trimmed ping-pong windows on crouching (原地蹲下玩玩具汽车) & sitting (下五子棋)
      //      so characters stay comfortably crouched/seated instead of popping back up to standing!
      //    - Place crouching & sitting right up front alongside lively standing idles (悠闲哼歌 / 超大伸懒腰 / 东张西望 / 照镜子).
      if (s === 'idle' && pack.id.startsWith('sp_aigengtu_')) {
        const crouchWindows: Record<string, { startFrame: number; endFrame: number }> = {
          sp_aigengtu_deepseek: { startFrame: 15, endFrame: 88 },
          sp_aigengtu_gpt: { startFrame: 24, endFrame: 88 },
          sp_aigengtu_claude: { startFrame: 18, endFrame: 76 },
          sp_aigengtu_gemini: { startFrame: 22, endFrame: 76 },
          sp_aigengtu_qwen: { startFrame: 26, endFrame: 78 },
        };
        const sitWindows: Record<string, { startFrame: number; endFrame: number }> = {
          sp_aigengtu_deepseek: { startFrame: 16, endFrame: 92 },
          sp_aigengtu_gpt: { startFrame: 18, endFrame: 90 },
          sp_aigengtu_claude: { startFrame: 24, endFrame: 92 },
          sp_aigengtu_gemini: { startFrame: 20, endFrame: 90 },
          sp_aigengtu_qwen: { startFrame: 26, endFrame: 90 },
        };

        pool = pool.map((v) => {
          const fname = v.clip.fileName || '';
          if (fname.includes('原地蹲下') && v.clip.startFrame === undefined && crouchWindows[pack.id]) {
            const w = crouchWindows[pack.id];
            return { ...v, clip: { ...v.clip, startFrame: w.startFrame, endFrame: w.endFrame, pingPong: true } };
          }
          if (fname.includes('下五子棋') && v.clip.startFrame === undefined && sitWindows[pack.id]) {
            const w = sitWindows[pack.id];
            return { ...v, clip: { ...v.clip, startFrame: w.startFrame, endFrame: w.endFrame, pingPong: true } };
          }
          return v;
        });

        // For non-DeepSeek packs, filter out the stiff 40-motion 待机呼吸休闲 once richer idle clips are loaded
        if (pack.id !== 'sp_aigengtu_deepseek') {
          const livelyOnly = pool.filter((v) => !v.clip.fileName?.includes('待机呼吸休闲'));
          if (livelyOnly.length > 0) {
            pool = livelyOnly;
          }
        }

        const idleRank = (name: string): number => {
          if (name.includes('原地蹲下')) return 0;
          if (name.includes('下五子棋')) return 1;
          if (name.includes('悠闲哼歌')) return 2;
          if (name.includes('超大伸懒腰')) return 3;
          if (name.includes('东张西望') || name.includes('照镜子')) return 4;
          if (name.includes('待机呼吸休闲')) return 5;
          return 6;
        };
        pool = [...pool].sort(
          (a, b) => idleRank(a.clip.fileName || '') - idleRank(b.clip.fileName || ''),
        );
      }

      const idx = Math.abs(Math.floor(variantSeed)) % pool.length;
      const chosen = pool[idx];
      return {
        clip: chosen.clip,
        url: chosen.url,
        slotUsed: s,
        variantIndex: idx,
        variantCount: pool.length,
        actionLabel: formatClipActionLabel(chosen.clip.fileName, s),
      };
    }
  }

  return null;
}

/**
 * Pick the best available clip & slot for previewing a pack (prefers `preferredSlot`, then `'idle'`, then first available).
 */
export function resolvePackDisplayClip(
  pack: SpriteActionPack | null | undefined,
  clipUrls?: Record<string, string>,
  preferredSlot: SpriteActionSlot = 'idle',
): { slot: SpriteActionSlot; clip: SpriteSheetClipMeta; url: string } | null {
  const resolved = resolvePackClipVariant(pack, clipUrls, preferredSlot, 0);
  if (!resolved) return null;
  return {
    slot: resolved.slotUsed,
    clip: resolved.clip,
    url: resolved.url,
  };
}

export function countPackClips(pack: SpritePackMeta): { slotCount: number; totalClips: number } {
  let slotCount = 0;
  let totalClips = 0;
  for (const slot of SPRITE_ACTION_SLOTS) {
    const hasPrimary = Boolean(pack.clips?.[slot]);
    const extraLen = Array.isArray(pack.extraClips?.[slot]) ? pack.extraClips![slot]!.length : 0;
    if (hasPrimary || extraLen > 0) {
      slotCount += 1;
    }
    totalClips += (hasPrimary ? 1 : 0) + extraLen;
  }
  return { slotCount, totalClips };
}

// ==================== Portable `.khora-pet.json` Export / Import ====================

interface PortableSpritePackJson {
  format: 'khora-sprite-pack-v1';
  pack: SpriteActionPack;
  assets: Partial<Record<SpriteActionSlot, string>>; // Primary Data URLs
  extraAssets?: Partial<Record<SpriteActionSlot, string[]>>; // Extra variant Data URLs
}

function blobToDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === 'string' ? reader.result : '');
    reader.onerror = () => reject(new Error('导出读取动作图失败'));
    reader.readAsDataURL(blob);
  });
}

async function dataUrlToBlob(dataUrl: string): Promise<Blob> {
  const res = await fetch(dataUrl);
  return res.blob();
}

export async function exportSpritePackToJson(pack: SpriteActionPack): Promise<string> {
  const assets: Partial<Record<SpriteActionSlot, string>> = {};
  const extraAssets: Partial<Record<SpriteActionSlot, string[]>> = {};
  let hasExtraAssets = false;

  for (const slot of SPRITE_ACTION_SLOTS) {
    if (pack.clips?.[slot]) {
      const blob = await getSpriteClipBlob(pack.id, slot, 0);
      if (blob) {
        assets[slot] = await blobToDataUrl(blob);
      }
    }
    const extras = pack.extraClips?.[slot];
    if (Array.isArray(extras) && extras.length > 0) {
      const encoded: string[] = [];
      for (let i = 0; i < extras.length; i += 1) {
        const blob = await getSpriteClipBlob(pack.id, slot, i + 1);
        encoded.push(blob ? await blobToDataUrl(blob) : '');
      }
      if (encoded.some(Boolean)) {
        extraAssets[slot] = encoded;
        hasExtraAssets = true;
      }
    }
  }

  const payload: PortableSpritePackJson = {
    format: 'khora-sprite-pack-v1',
    pack,
    assets,
    ...(hasExtraAssets ? { extraAssets } : {}),
  };
  return JSON.stringify(payload);
}

export const exportSpritePackBundle = exportSpritePackToJson;

export async function importSpritePackFromJson(jsonText: string): Promise<SpriteActionPack> {
  const parsed: unknown = JSON.parse(jsonText);
  if (!parsed || typeof parsed !== 'object') {
    throw new Error('无效的动作包 JSON 文件');
  }
  const obj = parsed as Partial<PortableSpritePackJson>;
  if (obj.format !== 'khora-sprite-pack-v1' || !obj.pack || typeof obj.pack !== 'object') {
    throw new Error('不支持的动作包格式，请选择 .khora-pet.json 文件');
  }

  const now = Date.now();
  const newId = `sp_${now.toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
  const clips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta>> = {};
  const extraClips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>> = {};
  let hasExtras = false;

  for (const slot of SPRITE_ACTION_SLOTS) {
    const meta = obj.pack.clips?.[slot];
    const dataUrl = obj.assets?.[slot];
    if (meta && dataUrl && typeof dataUrl === 'string' && dataUrl.startsWith('data:image/')) {
      const blob = await dataUrlToBlob(dataUrl);
      await saveSpriteClipBlob(newId, slot, blob, 0);
      clips[slot] = { ...meta, blobRev: makeBlobRev(blob.size), chunkCount: undefined };
    }

    const extraMetas = obj.pack.extraClips?.[slot];
    const extraUrls = obj.extraAssets?.[slot];
    if (Array.isArray(extraMetas) && Array.isArray(extraUrls)) {
      const importedExtras: SpriteSheetClipMeta[] = [];
      for (let i = 0; i < extraMetas.length; i += 1) {
        const eMeta = extraMetas[i];
        const eUrl = extraUrls[i];
        if (!eMeta || typeof eUrl !== 'string' || !eUrl.startsWith('data:image/')) continue;
        const blob = await dataUrlToBlob(eUrl);
        const vIdx = importedExtras.length + 1;
        await saveSpriteClipBlob(newId, slot, blob, vIdx);
        importedExtras.push({ ...eMeta, blobRev: makeBlobRev(blob.size), chunkCount: undefined });
      }
      if (importedExtras.length > 0) {
        extraClips[slot] = importedExtras;
        hasExtras = true;
      }
    }
  }

  const importedPack: SpriteActionPack = {
    id: newId,
    name:
      typeof obj.pack.name === 'string' && obj.pack.name.trim()
        ? obj.pack.name.trim()
        : '导入动作包',
    authorNote: typeof obj.pack.authorNote === 'string' ? obj.pack.authorNote : undefined,
    createdAt: now,
    updatedAt: now,
    clips,
    ...(hasExtras ? { extraClips } : {}),
  };

  return saveSpritePack(importedPack);
}

export const importSpritePackBundle = importSpritePackFromJson;

// ==================== 100% Original Built-In Procedural Test Pack ====================
// Pure Canvas 2D geometric Khora Bot (ZERO third-party assets!) so users can test
// the 12fps sprite-sheet engine, state transitions, mirroring, and click reaction in 1 click.

function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob((blob) => {
      if (blob) resolve(blob);
      else reject(new Error('无法生成内置测试精灵图'));
    }, 'image/png');
  });
}

function drawRoundedRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
) {
  const rr = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.arcTo(x + w, y, x + w, y + h, rr);
  ctx.arcTo(x + w, y + h, x, y + h, rr);
  ctx.arcTo(x, y + h, x, y, rr);
  ctx.arcTo(x, y, x + w, y, rr);
  ctx.closePath();
}

function drawStarShape(
  ctx: CanvasRenderingContext2D,
  sx: number,
  sy: number,
  r: number,
) {
  ctx.beginPath();
  ctx.moveTo(sx, sy - r);
  ctx.lineTo(sx + r * 0.3, sy - r * 0.3);
  ctx.lineTo(sx + r, sy);
  ctx.lineTo(sx + r * 0.3, sy + r * 0.3);
  ctx.lineTo(sx, sy + r);
  ctx.lineTo(sx - r * 0.3, sy + r * 0.3);
  ctx.lineTo(sx - r, sy);
  ctx.lineTo(sx - r * 0.3, sy - r * 0.3);
  ctx.closePath();
  ctx.fill();
}

function drawKhoraBotFrame(
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  slot: SpriteActionSlot,
  frameIdx: number,
  totalFrames: number,
) {
  const phase = (frameIdx / totalFrames) * Math.PI * 2;
  const sin = Math.sin(phase);
  const cos = Math.cos(phase);

  ctx.save();
  ctx.translate(cx, cy);

  let bobY = 0;
  let tilt = 0;
  let scaleX = 1;
  let scaleY = 1;

  if (slot === 'idle') {
    bobY = sin * 3.5;
    scaleY = 1 + sin * 0.025;
    scaleX = 1 - sin * 0.015;
  } else if (slot === 'working') {
    bobY = Math.sin(phase * 2) * 2.5 - 1;
    tilt = Math.sin(phase) * 0.04;
  } else if (slot === 'thinking') {
    bobY = sin * 2.5 - 2;
    tilt = 0.09 + Math.sin(phase) * 0.04;
  } else if (slot === 'celebrate') {
    const t = frameIdx / Math.max(1, totalFrames - 1);
    const hop = Math.abs(Math.sin(t * Math.PI * 2));
    bobY = -hop * 22;
    scaleX = 1 + (1 - hop) * 0.09 - hop * 0.05;
    scaleY = 1 - (1 - hop) * 0.07 + hop * 0.09;
    tilt = Math.sin(t * Math.PI * 4) * 0.13;
  } else if (slot === 'walking') {
    // Faces LEFT by default (`baseFacing: 'left'`) so walking right mirrors cleanly
    bobY = -Math.abs(Math.sin(phase * 2)) * 9;
    tilt = -0.07 + Math.sin(phase * 2) * 0.06;
  } else if (slot === 'sleeping') {
    bobY = 4 + sin * 2;
    tilt = 0.08 + sin * 0.04;
    scaleY = 0.94 + sin * 0.02;
  } else if (slot === 'exhausted') {
    bobY = 6 + Math.abs(sin) * 2.5;
    tilt = -0.06 + sin * 0.05;
    scaleY = 0.91;
    scaleX = 1.05;
  } else if (slot === 'blocked') {
    bobY = -2 + Math.sin(phase * 4) * 2.5;
    tilt = Math.sin(phase * 4) * 0.07;
  } else if (slot === 'click') {
    const t = frameIdx / Math.max(1, totalFrames - 1);
    const jump = Math.sin(t * Math.PI);
    bobY = -jump * 24;
    scaleX = 1 + (1 - jump) * 0.08 - jump * 0.05;
    scaleY = 1 - (1 - jump) * 0.08 + jump * 0.08;
    tilt = Math.sin(t * Math.PI * 2) * 0.12;
  } else if (slot === 'coffee') {
    bobY = sin * 2.5;
    tilt = Math.sin(phase) * 0.05;
  } else if (slot === 'play') {
    // Playful rhythmic dance sway + bounce
    bobY = -Math.abs(Math.sin(phase * 2)) * 10;
    tilt = Math.sin(phase) * 0.16;
    scaleX = 1 + Math.cos(phase * 2) * 0.04;
    scaleY = 1 - Math.cos(phase * 2) * 0.04;
  } else if (slot === 'drag') {
    // Cute lifted dangle: gentle pendulum sway + stretched vertically while kicking feet
    bobY = -9 + sin * 3;
    tilt = sin * 0.14;
    scaleX = 0.95;
    scaleY = 1.06;
  }

  ctx.translate(0, bobY);
  ctx.rotate(tilt);
  ctx.scale(scaleX, scaleY);

  // Legs / Feet
  const leftLegY =
    slot === 'walking'
      ? Math.sin(phase * 2) * 8
      : slot === 'play'
        ? -Math.max(0, Math.sin(phase * 2)) * 6
        : slot === 'drag'
          ? 4 + Math.sin(phase * 3) * 8.5
          : 0;
  const rightLegY =
    slot === 'walking'
      ? -Math.sin(phase * 2) * 8
      : slot === 'play'
        ? -Math.max(0, -Math.sin(phase * 2)) * 6
        : slot === 'drag'
          ? 4 - Math.sin(phase * 3) * 8.5
          : 0;
  const leftLegX =
    slot === 'walking'
      ? -12 + Math.cos(phase * 2) * 8
      : slot === 'drag'
        ? -13 - Math.cos(phase * 3) * 4.5
        : -11;
  const rightLegX =
    slot === 'walking'
      ? 12 - Math.cos(phase * 2) * 8
      : slot === 'drag'
        ? 13 + Math.cos(phase * 3) * 4.5
        : 11;

  ctx.fillStyle = '#334155';
  drawRoundedRectPath(ctx, leftLegX - 7, 36 + leftLegY, 14, 15, 6);
  ctx.fill();
  drawRoundedRectPath(ctx, rightLegX - 7, 36 + rightLegY, 14, 15, 6);
  ctx.fill();

  // Cute Rounded Capsule Body (Matte Ceramic White + Slot-Tinted Core)
  const bodyGrad = ctx.createLinearGradient(-24, 4, 24, 44);
  bodyGrad.addColorStop(0, '#F8FAFC');
  bodyGrad.addColorStop(1, '#CBD5E1');
  ctx.fillStyle = bodyGrad;
  ctx.strokeStyle = '#1E293B';
  ctx.lineWidth = 3;
  drawRoundedRectPath(ctx, -24, 6, 48, 35, 16);
  ctx.fill();
  ctx.stroke();

  // Chest Core Badge
  ctx.fillStyle =
    slot === 'sleeping'
      ? '#7C3AED'
      : slot === 'celebrate'
        ? '#F43F5E'
        : slot === 'play'
          ? '#A855F7'
          : slot === 'exhausted'
            ? '#E11D48'
            : slot === 'blocked'
              ? '#D97706'
              : slot === 'coffee'
                ? '#B45309'
                : slot === 'click' || slot === 'drag'
                  ? '#EC4899'
                  : '#0EA5E9';
  ctx.beginPath();
  ctx.arc(0, 23, 6.5, 0, Math.PI * 2);
  ctx.fill();
  ctx.fillStyle = 'rgba(255,255,255,0.65)';
  ctx.beginPath();
  ctx.arc(-2, 21, 2.2, 0, Math.PI * 2);
  ctx.fill();

  // Floating Little Hands
  const armWave =
    slot === 'working'
      ? Math.sin(phase * 4) * 6
      : slot === 'celebrate'
        ? -18 - Math.abs(Math.sin(phase * 2)) * 9
        : slot === 'play'
          ? -8 + Math.sin(phase * 2) * 12
          : slot === 'thinking'
            ? -7 + sin * 2
            : slot === 'click'
              ? -14 - Math.sin((frameIdx / totalFrames) * Math.PI) * 10
              : slot === 'drag'
                ? -15 + Math.sin(phase * 3) * 7
                : slot === 'walking'
                  ? Math.cos(phase * 2) * 6
                  : slot === 'exhausted'
                    ? 8 + sin * 1.5
                    : sin * 2;
  const rightArmOffset =
    slot === 'drag'
      ? -15 - Math.sin(phase * 3) * 7
      : slot === 'celebrate'
        ? -18 - Math.abs(Math.cos(phase * 2)) * 9
        : slot === 'play'
          ? -8 - Math.sin(phase * 2) * 12
          : slot === 'thinking'
            ? 2 + cos * 1.5
            : slot === 'coffee'
              ? -3 + sin * 2
              : -(slot === 'working' ? armWave : -armWave * 0.8);
  ctx.fillStyle = '#E2E8F0';
  ctx.strokeStyle = '#1E293B';
  ctx.lineWidth = 2.6;
  ctx.beginPath();
  ctx.arc(slot === 'thinking' ? -24 : -31, 21 + armWave, 7.5, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();
  ctx.beginPath();
  ctx.arc(31, 21 + rightArmOffset, 7.5, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();

  // Antennae
  ctx.strokeStyle = '#1E293B';
  ctx.lineWidth = 3;
  ctx.beginPath();
  ctx.moveTo(0, -44);
  ctx.lineTo(cos * 3, -57);
  ctx.stroke();
  ctx.fillStyle =
    slot === 'working' || slot === 'thinking'
      ? '#38BDF8'
      : slot === 'celebrate'
        ? '#FB7185'
        : slot === 'play'
          ? '#C084FC'
          : slot === 'blocked'
            ? '#FBBF24'
            : slot === 'exhausted'
              ? '#F43F5E'
              : slot === 'sleeping'
                ? '#A78BFA'
                : slot === 'click' || slot === 'drag'
                  ? '#F472B6'
                  : '#22D3EE';
  ctx.beginPath();
  ctx.arc(cos * 3, -60, 5.5, 0, Math.PI * 2);
  ctx.fill();
  ctx.stroke();

  // Oversized 2-Head Chibi Helmet Head
  const headGrad = ctx.createLinearGradient(-34, -46, 34, 12);
  headGrad.addColorStop(0, '#FFFFFF');
  headGrad.addColorStop(0.65, '#F1F5F9');
  headGrad.addColorStop(1, '#CBD5E1');
  ctx.fillStyle = headGrad;
  ctx.strokeStyle = '#1E293B';
  ctx.lineWidth = 3.2;
  drawRoundedRectPath(ctx, -35, -45, 70, 54, 24);
  ctx.fill();
  ctx.stroke();

  // Side Ear Pods
  ctx.fillStyle =
    slot === 'play'
      ? '#9333EA'
      : slot === 'celebrate'
        ? '#E11D48'
        : slot === 'coffee'
          ? '#B45309'
          : '#0284C7';
  drawRoundedRectPath(ctx, -41, -26, 8, 18, 4);
  ctx.fill();
  ctx.stroke();
  drawRoundedRectPath(ctx, 33, -26, 8, 18, 4);
  ctx.fill();
  ctx.stroke();

  // Glossy Dark Visor Screen (shifted slightly left during walking to show left-facing direction)
  const visorShiftX = slot === 'walking' ? -4 : slot === 'thinking' ? 2 : 0;
  ctx.fillStyle = '#0F172A';
  drawRoundedRectPath(ctx, -26 + visorShiftX, -34, 52, 32, 13);
  ctx.fill();

  // Expressive Eyes on Visor
  const eyeColor =
    slot === 'sleeping'
      ? '#A78BFA'
      : slot === 'celebrate' || slot === 'click'
        ? '#FDE047'
        : slot === 'play'
          ? '#E879F9'
          : slot === 'exhausted'
            ? '#FB7185'
            : slot === 'blocked'
              ? '#FBBF24'
              : slot === 'coffee'
                ? '#FDBA74'
                : slot === 'drag'
                  ? '#F472B6'
                  : '#38BDF8';
  ctx.strokeStyle = eyeColor;
  ctx.fillStyle = eyeColor;
  ctx.lineWidth = 3.2;
  ctx.lineCap = 'round';

  const lx = -11 + visorShiftX;
  const rx = 11 + visorShiftX;
  const ey = -18;

  if (slot === 'sleeping' || slot === 'coffee') {
    // Closed peaceful U-eyes (for sleeping) or warm smiling arcs (for coffee)
    if (slot === 'sleeping') {
      ctx.beginPath();
      ctx.arc(lx, ey, 5.5, 0.15 * Math.PI, 0.85 * Math.PI);
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(rx, ey, 5.5, 0.15 * Math.PI, 0.85 * Math.PI);
      ctx.stroke();
    } else {
      ctx.beginPath();
      ctx.moveTo(lx - 5, ey + 1);
      ctx.quadraticCurveTo(lx, ey - 6, lx + 5, ey + 1);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(rx - 5, ey + 1);
      ctx.quadraticCurveTo(rx, ey - 6, rx + 5, ey + 1);
      ctx.stroke();
    }
  } else if (slot === 'exhausted') {
    // Dizzy X X eyes
    ctx.beginPath();
    ctx.moveTo(lx - 4.5, ey - 4.5);
    ctx.lineTo(lx + 4.5, ey + 4.5);
    ctx.moveTo(lx + 4.5, ey - 4.5);
    ctx.lineTo(lx - 4.5, ey + 4.5);
    ctx.moveTo(rx - 4.5, ey - 4.5);
    ctx.lineTo(rx + 4.5, ey + 4.5);
    ctx.moveTo(rx + 4.5, ey - 4.5);
    ctx.lineTo(rx - 4.5, ey + 4.5);
    ctx.stroke();
  } else if (slot === 'drag') {
    // Surprised cute > < eyes + rosy cheeks while being picked up!
    ctx.beginPath();
    ctx.moveTo(lx - 5, ey - 4.5);
    ctx.lineTo(lx + 4, ey);
    ctx.lineTo(lx - 5, ey + 4.5);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(rx + 5, ey - 4.5);
    ctx.lineTo(rx - 4, ey);
    ctx.lineTo(rx + 5, ey + 4.5);
    ctx.stroke();
    ctx.fillStyle = 'rgba(244, 114, 182, 0.65)';
    ctx.beginPath();
    ctx.ellipse(lx - 6, ey + 7, 4.5, 2.5, 0, 0, Math.PI * 2);
    ctx.ellipse(rx + 6, ey + 7, 4.5, 2.5, 0, 0, Math.PI * 2);
    ctx.fill();
  } else if (slot === 'click' || slot === 'celebrate') {
    // Happy ^ ^ eyes + rosy cheeks
    ctx.beginPath();
    ctx.moveTo(lx - 6, ey + 2);
    ctx.quadraticCurveTo(lx, ey - 8, lx + 6, ey + 2);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(rx - 6, ey + 2);
    ctx.quadraticCurveTo(rx, ey - 8, rx + 6, ey + 2);
    ctx.stroke();
    ctx.fillStyle = 'rgba(244, 114, 182, 0.65)';
    ctx.beginPath();
    ctx.ellipse(lx - 6, ey + 7, 4.5, 2.5, 0, 0, Math.PI * 2);
    ctx.ellipse(rx + 6, ey + 7, 4.5, 2.5, 0, 0, Math.PI * 2);
    ctx.fill();
  } else if (slot === 'play') {
    // Playful winking eye + star sparkle eye
    ctx.beginPath();
    ctx.ellipse(lx, ey, 4.8, 6.2, 0, 0, Math.PI * 2);
    ctx.fill();
    ctx.fillStyle = '#FFFFFF';
    ctx.beginPath();
    ctx.arc(lx - 1.5, ey - 2, 1.8, 0, Math.PI * 2);
    ctx.fill();
    ctx.strokeStyle = eyeColor;
    ctx.beginPath();
    ctx.moveTo(rx - 5.5, ey + 1);
    ctx.quadraticCurveTo(rx, ey - 6, rx + 5.5, ey + 1);
    ctx.stroke();
  } else if (slot === 'thinking') {
    // Upward-gazing thoughtful eyes
    ctx.beginPath();
    ctx.ellipse(lx + 1.5, ey - 2.5, 4.4, 5.4, 0, 0, Math.PI * 2);
    ctx.ellipse(rx + 1.5, ey - 2.5, 4.4, 5.4, 0, 0, Math.PI * 2);
    ctx.fill();
    ctx.fillStyle = '#FFFFFF';
    ctx.beginPath();
    ctx.arc(lx + 2.5, ey - 4.2, 1.7, 0, Math.PI * 2);
    ctx.arc(rx + 2.5, ey - 4.2, 1.7, 0, Math.PI * 2);
    ctx.fill();
  } else {
    // Bright blinking eyes
    const isBlink = slot === 'idle' && frameIdx === 10;
    if (isBlink) {
      ctx.beginPath();
      ctx.moveTo(lx - 5, ey);
      ctx.lineTo(lx + 5, ey);
      ctx.moveTo(rx - 5, ey);
      ctx.lineTo(rx + 5, ey);
      ctx.stroke();
    } else {
      ctx.beginPath();
      ctx.ellipse(lx, ey, 4.6, 6.2, 0, 0, Math.PI * 2);
      ctx.ellipse(rx, ey, 4.6, 6.2, 0, 0, Math.PI * 2);
      ctx.fill();
      ctx.fillStyle = '#FFFFFF';
      ctx.beginPath();
      ctx.arc(lx - 1.5, ey - 2, 1.8, 0, Math.PI * 2);
      ctx.arc(rx - 1.5, ey - 2, 1.8, 0, Math.PI * 2);
      ctx.fill();
    }
  }

  // Slot-specific floating props
  if (slot === 'working') {
    // Floating holographic keyboard / code bar in front
    ctx.fillStyle = 'rgba(56, 189, 248, 0.25)';
    ctx.strokeStyle = '#38BDF8';
    ctx.lineWidth = 2;
    drawRoundedRectPath(ctx, -28, 22, 56, 14, 5);
    ctx.fill();
    ctx.stroke();
    // Moving code pulses
    const barW = 10 + ((frameIdx * 7) % 18);
    ctx.fillStyle = '#7DD3FC';
    ctx.fillRect(-20, 26, barW, 3);
    ctx.fillRect(4, 30, 14, 3);
  } else if (slot === 'thinking') {
    // Rising translucent cyan thought bubbles with animated dots
    const bShift = Math.sin(phase) * 2.5;
    ctx.fillStyle = 'rgba(14, 165, 233, 0.24)';
    ctx.strokeStyle = '#38BDF8';
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.arc(28, -32 + bShift * 0.4, 3.5, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(36, -42 + bShift * 0.7, 5.5, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(44, -55 + bShift, 10, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    // Pulsing thinking dots inside big bubble
    const activeDot = frameIdx % 3;
    for (let d = 0; d < 3; d += 1) {
      ctx.fillStyle = d === activeDot ? '#FFFFFF' : 'rgba(186, 230, 253, 0.65)';
      ctx.beginPath();
      ctx.arc(39 + d * 5, -55 + bShift, d === activeDot ? 1.9 : 1.3, 0, Math.PI * 2);
      ctx.fill();
    }
  } else if (slot === 'celebrate') {
    // Confetti streamers & bursting celebration stars
    const t = frameIdx / totalFrames;
    const burst = Math.sin(t * Math.PI);
    ctx.fillStyle = '#FBBF24';
    drawStarShape(ctx, -40, -44 - burst * 12, 6 + burst * 4);
    ctx.fillStyle = '#F43F5E';
    drawStarShape(ctx, 40, -40 - burst * 14, 6 + burst * 4);
    ctx.fillStyle = '#38BDF8';
    drawStarShape(ctx, 0, -68 - burst * 8, 5 + burst * 3);
    // Confetti squares
    const confettiColors = ['#F43F5E', '#FBBF24', '#34D399', '#38BDF8', '#A855F7'];
    for (let c = 0; c < 5; c += 1) {
      const ang = (c / 5) * Math.PI * 2 + phase;
      const dist = 34 + burst * 16;
      ctx.fillStyle = confettiColors[c];
      ctx.fillRect(Math.cos(ang) * dist - 2.5, -24 + Math.sin(ang) * dist * 0.6 - 2.5, 5, 5);
    }
  } else if (slot === 'play') {
    // Floating musical notes & purple sparkles
    const noteY = Math.sin(phase * 2) * 5;
    ctx.fillStyle = '#C084FC';
    ctx.font = 'bold 18px sans-serif';
    ctx.fillText('♪', -44, -26 + noteY);
    ctx.fillStyle = '#F472B6';
    ctx.fillText('♫', 31, -34 - noteY);
    ctx.fillStyle = '#E879F9';
    drawStarShape(ctx, -32, -48 - noteY * 0.6, 5.5);
    drawStarShape(ctx, 36, -12 + noteY * 0.5, 4.8);
  } else if (slot === 'coffee') {
    // Cozy warm coffee mug held in right hand with rising steam
    ctx.fillStyle = '#FEF3C7';
    ctx.strokeStyle = '#92400E';
    ctx.lineWidth = 2.2;
    drawRoundedRectPath(ctx, 22, 12, 16, 14, 3);
    ctx.fill();
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(39, 19, 4, -Math.PI * 0.5, Math.PI * 0.5);
    ctx.stroke();
    // Rising steam wisps
    const steamShift = (frameIdx / totalFrames) * 8;
    ctx.strokeStyle = `rgba(251, 191, 36, ${0.85 - steamShift / 12})`;
    ctx.lineWidth = 1.8;
    ctx.beginPath();
    ctx.moveTo(27, 9 - steamShift);
    ctx.quadraticCurveTo(25, 5 - steamShift, 28, 2 - steamShift);
    ctx.moveTo(33, 9 - steamShift * 0.8);
    ctx.quadraticCurveTo(35, 5 - steamShift * 0.8, 32, 2 - steamShift * 0.8);
    ctx.stroke();
  } else if (slot === 'blocked') {
    // Amber warning badge above head
    const pulse = 0.9 + Math.sin(phase * 2) * 0.12;
    ctx.save();
    ctx.translate(34, -46);
    ctx.scale(pulse, pulse);
    ctx.fillStyle = '#F59E0B';
    ctx.strokeStyle = '#78350F';
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.arc(0, 0, 11, 0, Math.PI * 2);
    ctx.fill();
    ctx.stroke();
    ctx.fillStyle = '#FFFBEB';
    ctx.font = 'bold 14px sans-serif';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText('!', 0, 1);
    ctx.restore();
  } else if (slot === 'exhausted') {
    // Low-battery / empty-quota red indicator + sweat drop
    ctx.fillStyle = '#E11D48';
    ctx.font = 'bold 13px monospace';
    ctx.fillText('¥0', 26, -34 + sin * 2);
    const dropY = -18 + Math.abs(sin) * 6;
    ctx.fillStyle = '#38BDF8';
    ctx.beginPath();
    ctx.moveTo(-36, dropY - 6);
    ctx.quadraticCurveTo(-32, dropY + 1, -36, dropY + 4);
    ctx.quadraticCurveTo(-40, dropY + 1, -36, dropY - 6);
    ctx.closePath();
    ctx.fill();
  } else if (slot === 'sleeping') {
    // Floating Z
    const zFloat = ((frameIdx / totalFrames) * 18) % 18;
    ctx.fillStyle = `rgba(167, 139, 250, ${1 - zFloat / 20})`;
    ctx.font = 'bold 16px monospace';
    ctx.fillText('Z', 24 + zFloat * 0.4, -36 - zFloat);
  } else if (slot === 'click') {
    // Sparkle stars around head
    const sp = Math.sin((frameIdx / totalFrames) * Math.PI);
    if (sp > 0.15) {
      ctx.fillStyle = '#FBBF24';
      drawStarShape(ctx, -38, -42 - sp * 8, 7 * sp);
      drawStarShape(ctx, 38, -36 - sp * 10, 8 * sp);
    }
  } else if (slot === 'drag') {
    // Cute floating sweatdrop beside helmet while dangling in mid-air
    const dropY = -36 + Math.sin(phase * 2) * 3;
    ctx.fillStyle = '#38BDF8';
    ctx.beginPath();
    ctx.moveTo(31, dropY - 7);
    ctx.quadraticCurveTo(36, dropY + 1, 31, dropY + 5);
    ctx.quadraticCurveTo(26, dropY + 1, 31, dropY - 7);
    ctx.closePath();
    ctx.fill();
  }

  ctx.restore();
}

export async function createBuiltInDemoSpritePack(): Promise<SpriteActionPack> {
  const now = Date.now();
  const packId = `sp_khorabot_${now.toString(36)}`;

  const cols = 4;
  const rows = 3;
  const frameCount = cols * rows; // 12 frames
  const cellW = 160;
  const cellH = 160;
  const sheetW = cols * cellW;
  const sheetH = rows * cellH;

  const clips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta>> = {};

  for (const slot of SPRITE_ACTION_SLOTS) {
    const canvas = document.createElement('canvas');
    canvas.width = sheetW;
    canvas.height = sheetH;
    const ctx = canvas.getContext('2d');
    if (ctx) {
      ctx.clearRect(0, 0, sheetW, sheetH);
      for (let i = 0; i < frameCount; i += 1) {
        const col = i % cols;
        const row = Math.floor(i / cols);
        const cx = col * cellW + cellW / 2;
        const cy = row * cellH + cellH * 0.58;
        drawKhoraBotFrame(ctx, cx, cy, slot, i, frameCount);
      }
    }
    const blob = await canvasToPngBlob(canvas);
    const meta = await analyzeSpriteSheetBlob(blob, `khorabot_${slot}.png`, slot);
    meta.cols = cols;
    meta.rows = rows;
    meta.frameCount = frameCount;
    meta.fps = 12;
    meta.loop = !SPRITE_ACTION_SLOT_META[slot].oneShot;
    meta.baseFacing = 'left';

    await saveSpriteClipBlob(packId, slot, blob, 0);
    clips[slot] = meta;
  }

  const pack: SpriteActionPack = {
    id: packId,
    name: 'Khora Bot 示例包（内置程序生成）',
    authorNote: '100% 原创 Canvas 程序绘制 · 12 槽全状态商业安全内置测试动作包',
    createdAt: now,
    updatedAt: now,
    clips,
  };

  return saveSpritePack(pack);
}
