import { useId } from 'react';

export type ChibiPose = 'idle' | 'working' | 'walking' | 'sleeping' | 'blocked' | 'exhausted';

export interface VinylChibiAvatarProps {
  presetId: string;
  pose?: ChibiPose;
  facing?: 'left' | 'right';
  size?: number;
  showBase?: boolean;
  className?: string;
  /** Unique prefix for SVG <defs> gradient IDs so multiple instances never clash */
  uid?: string;
  /** If true, renders inner <g> only (without outer <svg>) for embedding directly inside a parent SVG floorplan */
  asSvgGroup?: boolean;
}

type BuiltInPresetId =
  | 'deepseek'
  | 'gpt'
  | 'claude'
  | 'gemini'
  | 'grok'
  | 'kimi'
  | 'glm'
  | 'qwen'
  | 'minimax'
  | 'seed'
  | 'llama'
  | 'mistral'
  | 'hunyuan'
  | 'mimo'
  | 'doubao';

interface CharacterPalette {
  hairTop: string;
  hairMid?: string;
  hairBot: string;
  hairBackTop: string;
  hairBackBot: string;
  hairHighlight: string;
  hairHighlightOpacity: number;
  eyeLeft: string;
  eyeRight: string;
  outfitTop: string;
  outfitBot: string;
  sleeveTop: string;
  sleeveBot: string;
  cuffColor: string;
  shoeColor: string;
  shoeAccent: string;
  sockColor: string;
  baseTint: string;
  hideEars?: boolean;
}

interface SvgIds {
  skin: string;
  hair: string;
  hairBack: string;
  outfit: string;
  sleeve: string;
  shadow: string;
  baseTop: string;
  baseRim: string;
  extraA: string;
}

const STROKE = '#2B3445';
const SW = 2.6;
const SW_FINE = 2.0;

const PALETTES: Record<BuiltInPresetId, CharacterPalette> = {
  deepseek: {
    hairTop: '#60A5FA',
    hairMid: '#3B82F6',
    hairBot: '#1D4ED8',
    hairBackTop: '#2563EB',
    hairBackBot: '#1E3A8A',
    hairHighlight: '#E0F2FE',
    hairHighlightOpacity: 0.44,
    eyeLeft: '#1D4ED8',
    eyeRight: '#1D4ED8',
    outfitTop: '#1E40AF',
    outfitBot: '#172554',
    sleeveTop: '#2563EB',
    sleeveBot: '#1E3A8A',
    cuffColor: '#FFFFFF',
    shoeColor: '#1E3A8A',
    shoeAccent: '#FFFFFF',
    sockColor: '#FFFFFF',
    baseTint: '#38BDF8',
  },
  gpt: {
    hairTop: '#FFFFFF',
    hairMid: '#F8FAFC',
    hairBot: '#CBD5E1',
    hairBackTop: '#E2E8F0',
    hairBackBot: '#94A3B8',
    hairHighlight: '#FFFFFF',
    hairHighlightOpacity: 0.52,
    eyeLeft: '#8B5CF6',
    eyeRight: '#8B5CF6',
    outfitTop: '#FFFFFF',
    outfitBot: '#E2E8F0',
    sleeveTop: '#F8FAFC',
    sleeveBot: '#CBD5E1',
    cuffColor: '#10B981',
    shoeColor: '#F8FAFC',
    shoeAccent: '#10B981',
    sockColor: '#ECFDF5',
    baseTint: '#10B981',
  },
  claude: {
    hairTop: '#FB923C',
    hairMid: '#EA580C',
    hairBot: '#C2410C',
    hairBackTop: '#C2410C',
    hairBackBot: '#7C2D12',
    hairHighlight: '#FFEDD5',
    hairHighlightOpacity: 0.42,
    eyeLeft: '#D97706',
    eyeRight: '#D97706',
    outfitTop: '#FEF7ED',
    outfitBot: '#FDE6C4',
    sleeveTop: '#EA580C',
    sleeveBot: '#9A3412',
    cuffColor: '#FEF3C7',
    shoeColor: '#78350F',
    shoeAccent: '#FDE68A',
    sockColor: '#FEF7ED',
    baseTint: '#EA580C',
  },
  gemini: {
    hairTop: '#6366F1',
    hairMid: '#7C3AED',
    hairBot: '#9333EA',
    hairBackTop: '#4F46E5',
    hairBackBot: '#581C87',
    hairHighlight: '#E0E7FF',
    hairHighlightOpacity: 0.44,
    eyeLeft: '#EC4899',
    eyeRight: '#F59E0B',
    outfitTop: '#312E81',
    outfitBot: '#1E1B4B',
    sleeveTop: '#4338CA',
    sleeveBot: '#312E81',
    cuffColor: '#A78BFA',
    shoeColor: '#1E1B4B',
    shoeAccent: '#C084FC',
    sockColor: '#EDE9FE',
    baseTint: '#8B5CF6',
  },
  grok: {
    hairTop: '#334155',
    hairMid: '#1E293B',
    hairBot: '#64748B',
    hairBackTop: '#1E293B',
    hairBackBot: '#0F172A',
    hairHighlight: '#E2E8F0',
    hairHighlightOpacity: 0.42,
    eyeLeft: '#64748B',
    eyeRight: '#64748B',
    outfitTop: '#334155',
    outfitBot: '#0F172A',
    sleeveTop: '#475569',
    sleeveBot: '#1E293B',
    cuffColor: '#E2E8F0',
    shoeColor: '#0F172A',
    shoeAccent: '#CBD5E1',
    sockColor: '#94A3B8',
    baseTint: '#64748B',
  },
  kimi: {
    hairTop: '#2563EB',
    hairMid: '#1E3A8A',
    hairBot: '#0F172A',
    hairBackTop: '#172554',
    hairBackBot: '#0B1120',
    hairHighlight: '#BAE6FD',
    hairHighlightOpacity: 0.42,
    eyeLeft: '#3B82F6',
    eyeRight: '#3B82F6',
    outfitTop: '#1E3A8A',
    outfitBot: '#0F172A',
    sleeveTop: '#1E3A8A',
    sleeveBot: '#0F172A',
    cuffColor: '#FEF3C7',
    shoeColor: '#0F172A',
    shoeAccent: '#FDE68A',
    sockColor: '#E0F2FE',
    baseTint: '#0EA5E9',
  },
  glm: {
    hairTop: '#38BDF8',
    hairMid: '#0284C7',
    hairBot: '#0369A1',
    hairBackTop: '#0369A1',
    hairBackBot: '#075985',
    hairHighlight: '#E0F2FE',
    hairHighlightOpacity: 0.46,
    eyeLeft: '#0EA5E9',
    eyeRight: '#0EA5E9',
    outfitTop: '#FFFFFF',
    outfitBot: '#E2E8F0',
    sleeveTop: '#F8FAFC',
    sleeveBot: '#CBD5E1',
    cuffColor: '#0284C7',
    shoeColor: '#F8FAFC',
    shoeAccent: '#0284C7',
    sockColor: '#E0F2FE',
    baseTint: '#0284C7',
  },
  qwen: {
    hairTop: '#A5B4FC',
    hairMid: '#818CF8',
    hairBot: '#6366F1',
    hairBackTop: '#6366F1',
    hairBackBot: '#4338CA',
    hairHighlight: '#EEF2FF',
    hairHighlightOpacity: 0.45,
    eyeLeft: '#6366F1',
    eyeRight: '#6366F1',
    outfitTop: '#4F46E5',
    outfitBot: '#312E81',
    sleeveTop: '#6366F1',
    sleeveBot: '#3730A3',
    cuffColor: '#FFFFFF',
    shoeColor: '#312E81',
    shoeAccent: '#FFFFFF',
    sockColor: '#FFFFFF',
    baseTint: '#7C3AED',
  },
  minimax: {
    hairTop: '#FDA4AF',
    hairMid: '#FB7185',
    hairBot: '#F97316',
    hairBackTop: '#F43F5E',
    hairBackBot: '#C2410C',
    hairHighlight: '#FFE4E6',
    hairHighlightOpacity: 0.45,
    eyeLeft: '#F97316',
    eyeRight: '#F97316',
    outfitTop: '#FFFBEB',
    outfitBot: '#FDE6B8',
    sleeveTop: '#FEF3C7',
    sleeveBot: '#FCD9A5',
    cuffColor: '#FB7185',
    shoeColor: '#9F1239',
    shoeAccent: '#FFFBEB',
    sockColor: '#FFF7ED',
    baseTint: '#F43F5E',
  },
  seed: {
    hairTop: '#C084FC',
    hairMid: '#A855F7',
    hairBot: '#06B6D4',
    hairBackTop: '#7E22CE',
    hairBackBot: '#0891B2',
    hairHighlight: '#F3E8FF',
    hairHighlightOpacity: 0.46,
    eyeLeft: '#9333EA',
    eyeRight: '#9333EA',
    outfitTop: '#FFFFFF',
    outfitBot: '#CFFAFE',
    sleeveTop: '#F8FAFC',
    sleeveBot: '#A5F3FC',
    cuffColor: '#06B6D4',
    shoeColor: '#F8FAFC',
    shoeAccent: '#06B6D4',
    sockColor: '#F5F3FF',
    baseTint: '#06B6D4',
  },
  llama: {
    hairTop: '#FEFCE8',
    hairMid: '#F5F5F4',
    hairBot: '#D6D3D1',
    hairBackTop: '#E7E5E4',
    hairBackBot: '#A8A29E',
    hairHighlight: '#FFFFFF',
    hairHighlightOpacity: 0.48,
    eyeLeft: '#8B5CF6',
    eyeRight: '#8B5CF6',
    outfitTop: '#FEFCE8',
    outfitBot: '#E7E5E4',
    sleeveTop: '#FAF7F0',
    sleeveBot: '#D6D3D1',
    cuffColor: '#3B82F6',
    shoeColor: '#D6D3D1',
    shoeAccent: '#2563EB',
    sockColor: '#FEFCE8',
    baseTint: '#2563EB',
  },
  mistral: {
    hairTop: '#FCD34D',
    hairMid: '#F59E0B',
    hairBot: '#EA580C',
    hairBackTop: '#D97706',
    hairBackBot: '#B45309',
    hairHighlight: '#FEF3C7',
    hairHighlightOpacity: 0.45,
    eyeLeft: '#D97706',
    eyeRight: '#D97706',
    outfitTop: '#FFF7ED',
    outfitBot: '#FED7AA',
    sleeveTop: '#F97316',
    sleeveBot: '#C2410C',
    cuffColor: '#FEF3C7',
    shoeColor: '#9A3412',
    shoeAccent: '#FCD34D',
    sockColor: '#FFF7ED',
    baseTint: '#F59E0B',
  },
  hunyuan: {
    hairTop: '#1E293B',
    hairMid: '#0369A1',
    hairBot: '#7DD3FC',
    hairBackTop: '#0F172A',
    hairBackBot: '#0284C7',
    hairHighlight: '#BAE6FD',
    hairHighlightOpacity: 0.42,
    eyeLeft: '#0891B2',
    eyeRight: '#0891B2',
    outfitTop: '#334155',
    outfitBot: '#1E293B',
    sleeveTop: '#334155',
    sleeveBot: '#0F172A',
    cuffColor: '#F8FAFC',
    shoeColor: '#0F172A',
    shoeAccent: '#7DD3FC',
    sockColor: '#F8FAFC',
    baseTint: '#0891B2',
  },
  mimo: {
    hairTop: '#F8FAFC',
    hairMid: '#F1F5F9',
    hairBot: '#CBD5E1',
    hairBackTop: '#E2E8F0',
    hairBackBot: '#94A3B8',
    hairHighlight: '#FFFFFF',
    hairHighlightOpacity: 0.46,
    eyeLeft: '#F59E0B',
    eyeRight: '#F59E0B',
    outfitTop: '#FF7A1A',
    outfitBot: '#EA580C',
    sleeveTop: '#FF6900',
    sleeveBot: '#C2410C',
    cuffColor: '#FFFFFF',
    shoeColor: '#FFFFFF',
    shoeAccent: '#FF6900',
    sockColor: '#FFFFFF',
    baseTint: '#FF6900',
    hideEars: true,
  },
  doubao: {
    hairTop: '#6D4C3D',
    hairMid: '#573B2D',
    hairBot: '#3E2723',
    hairBackTop: '#4A3125',
    hairBackBot: '#2D1B15',
    hairHighlight: '#FDE8D7',
    hairHighlightOpacity: 0.36,
    eyeLeft: '#573B2D',
    eyeRight: '#573B2D',
    outfitTop: '#334155',
    outfitBot: '#1E293B',
    sleeveTop: '#475569',
    sleeveBot: '#1E293B',
    cuffColor: '#FFFFFF',
    shoeColor: '#4E342E',
    shoeAccent: '#7DD3FC',
    sockColor: '#FFFFFF',
    baseTint: '#38BDF8',
  },
};

