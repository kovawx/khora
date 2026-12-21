import * as THREE from 'three';
import { isBuiltInAvatarPreset } from '../avatarPresets';
import {
  type SpriteActionPack,
  type SpriteActionSlot,
  type SpriteSheetClipMeta,
  resolvePackDisplayClip,
} from '../spritePacks';
import { type Chibi3DRig, createChibi3DRig } from './studioChibi3D';
import {
  DEFAULT_GLB_TARGET_HEIGHT,
  type GlbModelMeta,
  type NormalizedGlbInstance,
  loadNormalizedGlbInstance,
} from './glbModelStore';

/** Coordinate conversion: 1 floorplan px = 0.02 Three.js meters */
export const WORLD_SCALE = 0.02;

/** True-3D Actor & Frameless HD-2D Fallback dimensions (meters) */
export const ACTOR_SPRITE_SIZE = 1.14;
export const ACTOR_HEAD_ANCHOR_Y = 1.24;

export const ACTOR_SHADOW_RADIUS = 0.44;
export const ACTOR_SHADOW_Y = 0.015;
export const ACTOR_SHADOW_BASE_OPACITY = 0.30;

export const ACTOR_HIT_RADIUS = 0.45;
export const ACTOR_HIT_HEIGHT = 1.28;
export const ACTOR_HIT_BASE_Y = 0.64;

/** Grounding heights (meters): feet on floor (0.0), seated cleanly in 0.48m swivel chair, or lifted in drag */
export const ACTOR_FLOOR_Y = 0.0;
export const ACTOR_CHIBI_SEATED_Y = 0.24; // pelvis sits at y=0.24 inside rig -> 0.24+0.24 = 0.48m exact chair cushion height
export const ACTOR_GLB_SEATED_Y = 0.26;
export const ACTOR_SPRITE_SEATED_Y = 0.34;
export const ACTOR_DRAGGED_Y = 0.72;

const OFFSCREEN_CANVAS_SIZE = 256;
const COLOR_NORMAL = new THREE.Color(0xffffff);
const COLOR_SLEEPING = new THREE.Color(0xcbd5e1);
const COLOR_EXHAUSTED = new THREE.Color(0x94a3b8);

export interface StudioActorVisualInput {
  nodeId: string;
  presetId: string;
  isBuiltIn: boolean;
  customUrl: string;
  spritePack: SpriteActionPack | null;
  spriteClipUrls: Record<string, string>;
  activePackSlot: SpriteActionSlot;
  packOneShot: boolean;
  packFlipX: boolean;
  model3dId?: string | null;
  glbModelMeta?: GlbModelMeta | null;
  glbModelUrl?: string | null;
  mode: 'seated' | 'walking' | 'standing' | 'dragged';
  pose: 'idle' | 'working' | 'walking' | 'sleeping' | 'blocked' | 'exhausted' | 'dragging';
  facingRad: number; // world facing angle in radians (0 = North/-Z, PI/2 = East/+X, PI = South/+Z, -PI/2 = West/-X)
  dragTiltRad: number;
  accent?: string;
  isDark?: boolean;
  onOneShotComplete?: () => void;
}

/**
 * Converts Khora's floorplan `facingRad` (0 = North/-Z, +PI/2 = East/+X, PI = South/+Z, -PI/2 = West/-X)
 * into Three.js Y-axis rotation for models whose local front faces `+Z`:
 * - North (-Z) -> Math.PI
 * - East  (+X) -> +Math.PI / 2
 * - South (+Z) -> 0
 * - West  (-X) -> -Math.PI / 2
 */
export function facingRadToModelYaw(facingRad: number): number {
  return Math.atan2(Math.sin(facingRad), -Math.cos(facingRad));
}

function lerpShortestAngle(current: number, target: number, alpha: number): number {
  const twoPi = Math.PI * 2;
  let diff = ((target - current + Math.PI) % twoPi + twoPi) % twoPi - Math.PI;
  if (diff < -Math.PI) diff += twoPi;
  return current + diff * alpha;
}

