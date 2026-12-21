import { useEffect, useMemo, useRef, useState } from 'react';
import {
  Box,
  Check,
  Film,
  Link2,
  Monitor,
  RotateCw,
  Search,
  Sparkles,
  Trash2,
  Upload,
} from 'lucide-react';
import {
  AI_GIRLS_AVATAR_PRESETS,
  type AvatarPreset,
  type AvatarSpriteView,
  getAvatarSpriteViewUrl,
  isBuiltInAvatarPreset,
  resizeImageFileToDataUrl,
} from '../avatarPresets';
import {
  SPRITE_ACTION_SLOTS,
  type SpriteActionPack,
  type SpriteActionSlot,
  countPackClips,
  resolvePackDisplayClip,
} from '../spritePacks';
import type { GlbModelMeta } from '../three/glbModelStore';
import { SpriteSheetPlayer } from './SpriteSheetPlayer';
import { VinylChibiAvatar, type ChibiPose } from './VinylChibiAvatar';

export function getChibiPoseForNodeState(
  lifecycleState?: number | null,
  reasonCode?: number | null,
): ChibiPose {
  if (lifecycleState === undefined || lifecycleState === null) return 'idle';
  if (lifecycleState === 1 && reasonCode === 201) return 'exhausted';
  if (lifecycleState === 3) return 'working';
  if (lifecycleState === 4) return 'blocked';
  if (lifecycleState === 5) return 'sleeping';
  if (lifecycleState === 1) return 'exhausted';
  return 'idle';
}

function mapChibiPoseToSpriteSlot(pose: ChibiPose): SpriteActionSlot {
  if (pose === 'working') return 'working';
  if (pose === 'walking') return 'walking';
  if (pose === 'sleeping') return 'sleeping';
  if (pose === 'blocked') return 'blocked';
  if (pose === 'exhausted') return 'exhausted';
  return 'idle';
}

function formatGlbSizeMb(sizeBytes: number): string {
  if (!Number.isFinite(sizeBytes) || sizeBytes <= 0) return '0.0 MB';
  const mb = sizeBytes / (1024 * 1024);
  if (mb < 0.1) {
    return `${Math.max(1, Math.round(sizeBytes / 1024))} KB`;
  }
  return `${mb.toFixed(mb >= 10 ? 1 : 2)} MB`;
}

export interface AvatarPortraitProps {
  presetId?: string | null;
  customUrl?: string | null;
  src?: string | null;
  spritePack?: SpriteActionPack | null;
  spriteClipUrls?: Record<string, string>;
  model3dId?: string | null;
  glbModelName?: string | null;
  alt: string;
  monogram?: string;
  accent?: string;
  size?: number;
  pose?: ChibiPose;
  view?: AvatarSpriteView;
  showBase?: boolean;
  className?: string;
  showHardwareWhenEmpty?: boolean;
}

/**
 * Displays a crisp 3D cube emblem when bound to an external `.glb` 3D model,
 * a live 12fps sprite-sheet animation pack if bound, a 2-head-tall 3-view PNG
 * preview for the 15 built-in True-3D chibi presets, a custom uploaded `<img>`,
 * or a minimalist hardware workstation badge when unbound (`none`).
 */