function normalizePresetId(raw: string): BuiltInPresetId {
  const key = raw.trim().toLowerCase() as BuiltInPresetId;
  return key in PALETTES ? key : 'deepseek';
}

/* ==================== Back Hair Layer (Behind Head & Shoulders) ==================== */

function renderBackHair(id: BuiltInPresetId, ids: SvgIds) {
  const fill = `url(#${ids.hairBack})`;
  switch (id) {
    case 'glm':
      // Crisp azure twin side-buns + sleek short back bob
      return (
        <g>
          <path
            d="M 27 42 C 25 60 28 74 36 80 L 84 80 C 92 74 95 60 93 42 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Left twin bun */}
          <circle
            cx="24"
            cy="32"
            r="12.5"
            fill={`url(#${ids.hair})`}
            stroke={STROKE}
            strokeWidth={SW}
          />
          <path
            d="M 18 26 A 7 7 0 0 1 26 23"
            fill="none"
            stroke="#E0F2FE"
            strokeWidth="2.6"
            strokeLinecap="round"
            opacity="0.55"
          />
          {/* Right twin bun */}
          <circle
            cx="96"
            cy="32"
            r="12.5"
            fill={`url(#${ids.hair})`}
            stroke={STROKE}
            strokeWidth={SW}
          />
          <path
            d="M 90 25 A 7 7 0 0 1 98 24"
            fill="none"
            stroke="#E0F2FE"
            strokeWidth="2.6"
            strokeLinecap="round"
            opacity="0.42"
          />
        </g>
      );

    case 'seed':
      // Bouncy high side-ponytail on upper right + glossy cyan ring hair-tie
      return (
        <g>
          <path
            d="M 26 44 C 24 62 28 76 36 82 L 84 82 C 92 76 96 62 94 44 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* High bouncy side ponytail */}
          <path
            d="M 86 28 C 102 22 114 35 112 56 C 110 69 102 78 94 79 C 98 68 100 57 96 47 C 93 40 88 38 83 37 Z"
            fill={`url(#${ids.hair})`}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path
            d="M 96 32 C 103 34 107 42 106 50"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="2.4"
            strokeLinecap="round"
            opacity="0.45"
          />
          {/* Glossy cyan ring hair-tie */}
          <ellipse
            cx="87.5"
            cy="31"
            rx="5.4"
            ry="6.8"
            transform="rotate(-24 87.5 31)"
            fill="#22D3EE"
            stroke={STROKE}
            strokeWidth={SW_FINE}
          />
          <ellipse
            cx="86.5"
            cy="29.5"
            rx="1.8"
            ry="2.6"
            transform="rotate(-24 86.5 29.5)"
            fill="#FFFFFF"
            opacity="0.65"
          />
        </g>
      );

    case 'mimo':
      // Silver-white cute rounded twin-tails peeking from below hood
      return (
        <g>
          {/* Left twin-tail */}
          <path
            d="M 31 56 C 19 60 13 73 16 86 C 18 93 26 95 31 90 C 34 86 35 76 35 66 Z"
            fill={`url(#${ids.hair})`}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path
            d="M 21 69 C 19 75 20 82 22 86"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="2.3"
            strokeLinecap="round"
            opacity="0.6"
          />
          {/* Right twin-tail */}
          <path
            d="M 89 56 C 101 60 107 73 104 86 C 102 93 94 95 89 90 C 86 86 85 76 85 66 Z"
            fill={`url(#${ids.hair})`}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path
            d="M 99 69 C 101 75 100 82 98 86"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="2.3"
            strokeLinecap="round"
            opacity="0.5"
          />
          {/* Orange hoodie hood shell behind head */}
          <path
            d="M 25 50 C 24 27 39 16 60 16 C 81 16 96 27 95 50 C 95 66 88 78 78 82 L 42 82 C 32 78 25 66 25 50 Z"
            fill={`url(#${ids.outfit})`}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
        </g>
      );

    case 'gpt':
      // Pearl-silver-white airy fluffy long back hair
      return (
        <path
          d="M 25 46 C 21 62 23 80 31 89 C 37 94 46 92 60 92 C 74 92 83 94 89 89 C 97 80 99 62 95 46 C 92 26 78 17 60 17 C 42 17 28 26 25 46 Z"
          fill={fill}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
      );

    case 'kimi':
      // Deep midnight-blue smooth bob with pale-blue inner glow tips
      return (
        <g>
          <path
            d="M 25 46 C 23 64 26 80 34 87 C 41 91 50 90 60 90 C 70 90 79 91 86 87 C 94 80 97 64 95 46 C 93 26 78 17 60 17 C 42 17 27 26 25 46 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Pale-blue inner hair tips */}
          <path
            d="M 31 74 C 32 82 36 86 41 86 C 39 80 39 74 39 69 Z"
            fill="#93C5FD"
            opacity="0.72"
          />
          <path
            d="M 89 74 C 88 82 84 86 79 86 C 81 80 81 74 81 69 Z"
            fill="#93C5FD"
            opacity="0.72"
          />
        </g>
      );

    case 'hunyuan':
      // Serene ink-navy to ice-blue flowing back silhouette
      return (
        <path
          d="M 25 45 C 22 65 25 84 33 93 C 42 96 50 95 60 95 C 70 95 78 96 87 93 C 95 84 98 65 95 45 C 93 25 78 17 60 17 C 42 17 27 25 25 45 Z"
          fill={fill}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
      );

    case 'claude':
      // Warm copper-amber rounded bouncy wavy bob
      return (
        <path
          d="M 25 46 C 21 57 22 69 27 77 C 29 83 35 87 43 86 L 77 86 C 85 87 91 83 93 77 C 98 69 99 57 95 46 C 92 26 78 17 60 17 C 42 17 28 26 25 46 Z"
          fill={fill}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
      );

    case 'grok':
      // Sleek layered short bob with crisp subtle tapered ends
      return (
        <path
          d="M 26 44 C 24 58 26 70 33 77 L 87 77 C 94 70 96 58 94 44 C 92 25 78 17 60 17 C 42 17 28 25 26 44 Z"
          fill={fill}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
      );

    case 'llama':
      // Extra-fluffy cloud-rounded marshmallow hair mass
      return (
        <path
          d="M 24 48 C 20 59 22 73 30 81 C 36 86 45 86 60 86 C 75 86 84 86 90 81 C 98 73 100 59 96 48 C 94 26 79 16 60 16 C 41 16 26 26 24 48 Z"
          fill={fill}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
      );

    default:
      // Clean rounded vinyl bob (deepseek, gemini, qwen, minimax, mistral, doubao)
      return (
        <path
          d="M 25 46 C 23 62 26 77 35 84 C 42 87 50 86 60 86 C 70 86 78 87 85 84 C 94 77 97 62 95 46 C 93 26 78 17 60 17 C 42 17 27 26 25 46 Z"
          fill={fill}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
      );
  }
}

/* ==================== Back Headwear / Sculpted Ears (Behind Bangs) ==================== */

