import { KhoraApiError, type KhoraRestClient } from './khoraClient';
import {
  SPRITE_ACTION_SLOTS,
  type SpriteActionPack,
  type SpriteActionSlot,
  type SpriteSheetClipMeta,
  deleteSpriteClipBlob,
  deleteSpritePack,
  getSpriteClipBlob,
  makeBlobRev,
  saveSpriteClipBlob,
  saveSpritePack,
  spriteBlobKey,
} from './spritePacks';

export const SPRITE_PACKS_EXT_NAMESPACE = 'ui.spritepacks';
export const SPRITE_PACKS_MANIFEST_KEY = 'manifest';
export const SPRITE_BLOBS_EXT_NAMESPACE = 'ui.spriteblobs';
/** 512 KB raw binary -> ~683 KB base64 JSON, well under khorad's 2 MiB MAX_HTTP_BODY_BYTES */
export const SPRITE_BLOB_CHUNK_BYTES = 512 * 1024;

const LS_LOCAL_BLOB_REVS = 'khora_sprite_blob_revs_v1';
const B64_SLICE_BYTES = 8192;

export type SpriteSyncMode = 'live' | 'dev' | 'local';

export interface ExtSyncDoc {
  namespace: string;
  key: string;
  version: number;
  data: unknown;
  updated_at: number;
}

export interface ExtSyncTransport {
  kind: 'live' | 'dev';
  get(ns: string, key: string): Promise<ExtSyncDoc | null>;
  put(ns: string, key: string, data: unknown): Promise<ExtSyncDoc>;
  del(ns: string, key: string): Promise<void>;
}

interface RemoteBlobChunkPayload {
  rev: string;
  mimeType: string;
  index: number;
  total: number;
  b64: string;
}

interface RemotePacksManifestPayload {
  schema_version: 1;
  packs: SpriteActionPack[];
}

export interface PullSpritePacksResult {
  remoteVersion: number;
  packs: SpriteActionPack[];
  changed: boolean;
}

// ==================== Transport Implementations ====================

export function createLiveExtTransport(client: KhoraRestClient): ExtSyncTransport {
  return {
    kind: 'live',
    async get(ns: string, key: string): Promise<ExtSyncDoc | null> {
      try {
        return await client.getExtDoc(ns, key);
      } catch (err) {
        if (err instanceof KhoraApiError && (err.status === 404 || err.errCode === 4003)) {
          return null;
        }
        throw err;
      }
    },
    async put(ns: string, key: string, data: unknown): Promise<ExtSyncDoc> {
      return client.putExtDoc(ns, key, data);
    },
    async del(ns: string, key: string): Promise<void> {
      try {
        await client.deleteExtDoc(ns, key);
      } catch (err) {
        if (err instanceof KhoraApiError && (err.status === 404 || err.errCode === 4003)) {
          return;
        }
        throw err;
      }
    },
  };
}

export function createDevExtTransport(): ExtSyncTransport {
  return {
    kind: 'dev',
    async get(ns: string, key: string): Promise<ExtSyncDoc | null> {
      const resp = await fetch(
        `/__khora_dev_sync/ext/${encodeURIComponent(ns)}/${encodeURIComponent(key)}`,
        { method: 'GET', cache: 'no-store' },
      );
      if (resp.status === 404) return null;
      if (!resp.ok) {
        throw new Error(`Dev sync GET ${ns}/${key} failed (HTTP ${resp.status})`);
      }
      return (await resp.json()) as ExtSyncDoc;
    },
    async put(ns: string, key: string, data: unknown): Promise<ExtSyncDoc> {
      const resp = await fetch(
        `/__khora_dev_sync/ext/${encodeURIComponent(ns)}/${encodeURIComponent(key)}`,
        {
          method: 'PUT',
          cache: 'no-store',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ data }),
        },
      );
      if (!resp.ok) {
        throw new Error(`Dev sync PUT ${ns}/${key} failed (HTTP ${resp.status})`);
      }
      return (await resp.json()) as ExtSyncDoc;
    },
    async del(ns: string, key: string): Promise<void> {
      const resp = await fetch(
        `/__khora_dev_sync/ext/${encodeURIComponent(ns)}/${encodeURIComponent(key)}`,
        { method: 'DELETE', cache: 'no-store' },
      );
      if (resp.status === 404) return;
      if (!resp.ok) {
        throw new Error(`Dev sync DELETE ${ns}/${key} failed (HTTP ${resp.status})`);
      }
    },
  };
}

