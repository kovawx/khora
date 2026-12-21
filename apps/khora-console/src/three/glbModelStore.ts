// Commercial-Clean External `.glb` / `.gltf` 3D Character Model Pipeline
// - In-memory GLTFLoader validation & animation clip discovery
// - Runtime bounding-box auto-normalization (uniform height scaling, X/Z centering, Y=0 grounding, yaw offset)
// - Local IndexedDB persistence (`khora_glb_models_v1`) with cached ObjectURL management
// - 512KB chunked multi-device sync over Khora's generic `ExtSyncTransport` (`ui.models3d` / `ui.modelblobs`)
// Compatible with Tripo3D, Meshy, Hunyuan3D, Blender, ReadyPlayerMe, and VRoid-to-GLB exports.

import * as THREE from 'three';
import { GLTFLoader } from 'three/examples/jsm/loaders/GLTFLoader.js';
import type { ExtSyncDoc, ExtSyncTransport } from '../spriteSync';

// ==================== Data Types & Constants ====================

export const DEFAULT_GLB_TARGET_HEIGHT = 1.14;

export interface GlbModelMeta {
  id: string;
  name: string;
  fileName: string;
  sizeBytes: number;
  authorNote?: string;
  /** Auto-detected animation clip names inside the GLB (e.g. Idle, Walk, Run) */
  animationNames: string[];
  /** Normalized target height in Three.js meters (default 1.14) */
  targetHeight: number;
  /** Optional Y rotation offset in degrees (0 | 90 | 180 | 270) in case an external GLB faces -Z */
  yawOffsetDeg?: number;
  blobRev: string;
  chunkCount?: number;
  createdAt: number;
  updatedAt: number;
}

export type GlbAnimationRole = 'idle' | 'walk' | 'sit' | 'work';

export interface GlbInspectionResult {
  animationNames: string[];
  sizeBytes: number;
  meshCount: number;
  hasSkeleton: boolean;
}

export interface NormalizedGlbInstance {
  modelId: string;
  /** Outer grounded group (X/Z centered at 0, feet grounded at Y = 0, height = targetHeight) */
  group: THREE.Group;
  /** Inner yaw-rotated wrapper (holds the normalized scene) */
  innerGroup: THREE.Group;
  /** Raw parsed GLTF scene root (animation mixer root) */
  modelRoot: THREE.Group;
  /** Non-null when the GLB contains at least one AnimationClip */
  mixer: THREE.AnimationMixer | null;
  /** All clips discovered in the GLB */
  clips: THREE.AnimationClip[];
  /** Auto-matched skeletal clips by semantic role */
  clipsByRole: Partial<Record<GlbAnimationRole, THREE.AnimationClip>>;
  targetHeight: number;
  dispose: () => void;
}

export interface PullGlbModelsResult {
  remoteVersion: number;
  models: GlbModelMeta[];
  changed: boolean;
}

/** Multi-device ext sync constants (safe under khorad's 2 MiB MAX_HTTP_BODY_BYTES) */
export const GLB_MODELS_EXT_NAMESPACE = 'ui.models3d';
export const GLB_MODELS_MANIFEST_KEY = 'manifest';
export const GLB_BLOBS_EXT_NAMESPACE = 'ui.modelblobs';
export const GLB_CHUNK_BYTES = 512 * 1024;

const LS_LOCAL_GLB_REVS = 'khora_glb_model_revs_v1';
const B64_SLICE_BYTES = 8192;
const MAX_REMOTE_GLB_CHUNKS = 256; // Up to 128 MiB per GLB model

interface RemoteGlbBlobChunkPayload {
  rev: string;
  mimeType: string;
  index: number;
  total: number;
  b64: string;
}

interface RemoteGlbModelsManifestPayload {
  schema_version: 1;
  models: GlbModelMeta[];
}