function hashNodePhase(nodeId: string): number {
  let h = 2166136261;
  for (let i = 0; i < nodeId.length; i += 1) {
    h ^= nodeId.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return ((h >>> 0) % 1000) * 0.0062831853; // 0..2*PI
}

// ==================== Shared Module-Level Caches & Geometries ====================

interface CachedImageEntry {
  img: HTMLImageElement;
  ready: boolean;
  failed: boolean;
  listeners: Set<() => void>;
}

const sharedImageCache = new Map<string, CachedImageEntry>();

function requestDecodedImage(url: string, onReady: () => void): HTMLImageElement | null {
  const existing = sharedImageCache.get(url);
  if (existing) {
    if (existing.ready && existing.img.naturalWidth > 0) {
      return existing.img;
    }
    if (!existing.failed) {
      existing.listeners.add(onReady);
      return null;
    }
    sharedImageCache.delete(url);
  }

  const img = new Image();
  img.decoding = 'async';
  if (/^https?:\/\//i.test(url)) {
    img.crossOrigin = 'anonymous';
  }

  const entry: CachedImageEntry = {
    img,
    ready: false,
    failed: false,
    listeners: new Set([onReady]),
  };
  sharedImageCache.set(url, entry);

  const notifyReady = () => {
    if (entry.failed) return;
    entry.ready = true;
    const cbs = Array.from(entry.listeners);
    entry.listeners.clear();
    for (const cb of cbs) cb();
  };

  img.onload = () => {
    if (typeof img.decode === 'function') {
      img.decode().catch(() => {}).finally(notifyReady);
    } else {
      notifyReady();
    }
  };

  img.onerror = () => {
    entry.failed = true;
    entry.listeners.clear();
    sharedImageCache.delete(url);
  };

  img.src = url;
  return null;
}

let sharedSpritePlaneGeometry: THREE.PlaneGeometry | null = null;
function getSharedSpritePlaneGeometry(): THREE.PlaneGeometry {
  if (!sharedSpritePlaneGeometry) {
    const geom = new THREE.PlaneGeometry(ACTOR_SPRITE_SIZE, ACTOR_SPRITE_SIZE);
    // Anchor bottom edge cleanly at y = 0 so feet rest directly on floor / chair
    geom.translate(0, ACTOR_SPRITE_SIZE / 2, 0);
    sharedSpritePlaneGeometry = geom;
  }
  return sharedSpritePlaneGeometry;
}

let sharedShadowGeometry: THREE.CircleGeometry | null = null;
function getSharedShadowGeometry(): THREE.CircleGeometry {
  if (!sharedShadowGeometry) {
    const geom = new THREE.CircleGeometry(ACTOR_SHADOW_RADIUS, 28);
    geom.rotateX(-Math.PI / 2);
    sharedShadowGeometry = geom;
  }
  return sharedShadowGeometry;
}

let sharedHitGeometry: THREE.CylinderGeometry | null = null;
function getSharedHitGeometry(): THREE.CylinderGeometry {
  if (!sharedHitGeometry) {
    sharedHitGeometry = new THREE.CylinderGeometry(
      ACTOR_HIT_RADIUS,
      ACTOR_HIT_RADIUS,
      ACTOR_HIT_HEIGHT,
      12,
    );
  }
  return sharedHitGeometry;
}

let sharedShadowTexture: THREE.CanvasTexture | null = null;
function getSharedShadowTexture(): THREE.CanvasTexture | null {
  if (sharedShadowTexture) return sharedShadowTexture;
  if (typeof document === 'undefined') return null;

  const size = 128;
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');
  if (ctx) {
    const half = size / 2;
    const grad = ctx.createRadialGradient(half, half, 2, half, half, half);
    grad.addColorStop(0.0, 'rgba(15, 23, 42, 0.90)');
    grad.addColorStop(0.45, 'rgba(15, 23, 42, 0.52)');
    grad.addColorStop(0.78, 'rgba(15, 23, 42, 0.14)');
    grad.addColorStop(1.0, 'rgba(15, 23, 42, 0.0)');
    ctx.clearRect(0, 0, size, size);
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
  }

  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.minFilter = THREE.LinearFilter;
  tex.magFilter = THREE.LinearFilter;
  tex.generateMipmaps = false;
  tex.needsUpdate = true;
  sharedShadowTexture = tex;
  return tex;
}

// ==================== Offscreen Canvas Draw Helpers (Frameless 2D Mode Only) ====================

function drawSpriteSheetFrame(
  ctx: CanvasRenderingContext2D,
  img: HTMLImageElement,
  clip: SpriteSheetClipMeta,
  frameIndex: number,
  flipX: boolean,
): void {
  const cols = Math.max(1, Math.round(clip.cols || 1));
  const rows = Math.max(1, Math.round(clip.rows || 1));
  const maxCells = cols * rows;
  const totalFrames = Math.max(1, Math.min(maxCells, Math.round(clip.frameCount || maxCells)));
  const idx = ((Math.floor(frameIndex) % totalFrames) + totalFrames) % totalFrames;

  const natW = img.naturalWidth || clip.naturalWidth || 1;
  const natH = img.naturalHeight || clip.naturalHeight || 1;
  const cellW = natW / cols;
  const cellH = natH / rows;

  const col = idx % cols;
  const row = Math.floor(idx / cols);

  let sx = col * cellW;
  let sy = row * cellH;
  let sw = cellW;
  let sh = cellH;

  if (clip.crop) {
    const cx = Math.max(0, Math.min(0.95, clip.crop.x));
    const cy = Math.max(0, Math.min(0.95, clip.crop.y));
    const cw = Math.max(0.05, Math.min(1 - cx, clip.crop.w));
    const ch = Math.max(0.05, Math.min(1 - cy, clip.crop.h));
    sx += cx * cellW;
    sy += cy * cellH;
    sw = cw * cellW;
    sh = ch * cellH;
  }

  const size = OFFSCREEN_CANVAS_SIZE;
  const padX = size * 0.02;
  const padTop = size * 0.03;
  const padBottom = size * 0.01;
  const availW = size - padX * 2;
  const availH = size - padTop - padBottom;
  const scale = Math.min(availW / Math.max(1, sw), availH / Math.max(1, sh));
  const dw = sw * scale;
  const dh = sh * scale;
  const dx = (size - dw) / 2;
  const dy = size - padBottom - dh;

  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, size, size);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';

  ctx.save();
  if (flipX) {
    ctx.translate(size, 0);
    ctx.scale(-1, 1);
  }
  ctx.drawImage(img, sx, sy, sw, sh, dx, dy, dw, dh);
  ctx.restore();
}

function drawFramelessCustomImage(ctx: CanvasRenderingContext2D, img: HTMLImageElement): void {
  const size = OFFSCREEN_CANVAS_SIZE;
  const natW = img.naturalWidth || 1;
  const natH = img.naturalHeight || 1;
  const pad = size * 0.03;
  const avail = size - pad * 2;
  const scale = Math.min(avail / natW, avail / natH);
  const dw = natW * scale;
  const dh = natH * scale;
  const dx = (size - dw) / 2;
  const dy = size - pad - dh;

  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, size, size);
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = 'high';
  ctx.drawImage(img, dx, dy, dw, dh);
}

// ==================== StudioSpriteActor (True-3D Figurine + External .glb + Frameless 2D Fallback) ====================