function renderBackHeadwear(id: BuiltInPresetId, ids: SvgIds) {
  switch (id) {
    case 'deepseek':
      // Cute navy-white sculpted whale-fin side ears
      return (
        <g>
          {/* Left whale-fin ear */}
          <path
            d="M 34 28 C 21 24 14 14 19 10 C 24 7 35 13 43 21 Z"
            fill="#1D4ED8"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 33 25 C 25 22 20 16 22 14 C 25 12 31 16 37 21 Z" fill="#FFFFFF" opacity="0.9" />
          {/* Right whale-fin ear */}
          <path
            d="M 86 28 C 99 24 106 14 101 10 C 96 7 85 13 77 21 Z"
            fill="#1D4ED8"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 87 25 C 95 22 100 16 98 14 C 95 12 89 16 83 21 Z" fill="#FFFFFF" opacity="0.9" />
        </g>
      );

    case 'gpt':
      // Two sculpted curved ivory-lavender dragon horns
      return (
        <g>
          {/* Left horn */}
          <path
            d="M 38 24 C 31 18 28 10 34 6 C 36 5 38 8 38 11 C 41 14 44 17 47 21 Z"
            fill={`url(#${ids.extraA})`}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 35 16 L 40 14" stroke="#8B5CF6" strokeWidth="1.6" strokeLinecap="round" opacity="0.55" />
          {/* Right horn */}
          <path
            d="M 82 24 C 89 18 92 10 86 6 C 84 5 82 8 82 11 C 79 14 76 17 73 21 Z"
            fill={`url(#${ids.extraA})`}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 85 16 L 80 14" stroke="#8B5CF6" strokeWidth="1.6" strokeLinecap="round" opacity="0.55" />
        </g>
      );

    case 'gemini':
      // Cute plush violet cat ears with pink inner ears
      return (
        <g>
          {/* Left cat ear */}
          <path
            d="M 33 29 C 28 18 28 9 35 9 C 41 9 47 15 50 22 Z"
            fill="#7C3AED"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 35 25 C 32 18 33 13 36 13 C 39 13 43 17 45 21 Z" fill="#F9A8D4" />
          {/* Right cat ear */}
          <path
            d="M 87 29 C 92 18 92 9 85 9 C 79 9 73 15 70 22 Z"
            fill="#7C3AED"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 85 25 C 88 18 87 13 84 13 C 81 13 77 17 75 21 Z" fill="#F9A8D4" />
        </g>
      );

    case 'llama':
      // Tall cute plush marshmallow-cream llama ears with soft pink insides
      return (
        <g>
          {/* Left llama ear */}
          <path
            d="M 39 24 C 33 14 32 4 38 3 C 44 2 48 11 49 21 Z"
            fill="#FEFCE8"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 41 20 C 37 13 37 7 39.5 7 C 42 7 44.5 12 45.5 19 Z" fill="#FBCFE8" />
          {/* Right llama ear */}
          <path
            d="M 81 24 C 87 14 88 4 82 3 C 76 2 72 11 71 21 Z"
            fill="#FEFCE8"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 79 20 C 83 13 83 7 80.5 7 C 78 7 75.5 12 74.5 19 Z" fill="#FBCFE8" />
        </g>
      );

    case 'mimo':
      // Iconic bright-orange & white Mi bunny-ear hoodie ears
      return (
        <g>
          {/* Left bunny ear */}
          <path
            d="M 38 23 C 30 13 28 3 36 2.5 C 43 2 48 11 50 20 Z"
            fill="#FF6900"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 40 19 C 35 12 34.5 6.5 37.5 6.5 C 40.5 6.5 44 11.5 45.5 18 Z" fill="#FFFFFF" />
          {/* Right bunny ear */}
          <path
            d="M 82 23 C 90 13 92 3 84 2.5 C 77 2 72 11 70 20 Z"
            fill="#FF6900"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          <path d="M 80 19 C 85 12 85.5 6.5 82.5 6.5 C 79.5 6.5 76 11.5 74.5 18 Z" fill="#FFFFFF" />
        </g>
      );

    case 'glm':
      // Glowing cyan halo-clip behind crown
      return (
        <g>
          <ellipse
            cx="60"
            cy="12"
            rx="17"
            ry="4.4"
            fill="none"
            stroke="#22D3EE"
            strokeWidth="3.2"
          />
          <ellipse
            cx="60"
            cy="12"
            rx="17"
            ry="4.4"
            fill="none"
            stroke="#E0F2FE"
            strokeWidth="1.2"
            opacity="0.85"
          />
        </g>
      );

    default:
      return null;
  }
}

/* ==================== Feet & Shoes (y = 111..124) ==================== */

function renderFeet(palette: CharacterPalette) {
  return (
    <g>
      {/* Left leg & shoe */}
      <g className="vinyl-foot-l" style={{ transformOrigin: '49px 112px' }}>
        <rect
          x="45.6"
          y="109.5"
          width="7.2"
          height="9"
          rx="3.4"
          fill={palette.sockColor}
          stroke={STROKE}
          strokeWidth={SW_FINE}
        />
        <path
          d="M 41.2 120.8 C 41.2 116.9 44.5 115.2 49.4 115.2 C 54.2 115.2 56.8 117.1 56.8 120.6 C 56.8 123.3 54.5 124.2 49.1 124.2 C 43.7 124.2 41.2 123.3 41.2 120.8 Z"
          fill={palette.shoeColor}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
        {/* Clean sole trim + matte vinyl toe sheen */}
        <path
          d="M 43.4 122.4 L 54.6 122.4"
          stroke={palette.shoeAccent}
          strokeWidth="1.8"
          strokeLinecap="round"
          opacity="0.9"
        />
        <ellipse cx="46.2" cy="118.2" rx="2.1" ry="1.1" fill="#FFFFFF" opacity="0.48" />
      </g>

      {/* Right leg & shoe */}
      <g className="vinyl-foot-r" style={{ transformOrigin: '71px 112px' }}>
        <rect
          x="67.2"
          y="109.5"
          width="7.2"
          height="9"
          rx="3.4"
          fill={palette.sockColor}
          stroke={STROKE}
          strokeWidth={SW_FINE}
        />
        <path
          d="M 63.2 120.6 C 63.2 117.1 65.8 115.2 70.6 115.2 C 75.5 115.2 78.8 116.9 78.8 120.8 C 78.8 123.3 76.3 124.2 70.9 124.2 C 65.5 124.2 63.2 123.3 63.2 120.6 Z"
          fill={palette.shoeColor}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
        <path
          d="M 65.4 122.4 L 76.6 122.4"
          stroke={palette.shoeAccent}
          strokeWidth="1.8"
          strokeLinecap="round"
          opacity="0.9"
        />
        <ellipse cx="68.2" cy="118.2" rx="2.1" ry="1.1" fill="#FFFFFF" opacity="0.48" />
      </g>
    </g>
  );
}

/* ==================== Plump Stubby Arms ==================== */

function renderArms(palette: CharacterPalette, ids: SvgIds) {
  return (
    <g>
      {/* Left arm */}
      <g className="vinyl-arm-l" style={{ transformOrigin: '44px 85px' }}>
        {/* Porcelain vinyl stubby hand */}
        <circle
          cx="34.8"
          cy="101.2"
          r="4.3"
          fill={`url(#${ids.skin})`}
          stroke={STROKE}
          strokeWidth={SW_FINE}
        />
        {/* Sculpted rounded sleeve */}
        <path
          d="M 45.2 81.2 C 39.2 83.2 33.4 90.4 32.4 96.4 C 32 98.8 34.4 100.6 37.6 99.8 C 41.2 98.9 44.6 93.8 46.2 88.2 Z"
          fill={`url(#${ids.sleeve})`}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
        {/* Clean cuff accent */}
        <path
          d="M 33.4 95.6 C 35 97.4 37.8 97.6 39.6 96.6"
          fill="none"
          stroke={palette.cuffColor}
          strokeWidth="2.4"
          strokeLinecap="round"
        />
        <path
          d="M 39.5 85.8 C 37.2 88.2 35.6 91 35 93.2"
          fill="none"
          stroke="#FFFFFF"
          strokeWidth="1.8"
          strokeLinecap="round"
          opacity="0.32"
        />
      </g>

      {/* Right arm */}
      <g className="vinyl-arm-r" style={{ transformOrigin: '76px 85px' }}>
        <circle
          cx="85.2"
          cy="101.2"
          r="4.3"
          fill={`url(#${ids.skin})`}
          stroke={STROKE}
          strokeWidth={SW_FINE}
        />
        <path
          d="M 74.8 81.2 C 80.8 83.2 86.6 90.4 87.6 96.4 C 88 98.8 85.6 100.6 82.4 99.8 C 78.8 98.9 75.4 93.8 73.8 88.2 Z"
          fill={`url(#${ids.sleeve})`}
          stroke={STROKE}
          strokeWidth={SW}
          strokeLinejoin="round"
        />
        <path
          d="M 86.6 95.6 C 85 97.4 82.2 97.6 80.4 96.6"
          fill="none"
          stroke={palette.cuffColor}
          strokeWidth="2.4"
          strokeLinecap="round"
        />
      </g>
    </g>
  );
}

/* ==================== Outfit / Torso (y = 76..115) ==================== */

const TORSO_PATH =
  'M 46.5 78.2 C 42.6 84.5 38.4 98.2 38.4 107.8 C 38.4 112.8 44.6 114.6 60 114.6 C 75.4 114.6 81.6 112.8 81.6 107.8 C 81.6 98.2 77.4 84.5 73.5 78.2 C 69.8 76.2 50.2 76.2 46.5 78.2 Z';