export function makeGlbModelId(): string {
  return `glb_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;
}

export function makeGlbBlobRev(blobSize: number): string {
  return `${Date.now().toString(36)}_${Math.max(0, Math.round(blobSize))}_${Math.random().toString(36).slice(2, 6)}`;
}

// ==================== IndexedDB Persistence (`khora_glb_models_v1`) ====================

const IDB_NAME = 'khora_glb_models_v1';
const IDB_VERSION = 1;
const STORE_MODELS = 'models';
const STORE_BLOBS = 'blobs';

interface GlbBlobRecord {
  id: string;
  blob: Blob;
}

let dbPromise: Promise<IDBDatabase> | null = null;

function openGlbDb(): Promise<IDBDatabase> {
  if (dbPromise) return dbPromise;
  dbPromise = new Promise((resolve, reject) => {
    if (typeof indexedDB === 'undefined') {
      reject(new Error('当前浏览器不支持 IndexedDB 本地存储'));
      return;
    }
    const req = indexedDB.open(IDB_NAME, IDB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_MODELS)) {
        db.createObjectStore(STORE_MODELS, { keyPath: 'id' });
      }
      if (!db.objectStoreNames.contains(STORE_BLOBS)) {
        db.createObjectStore(STORE_BLOBS, { keyPath: 'id' });
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => {
      dbPromise = null;
      reject(req.error ?? new Error('打开本地 3D 模型数据库失败'));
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

// In-memory ObjectURL cache keyed by model `id`
const modelUrlCache = new Map<string, string>();
const pendingModelUrlLoads = new Map<string, Promise<string | null>>();

export function getCachedGlbModelUrl(id: string): string | null {
  return modelUrlCache.get(id) ?? null;
}

export function revokeGlbModelUrl(id: string): void {
  const existing = modelUrlCache.get(id);
  if (existing) {
    URL.revokeObjectURL(existing);
    modelUrlCache.delete(id);
  }
}

export function revokeAllGlbModelUrls(): void {
  for (const [id, url] of Array.from(modelUrlCache.entries())) {
    URL.revokeObjectURL(url);
    modelUrlCache.delete(id);
  }
}

export async function listGlbModels(): Promise<GlbModelMeta[]> {
  try {
    const db = await openGlbDb();
    const tx = db.transaction(STORE_MODELS, 'readonly');
    const store = tx.objectStore(STORE_MODELS);
    const items = await idbReqToPromise<GlbModelMeta[]>(store.getAll());
    return (items ?? []).sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
  } catch {
    return [];
  }
}

export async function getGlbModelMeta(id: string): Promise<GlbModelMeta | null> {
  try {
    const db = await openGlbDb();
    const tx = db.transaction(STORE_MODELS, 'readonly');
    const item = await idbReqToPromise<GlbModelMeta | undefined>(
      tx.objectStore(STORE_MODELS).get(id),
    );
    return item ?? null;
  } catch {
    return null;
  }
}

export async function saveGlbModelMeta(
  meta: GlbModelMeta,
  preserveTimestamp = false,
): Promise<GlbModelMeta> {
  const db = await openGlbDb();
  const nextMeta: GlbModelMeta = {
    ...meta,
    targetHeight:
      Number.isFinite(meta.targetHeight) && meta.targetHeight > 0.05
        ? meta.targetHeight
        : DEFAULT_GLB_TARGET_HEIGHT,
    updatedAt: preserveTimestamp ? meta.updatedAt : Date.now(),
  };
  const tx = db.transaction(STORE_MODELS, 'readwrite');
  tx.objectStore(STORE_MODELS).put(nextMeta);
  await txDone(tx);
  return nextMeta;
}

export async function saveGlbModelBlob(id: string, blob: Blob): Promise<string> {
  const db = await openGlbDb();
  const tx = db.transaction(STORE_BLOBS, 'readwrite');
  const rec: GlbBlobRecord = { id, blob };
  tx.objectStore(STORE_BLOBS).put(rec);
  await txDone(tx);
  revokeGlbModelUrl(id);
  const url = URL.createObjectURL(blob);
  modelUrlCache.set(id, url);
  return url;
}

export async function getGlbModelBlob(id: string): Promise<Blob | null> {
  try {
    const db = await openGlbDb();
    const tx = db.transaction(STORE_BLOBS, 'readonly');
    const rec = await idbReqToPromise<GlbBlobRecord | undefined>(
      tx.objectStore(STORE_BLOBS).get(id),
    );
    return rec?.blob ?? null;
  } catch {
    return null;
  }
}

export async function deleteGlbModel(id: string): Promise<void> {
  const db = await openGlbDb();
  const tx = db.transaction([STORE_MODELS, STORE_BLOBS], 'readwrite');
  tx.objectStore(STORE_MODELS).delete(id);
  tx.objectStore(STORE_BLOBS).delete(id);
  await txDone(tx);
  revokeGlbModelUrl(id);
  deleteLocalGlbBlobRev(id);
}

export async function ensureGlbModelUrl(id: string): Promise<string | null> {
  const cached = modelUrlCache.get(id);
  if (cached) return cached;

  const inflight = pendingModelUrlLoads.get(id);
  if (inflight) return inflight;

  const task = (async (): Promise<string | null> => {
    try {
      const blob = await getGlbModelBlob(id);
      if (!blob) return null;
      const existing = modelUrlCache.get(id);
      if (existing) return existing;
      const url = URL.createObjectURL(blob);
      modelUrlCache.set(id, url);
      return url;
    } finally {
      pendingModelUrlLoads.delete(id);
    }
  })();

  pendingModelUrlLoads.set(id, task);
  return task;
}

export async function ensureAllGlbModelUrls(
  models: GlbModelMeta[],
): Promise<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const model of models) {
    const url = await ensureGlbModelUrl(model.id);
    if (url) {
      out[model.id] = url;
    }
  }
  return out;
}

// ==================== Three.js Disposal & Animation Helpers ====================

function disposeMaterialTextures(
  mat: THREE.Material,
  disposedTextures: Set<THREE.Texture>,
): void {
  const record = mat as unknown as Record<string, unknown>;
  for (const value of Object.values(record)) {
    if (value instanceof THREE.Texture && !disposedTextures.has(value)) {
      disposedTextures.add(value);
      value.dispose();
    }
  }
}

export function disposeThreeObjectTree(root: THREE.Object3D): void {
  const disposedGeometries = new Set<THREE.BufferGeometry>();
  const disposedMaterials = new Set<THREE.Material>();
  const disposedTextures = new Set<THREE.Texture>();

  root.traverse((obj) => {
    if (!(obj instanceof THREE.Mesh)) return;
    if (obj.geometry && !disposedGeometries.has(obj.geometry)) {
      disposedGeometries.add(obj.geometry);
      obj.geometry.dispose();
    }
    const mats = Array.isArray(obj.material) ? obj.material : [obj.material];
    for (const mat of mats) {
      if (!mat || disposedMaterials.has(mat)) continue;
      disposedMaterials.add(mat);
      disposeMaterialTextures(mat, disposedTextures);
      mat.dispose();
    }
  });
}

function findFirstMatchingClip(
  clips: THREE.AnimationClip[],
  patterns: RegExp[],
): THREE.AnimationClip | undefined {
  for (const pattern of patterns) {
    const hit = clips.find((clip) => pattern.test(clip.name));
    if (hit) return hit;
  }
  return undefined;
}

/**
 * Automatically maps common skeletal clip names from Tripo3D / Meshy / Hunyuan3D /
 * Mixamo / Blender / ReadyPlayerMe / VRoid exports to Khora semantic roles.
 */
export function matchGlbClipsByRole(
  clips: THREE.AnimationClip[],
): Partial<Record<GlbAnimationRole, THREE.AnimationClip>> {
  if (!clips.length) return {};

  const clipsByRole: Partial<Record<GlbAnimationRole, THREE.AnimationClip>> = {};

  const idleClip = findFirstMatchingClip(clips, [
    /(?:^|[^a-z])(?:idle|stand|standing|breath|breathing|rest|wait|default)(?:$|[^a-z])/i,
    /idle|待机|站立|呼吸/i,
  ]);
  if (idleClip) clipsByRole.idle = idleClip;

  const walkClip = findFirstMatchingClip(clips, [
    /(?:^|[^a-z])(?:walk|walking|jog|jogging|stride)(?:$|[^a-z])/i,
    /(?:^|[^a-z])(?:run|running|sprint|move|moving|locomotion)(?:$|[^a-z])/i,
    /walk|run|走|跑|移动/i,
  ]);
  if (walkClip) clipsByRole.walk = walkClip;

  const sitClip = findFirstMatchingClip(clips, [
    /(?:^|[^a-z])(?:sit|sitting|seated|chair|seat)(?:$|[^a-z])/i,
    /sit|坐/i,
  ]);
  if (sitClip) clipsByRole.sit = sitClip;

  const workClip = findFirstMatchingClip(clips, [
    /(?:^|[^a-z])(?:work|working|type|typing|keyboard|code|coding|desk|write|writing)(?:$|[^a-z])/i,
    /(?:^|[^a-z])(?:talk|talking|action|think|thinking)(?:$|[^a-z])/i,
    /work|type|工作|打字|敲键盘/i,
  ]);
  if (workClip) clipsByRole.work = workClip;

  // If the GLB has animations with generic names (e.g. "mixamo.com" / "Take 001" / "ArmatureAction")
  // and none matched any semantic role, bind the first clip to `idle` so it still plays smoothly.
  if (Object.keys(clipsByRole).length === 0) {
    clipsByRole.idle = clips[0];
  }

  return clipsByRole;
}

function isBinaryGlbBuffer(buffer: ArrayBuffer): boolean {
  if (buffer.byteLength < 12) return false;
  const header = new Uint8Array(buffer, 0, 4);
  // Magic ASCII "glTF" (0x67, 0x6C, 0x54, 0x46)
  return header[0] === 0x67 && header[1] === 0x6c && header[2] === 0x54 && header[3] === 0x46;
}

// ==================== Inspection & Normalization ====================

/**
 * Parses an external `.glb` (or self-contained `.gltf`) Blob in memory via `GLTFLoader`,
 * verifies it contains valid renderable geometry, discovers all embedded animation clips,
 * and cleans up temporary Three.js resources immediately.
 */
export async function inspectGlbBlob(
  blob: Blob,
  fileName: string,
): Promise<GlbInspectionResult> {
  if (!blob || blob.size === 0) {
    throw new Error('模型文件内容为空，请选择有效的 .glb 或嵌入式 .gltf 文件');
  }

  const buffer = await blob.arrayBuffer();
  const isGlb = isBinaryGlbBuffer(buffer);
  const lowerName = fileName.trim().toLowerCase();

  let parseInput: ArrayBuffer | string = buffer;
  if (!isGlb) {
    if (lowerName.endsWith('.gltf') || !lowerName.endsWith('.glb')) {
      const text = new TextDecoder('utf-8').decode(buffer).trim();
      if (!text.startsWith('{')) {
        throw new Error('无法识别的 3D 模型格式，请上传标准二进制 .glb 或嵌入式 .gltf 文件');
      }
      parseInput = text;
    } else {
      throw new Error('文件头不符合二进制 .glb 规范，请确认文件未损坏');
    }
  }

  const loader = new GLTFLoader();
  let gltf;
  try {
    gltf = await loader.parseAsync(parseInput, '');
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(
      `解析 3D 模型失败：${detail}（若使用 .gltf，请导出为内嵌贴图/缓冲区的单文件 .glb）`,
    );
  }

  try {
    let meshCount = 0;
    let hasSkeleton = false;

    gltf.scene.updateMatrixWorld(true);
    gltf.scene.traverse((obj) => {
      if (obj instanceof THREE.SkinnedMesh) {
        hasSkeleton = true;
      }
      if (obj instanceof THREE.Mesh) {
        const pos = obj.geometry?.attributes?.position;
        if (pos && pos.count > 0) {
          meshCount += 1;
        }
      }
    });

    if (meshCount === 0) {
      throw new Error('该 3D 模型不包含可渲染网格 (Mesh)，请检查导出选项');
    }

    const box = new THREE.Box3().setFromObject(gltf.scene);
    const size = new THREE.Vector3();
    box.getSize(size);
    if (
      box.isEmpty() ||
      !Number.isFinite(size.x) ||
      !Number.isFinite(size.y) ||
      !Number.isFinite(size.z) ||
      Math.max(size.x, size.y, size.z) < 1e-6
    ) {
      throw new Error('该 3D 模型包围盒无效或尺寸为零，无法正常缩放展示');
    }

    const animationNames = (gltf.animations ?? []).map((clip, idx) =>
      clip.name && clip.name.trim() ? clip.name.trim() : `Clip_${idx + 1}`,
    );

    return {
      animationNames,
      sizeBytes: blob.size,
      meshCount,
      hasSkeleton,
    };
  } finally {
    disposeThreeObjectTree(gltf.scene);
  }
}

/**
 * Convenience importer: validates a user-chosen `.glb` / `.gltf` File, stores its binary Blob
 * and metadata in IndexedDB, and returns the ready-to-render cached ObjectURL.
 */
export async function importGlbFileToStore(
  file: File,
  options?: {
    name?: string;
    authorNote?: string;
    targetHeight?: number;
    yawOffsetDeg?: number;
  },
): Promise<{ meta: GlbModelMeta; blob: Blob; url: string }> {
  const inspected = await inspectGlbBlob(file, file.name);
  const now = Date.now();
  const id = makeGlbModelId();
  const defaultName = file.name.replace(/\.(glb|gltf)$/i, '').trim() || '外部 3D 角色';
  const targetHeight =
    typeof options?.targetHeight === 'number' &&
    Number.isFinite(options.targetHeight) &&
    options.targetHeight > 0.05
      ? options.targetHeight
      : DEFAULT_GLB_TARGET_HEIGHT;

  const meta: GlbModelMeta = {
    id,
    name: options?.name?.trim() || defaultName,
    fileName: file.name,
    sizeBytes: inspected.sizeBytes,
    authorNote: options?.authorNote?.trim() || undefined,
    animationNames: inspected.animationNames,
    targetHeight,
    yawOffsetDeg: options?.yawOffsetDeg ?? 0,
    blobRev: makeGlbBlobRev(file.size),
    createdAt: now,
    updatedAt: now,
  };

  const url = await saveGlbModelBlob(id, file);
  const savedMeta = await saveGlbModelMeta(meta, true);
  setLocalGlbBlobRev(id, savedMeta.blobRev);

  return { meta: savedMeta, blob: file, url };
}

/**
 * Runtime 3D Instance Builder:
 * - Loads a `.glb` / `.gltf` URL via `GLTFLoader`
 * - Enables `castShadow` & `receiveShadow` on all mesh descendants
 * - Computes `Box3().setFromObject(gltf.scene)`, uniformly scales to `targetHeight` (default 1.14m),
 *   centers X/Z at 0, and grounds `min.y` cleanly at `y = 0`
 * - Applies `yawOffsetDeg` on the inner wrapper so models facing -Z / ±X align cleanly
 * - Creates a `THREE.AnimationMixer` and role-matched clip lookup if animations exist
 */
export async function loadNormalizedGlbInstance(
  modelId: string,
  url: string,
  targetHeight = DEFAULT_GLB_TARGET_HEIGHT,
  yawOffsetDeg = 0,
): Promise<NormalizedGlbInstance> {
  const loader = new GLTFLoader();
  const gltf = await loader.loadAsync(url);

  const modelRoot = gltf.scene;
  modelRoot.traverse((obj) => {
    if (obj instanceof THREE.Mesh) {
      obj.castShadow = true;
      obj.receiveShadow = true;
      if (obj instanceof THREE.SkinnedMesh) {
        // Prevent animated skinned limbs from disappearing when root bone moves outside bind-pose bounds
        obj.frustumCulled = false;
      }
    }
  });

  modelRoot.updateMatrixWorld(true);
  const box = new THREE.Box3().setFromObject(modelRoot);
  const size = new THREE.Vector3();
  const center = new THREE.Vector3();
  box.getSize(size);
  box.getCenter(center);

  const safeTargetHeight =
    Number.isFinite(targetHeight) && targetHeight > 0.05
      ? targetHeight
      : DEFAULT_GLB_TARGET_HEIGHT;

  let uniformScale = 1;
  if (Number.isFinite(size.y) && size.y > 1e-4) {
    uniformScale = safeTargetHeight / size.y;
  } else {
    const maxDim = Math.max(size.x, size.y, size.z);
    if (Number.isFinite(maxDim) && maxDim > 1e-4) {
      uniformScale = safeTargetHeight / maxDim;
    }
  }

  const group = new THREE.Group();
  group.name = `glb_actor_${modelId}`;

  const innerGroup = new THREE.Group();
  innerGroup.name = `glb_inner_${modelId}`;

  const normGroup = new THREE.Group();
  normGroup.name = `glb_norm_${modelId}`;
  normGroup.add(modelRoot);
  normGroup.scale.setScalar(uniformScale);
  normGroup.position.set(
    -center.x * uniformScale,
    -box.min.y * uniformScale,
    -center.z * uniformScale,
  );

  const safeYawDeg = Number.isFinite(yawOffsetDeg) ? yawOffsetDeg : 0;
  innerGroup.rotation.y = THREE.MathUtils.degToRad(safeYawDeg);
  innerGroup.add(normGroup);

  group.add(innerGroup);
  group.updateMatrixWorld(true);

  const clips = gltf.animations ?? [];
  const mixer = clips.length > 0 ? new THREE.AnimationMixer(modelRoot) : null;
  const clipsByRole = matchGlbClipsByRole(clips);

  let disposed = false;
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    if (mixer) {
      mixer.stopAllAction();
      mixer.uncacheRoot(modelRoot);
    }
    disposeThreeObjectTree(modelRoot);
    group.clear();
  };

  return {
    modelId,
    group,
    innerGroup,
    modelRoot,
    mixer,
    clips,
    clipsByRole,
    targetHeight: safeTargetHeight,
    dispose,
  };
}

// ==================== Multi-Device Sync Helpers ====================

/**
 * Collision-safe remote key matching `^[A-Za-z0-9._-]{1,128}$`.
 */
export function makeRemoteGlbChunkKey(modelId: string, chunkIndex: number): string {
  const sanitized = modelId.replace(/[^A-Za-z0-9._-]/g, '_').slice(0, 112) || 'model';
  const idx = Math.max(0, Math.floor(chunkIndex));
  return `${sanitized}__c${idx}`.slice(0, 128);
}

function uint8ArrayToBase64(bytes: Uint8Array): string {
  let binary = '';
  for (let offset = 0; offset < bytes.length; offset += B64_SLICE_BYTES) {
    const slice = bytes.subarray(offset, Math.min(bytes.length, offset + B64_SLICE_BYTES));
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

function base64ToUint8Array(b64: string): Uint8Array {
  const binary = atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

function readLocalGlbRevs(): Record<string, string> {
  try {
    const raw = localStorage.getItem(LS_LOCAL_GLB_REVS);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    return parsed as Record<string, string>;
  } catch {
    return {};
  }
}

function writeLocalGlbRevs(map: Record<string, string>): void {
  try {
    localStorage.setItem(LS_LOCAL_GLB_REVS, JSON.stringify(map));
  } catch {
    // ignore storage quota errors
  }
}

export function getLocalGlbBlobRev(modelId: string): string | undefined {
  return readLocalGlbRevs()[modelId];
}

export function setLocalGlbBlobRev(modelId: string, rev: string): void {
  const map = readLocalGlbRevs();
  map[modelId] = rev;
  writeLocalGlbRevs(map);
}

export function deleteLocalGlbBlobRev(modelId: string): void {
  const map = readLocalGlbRevs();
  if (modelId in map) {
    delete map[modelId];
    writeLocalGlbRevs(map);
  }
}

// ==================== Multi-Device Chunked Sync Operations ====================

/**
 * Uploads a `.glb` / `.gltf` model's binary payload in 512KB base64 chunks to
 * `ui.modelblobs` via `ExtSyncTransport`, updates local revision tracking & metadata,
 * and cleans up any trailing chunks if a previous upload was larger.
 */
export async function uploadGlbModelToTransport(
  transport: ExtSyncTransport,
  meta: GlbModelMeta,
  blob?: Blob | null,
  onChunkProgress?: (completed: number, total: number) => void,
): Promise<GlbModelMeta> {
  const resolvedBlob = blob ?? (await getGlbModelBlob(meta.id));
  if (!resolvedBlob) {
    return meta;
  }

  const buffer = await resolvedBlob.arrayBuffer();
  const totalBytes = buffer.byteLength;
  const chunkCount = Math.max(1, Math.ceil(totalBytes / GLB_CHUNK_BYTES));
  const mimeType = resolvedBlob.type || 'model/gltf-binary';
  const blobRev = meta.blobRev || makeGlbBlobRev(totalBytes);

  for (let index = 0; index < chunkCount; index += 1) {
    const start = index * GLB_CHUNK_BYTES;
    const len = Math.min(GLB_CHUNK_BYTES, Math.max(0, totalBytes - start));
    const slice = new Uint8Array(buffer, start, len);
    const payload: RemoteGlbBlobChunkPayload = {
      rev: blobRev,
      mimeType,
      index,
      total: chunkCount,
      b64: uint8ArrayToBase64(slice),
    };
    const key = makeRemoteGlbChunkKey(meta.id, index);
    await transport.put(GLB_BLOBS_EXT_NAMESPACE, key, payload);
    onChunkProgress?.(index + 1, chunkCount);
  }

  // Best-effort cleanup of stale trailing chunks if model shrank on replacement
  const prevChunks = typeof meta.chunkCount === 'number' ? Math.floor(meta.chunkCount) : 0;
  if (prevChunks > chunkCount) {
    for (let index = chunkCount; index < prevChunks; index += 1) {
      const key = makeRemoteGlbChunkKey(meta.id, index);
      await transport.del(GLB_BLOBS_EXT_NAMESPACE, key).catch(() => {
        // ignore orphan cleanup failure
      });
    }
  }

  setLocalGlbBlobRev(meta.id, blobRev);

  const updatedMeta: GlbModelMeta = {
    ...meta,
    sizeBytes: totalBytes,
    blobRev,
    chunkCount,
  };
  return saveGlbModelMeta(updatedMeta, true);
}

/**
 * Deletes all uploaded binary chunks of a 3D model from remote ext storage.
 */
export async function deleteGlbModelFromTransport(
  transport: ExtSyncTransport,
  modelId: string,
  chunkCount = 1,
): Promise<void> {
  const count = Math.max(1, Math.floor(chunkCount));
  for (let index = 0; index < count; index += 1) {
    const key = makeRemoteGlbChunkKey(modelId, index);
    await transport.del(GLB_BLOBS_EXT_NAMESPACE, key).catch(() => {
      // Best-effort orphan cleanup
    });
  }
  deleteLocalGlbBlobRev(modelId);
}

/**
 * Publishes the complete `GlbModelMeta[]` manifest to `ui.models3d/manifest`.
 */
export async function pushGlbModelsManifest(
  transport: ExtSyncTransport,
  models: GlbModelMeta[],
): Promise<ExtSyncDoc> {
  const payload: RemoteGlbModelsManifestPayload = {
    schema_version: 1,
    models,
  };
  return transport.put(GLB_MODELS_EXT_NAMESPACE, GLB_MODELS_MANIFEST_KEY, payload);
}

function extractModelsFromManifest(data: unknown): GlbModelMeta[] | null {
  if (!data || typeof data !== 'object') return null;
  const obj = data as Partial<RemoteGlbModelsManifestPayload>;
  if (!Array.isArray(obj.models)) return null;
  return obj.models
    .filter(
      (m): m is GlbModelMeta =>
        Boolean(m) &&
        typeof m === 'object' &&
        typeof m.id === 'string' &&
        typeof m.name === 'string' &&
        typeof m.fileName === 'string',
    )
    .map((m) => ({
      ...m,
      sizeBytes: typeof m.sizeBytes === 'number' && Number.isFinite(m.sizeBytes) ? m.sizeBytes : 0,
      animationNames: Array.isArray(m.animationNames)
        ? m.animationNames.filter((n): n is string => typeof n === 'string')
        : [],
      targetHeight:
        typeof m.targetHeight === 'number' &&
        Number.isFinite(m.targetHeight) &&
        m.targetHeight > 0.05
          ? m.targetHeight
          : DEFAULT_GLB_TARGET_HEIGHT,
      yawOffsetDeg:
        typeof m.yawOffsetDeg === 'number' && Number.isFinite(m.yawOffsetDeg)
          ? m.yawOffsetDeg
          : 0,
      blobRev: typeof m.blobRev === 'string' ? m.blobRev : '',
      createdAt: typeof m.createdAt === 'number' ? m.createdAt : Date.now(),
      updatedAt: typeof m.updatedAt === 'number' ? m.updatedAt : Date.now(),
    }));
}

async function downloadGlbModelFromTransport(
  transport: ExtSyncTransport,
  meta: GlbModelMeta,
): Promise<{ blob: Blob; rev: string } | null> {
  const expectedChunks = Math.max(1, Math.floor(meta.chunkCount ?? 1));
  const parts: Uint8Array[] = [];
  let mimeType = 'model/gltf-binary';
  let resolvedRev = meta.blobRev || '';
  let totalChunks = expectedChunks;

  for (let index = 0; index < totalChunks; index += 1) {
    const key = makeRemoteGlbChunkKey(meta.id, index);
    const doc = await transport.get(GLB_BLOBS_EXT_NAMESPACE, key);
    if (!doc || !doc.data || typeof doc.data !== 'object') {
      return null;
    }
    const chunk = doc.data as Partial<RemoteGlbBlobChunkPayload>;
    if (typeof chunk.b64 !== 'string') {
      return null;
    }
    if (index === 0) {
      if (typeof chunk.mimeType === 'string' && chunk.mimeType) {
        mimeType = chunk.mimeType;
      }
      if (typeof chunk.rev === 'string' && chunk.rev) {
        resolvedRev = chunk.rev;
      }
      if (
        typeof chunk.total === 'number' &&
        chunk.total >= 1 &&
        chunk.total <= MAX_REMOTE_GLB_CHUNKS
      ) {
        totalChunks = Math.floor(chunk.total);
      }
    }
    parts.push(base64ToUint8Array(chunk.b64));
  }

  const blobParts: BlobPart[] = parts.map((p) => {
    const copy = new Uint8Array(p.byteLength);
    copy.set(p);
    return copy.buffer;
  });

  return {
    blob: new Blob(blobParts, { type: mimeType }),
    rev: resolvedRev,
  };
}

function modelsEqual(a: GlbModelMeta | undefined, b: GlbModelMeta): boolean {
  if (!a) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * Pulls the remote 3D model manifest and syncs binary chunks to IndexedDB.
 * Preserves unsynced local-only models (where `chunkCount` is absent) and merges them
 * safely into the remote manifest without data loss (matching `spriteSync.ts`).
 */
export async function pullGlbModelsFromTransport(
  transport: ExtSyncTransport,
  localModels: GlbModelMeta[],
  opts?: {
    knownRemoteVersion?: number;
    force?: boolean;
    onProgress?: (msg: string) => void;
  },
): Promise<PullGlbModelsResult> {
  const doc = await transport.get(GLB_MODELS_EXT_NAMESPACE, GLB_MODELS_MANIFEST_KEY);

  // Remote manifest has never been initialized yet
  if (!doc) {
    if (localModels.length === 0) {
      return { remoteVersion: 0, models: localModels, changed: false };
    }
    opts?.onProgress?.(`正在初始化 3D 模型多端同步 (${localModels.length} 个本地模型)...`);
    const uploadedModels: GlbModelMeta[] = [];
    for (const model of localModels) {
      const updated = await uploadGlbModelToTransport(transport, model);
      uploadedModels.push(updated);
    }
    const pushed = await pushGlbModelsManifest(transport, uploadedModels);
    const sorted = [...uploadedModels].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
    return {
      remoteVersion: pushed.version,
      models: sorted,
      changed: true,
    };
  }

  // Fast no-op path for background polling when remote version hasn't moved
  if (!opts?.force && opts?.knownRemoteVersion && doc.version <= opts.knownRemoteVersion) {
    return {
      remoteVersion: doc.version,
      models: localModels,
      changed: false,
    };
  }

  const remoteModels = extractModelsFromManifest(doc.data);
  if (!remoteModels) {
    return {
      remoteVersion: doc.version,
      models: localModels,
      changed: false,
    };
  }

  const localById = new Map<string, GlbModelMeta>(localModels.map((m) => [m.id, m]));
  const remoteIds = new Set<string>(remoteModels.map((m) => m.id));
  let changed = false;

  for (const remoteModel of remoteModels) {
    const localModel = localById.get(remoteModel.id);
    const existingBlob = await getGlbModelBlob(remoteModel.id);
    const knownRev = getLocalGlbBlobRev(remoteModel.id) ?? localModel?.blobRev;
    const needsDownload =
      !existingBlob || Boolean(remoteModel.blobRev && knownRev !== remoteModel.blobRev);

    if (needsDownload) {
      opts?.onProgress?.(`正在同步 3D 模型「${remoteModel.name}」...`);
      const downloaded = await downloadGlbModelFromTransport(transport, remoteModel);
      if (downloaded) {
        await saveGlbModelBlob(remoteModel.id, downloaded.blob);
        const revToRecord = remoteModel.blobRev || downloaded.rev;
        if (revToRecord) {
          setLocalGlbBlobRev(remoteModel.id, revToRecord);
        }
        changed = true;
      }
    } else if (remoteModel.blobRev && !getLocalGlbBlobRev(remoteModel.id)) {
      setLocalGlbBlobRev(remoteModel.id, remoteModel.blobRev);
    }

    if (!modelsEqual(localModel, remoteModel)) {
      await saveGlbModelMeta(remoteModel, true);
      changed = true;
    }
  }

  // Reconcile local-only models not present in remote manifest:
  // - If a local model has NEVER been uploaded to remote yet (`chunkCount` absent), preserve & upload it!
  // - Only delete a local model if it was previously synced and removed on another device.
  const unsyncedLocalModels: GlbModelMeta[] = [];
  if (doc.version > 0) {
    for (const localModel of localModels) {
      if (remoteIds.has(localModel.id)) continue;
      const wasPreviouslySynced = typeof localModel.chunkCount === 'number';
      if (!wasPreviouslySynced && !opts?.knownRemoteVersion) {
        unsyncedLocalModels.push(localModel);
      } else {
        await deleteGlbModel(localModel.id);
        changed = true;
      }
    }
  }

  if (unsyncedLocalModels.length > 0) {
    opts?.onProgress?.(`正在将本机 ${unsyncedLocalModels.length} 个未同步 3D 模型推送至多端...`);
    const uploadedNew: GlbModelMeta[] = [];
    for (const lm of unsyncedLocalModels) {
      const updated = await uploadGlbModelToTransport(transport, lm);
      uploadedNew.push(updated);
    }
    const combined = [...remoteModels, ...uploadedNew].sort(
      (a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0),
    );
    const pushed = await pushGlbModelsManifest(transport, combined);
    return {
      remoteVersion: pushed.version,
      models: combined,
      changed: true,
    };
  }

  const sortedRemote = [...remoteModels].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
  return {
    remoteVersion: doc.version,
    models: sortedRemote,
    changed,
  };
}
