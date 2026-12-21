import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Crop,
  Download,
  Film,
  FlipHorizontal2,
  Pause,
  Play,
  Plus,
  RefreshCw,
  ShieldCheck,
  SkipBack,
  SkipForward,
  Sparkles,
  Trash2,
  Upload,
  X,
} from 'lucide-react';
import {
  SPRITE_ACTION_SLOTS,
  SPRITE_ACTION_SLOT_META,
  type SpriteActionPack,
  type SpriteActionSlot,
  type SpriteSheetClipMeta,
  analyzeSpriteSheetBlob,
  countPackClips,
  createBuiltInDemoSpritePack,
  deleteSpriteClipBlob,
  deleteSpritePack,
  exportSpritePackToJson,
  formatClipActionLabel,
  getSpriteClipBlob,
  guessSlotFromFilename,
  importSpritePackFromJson,
  loadAllSpritePackClipUrls,
  makeBlobRev,
  resolvePackDisplayClip,
  saveSpriteClipBlob,
  saveSpritePack,
  spriteBlobKey,
} from '../spritePacks';
import {
  type ExtSyncTransport,
  type SpriteSyncMode,
  deleteSpriteClipFromTransport,
  deleteSpritePackBlobsFromTransport,
  pushSpritePacksManifest,
  uploadSpriteClipToTransport,
  uploadSpritePackBlobsToTransport,
} from '../spriteSync';
import { SpriteSheetPlayer } from './SpriteSheetPlayer';

interface SpritePackManagerModalProps {
  open: boolean;
  packs: SpriteActionPack[];
  clipUrls: Record<string, string>;
  initialPackId?: string | null;
  bindTargetLabel?: string | null;
  syncMode?: SpriteSyncMode;
  syncTransport?: ExtSyncTransport | null;
  externalSyncMessage?: string | null;
  onManifestSynced?: (version: number) => void;
  onRequestManualSync?: () => Promise<void>;
  onClose: () => void;
  onPacksMutated: (nextPacks: SpriteActionPack[], nextUrls?: Record<string, string>) => void;
  onBindPack?: ((packId: string) => void) | null;
  onNotify?: (text: string, tone?: 'cyan' | 'emerald' | 'amber' | 'rose') => void;
}

