import { memo, useEffect, useRef } from 'react';
import type { CSSProperties } from 'react';
import type { SpriteSheetClipMeta } from '../spritePacks';
import { isLowMemoryMobileBrowser } from '../mobileRuntime';

interface BakedSpriteSheet {
  source: CanvasImageSource;
  width: number;
  height: number;
  close?: () => void;
}

// Cap baked sprite sheets to <= 1024px on desktop (512px on mobile) so 5120x5400 (110MB RGBA!)
// sheets shrink to ~2-4MB off the main thread via createImageBitmap — crisp at 96-140px
// on-screen character size while cutting GPU/IOSurface memory pressure dramatically.
function getMaxBakedSheetEdge(): number {
  return isLowMemoryMobileBrowser() ? 512 : 1024;
}

function getMaxCachedSheets(): number {
  return isLowMemoryMobileBrowser() ? 4 : 20;
}

// Serialize heavy 5K sprite-sheet decodes (concurrency = 1) so multiple actors never allocate
// multiple 110MB full-resolution RGBA intermediate bitmaps simultaneously.
let decodeChain: Promise<void> = Promise.resolve();
function runSerializedDecode<T>(task: () => Promise<T>): Promise<T> {
  const next = decodeChain.then(task, task);
  decodeChain = next.then(
    () => undefined,
    () => undefined,
  );
  return next;
}

// Module-level LRU cache of decoded & GPU-sized sprite sheets for 0ms instant swaps
const spriteImageCache = new Map<string, BakedSpriteSheet>();
const spriteLoadingPromises = new Map<string, Promise<BakedSpriteSheet | null>>();

function cacheGet(src: string): BakedSpriteSheet | undefined {
  const hit = spriteImageCache.get(src);
  if (hit) {
    // Refresh LRU recency
    spriteImageCache.delete(src);
    spriteImageCache.set(src, hit);
  }
  return hit;
}

function cacheSet(src: string, entry: BakedSpriteSheet): void {
  if (spriteImageCache.has(src)) {
    spriteImageCache.delete(src);
  }
  spriteImageCache.set(src, entry);
  const maxCached = getMaxCachedSheets();
  while (spriteImageCache.size > maxCached) {
    const oldestKey = spriteImageCache.keys().next().value;
    if (!oldestKey) break;
    const evicted = spriteImageCache.get(oldestKey);
    spriteImageCache.delete(oldestKey);
    try {
      evicted?.close?.();
    } catch {}
  }
}

async function bakeSpriteSheetAsync(img: HTMLImageElement): Promise<BakedSpriteSheet> {
  const natW = img.naturalWidth || 1;
  const natH = img.naturalHeight || 1;
  const maxEdge = Math.max(natW, natH);
  const bakedEdgeLimit = getMaxBakedSheetEdge();
  const scale = maxEdge > bakedEdgeLimit ? bakedEdgeLimit / maxEdge : 1;
  const targetW = Math.max(1, Math.round(natW * scale));
  const targetH = Math.max(1, Math.round(natH * scale));

  // Prefer off-main-thread hardware createImageBitmap (zero main-thread jank on 5K sheets!)
  if (typeof createImageBitmap === 'function') {
    try {
      const bitmap =
        scale < 1
          ? await createImageBitmap(img, {
              resizeWidth: targetW,
              resizeHeight: targetH,
              resizeQuality: 'medium',
            })
          : await createImageBitmap(img);
      return {
        source: bitmap,
        width: bitmap.width || targetW,
        height: bitmap.height || targetH,
        close: () => bitmap.close(),
      };
    } catch {
      // fall through to canvas fallback
    }
  }

  if (scale >= 1 || typeof document === 'undefined') {
    return { source: img, width: natW, height: natH };
  }
  try {
    const off = document.createElement('canvas');
    off.width = targetW;
    off.height = targetH;
    const octx = off.getContext('2d');
    if (octx) {
      octx.imageSmoothingEnabled = true;
      octx.imageSmoothingQuality = 'medium';
      octx.drawImage(img, 0, 0, targetW, targetH);
      return { source: off, width: targetW, height: targetH };
    }
  } catch {
    // fallback to original image if canvas allocation fails
  }
  return { source: img, width: natW, height: natH };
}