function renderOutfitDetails(id: BuiltInPresetId) {
  switch (id) {
    case 'deepseek':
      // Navy & white rounded vinyl dress + clean white apron bib + tiny white whale icon
      return (
        <g>
          {/* Crisp white rounded collar + bib */}
          <path
            d="M 48 78.5 L 54 88 L 60 83 L 66 88 L 72 78.5 Z"
            fill="#FFFFFF"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          <path
            d="M 49 109.5 Q 60 112.5 71 109.5"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="2.4"
            strokeLinecap="round"
            opacity="0.92"
          />
          {/* Tiny stylized white whale icon on chest */}
          <path
            d="M 54.5 98.5 C 54.5 94.8 57.6 93 61.5 93 C 64.5 93 66.2 94.6 66.2 97.2 C 66.2 99.6 64 100.8 60.2 100.8 C 56.8 100.8 54.5 100 54.5 98.5 Z"
            fill="#FFFFFF"
          />
          <path d="M 65.5 96.8 L 69.2 94.2 L 68.4 98.4 Z" fill="#FFFFFF" />
          <circle cx="57.6" cy="96.6" r="0.95" fill="#1D4ED8" />
        </g>
      );

    case 'gpt':
      // Pearl-white tunic with teal-emerald ribbon & subtle knot pin
      return (
        <g>
          {/* Teal-emerald collar trim */}
          <path
            d="M 49 79 Q 60 85 71 79"
            fill="none"
            stroke="#10B981"
            strokeWidth="3.2"
            strokeLinecap="round"
          />
          {/* Teal ribbon bow + knot pin */}
          <path
            d="M 60 86 L 52.5 82.8 C 51.2 84.8 51.4 87.8 53 89.2 Z"
            fill="#10B981"
            stroke={STROKE}
            strokeWidth="1.6"
            strokeLinejoin="round"
          />
          <path
            d="M 60 86 L 67.5 82.8 C 68.8 84.8 68.6 87.8 67 89.2 Z"
            fill="#10B981"
            stroke={STROKE}
            strokeWidth="1.6"
            strokeLinejoin="round"
          />
          <path
            d="M 58 88 L 55.5 96 M 62 88 L 64.5 96"
            stroke="#10B981"
            strokeWidth="2.4"
            strokeLinecap="round"
          />
          <circle cx="60" cy="86" r="2.7" fill="#FDE68A" stroke={STROKE} strokeWidth="1.5" />
          {/* Subtle emerald hem stripe */}
          <path
            d="M 42.5 109.5 Q 60 112.8 77.5 109.5"
            fill="none"
            stroke="#10B981"
            strokeWidth="2.2"
            strokeLinecap="round"
            opacity="0.85"
          />
        </g>
      );

    case 'claude':
      // Cream & terracotta vinyl capelet coat + mini dark-brown starburst book badge
      return (
        <g>
          {/* Terracotta sculptural capelet over upper torso */}
          <path
            d="M 46.5 78.2 C 42 84 39.5 92.5 40 97.5 C 46 101 53 99.5 60 97.5 C 67 99.5 74 101 80 97.5 C 80.5 92.5 78 84 73.5 78.2 Z"
            fill="#C2410C"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          {/* Warm cream bow collar */}
          <path
            d="M 52 79.5 Q 60 85 68 79.5"
            fill="none"
            stroke="#FEF3C7"
            strokeWidth="3"
            strokeLinecap="round"
          />
          {/* Mini dark-brown book badge with starburst tucked cleanly */}
          <rect
            x="55"
            y="87"
            width="11"
            height="12.5"
            rx="2.4"
            fill="#451A03"
            stroke={STROKE}
            strokeWidth="1.6"
          />
          <path
            d="M 60.5 90.2 L 60.5 96.4 M 57.4 93.3 L 63.6 93.3 M 58.3 91.1 L 62.7 95.5 M 62.7 91.1 L 58.3 95.5"
            stroke="#FDE68A"
            strokeWidth="1.35"
            strokeLinecap="round"
          />
        </g>
      );

    case 'gemini':
      // Midnight-indigo vinyl hoodie + soft violet collar + glowing 4-point diamond star brooch
      return (
        <g>
          {/* Hoodie neckline rim */}
          <path
            d="M 47 80 C 51 87.5 69 87.5 73 80"
            fill="#4338CA"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          {/* Hoodie pocket curve */}
          <path
            d="M 49 107.5 Q 60 105 71 107.5"
            fill="none"
            stroke="#6366F1"
            strokeWidth="1.8"
            strokeLinecap="round"
            opacity="0.7"
          />
          {/* Glowing 4-point diamond star brooch */}
          <circle cx="60" cy="95.5" r="7.2" fill="#38BDF8" opacity="0.22" />
          <path
            d="M 60 88.2 L 62.3 93.2 L 67.3 95.5 L 62.3 97.8 L 60 102.8 L 57.7 97.8 L 52.7 95.5 L 57.7 93.2 Z"
            fill="#FDE68A"
            stroke={STROKE}
            strokeWidth="1.5"
            strokeLinejoin="round"
          />
        </g>
      );

    case 'grok':
      // Matte charcoal & metallic silver tech jacket with crisp diagonal white slash
      return (
        <g>
          {/* Metallic silver lapel collar */}
          <path
            d="M 47.5 78.5 L 55 86 L 60 82 L 65 86 L 72.5 78.5 Z"
            fill="#CBD5E1"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          {/* Crisp diagonal white Grok slash across chest */}
          <path
            d="M 47 104.5 L 70.5 86.5"
            stroke="#FFFFFF"
            strokeWidth="3.8"
            strokeLinecap="round"
          />
          <circle cx="60" cy="96" r="6.4" fill="none" stroke="#94A3B8" strokeWidth="1.8" opacity="0.8" />
        </g>
      );

    case 'kimi':
      // Navy-and-cream starry cape coat
      return (
        <g>
          {/* Cream inner blouse center panel */}
          <path
            d="M 54 81 L 52 114 L 68 114 L 66 81 Z"
            fill="#FEF9C3"
            opacity="0.92"
          />
          {/* Navy cape panels with gold clasp */}
          <path
            d="M 47 79 C 45 92 43 104 41 111 L 53 113 L 55.5 82 Z"
            fill="#1E3A8A"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          <path
            d="M 73 79 C 75 92 77 104 79 111 L 67 113 L 64.5 82 Z"
            fill="#1E3A8A"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          <path d="M 54 85 L 66 85" stroke="#FDE68A" strokeWidth="2.4" strokeLinecap="round" />
          <circle cx="60" cy="85" r="2.4" fill="#FDE68A" stroke={STROKE} strokeWidth="1.3" />
          {/* Subtle golden star dots on cape */}
          <circle cx="48.5" cy="100" r="1.4" fill="#FDE68A" />
          <circle cx="71.5" cy="96.5" r="1.4" fill="#FDE68A" />
          <circle cx="73" cy="104" r="1.1" fill="#BAE6FD" />
        </g>
      );

    case 'glm':
      // Clean white futuristic lab-tech jacket with azure trim & glowing cyan hexagon core
      return (
        <g>
          {/* Azure standing tech collar */}
          <path
            d="M 48 79 L 54 85.5 L 66 85.5 L 72 79"
            fill="none"
            stroke="#0284C7"
            strokeWidth="3.2"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          {/* Glowing cyan hexagon core */}
          <circle cx="60" cy="96" r="7.4" fill="#22D3EE" opacity="0.22" />
          <polygon
            points="60,89.8 65.4,92.9 65.4,99.1 60,102.2 54.6,99.1 54.6,92.9"
            fill="#22D3EE"
            stroke={STROKE}
            strokeWidth="1.6"
            strokeLinejoin="round"
          />
          <polygon points="60,92.4 63.1,94.2 63.1,97.8 60,99.6 56.9,97.8 56.9,94.2" fill="#FFFFFF" opacity="0.72" />
          {/* Clean azure hem line */}
          <path d="M 43 109.8 Q 60 112.5 77 109.8" fill="none" stroke="#0284C7" strokeWidth="2.2" strokeLinecap="round" />
        </g>
      );

    case 'qwen':
      // Indigo & white modern mandarin-collar vinyl tunic
      return (
        <g>
          {/* Crisp white mandarin collar */}
          <path
            d="M 51 78.5 Q 60 82.8 69 78.5 L 68 83.5 Q 60 87 52 83.5 Z"
            fill="#FFFFFF"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          {/* Asymmetric modern diagonal closure + frog-button studs */}
          <path
            d="M 60 85.5 C 66 89 70 94 70.5 104"
            fill="none"
            stroke="#E0E7FF"
            strokeWidth="2.2"
            strokeLinecap="round"
          />
          <circle cx="64.5" cy="90" r="1.5" fill="#FFFFFF" />
          <circle cx="68.5" cy="95.5" r="1.5" fill="#FFFFFF" />
          {/* White lower tunic trim */}
          <path
            d="M 42 108.8 Q 60 112.2 78 108.8"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="2.6"
            strokeLinecap="round"
          />
        </g>
      );

    case 'minimax':
      // Cream trench tunic with coral tie
      return (
        <g>
          {/* Trench lapels */}
          <path
            d="M 48 79 L 55 88 L 60 83 L 65 88 L 72 79"
            fill="none"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          {/* Coral tie */}
          <path
            d="M 58 84 L 62 84 L 63.4 100.5 L 60 104.5 L 56.6 100.5 Z"
            fill="#F43F5E"
            stroke={STROKE}
            strokeWidth="1.6"
            strokeLinejoin="round"
          />
          {/* Trench waist belt */}
          <path
            d="M 41.5 101.5 Q 60 104 78.5 101.5"
            fill="none"
            stroke="#EA580C"
            strokeWidth="2.8"
            strokeLinecap="round"
          />
          <rect x="57.6" y="100" width="4.8" height="4.2" rx="1" fill="#FDE68A" stroke={STROKE} strokeWidth="1.3" />
        </g>
      );

    case 'seed':
      // Crisp white & cyan futuristic idol vest with violet trim
      return (
        <g>
          {/* Cyan vest front panels */}
          <path
            d="M 47.5 79.5 L 53.5 108 L 41.5 108 C 41.5 98 44 87 47.5 79.5 Z"
            fill="#06B6D4"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          <path
            d="M 72.5 79.5 L 66.5 108 L 78.5 108 C 78.5 98 76 87 72.5 79.5 Z"
            fill="#06B6D4"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          {/* Violet neckline ribbon & glowing diamond stud */}
          <path d="M 52 82 Q 60 88 68 82" fill="none" stroke="#A855F7" strokeWidth="2.8" strokeLinecap="round" />
          <polygon
            points="60,88 63.8,92.5 60,97 56.2,92.5"
            fill="#A855F7"
            stroke={STROKE}
            strokeWidth="1.4"
          />
        </g>
      );

    case 'llama':
      // Cozy oversized cream knit hoodie with blue drawstrings & ∞ emblem
      return (
        <g>
          {/* Hoodie rim */}
          <path
            d="M 47 79.5 C 51 86.5 69 86.5 73 79.5"
            fill="none"
            stroke="#CBD5E1"
            strokeWidth="3"
            strokeLinecap="round"
          />
          {/* Blue drawstring cords */}
          <path
            d="M 55.5 85 L 54.5 93 M 64.5 85 L 65.5 93"
            stroke="#2563EB"
            strokeWidth="2.1"
            strokeLinecap="round"
          />
          {/* Clean blue ∞ emblem on chest */}
          <path
            d="M 54.2 100.5 C 54.2 97.6 57.6 97.6 60 100.5 C 62.4 103.4 65.8 103.4 65.8 100.5 C 65.8 97.6 62.4 97.6 60 100.5 C 57.6 103.4 54.2 103.4 54.2 100.5 Z"
            fill="none"
            stroke="#2563EB"
            strokeWidth="2.5"
            strokeLinecap="round"
          />
        </g>
      );

    case 'mistral':
      // Warm striped cream-and-orange knit vinyl sweater (iconic Mistral palette bands)
      return (
        <g>
          <path d="M 44 88.5 Q 60 91 76 88.5" fill="none" stroke="#FCD34D" strokeWidth="4.2" strokeLinecap="round" />
          <path d="M 42 95.8 Q 60 98.4 78 95.8" fill="none" stroke="#F97316" strokeWidth="4.2" strokeLinecap="round" />
          <path d="M 40.8 103.2 Q 60 105.8 79.2 103.2" fill="none" stroke="#DC2626" strokeWidth="4.2" strokeLinecap="round" />
          {/* Cozy cream collar rib */}
          <path
            d="M 50 79 Q 60 84.2 70 79"
            fill="none"
            stroke="#EA580C"
            strokeWidth="2.6"
            strokeLinecap="round"
          />
        </g>
      );

    case 'hunyuan':
      // White-fur-trimmed charcoal Hanfu cloak + crimson winter scarf + blue-white Taiji medallion
      return (
        <g>
          {/* White fur trim along lower hem */}
          <path
            d="M 40.5 109.5 Q 60 113.5 79.5 109.5"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="4.5"
            strokeLinecap="round"
          />
          {/* Blue-white Taiji medallion at chest */}
          <circle cx="60" cy="98.5" r="6.4" fill="#FFFFFF" stroke={STROKE} strokeWidth="1.6" />
          <path
            d="M 60 92.1 A 6.4 6.4 0 0 1 60 104.9 A 3.2 3.2 0 0 1 60 98.5 A 3.2 3.2 0 0 0 60 92.1 Z"
            fill="#0284C7"
          />
          <circle cx="60" cy="95.3" r="1.2" fill="#FFFFFF" />
          <circle cx="60" cy="101.7" r="1.2" fill="#0284C7" />
          {/* Bright crimson winter scarf wrapped snugly around neck */}
          <path
            d="M 44 78.2 C 48 85.2 72 85.2 76 78.2 C 77.8 81.2 76.5 87.2 71.5 88.5 C 64 90.2 56 90.2 48.5 88.5 C 43.5 87.2 42.2 81.2 44 78.2 Z"
            fill="#DC2626"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          {/* Short scarf tail */}
          <path
            d="M 65.5 86.5 L 72.5 86.5 L 74.5 96.5 L 67 97.5 Z"
            fill="#B91C1C"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
        </g>
      );

    case 'mimo':
      // Bright orange-white streetwear hoodie with crisp white chest badge
      return (
        <g>
          {/* Crisp white hoodie drawcord & collar highlight */}
          <path d="M 55 83 L 54.5 89.5 M 65 83 L 65.5 89.5" stroke="#FFFFFF" strokeWidth="2.1" strokeLinecap="round" />
          {/* Crisp white rounded-square Mi chest badge */}
          <rect
            x="53.5"
            y="91.5"
            width="13"
            height="11.5"
            rx="3.4"
            fill="#FFFFFF"
            stroke={STROKE}
            strokeWidth="1.5"
          />
          {/* Minimalist Mi bar mark */}
          <path
            d="M 56.3 99.6 L 56.3 95.4 C 56.3 94.8 57 94.5 58.6 94.5 L 60.4 94.5 L 60.4 99.6 M 58.4 96.4 L 58.4 99.6 M 63.1 94.5 L 63.1 99.6"
            fill="none"
            stroke="#FF6900"
            strokeWidth="1.65"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          {/* White lower ribbed hoodie hem */}
          <path d="M 41.5 110.2 Q 60 113 78.5 110.2" fill="none" stroke="#FFFFFF" strokeWidth="3.2" strokeLinecap="round" />
        </g>
      );

    case 'doubao':
      // Crisp white pointed collar peeking out of charcoal knit pullover + sky-blue pleated skirt
      return (
        <g>
          {/* Sky-blue pleated vinyl skirt on lower half */}
          <path
            d="M 41.6 97.5 L 78.4 97.5 C 80.2 102.5 81.4 106.2 81.4 108.2 C 81.4 112.8 75.4 114.6 60 114.6 C 44.6 114.6 38.6 112.8 38.6 108.2 C 38.6 106.2 39.8 102.5 41.6 97.5 Z"
            fill="#7DD3FC"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          {/* Clean minimalist skirt pleats */}
          <path
            d="M 49.5 98.5 L 47.5 112.5 M 56.5 98.5 L 56 113.5 M 63.5 98.5 L 64 113.5 M 70.5 98.5 L 72.5 112.5"
            stroke="#0284C7"
            strokeWidth="1.5"
            strokeLinecap="round"
            opacity="0.6"
          />
          {/* Crisp white pointed school collar */}
          <path
            d="M 48.5 78.5 L 55.2 87.2 L 60 82 L 64.8 87.2 L 71.5 78.5 Z"
            fill="#FFFFFF"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
        </g>
      );
  }
}