let devSyncProbePromise: Promise<boolean> | null = null;

export function probeDevExtSyncAvailable(): Promise<boolean> {
  if (devSyncProbePromise) return devSyncProbePromise;
  devSyncProbePromise = (async () => {
    try {
      const resp = await fetch('/__khora_dev_sync/ping', {
        method: 'GET',
        cache: 'no-store',
      });
      if (!resp.ok) return false;
      const contentType = resp.headers.get('content-type') || '';
      if (!contentType.includes('application/json')) return false;
      const json = (await resp.json()) as { ok?: unknown };
      return json?.ok === true;
    } catch {
      return false;
    }
  })();
  return devSyncProbePromise;
}

// ==================== Key & Binary Helpers ====================

const PULL_BLOB_CONCURRENCY = 4;

function sanitizeIdent(raw: string): string {
  return raw.replace(/[^A-Za-z0-9._-]/g, '_').slice(0, 84) || 'pack';
}

/**
 * Collision-safe remote key matching `^[A-Za-z0-9._-]{1,128}$`.
 * - variantIdx === 0 (primary): `${sanitized}__${slot}__c${chunkIndex}` (100% backwards-compatible)
 * - variantIdx > 0 (extra variant): `${sanitized}__${slot}__v${variantIdx}__c${chunkIndex}`
 */
