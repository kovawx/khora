import { memo, useEffect, useMemo, useRef, useState } from 'react';
import type { CSSProperties } from 'react';
import { getAvatarPresetById, getAvatarSpriteViewUrl } from '../avatarPresets';
import {
  getCachedClipUrl,
  resolvePackClipVariant,
  spriteBlobKey,
  spriteUrlKey,
  type ResolvedPackClip,
  type SpriteActionPack,
  type SpriteActionSlot,
} from '../spritePacks';
import { SpriteSheetPlayer, preloadSpriteUrls } from './SpriteSheetPlayer';
import { isLowMemoryMobileBrowser } from '../mobileRuntime';
import './ShelterActor.css';

export interface ShelterActorProps {
  nodeId: string;
  displayName: string;
  accent: string;
  presetId: string;
  isBuiltIn: boolean;
  customUrl: string;
  spritePack: SpriteActionPack | null;
  spriteClipUrls: Record<string, string>;
  stateSlot: SpriteActionSlot;
  facing: 'left' | 'right';
  size?: number;
  isSelected?: boolean;
  isDragged?: boolean;
  isOffline?: boolean;
  dragTiltDeg?: number;
  variantSeed?: number;
  speechQuip?: string | null;
  quipKind?: 'speech' | 'thought';
  quipStreaming?: boolean;
  quipInteractive?: boolean;
  onDismissQuip?: () => void;
  onExpandQuip?: () => void;
  onClickReactionComplete?: () => void;
}

function getInitials(displayName: string, presetId: string): string {
  const preset = getAvatarPresetById(presetId);
  if (preset?.monogram) return preset.monogram;
  const cleaned = displayName.trim();
  if (!cleaned) return 'AI';
  const parts = cleaned.split(/[\s·/_-]+/).filter(Boolean);
  if (parts.length >= 2) {
    return `${parts[0][0] ?? ''}${parts[1][0] ?? ''}`.toUpperCase();
  }
  return cleaned.slice(0, 2).toUpperCase();
}

