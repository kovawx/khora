// Frontend-Only Optional Q-Version Chibi Avatar Preset Registry
// Strictly optional ("不强制"): never touches Rust `crates/` or core protocol codes.
// Persisted via Khora's generic `/v1/ext/ui.avatars/default` (Live) or `localStorage` (Demo).

export const AVATAR_BINDINGS_EXT_NAMESPACE = 'ui.avatars';
export const AVATAR_BINDINGS_EXT_KEY = 'default';
export const AVATAR_BINDINGS_LOCAL_STORAGE_KEY = 'khora_avatar_bindings_v1';

export const AVATAR_SERIES_TAG = '2头身 Q版三姿态' as const;

export type AvatarSpriteView = 'front' | 'side' | 'back' | 'action';

export function getAvatarSpriteViewUrl(presetId: string, view: AvatarSpriteView = 'front'): string {
  return `/avatars/ai-girls/${presetId}/${view}.png`;
}

export interface AvatarPreset {
  id: string;
  name: string;
  subtitle: string;
  accent: string;
  monogram: string;
  imageUrl: string;
  seriesTag: typeof AVATAR_SERIES_TAG;
  styleNote: string;
  attribution: 'Ref: shuaizenge/ai-girls';
}

export interface AvatarBinding {
  avatar_preset_id?: string; // preset id | 'none' | 'custom' | 'sprite_pack' | 'model_3d'
  custom_avatar_url?: string;
  sprite_pack_id?: string | null;
  model_3d_id?: string | null;
  display_name?: string;
}

export type AvatarBindingsMap = Record<string, AvatarBinding>;

const ATTRIBUTION = 'Ref: shuaizenge/ai-girls' as const;

export const AI_GIRLS_AVATAR_PRESETS: AvatarPreset[] = [
  {
    id: 'deepseek',
    name: 'DeepSeek · 鲸鱼娘',
    subtitle: '深度推理 · 蓝鲸学者',
    accent: '#0284C7',
    monogram: 'DS',
    imageUrl: '/avatars/ai-girls/deepseek/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 蓝鲸鳍耳与海蓝发箍',
    attribution: ATTRIBUTION,
  },
  {
    id: 'gpt',
    name: 'GPT / Codex',
    subtitle: 'OpenAI · 统筹与工程执行',
    accent: '#059669',
    monogram: 'GP',
    imageUrl: '/avatars/ai-girls/gpt/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '官方桌宠立像 · 珠光白龙角与白裙（联动 35 动作包）',
    attribution: ATTRIBUTION,
  },
  {
    id: 'claude',
    name: 'Claude',
    subtitle: '安全审计 · 暖橙守门',
    accent: '#D97706',
    monogram: 'CL',
    imageUrl: '/avatars/ai-girls/claude/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '官方桌宠立像 · 向日葵发饰与暖陶书灵装（联动 35 动作包）',
    attribution: ATTRIBUTION,
  },
  {
    id: 'gemini',
    name: 'Gemini',
    subtitle: '多模态双子 · 星辉研究',
    accent: '#3B82F6',
    monogram: 'GM',
    imageUrl: '/avatars/ai-girls/gemini/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '官方桌宠立像 · 粉金异瞳猫耳与星辉紫裙（联动 35 动作包）',
    attribution: ATTRIBUTION,
  },
  {
    id: 'grok',
    name: 'Grok',
    subtitle: '先锋直觉 · 暗银探索',
    accent: '#64748B',
    monogram: 'GK',
    imageUrl: '/avatars/ai-girls/grok/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 未来黑墨镜与斜杠机能夹克',
    attribution: ATTRIBUTION,
  },
  {
    id: 'kimi',
    name: 'Kimi',
    subtitle: '长文检索 · 月光旅者',
    accent: '#0EA5E9',
    monogram: 'KM',
    imageUrl: '/avatars/ai-girls/kimi/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 弯月发夹与午夜星尘斗篷',
    attribution: ATTRIBUTION,
  },
  {
    id: 'glm',
    name: '智谱 GLM',
    subtitle: '逻辑推演 · 靛蓝智谱',
    accent: '#4F46E5',
    monogram: 'GL',
    imageUrl: '/avatars/ai-girls/glm/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 蔚蓝双丸子头与青光六边形核心',
    attribution: ATTRIBUTION,
  },
  {
    id: 'qwen',
    name: '千问 Qwen',
    subtitle: '多语通识 · 紫韵千问',
    accent: '#7C3AED',
    monogram: 'QW',
    imageUrl: '/avatars/ai-girls/qwen/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 皇室蓝贝雷帽与立领紫青长衫',
    attribution: ATTRIBUTION,
  },
  {
    id: 'minimax',
    name: 'MiniMax',
    subtitle: '创意交互 · 霓虹珊瑚',
    accent: '#E11D48',
    monogram: 'MM',
    imageUrl: '/avatars/ai-girls/minimax/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 声波纹报童帽与奶油风衣',
    attribution: ATTRIBUTION,
  },
  {
    id: 'seed',
    name: 'Seedance',
    subtitle: '灵动生成 · 碧玉新芽',
    accent: '#10B981',
    monogram: 'SD',
    imageUrl: '/avatars/ai-girls/seed/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 紫青渐变侧马尾与未来舞台背心',
    attribution: ATTRIBUTION,
  },
  {
    id: 'llama',
    name: 'Llama',
    subtitle: '开源基石 · 蔚蓝羊驼',
    accent: '#2563EB',
    monogram: 'LM',
    imageUrl: '/avatars/ai-girls/llama/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 软萌羊驼长耳与无穷符号卫衣',
    attribution: ATTRIBUTION,
  },
  {
    id: 'mistral',
    name: 'Mistral',
    subtitle: '疾风轻骑 · 烈阳飓风',
    accent: '#EA580C',
    monogram: 'MS',
    imageUrl: '/avatars/ai-girls/mistral/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 暖阳条纹法式贝雷帽与针织毛衣',
    attribution: ATTRIBUTION,
  },
  {
    id: 'hunyuan',
    name: '混元 Hunyuan',
    subtitle: '全栈融合 · 玄青太极',
    accent: '#0891B2',
    monogram: 'HY',
    imageUrl: '/avatars/ai-girls/hunyuan/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 绯红围巾金玉簪与太极汉服披风',
    attribution: ATTRIBUTION,
  },
  {
    id: 'mimo',
    name: 'MiMo 小米',
    subtitle: '极客效率 · 活力橙光',
    accent: '#F97316',
    monogram: 'MI',
    imageUrl: '/avatars/ai-girls/mimo/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 银白双马尾与活力橙兔耳连帽衫',
    attribution: ATTRIBUTION,
  },
  {
    id: 'doubao',
    name: '豆包 Doubao',
    subtitle: '亲和助手 · 甜蓝豆包',
    accent: '#38BDF8',
    monogram: 'DB',
    imageUrl: '/avatars/ai-girls/doubao/front.png',
    seriesTag: AVATAR_SERIES_TAG,
    styleNote: '2头身三视图 · 栗棕波波头与学院针织天蓝百褶裙',
    attribution: ATTRIBUTION,
  },
];