type RenderMode = 'none' | 'glb_3d' | 'chibi_3d' | 'sprite_pack' | 'custom_2d';

interface ResolvedPackState {
  slot: SpriteActionSlot;
  clip: SpriteSheetClipMeta;
  url: string;
}

export class StudioSpriteActor {
  readonly group: THREE.Group;
  readonly hitMesh: THREE.Mesh;

  private readonly nodeId: string;
  private readonly phaseOffset: number;

  /** Vertical lift group (seated / floor / dragged) */
  private readonly liftGroup: THREE.Group;
  /** True 3D facing yaw pivot (or camera azimuth for frameless 2D billboard fallback) */
  private readonly modelPivot: THREE.Group;
  /** Subtle motion pivot for drag pendulum tilt & procedural micro-bounce */
  private readonly motionPivot: THREE.Group;

  // Mode 1: External `.glb` True 3D model host
  private readonly glbHostGroup: THREE.Group;
  private glbInstance: NormalizedGlbInstance | null = null;
  private glbLoadSeq = 0;
  private glbActiveSig = '';
  private glbTargetHeight = DEFAULT_GLB_TARGET_HEIGHT;
  private glbYawOffsetDeg = 0;
  private glbActiveAction: THREE.AnimationAction | null = null;
  private glbActiveClip: THREE.AnimationClip | null = null;

  // Mode 2: Built-In 15 True-3D Articulated Chibi Figurines
  private readonly chibiHostGroup: THREE.Group;
  private chibiRig: Chibi3DRig | null = null;
  private chibiPresetId = '';

  // Mode 3: Frameless Transparent HD-2D Sprite Fallback (ONLY for explicit 2D sprite packs or custom 2D images)
  private readonly spriteMesh: THREE.Mesh;
  private readonly spriteMaterial: THREE.MeshBasicMaterial;
  private readonly ctx: CanvasRenderingContext2D | null;
  private readonly canvasTexture: THREE.CanvasTexture | null;

  // Soft ground shadow disc (grounded at y = 0.015 when walking/standing/dragged)
  private readonly shadowMesh: THREE.Mesh;
  private readonly shadowMaterial: THREE.MeshBasicMaterial;
  private readonly hitMaterial: THREE.MeshBasicMaterial;

  private input: StudioActorVisualInput | null = null;
  private renderMode: RenderMode = 'none';
  private resolvedPack: ResolvedPackState | null = null;

  // Sprite-pack animation state
  private packFrameIndex = 0;
  private packAccumMs = 0;
  private packOneShotCompleted = false;
  private lastPackClipUrl = '';
  private lastPackSlot: SpriteActionSlot | null = null;
  private lastPackOneShot = false;
  private lastDrawnPackSig = '';
  private hasDrawnCanvasOnce = false;
  private lastDrawnCustomUrl = '';

  // Live motion smoothing state
  private currentLiftY = ACTOR_FLOOR_Y;
  private currentYaw = 0;
  private currentTiltZ = 0;
  private currentScaleX = 1;
  private currentScaleY = 1;
  private initializedMotion = false;
  private disposed = false;

  constructor(nodeId: string) {
    this.nodeId = nodeId;
    this.phaseOffset = hashNodePhase(nodeId);

    this.group = new THREE.Group();
    this.group.name = `studio-actor-${nodeId}`;
    this.group.visible = false;

    // Offscreen 256x256 canvas + CanvasTexture for frameless 2D fallback modes
    if (typeof document !== 'undefined') {
      const canvas = document.createElement('canvas');
      canvas.width = OFFSCREEN_CANVAS_SIZE;
      canvas.height = OFFSCREEN_CANVAS_SIZE;
      this.ctx = canvas.getContext('2d');
      const tex = new THREE.CanvasTexture(canvas);
      tex.colorSpace = THREE.SRGBColorSpace;
      tex.minFilter = THREE.LinearFilter;
      tex.magFilter = THREE.LinearFilter;
      tex.generateMipmaps = false;
      this.canvasTexture = tex;
    } else {
      this.ctx = null;
      this.canvasTexture = null;
    }

    // Soft ground contact shadow disc (hidden when seated in chair)
    this.shadowMaterial = new THREE.MeshBasicMaterial({
      map: getSharedShadowTexture(),
      transparent: true,
      opacity: ACTOR_SHADOW_BASE_OPACITY,
      depthWrite: false,
      side: THREE.DoubleSide,
      toneMapped: false,
    });
    this.shadowMesh = new THREE.Mesh(getSharedShadowGeometry(), this.shadowMaterial);
    this.shadowMesh.name = `studio-actor-shadow-${nodeId}`;
    this.shadowMesh.position.y = ACTOR_SHADOW_Y;
    this.shadowMesh.renderOrder = 1;
    this.group.add(this.shadowMesh);

    // Hierarchy: group -> liftGroup -> modelPivot -> motionPivot -> (glbHost | chibiHost | frameless sprite)
    this.liftGroup = new THREE.Group();
    this.liftGroup.name = `studio-actor-lift-${nodeId}`;
    this.group.add(this.liftGroup);

    this.modelPivot = new THREE.Group();
    this.modelPivot.name = `studio-actor-pivot-${nodeId}`;
    this.liftGroup.add(this.modelPivot);

    this.motionPivot = new THREE.Group();
    this.motionPivot.name = `studio-actor-motion-${nodeId}`;
    this.modelPivot.add(this.motionPivot);

    this.glbHostGroup = new THREE.Group();
    this.glbHostGroup.name = `studio-actor-glb-${nodeId}`;
    this.glbHostGroup.visible = false;
    this.motionPivot.add(this.glbHostGroup);

    this.chibiHostGroup = new THREE.Group();
    this.chibiHostGroup.name = `studio-actor-chibi-${nodeId}`;
    this.chibiHostGroup.visible = false;
    this.motionPivot.add(this.chibiHostGroup);

    // Frameless transparent HD-2D sprite plane (ZERO acrylic slab, ZERO pedestal!)
    this.spriteMaterial = new THREE.MeshBasicMaterial({
      map: this.canvasTexture,
      transparent: true,
      alphaTest: 0.10,
      depthWrite: true,
      side: THREE.DoubleSide,
      toneMapped: false,
    });
    this.spriteMesh = new THREE.Mesh(getSharedSpritePlaneGeometry(), this.spriteMaterial);
    this.spriteMesh.name = `studio-actor-sprite-${nodeId}`;
    this.spriteMesh.renderOrder = 2;
    this.spriteMesh.visible = false;
    this.motionPivot.add(this.spriteMesh);

    // Dedicated invisible 3D raycast hit cylinder (CylinderGeometry(0.45, 0.45, 1.28, 12) at y = 0.64 + liftY)
    this.hitMaterial = new THREE.MeshBasicMaterial({
      transparent: true,
      opacity: 0,
      depthWrite: false,
      colorWrite: false,
    });
    this.hitMesh = new THREE.Mesh(getSharedHitGeometry(), this.hitMaterial);
    this.hitMesh.name = `studio-actor-hit-${nodeId}`;
    this.hitMesh.position.y = ACTOR_HIT_BASE_Y;
    this.hitMesh.visible = true;
    this.hitMesh.userData = { hitKind: 'actor', nodeId };
    this.group.add(this.hitMesh);
  }