function StateMicroProps({
  stateSlot,
  facing,
  variantSeed,
  isOffline = false,
}: {
  stateSlot: SpriteActionSlot;
  facing: 'left' | 'right';
  variantSeed: number;
  isOffline?: boolean;
}) {
  if (stateSlot === 'idle') {
    return null;
  }

  if (stateSlot === 'working') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <span className="shelter-prop-code">&lt;/&gt;</span>
        <span className="shelter-prop-spark s1">✦</span>
        <span className="shelter-prop-spark s2">✧</span>
      </div>
    );
  }

  if (stateSlot === 'thinking') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <div className="shelter-prop-thought-cloud">
          <span className="shelter-thought-dot d1" />
          <span className="shelter-thought-dot d2" />
          <span className="shelter-thought-dot d3" />
          <span className="shelter-thought-tail t1" />
          <span className="shelter-thought-tail t2" />
        </div>
        <span className="shelter-prop-think-idea">💡</span>
        <span className="shelter-prop-think-gear">✦</span>
      </div>
    );
  }

  if (stateSlot === 'celebrate') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <span className="shelter-prop-confetti c1">🎉</span>
        <span className="shelter-prop-confetti c2">✨</span>
        <span className="shelter-prop-confetti c3">★</span>
        <span className="shelter-prop-confetti c4">✦</span>
        <span className="shelter-prop-ribbon r1" />
        <span className="shelter-prop-ribbon r2" />
      </div>
    );
  }

  if (stateSlot === 'play') {
    const playVariant = variantSeed % 3;
    const icons =
      playVariant === 0
        ? ['♪', '♫', '✦', '🎵']
        : playVariant === 1
          ? ['✨', '★', '✦', '🌟']
          : ['🎮', '♪', '✦', '✨'];
    return (
      <div className={`shelter-props-layer play-props-v${playVariant}`} aria-hidden="true">
        <span className="shelter-prop-play p1">{icons[0]}</span>
        <span className="shelter-prop-play p2">{icons[1]}</span>
        <span className="shelter-prop-play p3">{icons[2]}</span>
        <span className="shelter-prop-play p4">{icons[3]}</span>
      </div>
    );
  }

  if (stateSlot === 'walking') {
    const dirClass = facing === 'right' ? 'dir-right' : 'dir-left';
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <span className={`shelter-prop-dust ${dirClass}`} />
        <span className={`shelter-prop-dust ${dirClass} d2`} />
      </div>
    );
  }

  if (stateSlot === 'sleeping') {
    if (isOffline) return null;
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <span className="shelter-prop-zzz z1">z</span>
        <span className="shelter-prop-zzz z2">Z</span>
        <span className="shelter-prop-zzz z3">Z</span>
      </div>
    );
  }

  if (stateSlot === 'exhausted') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <svg
          className="shelter-prop-sweat-svg"
          viewBox="0 0 16 20"
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
        >
          <path
            d="M8 1.5C8 1.5 14 9 14 13C14 16.3137 11.3137 19 8 19C4.68629 19 2 16.3137 2 13C2 9 8 1.5 8 1.5Z"
            fill="#38BDF8"
            stroke="#0284C7"
            strokeWidth="1.5"
          />
          <ellipse cx="6" cy="12.5" rx="1.3" ry="2.2" fill="#E0F2FE" opacity="0.9" />
        </svg>
        <span className="shelter-prop-empty-token">¥0</span>
      </div>
    );
  }

  if (stateSlot === 'blocked') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <span className="shelter-prop-alert">
          <span className="shelter-prop-alert-halo" />
          <svg
            width="22"
            height="22"
            viewBox="0 0 24 24"
            fill="none"
            xmlns="http://www.w3.org/2000/svg"
          >
            <path
              d="M12 2.2L4.2 5.4V11.2C4.2 16.2 7.5 20.6 12 22C16.5 20.6 19.8 16.2 19.8 11.2V5.4L12 2.2Z"
              fill="#F59E0B"
              stroke="#78350F"
              strokeWidth="1.8"
              strokeLinejoin="round"
            />
            <rect x="10.9" y="7" width="2.2" height="6.8" rx="1.1" fill="#FFFBEB" />
            <circle cx="12" cy="16.5" r="1.3" fill="#FFFBEB" />
          </svg>
        </span>
      </div>
    );
  }

  if (stateSlot === 'click') {
    const clickVariant = variantSeed % 4;
    const bursts =
      clickVariant === 0
        ? ['♥', '✦', '✧', '♥']
        : clickVariant === 1
          ? ['★', '✨', '🎉', '✦']
          : clickVariant === 2
            ? ['💗', '〃', '💗', '✧']
            : ['💢', '✦', '⚡', '✧'];
    return (
      <div className={`shelter-props-layer click-props-v${clickVariant}`} aria-hidden="true">
        <span className="shelter-prop-burst b1">{bursts[0]}</span>
        <span className="shelter-prop-burst b2">{bursts[1]}</span>
        <span className="shelter-prop-burst b3">{bursts[2]}</span>
        <span className="shelter-prop-burst b4">{bursts[3]}</span>
      </div>
    );
  }

  if (stateSlot === 'coffee') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <div className="shelter-prop-coffee">
          <svg
            className="shelter-prop-coffee-steam"
            viewBox="0 0 20 12"
            fill="none"
            xmlns="http://www.w3.org/2000/svg"
          >
            <path
              d="M6 11C4.8 8.8 7.2 6.8 6 4.5C5.2 3 5.8 1.8 6.4 1"
              stroke="#F59E0B"
              strokeWidth="1.5"
              strokeLinecap="round"
              opacity="0.85"
            />
            <path
              d="M12.5 11C11.3 8.8 13.7 6.8 12.5 4.5C11.7 3 12.3 1.8 12.9 1"
              stroke="#FB923C"
              strokeWidth="1.5"
              strokeLinecap="round"
              opacity="0.75"
            />
          </svg>
          <span className="shelter-prop-coffee-cup">☕</span>
        </div>
      </div>
    );
  }

  if (stateSlot === 'drag') {
    return (
      <div className="shelter-props-layer" aria-hidden="true">
        <svg
          className="shelter-prop-fluster f1"
          viewBox="0 0 16 16"
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
        >
          <path
            d="M13 13C10 13 4.5 10.2 3.2 5.2C2.8 3.6 4.2 2.4 5.7 3C10.5 4.8 13 9.8 13 13Z"
            fill="#38BDF8"
            stroke="#0284C7"
            strokeWidth="1.3"
          />
        </svg>
        <svg
          className="shelter-prop-fluster f2"
          viewBox="0 0 16 16"
          fill="none"
          xmlns="http://www.w3.org/2000/svg"
        >
          <path
            d="M3 13C6 13 11.5 10.2 12.8 5.2C13.2 3.6 11.8 2.4 10.3 3C5.5 4.8 3 9.8 3 13Z"
            fill="#38BDF8"
            stroke="#0284C7"
            strokeWidth="1.3"
          />
        </svg>
      </div>
    );
  }

  return null;
}