const PRESET_BY_ID = new Map<string, AvatarPreset>(
  AI_GIRLS_AVATAR_PRESETS.map((p) => [p.id, p]),
);

export function getAvatarPresetById(id: string | undefined | null): AvatarPreset | null {
  if (!id) return null;
  return PRESET_BY_ID.get(id.trim()) ?? null;
}

/**
 * Returns true when `presetId` matches one of the 15 built-in 2.5D Matte-Vinyl
 * Blind-Box figurine presets (rendered via `<VinylChibiAvatar />` instead of `<img>`).
 */
export function isBuiltInAvatarPreset(presetId?: string | null): boolean {
  if (!presetId) return false;
  return PRESET_BY_ID.has(presetId.trim());
}

/**
 * Resolve optional avatar image URL for a workstation or node.
 * STRICTLY OPTIONAL ("不强制"):
 * - `'none'` -> returns `null` (pure minimalist hardware workstation, NO character)
 * - non-empty `custom_avatar_url` -> returns that custom URL / Data URL
 * - valid `avatar_preset_id` -> returns `/avatars/ai-girls/${id}.png`
 * - falls back to `nodeBindings[nodeId]` if component `custom_props` has no explicit choice
 * - otherwise returns `null`
 */
export function resolveAvatarUrl(
  customProps?: Record<string, unknown> | null,
  nodeBindings?: AvatarBindingsMap | null,
  nodeId?: string | null,
): string | null {
  const propPresetId =
    typeof customProps?.avatar_preset_id === 'string'
      ? customProps.avatar_preset_id.trim()
      : undefined;
  const propCustomUrl =
    typeof customProps?.custom_avatar_url === 'string'
      ? customProps.custom_avatar_url.trim()
      : undefined;

  if (propPresetId === 'none' || propPresetId === 'model_3d') {
    return null;
  }
  if (propCustomUrl) {
    return propCustomUrl;
  }
  if (propPresetId) {
    const preset = PRESET_BY_ID.get(propPresetId);
    if (preset) return preset.imageUrl;
  }

  if (nodeId && nodeBindings) {
    const binding = nodeBindings[nodeId];
    if (binding) {
      if (binding.avatar_preset_id === 'none' || binding.avatar_preset_id === 'model_3d') {
        return null;
      }
      if (binding.model_3d_id?.trim()) return null;
      if (binding.custom_avatar_url?.trim()) return binding.custom_avatar_url.trim();
      if (binding.avatar_preset_id) {
        const preset = PRESET_BY_ID.get(binding.avatar_preset_id);
        if (preset) return preset.imageUrl;
      }
    }
  }

  return null;
}