function loadSpriteImageAsync(src: string): Promise<BakedSpriteSheet | null> {
  if (!src) return Promise.resolve(null);
  const ready = cacheGet(src);
  if (ready) {
    return Promise.resolve(ready);
  }
  const inflight = spriteLoadingPromises.get(src);
  if (inflight) return inflight;

  const promise = runSerializedDecode(
    () =>
      new Promise<BakedSpriteSheet | null>((resolve) => {
        const img = new Image();
        img.decoding = 'async';
        const releaseTempImg = (baked: BakedSpriteSheet | null) => {
          // Detach full-resolution HTMLImageElement unless it is directly returned as fallback
          if (!baked || baked.source !== img) {
            img.onload = null;
            img.onerror = null;
            try {
              img.src = '';
            } catch {}
          }
        };
        img.onload = () => {
          const finalize = () => {
            if (img.naturalWidth > 0) {
              void bakeSpriteSheetAsync(img)
                .then((baked) => {
                  releaseTempImg(baked);
                  cacheSet(src, baked);
                  spriteLoadingPromises.delete(src);
                  resolve(baked);
                })
                .catch(() => {
                  releaseTempImg(null);
                  spriteLoadingPromises.delete(src);
                  resolve(null);
                });
            } else {
              releaseTempImg(null);
              spriteLoadingPromises.delete(src);
              resolve(null);
            }
          };
          if (typeof img.decode === 'function') {
            img.decode().catch(() => {}).finally(finalize);
          } else {
            finalize();
          }
        };
        img.onerror = () => {
          releaseTempImg(null);
          spriteLoadingPromises.delete(src);
          resolve(null);
        };
        img.src = src;
      }),
  );

  spriteLoadingPromises.set(src, promise);
  return promise;
}

/** Warm up a single sprite-sheet URL in background (load + async decode + bake) without blocking UI. */
export function preloadSpriteImage(src: string): void {
  if (!src || isLowMemoryMobileBrowser()) return;
  if (cacheGet(src)) return;
  if (spriteLoadingPromises.has(src)) return;
  void loadSpriteImageAsync(src);
}

/**
 * Staggered background preloader for primary clip URLs of a sprite pack.
 * Warms each uncached clip using requestIdleCallback so initial render stays buttery fast
 * and subsequent action switches are 0ms instant without saturating VRAM.
 */
export function preloadSpriteUrls(urls: string[], staggerMs = 240): () => void {
  if (isLowMemoryMobileBrowser()) {
    return () => {};
  }
  const uniquePending: string[] = [];
  const seen = new Set<string>();
  for (const url of urls) {
    if (!url || seen.has(url)) continue;
    seen.add(url);
    if (cacheGet(url)) continue;
    uniquePending.push(url);
  }

  if (uniquePending.length === 0) {
    return () => {};
  }

  let cancelled = false;
  let timerId: number | null = null;
  let idleId: number | null = null;
  let index = 0;

  const win = typeof window !== 'undefined' ? (window as Window & {
    requestIdleCallback?: (cb: () => void, opts?: { timeout?: number }) => number;
    cancelIdleCallback?: (id: number) => void;
  }) : null;

  const scheduleNext = () => {
    if (cancelled || index >= uniquePending.length || !win) return;
    const nextUrl = uniquePending[index++];
    const trigger = () => {
      if (cancelled) return;
      preloadSpriteImage(nextUrl);
      if (index < uniquePending.length) {
        timerId = win.setTimeout(scheduleNext, staggerMs);
      }
    };

    if (typeof win.requestIdleCallback === 'function') {
      idleId = win.requestIdleCallback(trigger, { timeout: 600 });
    } else {
      trigger();
    }
  };

  if (win) {
    timerId = win.setTimeout(scheduleNext, staggerMs);
  }

  return () => {
    cancelled = true;
    if (win && timerId !== null) {
      win.clearTimeout(timerId);
    }
    if (win && idleId !== null && typeof win.cancelIdleCallback === 'function') {
      win.cancelIdleCallback(idleId);
    }
  };
}

export interface SpriteSheetPlayerProps {
  src: string | null;
  clip: SpriteSheetClipMeta;
  width: number;
  height: number;
  playing?: boolean;
  speed?: number;
  flipX?: boolean;
  useAutoCrop?: boolean;
  oneShot?: boolean;
  restartToken?: number;
  onComplete?: () => void;
  frameOverride?: number | null;
  onFrameChange?: (frameIndex: number) => void;
  className?: string;
  style?: CSSProperties;
}

interface ActiveRenderBuffer {
  src: string;
  sheet: BakedSpriteSheet;
  clip: SpriteSheetClipMeta;
}