/** Subtle non-intrusive sparkles & action-label pill for Mode A (12fps sprite packs) */
function PackAmbientSparkles({
  stateSlot,
  resolved,
  hasQuip,
}: {
  stateSlot: SpriteActionSlot;
  resolved: ResolvedPackClip;
  hasQuip: boolean;
}) {
  const showSparkles =
    stateSlot === 'celebrate' ||
    stateSlot === 'play' ||
    stateSlot === 'thinking' ||
    stateSlot === 'coffee' ||
    stateSlot === 'click';

  if (!showSparkles) return null;

  const showActionPill =
    !hasQuip &&
    Boolean(resolved.actionLabel) &&
    (stateSlot === 'celebrate' || stateSlot === 'play' || stateSlot === 'thinking');

  return (
    <div className="shelter-pack-ambient-layer" aria-hidden="true">
      {stateSlot === 'celebrate' && (
        <>
          <span className="shelter-prop-confetti c1">🎉</span>
          <span className="shelter-prop-confetti c2">✨</span>
          <span className="shelter-prop-confetti c3">★</span>
        </>
      )}
      {stateSlot === 'play' && (
        <>
          <span className="shelter-prop-play p1">♪</span>
          <span className="shelter-prop-play p3">✦</span>
        </>
      )}
      {stateSlot === 'thinking' && (
        <span className="shelter-pack-mini-emoji e-think">💭</span>
      )}
      {stateSlot === 'coffee' && (
        <span className="shelter-pack-mini-emoji e-coffee">☕</span>
      )}
      {stateSlot === 'click' && (
        <>
          <span className="shelter-prop-burst b1">♥</span>
          <span className="shelter-prop-burst b3">✦</span>
        </>
      )}
      {showActionPill && (
        <span className={`shelter-pack-action-pill slot-${stateSlot}`}>
          <span className="shelter-pack-pill-spark">✦</span>
          <span>{resolved.actionLabel}</span>
          {resolved.variantCount > 1 && (
            <span className="shelter-pack-pill-idx">
              {resolved.variantIndex + 1}/{resolved.variantCount}
            </span>
          )}
        </span>
      )}
    </div>
  );
}