export function AvatarPortrait({
  presetId,
  customUrl,
  src,
  spritePack,
  spriteClipUrls,
  model3dId,
  glbModelName,
  alt,
  monogram = 'AI',
  accent = '#0284C7',
  size = 40,
  pose = 'idle',
  view = 'front',
  showBase = false,
  className = '',
  showHardwareWhenEmpty = false,
}: AvatarPortraitProps) {
  const [failed, setFailed] = useState(false);

  const trimmedCustom = customUrl?.trim() || '';
  const trimmedSrc = src?.trim() || '';
  const trimmedModel3dId = model3dId?.trim() || '';

  const resolvedSpriteClip = useMemo(
    () => resolvePackDisplayClip(spritePack, spriteClipUrls, mapChibiPoseToSpriteSlot(pose)),
    [spritePack, spriteClipUrls, pose],
  );

  const isGlbModel = Boolean(trimmedModel3dId && !resolvedSpriteClip);

  const inferredBuiltInId = useMemo(() => {
    if (isGlbModel || resolvedSpriteClip) return null;
    if (trimmedCustom) return null;
    if (isBuiltInAvatarPreset(presetId)) return presetId!.trim();
    if (!presetId && trimmedSrc) {
      const m = trimmedSrc.match(
        /\/avatars\/ai-girls\/([a-z0-9_-]+)(?:\/(?:front|side|back))?\.png$/i,
      );
      if (m && isBuiltInAvatarPreset(m[1])) return m[1];
    }
    return null;
  }, [isGlbModel, resolvedSpriteClip, presetId, trimmedCustom, trimmedSrc]);

  const builtInSpriteUrl = inferredBuiltInId
    ? getAvatarSpriteViewUrl(inferredBuiltInId, view)
    : '';
  const effectiveImgUrl =
    isGlbModel || resolvedSpriteClip || inferredBuiltInId ? '' : trimmedCustom || trimmedSrc;

  useEffect(() => {
    setFailed(false);
  }, [builtInSpriteUrl, effectiveImgUrl]);

  const hasVisual = Boolean(isGlbModel || resolvedSpriteClip || inferredBuiltInId || effectiveImgUrl);
  const vinylRenderWidth = Math.max(15, Math.round((size * 116) / 140));
  const spriteRenderSize = Math.max(18, size - 4);
  const glbAccent = '#0EA5E9';

  return (
    <div
      className={`avatar-portrait ${inferredBuiltInId || resolvedSpriteClip ? 'is-vinyl-figurine' : ''} ${
        isGlbModel ? 'is-glb-model' : ''
      } ${showBase ? 'has-pedestal' : ''} ${className}`.trim()}
      style={{
        width: size,
        height: size,
        borderColor: isGlbModel ? glbAccent : hasVisual ? accent : undefined,
        background: isGlbModel
          ? 'radial-gradient(circle at 50% 28%, rgba(14, 165, 233, 0.28) 0%, rgba(99, 102, 241, 0.14) 68%, transparent 100%)'
          : resolvedSpriteClip || inferredBuiltInId
            ? `radial-gradient(circle at 50% 28%, ${accent}22 0%, ${accent}0a 64%, transparent 100%)`
            : effectiveImgUrl
              ? `radial-gradient(circle at 50% 35%, ${accent}24, ${accent}0c)`
              : undefined,
      }}
      title={isGlbModel ? `3D 模型：${glbModelName || trimmedModel3dId}` : alt}
    >
      {isGlbModel ? (
        <div className="avatar-portrait-glb-pill">
          <Box size={Math.max(12, Math.round(size * 0.42))} className="accent-cyan" />
          {size >= 34 && (
            <span className="avatar-portrait-glb-tag mono">3D</span>
          )}
        </div>
      ) : resolvedSpriteClip ? (
        <SpriteSheetPlayer
          src={resolvedSpriteClip.url}
          clip={resolvedSpriteClip.clip}
          width={spriteRenderSize}
          height={spriteRenderSize}
          playing
          useAutoCrop
        />
      ) : inferredBuiltInId ? (
        !failed ? (
          <img
            src={builtInSpriteUrl}
            alt={alt}
            className="avatar-portrait-img avatar-portrait-sprite"
            loading="lazy"
            onError={() => setFailed(true)}
          />
        ) : (
          <VinylChibiAvatar
            presetId={inferredBuiltInId}
            size={vinylRenderWidth}
            pose={pose}
            showBase={showBase}
          />
        )
      ) : effectiveImgUrl && !failed ? (
        <img
          src={effectiveImgUrl}
          alt={alt}
          className="avatar-portrait-img"
          loading="lazy"
          onError={() => setFailed(true)}
        />
      ) : !hasVisual && showHardwareWhenEmpty ? (
        <Monitor size={Math.max(14, Math.round(size * 0.44))} className="avatar-portrait-empty-icon" />
      ) : (
        <span
          className="avatar-portrait-monogram mono"
          style={{
            color: accent,
            fontSize: Math.max(10, Math.round(size * 0.34)),
          }}
        >
          {monogram.slice(0, 2).toUpperCase()}
        </span>
      )}
    </div>
  );
}

