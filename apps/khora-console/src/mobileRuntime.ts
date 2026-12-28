import { AI_GIRLS_AVATAR_PRESETS, isBuiltInAvatarPreset } from './avatarPresets';

const LS_MOBILE_HD_SPRITES = 'khora_mobile_hd_sprites_v1';

/**
 * Returns true on mobile / iOS WebKit browsers (iPhone Safari, Chrome/CriOS/WKWebView,
 * iPadOS, Android Mobile) where syncing & decoding multiple 5K (5120x5400, ~110MB RGBA each)
 * sprite sheets triggers OS Jetsam OOM kills and repeated page reload failures.
 *
 * Users on high-RAM tablets can opt into full 5K sprite sheets via
 * `localStorage.setItem('khora_mobile_hd_sprites_v1', '1')`.
 */
export function isLowMemoryMobileBrowser(): boolean {
  if (typeof window === 'undefined' || typeof navigator === 'undefined') {
    return false;
  }
  try {
    if (window.localStorage.getItem(LS_MOBILE_HD_SPRITES) === '1') {
      return false;
    }
  } catch {
    // ignore storage access errors
  }

  const ua = navigator.userAgent || '';
  if (/iPhone|iPad|iPod|Android|Mobile|CriOS|FxiOS|EdgiOS|HarmonyOS|OHOS/i.test(ua)) {
    return true;
  }

  // iPadOS 13+ reports Macintosh in UA while exposing multi-touch
  const platform = (navigator as Navigator & { platform?: string }).platform || '';
  if (platform === 'MacIntel' && (navigator.maxTouchPoints ?? 0) > 1) {
    return true;
  }

  try {
    if (window.innerWidth <= 820 && window.matchMedia?.('(pointer: coarse)').matches) {
      return true;
    }
  } catch {
    // ignore matchMedia errors
  }

  return false;
}

const KNOWN_PRESET_IDS = AI_GIRLS_AVATAR_PRESETS.map((p) => p.id);

/**
 * When heavy 5K sprite packs are bypassed on mobile browsers, map a sprite-pack binding
 * (e.g. `sp_aigengtu_gemini`) or node id (`n_gemini`, `n_mac_codex`) back to its lightweight
 * built-in 512x512 3-pose animated AI-girl preset so characters remain lively at ~1MB/actor.
 */
export function inferBuiltInPresetIdForFallback(
  presetId?: string | null,
  spritePackId?: string | null,
  nodeId?: string | null,
): string | null {
  if (presetId && isBuiltInAvatarPreset(presetId)) {
    return presetId.trim();
  }

  const candidates = [spritePackId, nodeId]
    .filter((v): v is string => typeof v === 'string' && v.trim().length > 0)
    .map((v) => v.trim().toLowerCase());

  for (const raw of candidates) {
    const stripped = raw.replace(/^sp_aigengtu_/, '');
    if (isBuiltInAvatarPreset(stripped)) {
      return stripped;
    }
    for (const id of KNOWN_PRESET_IDS) {
      if (raw.includes(id)) {
        return id;
      }
    }
    if (raw.includes('codex') || raw.includes('openai')) {
      return 'gpt';
    }
  }

  return null;
}