  /** Set actor world ground anchor position in Three.js meters */
  setWorldPosition(wx: number, wz: number): void {
    this.group.position.set(wx, 0, wz);
  }

  /** Update visual state, avatar source, pose, mode, and orientation from controller */
  updateVisualInput(input: StudioActorVisualInput): void {
    if (this.disposed) return;
    this.input = input;
    this.hitMesh.userData.nodeId = input.nodeId || this.nodeId;

    const prevMode = this.renderMode;
    const trimmedModel3dId = input.model3dId?.trim() || '';
    const trimmedGlbUrl = input.glbModelUrl?.trim() || '';
    const packClip = input.spritePack
      ? resolvePackDisplayClip(input.spritePack, input.spriteClipUrls, input.activePackSlot)
      : null;

    // Priority:
    // 1. External `.glb` True 3D Model (`model3dId && glbModelUrl`)
    // 2. Built-In 15 True-3D Articulated Chibi Figurines (`isBuiltIn && !spritePack && !model3dId`)
    // 3. Frameless Transparent HD-2D Sprite Fallback (explicit SpriteActionPack or custom 2D image)
    if (trimmedModel3dId && trimmedGlbUrl) {
      this.renderMode = 'glb_3d';
      this.resolvedPack = null;
      this.disposeChibiRig();
      this.spriteMesh.visible = false;
      this.glbHostGroup.visible = true;

      const targetHeight = input.glbModelMeta?.targetHeight ?? DEFAULT_GLB_TARGET_HEIGHT;
      const yawOffsetDeg = input.glbModelMeta?.yawOffsetDeg ?? 0;
      this.ensureGlbLoaded(trimmedModel3dId, trimmedGlbUrl, targetHeight, yawOffsetDeg);
    } else if (packClip) {
      this.renderMode = 'sprite_pack';
      this.resolvedPack = packClip;
      this.disposeGlbInstance();
      this.disposeChibiRig();
      this.glbHostGroup.visible = false;
      this.chibiHostGroup.visible = false;

      const clipChanged =
        packClip.url !== this.lastPackClipUrl ||
        packClip.slot !== this.lastPackSlot ||
        (input.packOneShot && !this.lastPackOneShot) ||
        prevMode !== 'sprite_pack';

      if (clipChanged) {
        this.packFrameIndex = 0;
        this.packAccumMs = 0;
        this.packOneShotCompleted = false;
        this.lastPackClipUrl = packClip.url;
        this.lastPackSlot = packClip.slot;
        this.lastPackOneShot = input.packOneShot;
        this.lastDrawnPackSig = '';
      }
      this.syncSpritePackCanvas(packClip, input.packFlipX);
    } else if (
      input.isBuiltIn &&
      input.presetId &&
      input.presetId !== 'none' &&
      isBuiltInAvatarPreset(input.presetId)
    ) {
      this.renderMode = 'chibi_3d';
      this.resolvedPack = null;
      this.disposeGlbInstance();
      this.glbHostGroup.visible = false;
      this.spriteMesh.visible = false;
      this.chibiHostGroup.visible = true;

      this.ensureChibiRig(input.presetId);
    } else if (input.customUrl && input.customUrl.trim()) {
      this.renderMode = 'custom_2d';
      this.resolvedPack = null;
      this.disposeGlbInstance();
      this.disposeChibiRig();
      this.glbHostGroup.visible = false;
      this.chibiHostGroup.visible = false;

      this.syncCustomImage(input.customUrl.trim());
    } else {
      this.renderMode = 'none';
      this.resolvedPack = null;
      this.disposeGlbInstance();
      this.disposeChibiRig();
      this.glbHostGroup.visible = false;
      this.chibiHostGroup.visible = false;
      this.spriteMesh.visible = false;
    }

    const active = this.renderMode !== 'none';
    this.group.visible = active;
    this.shadowMesh.visible = active && input.mode !== 'seated';
    this.hitMesh.visible = active;
  }