export const ShelterActor = memo(function ShelterActor({
  nodeId,
  displayName,
  accent,
  presetId,
  isBuiltIn,
  customUrl,
  spritePack,
  spriteClipUrls,
  stateSlot,
  facing,
  size = 88,
  isSelected = false,
  isDragged = false,
  isOffline = false,
  dragTiltDeg = 0,
  variantSeed = 0,
  speechQuip = null,
  quipKind = 'speech',
  quipStreaming = false,
  quipInteractive = false,
  onDismissQuip,
  onExpandQuip,
  onClickReactionComplete,
}: ShelterActorProps) {
  const effectiveSlot: SpriteActionSlot = isDragged ? 'drag' : stateSlot;
  const safeVariantSeed = Number.isFinite(variantSeed) ? Math.abs(Math.floor(variantSeed)) : 0;
  const trimmedQuip = speechQuip?.trim() || null;

  const [sideImgFailed, setSideImgFailed] = useState(false);
  const [actionImgFailed, setActionImgFailed] = useState(false);
  const [frontImgFailed, setFrontImgFailed] = useState(false);
  const [customImgFailed, setCustomImgFailed] = useState(false);

  // Reset fallback flags & warm-preload all 3 dynamic poses (front / side / action) for 0ms swaps
  useEffect(() => {
    setSideImgFailed(false);
    setActionImgFailed(false);
    setFrontImgFailed(false);
    if (isBuiltIn && presetId && presetId !== 'none') {
      for (const view of ['front', 'side', 'action'] as const) {
        const img = new Image();
        img.src = getAvatarSpriteViewUrl(presetId, view);
      }
    }
  }, [isBuiltIn, presetId]);

  useEffect(() => {
    setCustomImgFailed(false);
  }, [customUrl]);

  // Lazily warm up ONLY the 6 core primary action slots (0th variant) on desktop so VRAM stays light.
  // Skip background preloading completely on mobile/iOS WebKit to prevent Jetsam OOM kills.
  useEffect(() => {
    if (!spritePack || isLowMemoryMobileBrowser()) return;
    const coreSlots: SpriteActionSlot[] = ['idle', 'walking', 'working', 'thinking', 'click', 'sleeping'];
    const urls: string[] = [];
    for (const slot of coreSlots) {
      if (spritePack.clips?.[slot]) {
        const u =
          spriteClipUrls[spriteBlobKey(spritePack.id, slot, 0)] ??
          spriteClipUrls[spriteUrlKey(slot, 0)] ??
          getCachedClipUrl(spritePack.id, slot, 0);
        if (u) urls.push(u);
      }
    }
    if (urls.length === 0) return;
    return preloadSpriteUrls(urls, 260);
  }, [spritePack, spriteClipUrls]);

  // Mode A resolution: real 12fps WebP/PNG desktop-pet sprite pack with multi-variant cycling
  const resolvedPackClip = useMemo(() => {
    if (!spritePack) return null;
    return resolvePackClipVariant(spritePack, spriteClipUrls, effectiveSlot, safeVariantSeed);
  }, [spritePack, spriteClipUrls, effectiveSlot, safeVariantSeed]);

  const isPlayingNativeOneShotClick = Boolean(
    resolvedPackClip &&
      effectiveSlot === 'click' &&
      resolvedPackClip.slotUsed === 'click' &&
      Boolean(onClickReactionComplete),
  );

  // Keep latest callback ref so click auto-reset timer never restarts unnecessarily
  const onClickCompleteRef = useRef(onClickReactionComplete);
  onClickCompleteRef.current = onClickReactionComplete;

  // Auto-complete click reaction after 1600ms only when a caller opts in via onClickReactionComplete
  useEffect(() => {
    if (!onClickCompleteRef.current) return;
    if (effectiveSlot !== 'click' || isPlayingNativeOneShotClick) return;
    const timer = window.setTimeout(() => {
      onClickCompleteRef.current?.();
    }, 1600);
    return () => {
      window.clearTimeout(timer);
    };
  }, [effectiveSlot, isPlayingNativeOneShotClick, safeVariantSeed]);

  const idleVariant = safeVariantSeed % 3;
  const playVariant = safeVariantSeed % 3;
  const clickVariant = safeVariantSeed % 4;
  const rigVariantClass =
    effectiveSlot === 'idle'
      ? `idle-v${idleVariant}`
      : effectiveSlot === 'play'
        ? `play-v${playVariant}`
        : effectiveSlot === 'click'
          ? `click-v${clickVariant}`
          : '';

  // Deterministic negative phase offset so neighboring actors never breathe/sway in robotic unison
  const phaseDelaySec = useMemo(() => {
    let h = 0;
    for (let i = 0; i < nodeId.length; i += 1) {
      h = (h * 31 + nodeId.charCodeAt(i)) % 997;
    }
    return -((h % 24) * 0.11);
  }, [nodeId]);

  const rootStyle = {
    width: `${size}px`,
    height: `${size}px`,
    '--actor-accent': accent,
    '--actor-phase-delay': `${phaseDelaySec.toFixed(2)}s`,
  } as CSSProperties;

  const dragWrapStyle: CSSProperties | undefined =
    isDragged || Math.abs(dragTiltDeg) > 0.01
      ? { transform: `rotate(${dragTiltDeg.toFixed(2)}deg)` }
      : undefined;

  const rootClasses = [
    'shelter-actor-root',
    isDragged ? 'is-dragged' : '',
    isSelected ? 'is-selected' : '',
    isOffline ? 'is-offline' : '',
    effectiveSlot === 'idle' ? `is-idle is-idle-v${idleVariant}` : '',
    effectiveSlot === 'walking' ? 'is-walking' : '',
    effectiveSlot === 'click' ? 'is-click' : '',
    effectiveSlot === 'celebrate' ? 'is-celebrate' : '',
    effectiveSlot === 'play' ? `is-play is-play-v${playVariant}` : '',
    effectiveSlot === 'thinking' ? 'is-thinking' : '',
  ]
    .filter(Boolean)
    .join(' ');

  const isThoughtQuip = quipKind === 'thought';
  const showThoughtIcon = isThoughtQuip && Boolean(trimmedQuip) && !trimmedQuip!.startsWith('💭');

  const quipScrollRef = useRef<HTMLDivElement | null>(null);
  const isLiveDialogue = Boolean(quipStreaming || quipInteractive);

  useEffect(() => {
    if (quipStreaming && quipScrollRef.current) {
      quipScrollRef.current.scrollTop = quipScrollRef.current.scrollHeight;
    }
  }, [trimmedQuip, quipStreaming]);

  const quipNode = trimmedQuip ? (
    <div
      key={isLiveDialogue ? `live:${quipKind}` : `${quipKind}:${trimmedQuip}`}
      className={`shelter-actor-quip slot-${effectiveSlot} ${
        isThoughtQuip ? 'kind-thought' : 'kind-speech'
      } ${isLiveDialogue ? 'is-live-dialogue' : ''} ${quipStreaming ? 'is-streaming' : ''}`}
      aria-live="polite"
      onPointerDown={isLiveDialogue ? (e) => e.stopPropagation() : undefined}
      onWheel={isLiveDialogue ? (e) => e.stopPropagation() : undefined}
    >
      {isLiveDialogue && !isThoughtQuip && (
        <div className="shelter-actor-quip-head">
          <span className="shelter-actor-quip-speaker">
            {quipStreaming ? '💬 正在回答…' : `💬 ${displayName}`}
          </span>
          <span className="shelter-actor-quip-actions">
            {onExpandQuip && (
              <button
                type="button"
                className="shelter-quip-mini-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  onExpandQuip();
                }}
                title="打开完整对话记录"
              >
                记录
              </button>
            )}
            {onDismissQuip && (
              <button
                type="button"
                className="shelter-quip-mini-btn"
                onClick={(e) => {
                  e.stopPropagation();
                  onDismissQuip();
                }}
                title="收起气泡"
              >
                ×
              </button>
            )}
          </span>
        </div>
      )}
      <div
        ref={quipScrollRef}
        className={isLiveDialogue ? 'shelter-actor-quip-scroll' : 'shelter-actor-quip-body'}
      >
        {showThoughtIcon && (
          <span className="shelter-actor-quip-icon" aria-hidden="true">
            💭
          </span>
        )}
        <span className={isLiveDialogue ? 'shelter-actor-quip-live-text' : 'shelter-actor-quip-text'}>
          {trimmedQuip}
          {quipStreaming && <span className="shelter-quip-cursor" aria-hidden="true" />}
        </span>
      </div>
      {isThoughtQuip && (
        <>
          <span className="shelter-thought-tail-dot dot-lg" aria-hidden="true" />
          <span className="shelter-thought-tail-dot dot-sm" aria-hidden="true" />
        </>
      )}
    </div>
  ) : null;

  // ==================== Mode A: Real 12fps Desktop-Pet Sprite Pack ====================
  if (resolvedPackClip) {
    const baseFacing = resolvedPackClip.clip.baseFacing ?? 'left';
    const packFlipX = isDragged
      ? false
      : facing === 'right'
        ? baseFacing === 'left'
        : baseFacing === 'right';

    const restartToken =
      effectiveSlot === 'click' || effectiveSlot === 'celebrate'
        ? safeVariantSeed
        : resolvedPackClip.variantIndex;

    const clipFileName = resolvedPackClip.clip.fileName || '';
    const isGroundedIdlePose =
      effectiveSlot === 'idle' && /蹲下|五子棋|秋千|吃零食|沉眠/.test(clipFileName);

    const packSpeed =
      effectiveSlot === 'walking'
        ? 1.28
        : isGroundedIdlePose
          ? 1.0
          : effectiveSlot === 'click' ||
              effectiveSlot === 'celebrate' ||
              effectiveSlot === 'play' ||
              effectiveSlot === 'working'
            ? 1.14
            : spritePack?.id !== 'sp_aigengtu_deepseek'
              ? 1.12
              : 1.0;

    return (
      <div
        className={rootClasses}
        style={rootStyle}
        data-node-id={nodeId}
        data-actor-mode="sprite-pack"
        data-state-slot={effectiveSlot}
        data-clip-name={clipFileName}
      >
        {quipNode}
        <span className="shelter-actor-shadow" aria-hidden="true" />
        {isSelected && <span className="shelter-actor-select-ring" aria-hidden="true" />}
        <div className="shelter-actor-drag-wrap" style={dragWrapStyle}>
          <div
            className={`shelter-actor-sprite-pack state-${effectiveSlot} facing-${facing} ${
              !isGroundedIdlePose && spritePack?.id !== 'sp_aigengtu_deepseek'
                ? 'is-lively-boost'
                : ''
            } ${isGroundedIdlePose ? 'is-grounded-pose' : ''}`.trim()}
          >
            <SpriteSheetPlayer
              src={resolvedPackClip.url}
              clip={resolvedPackClip.clip}
              width={size}
              height={size}
              playing
              speed={packSpeed}
              flipX={packFlipX}
              useAutoCrop
              oneShot={isPlayingNativeOneShotClick}
              restartToken={restartToken}
              onComplete={
                isPlayingNativeOneShotClick ? onClickReactionComplete : undefined
              }
            />
            <PackAmbientSparkles
              stateSlot={effectiveSlot}
              resolved={resolvedPackClip}
              hasQuip={Boolean(trimmedQuip)}
            />
          </div>
        </div>
      </div>
    );
  }

  // ==================== Mode B: 12-State 3-Pose Elastic Live2D Rig (All 15 AI Girls) ====================
  const canRenderBuiltIn =
    isBuiltIn && Boolean(presetId) && presetId !== 'none' && !frontImgFailed;

  if (canRenderBuiltIn) {
    const wantSideView = effectiveSlot === 'walking' && !sideImgFailed;
    const wantActionView =
      !wantSideView &&
      !actionImgFailed &&
      (effectiveSlot === 'working' ||
        effectiveSlot === 'celebrate' ||
        effectiveSlot === 'play' ||
        effectiveSlot === 'click' ||
        (effectiveSlot === 'idle' && idleVariant === 2));
    const chosenView = wantSideView ? 'side' : wantActionView ? 'action' : 'front';
    const spriteUrl = getAvatarSpriteViewUrl(presetId, chosenView);
    const shouldFlip = wantSideView && !isDragged && facing === 'right';

    return (
      <div
        className={rootClasses}
        style={rootStyle}
        data-node-id={nodeId}
        data-actor-mode="live2d-rig"
        data-state-slot={effectiveSlot}
        data-pose-view={chosenView}
      >
        {quipNode}
        <span className="shelter-actor-shadow" aria-hidden="true" />
        {isSelected && <span className="shelter-actor-select-ring" aria-hidden="true" />}
        <div className="shelter-actor-drag-wrap" style={dragWrapStyle}>
          <div
            className={`shelter-live2d-rig state-${effectiveSlot} facing-${facing} ${rigVariantClass}`.trim()}
          >
            <div className={`shelter-actor-flip${shouldFlip ? ' is-flipped' : ''}`}>
              <img
                src={spriteUrl}
                alt={displayName}
                draggable={false}
                className="shelter-actor-img"
                onError={() => {
                  if (wantSideView) {
                    setSideImgFailed(true);
                  } else if (wantActionView) {
                    setActionImgFailed(true);
                  } else {
                    setFrontImgFailed(true);
                  }
                }}
              />
            </div>
            <StateMicroProps
              stateSlot={effectiveSlot}
              facing={facing}
              variantSeed={safeVariantSeed}
              isOffline={isOffline}
            />
          </div>
        </div>
      </div>
    );
  }

  // ==================== Mode C: Custom Uploaded Image or Unbound Monogram Badge ====================
  const badgeDiameter = Math.round(size * 0.72);
  const canRenderCustom = Boolean(customUrl?.trim()) && !customImgFailed;
  const monogram = getInitials(displayName, presetId);

  return (
    <div
      className={rootClasses}
      style={rootStyle}
      data-node-id={nodeId}
      data-actor-mode={canRenderCustom ? 'custom-image' : 'monogram'}
      data-state-slot={effectiveSlot}
    >
      {quipNode}
      <span className="shelter-actor-shadow" aria-hidden="true" />
      {isSelected && <span className="shelter-actor-select-ring" aria-hidden="true" />}
      <div className="shelter-actor-drag-wrap" style={dragWrapStyle}>
        <div
          className={`shelter-live2d-rig state-${effectiveSlot} facing-${facing} ${rigVariantClass}`.trim()}
        >
          {canRenderCustom ? (
            <div
              className="shelter-actor-custom-badge"
              style={{
                width: `${badgeDiameter}px`,
                height: `${badgeDiameter}px`,
              }}
            >
              <img
                src={customUrl.trim()}
                alt={displayName}
                draggable={false}
                className="shelter-actor-custom-img"
                onError={() => setCustomImgFailed(true)}
              />
            </div>
          ) : (
            <div
              className="shelter-actor-monogram"
              style={{
                width: `${badgeDiameter}px`,
                height: `${badgeDiameter}px`,
                fontSize: `${Math.max(14, Math.round(badgeDiameter * 0.3))}px`,
              }}
              aria-label={displayName}
            >
              <span>{monogram}</span>
              <span className="shelter-actor-monogram-eyes" aria-hidden="true">
                <span />
                <span />
              </span>
            </div>
          )}
          <StateMicroProps
            stateSlot={effectiveSlot}
            facing={facing}
            variantSeed={safeVariantSeed}
            isOffline={isOffline}
          />
        </div>
      </div>
    </div>
  );
});