export function SpritePackManagerModal({
  open,
  packs,
  clipUrls,
  initialPackId,
  bindTargetLabel,
  syncMode = 'local',
  syncTransport = null,
  externalSyncMessage = null,
  onManifestSynced,
  onRequestManualSync,
  onClose,
  onPacksMutated,
  onBindPack,
  onNotify,
}: SpritePackManagerModalProps) {
  const [selectedPackId, setSelectedPackId] = useState<string | null>(null);
  const [selectedSlot, setSelectedSlot] = useState<SpriteActionSlot>('idle');
  const [selectedVariantIdx, setSelectedVariantIdx] = useState<number>(0);
  const [nameDraft, setNameDraft] = useState('');
  const [noteDraft, setNoteDraft] = useState('');

  // Live previewer controls
  const [playing, setPlaying] = useState(true);
  const [speed, setSpeed] = useState<0.5 | 1 | 2>(1);
  const [flipPreview, setFlipPreview] = useState(false);
  const [useAutoCrop, setUseAutoCrop] = useState(true);
  const [currentFrame, setCurrentFrame] = useState(0);
  const [frameOverride, setFrameOverride] = useState<number | null>(null);

  // Drag-and-drop & busy states
  const [dragOverBatch, setDragOverBatch] = useState(false);
  const [dragOverSlot, setDragOverSlot] = useState<SpriteActionSlot | null>(null);
  const [busyMessage, setBusyMessage] = useState<string | null>(null);
  const [statusBanner, setStatusBanner] = useState<{
    text: string;
    tone: 'emerald' | 'cyan' | 'amber' | 'rose';
  } | null>(null);

  const batchFileInputRef = useRef<HTMLInputElement | null>(null);
  const slotFileInputRef = useRef<HTMLInputElement | null>(null);
  const importJsonInputRef = useRef<HTMLInputElement | null>(null);
  const pendingUploadSlotRef = useRef<SpriteActionSlot>('idle');
  const pendingUploadModeRef = useRef<'replace' | 'append'>('replace');

  // Sync selected pack when opening
  useEffect(() => {
    if (!open) return;
    setStatusBanner(null);
    setBusyMessage(null);
    if (initialPackId && packs.some((p) => p.id === initialPackId)) {
      setSelectedPackId(initialPackId);
    } else if (!selectedPackId || !packs.some((p) => p.id === selectedPackId)) {
      setSelectedPackId(packs[0]?.id ?? null);
    }
  }, [open, initialPackId, packs, selectedPackId]);

  const activePack = useMemo(
    () => packs.find((p) => p.id === selectedPackId) ?? packs[0] ?? null,
    [packs, selectedPackId],
  );

  // Sync name/note drafts if pack metadata updates remotely
  useEffect(() => {
    if (!activePack) {
      setNameDraft('');
      setNoteDraft('');
      return;
    }
    setNameDraft(activePack.name);
    setNoteDraft(activePack.authorNote ?? '');
  }, [activePack?.id, activePack?.name, activePack?.authorNote]);

  // Reset previewer & sensible slot when switching selected pack
  useEffect(() => {
    if (!activePack) return;
    if (!activePack.clips[selectedSlot]) {
      const firstPopulated = SPRITE_ACTION_SLOTS.find((s) => Boolean(activePack.clips[s]));
      if (firstPopulated) {
        setSelectedSlot(firstPopulated);
      }
    }
    setSelectedVariantIdx(0);
    setFrameOverride(null);
    setCurrentFrame(0);
    setPlaying(true);
  }, [activePack?.id]);

  // Reset frame override & variant index when changing selected slot
  useEffect(() => {
    setSelectedVariantIdx(0);
    setFrameOverride(null);
    setCurrentFrame(0);
    setPlaying(true);
  }, [selectedSlot]);

  if (!open) return null;

  const getSlotVariants = (
    pack: SpriteActionPack | null,
    slot: SpriteActionSlot,
  ): Array<{ clip: SpriteSheetClipMeta; variantIdx: number }> => {
    if (!pack) return [];
    const list: Array<{ clip: SpriteSheetClipMeta; variantIdx: number }> = [];
    if (pack.clips?.[slot]) {
      list.push({ clip: pack.clips[slot]!, variantIdx: 0 });
    }
    const extras = pack.extraClips?.[slot];
    if (Array.isArray(extras)) {
      for (let i = 0; i < extras.length; i += 1) {
        if (extras[i]) {
          list.push({ clip: extras[i], variantIdx: i + 1 });
        }
      }
    }
    return list;
  };

  const activeSlotVariants = getSlotVariants(activePack, selectedSlot);
  const clampedVariantPos =
    activeSlotVariants.length > 0
      ? Math.min(selectedVariantIdx, activeSlotVariants.length - 1)
      : 0;
  const activeVariantEntry = activeSlotVariants[clampedVariantPos] ?? null;
  const activeClip: SpriteSheetClipMeta | null = activeVariantEntry?.clip ?? null;
  const activeClipVariantIdx = activeVariantEntry?.variantIdx ?? 0;
  const activeClipUrl =
    activePack && activeClip
      ? (clipUrls[spriteBlobKey(activePack.id, selectedSlot, activeClipVariantIdx)] ?? null)
      : null;

  const handleCycleSlotVariant = (slot: SpriteActionSlot, delta = 1) => {
    const variants = getSlotVariants(activePack, slot);
    if (variants.length <= 1) {
      setSelectedSlot(slot);
      setSelectedVariantIdx(0);
      return;
    }
    if (selectedSlot !== slot) {
      setSelectedSlot(slot);
      // Use microtask after slot effect or directly advance cleanly via next frame
      const targetPos = ((delta % variants.length) + variants.length) % variants.length;
      setTimeout(() => {
        setSelectedVariantIdx(targetPos);
        setFrameOverride(null);
        setCurrentFrame(0);
      }, 0);
    } else {
      setSelectedVariantIdx((cur) => (((cur + delta) % variants.length) + variants.length) % variants.length);
      setFrameOverride(null);
      setCurrentFrame(0);
    }
  };

  const notify = (text: string, tone: 'cyan' | 'emerald' | 'amber' | 'rose' = 'cyan') => {
    setStatusBanner({ text, tone });
    onNotify?.(text, tone);
  };

  const upsertPackInList = (
    saved: SpriteActionPack,
    extraUrls?: Record<string, string>,
  ): SpriteActionPack[] => {
    const exists = packs.some((p) => p.id === saved.id);
    const nextList = exists
      ? packs.map((p) => (p.id === saved.id ? saved : p))
      : [saved, ...packs];
    onPacksMutated(nextList, extraUrls ? { ...clipUrls, ...extraUrls } : undefined);
    return nextList;
  };

  const pushManifestIfConnected = async (nextPacks: SpriteActionPack[]): Promise<boolean> => {
    if (!syncTransport) return false;
    try {
      const doc = await pushSpritePacksManifest(syncTransport, nextPacks);
      onManifestSynced?.(doc.version);
      return true;
    } catch (err) {
      notify(
        `已保存在本地，但多端同步失败：${err instanceof Error ? err.message : '网络异常'}`,
        'amber',
      );
      return false;
    }
  };

  const handleManualSync = async () => {
    if (!onRequestManualSync) return;
    setBusyMessage('正在多端同步动作包...');
    try {
      await onRequestManualSync();
      notify('已完成多端动作包同步', 'emerald');
    } catch (err) {
      notify(err instanceof Error ? err.message : '多端同步失败', 'amber');
    } finally {
      setBusyMessage(null);
    }
  };

  const handleCreatePack = async () => {
    const now = Date.now();
    const created: SpriteActionPack = {
      id: `sp_${now.toString(36)}_${Math.random().toString(36).slice(2, 5)}`,
      name: `自定义动作包 ${packs.length + 1}`,
      authorNote: '本地自定义动作包',
      createdAt: now,
      updatedAt: now,
      clips: {},
    };
    const saved = await saveSpritePack(created);
    const nextList = upsertPackInList(saved);
    setSelectedPackId(saved.id);
    setSelectedSlot('idle');
    const synced = await pushManifestIfConnected(nextList);
    notify(
      synced
        ? `已新建动作包「${saved.name}」并同步至多端，请拖入透明 WebP / PNG 精灵图`
        : `已新建动作包「${saved.name}」，请拖入透明 WebP / PNG 精灵图`,
      'cyan',
    );
  };

  const handleCreateDemoPack = async () => {
    setBusyMessage('正在生成内置 Khora Bot 12 槽全状态示例动作包...');
    try {
      let demoPack = await createBuiltInDemoSpritePack();
      const freshUrls = await loadAllSpritePackClipUrls(demoPack);
      let nextList = upsertPackInList(demoPack, freshUrls);
      setSelectedPackId(demoPack.id);
      setSelectedSlot('idle');
      let synced = false;
      if (syncTransport) {
        try {
          setBusyMessage('正在多端同步内置示例动作包...');
          demoPack = await uploadSpritePackBlobsToTransport(
            syncTransport,
            demoPack,
            (slot, done, total) => {
              setBusyMessage(
                `正在多端同步「${SPRITE_ACTION_SLOT_META[slot].label}」(${done}/${total} 分片)...`,
              );
            },
          );
          nextList = upsertPackInList(demoPack, freshUrls);
          const doc = await pushSpritePacksManifest(syncTransport, nextList);
          onManifestSynced?.(doc.version);
          synced = true;
        } catch (syncErr) {
          notify(
            `已生成本地示例包，但多端同步失败：${syncErr instanceof Error ? syncErr.message : '网络异常'}`,
            'amber',
          );
          return;
        }
      }
      notify(
        synced
          ? `已生成内置测试动作包（${SPRITE_ACTION_SLOTS.length} 个 12fps 全状态动作）并完成多端同步！`
          : `已生成内置测试动作包（${SPRITE_ACTION_SLOTS.length} 个 12fps 全状态动作），可立即预览或应用到工位！`,
        'emerald',
      );
    } catch (err) {
      notify(err instanceof Error ? err.message : '生成示例动作包失败', 'rose');
    } finally {
      setBusyMessage(null);
    }
  };

  const handleDeletePack = async (pack: SpriteActionPack) => {
    await deleteSpritePack(pack.id);
    const remaining = packs.filter((p) => p.id !== pack.id);
    const nextUrls: Record<string, string> = {};
    const prefix = `${pack.id}:`;
    for (const [k, v] of Object.entries(clipUrls)) {
      if (!k.startsWith(prefix)) nextUrls[k] = v;
    }
    onPacksMutated(remaining, nextUrls);
    if (selectedPackId === pack.id) {
      setSelectedPackId(remaining[0]?.id ?? null);
    }
    if (syncTransport) {
      // Push updated manifest first so other devices drop references immediately, then clean orphan chunks
      const synced = await pushManifestIfConnected(remaining);
      if (synced) {
        void deleteSpritePackBlobsFromTransport(syncTransport, pack);
      }
    }
    notify(`已删除本地动作包「${pack.name}」`, 'amber');
  };

  const commitPackMeta = async (patch: Partial<Pick<SpriteActionPack, 'name' | 'authorNote'>>) => {
    if (!activePack) return;
    const next: SpriteActionPack = {
      ...activePack,
      ...patch,
      updatedAt: Date.now(),
    };
    const saved = await saveSpritePack(next);
    const nextList = upsertPackInList(saved);
    await pushManifestIfConnected(nextList);
  };

  const commitClipMetaPatch = async (
    slot: SpriteActionSlot,
    patch: Partial<SpriteSheetClipMeta>,
    variantIdx = 0,
  ) => {
    if (!activePack) return;
    let nextPack: SpriteActionPack;

    if (variantIdx === 0) {
      const existing = activePack.clips[slot];
      if (!existing) return;
      const nextClip: SpriteSheetClipMeta = { ...existing, ...patch };
      const maxCells = Math.max(1, nextClip.cols) * Math.max(1, nextClip.rows);
      nextClip.frameCount = Math.max(1, Math.min(maxCells, nextClip.frameCount));
      nextClip.fps = Math.max(1, Math.min(60, nextClip.fps));
      nextPack = {
        ...activePack,
        clips: {
          ...activePack.clips,
          [slot]: nextClip,
        },
        updatedAt: Date.now(),
      };
    } else {
      const extras = activePack.extraClips?.[slot];
      const arrIdx = variantIdx - 1;
      const existing = extras?.[arrIdx];
      if (!extras || !existing) return;
      const nextClip: SpriteSheetClipMeta = { ...existing, ...patch };
      const maxCells = Math.max(1, nextClip.cols) * Math.max(1, nextClip.rows);
      nextClip.frameCount = Math.max(1, Math.min(maxCells, nextClip.frameCount));
      nextClip.fps = Math.max(1, Math.min(60, nextClip.fps));
      const nextArr = extras.map((c, idx) => (idx === arrIdx ? nextClip : c));
      nextPack = {
        ...activePack,
        extraClips: {
          ...activePack.extraClips,
          [slot]: nextArr,
        },
        updatedAt: Date.now(),
      };
    }

    const saved = await saveSpritePack(nextPack);
    const nextList = upsertPackInList(saved);
    await pushManifestIfConnected(nextList);
  };

  const cloneExtraClipsMap = (
    src?: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>>,
  ): Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>> => {
    const out: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta[]>> = {};
    if (!src) return out;
    for (const s of SPRITE_ACTION_SLOTS) {
      if (Array.isArray(src[s]) && src[s]!.length > 0) {
        out[s] = [...src[s]!];
      }
    }
    return out;
  };

  const handleImportFiles = async (
    files: FileList | File[],
    forcedSlot?: SpriteActionSlot,
    mode: 'replace' | 'append' = 'replace',
  ) => {
    const fileArr = Array.from(files).filter(
      (f) => f.type.startsWith('image/') || /\.(webp|png|gif)$/i.test(f.name),
    );
    if (fileArr.length === 0) {
      notify('请选择透明背景 .webp 或 .png 精灵图文件', 'amber');
      return;
    }

    let targetPack = activePack;
    if (!targetPack) {
      const now = Date.now();
      const firstBase = fileArr[0].name.replace(/\.[^.]+$/, '').slice(0, 18) || '新建动作包';
      targetPack = await saveSpritePack({
        id: `sp_${now.toString(36)}_${Math.random().toString(36).slice(2, 5)}`,
        name: firstBase,
        authorNote: '本地自定义动作包',
        createdAt: now,
        updatedAt: now,
        clips: {},
      });
      setSelectedPackId(targetPack.id);
    }

    setBusyMessage(`正在分析 ${fileArr.length} 张精灵图并识别网格与裁边...`);
    try {
      const nextClips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta>> = {
        ...targetPack.clips,
      };
      const nextExtraClips = cloneExtraClipsMap(targetPack.extraClips);
      const addedUrls: Record<string, string> = {};
      const importedItems: Array<{ slot: SpriteActionSlot; variantIdx: number }> = [];
      const blobsToUpload: Array<{
        slot: SpriteActionSlot;
        variantIdx: number;
        file: File;
        blobRev: string;
      }> = [];
      const assignedPrimaryInBatch = new Set<SpriteActionSlot>();

      for (const file of fileArr) {
        let slot: SpriteActionSlot | null = forcedSlot ?? guessSlotFromFilename(file.name);
        if (!slot) {
          if (fileArr.length === 1) {
            slot = selectedSlot;
          } else {
            slot =
              SPRITE_ACTION_SLOTS.find((s) => !nextClips[s]) ??
              selectedSlot ??
              'idle';
          }
        }

        const meta = await analyzeSpriteSheetBlob(file, file.name, slot);
        const blobRev = meta.blobRev || makeBlobRev(file.size);
        meta.blobRev = blobRev;

        const shouldAppendVariant =
          Boolean(nextClips[slot]) &&
          (mode === 'append' ||
            (!forcedSlot && fileArr.length > 1 && assignedPrimaryInBatch.has(slot)) ||
            (Boolean(forcedSlot) && fileArr.length > 1 && assignedPrimaryInBatch.has(slot)));

        let variantIdx = 0;
        if (shouldAppendVariant) {
          const arr = nextExtraClips[slot] ? [...nextExtraClips[slot]!] : [];
          variantIdx = arr.length + 1;
          arr.push(meta);
          nextExtraClips[slot] = arr;
        } else {
          nextClips[slot] = meta;
          assignedPrimaryInBatch.add(slot);
        }

        const url = await saveSpriteClipBlob(targetPack.id, slot, file, variantIdx);
        addedUrls[spriteBlobKey(targetPack.id, slot, variantIdx)] = url;
        importedItems.push({ slot, variantIdx });
        blobsToUpload.push({ slot, variantIdx, file, blobRev });
      }

      const hasAnyExtras = Object.keys(nextExtraClips).length > 0;
      let saved = await saveSpritePack({
        ...targetPack,
        clips: nextClips,
        ...(hasAnyExtras ? { extraClips: nextExtraClips } : { extraClips: undefined }),
        updatedAt: Date.now(),
      });
      let nextList = upsertPackInList(saved, addedUrls);

      if (importedItems.length > 0) {
        const last = importedItems[importedItems.length - 1];
        setSelectedSlot(last.slot);
        const targetPos = last.variantIdx;
        setTimeout(() => setSelectedVariantIdx(targetPos), 0);
      }

      let synced = false;
      if (syncTransport) {
        try {
          const syncedClips: Partial<Record<SpriteActionSlot, SpriteSheetClipMeta>> = {
            ...saved.clips,
          };
          const syncedExtras = cloneExtraClipsMap(saved.extraClips);

          for (const item of blobsToUpload) {
            const vTag = item.variantIdx > 0 ? ` 变体#${item.variantIdx + 1}` : '';
            setBusyMessage(
              `正在多端同步「${SPRITE_ACTION_SLOT_META[item.slot].label}${vTag}」...`,
            );
            const { chunkCount } = await uploadSpriteClipToTransport(
              syncTransport,
              saved.id,
              item.slot,
              item.file,
              item.blobRev,
              (done, total) => {
                setBusyMessage(
                  `正在多端同步「${SPRITE_ACTION_SLOT_META[item.slot].label}${vTag}」(${done}/${total} 分片)...`,
                );
              },
              item.variantIdx,
            );
            if (item.variantIdx === 0) {
              const cur = syncedClips[item.slot];
              if (cur) {
                syncedClips[item.slot] = { ...cur, blobRev: item.blobRev, chunkCount };
              }
            } else {
              const arr = syncedExtras[item.slot];
              const idx = item.variantIdx - 1;
              if (arr && arr[idx]) {
                arr[idx] = { ...arr[idx], blobRev: item.blobRev, chunkCount };
              }
            }
          }

          const hasExtrasAfterSync = Object.keys(syncedExtras).length > 0;
          saved = await saveSpritePack(
            {
              ...saved,
              clips: syncedClips,
              ...(hasExtrasAfterSync ? { extraClips: syncedExtras } : { extraClips: undefined }),
            },
            true,
          );
          nextList = upsertPackInList(saved, addedUrls);
          const doc = await pushSpritePacksManifest(syncTransport, nextList);
          onManifestSynced?.(doc.version);
          synced = true;
        } catch (syncErr) {
          notify(
            `已导入本地，但多端同步失败：${syncErr instanceof Error ? syncErr.message : '网络异常'}`,
            'amber',
          );
          return;
        }
      }

      const slotNames = Array.from(new Set(importedItems.map((i) => i.slot)))
        .map((s) => SPRITE_ACTION_SLOT_META[s].label)
        .join(' / ');
      const variantAddedCount = importedItems.filter((i) => i.variantIdx > 0).length;
      const suffix = variantAddedCount > 0 ? `（含 ${variantAddedCount} 个变体）` : '';
      notify(
        synced
          ? `已导入并多端同步 ${importedItems.length} 个动作${suffix}（${slotNames}）`
          : `已自动识别并导入 ${importedItems.length} 个动作${suffix}（${slotNames}）`,
        'emerald',
      );
    } catch (err) {
      notify(err instanceof Error ? err.message : '精灵图分析失败', 'rose');
    } finally {
      setBusyMessage(null);
    }
  };

  const handleClearSlot = async (slot: SpriteActionSlot) => {
    if (!activePack) return;
    const oldPrimary = activePack.clips[slot];
    const oldExtras = activePack.extraClips?.[slot] ?? [];
    if (!oldPrimary && oldExtras.length === 0) return;

    await deleteSpriteClipBlob(activePack.id, slot, 0);
    for (let i = 0; i < oldExtras.length; i += 1) {
      await deleteSpriteClipBlob(activePack.id, slot, i + 1);
    }

    const nextClips = { ...activePack.clips };
    delete nextClips[slot];
    const nextExtraClips = cloneExtraClipsMap(activePack.extraClips);
    delete nextExtraClips[slot];
    const hasAnyExtras = Object.keys(nextExtraClips).length > 0;

    const saved = await saveSpritePack({
      ...activePack,
      clips: nextClips,
      ...(hasAnyExtras ? { extraClips: nextExtraClips } : { extraClips: undefined }),
      updatedAt: Date.now(),
    });
    const nextUrls = { ...clipUrls };
    delete nextUrls[spriteBlobKey(activePack.id, slot, 0)];
    for (let i = 0; i < oldExtras.length; i += 1) {
      delete nextUrls[spriteBlobKey(activePack.id, slot, i + 1)];
    }
    const nextList = packs.map((p) => (p.id === saved.id ? saved : p));
    onPacksMutated(nextList, nextUrls);
    setSelectedVariantIdx(0);

    if (syncTransport) {
      const synced = await pushManifestIfConnected(nextList);
      if (synced) {
        if (oldPrimary) {
          void deleteSpriteClipFromTransport(
            syncTransport,
            activePack.id,
            slot,
            oldPrimary.chunkCount ?? 1,
            0,
          );
        }
        for (let i = 0; i < oldExtras.length; i += 1) {
          void deleteSpriteClipFromTransport(
            syncTransport,
            activePack.id,
            slot,
            oldExtras[i]?.chunkCount ?? 1,
            i + 1,
          );
        }
      }
    }
    notify(`已清除「${SPRITE_ACTION_SLOT_META[slot].label}」槽位动作`, 'amber');
  };

  const handleDeleteVariant = async (slot: SpriteActionSlot, variantIdx: number) => {
    if (!activePack) return;
    const oldExtras = activePack.extraClips?.[slot] ?? [];
    if (variantIdx === 0 && oldExtras.length === 0) {
      await handleClearSlot(slot);
      return;
    }

    setBusyMessage('正在移除变体并整理动作索引...');
    try {
      // Collect ordered remaining (meta, blob) pairs
      const allEntries: Array<{ meta: SpriteSheetClipMeta; oldVariantIdx: number }> = [];
      if (activePack.clips[slot]) {
        allEntries.push({ meta: activePack.clips[slot]!, oldVariantIdx: 0 });
      }
      for (let i = 0; i < oldExtras.length; i += 1) {
        if (oldExtras[i]) {
          allEntries.push({ meta: oldExtras[i], oldVariantIdx: i + 1 });
        }
      }

      const remaining = allEntries.filter((e) => e.oldVariantIdx !== variantIdx);
      if (remaining.length === 0) {
        await handleClearSlot(slot);
        return;
      }

      // Read blobs before mutating keys
      const blobs: Array<{ meta: SpriteSheetClipMeta; blob: Blob | null }> = [];
      for (const entry of remaining) {
        const blob = await getSpriteClipBlob(activePack.id, slot, entry.oldVariantIdx);
        blobs.push({ meta: entry.meta, blob });
      }

      const oldCount = allEntries.length;
      const nextUrls = { ...clipUrls };

      // Re-save shifted blobs into compact indices 0..remaining.length-1
      const nextClips = { ...activePack.clips };
      const nextExtraClips = cloneExtraClipsMap(activePack.extraClips);
      const newExtraList: SpriteSheetClipMeta[] = [];

      for (let newIdx = 0; newIdx < blobs.length; newIdx += 1) {
        const { meta, blob } = blobs[newIdx];
        const nextMeta: SpriteSheetClipMeta = { ...meta };
        if (blob) {
          const url = await saveSpriteClipBlob(activePack.id, slot, blob, newIdx);
          nextUrls[spriteBlobKey(activePack.id, slot, newIdx)] = url;
          if (syncTransport) {
            const rev = nextMeta.blobRev || makeBlobRev(blob.size);
            const { chunkCount } = await uploadSpriteClipToTransport(
              syncTransport,
              activePack.id,
              slot,
              blob,
              rev,
              undefined,
              newIdx,
            );
            nextMeta.blobRev = rev;
            nextMeta.chunkCount = chunkCount;
          }
        }
        if (newIdx === 0) {
          nextClips[slot] = nextMeta;
        } else {
          newExtraList.push(nextMeta);
        }
      }

      // Remove trailing orphaned index keys
      for (let tail = blobs.length; tail < oldCount; tail += 1) {
        await deleteSpriteClipBlob(activePack.id, slot, tail);
        delete nextUrls[spriteBlobKey(activePack.id, slot, tail)];
        if (syncTransport) {
          const oldEntry = allEntries[tail];
          void deleteSpriteClipFromTransport(
            syncTransport,
            activePack.id,
            slot,
            oldEntry?.meta.chunkCount ?? 1,
            tail,
          );
        }
      }

      if (newExtraList.length > 0) {
        nextExtraClips[slot] = newExtraList;
      } else {
        delete nextExtraClips[slot];
      }
      const hasAnyExtras = Object.keys(nextExtraClips).length > 0;

      const saved = await saveSpritePack({
        ...activePack,
        clips: nextClips,
        ...(hasAnyExtras ? { extraClips: nextExtraClips } : { extraClips: undefined }),
        updatedAt: Date.now(),
      });
      const nextList = packs.map((p) => (p.id === saved.id ? saved : p));
      onPacksMutated(nextList, nextUrls);
      setSelectedVariantIdx((cur) => Math.max(0, Math.min(cur, blobs.length - 1)));
      if (syncTransport) {
        await pushManifestIfConnected(nextList);
      }
      notify(`已移除「${SPRITE_ACTION_SLOT_META[slot].label}」变体`, 'amber');
    } catch (err) {
      notify(err instanceof Error ? err.message : '移除变体失败', 'rose');
    } finally {
      setBusyMessage(null);
    }
  };

  const handleExportPackJson = async () => {
    if (!activePack) return;
    setBusyMessage('正在打包导出 .khora-pet.json...');
    try {
      const jsonStr = await exportSpritePackToJson(activePack);
      const blob = new Blob([jsonStr], { type: 'application/json' });
      const dlUrl = URL.createObjectURL(blob);
      const a = document.createElement('a');
      const safeName = activePack.name.replace(/[\\/:*?"<>|]/g, '_') || activePack.id;
      a.href = dlUrl;
      a.download = `${safeName}.khora-pet.json`;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(dlUrl);
      notify(`已导出便携动作包 ${safeName}.khora-pet.json`, 'emerald');
    } catch (err) {
      notify(err instanceof Error ? err.message : '导出动作包失败', 'rose');
    } finally {
      setBusyMessage(null);
    }
  };

  const handleImportPackJson = async (file: File) => {
    setBusyMessage('正在导入便携动作包...');
    try {
      const text = await file.text();
      let imported = await importSpritePackFromJson(text);
      const freshUrls = await loadAllSpritePackClipUrls(imported);
      let nextList = upsertPackInList(imported, freshUrls);
      setSelectedPackId(imported.id);
      let synced = false;
      if (syncTransport) {
        try {
          setBusyMessage('正在多端同步导入的动作包...');
          imported = await uploadSpritePackBlobsToTransport(
            syncTransport,
            imported,
            (slot, done, total) => {
              setBusyMessage(
                `正在多端同步「${SPRITE_ACTION_SLOT_META[slot].label}」(${done}/${total} 分片)...`,
              );
            },
          );
          nextList = upsertPackInList(imported, freshUrls);
          const doc = await pushSpritePacksManifest(syncTransport, nextList);
          onManifestSynced?.(doc.version);
          synced = true;
        } catch (syncErr) {
          notify(
            `已导入本地，但多端同步失败：${syncErr instanceof Error ? syncErr.message : '网络异常'}`,
            'amber',
          );
          return;
        }
      }
      const counts = countPackClips(imported);
      notify(
        synced
          ? `已导入并多端同步动作包「${imported.name}」（${counts.slotCount}/${SPRITE_ACTION_SLOTS.length} 槽 · ${counts.totalClips} 动作）`
          : `已成功导入动作包「${imported.name}」（${counts.slotCount}/${SPRITE_ACTION_SLOTS.length} 槽 · ${counts.totalClips} 动作）`,
        'emerald',
      );
    } catch (err) {
      notify(err instanceof Error ? err.message : '导入动作包 JSON 失败', 'rose');
    } finally {
      setBusyMessage(null);
    }
  };

  const handleStepFrame = (delta: number) => {
    if (!activeClip) return;
    const total = Math.max(1, activeClip.frameCount);
    setPlaying(false);
    const base = frameOverride !== null ? frameOverride : currentFrame;
    const next = (((base + delta) % total) + total) % total;
    setFrameOverride(next);
    setCurrentFrame(next);
  };

  const handleTogglePlay = () => {
    if (playing) {
      setPlaying(false);
      setFrameOverride(currentFrame);
    } else {
      setFrameOverride(null);
      setPlaying(true);
    }
  };

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-label="动作包工坊"
      onClick={onClose}
    >
      <div className="modal-card sprite-studio-modal" onClick={(e) => e.stopPropagation()}>
        {/* Header */}
        <div className="sprite-studio-head">
          <div className="sprite-studio-title-group">
            <div className="sprite-studio-title-row">
              <Film size={16} className="accent-cyan" />
              <span>动作包工坊 · 透明精灵图动画引擎</span>
              {syncMode === 'live' && (
                <span className="badge tone-emerald">
                  ☁️ 多端实时同步已开启 (/v1/ext · op=406)
                </span>
              )}
              {syncMode === 'dev' && (
                <span className="badge tone-blue">
                  🔄 局域网多端同步已开启 (127.0.0.1 ↔ 局域网 IP 互通)
                </span>
              )}
              {syncMode === 'local' && (
                <span className="badge tone-emerald">
                  💾 仅当前浏览器本地缓存 (IndexedDB)
                </span>
              )}
              {bindTargetLabel && (
                <span className="badge tone-blue">绑定目标：{bindTargetLabel}</span>
              )}
            </div>
            <div className="card-subtitle">
              支持 640×360 多格透明 WebP / PNG 精灵图自动网格识别、智能裁边与 12fps 实时状态切换
            </div>
          </div>
          <button type="button" className="icon-btn" onClick={onClose} title="关闭 (Esc)">
            <X size={16} />
          </button>
        </div>

        {/* Multi-Device Sync & Commercial-Safe Notice Banner */}
        <div className="sprite-safe-banner">
          <ShieldCheck size={14} className="accent-emerald" style={{ flexShrink: 0 }} />
          <span style={{ flex: 1 }}>
            {syncMode === 'live'
              ? '所有动作图仅保存在您自托管的 khorad 引擎（/v1/ext 分片存储）与本地 IndexedDB 缓存中，零第三方上传，多端通过 op=406 实时同步。'
              : syncMode === 'dev'
                ? '开发沙箱已自动打通 127.0.0.1 与局域网 IP 多端同步（数据仅存本机 Vite 缓存 + IndexedDB，零公网上传，商业安全）。'
                : '所有动作图仅保存在当前浏览器本地（IndexedDB），支持 640×360 多格透明 WebP / PNG 精灵图，零上传、商业安全。'}
          </span>
          {syncMode !== 'local' && onRequestManualSync && (
            <button
              type="button"
              className="btn btn-xs"
              style={{ flexShrink: 0 }}
              disabled={Boolean(busyMessage || externalSyncMessage)}
              onClick={() => void handleManualSync()}
              title="立即从远端拉取最新动作包"
            >
              <RefreshCw
                size={11}
                className={busyMessage || externalSyncMessage ? 'spin-icon' : undefined}
              />
              🔄 立即同步
            </button>
          )}
        </div>

        {/* Main 2-Column Studio Body */}
        <div className="sprite-studio-body">
          {/* Left Sidebar: Pack List */}
          <aside className="sprite-studio-sidebar">
            <div className="sprite-sidebar-actions">
              <button
                type="button"
                className="btn btn-primary btn-xs"
                style={{ width: '100%' }}
                onClick={() => void handleCreatePack()}
              >
                <Plus size={12} />
                新建动作包
              </button>
              <button
                type="button"
                className="btn btn-emerald btn-xs"
                style={{ width: '100%' }}
                disabled={Boolean(busyMessage)}
                onClick={() => void handleCreateDemoPack()}
                title="纯代码绘制 100% 原创 Khora Bot 12fps 示例包，零第三方素材"
              >
                <Sparkles size={12} />
                生成示例动作包（内置测试）
              </button>
              <button
                type="button"
                className="btn btn-xs"
                style={{ width: '100%' }}
                disabled={Boolean(busyMessage)}
                onClick={() => importJsonInputRef.current?.click()}
              >
                <Upload size={12} />
                导入包 (.json)
              </button>
              <input
                ref={importJsonInputRef}
                type="file"
                accept=".json,application/json"
                style={{ display: 'none' }}
                onChange={(e) => {
                  const f = e.target.files?.[0];
                  e.target.value = '';
                  if (f) void handleImportPackJson(f);
                }}
              />
            </div>

            <div className="sprite-pack-list-label mono">
              本地动作包 ({packs.length})
            </div>

            <div className="sprite-pack-list">
              {packs.length === 0 ? (
                <div className="sprite-empty-sidebar">
                  暂无本地动作包，点击上方「生成示例动作包」或「新建动作包」开始体验。
                </div>
              ) : (
                packs.map((pack) => {
                  const isActive = activePack?.id === pack.id;
                  const { slotCount, totalClips } = countPackClips(pack);
                  const thumb = resolvePackDisplayClip(pack, clipUrls, 'idle');
                  return (
                    <div
                      key={pack.id}
                      className={`sprite-pack-item ${isActive ? 'active' : ''}`}
                      onClick={() => setSelectedPackId(pack.id)}
                      role="button"
                      tabIndex={0}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          setSelectedPackId(pack.id);
                        }
                      }}
                    >
                      <div className="sprite-pack-item-thumb">
                        {thumb ? (
                          <SpriteSheetPlayer
                            src={thumb.url}
                            clip={thumb.clip}
                            width={34}
                            height={34}
                            playing={isActive}
                            useAutoCrop
                          />
                        ) : (
                          <Film size={16} className="accent-cyan" style={{ opacity: 0.65 }} />
                        )}
                      </div>
                      <div className="sprite-pack-item-meta">
                        <div className="sprite-pack-item-name" title={pack.name}>
                          {pack.name}
                        </div>
                        <div className="sprite-pack-item-sub mono">
                          {slotCount}/{SPRITE_ACTION_SLOTS.length} 槽 · {totalClips} 动作
                        </div>
                      </div>
                      <button
                        type="button"
                        className="icon-btn sprite-pack-del-btn"
                        title="删除动作包"
                        onClick={(e) => {
                          e.stopPropagation();
                          void handleDeletePack(pack);
                        }}
                      >
                        <Trash2 size={12} />
                      </button>
                    </div>
                  );
                })
              )}
            </div>
          </aside>

          {/* Right Main Editor Area */}
          <div className="sprite-studio-main">
            {!activePack ? (
              <div className="sprite-studio-empty-main">
                <Film size={32} className="accent-cyan" style={{ opacity: 0.7 }} />
                <div style={{ fontWeight: 700, fontSize: 14 }}>
                  欢迎使用 Khora 动作包工坊
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-muted)', maxWidth: 420 }}>
                  可一键生成内置 12 槽全状态测试动作包，或新建动作包并批量拖入透明背景 .webp / .png 精灵图（自动识别 640×360 网格、裁切透明边距与匹配待机/工作/思考/庆祝/才艺等 12 个状态槽位及多变体动作）。
                </div>
                {(busyMessage || externalSyncMessage) && (
                  <div className="sprite-status-line tone-cyan mono">
                    {busyMessage || externalSyncMessage}
                  </div>
                )}
                {!busyMessage && !externalSyncMessage && statusBanner && (
                  <div className={`sprite-status-line tone-${statusBanner.tone}`}>
                    {statusBanner.text}
                  </div>
                )}
                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', justifyContent: 'center' }}>
                  <button
                    type="button"
                    className="btn btn-emerald btn-sm"
                    onClick={() => void handleCreateDemoPack()}
                  >
                    <Sparkles size={13} />
                    ✨ 生成示例动作包（1 键体验）
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => void handleCreatePack()}
                  >
                    <Plus size={13} />
                    + 新建自定义动作包
                  </button>
                </div>
              </div>
            ) : (
              <>
                {/* Pack Metadata Bar */}
                <div className="sprite-pack-meta-row">
                  <label className="field-label" style={{ flex: 1, minWidth: 160 }}>
                    <span>动作包名称</span>
                    <input
                      className="input"
                      value={nameDraft}
                      onChange={(e) => setNameDraft(e.target.value)}
                      onBlur={() => {
                        const trimmed = nameDraft.trim() || '未命名动作包';
                        if (trimmed !== activePack.name) {
                          void commitPackMeta({ name: trimmed });
                        }
                      }}
                      placeholder="例如 我的桌面宠物动作包"
                    />
                  </label>
                  <label className="field-label" style={{ flex: 1.3, minWidth: 180 }}>
                    <span>来源 / 署名备注（可选）</span>
                    <input
                      className="input"
                      value={noteDraft}
                      onChange={(e) => setNoteDraft(e.target.value)}
                      onBlur={() => {
                        const trimmed = noteDraft.trim();
                        if (trimmed !== (activePack.authorNote ?? '')) {
                          void commitPackMeta({ authorNote: trimmed || undefined });
                        }
                      }}
                      placeholder="例如 本地自制 / 社区非商用署名"
                    />
                  </label>
                </div>

                {/* Batch Dropzone */}
                <div
                  className={`sprite-batch-dropzone ${dragOverBatch ? 'is-dragover' : ''}`}
                  onClick={() => batchFileInputRef.current?.click()}
                  onDragOver={(e) => {
                    e.preventDefault();
                    setDragOverBatch(true);
                  }}
                  onDragLeave={() => setDragOverBatch(false)}
                  onDrop={(e) => {
                    e.preventDefault();
                    setDragOverBatch(false);
                    if (e.dataTransfer.files?.length) {
                      void handleImportFiles(e.dataTransfer.files);
                    }
                  }}
                >
                  <Upload size={16} className="accent-cyan" />
                  <div className="sprite-dropzone-text">
                    <strong>批量拖入 / 点击多选 .webp 或 .png 精灵图（支持同槽多变体自动归档）</strong>
                    <span>
                      自动按文件名关键词匹配 {SPRITE_ACTION_SLOTS.length} 个 Khora 状态槽位（待机/工作/思考推演/雀跃庆祝/移动/休眠/欠费/审批/点击/茶水间/才艺摸鱼/提起拖拽），同槽多张自动存为变体
                    </span>
                  </div>
                  <input
                    ref={batchFileInputRef}
                    type="file"
                    multiple
                    accept="image/webp,image/png,image/gif"
                    style={{ display: 'none' }}
                    onChange={(e) => {
                      if (e.target.files?.length) {
                        void handleImportFiles(e.target.files);
                      }
                      e.target.value = '';
                    }}
                  />
                </div>

                {(busyMessage || externalSyncMessage) && (
                  <div className="sprite-status-line tone-cyan mono">
                    {busyMessage || externalSyncMessage}
                  </div>
                )}
                {!busyMessage && !externalSyncMessage && statusBanner && (
                  <div className={`sprite-status-line tone-${statusBanner.tone}`}>
                    {statusBanner.text}
                  </div>
                )}

                {/* Middle Split: 12 State Slot Cards Grid (3×4) + Live Canvas Previewer */}
                <div className="sprite-editor-split">
                  {/* 12 State Slots */}
                  <div className="sprite-slots-panel">
                    {(() => {
                      const activeCounts = countPackClips(activePack);
                      return (
                        <div className="sprite-section-head">
                          <span>{SPRITE_ACTION_SLOTS.length} 个 Khora 状态动作槽位</span>
                          <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                            已配置 {activeCounts.slotCount}/{SPRITE_ACTION_SLOTS.length} 槽 · {activeCounts.totalClips} 动作
                          </span>
                        </div>
                      );
                    })()}

                    <div className="sprite-slot-grid">
                      {SPRITE_ACTION_SLOTS.map((slot) => {
                        const meta = SPRITE_ACTION_SLOT_META[slot];
                        const variants = getSlotVariants(activePack, slot);
                        const clip = variants[0]?.clip ?? null;
                        const variantCount = variants.length;
                        const isSelected = selectedSlot === slot;
                        const isDrag = dragOverSlot === slot;
                        return (
                          <div
                            key={slot}
                            className={`sprite-slot-card ${isSelected ? 'active' : ''} ${
                              clip ? 'has-clip' : ''
                            } ${isDrag ? 'is-dragover' : ''}`}
                            onClick={() => setSelectedSlot(slot)}
                            onDragOver={(e) => {
                              e.preventDefault();
                              e.stopPropagation();
                              setDragOverSlot(slot);
                            }}
                            onDragLeave={() => setDragOverSlot((cur) => (cur === slot ? null : cur))}
                            onDrop={(e) => {
                              e.preventDefault();
                              e.stopPropagation();
                              setDragOverSlot(null);
                              if (e.dataTransfer.files?.length) {
                                void handleImportFiles(e.dataTransfer.files, slot, 'replace');
                              }
                            }}
                          >
                            <div className="sprite-slot-top">
                              <span
                                className="sprite-slot-dot"
                                style={{ background: meta.badgeColor }}
                              />
                              <span className="sprite-slot-label">{meta.label}</span>
                              <div className="sprite-slot-badges">
                                {variantCount > 1 && (
                                  <button
                                    type="button"
                                    className="sprite-slot-variant-pill mono"
                                    title={`共 ${variantCount} 个动作变体，点击轮播预览下一个变体`}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      handleCycleSlotVariant(slot, 1);
                                    }}
                                  >
                                    ×{variantCount} 变体 ↻
                                  </button>
                                )}
                                {meta.oneShot && (
                                  <span className="sprite-slot-oneshot mono">1次</span>
                                )}
                              </div>
                            </div>

                            {clip ? (
                              <div className="sprite-slot-info mono" title={clip.fileName}>
                                {clip.cols}×{clip.rows} · {clip.frameCount}帧 · {clip.fps}fps
                              </div>
                            ) : (
                              <div className="sprite-slot-empty">{meta.hint}</div>
                            )}

                            <div className="sprite-slot-actions">
                              <button
                                type="button"
                                className="btn btn-xs"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  pendingUploadSlotRef.current = slot;
                                  pendingUploadModeRef.current = 'replace';
                                  slotFileInputRef.current?.click();
                                }}
                              >
                                <Upload size={10} />
                                {clip ? '替换' : '上传'}
                              </button>
                              {clip && (
                                <button
                                  type="button"
                                  className="btn btn-xs"
                                  title={`为「${meta.label}」追加一个额外动作变体`}
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    pendingUploadSlotRef.current = slot;
                                    pendingUploadModeRef.current = 'append';
                                    slotFileInputRef.current?.click();
                                  }}
                                >
                                  <Plus size={10} />
                                  变体
                                </button>
                              )}
                              {clip && (
                                <button
                                  type="button"
                                  className="btn btn-xs btn-rose"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    void handleClearSlot(slot);
                                  }}
                                >
                                  清除
                                </button>
                              )}
                            </div>
                          </div>
                        );
                      })}
                    </div>

                    <input
                      ref={slotFileInputRef}
                      type="file"
                      accept="image/webp,image/png,image/gif"
                      style={{ display: 'none' }}
                      onChange={(e) => {
                        const f = e.target.files?.[0];
                        e.target.value = '';
                        if (f) {
                          void handleImportFiles(
                            [f],
                            pendingUploadSlotRef.current,
                            pendingUploadModeRef.current,
                          );
                        }
                      }}
                    />
                  </div>

                  {/* Live Interactive Canvas Previewer */}
                  <div className="sprite-preview-panel">
                    <div className="sprite-section-head">
                      <span>
                        实时预览 · {SPRITE_ACTION_SLOT_META[selectedSlot].label}
                      </span>
                      {activeClip && (
                        <span className="mono" style={{ fontSize: 10.5, color: 'var(--accent-cyan)' }}>
                          帧 {Math.min(activeClip.frameCount, currentFrame + 1)} / {activeClip.frameCount}
                        </span>
                      )}
                    </div>

                    {/* Variant Cycle Switcher Bar when slot has extraClips */}
                    {activeClip && activeSlotVariants.length > 1 && (
                      <div className="sprite-variant-switcher">
                        <button
                          type="button"
                          className="btn btn-xs"
                          title="上一个变体"
                          onClick={() => handleCycleSlotVariant(selectedSlot, -1)}
                        >
                          <ChevronLeft size={12} />
                        </button>
                        <div className="sprite-variant-switcher-label">
                          <span className="mono sprite-variant-index">
                            {clampedVariantPos + 1}/{activeSlotVariants.length}
                          </span>
                          <span className="sprite-variant-name" title={activeClip.fileName}>
                            {formatClipActionLabel(activeClip.fileName, selectedSlot)}
                          </span>
                          {activeClipVariantIdx === 0 && (
                            <span className="sprite-variant-primary-tag mono">主</span>
                          )}
                        </div>
                        <button
                          type="button"
                          className="btn btn-xs"
                          title="下一个变体"
                          onClick={() => handleCycleSlotVariant(selectedSlot, 1)}
                        >
                          <ChevronRight size={12} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs"
                          title="继续追加新变体"
                          onClick={() => {
                            pendingUploadSlotRef.current = selectedSlot;
                            pendingUploadModeRef.current = 'append';
                            slotFileInputRef.current?.click();
                          }}
                        >
                          <Plus size={11} />
                        </button>
                        <button
                          type="button"
                          className="btn btn-xs btn-rose"
                          title="移除当前预览的这个变体"
                          disabled={Boolean(busyMessage)}
                          onClick={() =>
                            void handleDeleteVariant(selectedSlot, activeClipVariantIdx)
                          }
                        >
                          <Trash2 size={11} />
                        </button>
                      </div>
                    )}

                    <div className="sprite-preview-stage">
                      {activeClip && activeClipUrl ? (
                        <SpriteSheetPlayer
                          src={activeClipUrl}
                          clip={activeClip}
                          width={186}
                          height={186}
                          playing={playing}
                          speed={speed}
                          flipX={flipPreview}
                          useAutoCrop={useAutoCrop}
                          oneShot={false}
                          frameOverride={frameOverride}
                          onFrameChange={setCurrentFrame}
                        />
                      ) : (
                        <div className="sprite-preview-placeholder">
                          <Film size={26} style={{ opacity: 0.4 }} />
                          <span>当前槽位尚未导入精灵图</span>
                          <button
                            type="button"
                            className="btn btn-primary btn-xs"
                            onClick={() => {
                              pendingUploadSlotRef.current = selectedSlot;
                              pendingUploadModeRef.current = 'replace';
                              slotFileInputRef.current?.click();
                            }}
                          >
                            <Upload size={11} />
                            上传「{SPRITE_ACTION_SLOT_META[selectedSlot].label}」精灵图
                          </button>
                        </div>
                      )}
                    </div>

                    {activeClip && (
                      <>
                        {/* Playback Controls */}
                        <div className="sprite-playback-bar">
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => handleStepFrame(-1)}
                            title="上一帧"
                          >
                            <SkipBack size={12} />
                          </button>
                          <button
                            type="button"
                            className={`btn btn-xs ${playing ? 'btn-primary' : ''}`}
                            onClick={handleTogglePlay}
                            title={playing ? '暂停' : '播放'}
                          >
                            {playing ? <Pause size={12} /> : <Play size={12} />}
                          </button>
                          <button
                            type="button"
                            className="btn btn-xs"
                            onClick={() => handleStepFrame(1)}
                            title="下一帧"
                          >
                            <SkipForward size={12} />
                          </button>

                          <div className="sprite-speed-group">
                            {([0.5, 1, 2] as const).map((sp) => (
                              <button
                                key={sp}
                                type="button"
                                className={`sprite-speed-btn mono ${speed === sp ? 'active' : ''}`}
                                onClick={() => setSpeed(sp)}
                              >
                                {sp}x
                              </button>
                            ))}
                          </div>

                          <button
                            type="button"
                            className={`btn btn-xs ${flipPreview ? 'btn-primary' : ''}`}
                            onClick={() => setFlipPreview((v) => !v)}
                            title="左右镜像预览"
                          >
                            <FlipHorizontal2 size={12} />
                          </button>
                          <button
                            type="button"
                            className={`btn btn-xs ${useAutoCrop ? 'btn-primary' : ''}`}
                            onClick={() => setUseAutoCrop((v) => !v)}
                            title="智能裁切透明边距（让 16:9 精灵图在平面图饱满显示）"
                          >
                            <Crop size={12} />
                          </button>
                        </div>

                        {/* Editable Grid & FPS Parameters */}
                        <div className="sprite-params-grid">
                          <label className="field-label">
                            <span className="mono">列 cols</span>
                            <input
                              type="number"
                              min={1}
                              max={64}
                              className="input mono"
                              value={activeClip.cols}
                              onChange={(e) => {
                                const cols = Math.max(1, Math.min(64, Number(e.target.value) || 1));
                                void commitClipMetaPatch(
                                  selectedSlot,
                                  {
                                    cols,
                                    frameCount: cols * activeClip.rows,
                                  },
                                  activeClipVariantIdx,
                                );
                              }}
                            />
                          </label>
                          <label className="field-label">
                            <span className="mono">行 rows</span>
                            <input
                              type="number"
                              min={1}
                              max={64}
                              className="input mono"
                              value={activeClip.rows}
                              onChange={(e) => {
                                const rows = Math.max(1, Math.min(64, Number(e.target.value) || 1));
                                void commitClipMetaPatch(
                                  selectedSlot,
                                  {
                                    rows,
                                    frameCount: activeClip.cols * rows,
                                  },
                                  activeClipVariantIdx,
                                );
                              }}
                            />
                          </label>
                          <label className="field-label">
                            <span className="mono">总帧数</span>
                            <input
                              type="number"
                              min={1}
                              max={activeClip.cols * activeClip.rows}
                              className="input mono"
                              value={activeClip.frameCount}
                              onChange={(e) => {
                                const fc = Math.max(1, Number(e.target.value) || 1);
                                void commitClipMetaPatch(
                                  selectedSlot,
                                  { frameCount: fc },
                                  activeClipVariantIdx,
                                );
                              }}
                            />
                          </label>
                          <label className="field-label">
                            <span className="mono">FPS</span>
                            <input
                              type="number"
                              min={1}
                              max={60}
                              className="input mono"
                              value={activeClip.fps}
                              onChange={(e) => {
                                const fps = Math.max(1, Math.min(60, Number(e.target.value) || 12));
                                void commitClipMetaPatch(
                                  selectedSlot,
                                  { fps },
                                  activeClipVariantIdx,
                                );
                              }}
                            />
                          </label>
                        </div>

                        {/* Walking base facing direction + source image resolution readout */}
                        <div className="sprite-clip-footer-meta">
                          <span className="mono" style={{ fontSize: 10.5, color: 'var(--text-muted)' }}>
                            {activeClip.naturalWidth}×{activeClip.naturalHeight}px · {activeClip.fileName}
                          </span>
                          {selectedSlot === 'walking' && (
                            <div className="sprite-facing-toggle">
                              <span>原图朝向：</span>
                              <button
                                type="button"
                                className={`sprite-speed-btn ${(activeClip.baseFacing ?? 'left') === 'left' ? 'active' : ''}`}
                                onClick={() =>
                                  void commitClipMetaPatch(
                                    'walking',
                                    { baseFacing: 'left' },
                                    activeClipVariantIdx,
                                  )
                                }
                              >
                                朝左
                              </button>
                              <button
                                type="button"
                                className={`sprite-speed-btn ${activeClip.baseFacing === 'right' ? 'active' : ''}`}
                                onClick={() =>
                                  void commitClipMetaPatch(
                                    'walking',
                                    { baseFacing: 'right' },
                                    activeClipVariantIdx,
                                  )
                                }
                              >
                                朝右
                              </button>
                            </div>
                          )}
                        </div>
                      </>
                    )}
                  </div>
                </div>
              </>
            )}
          </div>
        </div>

        {/* Footer Actions */}
        <div className="sprite-studio-footer">
          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            {activePack && (
              <button
                type="button"
                className="btn btn-sm"
                disabled={Boolean(busyMessage) || countPackClips(activePack).totalClips === 0}
                onClick={() => void handleExportPackJson()}
                title="导出便携 .khora-pet.json（内嵌所有主动作与变体动作图，便于跨设备分享备份）"
              >
                <Download size={13} />
                导出动作包 (.json)
              </button>
            )}
          </div>

          <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <button type="button" className="btn btn-sm" onClick={onClose}>
              关闭
            </button>
            {onBindPack && activePack && (
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={countPackClips(activePack).totalClips === 0}
                onClick={() => {
                  onBindPack(activePack.id);
                  onClose();
                }}
              >
                <Check size={13} />
                应用此动作包
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