/* ==================== Expressive Dynamic Faces by Pose ==================== */

function renderFace(pose: ChibiPose, eyeLeft: string, eyeRight: string) {
  const renderGlossyEye = (cx: number, irisColor: string, variant: 'normal' | 'working' | 'wide') => {
    if (variant === 'wide') {
      return (
        <g>
          {/* Startled white sclera ring */}
          <ellipse cx={cx} cy="54.2" rx="6.1" ry="6.7" fill="#FFFFFF" stroke={STROKE} strokeWidth="2.1" />
          <circle cx={cx} cy="54.8" r="3.4" fill="#1E293B" />
          <circle cx={cx} cy="55.6" r="1.9" fill={irisColor} />
          <circle cx={cx - 1.5} cy="52.6" r="1.4" fill="#FFFFFF" />
        </g>
      );
    }

    const ry = variant === 'working' ? 6.4 : 6.0;
    return (
      <g>
        {/* Main glossy dark vinyl eye dome */}
        <ellipse cx={cx} cy="54.5" rx="5.2" ry={ry} fill="#1E2534" />
        {/* Vibrant colored iris crescent at lower half */}
        <path
          d={`M ${cx - 3.9} 56.2 A 4.4 4.1 0 0 0 ${cx + 3.9} 56.2 A 4.2 3.2 0 0 1 ${cx - 3.9} 56.2 Z`}
          fill={irisColor}
        />
        <ellipse cx={cx} cy="57.6" rx="3.1" ry="1.8" fill={irisColor} opacity="0.88" />
        {/* Crisp upper-left white catchlight orb */}
        <circle cx={cx - 1.8} cy="52.0" r="2.05" fill="#FFFFFF" />
        {/* Tiny lower-right pinpoint catchlight */}
        <circle cx={cx + 2.0} cy="56.8" r="0.85" fill="#FFFFFF" opacity="0.92" />
        {/* Soft upper lash curve */}
        <path
          d={`M ${cx - 5.4} 51.6 Q ${cx} 47.4 ${cx + 5.4} 51.6`}
          fill="none"
          stroke={STROKE}
          strokeWidth="2.1"
          strokeLinecap="round"
        />
      </g>
    );
  };

  switch (pose) {
    case 'sleeping':
      return (
        <g>
          {/* Cozy downward-curved closed eyelids (◡ ◡) */}
          <path
            d="M 41.2 54.8 Q 46.5 59.5 51.8 54.8"
            fill="none"
            stroke={STROKE}
            strokeWidth="2.4"
            strokeLinecap="round"
          />
          <path
            d="M 68.2 54.8 Q 73.5 59.5 78.8 54.8"
            fill="none"
            stroke={STROKE}
            strokeWidth="2.4"
            strokeLinecap="round"
          />
          {/* Tiny round sleeping mouth (o) */}
          <circle cx="60" cy="65.8" r="2.1" fill="#F48989" stroke={STROKE} strokeWidth="1.6" />
        </g>
      );

    case 'blocked':
      return (
        <g>
          {renderGlossyEye(46.5, eyeLeft, 'wide')}
          {renderGlossyEye(73.5, eyeRight, 'wide')}
          {/* Tiny wavy uncertain mouth */}
          <path
            d="M 55.2 66.2 Q 57.6 64.0 60 66.2 T 64.8 66.2"
            fill="none"
            stroke={STROKE}
            strokeWidth="2.1"
            strokeLinecap="round"
          />
          {/* Small amber `!` badge near temple */}
          <g transform="translate(91, 31)">
            <circle cx="0" cy="0" r="7.5" fill="#F59E0B" stroke={STROKE} strokeWidth="2.0" />
            <path d="M 0 -3.6 L 0 0.6" stroke="#FFFFFF" strokeWidth="2.2" strokeLinecap="round" />
            <circle cx="0" cy="3.6" r="1.2" fill="#FFFFFF" />
          </g>
        </g>
      );

    case 'exhausted':
      return (
        <g>
          {/* Cute dizzy X eyes */}
          <g stroke={STROKE} strokeWidth="2.4" strokeLinecap="round">
            <path d="M 42.5 51 L 50.5 58.2 M 50.5 51 L 42.5 58.2" />
            <path d="M 69.5 51 L 77.5 58.2 M 77.5 51 L 69.5 58.2" />
          </g>
          {/* Deflated tiny frown */}
          <path
            d="M 55.5 67.2 Q 60 63.6 64.5 67.2"
            fill="none"
            stroke={STROKE}
            strokeWidth="2.1"
            strokeLinecap="round"
          />
          {/* Cute pale-blue sweatdrop */}
          <path
            d="M 86.5 43.5 C 88.8 46.8 89.2 49.4 86.5 50.2 C 83.8 49.4 84.2 46.8 86.5 43.5 Z"
            fill="#7DD3FC"
            stroke={STROKE}
            strokeWidth="1.5"
          />
        </g>
      );

    case 'working':
      return (
        <g>
          {renderGlossyEye(46.5, eyeLeft, 'working')}
          {renderGlossyEye(73.5, eyeRight, 'working')}
          {/* Bright focused confident smile */}
          <path
            d="M 55.6 64.6 Q 60 68.4 64.4 64.6"
            fill="none"
            stroke={STROKE}
            strokeWidth="2.1"
            strokeLinecap="round"
          />
          {/* Subtle tiny cyan 4-point work-sparkle near cheek */}
          <path
            d="M 86.5 45 L 87.8 48.2 L 91 49.5 L 87.8 50.8 L 86.5 54 L 85.2 50.8 L 82 49.5 L 85.2 48.2 Z"
            fill="#22D3EE"
            stroke="#0284C7"
            strokeWidth="0.9"
            strokeLinejoin="round"
          />
        </g>
      );

    case 'idle':
    case 'walking':
    default:
      return (
        <g>
          {renderGlossyEye(46.5, eyeLeft, 'normal')}
          {renderGlossyEye(73.5, eyeRight, 'normal')}
          {/* Cute soft curved smile */}
          <path
            d="M 56.2 65.0 Q 60 68.0 63.8 65.0"
            fill="none"
            stroke={STROKE}
            strokeWidth="2.0"
            strokeLinecap="round"
          />
        </g>
      );
  }
}