export interface ResolvedAvatarSelection {
  presetId: string; // 'none' | 'custom' | 'sprite_pack' | 'model_3d' | preset.id
  customUrl: string;
  spritePackId: string | null;
  model3dId: string | null;
  resolvedUrl: string | null;
  preset: AvatarPreset | null;
  /** True when bound to one of the 15 unified 2.5D Matte-Vinyl built-in presets */
  isBuiltIn: boolean;
}

export function resolveAvatarSelection(
  customProps?: Record<string, unknown> | null,
  nodeBindings?: AvatarBindingsMap | null,
  nodeId?: string | null,
): ResolvedAvatarSelection {
  // Live multi-device synced `ui.avatars/default` bindings take precedence over stale floorplan `custom_props`
  if (nodeId && nodeBindings) {
    const binding = nodeBindings[nodeId];
    if (binding) {
      const bindModel3dId =
        typeof binding.model_3d_id === 'string' && binding.model_3d_id.trim()
          ? binding.model_3d_id.trim()
          : undefined;
      const bindSpritePackId =
        typeof binding.sprite_pack_id === 'string' && binding.sprite_pack_id.trim()
          ? binding.sprite_pack_id.trim()
          : undefined;
      if (binding.avatar_preset_id === 'none' && !bindModel3dId && !bindSpritePackId) {
        return {
          presetId: 'none',
          customUrl: '',
          spritePackId: null,
          model3dId: null,
          resolvedUrl: null,
          preset: null,
          isBuiltIn: false,
        };
      }
      if (bindModel3dId && binding.avatar_preset_id !== 'sprite_pack') {
        return {
          presetId: 'model_3d',
          customUrl: '',
          spritePackId: null,
          model3dId: bindModel3dId,
          resolvedUrl: null,
          preset: null,
          isBuiltIn: false,
        };
      }
      if (bindSpritePackId) {
        return {
          presetId: 'sprite_pack',
          customUrl: '',
          spritePackId: bindSpritePackId,
          model3dId: null,
          resolvedUrl: null,
          preset: null,
          isBuiltIn: false,
        };
      }
      if (binding.custom_avatar_url?.trim()) {
        const url = binding.custom_avatar_url.trim();
        return {
          presetId: 'custom',
          customUrl: url,
          spritePackId: null,
          model3dId: null,
          resolvedUrl: url,
          preset: null,
          isBuiltIn: false,
        };
      }
      if (binding.avatar_preset_id) {
        const preset = PRESET_BY_ID.get(binding.avatar_preset_id);
        if (preset) {
          return {
            presetId: preset.id,
            customUrl: '',
            spritePackId: null,
            model3dId: null,
            resolvedUrl: preset.imageUrl,
            preset,
            isBuiltIn: true,
          };
        }
      }
    }
  }

  const propPresetId =
    typeof customProps?.avatar_preset_id === 'string'
      ? customProps.avatar_preset_id.trim()
      : undefined;
  const propCustomUrl =
    typeof customProps?.custom_avatar_url === 'string'
      ? customProps.custom_avatar_url.trim()
      : undefined;
  const propSpritePackId =
    typeof customProps?.sprite_pack_id === 'string' && customProps.sprite_pack_id.trim()
      ? customProps.sprite_pack_id.trim()
      : undefined;
  const propModel3dId =
    typeof customProps?.model_3d_id === 'string' && customProps.model_3d_id.trim()
      ? customProps.model_3d_id.trim()
      : undefined;

  if (propPresetId === 'none' && !propModel3dId && !propSpritePackId) {
    return {
      presetId: 'none',
      customUrl: '',
      spritePackId: null,
      model3dId: null,
      resolvedUrl: null,
      preset: null,
      isBuiltIn: false,
    };
  }
  if (propModel3dId && propPresetId !== 'sprite_pack') {
    return {
      presetId: 'model_3d',
      customUrl: '',
      spritePackId: null,
      model3dId: propModel3dId,
      resolvedUrl: null,
      preset: null,
      isBuiltIn: false,
    };
  }
  if (propSpritePackId) {
    return {
      presetId: 'sprite_pack',
      customUrl: '',
      spritePackId: propSpritePackId,
      model3dId: null,
      resolvedUrl: null,
      preset: null,
      isBuiltIn: false,
    };
  }
  if (propCustomUrl) {
    return {
      presetId: 'custom',
      customUrl: propCustomUrl,
      spritePackId: null,
      model3dId: null,
      resolvedUrl: propCustomUrl,
      preset: null,
      isBuiltIn: false,
    };
  }
  if (propPresetId) {
    const preset = PRESET_BY_ID.get(propPresetId);
    if (preset) {
      return {
        presetId: preset.id,
        customUrl: '',
        spritePackId: null,
        model3dId: null,
        resolvedUrl: preset.imageUrl,
        preset,
        isBuiltIn: true,
      };
    }
  }

  return {
    presetId: 'none',
    customUrl: '',
    spritePackId: null,
    model3dId: null,
    resolvedUrl: null,
    preset: null,
    isBuiltIn: false,
  };
}