  /** Advance 3D skeletal/rig animation, true 3D yaw orientation, frameless 2D sprites, and ground/seat/drag motion */
  tick(dtMs: number, elapsedSec: number, cameraAzimuthRad: number): void {
    if (this.disposed || !this.input || this.renderMode === 'none') return;

    const clampedDtMs = Math.max(0, Math.min(dtMs, 250));
    const dtSec = clampedDtMs * 0.001;
    const input = this.input;
    const isDragged = input.mode === 'dragged' || input.pose === 'dragging';

    if (this.renderMode === 'chibi_3d') {
      this.tickChibi3D(dtSec, elapsedSec, cameraAzimuthRad, input, isDragged);
    } else if (this.renderMode === 'glb_3d') {
      this.tickGlb3D(dtSec, elapsedSec, cameraAzimuthRad, input, isDragged);
    } else {
      // Mode 3: Frameless HD-2D billboard sprite (SpriteActionPack or custom 2D image)
      if (this.renderMode === 'sprite_pack' && this.resolvedPack) {
        this.tickSpritePack(clampedDtMs, this.resolvedPack, input);
      } else if (this.renderMode === 'custom_2d') {
        this.syncCustomImage(input.customUrl.trim());
      }
      this.tickFrameless2D(dtSec, elapsedSec, cameraAzimuthRad, input, isDragged);
    }
  }

  /** Compute world-space head anchor directly above the 3D figurine / GLB / sprite */
  getHeadAnchorWorld(target: THREE.Vector3): THREE.Vector3 {
    this.liftGroup.updateWorldMatrix(true, false);
    const headY =
      this.renderMode === 'glb_3d'
        ? Math.max(1.18, this.glbTargetHeight + 0.10)
        : ACTOR_HEAD_ANCHOR_Y;
    target.set(0, headY, 0);
    return this.liftGroup.localToWorld(target);
  }

  /** Clean up all per-actor GPU geometries, materials, textures, rigs & mixers */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.input = null;
    this.resolvedPack = null;

    this.disposeGlbInstance();
    this.disposeChibiRig();