/* ==================== Front Bangs & Sculpted Hair Dome ==================== */

function renderFrontHair(id: BuiltInPresetId, palette: CharacterPalette, ids: SvgIds) {
  const fill = `url(#${ids.hair})`;

  // Custom bangs silhouette per character for instant recognition
  const renderBangsShape = () => {
    switch (id) {
      case 'grok':
        // Sleek asymmetric parted bangs
        return (
          <path
            d="M 27.5 48 C 26.5 27 40 16.5 60 16.5 C 80 16.5 93.5 27 92.5 48 C 91.5 56 89.5 62 86.5 65.5 C 86.5 54 85 45 81 38.5 C 74 44.5 66 47.5 58 46.5 C 55 43 52 40 49.5 37.5 C 45 43.5 41 47.5 36.5 48 C 35 55 34.5 61 33.5 65.5 C 30 61.5 28.2 55 27.5 48 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
        );

      case 'qwen':
        // Soft periwinkle hair + one neat sculpted front braid on left
        return (
          <g>
            <path
              d="M 27.5 49 C 26.5 27 40 16.5 60 16.5 C 80 16.5 93.5 27 92.5 49 C 91.2 58 88.8 64.5 85.8 67 C 85.5 55 83.5 45.5 79.5 40 C 73 45 66.5 46.2 60 44.5 C 53.5 46.2 47 45 40.5 40 C 36.5 45.5 34.5 55 34.2 67 C 31.2 64.5 28.8 58 27.5 49 Z"
              fill={fill}
              stroke={STROKE}
              strokeWidth={SW}
              strokeLinejoin="round"
            />
            {/* Neat sculpted front side-braid on left shoulder */}
            <g>
              <ellipse cx="36.2" cy="70.5" rx="4.2" ry="4.5" fill={fill} stroke={STROKE} strokeWidth={SW_FINE} />
              <ellipse cx="37.2" cy="77.2" rx="4.0" ry="4.3" fill={fill} stroke={STROKE} strokeWidth={SW_FINE} />
              <ellipse cx="38.2" cy="83.6" rx="3.7" ry="4.1" fill={fill} stroke={STROKE} strokeWidth={SW_FINE} />
              <path
                d="M 35.6 87.2 L 41.2 87.2 L 38.6 93.2 Z"
                fill="#4F46E5"
                stroke={STROKE}
                strokeWidth="1.6"
                strokeLinejoin="round"
              />
              <rect x="35.2" y="85.8" width="6.2" height="2.4" rx="1.2" fill="#FFFFFF" stroke={STROKE} strokeWidth="1.2" />
            </g>
          </g>
        );

      case 'claude':
      case 'minimax':
        // Bouncy soft curled bangs with playful cheek locks
        return (
          <path
            d="M 27 49 C 26 27 40 16.5 60 16.5 C 80 16.5 94 27 93 49 C 92.5 59 89.5 66.5 85 69.5 C 85.5 57.5 83.5 47 78.5 41.5 C 73 45.8 66.8 46.8 62 43.2 C 58 46.8 51.5 46.2 45 42 C 40 46 35.8 55 35 69.5 C 30.5 66.5 27.5 59 27 49 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
        );

      case 'llama':
        // Extra-fluffy cloud-like rounded bangs
        return (
          <path
            d="M 27 49 C 26 26.5 40 16 60 16 C 80 16 94 26.5 93 49 C 91.5 58 88 64 84 65 C 84.5 53 82.5 44 77 41 C 72 45.5 65.5 45.5 60 42.5 C 54.5 45.5 48 45.5 43 41 C 37.5 44 35.5 53 36 65 C 32 64 28.5 58 27 49 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
        );

      case 'mimo':
        // Silver-white clean bangs framed snugly inside orange hoodie opening
        return (
          <g>
            {/* Silver bangs inside hood */}
            <path
              d="M 32.5 46 C 33.5 30 44.5 22.5 60 22.5 C 75.5 22.5 86.5 30 87.5 46 C 84.2 44.2 81.5 41 78.5 38.5 C 72 44.2 66 45.2 60 43.2 C 54 45.2 48 44.2 41.5 38.5 C 38.5 41 35.8 44.2 32.5 46 Z"
              fill={fill}
              stroke={STROKE}
              strokeWidth={SW_FINE}
              strokeLinejoin="round"
            />
            {/* Thick rounded bright-orange hoodie rim framing the face */}
            <path
              d="M 27.5 50 C 26.8 29 40 17.5 60 17.5 C 80 17.5 93.2 29 92.5 50 C 92.2 63.5 86.5 74.5 76.8 78.5 L 74.5 74.2 C 83.2 70.5 87.5 60.5 87.5 49.5 C 87.5 32.5 76 22.5 60 22.5 C 44 22.5 32.5 32.5 32.5 49.5 C 32.5 60.5 36.8 70.5 45.5 74.2 L 43.2 78.5 C 33.5 74.5 27.8 63.5 27.5 50 Z"
              fill={`url(#${ids.outfit})`}
              stroke={STROKE}
              strokeWidth={SW}
              strokeLinejoin="round"
            />
          </g>
        );

      case 'doubao':
      case 'kimi':
      case 'deepseek':
        // Neat smooth curved bob bangs with clean center part notch
        return (
          <path
            d="M 27.5 49 C 26.5 27 40 16.5 60 16.5 C 80 16.5 93.5 27 92.5 49 C 91.5 59.5 89 66.5 85.2 69 C 85 56 83.2 45.5 79.5 40.5 C 73 44.8 66.5 45.5 61.8 43.2 L 60 39.5 L 58.2 43.2 C 53.5 45.5 47 44.8 40.5 40.5 C 36.8 45.5 35 56 34.8 69 C 31 66.5 28.5 59.5 27.5 49 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
        );

      default:
        // Sculpted airy bangs (gpt, gemini, glm, seed, mistral, hunyuan)
        return (
          <path
            d="M 27.5 48.5 C 26.5 27 40 16.5 60 16.5 C 80 16.5 93.5 27 92.5 48.5 C 91.4 58.2 88.8 64.8 85.5 67.2 C 85.5 55.2 83.2 45.5 79 40 C 73.5 45.2 66.5 46.2 61.5 43.2 C 57.5 46.4 50 45.8 42.5 40.5 C 37.5 45.5 35 55.2 34.5 67.2 C 31.2 64.8 28.6 58.2 27.5 48.5 Z"
            fill={fill}
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
        );
    }
  };

  return (
    <g>
      {/* Subtle forehead shadow cast by bangs */}
      <path
        d="M 35.5 43.5 Q 60 50.5 84.5 43.5 Q 83 49.5 60 51.2 Q 37 49.5 35.5 43.5 Z"
        fill="#2B3445"
        opacity="0.09"
      />
      {renderBangsShape()}
      {/* Signature Matte-Vinyl Upper-Left Crescent Hair Highlight */}
      <path
        d={
          id === 'mimo'
            ? 'M 38 25.5 C 44 20.8 53 19.2 62.5 20.0'
            : 'M 36.5 33.5 C 41.5 24.5 51.5 20.8 63.5 21.8'
        }
        fill="none"
        stroke={palette.hairHighlight}
        strokeWidth="4.4"
        strokeLinecap="round"
        opacity={palette.hairHighlightOpacity}
      />
      <path
        d={
          id === 'mimo'
            ? 'M 71 21.6 C 75.5 23.2 79 25.5 81.5 28.5'
            : 'M 71.5 23.8 C 76.2 25.8 80 28.8 82.5 32.4'
        }
        fill="none"
        stroke={palette.hairHighlight}
        strokeWidth="2.8"
        strokeLinecap="round"
        opacity={palette.hairHighlightOpacity * 0.72}
      />
    </g>
  );
}

/* ==================== Front Signature Headwear & Hairpins ==================== */