/**
 * Default optional bindings for the 4 demo nodes:
 * - `n_deepseek`, `n_gpt` (GPT / Codex), `n_claude` pre-bound to their Q-version 3-view presets
 * - `n_gemini` explicitly `'none'` so users see both bound chibi workstations
 *   and a clean unbound pure-hardware workstation side by side.
 */
export function createDefaultAvatarBindings(): AvatarBindingsMap {
  return {
    n_deepseek: { avatar_preset_id: 'deepseek' },
    n_gpt: { avatar_preset_id: 'gpt' },
    n_claude: { avatar_preset_id: 'claude' },
    n_gemini: { avatar_preset_id: 'none' },
  };
}

export function normalizeAvatarBindings(raw: unknown): AvatarBindingsMap | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const out: AvatarBindingsMap = {};
  for (const [nodeId, val] of Object.entries(raw as Record<string, unknown>)) {
    if (!nodeId || !val || typeof val !== 'object' || Array.isArray(val)) continue;
    const rec = val as Record<string, unknown>;
    const binding: AvatarBinding = {};
    if (typeof rec.avatar_preset_id === 'string' && rec.avatar_preset_id.trim()) {
      binding.avatar_preset_id = rec.avatar_preset_id.trim();
    }
    if (typeof rec.custom_avatar_url === 'string' && rec.custom_avatar_url.trim()) {
      binding.custom_avatar_url = rec.custom_avatar_url.trim();
    }
    if (typeof rec.sprite_pack_id === 'string' && rec.sprite_pack_id.trim()) {
      binding.sprite_pack_id = rec.sprite_pack_id.trim();
    }
    if (typeof rec.model_3d_id === 'string' && rec.model_3d_id.trim()) {
      binding.model_3d_id = rec.model_3d_id.trim();
    }
    if (typeof rec.display_name === 'string' && rec.display_name.trim()) {
      binding.display_name = rec.display_name.trim();
    }
    out[nodeId] = binding;
  }
  return out;
}

export function loadLocalAvatarBindings(): AvatarBindingsMap {
  try {
    const raw = localStorage.getItem(AVATAR_BINDINGS_LOCAL_STORAGE_KEY);
    if (!raw) return createDefaultAvatarBindings();
    const parsed: unknown = JSON.parse(raw);
    const normalized = normalizeAvatarBindings(parsed);
    return normalized ?? createDefaultAvatarBindings();
  } catch {
    return createDefaultAvatarBindings();
  }
}

export function saveLocalAvatarBindings(bindings: AvatarBindingsMap): void {
  try {
    localStorage.setItem(AVATAR_BINDINGS_LOCAL_STORAGE_KEY, JSON.stringify(bindings));
  } catch {
    // ignore storage quota errors
  }
}

/**
 * Resize an uploaded local image file to a compact transparent PNG Data URL
 * suitable for localStorage and `/v1/ext/ui.avatars/default`.
 */
export function resizeImageFileToDataUrl(file: File, maxSize = 256): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error('读取图片文件失败'));
    reader.onload = () => {
      const src = typeof reader.result === 'string' ? reader.result : '';
      if (!src) {
        reject(new Error('图片内容为空'));
        return;
      }
      const img = new Image();
      img.onerror = () => reject(new Error('无法解码图片格式'));
      img.onload = () => {
        const w = img.naturalWidth || maxSize;
        const h = img.naturalHeight || maxSize;
        const scale = Math.min(1, maxSize / Math.max(w, h));
        const targetW = Math.max(1, Math.round(w * scale));
        const targetH = Math.max(1, Math.round(h * scale));
        const canvas = document.createElement('canvas');
        canvas.width = targetW;
        canvas.height = targetH;
        const ctx = canvas.getContext('2d');
        if (!ctx) {
          resolve(src);
          return;
        }
        ctx.clearRect(0, 0, targetW, targetH);
        ctx.drawImage(img, 0, 0, targetW, targetH);
        try {
          resolve(canvas.toDataURL('image/png'));
        } catch {
          resolve(src);
        }
      };
      img.src = src;
    };
    reader.readAsDataURL(file);
  });
}