export const SpriteSheetPlayer = memo(function SpriteSheetPlayer({
  src,
  clip,
  width,
  height,
  playing = true,
  speed = 1,
  flipX = false,
  useAutoCrop = true,
  oneShot = false,
  restartToken,
  onComplete,
  frameOverride = null,
  onFrameChange,
  className = '',
  style,
}: SpriteSheetPlayerProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const activeRenderRef = useRef<ActiveRenderBuffer | null>(null);
  const frameRef = useRef<number>(0);
  const pingPongDirRef = useRef<1 | -1>(1);
  const completedRef = useRef<boolean>(false);
  const lastTickRef = useRef<number>(performance.now());
  const lastReportedFrameRef = useRef<number>(-1);
  const lastVisualSigRef = useRef<string>('');
  const swapRequestIdRef = useRef<number>(0);
  const prevRestartTokenRef = useRef<number | undefined>(restartToken);
  const prevOneShotRef = useRef<boolean>(oneShot);

  // Keep latest callbacks & volatile render flags in refs so the single rAF loop never tears down
  const onCompleteRef = useRef(onComplete);
  onCompleteRef.current = onComplete;
  const onFrameChangeRef = useRef(onFrameChange);
  onFrameChangeRef.current = onFrameChange;

  const propsRef = useRef({
    src,
    clip,
    width,
    height,
    flipX,
    useAutoCrop,
    speed,
    oneShot,
    playing,
    frameOverride,
  });
  propsRef.current = {
    src,
    clip,
    width,
    height,
    flipX,
    useAutoCrop,
    speed,
    oneShot,
    playing,
    frameOverride,
  };

  // Shared zero-flicker draw helper using the currently committed double-buffer entry
  const drawActiveRef = useRef<(rawFrameIndex: number) => void>(() => {});
  drawActiveRef.current = (rawFrameIndex: number) => {
    const canvas = canvasRef.current;
    const active = activeRenderRef.current;
    if (!canvas || !active) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const p = propsRef.current;
    const dpr = typeof window !== 'undefined' ? Math.min(window.devicePixelRatio || 1, 2) : 1;
    const cssW = Math.max(1, p.width);
    const cssH = Math.max(1, p.height);
    const targetPxW = Math.max(1, Math.round(cssW * dpr));
    const targetPxH = Math.max(1, Math.round(cssH * dpr));
    if (canvas.width !== targetPxW || canvas.height !== targetPxH) {
      canvas.width = targetPxW;
      canvas.height = targetPxH;
    }

    const { sheet, clip: activeClip } = active;
    const cols = Math.max(1, Math.round(activeClip.cols || 1));
    const rows = Math.max(1, Math.round(activeClip.rows || 1));
    const maxCells = cols * rows;
    const totalFrames = Math.max(
      1,
      Math.min(maxCells, Math.round(activeClip.frameCount || maxCells)),
    );
    const idx = ((Math.floor(rawFrameIndex) % totalFrames) + totalFrames) % totalFrames;

    const natW = sheet.width || activeClip.naturalWidth || 1;
    const natH = sheet.height || activeClip.naturalHeight || 1;
    const cellW = natW / cols;
    const cellH = natH / rows;

    const col = idx % cols;
    const row = Math.floor(idx / cols);

    let sx = col * cellW;
    let sy = row * cellH;
    let sw = cellW;
    let sh = cellH;

    if (p.useAutoCrop && activeClip.crop) {
      const crop = activeClip.crop;
      const cx = Math.max(0, Math.min(0.95, crop.x));
      const cy = Math.max(0, Math.min(0.95, crop.y));
      const cw = Math.max(0.05, Math.min(1 - cx, crop.w));
      const ch = Math.max(0.05, Math.min(1 - cy, crop.h));
      sx += cx * cellW;
      sy += cy * cellH;
      sw = cw * cellW;
      sh = ch * cellH;
    }

    // Fit aspect ratio inside canvas, grounded cleanly at the bottom center (xMidYMax)
    const scale = Math.min(cssW / Math.max(1, sw), cssH / Math.max(1, sh));
    const dw = sw * scale;
    const dh = sh * scale;
    const dx = (cssW - dw) / 2;
    const dy = cssH - dh;

    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, cssW, cssH);
    ctx.imageSmoothingEnabled = true;
    ctx.imageSmoothingQuality = 'medium';

    ctx.save();
    if (p.flipX) {
      ctx.translate(cssW, 0);
      ctx.scale(-1, 1);
    }
    ctx.drawImage(sheet.source, sx, sy, sw, sh, dx, dy, dw, dh);
    ctx.restore();

    if (idx !== lastReportedFrameRef.current) {
      lastReportedFrameRef.current = idx;
      onFrameChangeRef.current?.(idx);
    }
  };

  // Lightweight frame-rate-aligned scheduler — sleeps cleanly when idle/paused/hidden instead of spinning 60fps rAF
  useEffect(() => {
    let cancelled = false;
    let rafId: number | null = null;
    let timerId: number | null = null;
    lastTickRef.current = performance.now();

    const scheduleNext = (delayMs: number) => {
      if (cancelled) return;
      if (delayMs <= 20) {
        rafId = window.requestAnimationFrame(step);
      } else {
        timerId = window.setTimeout(() => {
          timerId = null;
          if (!cancelled) {
            rafId = window.requestAnimationFrame(step);
          }
        }, delayMs);
      }
    };

    const step = (now: number) => {
      rafId = null;
      if (cancelled) return;
      if (typeof document !== 'undefined' && document.hidden) {
        lastTickRef.current = now;
        scheduleNext(400);
        return;
      }
      const active = activeRenderRef.current;
      const p = propsRef.current;

      if (!active) {
        lastTickRef.current = now;
        scheduleNext(220);
        return;
      }

      const activeClip = active.clip;
      const cols = Math.max(1, Math.round(activeClip.cols || 1));
      const rows = Math.max(1, Math.round(activeClip.rows || 1));
      const total = Math.max(
        1,
        Math.min(cols * rows, Math.round(activeClip.frameCount || cols * rows)),
      );
      const rangeStart = Math.max(
        0,
        Math.min(total - 1, Math.round(activeClip.startFrame ?? 0)),
      );
      const rangeEnd = Math.max(
        rangeStart,
        Math.min(total - 1, Math.round(activeClip.endFrame ?? total - 1)),
      );
      const rangeLen = Math.max(1, rangeEnd - rangeStart + 1);
      const visualSig = `${active.src}|${p.width}x${p.height}|${p.flipX ? 1 : 0}|${p.useAutoCrop ? 1 : 0}|${cols}|${rows}|${total}|${rangeStart}-${rangeEnd}|${activeClip.crop?.x ?? ''}|${activeClip.crop?.y ?? ''}|${activeClip.crop?.w ?? ''}|${activeClip.crop?.h ?? ''}`;
      const visualDirty = visualSig !== lastVisualSigRef.current;

      if (typeof p.frameOverride === 'number' && Number.isFinite(p.frameOverride)) {
        const clamped = ((Math.floor(p.frameOverride) % total) + total) % total;
        if (clamped !== frameRef.current || visualDirty) {
          frameRef.current = clamped;
          lastVisualSigRef.current = visualSig;
          drawActiveRef.current(clamped);
        }
        lastTickRef.current = now;
        scheduleNext(220);
        return;
      }

      if (!p.playing || rangeLen <= 1 || completedRef.current) {
        if (visualDirty) {
          lastVisualSigRef.current = visualSig;
          drawActiveRef.current(frameRef.current);
        }
        lastTickRef.current = now;
        scheduleNext(250);
        return;
      }

      const effectiveFps = Math.max(0.5, (activeClip.fps || 12) * Math.max(0.1, p.speed || 1));
      const intervalMs = 1000 / effectiveFps;

      // Cap elapsed to avoid multi-frame jumps after background tab throttle
      const rawElapsed = Math.max(0, now - lastTickRef.current);
      const elapsed = Math.min(rawElapsed, intervalMs * 3);
      if (elapsed >= intervalMs) {
        const advance = Math.max(1, Math.floor(elapsed / intervalMs));
        lastTickRef.current = now - (elapsed % intervalMs);

        const isOneShot = p.oneShot || activeClip.loop === false;
        if (isOneShot) {
          const nextIdx = Math.max(rangeStart, frameRef.current) + advance;
          if (nextIdx >= rangeEnd) {
            frameRef.current = rangeEnd;
            lastVisualSigRef.current = visualSig;
            drawActiveRef.current(frameRef.current);
            if (!completedRef.current) {
              completedRef.current = true;
              onCompleteRef.current?.();
            }
            scheduleNext(250);
            return;
          }
          frameRef.current = nextIdx;
        } else if (activeClip.pingPong && rangeLen > 1) {
          let cur = frameRef.current;
          if (cur < rangeStart || cur > rangeEnd) {
            cur = rangeStart;
            pingPongDirRef.current = 1;
          }
          for (let stepIdx = 0; stepIdx < advance; stepIdx += 1) {
            cur += pingPongDirRef.current;
            if (cur >= rangeEnd) {
              cur = rangeEnd;
              pingPongDirRef.current = -1;
            } else if (cur <= rangeStart) {
              cur = rangeStart;
              pingPongDirRef.current = 1;
            }
          }
          frameRef.current = cur;
        } else {
          const rel = frameRef.current < rangeStart || frameRef.current > rangeEnd
            ? 0
            : frameRef.current - rangeStart;
          frameRef.current = rangeStart + ((rel + advance) % rangeLen);
        }

        lastVisualSigRef.current = visualSig;
        drawActiveRef.current(frameRef.current);
      } else if (visualDirty) {
        lastVisualSigRef.current = visualSig;
        drawActiveRef.current(frameRef.current);
      }

      const remaining = Math.max(16, Math.round(intervalMs - (now - lastTickRef.current)));
      scheduleNext(Math.min(remaining, 120));
    };

    rafId = window.requestAnimationFrame(step);
    return () => {
      cancelled = true;
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
      }
      if (timerId !== null) {
        window.clearTimeout(timerId);
      }
    };
  }, []);

  // Zero-Flicker Double-Buffer Swap whenever src / clip / restartToken / oneShot changes
  useEffect(() => {
    const restartChanged = restartToken !== prevRestartTokenRef.current;
    const oneShotChanged = oneShot !== prevOneShotRef.current;
    prevRestartTokenRef.current = restartToken;
    prevOneShotRef.current = oneShot;

    if (!src) {
      swapRequestIdRef.current += 1;
      activeRenderRef.current = null;
      lastVisualSigRef.current = '';
      const canvas = canvasRef.current;
      const ctx = canvas?.getContext('2d');
      if (canvas && ctx) {
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.clearRect(0, 0, canvas.width, canvas.height);
      }
      return;
    }

    const currentActive = activeRenderRef.current;
    const clipStart = Math.max(0, Math.round(clip.startFrame ?? 0));
    if (currentActive && currentActive.src === src) {
      // Same sprite sheet — keep playing smoothly; only restart frame if restartToken or oneShot changed
      currentActive.clip = clip;
      if (restartChanged || oneShotChanged) {
        frameRef.current = clipStart;
        pingPongDirRef.current = 1;
        completedRef.current = false;
        lastTickRef.current = performance.now();
        lastVisualSigRef.current = '';
        drawActiveRef.current(clipStart);
      }
      return;
    }

    const reqId = ++swapRequestIdRef.current;
    const cached = cacheGet(src);

    if (cached) {
      // Already decoded & baked in memory -> atomic 0ms swap and immediate startFrame draw on the same tick!
      activeRenderRef.current = { src, sheet: cached, clip };
      completedRef.current = false;
      lastTickRef.current = performance.now();
      lastVisualSigRef.current = '';
      const initialFrame =
        typeof propsRef.current.frameOverride === 'number' &&
        Number.isFinite(propsRef.current.frameOverride)
          ? propsRef.current.frameOverride
          : clipStart;
      frameRef.current = initialFrame;
      pingPongDirRef.current = 1;
      drawActiveRef.current(initialFrame);
      return;
    }

    // NOT decoded yet: keep smoothly rendering the PREVIOUS clip on the canvas until decode finishes!
    void loadSpriteImageAsync(src).then((loadedSheet) => {
      if (!loadedSheet || swapRequestIdRef.current !== reqId) return;
      const latestClip = propsRef.current.src === src ? propsRef.current.clip : clip;
      const latestStart = Math.max(0, Math.round(latestClip.startFrame ?? 0));
      activeRenderRef.current = { src, sheet: loadedSheet, clip: latestClip };
      completedRef.current = false;
      lastTickRef.current = performance.now();
      lastVisualSigRef.current = '';
      const initialFrame =
        typeof propsRef.current.frameOverride === 'number' &&
        Number.isFinite(propsRef.current.frameOverride)
          ? propsRef.current.frameOverride
          : latestStart;
      frameRef.current = initialFrame;
      pingPongDirRef.current = 1;
      drawActiveRef.current(initialFrame);
    });
  }, [src, clip, restartToken, oneShot]);

  // Resize canvas ONLY when width/height actually change, and redraw immediately so resize never flashes blank
  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = typeof window !== 'undefined' ? Math.min(window.devicePixelRatio || 1, 2) : 1;
    const targetPxW = Math.max(1, Math.round(Math.max(1, width) * dpr));
    const targetPxH = Math.max(1, Math.round(Math.max(1, height) * dpr));
    if (canvas.width !== targetPxW || canvas.height !== targetPxH) {
      canvas.width = targetPxW;
      canvas.height = targetPxH;
      lastVisualSigRef.current = '';
      if (activeRenderRef.current) {
        drawActiveRef.current(frameRef.current);
      }
    }
  }, [width, height]);

  return (
    <canvas
      ref={canvasRef}
      className={`sprite-sheet-canvas ${className}`.trim()}
      style={{
        width: `${width}px`,
        height: `${height}px`,
        display: 'block',
        ...style,
      }}
    />
  );
});