function renderFrontHeadwear(id: BuiltInPresetId) {
  switch (id) {
    case 'deepseek':
      // Clean crisp white curved maid headband with soft scalloped top edge
      return (
        <g>
          <path
            d="M 33.5 32 C 39.5 19.5 50 15.5 60 15.5 C 70 15.5 80.5 19.5 86.5 32 C 83.2 28.2 78.8 26.2 74 26.5 C 70 23.5 65 22.5 60 24.2 C 55 22.5 50 23.5 46 26.5 C 41.2 26.2 36.8 28.2 33.5 32 Z"
            fill="#FFFFFF"
            stroke={STROKE}
            strokeWidth={SW_FINE}
            strokeLinejoin="round"
          />
          <path
            d="M 41 24.8 Q 60 18.2 79 24.8"
            fill="none"
            stroke="#93C5FD"
            strokeWidth="1.7"
            strokeLinecap="round"
          />
        </g>
      );

    case 'claude':
      // Sculpted terracotta sunflower hairpin + tiny charcoal bow on right
      return (
        <g transform="translate(80, 31)">
          {/* Tiny charcoal bow */}
          <path
            d="M 2 3 L 9.5 -0.5 L 8.5 6.5 Z"
            fill="#334155"
            stroke={STROKE}
            strokeWidth="1.5"
            strokeLinejoin="round"
          />
          <path
            d="M -2 4 L -7.5 8.5 L -2.5 10.5 Z"
            fill="#334155"
            stroke={STROKE}
            strokeWidth="1.5"
            strokeLinejoin="round"
          />
          {/* Sunflower petals */}
          {[0, 45, 90, 135, 180, 225, 270, 315].map((deg) => (
            <ellipse
              key={deg}
              cx="0"
              cy="-6.2"
              rx="2.3"
              ry="4.2"
              transform={`rotate(${deg})`}
              fill="#F59E0B"
              stroke={STROKE}
              strokeWidth="1.25"
            />
          ))}
          <circle cx="0" cy="0" r="3.8" fill="#78350F" stroke={STROKE} strokeWidth="1.5" />
          <circle cx="-1" cy="-1" r="1.0" fill="#FDE68A" opacity="0.7" />
        </g>
      );

    case 'grok':
      // Glossy black futuristic visor-sunglasses resting on forehead
      return (
        <g>
          <path
            d="M 33.5 29.5 C 35 24 44.5 21.5 60 21.5 C 75.5 21.5 85 24 86.5 29.5 C 87.2 33.2 83.2 36.2 76 35.8 C 69.2 35.4 64.8 33.2 60 33.2 C 55.2 33.2 50.8 35.4 44 35.8 C 36.8 36.2 32.8 33.2 33.5 29.5 Z"
            fill="#0F172A"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Sleek futuristic specular diagonal streaks */}
          <path
            d="M 41 25.8 L 49 32.5 M 52 24.8 L 56.5 29.2"
            stroke="#38BDF8"
            strokeWidth="2.4"
            strokeLinecap="round"
            opacity="0.78"
          />
          <path
            d="M 67 24.8 L 74.5 31.8"
            stroke="#E2E8F0"
            strokeWidth="2.0"
            strokeLinecap="round"
            opacity="0.55"
          />
        </g>
      );

    case 'kimi':
      // Sculpted glowing golden-silver crescent moon hairclip
      return (
        <g transform="translate(37, 29) rotate(-18)">
          <circle cx="0" cy="0" r="8.2" fill="#FDE68A" opacity="0.22" />
          <path
            d="M 2.5 -7.2 A 7.4 7.4 0 1 0 2.5 7.2 A 5.4 5.4 0 1 1 2.5 -7.2 Z"
            fill="#FDE68A"
            stroke={STROKE}
            strokeWidth="1.7"
            strokeLinejoin="round"
          />
          <circle cx="3.8" cy="-1.5" r="1.4" fill="#FFFFFF" />
        </g>
      );

    case 'qwen':
      // Cute royal-blue beret with crisp white emblem badge
      return (
        <g>
          <path
            d="M 43 22.5 C 46 11.5 64 7.5 81 12.2 C 92.5 15.5 96.8 24.2 92 29.8 C 86.5 32.5 66 28.2 43 22.5 Z"
            fill="#3730A3"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Beret stem nib */}
          <path d="M 73 10.5 L 75 7.2" stroke={STROKE} strokeWidth="2.6" strokeLinecap="round" />
          {/* Soft highlight on beret */}
          <path
            d="M 54 15.2 C 62 12.6 72 13 80 15.8"
            fill="none"
            stroke="#A5B4FC"
            strokeWidth="2.6"
            strokeLinecap="round"
            opacity="0.5"
          />
          {/* Crisp white emblem badge */}
          <circle cx="78.5" cy="23.2" r="4.0" fill="#FFFFFF" stroke={STROKE} strokeWidth="1.5" />
          <circle cx="78.5" cy="23.2" r="1.6" fill="#4F46E5" />
        </g>
      );

    case 'minimax':
      // Iconic cream newsboy cap with coral audio-waveform logo & mini bow
      return (
        <g>
          {/* Cap dome */}
          <path
            d="M 29.5 31 C 30.5 15.5 43.5 9.5 60 9.5 C 76.5 9.5 89.5 15.5 90.5 31 Z"
            fill="#FFF7ED"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Cap soft satin shine */}
          <path
            d="M 41 16.5 C 48 13 58 12.4 67 13.8"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="3.2"
            strokeLinecap="round"
            opacity="0.72"
          />
          {/* Cream brim */}
          <path
            d="M 27.5 32.2 C 38 26.5 82 26.5 92.5 32.2 C 88.5 36.2 76 35.5 60 35.5 C 44 35.5 31.5 36.2 27.5 32.2 Z"
            fill="#FED7AA"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Coral audio-waveform logo bars */}
          <g stroke="#F43F5E" strokeWidth="2.3" strokeLinecap="round">
            <path d="M 52 21.5 L 52 24.5" />
            <path d="M 56 18.8 L 56 25.5" />
            <path d="M 60 17.2 L 60 26.2" />
            <path d="M 64 19.2 L 64 25.2" />
            <path d="M 68 21.5 L 68 24.5" />
          </g>
          {/* Cute mini coral bow on brim side */}
          <g transform="translate(83, 30)">
            <path d="M 0 0 L -4.8 -2.8 L -4.2 2.8 Z" fill="#F43F5E" stroke={STROKE} strokeWidth="1.3" />
            <path d="M 0 0 L 4.8 -2.8 L 4.2 2.8 Z" fill="#F43F5E" stroke={STROKE} strokeWidth="1.3" />
            <circle cx="0" cy="0" r="1.8" fill="#FFF7ED" stroke={STROKE} strokeWidth="1.2" />
          </g>
        </g>
      );

    case 'seed':
      // Tiny sparkling cyan star-pin on left bangs
      return (
        <g transform="translate(38, 32)">
          <path
            d="M 0 -5.2 L 1.6 -1.6 L 5.2 0 L 1.6 1.6 L 0 5.2 L -1.6 1.6 L -5.2 0 L -1.6 -1.6 Z"
            fill="#22D3EE"
            stroke={STROKE}
            strokeWidth="1.4"
            strokeLinejoin="round"
          />
        </g>
      );

    case 'llama':
      // Bright blue infinity ∞ hairpin on left bangs
      return (
        <g transform="translate(40, 32) rotate(-14)">
          <rect x="-7.2" y="-3.8" width="14.4" height="7.6" rx="3.8" fill="#FFFFFF" stroke={STROKE} strokeWidth="1.5" />
          <path
            d="M -4.2 0 C -4.2 -2.1 -1.7 -2.1 0 0 C 1.7 2.1 4.2 2.1 4.2 0 C 4.2 -2.1 1.7 -2.1 0 0 C -1.7 2.1 -4.2 2.1 -4.2 0 Z"
            fill="none"
            stroke="#2563EB"
            strokeWidth="1.8"
            strokeLinecap="round"
          />
        </g>
      );

    case 'mistral':
      // Chic striped amber-red French beret
      return (
        <g>
          <path
            d="M 28.5 27.5 C 27 17.5 40 9.5 58 9.8 C 75.5 10.2 85.5 16.2 84.5 23.2 C 74.5 27.5 46.5 30.5 28.5 27.5 Z"
            fill="#DC2626"
            stroke={STROKE}
            strokeWidth={SW}
            strokeLinejoin="round"
          />
          {/* Clean iconic Mistral stripes across beret */}
          <path
            d="M 35 19.5 Q 56 14.2 78.5 17.8"
            fill="none"
            stroke="#F59E0B"
            strokeWidth="3.8"
            strokeLinecap="round"
          />
          <path
            d="M 31.5 24.4 Q 56 20.2 81.2 22.5"
            fill="none"
            stroke="#FEF3C7"
            strokeWidth="2.8"
            strokeLinecap="round"
          />
          {/* Beret top stem */}
          <path d="M 55.5 9.8 L 54 6.2" stroke={STROKE} strokeWidth="2.6" strokeLinecap="round" />
        </g>
      );

    case 'hunyuan':
      // Golden jade hairpin with tassel on upper right
      return (
        <g transform="translate(81, 27)">
          {/* Golden hairpin rod */}
          <path d="M -8 5 L 12 -9" stroke="#F59E0B" strokeWidth="2.8" strokeLinecap="round" />
          <path d="M -8 5 L 12 -9" stroke={STROKE} strokeWidth="0.9" strokeLinecap="round" opacity="0.45" />
          {/* Emerald-jade ornament bead */}
          <circle cx="5.5" cy="-4.5" r="4.2" fill="#10B981" stroke={STROKE} strokeWidth="1.6" />
          <circle cx="4.4" cy="-5.6" r="1.2" fill="#FFFFFF" opacity="0.72" />
          {/* Neat crimson tassel */}
          <path d="M 7.5 -1 L 9.5 8.5" stroke="#DC2626" strokeWidth="2.3" strokeLinecap="round" />
          <circle cx="9.6" cy="9.2" r="1.6" fill="#F59E0B" />
        </g>
      );

    case 'doubao':
      // Subtle charming sky-blue twin bar clip on right bangs
      return (
        <g transform="translate(79, 32) rotate(14)">
          <rect x="-5.2" y="-2.2" width="10.4" height="4.4" rx="2.2" fill="#38BDF8" stroke={STROKE} strokeWidth="1.5" />
          <circle cx="-1.5" cy="0" r="1.1" fill="#FFFFFF" />
          <circle cx="2" cy="0" r="1.1" fill="#FFFFFF" />
        </g>
      );

    default:
      return null;
  }
}

/* ==================== Floating Companion Charm (GPT Spirit Puff) ==================== */

function renderCompanion(id: BuiltInPresetId) {
  if (id !== 'gpt') return null;
  return (
    <g transform="translate(99, 77)">
      {/* Soft sky-blue halo */}
      <circle cx="0" cy="0" r="10.5" fill="#7DD3FC" opacity="0.22" />
      {/* Plump floating round spirit puff */}
      <circle cx="0" cy="0" r="7.4" fill="#7DD3FC" stroke={STROKE} strokeWidth="1.9" />
      <ellipse cx="-2.4" cy="-2.8" rx="2.4" ry="1.4" transform="rotate(-25 -2.4 -2.8)" fill="#FFFFFF" opacity="0.7" />
      {/* Cute dot eyes */}
      <circle cx="-2.2" cy="0.4" r="1.05" fill={STROKE} />
      <circle cx="2.2" cy="0.4" r="1.05" fill={STROKE} />
    </g>
  );
}

/* ==================== Main Exported Component ==================== */