export function makeRemoteBlobChunkKey(
  packId: string,
  slot: SpriteActionSlot,
  chunkIndex: number,
  variantIdx = 0,
): string {
  const sanitized = sanitizeIdent(packId);
  const idx = Math.max(0, Math.floor(chunkIndex));
  const vIdx = Math.max(0, Math.floor(variantIdx));
  if (vIdx === 0) {
    return `${sanitized}__${slot}__c${idx}`.slice(0, 128);
  }
  return `${sanitized}__${slot}__v${vIdx}__c${idx}`.slice(0, 128);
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

// ==================== Local Blob Revision Cache ====================

function readLocalBlobRevs(): Record<string, string> {
  try {
    const raw = localStorage.getItem(LS_LOCAL_BLOB_REVS);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    return parsed as Record<string, string>;
  } catch {
    return {};
  }
}

function writeLocalBlobRevs(map: Record<string, string>): void {
  try {
    localStorage.setItem(LS_LOCAL_BLOB_REVS, JSON.stringify(map));
  } catch {
    // ignore quota errors
  }
}

export function getLocalBlobRev(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): string | undefined {
  return readLocalBlobRevs()[spriteBlobKey(packId, slot, variantIdx)];
}

export function setLocalBlobRev(
  packId: string,
  slot: SpriteActionSlot,
  rev: string,
  variantIdx = 0,
): void {
  const map = readLocalBlobRevs();
  map[spriteBlobKey(packId, slot, variantIdx)] = rev;
  writeLocalBlobRevs(map);
}

export function deleteLocalBlobRev(
  packId: string,
  slot: SpriteActionSlot,
  variantIdx = 0,
): void {
  const map = readLocalBlobRevs();
  const key = spriteBlobKey(packId, slot, variantIdx);
  if (key in map) {
    delete map[key];
    writeLocalBlobRevs(map);
  }
}

export function clearPackLocalBlobRevs(packId: string): void {
  const map = readLocalBlobRevs();
  const prefix = `${packId}:`;
  let mutated = false;
  for (const k of Object.keys(map)) {
    if (k.startsWith(prefix)) {
      delete map[k];
      mutated = true;
    }
  }
  if (mutated) writeLocalBlobRevs(map);
}

// ==================== Core Chunked Sync Operations ====================

export async function uploadSpriteClipToTransport(
  transport: ExtSyncTransport,
  packId: string,
  slot: SpriteActionSlot,
  blob: Blob,
  blobRev: string,
  onChunkProgress?: (completed: number, total: number) => void,
  variantIdx = 0,
): Promise<{ chunkCount: number }> {
  const buffer = await blob.arrayBuffer();
  const totalBytes = buffer.byteLength;
  const chunkCount = Math.max(1, Math.ceil(totalBytes / SPRITE_BLOB_CHUNK_BYTES));
  const mimeType = blob.type || 'image/webp';

  for (let index = 0; index < chunkCount; index += 1) {
    const start = index * SPRITE_BLOB_CHUNK_BYTES;
    const len = Math.min(SPRITE_BLOB_CHUNK_BYTES, Math.max(0, totalBytes - start));
    const slice = new Uint8Array(buffer, start, len);
    const payload: RemoteBlobChunkPayload = {
      rev: blobRev,
      mimeType,
      index,
      total: chunkCount,
      b64: uint8ArrayToBase64(slice),
    };
    const key = makeRemoteBlobChunkKey(packId, slot, index, variantIdx);
    await transport.put(SPRITE_BLOBS_EXT_NAMESPACE, key, payload);
    onChunkProgress?.(index + 1, chunkCount);
  }

  setLocalBlobRev(packId, slot, blobRev, variantIdx);
  return { chunkCount };
}

export async function deleteSpriteClipFromTransport(
  transport: ExtSyncTransport,
  packId: string,
  slot: SpriteActionSlot,
  chunkCount = 1,
  variantIdx = 0,
): Promise<void> {
  const count = Math.max(1, Math.floor(chunkCount));
  for (let index = 0; index < count; index += 1) {
    const key = makeRemoteBlobChunkKey(packId, slot, index, variantIdx);
    await transport.del(SPRITE_BLOBS_EXT_NAMESPACE, key).catch(() => {
      // Best-effort orphan cleanup
    });
  }
  deleteLocalBlobRev(packId, slot, variantIdx);
}

export async function deleteSpritePackBlobsFromTransport(
  transport: ExtSyncTransport,
  pack: SpriteActionPack,
): Promise<void> {
  for (const slot of SPRITE_ACTION_SLOTS) {
    const clip = pack.clips?.[slot];
    if (clip) {
      await deleteSpriteClipFromTransport(transport, pack.id, slot, clip.chunkCount ?? 1, 0);
    }
    const extras = pack.extraClips?.[slot];
    if (Array.isArray(extras) && extras.length > 0) {
      for (let i = 0; i < extras.length; i += 1) {
        const extraClip = extras[i];
        if (!extraClip) continue;
        await deleteSpriteClipFromTransport(
          transport,
          pack.id,
          slot,
          extraClip.chunkCount ?? 1,
          i + 1,
        );
      }
    }
  }
  clearPackLocalBlobRevs(pack.id);
}

export const deleteSpritePackFromRemote = deleteSpritePackBlobsFromTransport;

export async function uploadSpritePackBlobsToTransport(
  transport: ExtSyncTransport,
  pack: SpriteActionPack,
  onProgress?: (
    slot: SpriteActionSlot,
    chunkDone: number,
    chunkTotal: number,
    variantIdx?: number,
  ) => void,
): Promise<SpriteActionPack> {
  const nextClips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta>> = { ...pack.clips };
  const nextExtraClips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>> = {};
  if (pack.extraClips) {
    for (const slot of SPRITE_ACTION_SLOTS) {
      const list = pack.extraClips[slot];
      if (Array.isArray(list) && list.length > 0) {
        nextExtraClips[slot] = [...list];
      }
    }
  }
  let modified = false;
  let hasAnyExtras = Object.keys(nextExtraClips).length > 0;

  for (const slot of SPRITE_ACTION_SLOTS) {
    const clip = pack.clips?.[slot];
    if (clip) {
      const blob = await getSpriteClipBlob(pack.id, slot, 0);
      if (blob) {
        const blobRev = clip.blobRev || makeBlobRev(blob.size);
        const { chunkCount } = await uploadSpriteClipToTransport(
          transport,
          pack.id,
          slot,
          blob,
          blobRev,
          (done, total) => onProgress?.(slot, done, total, 0),
          0,
        );
        nextClips[slot] = { ...clip, blobRev, chunkCount };
        modified = true;
      }
    }

    const extras = nextExtraClips[slot];
    if (Array.isArray(extras) && extras.length > 0) {
      hasAnyExtras = true;
      for (let i = 0; i < extras.length; i += 1) {
        const extraClip = extras[i];
        if (!extraClip) continue;
        const vIdx = i + 1;
        const blob = await getSpriteClipBlob(pack.id, slot, vIdx);
        if (!blob) continue;
        const blobRev = extraClip.blobRev || makeBlobRev(blob.size);
        const { chunkCount } = await uploadSpriteClipToTransport(
          transport,
          pack.id,
          slot,
          blob,
          blobRev,
          (done, total) => onProgress?.(slot, done, total, vIdx),
          vIdx,
        );
        extras[i] = { ...extraClip, blobRev, chunkCount };
        modified = true;
      }
    }
  }

  if (!modified) return pack;
  const nextPack: SpriteActionPack = {
    ...pack,
    clips: nextClips,
    ...(hasAnyExtras ? { extraClips: nextExtraClips } : { extraClips: undefined }),
  };
  return saveSpritePack(nextPack, true);
}

export async function pushSpritePacksManifest(
  transport: ExtSyncTransport,
  packs: SpriteActionPack[],
): Promise<ExtSyncDoc> {
  const payload: RemotePacksManifestPayload = {
    schema_version: 1,
    packs,
  };
  return transport.put(SPRITE_PACKS_EXT_NAMESPACE, SPRITE_PACKS_MANIFEST_KEY, payload);
}

export async function pushSpritePackToRemote(
  transport: ExtSyncTransport,
  pack: SpriteActionPack,
  allPacks: SpriteActionPack[],
  onProgress?: (
    slot: SpriteActionSlot,
    chunkDone: number,
    chunkTotal: number,
    variantIdx?: number,
  ) => void,
): Promise<{ pack: SpriteActionPack; manifestDoc: ExtSyncDoc }> {
  const uploadedPack = await uploadSpritePackBlobsToTransport(transport, pack, onProgress);
  const exists = allPacks.some((p) => p.id === uploadedPack.id);
  const nextPacks = exists
    ? allPacks.map((p) => (p.id === uploadedPack.id ? uploadedPack : p))
    : [uploadedPack, ...allPacks];
  const manifestDoc = await pushSpritePacksManifest(transport, nextPacks);
  return { pack: uploadedPack, manifestDoc };
}

function normalizeRemoteExtraClips(
  raw: unknown,
): Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>> | undefined {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return undefined;
  const src = raw as Record<string, unknown>;
  const out: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>> = {};
  let hasAny = false;
  for (const slot of SPRITE_ACTION_SLOTS) {
    const val = src[slot];
    if (!Array.isArray(val) || val.length === 0) continue;
    const cleaned = val.filter(
      (item): item is SpriteSheetClipMeta =>
        Boolean(item) && typeof item === 'object' && typeof (item as SpriteSheetClipMeta).fileName === 'string',
    );
    if (cleaned.length > 0) {
      out[slot] = cleaned;
      hasAny = true;
    }
  }
  return hasAny ? out : undefined;
}

function extractPacksFromManifest(data: unknown): SpriteActionPack[] | null {
  if (!data || typeof data !== 'object') return null;
  const obj = data as Partial<RemotePacksManifestPayload>;
  if (!Array.isArray(obj.packs)) return null;
  const valid: SpriteActionPack[] = [];
  for (const p of obj.packs) {
    if (
      !p ||
      typeof p !== 'object' ||
      typeof p.id !== 'string' ||
      typeof p.name !== 'string' ||
      !p.clips ||
      typeof p.clips !== 'object'
    ) {
      continue;
    }
    const extraClips = normalizeRemoteExtraClips((p as SpriteActionPack).extraClips);
    valid.push({
      ...p,
      ...(extraClips ? { extraClips } : { extraClips: undefined }),
    });
  }
  return valid;
}

async function downloadSpriteClipFromTransport(
  transport: ExtSyncTransport,
  packId: string,
  slot: SpriteActionSlot,
  clip: SpriteSheetClipMeta,
  variantIdx = 0,
): Promise<{ blob: Blob; rev: string } | null> {
  const expectedChunks = Math.max(1, Math.floor(clip.chunkCount ?? 1));
  const parts: Uint8Array[] = [];
  let mimeType = clip.mimeType || 'image/webp';
  let resolvedRev = clip.blobRev || '';
  let totalChunks = expectedChunks;

  for (let index = 0; index < totalChunks; index += 1) {
    const key = makeRemoteBlobChunkKey(packId, slot, index, variantIdx);
    const doc = await transport.get(SPRITE_BLOBS_EXT_NAMESPACE, key);
    if (!doc || !doc.data || typeof doc.data !== 'object') {
      return null;
    }
    const chunk = doc.data as Partial<RemoteBlobChunkPayload>;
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
      if (typeof chunk.total === 'number' && chunk.total >= 1 && chunk.total <= 128) {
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

function packsEqual(a: SpriteActionPack | undefined, b: SpriteActionPack): boolean {
  if (!a) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

interface BlobDownloadJob {
  packId: string;
  packName: string;
  slot: SpriteActionSlot;
  variantIdx: number;
  clip: SpriteSheetClipMeta;
}

async function runConcurrentPool<T>(
  items: T[],
  concurrency: number,
  worker: (item: T) => Promise<void>,
): Promise<void> {
  if (items.length === 0) return;
  let nextIdx = 0;
  const limit = Math.max(1, Math.min(concurrency, items.length));
  const runners = Array.from({ length: limit }, async () => {
    while (true) {
      const idx = nextIdx;
      nextIdx += 1;
      if (idx >= items.length) break;
      await worker(items[idx]);
    }
  });
  await Promise.all(runners);
}

export async function pullSpritePacksFromTransport(
  transport: ExtSyncTransport,
  localPacks: SpriteActionPack[],
  opts?: {
    knownRemoteVersion?: number;
    force?: boolean;
    priorityPackIds?: string[];
    onProgress?: (msg: string) => void;
    onPartialReady?: (packs: SpriteActionPack[]) => void;
  },
): Promise<PullSpritePacksResult> {
  const doc = await transport.get(SPRITE_PACKS_EXT_NAMESPACE, SPRITE_PACKS_MANIFEST_KEY);

  // Remote manifest has never been initialized yet
  if (!doc) {
    if (localPacks.length === 0) {
      return { remoteVersion: 0, packs: localPacks, changed: false };
    }
    // Bootstrap remote store once with existing local packs so other devices immediately receive them
    opts?.onProgress?.(`正在初始化多端同步 (${localPacks.length} 个本地动作包)...`);
    const uploadedPacks: SpriteActionPack[] = [];
    for (const pack of localPacks) {
      const updated = await uploadSpritePackBlobsToTransport(transport, pack);
      uploadedPacks.push(updated);
    }
    const pushed = await pushSpritePacksManifest(transport, uploadedPacks);
    const sorted = [...uploadedPacks].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
    return {
      remoteVersion: pushed.version,
      packs: sorted,
      changed: true,
    };
  }

  // Fast no-op path for background polling when remote version hasn't moved
  if (!opts?.force && opts?.knownRemoteVersion && doc.version <= opts.knownRemoteVersion) {
    return {
      remoteVersion: doc.version,
      packs: localPacks,
      changed: false,
    };
  }

  const remotePacks = extractPacksFromManifest(doc.data);
  if (!remotePacks) {
    return {
      remoteVersion: doc.version,
      packs: localPacks,
      changed: false,
    };
  }

  const localById = new Map<string, SpriteActionPack>(localPacks.map((p) => [p.id, p]));
  const remoteIds = new Set<string>(remotePacks.map((p) => p.id));
  let changed = false;

  const downloadQueue: BlobDownloadJob[] = [];

  for (const remotePack of remotePacks) {
    const localPack = localById.get(remotePack.id);

    for (const slot of SPRITE_ACTION_SLOTS) {
      // 1. Reconcile primary clip (variantIdx = 0)
      const remoteClip = remotePack.clips?.[slot];
      const localClip = localPack?.clips?.[slot];

      if (!remoteClip) {
        if (localClip) {
          await deleteSpriteClipBlob(remotePack.id, slot, 0);
          deleteLocalBlobRev(remotePack.id, slot, 0);
          changed = true;
        }
      } else {
        const existingBlob = await getSpriteClipBlob(remotePack.id, slot, 0);
        const knownRev = getLocalBlobRev(remotePack.id, slot, 0) ?? localClip?.blobRev;
        const needsDownload =
          !existingBlob || Boolean(remoteClip.blobRev && knownRev !== remoteClip.blobRev);

        if (needsDownload) {
          downloadQueue.push({
            packId: remotePack.id,
            packName: remotePack.name,
            slot,
            variantIdx: 0,
            clip: remoteClip,
          });
        } else if (remoteClip.blobRev && !getLocalBlobRev(remotePack.id, slot, 0)) {
          setLocalBlobRev(remotePack.id, slot, remoteClip.blobRev, 0);
        }
      }

      // 2. Reconcile extra variants (variantIdx = 1..N)
      const remoteExtras = Array.isArray(remotePack.extraClips?.[slot])
        ? remotePack.extraClips![slot]!
        : [];
      const localExtras = Array.isArray(localPack?.extraClips?.[slot])
        ? localPack!.extraClips![slot]!
        : [];

      for (let i = 0; i < remoteExtras.length; i += 1) {
        const remoteExtra = remoteExtras[i];
        if (!remoteExtra) continue;
        const vIdx = i + 1;
        const localExtra = localExtras[i];
        const existingBlob = await getSpriteClipBlob(remotePack.id, slot, vIdx);
        const knownRev = getLocalBlobRev(remotePack.id, slot, vIdx) ?? localExtra?.blobRev;
        const needsDownload =
          !existingBlob || Boolean(remoteExtra.blobRev && knownRev !== remoteExtra.blobRev);

        if (needsDownload) {
          downloadQueue.push({
            packId: remotePack.id,
            packName: remotePack.name,
            slot,
            variantIdx: vIdx,
            clip: remoteExtra,
          });
        } else if (remoteExtra.blobRev && !getLocalBlobRev(remotePack.id, slot, vIdx)) {
          setLocalBlobRev(remotePack.id, slot, remoteExtra.blobRev, vIdx);
        }
      }

      // Clean up stale local extra variants if remote trimmed them
      if (localExtras.length > remoteExtras.length) {
        for (let i = remoteExtras.length; i < localExtras.length; i += 1) {
          const vIdx = i + 1;
          await deleteSpriteClipBlob(remotePack.id, slot, vIdx);
          deleteLocalBlobRev(remotePack.id, slot, vIdx);
          changed = true;
        }
      }
    }
  }

  // Persist updated pack metadata immediately so UI displays pack catalog right away
  for (const remotePack of remotePacks) {
    const localPack = localById.get(remotePack.id);
    if (!packsEqual(localPack, remotePack)) {
      await saveSpritePack(remotePack, true);
      changed = true;
    }
  }

  // Prioritize currently bound packs & primary clips (idle/walking/coffee/working/thinking) first
  if (downloadQueue.length > 0) {
    const prioritySet = new Set(opts?.priorityPackIds ?? []);
    const coreSlotOrder: Record<string, number> = {
      idle: 0,
      walking: 1,
      coffee: 2,
      working: 3,
      thinking: 4,
      celebrate: 5,
      play: 6,
      click: 7,
    };
    const jobScore = (job: BlobDownloadJob): number => {
      const packRank = prioritySet.has(job.packId) ? 0 : 100;
      const fname = job.clip.fileName || '';
      // Download crouching/sitting idle (原地蹲下 / 下五子棋), side-running (奔跑), and lively humming (悠闲哼歌) FIRST!
      if (job.slot === 'idle' && (fname.includes('原地蹲下') || fname.includes('下五子棋'))) return packRank + 0;
      if (job.slot === 'walking' && fname.includes('奔跑')) return packRank + 1;
      if (job.slot === 'idle' && job.variantIdx === 2) return packRank + 2;
      if (job.slot === 'idle' && job.variantIdx === 1) return packRank + 3;
      const varRank = job.variantIdx === 0 ? 5 : 20 + Math.min(job.variantIdx, 10);
      const slotRank = coreSlotOrder[job.slot] ?? 12;
      return packRank + varRank + slotRank;
    };
    downloadQueue.sort((a, b) => jobScore(a) - jobScore(b));

    let completed = 0;
    const total = downloadQueue.length;
    opts?.onProgress?.(`正在同步动作素材 (0/${total})...`);
    opts?.onPartialReady?.(remotePacks);
    // Keep concurrency at PULL_BLOB_CONCURRENCY (2) so background sprite downloads never starve WS / REST on external devices
    await runConcurrentPool(downloadQueue, PULL_BLOB_CONCURRENCY, async (job) => {
      const downloaded = await downloadSpriteClipFromTransport(
        transport,
        job.packId,
        job.slot,
        job.clip,
        job.variantIdx,
      );
      completed += 1;
      opts?.onProgress?.(`正在同步动作包「${job.packName}」(${completed}/${total})...`);
      if (downloaded) {
        await saveSpriteClipBlob(job.packId, job.slot, downloaded.blob, job.variantIdx);
        const revToRecord = job.clip.blobRev || downloaded.rev;
        if (revToRecord) {
          setLocalBlobRev(job.packId, job.slot, revToRecord, job.variantIdx);
        }
        changed = true;
        const isCoreVisualSlot =
          (job.slot === 'idle' &&
            (job.variantIdx <= 2 ||
              Boolean(job.clip.fileName?.includes('原地蹲下')) ||
              Boolean(job.clip.fileName?.includes('下五子棋')))) ||
          (job.slot === 'walking' && (job.variantIdx === 0 || Boolean(job.clip.fileName?.includes('奔跑')))) ||
          (job.variantIdx === 0 && (job.slot === 'blocked' || job.slot === 'working'));
        if (isCoreVisualSlot || completed === 1 || completed === 4 || completed === 8 || completed % 16 === 0) {
          opts?.onPartialReady?.(remotePacks);
        }
      }
    });
  }

  // Reconcile local-only packs not present in remote manifest:
  // - If a local pack has NEVER been uploaded to remote yet (`chunkCount` absent), preserve & upload it!
  // - Only delete a local pack if it was previously synced and removed on another device.
  const unsyncedLocalPacks: SpriteActionPack[] = [];
  if (doc.version > 0) {
    for (const localPack of localPacks) {
      if (remoteIds.has(localPack.id)) continue;
      const wasPreviouslySynced = SPRITE_ACTION_SLOTS.some(
        (slot) =>
          typeof localPack.clips?.[slot]?.chunkCount === 'number' ||
          Boolean(
            localPack.extraClips?.[slot]?.some((extra) => typeof extra?.chunkCount === 'number'),
          ),
      );
      if (!wasPreviouslySynced && !opts?.knownRemoteVersion) {
        unsyncedLocalPacks.push(localPack);
      } else {
        await deleteSpritePack(localPack.id);
        clearPackLocalBlobRevs(localPack.id);
        changed = true;
      }
    }
  }

  if (unsyncedLocalPacks.length > 0) {
    opts?.onProgress?.(`正在将本机 ${unsyncedLocalPacks.length} 个未同步动作包推送至多端...`);
    const uploadedNew: SpriteActionPack[] = [];
    for (const lp of unsyncedLocalPacks) {
      const updated = await uploadSpritePackBlobsToTransport(transport, lp);
      uploadedNew.push(updated);
    }
    const combined = [...remotePacks, ...uploadedNew].sort(
      (a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0),
    );
    const pushed = await pushSpritePacksManifest(transport, combined);
    return {
      remoteVersion: pushed.version,
      packs: combined,
      changed: true,
    };
  }

  const sortedRemote = [...remotePacks].sort((a, b) => (b.updatedAt ?? 0) - (a.updatedAt ?? 0));
  return {
    remoteVersion: doc.version,
    packs: sortedRemote,
    changed,
  };
}

export const pullSpritePacksFromRemote = pullSpritePacksFromTransport;