    if (this.canvasTexture) {
      this.canvasTexture.dispose();
    }
    this.spriteMaterial.dispose();
    this.shadowMaterial.dispose();
    this.hitMaterial.dispose();
    this.group.clear();
  }

  // ==================== Mode 1: External `.glb` True 3D Model ====================

  private ensureGlbLoaded(
    modelId: string,
    url: string,
    targetHeight: number,
    yawOffsetDeg: number,
  ): void {
    const safeHeight =
      Number.isFinite(targetHeight) && targetHeight > 0.05
        ? targetHeight
        : DEFAULT_GLB_TARGET_HEIGHT;
    const safeYaw = Number.isFinite(yawOffsetDeg) ? yawOffsetDeg : 0;
    const sig = `${modelId}|${url}|${safeHeight.toFixed(3)}`;

    // Fast path: already loaded or loading same model -> update yaw offset live with zero reload!
    if (sig === this.glbActiveSig) {
      this.glbYawOffsetDeg = safeYaw;
      if (this.glbInstance) {
        this.glbInstance.innerGroup.rotation.y = THREE.MathUtils.degToRad(safeYaw);
      }
      return;
    }

    this.disposeGlbInstance();
    this.glbActiveSig = sig;
    this.glbTargetHeight = safeHeight;
    this.glbYawOffsetDeg = safeYaw;
    const loadSeq = ++this.glbLoadSeq;

    void loadNormalizedGlbInstance(modelId, url, safeHeight, safeYaw)
      .then((instance) => {
        if (this.disposed || loadSeq !== this.glbLoadSeq || this.renderMode !== 'glb_3d') {
          instance.dispose();
          return;
        }
        instance.innerGroup.rotation.y = THREE.MathUtils.degToRad(this.glbYawOffsetDeg);
        this.glbInstance = instance;
        this.glbActiveAction = null;
        this.glbActiveClip = null;
        this.glbHostGroup.clear();
        this.glbHostGroup.add(instance.group);
        this.glbHostGroup.visible = true;
      })
      .catch(() => {
        // Silently ignore failed/corrupt external GLB loads so scene never crashes
      });
  }

  private disposeGlbInstance(): void {
    this.glbLoadSeq += 1;
    this.glbActiveSig = '';
    this.glbActiveAction = null;
    this.glbActiveClip = null;
    if (this.glbInstance) {
      this.glbHostGroup.remove(this.glbInstance.group);
      this.glbInstance.dispose();
      this.glbInstance = null;
    }
    this.glbHostGroup.clear();
  }

  private selectGlbClip(
    inst: NormalizedGlbInstance,
    input: StudioActorVisualInput,
  ): THREE.AnimationClip | null {
    if (!inst.clips.length) return null;
    if (input.mode === 'walking') {
      return inst.clipsByRole.walk ?? inst.clipsByRole.idle ?? inst.clips[0];
    }
    if (input.mode === 'seated') {
      if (input.pose === 'working') {
        return (
          inst.clipsByRole.work ??
          inst.clipsByRole.sit ??
          inst.clipsByRole.idle ??
          inst.clips[0]
        );
      }
      return inst.clipsByRole.sit ?? inst.clipsByRole.idle ?? inst.clips[0];
    }
    return inst.clipsByRole.idle ?? inst.clips[0];
  }

  private tickGlb3D(
    dtSec: number,
    elapsedSec: number,
    cameraAzimuthRad: number,
    input: StudioActorVisualInput,
    isDragged: boolean,
  ): void {
    const t = elapsedSec;
    const p = this.phaseOffset;

    // 1. True 3D world yaw orientation (turns toward camera when lifted in drag)
    const targetYaw = isDragged ? cameraAzimuthRad : facingRadToModelYaw(input.facingRad);

    // 2. Skeletal animation mixer if the GLB includes clips, or lively procedural fallback for static meshes
    const inst = this.glbInstance;
    const hasSkeletalClips = Boolean(inst && inst.mixer && inst.clips.length > 0);

    if (inst && inst.mixer && hasSkeletalClips) {
      const desiredClip = this.selectGlbClip(inst, input);
      if (desiredClip && desiredClip !== this.glbActiveClip) {
        const nextAction = inst.mixer.clipAction(desiredClip);
        nextAction.reset();
        nextAction.enabled = true;
        if (this.glbActiveAction && this.glbActiveAction !== nextAction) {
          nextAction.crossFadeFrom(this.glbActiveAction, 0.22, false);
        }
        nextAction.play();
        this.glbActiveAction = nextAction;
        this.glbActiveClip = desiredClip;
      }

      const speedScale = isDragged
        ? 1.25
        : input.pose === 'sleeping'
          ? 0.28
          : input.pose === 'exhausted'
            ? 0.35
            : 1.0;
      inst.mixer.update(dtSec * speedScale);
    }

    // 3. Grounding, seating, drag lift, and subtle procedural life (stronger for static AI-generated GLBs)
    let targetY = ACTOR_FLOOR_Y;
    let targetTiltZ = 0;
    let targetScaleX = 1;
    let targetScaleY = 1;

    if (isDragged) {
      targetY = ACTOR_DRAGGED_Y;
      const clampedDragTilt = Math.max(-0.48, Math.min(0.48, input.dragTiltRad || 0));
      targetTiltZ = clampedDragTilt + Math.sin(t * 7.5 + p) * 0.04;
      targetScaleX = 0.99;
      targetScaleY = 1.02;
    } else if (input.mode === 'walking') {
      const stride = Math.sin(t * 10.5 + p);
      if (hasSkeletalClips) {
        targetY = ACTOR_FLOOR_Y + Math.abs(stride) * 0.02;
        targetTiltZ = stride * 0.02;
      } else {
        // Lively playful walk hop for static Tripo3D / Hunyuan3D models
        const hop = Math.abs(stride) * 0.075;
        targetY = ACTOR_FLOOR_Y + hop;
        targetTiltZ = stride * 0.065;
        targetScaleY = 1 + hop * 0.22;
        targetScaleX = 1 - hop * 0.12;
      }
    } else {
      const baseY = input.mode === 'seated' ? ACTOR_GLB_SEATED_Y : ACTOR_FLOOR_Y;
      targetY = baseY;
      if (!hasSkeletalClips) {
        if (input.pose === 'working') {
          const bob = Math.abs(Math.sin(t * 6.5 + p)) * 0.015;
          targetY = baseY + bob;
          targetTiltZ = Math.sin(t * 3.8 + p) * 0.022;
          targetScaleY = 1 + (0.5 + 0.5 * Math.sin(t * 4.2 + p)) * 0.018;
          targetScaleX = 1 - (0.5 + 0.5 * Math.sin(t * 4.2 + p)) * 0.008;
        } else if (input.pose === 'sleeping') {
          const breath = 0.5 + 0.5 * Math.sin(t * 1.4 + p);
          targetScaleY = 1 + breath * 0.016;
          targetScaleX = 1 + (1 - breath) * 0.008;
          targetTiltZ = 0.06 + Math.sin(t * 1.1 + p) * 0.025;
        } else if (input.pose === 'blocked') {
          const alert = Math.abs(Math.sin(t * 5.4 + p));
          targetY = baseY + alert * 0.024;
          targetTiltZ = Math.sin(t * 10.8 + p) * 0.032;
        } else if (input.pose === 'exhausted') {
          targetScaleY = 0.975;
          targetTiltZ = -0.06;
        } else {
          const breath = 0.5 + 0.5 * Math.sin(t * 2.4 + p);
          targetScaleY = 1 + breath * 0.015;
          targetScaleX = 1 - breath * 0.006;
        }
      }
    }

    this.applySmoothedTransform(
      dtSec,
      targetY,
      targetYaw,
      targetTiltZ,
      targetScaleX,
      targetScaleY,
      targetScaleX,
      input.mode,
    );
  }

  // ==================== Mode 2: Built-In 15 True-3D Articulated Chibi Figurines ====================

  private ensureChibiRig(presetId: string): void {
    const normalized = presetId.trim().toLowerCase();
    if (this.chibiRig && this.chibiPresetId === normalized) {
      return;
    }
    this.disposeChibiRig();
    const rig = createChibi3DRig(normalized);
    this.chibiRig = rig;
    this.chibiPresetId = normalized;
    this.chibiHostGroup.add(rig.group);
    this.chibiHostGroup.visible = true;
  }

  private disposeChibiRig(): void {
    if (this.chibiRig) {
      this.chibiHostGroup.remove(this.chibiRig.group);
      this.chibiRig.dispose();
      this.chibiRig = null;
    }
    this.chibiPresetId = '';
    this.chibiHostGroup.clear();
  }

  private tickChibi3D(
    dtSec: number,
    elapsedSec: number,
    cameraAzimuthRad: number,
    input: StudioActorVisualInput,
    isDragged: boolean,
  ): void {
    // 1. Update articulated 3D rig (pelvis, bent knees, walking stride, typing arms, dynamic face expression!)
    if (this.chibiRig) {
      this.chibiRig.updateAnimation(
        input.mode,
        input.pose,
        elapsedSec + this.phaseOffset,
        dtSec,
      );
    }

    // 2. Smooth true 3D yaw (turns gently toward camera when lifted in drag to show adorable `> <` face!)
    const targetYaw = isDragged ? cameraAzimuthRad : facingRadToModelYaw(input.facingRad);

    // 3. Exact 3D grounding: 0.24m seated (0.24 + 0.24 pelvis = 0.48m chair seat), 0.0m floor, 0.72m dragged
    const targetY = isDragged
      ? ACTOR_DRAGGED_Y
      : input.mode === 'seated'
        ? ACTOR_CHIBI_SEATED_Y
        : ACTOR_FLOOR_Y;

    const targetTiltZ = isDragged
      ? Math.max(-0.48, Math.min(0.48, input.dragTiltRad || 0))
      : 0;

    this.applySmoothedTransform(
      dtSec,
      targetY,
      targetYaw,
      targetTiltZ,
      1,
      1,
      1,
      input.mode,
    );
  }

  // ==================== Mode 3: Frameless Transparent HD-2D Sprite Fallback ====================

  private tickSpritePack(
    dtMs: number,
    resolved: ResolvedPackState,
    input: StudioActorVisualInput,
  ): void {
    const { clip } = resolved;
    const cols = Math.max(1, Math.round(clip.cols || 1));
    const rows = Math.max(1, Math.round(clip.rows || 1));
    const maxCells = cols * rows;
    const totalFrames = Math.max(1, Math.min(maxCells, Math.round(clip.frameCount || maxCells)));
    const fps = Math.max(0.5, clip.fps || 12);
    const intervalMs = 1000 / fps;
    const isOneShot = Boolean(input.packOneShot || clip.loop === false);

    if (totalFrames > 1) {
      this.packAccumMs += dtMs;
      if (this.packAccumMs >= intervalMs) {
        const steps = Math.floor(this.packAccumMs / intervalMs);
        this.packAccumMs -= steps * intervalMs;

        if (isOneShot) {
          if (!this.packOneShotCompleted) {
            const nextIdx = this.packFrameIndex + steps;
            if (nextIdx >= totalFrames - 1) {
              this.packFrameIndex = totalFrames - 1;
              this.syncSpritePackCanvas(resolved, input.packFlipX);
              this.packOneShotCompleted = true;
              input.onOneShotComplete?.();
              return;
            }
            this.packFrameIndex = nextIdx;
          }
        } else {
          this.packFrameIndex = (this.packFrameIndex + steps) % totalFrames;
        }
      }
    } else if (isOneShot && !this.packOneShotCompleted) {
      this.packAccumMs += dtMs;
      if (this.packAccumMs >= intervalMs) {
        this.packOneShotCompleted = true;
        input.onOneShotComplete?.();
      }
    }

    this.syncSpritePackCanvas(resolved, input.packFlipX);
  }

  private syncSpritePackCanvas(resolved: ResolvedPackState, flipX: boolean): void {
    if (!this.ctx || !this.canvasTexture) return;

    const { clip, url } = resolved;
    const cropKey = clip.crop
      ? `${clip.crop.x},${clip.crop.y},${clip.crop.w},${clip.crop.h}`
      : 'none';
    const sig = `${url}|${this.packFrameIndex}|${flipX ? 1 : 0}|${clip.cols}x${clip.rows}|${cropKey}`;

    if (this.spriteMaterial.map !== this.canvasTexture) {
      this.spriteMaterial.map = this.canvasTexture;
      this.spriteMaterial.needsUpdate = true;
    }

    if (sig === this.lastDrawnPackSig) {
      if (this.hasDrawnCanvasOnce) {
        this.spriteMesh.visible = true;
      }
      return;
    }

    const img = requestDecodedImage(url, () => {
      if (this.disposed || this.renderMode !== 'sprite_pack') return;
      if (this.resolvedPack?.url !== url) return;
      this.lastDrawnPackSig = '';
      this.syncSpritePackCanvas(this.resolvedPack, this.input?.packFlipX ?? false);
    });

    if (!img) {
      this.spriteMesh.visible = this.hasDrawnCanvasOnce;
      return;
    }

    drawSpriteSheetFrame(this.ctx, img, clip, this.packFrameIndex, flipX);
    this.canvasTexture.needsUpdate = true;
    this.lastDrawnPackSig = sig;
    this.lastDrawnCustomUrl = '';
    this.hasDrawnCanvasOnce = true;
    this.spriteMesh.visible = true;
  }

  private syncCustomImage(url: string): void {
    if (!this.ctx || !this.canvasTexture) return;

    if (this.spriteMaterial.map !== this.canvasTexture) {
      this.spriteMaterial.map = this.canvasTexture;
      this.spriteMaterial.needsUpdate = true;
    }

    if (url === this.lastDrawnCustomUrl && this.hasDrawnCanvasOnce) {
      this.spriteMesh.visible = true;
      return;
    }

    const img = requestDecodedImage(url, () => {
      if (this.disposed || this.renderMode !== 'custom_2d') return;
      if (this.input?.customUrl.trim() !== url) return;
      this.lastDrawnCustomUrl = '';
      this.syncCustomImage(url);
    });

    if (!img) {
      this.spriteMesh.visible = this.hasDrawnCanvasOnce;
      return;
    }

    drawFramelessCustomImage(this.ctx, img);
    this.canvasTexture.needsUpdate = true;
    this.lastDrawnCustomUrl = url;
    this.lastDrawnPackSig = '';
    this.hasDrawnCanvasOnce = true;
    this.spriteMesh.visible = true;
  }

  private tickFrameless2D(
    dtSec: number,
    elapsedSec: number,
    cameraAzimuthRad: number,
    input: StudioActorVisualInput,
    isDragged: boolean,
  ): void {
    const t = elapsedSec;
    const p = this.phaseOffset;

    let targetY = ACTOR_FLOOR_Y;
    let targetTiltZ = 0;
    let targetScaleX = 1;
    let targetScaleY = 1;

    if (isDragged) {
      targetY = ACTOR_DRAGGED_Y;
      const clampedDragTilt = Math.max(-0.48, Math.min(0.48, input.dragTiltRad || 0));
      targetTiltZ = clampedDragTilt + Math.sin(t * 7.2 + p) * 0.028;
      targetScaleX = 0.99;
      targetScaleY = 1.02;
    } else if (input.mode === 'walking') {
      const stride = Math.sin(t * 10.5 + p);
      const bounce = Math.abs(stride) * 0.08;
      targetY = ACTOR_FLOOR_Y + bounce;
      targetTiltZ = stride * 0.045;
      targetScaleY = 1 + bounce * 0.14;
      targetScaleX = 1 - bounce * 0.08;
    } else {
      const baseY = input.mode === 'seated' ? ACTOR_SPRITE_SEATED_Y : ACTOR_FLOOR_Y;
      targetY = baseY;
      if (input.pose === 'working') {
        const breath = 0.5 + 0.5 * Math.sin(t * 4.0 + p);
        targetY = baseY + Math.abs(Math.sin(t * 6.0 + p)) * 0.01;
        targetScaleY = 1 + breath * 0.014;
        targetScaleX = 1 - breath * 0.005;
        targetTiltZ = Math.sin(t * 3.1 + p) * 0.014;
      } else if (input.pose === 'sleeping') {
        const breath = 0.5 + 0.5 * Math.sin(t * 1.25 + p);
        targetScaleY = 1 + breath * 0.01;
        targetScaleX = 1 + (1 - breath) * 0.005;
        targetTiltZ = Math.sin(t * 1.1 + p) * 0.036;
      } else if (input.pose === 'exhausted') {
        targetScaleY = 0.985;
        targetTiltZ = -0.045;
      } else if (input.pose === 'blocked') {
        const alert = Math.abs(Math.sin(t * 5.2 + p));
        targetY = baseY + alert * 0.015;
        targetTiltZ = Math.sin(t * 10.4 + p) * 0.02;
      } else {
        const breath = 0.5 + 0.5 * Math.sin(t * 2.2 + p);
        targetScaleY = 1 + breath * 0.012;
        targetScaleX = 1 - breath * 0.004;
      }
    }

    // Frameless 2D sprite always faces camera azimuth directly
    this.currentYaw = cameraAzimuthRad;
    this.applySmoothedTransform(
      dtSec,
      targetY,
      cameraAzimuthRad,
      targetTiltZ,
      targetScaleX,
      targetScaleY,
      1,
      input.mode,
      true,
    );

    const targetColor =
      input.pose === 'sleeping'
        ? COLOR_SLEEPING
        : input.pose === 'exhausted'
          ? COLOR_EXHAUSTED
          : COLOR_NORMAL;
    if (dtSec > 0) {
      this.spriteMaterial.color.lerp(targetColor, 1 - Math.exp(-8 * dtSec));
    } else {
      this.spriteMaterial.color.copy(targetColor);
    }
  }

  // ==================== Shared Motion, Ground Shadow & Hit Cylinder Sync ====================

  private applySmoothedTransform(
    dtSec: number,
    targetY: number,
    targetYaw: number,
    targetTiltZ: number,
    targetScaleX: number,
    targetScaleY: number,
    targetScaleZ: number,
    mode: StudioActorVisualInput['mode'],
    snapYaw = false,
  ): void {
    if (!this.initializedMotion || dtSec <= 0) {
      this.currentLiftY = targetY;
      this.currentYaw = targetYaw;
      this.currentTiltZ = targetTiltZ;
      this.currentScaleX = targetScaleX;
      this.currentScaleY = targetScaleY;
      this.initializedMotion = true;
    } else {
      const posAlpha = 1 - Math.exp(-16 * dtSec);
      const yawAlpha = 1 - Math.exp(-12 * dtSec);
      const rotAlpha = 1 - Math.exp(-14 * dtSec);
      const scaleAlpha = 1 - Math.exp(-12 * dtSec);

      this.currentLiftY += (targetY - this.currentLiftY) * posAlpha;
      this.currentYaw = snapYaw
        ? targetYaw
        : lerpShortestAngle(this.currentYaw, targetYaw, yawAlpha);
      this.currentTiltZ += (targetTiltZ - this.currentTiltZ) * rotAlpha;
      this.currentScaleX += (targetScaleX - this.currentScaleX) * scaleAlpha;
      this.currentScaleY += (targetScaleY - this.currentScaleY) * scaleAlpha;
    }

    this.liftGroup.position.y = this.currentLiftY;
    this.modelPivot.rotation.y = this.currentYaw;
    this.motionPivot.rotation.z = this.currentTiltZ;
    this.motionPivot.scale.set(this.currentScaleX, this.currentScaleY, targetScaleZ);

    // Keep raycast hit cylinder aligned with actor body & drag lift height
    this.hitMesh.position.y = ACTOR_HIT_BASE_Y + this.currentLiftY;

    // Grounded soft floor shadow disc (hidden while seated in chair; stays grounded on floor during drag)
    const showGroundDisc = mode !== 'seated';
    this.shadowMesh.visible = showGroundDisc;
    if (showGroundDisc) {
      const heightAboveFloor = Math.max(0, this.currentLiftY - ACTOR_FLOOR_Y);
      const shadowScale = Math.max(0.56, 1 - heightAboveFloor * 0.42);
      const shadowOpacity =
        ACTOR_SHADOW_BASE_OPACITY * Math.max(0.36, 1 - heightAboveFloor * 0.58);
      this.shadowMesh.position.y = ACTOR_SHADOW_Y;
      this.shadowMesh.scale.set(shadowScale, 1, shadowScale);
      this.shadowMaterial.opacity = shadowOpacity;
    }
  }
}