export function VinylChibiAvatar({
  presetId,
  pose = 'idle',
  facing = 'right',
  size = 96,
  showBase = false,
  className = '',
  uid,
  asSvgGroup = false,
}: VinylChibiAvatarProps) {
  const reactId = useId();
  const safePrefix = (uid ?? reactId).replace(/[^a-zA-Z0-9_-]/g, '') || 'vca';

  const normalizedId = normalizePresetId(presetId);
  const palette = PALETTES[normalizedId];

  const ids: SvgIds = {
    skin: `${safePrefix}-skin`,
    hair: `${safePrefix}-hair`,
    hairBack: `${safePrefix}-hair-back`,
    outfit: `${safePrefix}-outfit`,
    sleeve: `${safePrefix}-sleeve`,
    shadow: `${safePrefix}-shadow`,
    baseTop: `${safePrefix}-base-top`,
    baseRim: `${safePrefix}-base-rim`,
    extraA: `${safePrefix}-extra-a`,
  };

  const rootClasses = ['vinyl-actor-root', `pose-${pose}`, asSvgGroup ? className : '']
    .filter(Boolean)
    .join(' ');
  const facingTransform = facing === 'left' ? 'translate(120, 0) scale(-1, 1)' : undefined;

  const content = (
    <g className={rootClasses}>
      <defs>
        {/* Matte porcelain skin gradient with top-left studio light */}
        <radialGradient id={ids.skin} cx="35%" cy="28%" r="72%" fx="32%" fy="24%">
          <stop offset="0%" stopColor="#FFF8F3" />
          <stop offset="58%" stopColor="#FFF1E7" />
          <stop offset="100%" stopColor="#FCDAC6" />
        </radialGradient>

        {/* Sculpted vinyl hair dome gradient */}
        <linearGradient id={ids.hair} x1="18%" y1="8%" x2="82%" y2="96%">
          <stop offset="0%" stopColor={palette.hairTop} />
          {palette.hairMid && <stop offset="52%" stopColor={palette.hairMid} />}
          <stop offset="100%" stopColor={palette.hairBot} />
        </linearGradient>

        {/* Deeper back-hair gradient for 2.5D depth separation */}
        <linearGradient id={ids.hairBack} x1="20%" y1="0%" x2="80%" y2="100%">
          <stop offset="0%" stopColor={palette.hairBackTop} />
          <stop offset="100%" stopColor={palette.hairBackBot} />
        </linearGradient>

        {/* Outfit matte-vinyl gradient (top-left lit -> bottom-right shaded) */}
        <linearGradient id={ids.outfit} x1="15%" y1="10%" x2="88%" y2="95%">
          <stop offset="0%" stopColor={palette.outfitTop} />
          <stop offset="100%" stopColor={palette.outfitBot} />
        </linearGradient>

        {/* Sleeve gradient */}
        <linearGradient id={ids.sleeve} x1="15%" y1="10%" x2="85%" y2="95%">
          <stop offset="0%" stopColor={palette.sleeveTop} />
          <stop offset="100%" stopColor={palette.sleeveBot} />
        </linearGradient>

        {/* Soft elliptical floor contact shadow */}
        <radialGradient id={ids.shadow} cx="50%" cy="50%" r="50%">
          <stop offset="0%" stopColor="#0F172A" stopOpacity="0.26" />
          <stop offset="68%" stopColor="#0F172A" stopOpacity="0.12" />
          <stop offset="100%" stopColor="#0F172A" stopOpacity="0" />
        </radialGradient>

        {/* Optional frosted acrylic blind-box base gradients */}
        <radialGradient id={ids.baseTop} cx="36%" cy="30%" r="72%">
          <stop offset="0%" stopColor="#FFFFFF" stopOpacity="0.95" />
          <stop offset="62%" stopColor={palette.baseTint} stopOpacity="0.18" />
          <stop offset="100%" stopColor={palette.baseTint} stopOpacity="0.34" />
        </radialGradient>
        <linearGradient id={ids.baseRim} x1="0%" y1="0%" x2="100%" y2="0%">
          <stop offset="0%" stopColor="#CBD5E1" />
          <stop offset="45%" stopColor="#F8FAFC" />
          <stop offset="100%" stopColor="#94A3B8" />
        </linearGradient>

        {/* Extra accent gradient (e.g. ivory-lavender GPT dragon horns) */}
        <linearGradient id={ids.extraA} x1="20%" y1="0%" x2="80%" y2="100%">
          <stop offset="0%" stopColor="#FFFFFF" />
          <stop offset="55%" stopColor="#EDE9FE" />
          <stop offset="100%" stopColor="#C4B5FD" />
        </linearGradient>
      </defs>

      {/* Optional frosted acrylic blind-box collector stand */}
      {showBase ? (
        <g>
          {/* Ambient cast shadow beneath acrylic base */}
          <ellipse cx="60" cy="131.5" rx="35" ry="7.2" fill={`url(#${ids.shadow})`} />
          {/* Acrylic base side rim thickness */}
          <path
            d="M 28.5 123.5 L 28.5 128.2 A 31.5 8.5 0 0 0 91.5 128.2 L 91.5 123.5 Z"
            fill={`url(#${ids.baseRim})`}
            stroke={STROKE}
            strokeWidth="1.6"
            strokeOpacity="0.45"
          />
          {/* Frosted top acrylic disc */}
          <ellipse
            cx="60"
            cy="123.5"
            rx="31.5"
            ry="8.4"
            fill={`url(#${ids.baseTop})`}
            stroke="#FFFFFF"
            strokeWidth="1.5"
          />
          <ellipse
            cx="60"
            cy="123.5"
            rx="31.5"
            ry="8.4"
            fill="none"
            stroke={STROKE}
            strokeWidth="1.4"
            strokeOpacity="0.32"
          />
          {/* Glossy curved acrylic rim highlight */}
          <path
            d="M 36 121.2 A 25 5.8 0 0 1 68 116.8"
            fill="none"
            stroke="#FFFFFF"
            strokeWidth="2.0"
            strokeLinecap="round"
            opacity="0.78"
          />
          {/* Soft shoe contact shadow on base */}
          <ellipse cx="60" cy="124.2" rx="20" ry="4.4" fill={`url(#${ids.shadow})`} />
        </g>
      ) : (
        /* Floor contact shadow directly under vinyl shoes */
        <ellipse cx="60" cy="125.2" rx="23" ry="5.4" fill={`url(#${ids.shadow})`} />
      )}

      {/* Articulated Figurine Body (horizontally flipped cleanly when facing left) */}
      <g transform={facingTransform}>
        {/* Feet / Shoes anchored on y=124 */}
        {renderFeet(palette)}

        {/* Upper Body Bob Group (Torso + Arms + Head + Companion) */}
        <g className="vinyl-body-bob" style={{ transformOrigin: '60px 112px' }}>
          {/* Stubby articulated vinyl arms */}
          {renderArms(palette, ids)}

          {/* Sculpted Matte-Vinyl Torso */}
          <g>
            <path
              d={TORSO_PATH}
              fill={`url(#${ids.outfit})`}
              stroke={STROKE}
              strokeWidth={SW}
              strokeLinejoin="round"
            />
            {/* Character-specific outfit tailoring (bold, clean, zero clutter) */}
            {renderOutfitDetails(normalizedId)}
            {/* Top-left matte-vinyl sculptural sheen on torso */}
            <path
              d="M 45.2 84.5 C 43 91.5 41.5 99.5 41.8 106.5"
              fill="none"
              stroke="#FFFFFF"
              strokeWidth="2.6"
              strokeLinecap="round"
              opacity="0.22"
            />
            {/* Soft neck cast-shadow under chin for unmistakable 2.5D head-over-body depth */}
            <ellipse cx="60" cy="79.5" rx="13.5" ry="4.5" fill="#2B3445" opacity="0.18" />
          </g>

          {/* Floating companion charm (GPT spirit puff) */}
          {renderCompanion(normalizedId)}

          {/* Articulated Head Group */}
          <g className="vinyl-head" style={{ transformOrigin: '60px 76px' }}>
            {/* 1. Back hair mass */}
            {renderBackHair(normalizedId, ids)}

            {/* 2. Back headwear / sculpted ears / horns */}
            {renderBackHeadwear(normalizedId, ids)}

            {/* 3. Subtle rounded vinyl side ears (hidden for hooded MiMo) */}
            {!palette.hideEars && (
              <g>
                <circle
                  cx="29.6"
                  cy="54.2"
                  r="4.6"
                  fill={`url(#${ids.skin})`}
                  stroke={STROKE}
                  strokeWidth={SW_FINE}
                />
                <circle
                  cx="90.4"
                  cy="54.2"
                  r="4.6"
                  fill={`url(#${ids.skin})`}
                  stroke={STROKE}
                  strokeWidth={SW_FINE}
                />
              </g>
            )}

            {/* 4. Plump Sculpted Porcelain Vinyl Head */}
            <path
              d="M 60 22 C 77.5 22 90.8 33.5 91 49.5 C 91.2 60.5 86.2 69.5 76.5 74.2 C 71.2 76.8 65.8 77.8 60 77.8 C 54.2 77.8 48.8 76.8 43.5 74.2 C 33.8 69.5 28.8 60.5 29 49.5 C 29.2 33.5 42.5 22 60 22 Z"
              fill={`url(#${ids.skin})`}
              stroke={STROKE}
              strokeWidth={SW}
              strokeLinejoin="round"
            />
            {/* Subtle top-left studio porcelain highlight */}
            <ellipse
              cx="45"
              cy="41"
              rx="10.5"
              ry="6.5"
              transform="rotate(-22 45 41)"
              fill="#FFFFFF"
              opacity="0.34"
            />
            {/* Soft warm cheek blush ovals */}
            <ellipse cx="40.8" cy="61.2" rx="5.6" ry="3.2" fill="#FCA5A5" opacity="0.42" />
            <ellipse cx="79.2" cy="61.2" rx="5.6" ry="3.2" fill="#FCA5A5" opacity="0.42" />
            <circle cx="38.8" cy="60.4" r="1.0" fill="#FFFFFF" opacity="0.52" />
            <circle cx="77.2" cy="60.4" r="1.0" fill="#FFFFFF" opacity="0.52" />

            {/* 5. Live Dynamic Facial Expression */}
            {renderFace(pose, palette.eyeLeft, palette.eyeRight)}

            {/* 6. Front Sculpted Hair Dome & Bangs + Satin Crescent Highlight */}
            {renderFrontHair(normalizedId, palette, ids)}

            {/* 7. Front Signature Headwear / Hairpins / Visor / Beret */}
            {renderFrontHeadwear(normalizedId)}
          </g>
        </g>
      </g>
    </g>
  );

  if (asSvgGroup) {
    return content;
  }

  const computedHeight = Math.round((size * 140) / 120);

  return (
    <svg
      viewBox="0 0 120 140"
      width={size}
      height={computedHeight}
      className={`vinyl-chibi-svg ${className}`.trim()}
      role="img"
      aria-label={normalizedId}
      style={{ display: 'block', overflow: 'visible', flexShrink: 0 }}
    >
      {content}
    </svg>
  );
}

export default VinylChibiAvatar;