export interface AvatarPickerValue {
  avatar_preset_id: string; // 'none' | 'custom' | 'sprite_pack' | 'model_3d' | preset id
  custom_avatar_url: string;
  sprite_pack_id?: string | null;
  model_3d_id?: string | null;
}

interface AvatarPickerProps {
  value: AvatarPickerValue;
  onChange: (next: AvatarPickerValue, preset?: AvatarPreset | null) => void;
  compact?: boolean;
  searchable?: boolean;
  heading?: string;
  spritePacks?: SpriteActionPack[];
  spriteClipUrls?: Record<string, string>;
  onOpenSpritePackManager?: (onSelectPack?: (packId: string) => void) => void;
  glbModels?: GlbModelMeta[];
  glbModelUrls?: Record<string, string>;
  onImportGlbFile?: (file: File) => Promise<GlbModelMeta | null>;
  onRotateGlbYaw?: (modelId: string) => void;
  onDeleteGlbModel?: (modelId: string) => void;
}

export function AvatarPicker({
  value,
  onChange,
  compact = false,
  searchable = true,
  heading = '人物形象绑定（可选）',
  spritePacks = [],
  spriteClipUrls = {},
  onOpenSpritePackManager,
  glbModels = [],
  onImportGlbFile,
  onRotateGlbYaw,
  onDeleteGlbModel,
}: AvatarPickerProps) {
  const [query, setQuery] = useState('');
  const [urlDraft, setUrlDraft] = useState(value.custom_avatar_url || '');
  const [showCustomRow, setShowCustomRow] = useState(Boolean(value.custom_avatar_url));
  const [uploadError, setUploadError] = useState<string | null>(null);
  const [uploading, setUploading] = useState(false);
  const [glbImporting, setGlbImporting] = useState(false);
  const [glbDragOver, setGlbDragOver] = useState(false);
  const [glbError, setGlbError] = useState<string | null>(null);
  const [showGlbSection, setShowGlbSection] = useState(Boolean(value.model_3d_id));
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const glbFileInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    setUrlDraft(value.custom_avatar_url || '');
    if (value.custom_avatar_url) {
      setShowCustomRow(true);
    }
  }, [value.custom_avatar_url]);

  const filteredPresets = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return AI_GIRLS_AVATAR_PRESETS;
    return AI_GIRLS_AVATAR_PRESETS.filter(
      (p) =>
        p.id.toLowerCase().includes(q) ||
        p.name.toLowerCase().includes(q) ||
        p.subtitle.toLowerCase().includes(q),
    );
  }, [query]);

  const activeSpritePackId = value.sprite_pack_id?.trim() || null;
  const activeModel3dId = value.model_3d_id?.trim() || null;
  const isNoneSelected =
    !activeModel3dId &&
    !activeSpritePackId &&
    value.avatar_preset_id === 'none' &&
    !value.custom_avatar_url;
  const isCustomSelected =
    !activeModel3dId && !activeSpritePackId && Boolean(value.custom_avatar_url);

  const handleSelectNone = () => {
    setUploadError(null);
    setGlbError(null);
    onChange(
      {
        avatar_preset_id: 'none',
        custom_avatar_url: '',
        sprite_pack_id: null,
        model_3d_id: null,
      },
      null,
    );
  };

  const handleSelectPreset = (preset: AvatarPreset) => {
    setUploadError(null);
    setGlbError(null);
    onChange(
      {
        avatar_preset_id: preset.id,
        custom_avatar_url: '',
        sprite_pack_id: null,
        model_3d_id: null,
      },
      preset,
    );
  };

  const handleSelectSpritePack = (packId: string) => {
    setUploadError(null);
    setGlbError(null);
    onChange(
      {
        avatar_preset_id: 'sprite_pack',
        custom_avatar_url: '',
        sprite_pack_id: packId,
        model_3d_id: null,
      },
      null,
    );
  };

  const handleSelectGlbModel = (modelId: string) => {
    setUploadError(null);
    setGlbError(null);
    onChange(
      {
        avatar_preset_id: 'model_3d',
        custom_avatar_url: '',
        sprite_pack_id: null,
        model_3d_id: modelId,
      },
      null,
    );
  };

  const handleApplyUrl = () => {
    const trimmed = urlDraft.trim();
    if (!trimmed) {
      handleSelectNone();
      return;
    }
    setUploadError(null);
    setGlbError(null);
    onChange(
      {
        avatar_preset_id: 'custom',
        custom_avatar_url: trimmed,
        sprite_pack_id: null,
        model_3d_id: null,
      },
      null,
    );
  };

  const handleFileChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    if (!file.type.startsWith('image/')) {
      setUploadError('请选择 PNG / WebP / JPG 图片文件');
      return;
    }
    setUploading(true);
    setUploadError(null);
    try {
      const dataUrl = await resizeImageFileToDataUrl(file, 256);
      setUrlDraft(dataUrl);
      setShowCustomRow(true);
      onChange(
        {
          avatar_preset_id: 'custom',
          custom_avatar_url: dataUrl,
          sprite_pack_id: null,
          model_3d_id: null,
        },
        null,
      );
    } catch (err) {
      setUploadError(err instanceof Error ? err.message : '图片处理失败');
    } finally {
      setUploading(false);
    }
  };

  const processGlbFile = async (file: File) => {
    if (!onImportGlbFile) return;
    const lower = file.name.trim().toLowerCase();
    if (!lower.endsWith('.glb') && !lower.endsWith('.gltf')) {
      setGlbError('请选择 .glb 或嵌入式 .gltf 真 3D 模型文件');
      return;
    }
    setGlbImporting(true);
    setGlbError(null);
    try {
      const imported = await onImportGlbFile(file);
      if (imported) {
        handleSelectGlbModel(imported.id);
      }
    } catch (err) {
      setGlbError(err instanceof Error ? err.message : '导入 3D 模型失败');
    } finally {
      setGlbImporting(false);
    }
  };

  const handleGlbInputChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file) return;
    await processGlbFile(file);
  };

  return (
    <div className={`avatar-picker ${compact ? 'is-compact' : ''}`}>
      <div className="avatar-picker-head">
        <div className="avatar-picker-title-row">
          <Sparkles size={13} className="accent-cyan" />
          <span className="avatar-picker-title">{heading}</span>
        </div>
        <span className="avatar-optional-pill">
          内置 15 位 AI 完整 9 态动画（未绑动作包时自动启用 Live2D 动态补全）
        </span>
      </div>

      {searchable && (
        <div className="avatar-search-wrap">
          <Search size={12} className="avatar-search-icon" />
          <input
            type="text"
            className="input avatar-search-input"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索 15 位内置 AI 形象（如 DeepSeek、千问、Claude、豆包...）"
          />
        </div>
      )}

      <div className={`avatar-preset-grid blindbox-shelf ${compact ? 'compact' : ''}`}>
        {/* First Tile: Strictly Optional Pure Hardware Workstation (None) */}
        <button
          type="button"
          className={`avatar-tile avatar-tile-none ${isNoneSelected ? 'active' : ''}`}
          onClick={handleSelectNone}
          title="不绑定人物形象，展示纯净极简硬件工位"
        >
          <div className="avatar-tile-stage avatar-tile-stage-none">
            <div className="avatar-none-thumb">
              <Monitor size={compact ? 18 : 22} />
            </div>
            {isNoneSelected && (
              <span className="avatar-tile-check">
                <Check size={10} />
              </span>
            )}
          </div>
          <span className="avatar-tile-name">无形象</span>
          {!compact && <span className="avatar-tile-sub">纯硬件工位</span>}
        </button>

        {/* All 15 Built-In True-3D Articulated Chibi Figurine Presets */}
        {filteredPresets.map((preset) => {
          const active =
            !activeModel3dId &&
            !activeSpritePackId &&
            !isCustomSelected &&
            value.avatar_preset_id === preset.id;
          return (
            <button
              key={preset.id}
              type="button"
              className={`avatar-tile avatar-tile-blindbox ${active ? 'active' : ''}`}
              style={
                {
                  '--tile-accent': preset.accent,
                } as React.CSSProperties
              }
              onClick={() => handleSelectPreset(preset)}
              title={`${preset.name} — 真 3D 立体潮玩模型 · ${preset.styleNote}`}
            >
              <div className="avatar-tile-stage">
                <span className="avatar-stage-glow" aria-hidden="true" />
                <AvatarPortrait
                  presetId={preset.id}
                  alt={preset.name}
                  monogram={preset.monogram}
                  accent={preset.accent}
                  size={compact ? 48 : 58}
                  pose="idle"
                  showBase={true}
                  className="avatar-shelf-portrait"
                />
                {active && (
                  <span className="avatar-tile-check" style={{ background: preset.accent }}>
                    <Check size={10} />
                  </span>
                )}
              </div>
              <span className="avatar-tile-name">{preset.name}</span>
              {!compact && <span className="avatar-tile-sub">{preset.subtitle}</span>}
            </button>
          );
        })}
      </div>

      {/* Local Sprite-Sheet Animation Packs Section (Primary 12fps 2D Pet Packs) */}
      <div className="avatar-spritepack-section">
        <div className="avatar-spritepack-head">
          <div className="avatar-picker-title-row">
            <Film size={12} className="accent-cyan" />
            <span className="avatar-spritepack-title">本地动态动作包（2D 12fps 精灵图）</span>
            <span className="mono" style={{ fontSize: 10, color: 'var(--text-muted)' }}>
              {spritePacks.length} 个
            </span>
          </div>
          {onOpenSpritePackManager && (
            <button
              type="button"
              className="btn btn-xs btn-primary"
              onClick={() => onOpenSpritePackManager((packId) => handleSelectSpritePack(packId))}
            >
              🎬 导入 / 管理动作包
            </button>
          )}
        </div>

        {spritePacks.length === 0 ? (
          <div className="avatar-spritepack-empty">
            <span>支持拖入透明 .webp / .png 精灵图（12fps 多状态桌宠动作包，适配 2D 工作楼）</span>
          </div>
        ) : (
          <div className={`avatar-spritepack-grid ${compact ? 'compact' : ''}`}>
            {spritePacks.map((pack) => {
              const isSelected = activeSpritePackId === pack.id && !activeModel3dId;
              const previewClip = resolvePackDisplayClip(pack, spriteClipUrls, 'idle');
              const { slotCount, totalClips } = countPackClips(pack);
              return (
                <button
                  key={pack.id}
                  type="button"
                  className={`avatar-tile avatar-spritepack-tile ${isSelected ? 'active' : ''}`}
                  style={{ '--tile-accent': '#0EA5E9' } as React.CSSProperties}
                  onClick={() => handleSelectSpritePack(pack.id)}
                  title={`${pack.name}（${slotCount}/${SPRITE_ACTION_SLOTS.length} 槽 · ${totalClips} 动作 · 本地 IndexedDB）`}
                >
                  <div className="avatar-tile-stage avatar-spritepack-stage">
                    {previewClip ? (
                      <SpriteSheetPlayer
                        src={previewClip.url}
                        clip={previewClip.clip}
                        width={compact ? 44 : 52}
                        height={compact ? 44 : 52}
                        playing
                        useAutoCrop
                      />
                    ) : (
                      <Film size={18} className="accent-cyan" style={{ opacity: 0.6 }} />
                    )}
                    {isSelected && (
                      <span className="avatar-tile-check" style={{ background: '#0EA5E9' }}>
                        <Check size={10} />
                      </span>
                    )}
                  </div>
                  <span className="avatar-tile-name">{pack.name}</span>
                  <span className="avatar-tile-sub mono">
                    {totalClips > slotCount
                      ? `${slotCount}/${SPRITE_ACTION_SLOTS.length}槽 · ${totalClips}动作`
                      : `${slotCount}/${SPRITE_ACTION_SLOTS.length} 动作`}
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </div>

      {/* Collapsible Optional External .glb Section (kept unobtrusive for pure 2D Sanctuary) */}
      {(onImportGlbFile || glbModels.length > 0) && (
        <div
          className={`glb-models-section ${glbDragOver ? 'is-drag-over' : ''}`}
          onDragOver={(e) => {
            if (!onImportGlbFile) return;
            e.preventDefault();
            setGlbDragOver(true);
            setShowGlbSection(true);
          }}
          onDragLeave={() => setGlbDragOver(false)}
          onDrop={(e) => {
            if (!onImportGlbFile) return;
            e.preventDefault();
            setGlbDragOver(false);
            const dropped = e.dataTransfer.files?.[0];
            if (dropped) {
              void processGlbFile(dropped);
            }
          }}
        >
          <div className="glb-models-head">
            <button
              type="button"
              className="btn btn-xs"
              onClick={() => setShowGlbSection((v) => !v)}
              style={{ border: 'none', background: 'transparent', padding: '2px 0' }}
            >
              <Box size={12} className="accent-cyan" />
              <span className="avatar-spritepack-title">
                {showGlbSection ? '▾' : '▸'} 外部 .glb 模型资产库（可选）
              </span>
              <span className="mono" style={{ fontSize: 10, color: 'var(--text-muted)' }}>
                {glbModels.length} 个
              </span>
            </button>
            {showGlbSection && onImportGlbFile && (
              <>
                <button
                  type="button"
                  className="btn btn-xs glb-upload-btn"
                  disabled={glbImporting}
                  onClick={() => glbFileInputRef.current?.click()}
                >
                  <Upload size={11} />
                  {glbImporting ? '解析导入中...' : '+ 导入 .glb'}
                </button>
                <input
                  ref={glbFileInputRef}
                  type="file"
                  accept=".glb,.gltf"
                  style={{ display: 'none' }}
                  onChange={(e) => void handleGlbInputChange(e)}
                />
              </>
            )}
          </div>

          {showGlbSection && (
            <>
              <div className="glb-models-hint">
                2D 工作楼优先使用 12fps 动作包与内置角色形象；已导入的 .glb 资产仍会保留同步。
              </div>

              {glbModels.length > 0 && (
                <div className={`glb-models-grid ${compact ? 'compact' : ''}`}>
                  {glbModels.map((model) => {
                    const isSelected = activeModel3dId === model.id;
                    const animCount = model.animationNames?.length ?? 0;
                    const yawDeg = (((model.yawOffsetDeg ?? 0) % 360) + 360) % 360;
                    return (
                      <div
                        key={model.id}
                        role="button"
                        tabIndex={0}
                        className={`glb-model-tile ${isSelected ? 'active' : ''}`}
                        onClick={() => handleSelectGlbModel(model.id)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' || e.key === ' ') {
                            e.preventDefault();
                            handleSelectGlbModel(model.id);
                          }
                        }}
                        title={`${model.name} (${model.fileName}) · ${formatGlbSizeMb(model.sizeBytes)}`}
                      >
                        <div className="glb-model-tile-top">
                          <div className="glb-model-icon-box">
                            <Box size={16} className="accent-cyan" />
                          </div>
                          <div className="glb-model-meta">
                            <div className="glb-model-name">{model.name}</div>
                            <div className="glb-model-badges mono">
                              <span>{formatGlbSizeMb(model.sizeBytes)}</span>
                              <span className={`glb-anim-badge ${animCount > 0 ? 'has-anim' : ''}`}>
                                {animCount > 0 ? `含 ${animCount} 动画` : '静态模型'}
                              </span>
                            </div>
                          </div>
                          {isSelected && (
                            <span className="glb-tile-check">
                              <Check size={10} />
                            </span>
                          )}
                        </div>

                        <div className="glb-model-actions">
                          {onRotateGlbYaw && (
                            <button
                              type="button"
                              className="glb-mini-btn mono"
                              title="旋转模型正方向 90°"
                              onClick={(e) => {
                                e.stopPropagation();
                                onRotateGlbYaw(model.id);
                              }}
                            >
                              <RotateCw size={10} />
                              转向 {yawDeg}°
                            </button>
                          )}
                          {onDeleteGlbModel && (
                            <button
                              type="button"
                              className="glb-mini-btn danger"
                              title="删除此模型"
                              onClick={(e) => {
                                e.stopPropagation();
                                if (isSelected) {
                                  handleSelectNone();
                                }
                                onDeleteGlbModel(model.id);
                              }}
                            >
                              <Trash2 size={10} />
                            </button>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}

              {glbError && <div className="avatar-upload-error">{glbError}</div>}
            </>
          )}
        </div>
      )}

      {/* Custom Image URL or Local File Upload */}
      <div className="avatar-custom-box">
        <div className="avatar-custom-toggle-row">
          <button
            type="button"
            className={`btn btn-xs ${showCustomRow || isCustomSelected ? 'btn-primary' : ''}`}
            onClick={() => setShowCustomRow((v) => !v)}
          >
            <Link2 size={11} />
            自定义图片 URL
          </button>
          <button
            type="button"
            className="btn btn-xs"
            disabled={uploading}
            onClick={() => fileInputRef.current?.click()}
          >
            <Upload size={11} />
            {uploading ? '处理中...' : '上传本地图片'}
          </button>
          <input
            ref={fileInputRef}
            type="file"
            accept="image/png,image/webp,image/jpeg,image/gif,image/svg+xml"
            style={{ display: 'none' }}
            onChange={(e) => void handleFileChange(e)}
          />
          {isCustomSelected && (
            <span className="badge tone-emerald" style={{ marginLeft: 'auto', fontSize: 10 }}>
              已使用自定义形象
            </span>
          )}
        </div>

        {showCustomRow && (
          <div className="avatar-custom-url-row">
            <input
              type="text"
              className="input mono"
              style={{ flex: 1, fontSize: 11.5 }}
              value={urlDraft.startsWith('data:image/') ? '[本地已上传图片 Data URL]' : urlDraft}
              onChange={(e) => setUrlDraft(e.target.value)}
              placeholder="粘贴透明背景 PNG / WebP 图片链接 (https://...)"
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  handleApplyUrl();
                }
              }}
            />
            <button
              type="button"
              className="btn btn-primary btn-xs"
              onClick={handleApplyUrl}
              disabled={!urlDraft.trim() || urlDraft.startsWith('data:image/')}
            >
              应用
            </button>
          </div>
        )}

        {uploadError && <div className="avatar-upload-error">{uploadError}</div>}
      </div>

      <div className="avatar-picker-footer mono">
        <span>内置 15 位 AI 完整 9 态动画 + 12fps 本地动态动作包</span>
        <span>纯前端可选扩展 · 支持多端同步</span>
      </div>
    </div>
  );
}
