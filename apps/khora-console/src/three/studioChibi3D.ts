import * as THREE from 'three';

export type Chibi3DPose =
  | 'idle'
  | 'working'
  | 'walking'
  | 'sleeping'
  | 'blocked'
  | 'exhausted'
  | 'dragging';

export type Chibi3DMode = 'seated' | 'walking' | 'standing' | 'dragged';

export interface Chibi3DRig {
  readonly group: THREE.Group;
  readonly presetId: string;
  updateAnimation(mode: Chibi3DMode, pose: Chibi3DPose, elapsedSec: number, dtSec: number): void;
  dispose(): void;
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

type FaceExpressionKey =
  | 'normal'
  | 'working'
  | 'sleeping'
  | 'blocked'
  | 'exhausted'
  | 'dragging';

type BackHairStyle =
  | 'wavy_long'
  | 'fluffy_long'
  | 'smooth_bob'
  | 'layered_short'
  | 'twintails_cap'
  | 'ponytail_base'
  | 'fluffy_cloud'
  | 'hanfu_long';

type OutfitStyle =
  | 'maid_dress'
  | 'ribbon_dress'
  | 'capelet_dress'
  | 'hoodie'
  | 'tech_jacket'
  | 'star_capelet'
  | 'mandarin_tunic'
  | 'trench_coat'
  | 'stage_vest'
  | 'knit_sweater'
  | 'hanfu_cloak'
  | 'collegiate_skirt';

interface CharacterSpec {
  id: BuiltInPresetId;
  hairMain: string;
  hairBack: string;
  hairTips: string;
  bangColor?: string;
  eyeLeft: string;
  eyeRight: string;
  blushColor: string;
  outfitMain: string;
  outfitSecondary: string;
  sleeveColor: string;
  cuffColor: string;
  collarColor: string;
  accentColor: string;
  sockColor: string;
  shoeColor: string;
  shoeAccent: string;
  backHair: BackHairStyle;
  outfitStyle: OutfitStyle;
  hideEars?: boolean;
}

const SKIN_HEX = '#FFF0E5';
const SKIN_SHADE_HEX = '#FBD9C6';
const FACE_CANVAS_SIZE = 256;

const CHARACTER_SPECS: Record<BuiltInPresetId, CharacterSpec> = {
  deepseek: {
    id: 'deepseek',
    hairMain: '#2563EB',
    hairBack: '#1D4ED8',
    hairTips: '#60A5FA',
    eyeLeft: '#1D4ED8',
    eyeRight: '#1D4ED8',
    blushColor: '#FB7185',
    outfitMain: '#1E3A8A',
    outfitSecondary: '#FFFFFF',
    sleeveColor: '#1E40AF',
    cuffColor: '#FFFFFF',
    collarColor: '#FFFFFF',
    accentColor: '#38BDF8',
    sockColor: '#FFFFFF',
    shoeColor: '#1E3A8A',
    shoeAccent: '#FFFFFF',
    backHair: 'wavy_long',
    outfitStyle: 'maid_dress',
  },
  gpt: {
    id: 'gpt',
    hairMain: '#F8FAFC',
    hairBack: '#E2E8F0',
    hairTips: '#DDD6FE',
    eyeLeft: '#8B5CF6',
    eyeRight: '#8B5CF6',
    blushColor: '#FDA4AF',
    outfitMain: '#FFFFFF',
    outfitSecondary: '#ECFDF5',
    sleeveColor: '#F8FAFC',
    cuffColor: '#10B981',
    collarColor: '#10B981',
    accentColor: '#14B8A6',
    sockColor: '#ECFDF5',
    shoeColor: '#F8FAFC',
    shoeAccent: '#10B981',
    backHair: 'fluffy_long',
    outfitStyle: 'ribbon_dress',
  },
  claude: {
    id: 'claude',
    hairMain: '#EA580C',
    hairBack: '#C2410C',
    hairTips: '#FB923C',
    eyeLeft: '#D97706',
    eyeRight: '#D97706',
    blushColor: '#FB923C',
    outfitMain: '#FEF7ED',
    outfitSecondary: '#C2410C',
    sleeveColor: '#EA580C',
    cuffColor: '#FEF3C7',
    collarColor: '#FEF3C7',
    accentColor: '#F59E0B',
    sockColor: '#FEF7ED',
    shoeColor: '#78350F',
    shoeAccent: '#FDE68A',
    backHair: 'wavy_long',
    outfitStyle: 'capelet_dress',
  },
  gemini: {
    id: 'gemini',
    hairMain: '#6366F1',
    hairBack: '#4F46E5',
    hairTips: '#9333EA',
    eyeLeft: '#EC4899',
    eyeRight: '#F59E0B',
    blushColor: '#F472B6',
    outfitMain: '#312E81',
    outfitSecondary: '#1E1B4B',
    sleeveColor: '#4338CA',
    cuffColor: '#C4B5FD',
    collarColor: '#4338CA',
    accentColor: '#FBBF24',
    sockColor: '#EDE9FE',
    shoeColor: '#1E1B4B',
    shoeAccent: '#C084FC',
    backHair: 'wavy_long',
    outfitStyle: 'hoodie',
  },
  grok: {
    id: 'grok',
    hairMain: '#1E293B',
    hairBack: '#0F172A',
    hairTips: '#475569',
    bangColor: '#CBD5E1',
    eyeLeft: '#64748B',
    eyeRight: '#64748B',
    blushColor: '#FDA4AF',
    outfitMain: '#334155',
    outfitSecondary: '#0F172A',
    sleeveColor: '#475569',
    cuffColor: '#E2E8F0',
    collarColor: '#CBD5E1',
    accentColor: '#E2E8F0',
    sockColor: '#94A3B8',
    shoeColor: '#0F172A',
    shoeAccent: '#CBD5E1',
    backHair: 'layered_short',
    outfitStyle: 'tech_jacket',
  },
  kimi: {
    id: 'kimi',
    hairMain: '#1E3A8A',
    hairBack: '#0F172A',
    hairTips: '#2563EB',
    eyeLeft: '#3B82F6',
    eyeRight: '#3B82F6',
    blushColor: '#FB7185',
    outfitMain: '#1E3A8A',
    outfitSecondary: '#FEF3C7',
    sleeveColor: '#1E3A8A',
    cuffColor: '#FEF3C7',
    collarColor: '#FEF3C7',
    accentColor: '#FBBF24',
    sockColor: '#E0F2FE',
    shoeColor: '#0F172A',
    shoeAccent: '#FDE68A',
    backHair: 'smooth_bob',
    outfitStyle: 'star_capelet',
  },
  glm: {
    id: 'glm',
    hairMain: '#0284C7',
    hairBack: '#0369A1',
    hairTips: '#38BDF8',
    eyeLeft: '#0EA5E9',
    eyeRight: '#0EA5E9',
    blushColor: '#FDA4AF',
    outfitMain: '#FFFFFF',
    outfitSecondary: '#E2E8F0',
    sleeveColor: '#F8FAFC',
    cuffColor: '#0284C7',
    collarColor: '#0284C7',
    accentColor: '#22D3EE',
    sockColor: '#E0F2FE',
    shoeColor: '#F8FAFC',
    shoeAccent: '#0284C7',
    backHair: 'layered_short',
    outfitStyle: 'tech_jacket',
  },
  qwen: {
    id: 'qwen',
    hairMain: '#818CF8',
    hairBack: '#6366F1',
    hairTips: '#A5B4FC',
    eyeLeft: '#6366F1',
    eyeRight: '#6366F1',
    blushColor: '#F472B6',
    outfitMain: '#4F46E5',
    outfitSecondary: '#FFFFFF',
    sleeveColor: '#6366F1',
    cuffColor: '#FFFFFF',
    collarColor: '#FFFFFF',
    accentColor: '#3730A3',
    sockColor: '#FFFFFF',
    shoeColor: '#312E81',
    shoeAccent: '#FFFFFF',
    backHair: 'wavy_long',
    outfitStyle: 'mandarin_tunic',
  },
  minimax: {
    id: 'minimax',
    hairMain: '#FB7185',
    hairBack: '#F43F5E',
    hairTips: '#FB923C',
    eyeLeft: '#F97316',
    eyeRight: '#F97316',
    blushColor: '#FB7185',
    outfitMain: '#FFFBEB',
    outfitSecondary: '#FDE6B8',
    sleeveColor: '#FEF3C7',
    cuffColor: '#FB7185',
    collarColor: '#FFFBEB',
    accentColor: '#F43F5E',
    sockColor: '#FFF7ED',
    shoeColor: '#9F1239',
    shoeAccent: '#FFFBEB',
    backHair: 'layered_short',
    outfitStyle: 'trench_coat',
  },
  seed: {
    id: 'seed',
    hairMain: '#A855F7',
    hairBack: '#7E22CE',
    hairTips: '#06B6D4',
    eyeLeft: '#9333EA',
    eyeRight: '#9333EA',
    blushColor: '#F472B6',
    outfitMain: '#FFFFFF',
    outfitSecondary: '#A5F3FC',
    sleeveColor: '#F8FAFC',
    cuffColor: '#06B6D4',
    collarColor: '#06B6D4',
    accentColor: '#22D3EE',
    sockColor: '#F5F3FF',
    shoeColor: '#F8FAFC',
    shoeAccent: '#06B6D4',
    backHair: 'ponytail_base',
    outfitStyle: 'stage_vest',
  },
  llama: {
    id: 'llama',
    hairMain: '#FEFCE8',
    hairBack: '#E7E5E4',
    hairTips: '#F5F5F4',
    eyeLeft: '#8B5CF6',
    eyeRight: '#8B5CF6',
    blushColor: '#F9A8D4',
    outfitMain: '#FEFCE8',
    outfitSecondary: '#E7E5E4',
    sleeveColor: '#FAF7F0',
    cuffColor: '#3B82F6',
    collarColor: '#FEFCE8',
    accentColor: '#2563EB',
    sockColor: '#FEFCE8',
    shoeColor: '#D6D3D1',
    shoeAccent: '#2563EB',
    backHair: 'fluffy_cloud',
    outfitStyle: 'hoodie',
  },
  mistral: {
    id: 'mistral',
    hairMain: '#F59E0B',
    hairBack: '#D97706',
    hairTips: '#FCD34D',
    eyeLeft: '#D97706',
    eyeRight: '#D97706',
    blushColor: '#FB923C',
    outfitMain: '#FFF7ED',
    outfitSecondary: '#F97316',
    sleeveColor: '#F97316',
    cuffColor: '#FEF3C7',
    collarColor: '#FED7AA',
    accentColor: '#DC2626',
    sockColor: '#FFF7ED',
    shoeColor: '#9A3412',
    shoeAccent: '#FCD34D',
    backHair: 'fluffy_long',
    outfitStyle: 'knit_sweater',
  },
  hunyuan: {
    id: 'hunyuan',
    hairMain: '#1E293B',
    hairBack: '#0F172A',
    hairTips: '#7DD3FC',
    eyeLeft: '#0891B2',
    eyeRight: '#0891B2',
    blushColor: '#FB7185',
    outfitMain: '#334155',
    outfitSecondary: '#F8FAFC',
    sleeveColor: '#334155',
    cuffColor: '#F8FAFC',
    collarColor: '#F8FAFC',
    accentColor: '#DC2626',
    sockColor: '#F8FAFC',
    shoeColor: '#0F172A',
    shoeAccent: '#7DD3FC',
    backHair: 'hanfu_long',
    outfitStyle: 'hanfu_cloak',
  },
  mimo: {
    id: 'mimo',
    hairMain: '#F8FAFC',
    hairBack: '#E2E8F0',
    hairTips: '#CBD5E1',
    eyeLeft: '#F59E0B',
    eyeRight: '#F59E0B',
    blushColor: '#FB923C',
    outfitMain: '#FF6900',
    outfitSecondary: '#FFFFFF',
    sleeveColor: '#FF6900',
    cuffColor: '#FFFFFF',
    collarColor: '#FFFFFF',
    accentColor: '#FF6900',
    sockColor: '#FFFFFF',
    shoeColor: '#FFFFFF',
    shoeAccent: '#FF6900',
    backHair: 'twintails_cap',
    outfitStyle: 'hoodie',
    hideEars: true,
  },
  doubao: {
    id: 'doubao',
    hairMain: '#573B2D',
    hairBack: '#4A3125',
    hairTips: '#6D4C3D',
    eyeLeft: '#573B2D',
    eyeRight: '#573B2D',
    blushColor: '#FDA4AF',
    outfitMain: '#334155',
    outfitSecondary: '#38BDF8',
    sleeveColor: '#475569',
    cuffColor: '#FFFFFF',
    collarColor: '#FFFFFF',
    accentColor: '#38BDF8',
    sockColor: '#FFFFFF',
    shoeColor: '#4E342E',
    shoeAccent: '#7DD3FC',
    backHair: 'smooth_bob',
    outfitStyle: 'collegiate_skirt',
  },
};

function normalizePresetId(raw: string): BuiltInPresetId {
  const key = raw.trim().toLowerCase() as BuiltInPresetId;
  return key in CHARACTER_SPECS ? key : 'deepseek';
}

function poseToExpression(pose: Chibi3DPose, mode: Chibi3DMode): FaceExpressionKey {
  if (mode === 'dragged' || pose === 'dragging') return 'dragging';
  switch (pose) {
    case 'working':
      return 'working';
    case 'sleeping':
      return 'sleeping';
    case 'blocked':
      return 'blocked';
    case 'exhausted':
      return 'exhausted';
    case 'idle':
    case 'walking':
    default:
      return 'normal';
  }
}

// ==================== Zero-Allocation Cached Face CanvasTexture ====================

const FACE_TEXTURE_CACHE = new Map<string, THREE.CanvasTexture>();

function hexToRgba(hex: string, alpha: number): string {
  const clean = hex.replace('#', '');
  const full =
    clean.length === 3
      ? clean
          .split('')
          .map((c) => c + c)
          .join('')
      : clean;
  const num = Number.parseInt(full, 16);
  const r = (num >> 16) & 255;
  const g = (num >> 8) & 255;
  const b = num & 255;
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

function darkenHex(hex: string, factor: number): string {
  const c = new THREE.Color(hex);
  c.multiplyScalar(factor);
  return `#${c.getHexString()}`;
}

function lightenHex(hex: string, amount: number): string {
  const c = new THREE.Color(hex);
  c.lerp(new THREE.Color(0xffffff), amount);
  return `#${c.getHexString()}`;
}

function drawGlossyEye(
  ctx: CanvasRenderingContext2D,
  cx: number,
  cy: number,
  irisHex: string,
  variant: 'normal' | 'working' | 'blocked',
): void {
  const rx = variant === 'blocked' ? 25 : 23;
  const ry = variant === 'blocked' ? 28 : 27;

  // Soft upper lash shadow
  ctx.save();

  // White sclera oval
  ctx.beginPath();
  ctx.ellipse(cx, cy + 1, rx + 2, ry + 1, 0, 0, Math.PI * 2);
  ctx.fillStyle = '#FFFFFF';
  ctx.fill();

  // Clip to eye shape for glossy iris layers
  ctx.save();
  ctx.beginPath();
  ctx.ellipse(cx, cy + 1, rx, ry, 0, 0, Math.PI * 2);
  ctx.clip();

  // Iris gradient (rich deep top to luminous bottom)
  const irisGrad = ctx.createLinearGradient(cx, cy - ry, cx, cy + ry);
  irisGrad.addColorStop(0, darkenHex(irisHex, 0.42));
  irisGrad.addColorStop(0.45, irisHex);
  irisGrad.addColorStop(0.85, lightenHex(irisHex, 0.36));
  irisGrad.addColorStop(1, lightenHex(irisHex, 0.65));

  ctx.fillStyle = irisGrad;
  const irisScale = variant === 'blocked' ? 0.72 : 0.94;
  ctx.beginPath();
  ctx.ellipse(cx, cy + 2, rx * irisScale, ry * irisScale, 0, 0, Math.PI * 2);
  ctx.fill();

  // Deep pupil
  const pupilR = variant === 'blocked' ? 6.5 : 10.5;
  ctx.fillStyle = darkenHex(irisHex, 0.24);
  ctx.beginPath();
  ctx.ellipse(cx, cy + 2, pupilR, pupilR * 1.15, 0, 0, Math.PI * 2);
  ctx.fill();

  // Lower crescent luminous bounce
  ctx.fillStyle = lightenHex(irisHex, 0.72);
  ctx.globalAlpha = 0.75;
  ctx.beginPath();
  ctx.ellipse(cx, cy + ry * 0.52, rx * 0.52, ry * 0.24, 0, 0, Math.PI * 2);
  ctx.fill();
  ctx.globalAlpha = 1;

  // Primary big crisp anime catchlight (upper-left)
  ctx.fillStyle = '#FFFFFF';
  ctx.beginPath();
  ctx.ellipse(cx - 7.5, cy - 8.5, 7.2, 6.2, -0.3, 0, Math.PI * 2);
  ctx.fill();

  // Secondary tiny lower-right sparkle
  ctx.beginPath();
  ctx.arc(cx + 8, cy + 8.5, 3.2, 0, Math.PI * 2);
  ctx.fill();

  // Working sparkle 4-point star highlight
  if (variant === 'working') {
    ctx.fillStyle = '#FFFBEB';
    ctx.beginPath();
    const sx = cx + 6;
    const sy = cy - 9;
    ctx.moveTo(sx, sy - 6);
    ctx.lineTo(sx + 1.8, sy - 1.8);
    ctx.lineTo(sx + 6, sy);
    ctx.lineTo(sx + 1.8, sy + 1.8);
    ctx.lineTo(sx, sy + 6);
    ctx.lineTo(sx - 1.8, sy + 1.8);
    ctx.lineTo(sx - 6, sy);
    ctx.lineTo(sx - 1.8, sy - 1.8);
    ctx.closePath();
    ctx.fill();
  }

  ctx.restore();

  // Crisp upper eyelash arch
  ctx.strokeStyle = '#242938';
  ctx.lineWidth = 6.2;
  ctx.lineCap = 'round';
  ctx.beginPath();
  ctx.ellipse(cx, cy + 1, rx + 1.5, ry + 0.5, 0, Math.PI * 1.08, Math.PI * 1.92);
  ctx.stroke();

  // Cute outer lash flick
  const dir = cx < 128 ? -1 : 1;
  ctx.lineWidth = 4.4;
  ctx.beginPath();
  ctx.moveTo(cx + dir * (rx - 1), cy - 6);
  ctx.lineTo(cx + dir * (rx + 6.5), cy - 11.5);
  ctx.stroke();

  // Subtle lower lid accent
  ctx.strokeStyle = 'rgba(36, 41, 56, 0.35)';
  ctx.lineWidth = 2.2;
  ctx.beginPath();
  ctx.ellipse(cx, cy + 2, rx * 0.78, ry * 0.96, 0, Math.PI * 0.25, Math.PI * 0.75);
  ctx.stroke();

  ctx.restore();
}

function getFaceTexture(spec: CharacterSpec, expression: FaceExpressionKey): THREE.CanvasTexture {
  const key = `${spec.id}:${expression}`;
  const cached = FACE_TEXTURE_CACHE.get(key);
  if (cached) return cached;

  const canvas = document.createElement('canvas');
  canvas.width = FACE_CANVAS_SIZE;
  canvas.height = FACE_CANVAS_SIZE;
  const ctx = canvas.getContext('2d');

  if (ctx) {
    ctx.clearRect(0, 0, FACE_CANVAS_SIZE, FACE_CANVAS_SIZE);

    const leftEyeX = 76;
    const rightEyeX = 180;
    const eyeY = 128;

    // 1. Soft rosy cheek blush (always warm & adorable)
    const blushIntensity =
      expression === 'dragging' ? 0.58 : expression === 'exhausted' ? 0.24 : 0.42;
    for (const bx of [54, 202]) {
      const grad = ctx.createRadialGradient(bx, 162, 3, bx, 162, 26);
      grad.addColorStop(0, hexToRgba(spec.blushColor, blushIntensity));
      grad.addColorStop(0.55, hexToRgba(spec.blushColor, blushIntensity * 0.45));
      grad.addColorStop(1, hexToRgba(spec.blushColor, 0));
      ctx.fillStyle = grad;
      ctx.beginPath();
      ctx.ellipse(bx, 162, 26, 16, 0, 0, Math.PI * 2);
      ctx.fill();

      // Cute anime blush hatch marks on normal/dragging
      if (expression === 'dragging' || expression === 'normal' || expression === 'working') {
        ctx.strokeStyle = hexToRgba(spec.blushColor, expression === 'dragging' ? 0.65 : 0.32);
        ctx.lineWidth = 2.2;
        ctx.lineCap = 'round';
        for (const dx of [-6, 0, 6]) {
          ctx.beginPath();
          ctx.moveTo(bx + dx - 2, 165);
          ctx.lineTo(bx + dx + 2, 158);
          ctx.stroke();
        }
      }
    }

    // 2. Tiny cute anime nose dot
    ctx.fillStyle = 'rgba(180, 118, 96, 0.42)';
    ctx.beginPath();
    ctx.arc(128, 154, 2.2, 0, Math.PI * 2);
    ctx.fill();

    // 3. Eyes & Eyebrows per expression
    const browColor = darkenHex(spec.hairMain, 0.55);
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';

    if (expression === 'normal' || expression === 'working' || expression === 'blocked') {
      drawGlossyEye(ctx, leftEyeX, eyeY, spec.eyeLeft, expression);
      drawGlossyEye(ctx, rightEyeX, eyeY, spec.eyeRight, expression);

      // Eyebrows
      ctx.strokeStyle = browColor;
      ctx.lineWidth = 4.2;
      if (expression === 'normal') {
        ctx.beginPath();
        ctx.moveTo(leftEyeX - 14, 88);
        ctx.quadraticCurveTo(leftEyeX, 82, leftEyeX + 14, 88);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(rightEyeX - 14, 88);
        ctx.quadraticCurveTo(rightEyeX, 82, rightEyeX + 14, 88);
        ctx.stroke();
      } else if (expression === 'working') {
        // Focused cute determined brows
        ctx.beginPath();
        ctx.moveTo(leftEyeX - 15, 85);
        ctx.lineTo(leftEyeX + 13, 91);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(rightEyeX + 15, 85);
        ctx.lineTo(rightEyeX - 13, 91);
        ctx.stroke();
      } else {
        // Blocked: raised surprised brows
        ctx.beginPath();
        ctx.moveTo(leftEyeX - 14, 82);
        ctx.quadraticCurveTo(leftEyeX, 74, leftEyeX + 13, 80);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(rightEyeX - 13, 80);
        ctx.quadraticCurveTo(rightEyeX, 74, rightEyeX + 14, 82);
        ctx.stroke();
      }
    } else if (expression === 'sleeping') {
      // Closed happy dreaming eyelids (◡ ◡)
      ctx.strokeStyle = '#242938';
      ctx.lineWidth = 5.8;
      for (const ex of [leftEyeX, rightEyeX]) {
        ctx.beginPath();
        ctx.arc(ex, eyeY + 2, 19, Math.PI * 0.12, Math.PI * 0.88);
        ctx.stroke();
        // tiny downward lash ticks
        const dir = ex < 128 ? -1 : 1;
        ctx.lineWidth = 3.5;
        ctx.beginPath();
        ctx.moveTo(ex + dir * 18, eyeY + 11);
        ctx.lineTo(ex + dir * 23, eyeY + 15);
        ctx.stroke();
        ctx.lineWidth = 5.8;
      }
      // Relaxed soft brows
      ctx.strokeStyle = browColor;
      ctx.lineWidth = 3.6;
      ctx.beginPath();
      ctx.moveTo(leftEyeX - 12, 92);
      ctx.quadraticCurveTo(leftEyeX, 88, leftEyeX + 12, 93);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(rightEyeX - 12, 93);
      ctx.quadraticCurveTo(rightEyeX, 88, rightEyeX + 12, 92);
      ctx.stroke();
    } else if (expression === 'exhausted') {
      // Dizzy X_X eyes
      ctx.strokeStyle = '#242938';
      ctx.lineWidth = 6.2;
      for (const ex of [leftEyeX, rightEyeX]) {
        ctx.beginPath();
        ctx.moveTo(ex - 15, eyeY - 14);
        ctx.lineTo(ex + 15, eyeY + 14);
        ctx.moveTo(ex + 15, eyeY - 14);
        ctx.lineTo(ex - 15, eyeY + 14);
        ctx.stroke();
      }
      // Droopy tired brows
      ctx.strokeStyle = browColor;
      ctx.lineWidth = 3.8;
      ctx.beginPath();
      ctx.moveTo(leftEyeX - 14, 92);
      ctx.lineTo(leftEyeX + 12, 84);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(rightEyeX + 14, 92);
      ctx.lineTo(rightEyeX - 12, 84);
      ctx.stroke();
    } else {
      // Dragging: flustered > < squeezed eyes
      ctx.strokeStyle = '#242938';
      ctx.lineWidth = 6.2;
      // Left eye: '>'
      ctx.beginPath();
      ctx.moveTo(leftEyeX - 14, eyeY - 14);
      ctx.lineTo(leftEyeX + 14, eyeY + 1);
      ctx.lineTo(leftEyeX - 14, eyeY + 16);
      ctx.stroke();
      // Right eye: '<'
      ctx.beginPath();
      ctx.moveTo(rightEyeX + 14, eyeY - 14);
      ctx.lineTo(rightEyeX - 14, eyeY + 1);
      ctx.lineTo(rightEyeX + 14, eyeY + 16);
      ctx.stroke();

      // Flustered brows
      ctx.strokeStyle = browColor;
      ctx.lineWidth = 4;
      ctx.beginPath();
      ctx.moveTo(leftEyeX - 14, 88);
      ctx.lineTo(leftEyeX + 12, 95);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(rightEyeX + 14, 88);
      ctx.lineTo(rightEyeX - 12, 95);
      ctx.stroke();
    }

    // 4. Expressive cute mouth
    ctx.strokeStyle = '#523438';
    ctx.lineWidth = 4.0;
    if (expression === 'normal') {
      // Sweet gentle smile
      ctx.beginPath();
      ctx.arc(128, 170, 11, Math.PI * 0.18, Math.PI * 0.82);
      ctx.stroke();
    } else if (expression === 'working') {
      // Cute focused 'ω' cat-smile
      ctx.beginPath();
      ctx.moveTo(116, 174);
      ctx.quadraticCurveTo(122, 181, 128, 174);
      ctx.quadraticCurveTo(134, 181, 140, 174);
      ctx.stroke();
    } else if (expression === 'sleeping') {
      // Peaceful tiny 'o' breathing mouth
      ctx.fillStyle = '#F48B94';
      ctx.beginPath();
      ctx.ellipse(128, 176, 5.5, 6.5, 0, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = '#6B3E44';
      ctx.lineWidth = 2.6;
      ctx.stroke();
    } else if (expression === 'blocked') {
      // Surprised wavy '﹏' mouth
      ctx.beginPath();
      ctx.moveTo(114, 178);
      ctx.quadraticCurveTo(121, 171, 128, 178);
      ctx.quadraticCurveTo(135, 185, 142, 178);
      ctx.stroke();
    } else if (expression === 'exhausted') {
      // Tired little frown
      ctx.beginPath();
      ctx.arc(128, 187, 10, Math.PI * 1.18, Math.PI * 1.82);
      ctx.stroke();
    } else {
      // Dragging: cute flustered open '△' mouth
      ctx.fillStyle = '#FB7185';
      ctx.beginPath();
      ctx.moveTo(128, 170);
      ctx.quadraticCurveTo(138, 174, 136, 184);
      ctx.quadraticCurveTo(128, 188, 120, 184);
      ctx.quadraticCurveTo(118, 174, 128, 170);
      ctx.closePath();
      ctx.fill();
      ctx.strokeStyle = '#523438';
      ctx.lineWidth = 3.0;
      ctx.stroke();
    }
  }

  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  texture.needsUpdate = true;
  FACE_TEXTURE_CACHE.set(key, texture);
  return texture;
}

// ==================== Resource-Tracked Sculpture Helper ====================

interface MaterialOptions {
  roughness?: number;
  metalness?: number;
  emissive?: string;
  emissiveIntensity?: number;
  side?: THREE.Side;
}

class RigSculptor {
  readonly geometries: THREE.BufferGeometry[] = [];
  readonly materials: THREE.Material[] = [];
  private readonly matCache = new Map<string, THREE.MeshStandardMaterial>();

  trackGeo<T extends THREE.BufferGeometry>(geo: T): T {
    this.geometries.push(geo);
    return geo;
  }

  trackMat<T extends THREE.Material>(mat: T): T {
    this.materials.push(mat);
    return mat;
  }

  vinylMat(hex: string, opts: MaterialOptions = {}): THREE.MeshStandardMaterial {
    const roughness = opts.roughness ?? 0.48;
    const metalness = opts.metalness ?? 0.04;
    const emissive = opts.emissive ?? '';
    const emissiveIntensity = opts.emissiveIntensity ?? 0;
    const side = opts.side ?? THREE.FrontSide;
    const key = `${hex}|${roughness}|${metalness}|${emissive}|${emissiveIntensity}|${side}`;

    const existing = this.matCache.get(key);
    if (existing) return existing;

    const mat = new THREE.MeshStandardMaterial({
      color: hex,
      roughness,
      metalness,
      side,
      ...(emissive ? { emissive, emissiveIntensity } : {}),
    });
    this.matCache.set(key, mat);
    this.materials.push(mat);
    return mat;
  }

  mesh(
    geo: THREE.BufferGeometry,
    mat: THREE.Material,
    pos?: [number, number, number],
    rot?: [number, number, number],
    scale?: [number, number, number],
  ): THREE.Mesh {
    this.trackGeo(geo);
    const m = new THREE.Mesh(geo, mat);
    m.castShadow = true;
    m.receiveShadow = true;
    if (pos) m.position.set(pos[0], pos[1], pos[2]);
    if (rot) m.rotation.set(rot[0], rot[1], rot[2]);
    if (scale) m.scale.set(scale[0], scale[1], scale[2]);
    return m;
  }

  dispose(): void {
    for (const g of this.geometries) g.dispose();
    for (const m of this.materials) m.dispose();
    this.geometries.length = 0;
    this.materials.length = 0;
    this.matCache.clear();
  }
}

// ==================== Geometry Factories for Bespoke Accessories ====================

function createFourPointStarGeo(outerR: number, innerR: number, depth: number): THREE.ExtrudeGeometry {
  const shape = new THREE.Shape();
  for (let i = 0; i < 8; i++) {
    const angle = (i * Math.PI) / 4;
    const r = i % 2 === 0 ? outerR : innerR;
    const x = Math.cos(angle) * r;
    const y = Math.sin(angle) * r;
    if (i === 0) shape.moveTo(x, y);
    else shape.lineTo(x, y);
  }
  shape.closePath();
  const geo = new THREE.ExtrudeGeometry(shape, {
    depth,
    bevelEnabled: true,
    bevelThickness: depth * 0.35,
    bevelSize: outerR * 0.08,
    bevelSegments: 2,
  });
  geo.center();
  return geo;
}

function createCrescentGeo(radius: number, depth: number): THREE.ExtrudeGeometry {
  const shape = new THREE.Shape();
  const segments = 24;
  for (let i = 0; i <= segments; i++) {
    const t = -Math.PI * 0.72 + (i / segments) * Math.PI * 1.44;
    const x = Math.cos(t) * radius;
    const y = Math.sin(t) * radius;
    if (i === 0) shape.moveTo(x, y);
    else shape.lineTo(x, y);
  }
  for (let i = segments; i >= 0; i--) {
    const t = -Math.PI * 0.62 + (i / segments) * Math.PI * 1.24;
    const x = Math.cos(t) * (radius * 0.78) + radius * 0.34;
    const y = Math.sin(t) * (radius * 0.78);
    shape.lineTo(x, y);
  }
  shape.closePath();
  const geo = new THREE.ExtrudeGeometry(shape, {
    depth,
    bevelEnabled: true,
    bevelThickness: depth * 0.35,
    bevelSize: radius * 0.06,
    bevelSegments: 2,
  });
  geo.center();
  return geo;
}

function createDragonWingGeo(): THREE.ExtrudeGeometry {
  const shape = new THREE.Shape();
  shape.moveTo(0, 0);
  shape.quadraticCurveTo(0.08, 0.12, 0.22, 0.15);
  shape.quadraticCurveTo(0.18, 0.06, 0.24, -0.01);
  shape.quadraticCurveTo(0.14, -0.03, 0.14, -0.11);
  shape.quadraticCurveTo(0.06, -0.06, 0, -0.09);
  shape.closePath();
  const geo = new THREE.ExtrudeGeometry(shape, {
    depth: 0.016,
    bevelEnabled: true,
    bevelThickness: 0.008,
    bevelSize: 0.006,
    bevelSegments: 2,
  });
  return geo;
}

function createWhaleFinGeo(): THREE.ExtrudeGeometry {
  const shape = new THREE.Shape();
  shape.moveTo(0, 0);
  shape.quadraticCurveTo(0.04, 0.12, 0.15, 0.15);
  shape.quadraticCurveTo(0.14, 0.04, 0.06, -0.03);
  shape.closePath();
  return new THREE.ExtrudeGeometry(shape, {
    depth: 0.022,
    bevelEnabled: true,
    bevelThickness: 0.009,
    bevelSize: 0.008,
    bevelSegments: 2,
  });
}

function addCuteBow(
  sculptor: RigSculptor,
  parent: THREE.Object3D,
  colorHex: string,
  pos: [number, number, number],
  rot: [number, number, number],
  scale = 1,
): THREE.Group {
  const bow = new THREE.Group();
  bow.position.set(pos[0], pos[1], pos[2]);
  bow.rotation.set(rot[0], rot[1], rot[2]);
  bow.scale.setScalar(scale);

  const mat = sculptor.vinylMat(colorHex, { roughness: 0.44 });
  const leftLoop = sculptor.mesh(
    new THREE.SphereGeometry(0.038, 12, 10),
    mat,
    [-0.036, 0.006, 0],
    [0, 0, 0.28],
    [1.25, 0.78, 0.58],
  );
  const rightLoop = sculptor.mesh(
    new THREE.SphereGeometry(0.038, 12, 10),
    mat,
    [0.036, 0.006, 0],
    [0, 0, -0.28],
    [1.25, 0.78, 0.58],
  );
  const knot = sculptor.mesh(
    new THREE.SphereGeometry(0.022, 10, 8),
    mat,
    [0, 0, 0.008],
    undefined,
    [1.0, 0.9, 0.85],
  );
  const tailL = sculptor.mesh(
    new THREE.CapsuleGeometry(0.011, 0.042, 6, 8),
    mat,
    [-0.02, -0.036, -0.004],
    [0, 0, -0.26],
  );
  const tailR = sculptor.mesh(
    new THREE.CapsuleGeometry(0.011, 0.042, 6, 8),
    mat,
    [0.02, -0.036, -0.004],
    [0, 0, 0.26],
  );

  bow.add(leftLoop, rightLoop, knot, tailL, tailR);
  parent.add(bow);
  return bow;
}

// ==================== Hair & Head Builders ====================

interface SecondaryPivots {
  tailPivot: THREE.Group | null;
  leftWingPivot: THREE.Group | null;
  rightWingPivot: THREE.Group | null;
  orbitSpiritPivot: THREE.Group | null;
  bouncyPivots: THREE.Group[];
}

function buildSculptedHair(
  sculptor: RigSculptor,
  headPivot: THREE.Group,
  spec: CharacterSpec,
  secondary: SecondaryPivots,
): void {
  const hairMat = sculptor.vinylMat(spec.hairMain, { roughness: 0.42, metalness: 0.04 });
  const backMat = sculptor.vinylMat(spec.hairBack, { roughness: 0.45, metalness: 0.03 });
  const tipMat = sculptor.vinylMat(spec.hairTips, { roughness: 0.42, metalness: 0.04 });
  const bangMat = spec.bangColor
    ? sculptor.vinylMat(spec.bangColor, { roughness: 0.38, metalness: 0.08 })
    : hairMat;

  // 1. Sculpted Hair Crown Dome covering top, sides & upper back cleanly (zero bald spots)
  const crownGeo = new THREE.SphereGeometry(0.328, 28, 20, 0, Math.PI * 2, 0, Math.PI * 0.65);
  const crown = sculptor.mesh(
    crownGeo,
    hairMat,
    [0, 0.022, -0.014],
    [-0.14, 0, 0],
    [1.07, 0.99, 1.04],
  );
  headPivot.add(crown);

  // Rear skull volume dome to guarantee 100% solid 360-degree back coverage
  const rearShellGeo = new THREE.SphereGeometry(0.322, 24, 18);
  const rearShell = sculptor.mesh(
    rearShellGeo,
    backMat,
    [0, -0.015, -0.045],
    undefined,
    [1.06, 0.96, 0.98],
  );
  headPivot.add(rearShell);

  // 2. Front Sculpted 3D Bangs (7 overlapping rounded locks framing the forehead cleanly above eyes)
  const bangConfigs: Array<[number, number, number, number, number, number, number]> = [
    // [x, y, z, rotX, rotZ, rx, ry]
    [0.0, 0.165, 0.305, 0.24, 0.0, 0.068, 0.105],
    [-0.088, 0.16, 0.292, 0.22, 0.14, 0.064, 0.108],
    [0.088, 0.16, 0.292, 0.22, -0.14, 0.064, 0.108],
    [-0.172, 0.142, 0.254, 0.18, 0.28, 0.062, 0.116],
    [0.172, 0.142, 0.254, 0.18, -0.28, 0.062, 0.116],
    [-0.245, 0.105, 0.195, 0.12, 0.36, 0.058, 0.12],
    [0.245, 0.105, 0.195, 0.12, -0.36, 0.058, 0.12],
  ];

  for (let i = 0; i < bangConfigs.length; i++) {
    const [x, y, z, rx, rz, sx, sy] = bangConfigs[i];
    const useBangAccent = spec.bangColor && i <= 2;
    const tuft = sculptor.mesh(
      new THREE.SphereGeometry(1, 14, 12),
      useBangAccent ? bangMat : hairMat,
      [x, y, z],
      [rx, 0, rz],
      [sx, sy, 0.052],
    );
    headPivot.add(tuft);
  }

  // 3. Cute Cheek-Framing Side Locks (left & right hime locks)
  const sideLockLen =
    spec.backHair === 'smooth_bob' || spec.backHair === 'layered_short' ? 0.15 : 0.21;
  for (const side of [-1, 1]) {
    const lock = sculptor.mesh(
      new THREE.CapsuleGeometry(0.056, sideLockLen, 8, 12),
      spec.id === 'seed' || spec.id === 'hunyuan' ? tipMat : hairMat,
      [side * 0.292, -0.09, 0.112],
      [0.08, 0, side * 0.14],
      [0.86, 1.0, 0.85],
    );
    headPivot.add(lock);
  }

  // 4. Back Hair Sculpting by Style (adorable from behind at desks!)
  if (spec.backHair === 'wavy_long' || spec.backHair === 'fluffy_long' || spec.backHair === 'hanfu_long') {
    const count = 5;
    for (let i = 0; i < count; i++) {
      const frac = (i / (count - 1)) * 2 - 1; // -1 .. +1
      const angle = frac * 0.85;
      const x = Math.sin(angle) * 0.23;
      const z = -Math.cos(angle) * 0.24 - 0.04;
      const puffMat = i === 0 || i === count - 1 || spec.backHair === 'hanfu_long' ? tipMat : backMat;
      const upperLock = sculptor.mesh(
        new THREE.SphereGeometry(0.115, 14, 12),
        backMat,
        [x, -0.11, z],
        [0.14, 0, -frac * 0.18],
        [0.95, 1.32, 0.88],
      );
      const lowerCurl = sculptor.mesh(
        new THREE.SphereGeometry(0.095, 14, 12),
        puffMat,
        [x * 1.06, -0.25, z - 0.02],
        [0.24, 0, -frac * 0.24],
        [1.0, 1.12, 0.92],
      );
      headPivot.add(upperLock, lowerCurl);
    }
  } else if (spec.backHair === 'smooth_bob') {
    // Sleek curved rounded bob rim hugging the nape
    const bobRim = sculptor.mesh(
      new THREE.TorusGeometry(0.245, 0.082, 14, 26, Math.PI * 1.28),
      backMat,
      [0, -0.135, -0.055],
      [Math.PI / 2 + 0.18, 0, Math.PI * 0.86],
      [1.08, 1.0, 1.15],
    );
    headPivot.add(bobRim);
  } else if (spec.backHair === 'layered_short') {
    // Crisp spiky/tousled short rear tufts
    for (let i = -2; i <= 2; i++) {
      const tuft = sculptor.mesh(
        new THREE.ConeGeometry(0.072, 0.19, 10),
        i % 2 === 0 ? backMat : tipMat,
        [i * 0.1, -0.17, -0.25 + Math.abs(i) * 0.045],
        [Math.PI - 0.32, 0, i * 0.22],
      );
      headPivot.add(tuft);
    }
  } else if (spec.backHair === 'fluffy_cloud') {
    // Marshmallow-cream fluffy cloud puffs for Llama
    const cloudOffsets: Array<[number, number, number, number]> = [
      [0, 0.26, -0.05, 0.13],
      [-0.18, 0.2, -0.1, 0.12],
      [0.18, 0.2, -0.1, 0.12],
      [-0.26, 0.02, -0.16, 0.12],
      [0.26, 0.02, -0.16, 0.12],
      [-0.14, -0.14, -0.24, 0.125],
      [0.14, -0.14, -0.24, 0.125],
      [0, -0.17, -0.27, 0.13],
    ];
    for (const [cx, cy, cz, r] of cloudOffsets) {
      headPivot.add(sculptor.mesh(new THREE.SphereGeometry(r, 14, 12), hairMat, [cx, cy, cz]));
    }
  } else if (spec.backHair === 'ponytail_base') {
    // Sleek swept-back hair base + bouncy high side-ponytail for Seed
    const ponyPivot = new THREE.Group();
    ponyPivot.position.set(0.27, 0.16, -0.08);
    ponyPivot.rotation.set(0.08, 0.15, -0.35);

    const tieMat = sculptor.vinylMat('#22D3EE', {
      roughness: 0.22,
      metalness: 0.18,
      emissive: '#06B6D4',
      emissiveIntensity: 0.32,
    });
    ponyPivot.add(
      sculptor.mesh(new THREE.TorusGeometry(0.056, 0.018, 10, 20), tieMat, [0, 0, 0], [0.2, 1.2, 0]),
    );
    ponyPivot.add(
      sculptor.mesh(
        new THREE.SphereGeometry(0.105, 14, 12),
        hairMat,
        [0.09, -0.04, -0.03],
        [0, 0, -0.4],
        [1.15, 0.9, 0.9],
      ),
    );
    ponyPivot.add(
      sculptor.mesh(
        new THREE.CapsuleGeometry(0.075, 0.16, 8, 12),
        tipMat,
        [0.14, -0.19, -0.05],
        [0.12, 0, -0.18],
      ),
    );
    ponyPivot.add(
      sculptor.mesh(
        new THREE.ConeGeometry(0.068, 0.15, 12),
        tipMat,
        [0.16, -0.33, -0.06],
        [Math.PI, 0, -0.1],
      ),
    );

    headPivot.add(ponyPivot);
    secondary.bouncyPivots.push(ponyPivot);
  } else if (spec.backHair === 'twintails_cap') {
    // Silver-white twin-tails for MiMo sticking cleanly out from beneath the bunny hoodie!
    for (const side of [-1, 1]) {
      const twinPivot = new THREE.Group();
      twinPivot.position.set(side * 0.31, -0.04, -0.06);
      twinPivot.rotation.set(0.08, 0, side * 0.26);

      twinPivot.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.048, 0.015, 10, 18),
          sculptor.vinylMat('#FF6900', { roughness: 0.38 }),
          [0, 0, 0],
          [0, Math.PI / 2, 0],
        ),
      );
      twinPivot.add(
        sculptor.mesh(
          new THREE.CapsuleGeometry(0.072, 0.16, 8, 12),
          hairMat,
          [side * 0.065, -0.11, -0.02],
          [0.1, 0, side * 0.22],
        ),
      );
      twinPivot.add(
        sculptor.mesh(
          new THREE.ConeGeometry(0.068, 0.14, 12),
          tipMat,
          [side * 0.1, -0.25, -0.03],
          [Math.PI, 0, side * 0.18],
        ),
      );

      headPivot.add(twinPivot);
      secondary.bouncyPivots.push(twinPivot);
    }
  }
}

// ==================== Character-Specific Headwear, Ears, Horns & Hats ====================

function buildCharacterHeadAccessories(
  sculptor: RigSculptor,
  headPivot: THREE.Group,
  spec: CharacterSpec,
  secondary: SecondaryPivots,
): void {
  switch (spec.id) {
    case 'deepseek': {
      // Crisp white 3D ruffled maid headband
      const whiteMat = sculptor.vinylMat('#FFFFFF', { roughness: 0.44 });
      const band = sculptor.mesh(
        new THREE.TorusGeometry(0.326, 0.026, 12, 28, Math.PI * 1.06),
        whiteMat,
        [0, 0.04, 0.04],
        [0.18, 0, -0.09],
        [1.05, 0.98, 1.0],
      );
      headPivot.add(band);

      // Cute sculpted lace ruffle beads along the top arc
      for (let i = -4; i <= 4; i++) {
        const theta = Math.PI / 2 + i * 0.24;
        const rx = Math.cos(theta) * 0.35;
        const ry = Math.sin(theta) * 0.345 + 0.04;
        headPivot.add(
          sculptor.mesh(
            new THREE.SphereGeometry(0.028, 10, 8),
            whiteMat,
            [rx, ry, 0.085],
            undefined,
            [1.1, 0.85, 0.65],
          ),
        );
      }

      // Twin navy-and-white 3D whale-fin side ears
      const finMat = sculptor.vinylMat('#1E3A8A', { roughness: 0.42 });
      const finInnerMat = sculptor.vinylMat('#E0F2FE', { roughness: 0.45 });
      for (const side of [-1, 1]) {
        const finGroup = new THREE.Group();
        finGroup.position.set(side * 0.305, 0.11, 0.01);
        finGroup.rotation.set(0.05, side > 0 ? 0.25 : Math.PI - 0.25, 0.12);

        finGroup.add(sculptor.mesh(createWhaleFinGeo(), finMat, [0, 0, -0.011]));
        finGroup.add(
          sculptor.mesh(
            createWhaleFinGeo(),
            finInnerMat,
            [0.015, 0.015, 0.008],
            undefined,
            [0.65, 0.65, 0.5],
          ),
        );
        headPivot.add(finGroup);
        secondary.bouncyPivots.push(finGroup);
      }
      break;
    }

    case 'gpt': {
      // Twin sculpted curved ivory-lavender 3D dragon horns
      const hornMat = sculptor.vinylMat('#EDE9FE', { roughness: 0.34, metalness: 0.08 });
      const hornTipMat = sculptor.vinylMat('#C4B5FD', { roughness: 0.3, metalness: 0.12 });
      for (const side of [-1, 1]) {
        const curve = new THREE.CatmullRomCurve3([
          new THREE.Vector3(side * 0.17, 0.24, 0.04),
          new THREE.Vector3(side * 0.24, 0.34, 0.02),
          new THREE.Vector3(side * 0.27, 0.44, -0.03),
          new THREE.Vector3(side * 0.22, 0.51, -0.07),
        ]);
        const tube = sculptor.mesh(new THREE.TubeGeometry(curve, 16, 0.032, 10, false), hornMat);
        headPivot.add(tube);
        // Tapered glossy horn tip
        headPivot.add(
          sculptor.mesh(
            new THREE.ConeGeometry(0.031, 0.08, 10),
            hornTipMat,
            [side * 0.215, 0.53, -0.08],
            [-0.45, 0, side * 0.35],
          ),
        );
      }
      break;
    }

    case 'claude': {
      // Sculpted 3D terracotta sunflower + dark espresso ribbon bow on right temple (-X viewer-left)
      const flowerGroup = new THREE.Group();
      flowerGroup.position.set(-0.24, 0.21, 0.17);
      flowerGroup.rotation.set(-0.25, -0.58, 0.32);

      const centerMat = sculptor.vinylMat('#78350F', { roughness: 0.52 });
      const petalMat = sculptor.vinylMat('#F59E0B', { roughness: 0.42 });
      const petalWarmMat = sculptor.vinylMat('#EA580C', { roughness: 0.44 });

      flowerGroup.add(
        sculptor.mesh(
          new THREE.SphereGeometry(0.042, 12, 10),
          centerMat,
          [0, 0, 0.012],
          undefined,
          [1, 1, 0.55],
        ),
      );
      const petalCount = 10;
      for (let i = 0; i < petalCount; i++) {
        const a = (i / petalCount) * Math.PI * 2;
        flowerGroup.add(
          sculptor.mesh(
            new THREE.SphereGeometry(0.026, 10, 8),
            i % 2 === 0 ? petalMat : petalWarmMat,
            [Math.cos(a) * 0.056, Math.sin(a) * 0.056, 0],
            [0, 0, a],
            [1.45, 0.62, 0.45],
          ),
        );
      }
      addCuteBow(sculptor, flowerGroup, '#451A03', [-0.04, -0.055, -0.01], [0, 0, 0.45], 0.95);
      headPivot.add(flowerGroup);
      break;
    }

    case 'gemini': {
      // Twin plush 3D cat ears with soft pink inner cones
      const earMat = sculptor.vinylMat('#4F46E5', { roughness: 0.46 });
      const innerMat = sculptor.vinylMat('#F472B6', { roughness: 0.48 });
      for (const side of [-1, 1]) {
        const earGroup = new THREE.Group();
        earGroup.position.set(side * 0.21, 0.28, 0.03);
        earGroup.rotation.set(0.14, side * 0.18, -side * 0.26);

        earGroup.add(
          sculptor.mesh(
            new THREE.ConeGeometry(0.088, 0.19, 14),
            earMat,
            [0, 0.06, 0],
            undefined,
            [1.0, 1.0, 0.68],
          ),
        );
        earGroup.add(
          sculptor.mesh(
            new THREE.ConeGeometry(0.052, 0.125, 12),
            innerMat,
            [0, 0.05, 0.025],
            undefined,
            [1.0, 1.0, 0.5],
          ),
        );
        headPivot.add(earGroup);
        secondary.bouncyPivots.push(earGroup);
      }

      // 3D golden 4-point diamond star hairclip
      const goldMat = sculptor.vinylMat('#FBBF24', {
        roughness: 0.24,
        metalness: 0.45,
        emissive: '#F59E0B',
        emissiveIntensity: 0.25,
      });
      headPivot.add(
        sculptor.mesh(
          createFourPointStarGeo(0.068, 0.024, 0.016),
          goldMat,
          [0.21, 0.16, 0.25],
          [-0.2, 0.55, 0.15],
        ),
      );
      break;
    }

    case 'grok': {
      // Glossy black 3D futuristic visor sunglasses perched on forehead
      const visorGroup = new THREE.Group();
      visorGroup.position.set(0, 0.175, 0.295);
      visorGroup.rotation.set(-0.26, 0, 0);

      const lensMat = sculptor.vinylMat('#090D16', { roughness: 0.12, metalness: 0.45 });
      const frameMat = sculptor.vinylMat('#CBD5E1', { roughness: 0.24, metalness: 0.65 });

      // Sleek wrap-around dual lenses
      for (const side of [-1, 1]) {
        visorGroup.add(
          sculptor.mesh(
            new THREE.BoxGeometry(0.155, 0.078, 0.028),
            lensMat,
            [side * 0.092, 0, -0.015],
            [0, -side * 0.22, 0],
          ),
        );
        // Silver temple arms
        visorGroup.add(
          sculptor.mesh(
            new THREE.BoxGeometry(0.02, 0.024, 0.24),
            frameMat,
            [side * 0.185, 0.008, -0.14],
            [0, -side * 0.1, 0],
          ),
        );
      }
      // Metallic top brow bar & nose bridge
      visorGroup.add(
        sculptor.mesh(new THREE.BoxGeometry(0.35, 0.018, 0.024), frameMat, [0, 0.04, 0]),
      );
      visorGroup.add(
        sculptor.mesh(new THREE.BoxGeometry(0.045, 0.02, 0.024), frameMat, [0, 0.004, 0.006]),
      );
      headPivot.add(visorGroup);
      break;
    }

    case 'kimi': {
      // Golden 3D crescent moon hairclip + mini star stud
      const goldMat = sculptor.vinylMat('#FBBF24', {
        roughness: 0.22,
        metalness: 0.5,
        emissive: '#F59E0B',
        emissiveIntensity: 0.22,
      });
      headPivot.add(
        sculptor.mesh(
          createCrescentGeo(0.068, 0.016),
          goldMat,
          [-0.21, 0.17, 0.245],
          [-0.22, -0.55, 0.25],
        ),
      );
      headPivot.add(
        sculptor.mesh(
          createFourPointStarGeo(0.032, 0.012, 0.012),
          goldMat,
          [-0.14, 0.23, 0.275],
          [-0.25, -0.35, 0],
        ),
      );
      break;
    }

    case 'glm': {
      // Twin crisp azure-blue 3D side-buns + glowing cyan halo ring clips
      const bunMat = sculptor.vinylMat('#0284C7', { roughness: 0.42 });
      const haloMat = sculptor.vinylMat('#22D3EE', {
        roughness: 0.2,
        metalness: 0.15,
        emissive: '#38BDF8',
        emissiveIntensity: 0.65,
      });
      for (const side of [-1, 1]) {
        const bunGroup = new THREE.Group();
        bunGroup.position.set(side * 0.315, 0.21, -0.03);
        bunGroup.add(sculptor.mesh(new THREE.SphereGeometry(0.105, 16, 14), bunMat));
        bunGroup.add(
          sculptor.mesh(
            new THREE.TorusGeometry(0.12, 0.015, 10, 24),
            haloMat,
            [side * 0.01, 0, 0],
            [0.2, Math.PI / 2 - side * 0.35, 0],
          ),
        );
        headPivot.add(bunGroup);
        secondary.bouncyPivots.push(bunGroup);
      }
      break;
    }

    case 'qwen': {
      // Tilted royal-blue 3D beret with crisp white star badge
      const beretGroup = new THREE.Group();
      beretGroup.position.set(-0.06, 0.295, 0.01);
      beretGroup.rotation.set(0.08, 0, 0.26);

      const beretMat = sculptor.vinylMat('#3730A3', { roughness: 0.55 });
      const trimMat = sculptor.vinylMat('#1E1B4B', { roughness: 0.52 });
      const starMat = sculptor.vinylMat('#FFFFFF', { roughness: 0.3, emissive: '#E0E7FF', emissiveIntensity: 0.2 });

      beretGroup.add(
        sculptor.mesh(
          new THREE.SphereGeometry(0.245, 22, 16),
          beretMat,
          [0, 0.035, 0],
          undefined,
          [1.15, 0.42, 1.12],
        ),
      );
      beretGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.215, 0.025, 10, 24),
          trimMat,
          [0, -0.025, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      beretGroup.add(
        sculptor.mesh(new THREE.CapsuleGeometry(0.016, 0.045, 6, 8), trimMat, [0, 0.14, -0.01], [0.2, 0, -0.15]),
      );
      beretGroup.add(
        sculptor.mesh(
          createFourPointStarGeo(0.048, 0.018, 0.012),
          starMat,
          [0.09, 0.045, 0.235],
          [-0.2, 0.35, 0],
        ),
      );
      headPivot.add(beretGroup);

      // Cute sculpted 3D side braid draping over left shoulder (+X)
      const braidMat = sculptor.vinylMat('#818CF8', { roughness: 0.44 });
      const braidPivot = new THREE.Group();
      braidPivot.position.set(0.285, -0.04, 0.09);
      for (let i = 0; i < 5; i++) {
        braidPivot.add(
          sculptor.mesh(
            new THREE.SphereGeometry(0.044 - i * 0.004, 12, 10),
            braidMat,
            [i % 2 === 0 ? 0.008 : -0.008, -i * 0.056, i * 0.012],
            undefined,
            [1.0, 0.9, 0.85],
          ),
        );
      }
      addCuteBow(sculptor, braidPivot, '#FFFFFF', [0, -0.26, 0.06], [0, 0.3, 0], 0.65);
      headPivot.add(braidPivot);
      secondary.bouncyPivots.push(braidPivot);
      break;
    }

    case 'minimax': {
      // Cream-and-coral 3D peaked newsboy cap with mini bow
      const capGroup = new THREE.Group();
      capGroup.position.set(0.02, 0.275, 0.02);
      capGroup.rotation.set(-0.08, 0, -0.12);

      const creamMat = sculptor.vinylMat('#FFFBEB', { roughness: 0.54 });
      const coralMat = sculptor.vinylMat('#FB7185', { roughness: 0.48 });

      // Puffy newsboy crown
      capGroup.add(
        sculptor.mesh(
          new THREE.SphereGeometry(0.275, 22, 16),
          creamMat,
          [0, 0.05, -0.02],
          undefined,
          [1.08, 0.52, 1.08],
        ),
      );
      // Coral cap band
      capGroup.add(
        sculptor.mesh(
          new THREE.CylinderGeometry(0.268, 0.275, 0.045, 24),
          coralMat,
          [0, -0.015, -0.01],
        ),
      );
      // Top button
      capGroup.add(sculptor.mesh(new THREE.SphereGeometry(0.026, 10, 8), coralMat, [0, 0.195, -0.02]));
      // Peaked curved visor brim extending forward (+Z)
      capGroup.add(
        sculptor.mesh(
          new THREE.CylinderGeometry(0.24, 0.26, 0.022, 22, 1, false, -Math.PI * 0.42, Math.PI * 0.84),
          coralMat,
          [0, -0.032, 0.095],
          [0.16, 0, 0],
          [1.0, 1.0, 1.12],
        ),
      );
      addCuteBow(sculptor, capGroup, '#F43F5E', [0.23, 0.01, 0.14], [0, 0.9, 0.15], 0.85);
      headPivot.add(capGroup);
      break;
    }

    case 'seed': {
      // Glossy cyan geometric hairpin on left temple to complement the side-ponytail
      const cyanMat = sculptor.vinylMat('#22D3EE', {
        roughness: 0.24,
        metalness: 0.2,
        emissive: '#06B6D4',
        emissiveIntensity: 0.25,
      });
      headPivot.add(
        sculptor.mesh(new THREE.CapsuleGeometry(0.014, 0.065, 6, 8), cyanMat, [-0.2, 0.17, 0.25], [0, -0.5, 1.2]),
      );
      headPivot.add(
        sculptor.mesh(new THREE.CapsuleGeometry(0.014, 0.052, 6, 8), cyanMat, [-0.18, 0.2, 0.26], [0, -0.5, 1.2]),
      );
      break;
    }

    case 'llama': {
      // Tall cute plush 3D llama ears with soft pink insides
      const earMat = sculptor.vinylMat('#FEFCE8', { roughness: 0.56 });
      const innerMat = sculptor.vinylMat('#F9A8D4', { roughness: 0.52 });
      for (const side of [-1, 1]) {
        const earGroup = new THREE.Group();
        earGroup.position.set(side * 0.19, 0.29, -0.01);
        earGroup.rotation.set(-0.08, side * 0.14, -side * 0.24);

        earGroup.add(
          sculptor.mesh(
            new THREE.CapsuleGeometry(0.058, 0.17, 10, 12),
            earMat,
            [0, 0.11, 0],
            undefined,
            [0.95, 1.0, 0.62],
          ),
        );
        earGroup.add(
          sculptor.mesh(
            new THREE.CapsuleGeometry(0.032, 0.115, 8, 10),
            innerMat,
            [0, 0.1, 0.025],
            undefined,
            [0.95, 1.0, 0.42],
          ),
        );
        headPivot.add(earGroup);
        secondary.bouncyPivots.push(earGroup);
      }

      // Blue ∞ infinity hairpin on right temple
      const infMat = sculptor.vinylMat('#2563EB', { roughness: 0.3, metalness: 0.18 });
      const infGroup = new THREE.Group();
      infGroup.position.set(-0.2, 0.17, 0.255);
      infGroup.rotation.set(-0.2, -0.55, 0.18);
      infGroup.add(sculptor.mesh(new THREE.TorusGeometry(0.026, 0.009, 8, 16), infMat, [-0.024, 0, 0]));
      infGroup.add(sculptor.mesh(new THREE.TorusGeometry(0.026, 0.009, 8, 16), infMat, [0.024, 0, 0]));
      headPivot.add(infGroup);
      break;
    }

    case 'mistral': {
      // Sculpted crimson-amber 3D French beret tilted jauntily
      const beretGroup = new THREE.Group();
      beretGroup.position.set(0.07, 0.295, 0.01);
      beretGroup.rotation.set(0.06, 0, -0.28);

      const beretMat = sculptor.vinylMat('#DC2626', { roughness: 0.56 });
      const stripeMat = sculptor.vinylMat('#F59E0B', { roughness: 0.52 });

      beretGroup.add(
        sculptor.mesh(
          new THREE.SphereGeometry(0.255, 22, 16),
          beretMat,
          [0, 0.038, 0],
          undefined,
          [1.16, 0.42, 1.12],
        ),
      );
      beretGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.225, 0.026, 10, 24),
          stripeMat,
          [0, -0.022, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      beretGroup.add(
        sculptor.mesh(
          new THREE.CapsuleGeometry(0.016, 0.05, 6, 8),
          beretMat,
          [0, 0.145, 0],
          [0.12, 0, 0.2],
        ),
      );
      headPivot.add(beretGroup);
      break;
    }

    case 'hunyuan': {
      // Top ink-navy Hanfu chignon bun + golden jade hairpin
      const bunMat = sculptor.vinylMat('#1E293B', { roughness: 0.42 });
      const goldMat = sculptor.vinylMat('#FBBF24', { roughness: 0.22, metalness: 0.55 });
      const jadeMat = sculptor.vinylMat('#22D3EE', {
        roughness: 0.2,
        metalness: 0.1,
        emissive: '#0891B2',
        emissiveIntensity: 0.28,
      });

      const bunGroup = new THREE.Group();
      bunGroup.position.set(0, 0.315, -0.06);
      bunGroup.add(sculptor.mesh(new THREE.SphereGeometry(0.095, 14, 12), bunMat));
      // Golden hairpin piercing diagonally through the bun
      bunGroup.add(
        sculptor.mesh(new THREE.CylinderGeometry(0.008, 0.006, 0.34, 8), goldMat, [0, 0.01, 0], [0, 0, 1.25]),
      );
      // Jade ornament & crimson tassel tip
      bunGroup.add(sculptor.mesh(new THREE.SphereGeometry(0.028, 12, 10), jadeMat, [-0.155, 0.06, 0.01]));
      bunGroup.add(
        sculptor.mesh(
          new THREE.CapsuleGeometry(0.011, 0.05, 6, 8),
          sculptor.vinylMat('#DC2626', { roughness: 0.5 }),
          [-0.175, 0.01, 0.015],
        ),
      );
      headPivot.add(bunGroup);
      break;
    }

    case 'mimo': {
      // Bright orange (#FF6900) & white 3D bunny-ear hoodie cap enveloping head crown
      const orangeMat = sculptor.vinylMat('#FF6900', { roughness: 0.48 });
      const whiteMat = sculptor.vinylMat('#FFFFFF', { roughness: 0.48 });

      const hoodCap = sculptor.mesh(
        new THREE.SphereGeometry(0.342, 26, 18, 0, Math.PI * 2, 0, Math.PI * 0.68),
        orangeMat,
        [0, 0.026, -0.022],
        [-0.22, 0, 0],
        [1.09, 1.02, 1.08],
      );
      headPivot.add(hoodCap);

      // White hoodie face-opening trim rim
      headPivot.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.315, 0.024, 12, 28, Math.PI * 1.18),
          whiteMat,
          [0, 0.02, 0.145],
          [0.08, 0, -0.28],
          [1.06, 0.98, 1.0],
        ),
      );

      // Tall orange & white 3D bunny ears (right ear playfully bent forward!)
      for (const side of [-1, 1]) {
        const earPivot = new THREE.Group();
        earPivot.position.set(side * 0.165, 0.315, -0.01);
        earPivot.rotation.set(side < 0 ? 0.38 : -0.04, 0, -side * 0.22);

        earPivot.add(
          sculptor.mesh(
            new THREE.CapsuleGeometry(0.064, 0.22, 10, 12),
            orangeMat,
            [0, 0.14, 0],
            undefined,
            [0.95, 1.0, 0.62],
          ),
        );
        earPivot.add(
          sculptor.mesh(
            new THREE.CapsuleGeometry(0.036, 0.15, 8, 10),
            whiteMat,
            [0, 0.135, 0.026],
            undefined,
            [0.95, 1.0, 0.45],
          ),
        );
        headPivot.add(earPivot);
        secondary.bouncyPivots.push(earPivot);
      }
      break;
    }

    case 'doubao': {
      // Cute sky-blue hairclip on neat chestnut bob
      const clipMat = sculptor.vinylMat('#38BDF8', { roughness: 0.32, metalness: 0.1 });
      headPivot.add(
        sculptor.mesh(
          new THREE.CapsuleGeometry(0.015, 0.055, 6, 8),
          clipMat,
          [-0.21, 0.16, 0.25],
          [0, -0.5, 1.28],
        ),
      );
      break;
    }
  }
}

// ==================== Torso, Outfits, Tails, Wings & Companion ====================

function buildTorsoOutfit(
  sculptor: RigSculptor,
  torsoGroup: THREE.Group,
  pelvisGroup: THREE.Group,
  spec: CharacterSpec,
  secondary: SecondaryPivots,
): void {
  const mainMat = sculptor.vinylMat(spec.outfitMain, { roughness: 0.5 });
  const secMat = sculptor.vinylMat(spec.outfitSecondary, { roughness: 0.5 });
  const collarMat = sculptor.vinylMat(spec.collarColor, { roughness: 0.48 });
  const accentMat = sculptor.vinylMat(spec.accentColor, { roughness: 0.42 });

  // Base sculpted plump Nendoroid torso/dress (y = 0.0 .. 0.28 relative to pelvis -> world 0.28 .. 0.56)
  const isSkirted =
    spec.outfitStyle === 'maid_dress' ||
    spec.outfitStyle === 'ribbon_dress' ||
    spec.outfitStyle === 'capelet_dress' ||
    spec.outfitStyle === 'star_capelet' ||
    spec.outfitStyle === 'mandarin_tunic' ||
    spec.outfitStyle === 'trench_coat' ||
    spec.outfitStyle === 'hanfu_cloak' ||
    spec.outfitStyle === 'collegiate_skirt';

  if (spec.outfitStyle === 'collegiate_skirt') {
    // Doubao: charcoal sweater top + sky-blue pleated skirt
    torsoGroup.add(
      sculptor.mesh(new THREE.CylinderGeometry(0.125, 0.15, 0.155, 20), mainMat, [0, 0.2, 0]),
    );
    torsoGroup.add(
      sculptor.mesh(new THREE.CylinderGeometry(0.148, 0.202, 0.135, 20), secMat, [0, 0.065, 0]),
    );
    // Subtle 3D skirt pleats
    for (let i = 0; i < 12; i++) {
      const a = (i / 12) * Math.PI * 2;
      torsoGroup.add(
        sculptor.mesh(
          new THREE.BoxGeometry(0.022, 0.12, 0.026),
          secMat,
          [Math.cos(a) * 0.172, 0.065, Math.sin(a) * 0.172],
          [0, -a, 0],
        ),
      );
    }
  } else if (spec.outfitStyle === 'stage_vest') {
    // Seed: white futuristic vest + cyan-tinted pleated under-skirt
    torsoGroup.add(
      sculptor.mesh(new THREE.CylinderGeometry(0.128, 0.152, 0.16, 20), mainMat, [0, 0.195, 0]),
    );
    torsoGroup.add(
      sculptor.mesh(new THREE.CylinderGeometry(0.15, 0.196, 0.125, 20), secMat, [0, 0.062, 0]),
    );
    torsoGroup.add(
      sculptor.mesh(
        new THREE.TorusGeometry(0.154, 0.015, 8, 22),
        sculptor.vinylMat('#22D3EE', { roughness: 0.25, emissive: '#06B6D4', emissiveIntensity: 0.3 }),
        [0, 0.12, 0],
        [Math.PI / 2, 0, 0],
      ),
    );
  } else {
    // Classic cute flared dress / hoodie / coat silhouette
    const topR = isSkirted ? 0.128 : 0.138;
    const botR = isSkirted ? 0.205 : 0.178;
    torsoGroup.add(
      sculptor.mesh(new THREE.CylinderGeometry(topR, botR, 0.275, 22), mainMat, [0, 0.138, 0]),
    );
  }

  // Solid bottom cap so looking from below never shows a hollow shell
  torsoGroup.add(
    sculptor.mesh(
      new THREE.SphereGeometry(isSkirted ? 0.185 : 0.162, 16, 10),
      spec.outfitStyle === 'collegiate_skirt' || spec.outfitStyle === 'stage_vest' ? secMat : mainMat,
      [0, 0.018, 0],
      undefined,
      [1, 0.35, 1],
    ),
  );

  // Soft shoulder cap dome
  torsoGroup.add(
    sculptor.mesh(
      new THREE.SphereGeometry(0.138, 16, 12),
      mainMat,
      [0, 0.255, 0],
      undefined,
      [1.15, 0.45, 0.96],
    ),
  );

  // Cute collar ring around neck
  torsoGroup.add(
    sculptor.mesh(
      new THREE.TorusGeometry(0.112, 0.025, 10, 22),
      collarMat,
      [0, 0.268, 0.008],
      [Math.PI / 2 + 0.1, 0, 0],
    ),
  );

  // Outfit-specific 3D details!
  switch (spec.id) {
    case 'deepseek': {
      // Crisp white maid apron panel + sky-blue ribbon bow
      torsoGroup.add(
        sculptor.mesh(
          new THREE.CylinderGeometry(0.132, 0.209, 0.22, 16, 1, false, -0.58, 1.16),
          secMat,
          [0, 0.115, 0.006],
        ),
      );
      torsoGroup.add(
        sculptor.mesh(new THREE.TorusGeometry(0.166, 0.016, 8, 22), secMat, [0, 0.145, 0], [Math.PI / 2, 0, 0]),
      );
      addCuteBow(sculptor, torsoGroup, '#38BDF8', [0, 0.235, 0.142], [0, 0, 0], 0.95);
      addCuteBow(sculptor, torsoGroup, '#FFFFFF', [0, 0.135, -0.175], [0, Math.PI, 0], 1.1);

      // Curved 3D navy whale tail attached to lower back (sways gently!)
      const tailPivot = new THREE.Group();
      tailPivot.position.set(0, 0.06, -0.165);
      const whaleMat = sculptor.vinylMat('#1E3A8A', { roughness: 0.42 });
      const curve = new THREE.CatmullRomCurve3([
        new THREE.Vector3(0, 0, 0),
        new THREE.Vector3(0, -0.02, -0.11),
        new THREE.Vector3(0, 0.04, -0.22),
        new THREE.Vector3(0, 0.12, -0.28),
      ]);
      tailPivot.add(sculptor.mesh(new THREE.TubeGeometry(curve, 14, 0.036, 10, false), whaleMat));
      // Twin horizontal whale tail flukes
      for (const side of [-1, 1]) {
        tailPivot.add(
          sculptor.mesh(
            new THREE.SphereGeometry(0.055, 12, 10),
            whaleMat,
            [side * 0.062, 0.135, -0.305],
            [0.35, -side * 0.42, side * 0.18],
            [1.35, 0.35, 0.85],
          ),
        );
      }
      pelvisGroup.add(tailPivot);
      secondary.tailPivot = tailPivot;
      break;
    }

    case 'gpt': {
      // Emerald-teal waist ribbon + chest bow
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.166, 0.018, 8, 22),
          accentMat,
          [0, 0.14, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      addCuteBow(sculptor, torsoGroup, '#10B981', [0, 0.232, 0.14], [0, 0, 0], 0.95);

      // Small pearl-white 3D dragon wings on back
      const wingMat = sculptor.vinylMat('#F8FAFC', { roughness: 0.38, metalness: 0.06 });
      const leftWing = new THREE.Group();
      leftWing.position.set(0.08, 0.19, -0.13);
      leftWing.rotation.set(0.08, 0.55, 0.12);
      leftWing.add(sculptor.mesh(createDragonWingGeo(), wingMat));
      torsoGroup.add(leftWing);
      secondary.leftWingPivot = leftWing;

      const rightWing = new THREE.Group();
      rightWing.position.set(-0.08, 0.19, -0.13);
      rightWing.rotation.set(0.08, Math.PI - 0.55, 0.12);
      rightWing.add(sculptor.mesh(createDragonWingGeo(), wingMat));
      torsoGroup.add(rightWing);
      secondary.rightWingPivot = rightWing;

      // Scaled pearl-white dragon tail with lavender-teal tip
      const tailPivot = new THREE.Group();
      tailPivot.position.set(0, 0.065, -0.165);
      const tailMat = sculptor.vinylMat('#F1F5F9', { roughness: 0.4 });
      const tailCurve = new THREE.CatmullRomCurve3([
        new THREE.Vector3(0, 0, 0),
        new THREE.Vector3(0.02, -0.02, -0.11),
        new THREE.Vector3(0.05, 0.03, -0.22),
        new THREE.Vector3(0.03, 0.11, -0.28),
      ]);
      tailPivot.add(sculptor.mesh(new THREE.TubeGeometry(tailCurve, 14, 0.03, 10, false), tailMat));
      tailPivot.add(
        sculptor.mesh(
          new THREE.ConeGeometry(0.042, 0.085, 6),
          sculptor.vinylMat('#14B8A6', { roughness: 0.36 }),
          [0.03, 0.13, -0.3],
          [-0.85, 0, 0],
        ),
      );
      pelvisGroup.add(tailPivot);
      secondary.tailPivot = tailPivot;

      // Tiny orbiting glossy sky-blue 3D spirit puff beside her!
      const spiritPivot = new THREE.Group();
      spiritPivot.position.set(0.42, 0.55, 0.08);
      const spiritMat = sculptor.vinylMat('#38BDF8', {
        roughness: 0.18,
        metalness: 0.1,
        emissive: '#0EA5E9',
        emissiveIntensity: 0.45,
      });
      spiritPivot.add(sculptor.mesh(new THREE.SphereGeometry(0.062, 16, 14), spiritMat));
      // Cute tiny white spirit eyes & halo
      const eyeDotMat = sculptor.vinylMat('#FFFFFF', { roughness: 0.2, emissive: '#FFFFFF', emissiveIntensity: 0.6 });
      spiritPivot.add(sculptor.mesh(new THREE.SphereGeometry(0.011, 8, 6), eyeDotMat, [-0.02, 0.01, 0.056]));
      spiritPivot.add(sculptor.mesh(new THREE.SphereGeometry(0.011, 8, 6), eyeDotMat, [0.02, 0.01, 0.056]));
      spiritPivot.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.048, 0.008, 8, 18),
          sculptor.vinylMat('#BAE6FD', { roughness: 0.2, emissive: '#7DD3FC', emissiveIntensity: 0.5 }),
          [0, 0.085, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      pelvisGroup.add(spiritPivot);
      secondary.orbitSpiritPivot = spiritPivot;
      break;
    }

    case 'claude': {
      // Sculpted rust-terracotta Victorian shoulder capelet + gold clasp button
      torsoGroup.add(
        sculptor.mesh(
          new THREE.CylinderGeometry(0.132, 0.215, 0.125, 22),
          secMat,
          [0, 0.215, 0],
        ),
      );
      torsoGroup.add(
        sculptor.mesh(
          new THREE.SphereGeometry(0.026, 10, 8),
          sculptor.vinylMat('#F59E0B', { roughness: 0.28, metalness: 0.45 }),
          [0, 0.242, 0.152],
        ),
      );
      break;
    }

    case 'gemini': {
      // Midnight-indigo starry hoodie details: hood back puff, lavender drawstrings & star buttons
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.14, 0.042, 10, 18, Math.PI * 1.15),
          sculptor.vinylMat('#4338CA', { roughness: 0.52 }),
          [0, 0.25, -0.055],
          [Math.PI / 2 - 0.35, 0, Math.PI * 0.92],
        ),
      );
      const stringMat = sculptor.vinylMat('#C4B5FD', { roughness: 0.48 });
      for (const side of [-1, 1]) {
        torsoGroup.add(
          sculptor.mesh(
            new THREE.CapsuleGeometry(0.009, 0.085, 6, 8),
            stringMat,
            [side * 0.036, 0.195, 0.152],
            [0.12, 0, 0],
          ),
        );
      }
      // Golden star chest button
      torsoGroup.add(
        sculptor.mesh(
          createFourPointStarGeo(0.034, 0.013, 0.01),
          sculptor.vinylMat('#FBBF24', { roughness: 0.25, metalness: 0.4 }),
          [0.068, 0.19, 0.15],
        ),
      );

      // Fluffy blue-violet curved 3D cat tail
      const tailPivot = new THREE.Group();
      tailPivot.position.set(0, 0.065, -0.155);
      const tailMat = sculptor.vinylMat('#6366F1', { roughness: 0.48 });
      const tailTipMat = sculptor.vinylMat('#A855F7', { roughness: 0.46 });
      const curve = new THREE.CatmullRomCurve3([
        new THREE.Vector3(0, 0, 0),
        new THREE.Vector3(-0.03, -0.01, -0.1),
        new THREE.Vector3(-0.06, 0.07, -0.2),
        new THREE.Vector3(-0.02, 0.17, -0.22),
      ]);
      tailPivot.add(sculptor.mesh(new THREE.TubeGeometry(curve, 14, 0.036, 10, false), tailMat));
      tailPivot.add(sculptor.mesh(new THREE.SphereGeometry(0.044, 12, 10), tailTipMat, [-0.02, 0.18, -0.22]));
      pelvisGroup.add(tailPivot);
      secondary.tailPivot = tailPivot;
      break;
    }

    case 'grok': {
      // Metallic silver diagonal slash strap across charcoal tech jacket
      const silverMat = sculptor.vinylMat('#CBD5E1', { roughness: 0.25, metalness: 0.65 });
      torsoGroup.add(
        sculptor.mesh(
          new THREE.BoxGeometry(0.24, 0.032, 0.025),
          silverMat,
          [0, 0.16, 0.152],
          [0, 0, 0.62],
        ),
      );
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.165, 0.015, 8, 20),
          silverMat,
          [0, 0.075, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      break;
    }

    case 'kimi': {
      // Starry indigo-and-cream flared capelet with cream trim and tiny golden star studs
      torsoGroup.add(
        sculptor.mesh(
          new THREE.CylinderGeometry(0.132, 0.222, 0.145, 22),
          mainMat,
          [0, 0.205, 0],
        ),
      );
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.218, 0.018, 8, 24),
          secMat,
          [0, 0.135, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      const goldMat = sculptor.vinylMat('#FBBF24', { roughness: 0.25, metalness: 0.45 });
      for (const sx of [-0.07, 0.07]) {
        torsoGroup.add(
          sculptor.mesh(createFourPointStarGeo(0.024, 0.01, 0.008), goldMat, [sx, 0.175, 0.182]),
        );
      }
      addCuteBow(sculptor, torsoGroup, '#FEF3C7', [0, 0.245, 0.142], [0, 0, 0], 0.85);
      break;
    }

    case 'glm': {
      // Glowing cyan hexagonal chest badge + sleek blue tech trim
      const hexMat = sculptor.vinylMat('#22D3EE', {
        roughness: 0.2,
        metalness: 0.2,
        emissive: '#38BDF8',
        emissiveIntensity: 0.65,
      });
      torsoGroup.add(
        sculptor.mesh(
          new THREE.CylinderGeometry(0.044, 0.044, 0.02, 6),
          hexMat,
          [0, 0.195, 0.148],
          [Math.PI / 2, 0, 0],
        ),
      );
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.162, 0.014, 8, 22),
          sculptor.vinylMat('#0284C7', { roughness: 0.36 }),
          [0, 0.08, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      break;
    }

    case 'qwen': {
      // Mandarin-collar tunic trim & crisp white diagonal frog buttons
      torsoGroup.add(
        sculptor.mesh(
          new THREE.BoxGeometry(0.022, 0.18, 0.022),
          secMat,
          [0.035, 0.17, 0.152],
          [0, 0, -0.22],
        ),
      );
      for (let i = 0; i < 3; i++) {
        torsoGroup.add(
          sculptor.mesh(
            new THREE.SphereGeometry(0.013, 8, 6),
            secMat,
            [0.02 + i * 0.014, 0.22 - i * 0.045, 0.162],
          ),
        );
      }
      break;
    }

    case 'minimax': {
      // Cream trench coat lapel + coral tie + mini buttons
      torsoGroup.add(
        sculptor.mesh(
          new THREE.BoxGeometry(0.042, 0.14, 0.022),
          accentMat,
          [0, 0.175, 0.152],
        ),
      );
      const btnMat = sculptor.vinylMat('#F59E0B', { roughness: 0.3, metalness: 0.4 });
      for (const bx of [-0.048, 0.048]) {
        for (const by of [0.16, 0.10]) {
          torsoGroup.add(sculptor.mesh(new THREE.SphereGeometry(0.014, 8, 6), btnMat, [bx, by, 0.165]));
        }
      }
      break;
    }

    case 'llama': {
      // Cozy hoodie front kangaroo pocket + blue ∞ chest emblem
      torsoGroup.add(
        sculptor.mesh(
          new THREE.BoxGeometry(0.145, 0.075, 0.03),
          secMat,
          [0, 0.088, 0.158],
        ),
      );
      const blueMat = sculptor.vinylMat('#2563EB', { roughness: 0.35 });
      torsoGroup.add(sculptor.mesh(new THREE.TorusGeometry(0.02, 0.007, 8, 14), blueMat, [-0.018, 0.195, 0.154]));
      torsoGroup.add(sculptor.mesh(new THREE.TorusGeometry(0.02, 0.007, 8, 14), blueMat, [0.018, 0.195, 0.154]));
      break;
    }

    case 'mistral': {
      // Chunky warm orange-cream knit sweater stripes + cozy turtleneck
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.156, 0.022, 10, 22),
          secMat,
          [0, 0.16, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.178, 0.02, 10, 22),
          sculptor.vinylMat('#F59E0B', { roughness: 0.54 }),
          [0, 0.075, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      break;
    }

    case 'hunyuan': {
      // Chunky sculpted 3D crimson winter scarf + fur-trimmed charcoal Hanfu cloak
      const scarfMat = sculptor.vinylMat('#DC2626', { roughness: 0.56 });
      const furMat = sculptor.vinylMat('#F8FAFC', { roughness: 0.65 });
      // Cozy chunky scarf wrap around neck
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.132, 0.044, 12, 24),
          scarfMat,
          [0, 0.265, 0.008],
          [Math.PI / 2 + 0.06, 0, 0],
        ),
      );
      // Trailing crimson scarf tail draped down chest
      torsoGroup.add(
        sculptor.mesh(
          new THREE.BoxGeometry(0.068, 0.16, 0.032),
          scarfMat,
          [0.062, 0.17, 0.158],
          [-0.08, 0.22, -0.08],
        ),
      );
      // White fur cloak hem trim
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.206, 0.024, 10, 24),
          furMat,
          [0, 0.024, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      // Ice-blue Hanfu waist sash
      torsoGroup.add(
        sculptor.mesh(
          new THREE.TorusGeometry(0.17, 0.016, 8, 22),
          sculptor.vinylMat('#7DD3FC', { roughness: 0.42 }),
          [0, 0.125, 0],
          [Math.PI / 2, 0, 0],
        ),
      );
      break;
    }

    case 'mimo': {
      // Orange-and-white streetwear hoodie zip stripe & front pocket
      torsoGroup.add(
        sculptor.mesh(new THREE.BoxGeometry(0.026, 0.22, 0.024), secMat, [0, 0.145, 0.156]),
      );
      torsoGroup.add(
        sculptor.mesh(new THREE.BoxGeometry(0.14, 0.068, 0.026), secMat, [0, 0.075, 0.158]),
      );
      break;
    }

    case 'doubao': {
      // Cute sky-blue collegiate neck ribbon bow
      addCuteBow(sculptor, torsoGroup, '#38BDF8', [0, 0.24, 0.14], [0, 0, 0], 0.9);
      break;
    }

    default:
      break;
  }
}

// ==================== Main Articulated 3D Chibi Figurine Factory ====================

export function createChibi3DRig(presetId: string): Chibi3DRig {
  const normalizedId = normalizePresetId(presetId);
  const spec = CHARACTER_SPECS[normalizedId];
  const sculptor = new RigSculptor();

  const rootGroup = new THREE.Group();
  rootGroup.name = `chibi3d_${normalizedId}`;

  // Pelvis root (y = 0.28 standing, y = 0.24 seated)
  const pelvisGroup = new THREE.Group();
  pelvisGroup.position.set(0, 0.28, 0);
  rootGroup.add(pelvisGroup);

  const torsoGroup = new THREE.Group();
  pelvisGroup.add(torsoGroup);

  const skinMat = sculptor.vinylMat(SKIN_HEX, { roughness: 0.52, metalness: 0.02 });
  const skinEarMat = sculptor.vinylMat(SKIN_SHADE_HEX, { roughness: 0.52, metalness: 0.02 });

  const secondary: SecondaryPivots = {
    tailPivot: null,
    leftWingPivot: null,
    rightWingPivot: null,
    orbitSpiritPivot: null,
    bouncyPivots: [],
  };

  // ---- 1. Sculpted Torso, Outfit, Tails & Wings ----
  buildTorsoOutfit(sculptor, torsoGroup, pelvisGroup, spec, secondary);

  // Cute porcelain neck connecting torso to head
  torsoGroup.add(
    sculptor.mesh(new THREE.CylinderGeometry(0.064, 0.072, 0.095, 14), skinMat, [0, 0.305, 0]),
  );

  // ---- 2. Articulated 3D Arms (shoulders at x = ±0.205, world y = 0.49 standing) ----
  const sleeveMat = sculptor.vinylMat(spec.sleeveColor, { roughness: 0.48 });
  const cuffMat = sculptor.vinylMat(spec.cuffColor, { roughness: 0.46 });

  const buildArm = (side: 1 | -1): THREE.Group => {
    const pivot = new THREE.Group();
    pivot.position.set(side * 0.205, 0.21, 0);

    // Rounded shoulder joint ball so raising arms never exposes seams
    pivot.add(sculptor.mesh(new THREE.SphereGeometry(0.064, 14, 12), sleeveMat, [0, 0, 0]));
    // Tapered sleeve
    pivot.add(
      sculptor.mesh(
        new THREE.CylinderGeometry(0.052, 0.064, 0.155, 14),
        sleeveMat,
        [0, -0.09, 0],
      ),
    );
    // Cute cuff band
    pivot.add(
      sculptor.mesh(
        new THREE.TorusGeometry(0.058, 0.015, 8, 16),
        cuffMat,
        [0, -0.165, 0],
        [Math.PI / 2, 0, 0],
      ),
    );
    // Tiny cute sphere hand (radius 0.055)
    pivot.add(sculptor.mesh(new THREE.SphereGeometry(0.055, 14, 12), skinMat, [0, -0.208, 0]));

    torsoGroup.add(pivot);
    return pivot;
  };

  const leftArmPivot = buildArm(1);
  const rightArmPivot = buildArm(-1);

  // ---- 3. Articulated 3D Legs (hips at x = ±0.095, world y = 0.28 standing) ----
  const sockMat = sculptor.vinylMat(spec.sockColor, { roughness: 0.52 });
  const shoeMat = sculptor.vinylMat(spec.shoeColor, { roughness: 0.44 });
  const shoeAccentMat = sculptor.vinylMat(spec.shoeAccent, { roughness: 0.42 });

  const buildLeg = (side: 1 | -1): THREE.Group => {
    const pivot = new THREE.Group();
    pivot.position.set(side * 0.095, 0, 0);

    // Hip joint sphere
    pivot.add(sculptor.mesh(new THREE.SphereGeometry(0.062, 12, 10), skinMat, [0, -0.015, 0]));
    // Upper thigh
    pivot.add(
      sculptor.mesh(new THREE.CylinderGeometry(0.058, 0.052, 0.095, 14), skinMat, [0, -0.065, 0]),
    );
    // Cute sock / lower leg
    pivot.add(
      sculptor.mesh(new THREE.CylinderGeometry(0.054, 0.05, 0.115, 14), sockMat, [0, -0.155, 0]),
    );
    // Rounded plump 3D shoe (bottom sole at y = -0.28 so standing feet touch y = 0.00m!)
    pivot.add(
      sculptor.mesh(
        new THREE.SphereGeometry(0.068, 16, 12),
        shoeMat,
        [0, -0.232, 0.022],
        undefined,
        [0.92, 0.7, 1.32],
      ),
    );
    // Crisp shoe sole & strap accent
    pivot.add(
      sculptor.mesh(
        new THREE.CylinderGeometry(0.056, 0.058, 0.016, 14),
        shoeAccentMat,
        [0, -0.272, 0.022],
        undefined,
        [1.0, 1.0, 1.34],
      ),
    );
    pivot.add(
      sculptor.mesh(
        new THREE.TorusGeometry(0.052, 0.01, 8, 16),
        shoeAccentMat,
        [0, -0.205, 0.014],
        [Math.PI / 2 + 0.2, 0, 0],
      ),
    );

    pelvisGroup.add(pivot);
    return pivot;
  };

  const leftLegPivot = buildLeg(1);
  const rightLegPivot = buildLeg(-1);

  // ---- 4. Plump Matte-Porcelain 3D Head (world y = 0.78m standing) ----
  const headPivot = new THREE.Group();
  headPivot.position.set(0, 0.5, 0);
  torsoGroup.add(headPivot);

  // Main head sphere: SphereGeometry(0.31, 28, 22) scaled (1.06, 0.96, 1.0)
  const headMesh = sculptor.mesh(
    new THREE.SphereGeometry(0.31, 28, 22),
    skinMat,
    [0, 0, 0],
    undefined,
    [1.06, 0.96, 1.0],
  );
  headPivot.add(headMesh);

  // Cute tiny ears unless hidden by hoodie
  if (!spec.hideEars) {
    for (const side of [-1, 1]) {
      headPivot.add(
        sculptor.mesh(
          new THREE.SphereGeometry(0.048, 12, 10),
          skinEarMat,
          [side * 0.318, -0.02, -0.012],
          undefined,
          [0.65, 1.05, 0.85],
        ),
      );
    }
  }

  // Curved spherical front faceplate patch mapped cleanly onto +Z (u: 0..1 -> -X..+X, v: 1..0 -> top..bottom)
  let currentExpression: FaceExpressionKey = 'normal';
  const initialFaceTex = getFaceTexture(spec, currentExpression);
  const faceMat = sculptor.trackMat(
    new THREE.MeshStandardMaterial({
      map: initialFaceTex,
      transparent: true,
      depthWrite: false,
      roughness: 0.28,
      metalness: 0.02,
      polygonOffset: true,
      polygonOffsetFactor: -1,
    }),
  );
  const facePatchGeo = sculptor.trackGeo(
    new THREE.SphereGeometry(
      0.313,
      24,
      18,
      Math.PI / 2 - 0.64,
      1.28,
      Math.PI / 2 - 0.36,
      0.98,
    ),
  );
  const facePatch = new THREE.Mesh(facePatchGeo, faceMat);
  facePatch.scale.set(1.06, 0.96, 1.0);
  facePatch.castShadow = false;
  facePatch.receiveShadow = true;
  headPivot.add(facePatch);

  // ---- 5. Bespoke 3D Sculpted Hair & Signature Accessories ----
  buildSculptedHair(sculptor, headPivot, spec, secondary);
  buildCharacterHeadAccessories(sculptor, headPivot, spec, secondary);

  // Store rest rotations for bouncy secondary hair/ears so animation adds cleanly on top
  const bouncyRestZ = secondary.bouncyPivots.map((p) => p.rotation.z);
  const bouncyRestX = secondary.bouncyPivots.map((p) => p.rotation.x);

  // ---- 6. Articulated Smooth Animation Controller ----
  const lerpVal = (cur: number, target: number, alpha: number): number => cur + (target - cur) * alpha;

  const updateAnimation = (
    mode: Chibi3DMode,
    pose: Chibi3DPose,
    elapsedSec: number,
    dtSec: number,
  ): void => {
    const dt = Math.min(Math.max(dtSec, 0), 0.1);
    const alpha = dt === 0 ? 1 : 1 - Math.exp(-12 * dt);
    const t = elapsedSec;

    // Instant zero-allocation expression swap
    const nextExpr = poseToExpression(pose, mode);
    if (nextExpr !== currentExpression) {
      currentExpression = nextExpr;
      faceMat.map = getFaceTexture(spec, currentExpression);
      faceMat.needsUpdate = true;
    }

    // Target joint state
    let pelvisY = 0.28;
    let pelvisRotZ = 0;
    let torsoRotX = 0;
    let torsoRotY = 0;

    let headRotX = 0;
    let headRotY = 0;
    let headRotZ = 0;

    let leftArmX = 0;
    let leftArmZ = 0.18;
    let rightArmX = 0;
    let rightArmZ = -0.18;

    let leftLegX = 0;
    let leftLegZ = 0.04;
    let rightLegX = 0;
    let rightLegZ = -0.04;

    let tailSwing = Math.sin(t * 2.8) * 0.18;
    let bounceAmt = Math.sin(t * 2.8) * 0.03;

    if (mode === 'dragged' || pose === 'dragging') {
      pelvisY = 0.26 + Math.sin(t * 10) * 0.015;
      pelvisRotZ = Math.sin(t * 9) * 0.08;
      torsoRotX = -0.05;

      // Arms wave up & wiggle rapidly
      leftArmZ = 0.85 + Math.sin(t * 16) * 0.16;
      rightArmZ = -0.85 - Math.sin(t * 16) * 0.16;
      leftArmX = -0.5 + Math.sin(t * 18) * 0.24;
      rightArmX = -0.5 - Math.sin(t * 18) * 0.24;

      // Legs kick rapidly in mid-air
      leftLegX = Math.sin(t * 18) * 0.48 - 0.12;
      rightLegX = -Math.sin(t * 18) * 0.48 - 0.12;
      leftLegZ = 0.14;
      rightLegZ = -0.14;

      headRotZ = Math.sin(t * 14) * 0.09;
      headRotX = -0.06;

      tailSwing = Math.sin(t * 18) * 0.45;
      bounceAmt = Math.sin(t * 16) * 0.16;
    } else if (mode === 'walking') {
      const stride = Math.sin(t * 11);
      pelvisY = 0.28 + Math.abs(stride) * 0.055;
      pelvisRotZ = Math.sin(t * 5.5) * 0.045;
      torsoRotX = 0.06;
      torsoRotY = stride * 0.06;

      // Crisp 3D walking stride & opposite-phase arm swing
      leftLegX = stride * 0.56;
      rightLegX = -stride * 0.56;
      leftLegZ = 0.03;
      rightLegZ = -0.03;

      leftArmX = -stride * 0.45;
      rightArmX = stride * 0.45;
      leftArmZ = 0.16;
      rightArmZ = -0.16;

      headRotZ = Math.sin(t * 5.5) * 0.06;
      headRotX = -0.02 + Math.abs(stride) * 0.035;

      tailSwing = Math.sin(t * 11) * 0.36;
      bounceAmt = Math.sin(t * 11) * 0.11;
    } else if (mode === 'seated') {
      pelvisY = 0.24;
      // Legs bent cleanly forward 90 degrees under the desk
      leftLegX = -1.42;
      rightLegX = -1.42;
      leftLegZ = 0.08;
      rightLegZ = -0.08;

      if (pose === 'working') {
        const typeBeat = Math.sin(t * 14);
        leftArmX = -0.95 + typeBeat * 0.14;
        rightArmX = -0.95 - typeBeat * 0.14;
        leftArmZ = -0.14;
        rightArmZ = 0.14;
        torsoRotX = 0.06;
        headRotX = 0.07 + Math.sin(t * 4.5) * 0.032;
        headRotZ = Math.sin(t * 2.2) * 0.03;
        headRotY = Math.sin(t * 1.6) * 0.05;
        tailSwing = Math.sin(t * 4.2) * 0.22;
        bounceAmt = Math.sin(t * 4.5) * 0.045;
      } else if (pose === 'sleeping') {
        const breath = Math.sin(t * 1.6);
        pelvisY = 0.24 + breath * 0.008;
        torsoRotX = 0.08;
        headRotX = 0.26 + breath * 0.04;
        headRotZ = 0.16;
        leftArmX = -0.52;
        rightArmX = -0.52;
        leftArmZ = 0.12;
        rightArmZ = -0.12;
        tailSwing = Math.sin(t * 1.2) * 0.08;
        bounceAmt = breath * 0.015;
      } else if (pose === 'blocked') {
        pelvisY = 0.24 + Math.abs(Math.sin(t * 5.2)) * 0.025;
        torsoRotX = -0.04;
        leftArmX = -0.68;
        rightArmX = -0.68;
        leftArmZ = 0.42 + Math.sin(t * 7.5) * 0.08;
        rightArmZ = -0.42 - Math.sin(t * 7.5) * 0.08;
        headRotX = -0.04;
        headRotZ = Math.sin(t * 6.5) * 0.06;
        tailSwing = Math.sin(t * 8) * 0.28;
        bounceAmt = Math.sin(t * 7.5) * 0.08;
      } else if (pose === 'exhausted') {
        torsoRotX = 0.12;
        headRotX = 0.32 + Math.sin(t * 1.2) * 0.02;
        headRotZ = -0.1;
        leftArmX = -0.22;
        rightArmX = -0.22;
        leftArmZ = 0.18;
        rightArmZ = -0.18;
        tailSwing = Math.sin(t * 1.1) * 0.05;
        bounceAmt = 0;
      } else {
        // Seated idle
        pelvisY = 0.24 + Math.sin(t * 2.4) * 0.007;
        leftArmX = -0.48;
        rightArmX = -0.48;
        leftArmZ = 0.14;
        rightArmZ = -0.14;
        headRotX = Math.sin(t * 1.8) * 0.028;
        headRotZ = Math.sin(t * 1.3) * 0.04;
        headRotY = Math.sin(t * 0.9) * 0.07;
      }
    } else {
      // Standing mode
      const breath = Math.sin(t * 2.5);
      pelvisY = 0.28 + breath * 0.008;
      if (pose === 'working') {
        const beat = Math.sin(t * 12);
        leftArmX = -0.82 + beat * 0.12;
        rightArmX = -0.82 - beat * 0.12;
        leftArmZ = -0.1;
        rightArmZ = 0.1;
        headRotX = 0.06 + Math.sin(t * 4) * 0.03;
      } else if (pose === 'sleeping') {
        headRotX = 0.24 + breath * 0.03;
        headRotZ = 0.14;
      } else if (pose === 'blocked') {
        pelvisY = 0.28 + Math.abs(Math.sin(t * 5.2)) * 0.028;
        leftArmX = -0.58;
        rightArmX = -0.58;
        leftArmZ = 0.45 + Math.sin(t * 7) * 0.08;
        rightArmZ = -0.45 - Math.sin(t * 7) * 0.08;
        headRotZ = Math.sin(t * 6) * 0.06;
      } else if (pose === 'exhausted') {
        torsoRotX = 0.1;
        headRotX = 0.3;
        headRotZ = -0.09;
      } else {
        headRotX = Math.sin(t * 1.8) * 0.025;
        headRotZ = Math.sin(t * 1.2) * 0.04;
        headRotY = Math.sin(t * 0.85) * 0.08;
        leftArmX = Math.sin(t * 2.2) * 0.05;
        rightArmX = -Math.sin(t * 2.2) * 0.05;
      }
    }

    // Apply silky-smooth exponential interpolation
    pelvisGroup.position.y = lerpVal(pelvisGroup.position.y, pelvisY, alpha);
    pelvisGroup.rotation.z = lerpVal(pelvisGroup.rotation.z, pelvisRotZ, alpha);
    torsoGroup.rotation.x = lerpVal(torsoGroup.rotation.x, torsoRotX, alpha);
    torsoGroup.rotation.y = lerpVal(torsoGroup.rotation.y, torsoRotY, alpha);

    headPivot.rotation.x = lerpVal(headPivot.rotation.x, headRotX, alpha);
    headPivot.rotation.y = lerpVal(headPivot.rotation.y, headRotY, alpha);
    headPivot.rotation.z = lerpVal(headPivot.rotation.z, headRotZ, alpha);

    leftArmPivot.rotation.x = lerpVal(leftArmPivot.rotation.x, leftArmX, alpha);
    leftArmPivot.rotation.z = lerpVal(leftArmPivot.rotation.z, leftArmZ, alpha);
    rightArmPivot.rotation.x = lerpVal(rightArmPivot.rotation.x, rightArmX, alpha);
    rightArmPivot.rotation.z = lerpVal(rightArmPivot.rotation.z, rightArmZ, alpha);

    leftLegPivot.rotation.x = lerpVal(leftLegPivot.rotation.x, leftLegX, alpha);
    leftLegPivot.rotation.z = lerpVal(leftLegPivot.rotation.z, leftLegZ, alpha);
    rightLegPivot.rotation.x = lerpVal(rightLegPivot.rotation.x, rightLegX, alpha);
    rightLegPivot.rotation.z = lerpVal(rightLegPivot.rotation.z, rightLegZ, alpha);

    // Secondary lively physics: tail wag, dragon wing flutter, orbiting spirit & hair/ear bounce
    if (secondary.tailPivot) {
      secondary.tailPivot.rotation.y = lerpVal(secondary.tailPivot.rotation.y, tailSwing, alpha);
    }
    if (secondary.leftWingPivot && secondary.rightWingPivot) {
      const flutter = Math.sin(t * 5.2) * 0.14;
      secondary.leftWingPivot.rotation.y = 0.55 + flutter;
      secondary.rightWingPivot.rotation.y = Math.PI - 0.55 - flutter;
    }
    if (secondary.orbitSpiritPivot) {
      const orbitA = t * 1.45;
      secondary.orbitSpiritPivot.position.set(
        0.38 + Math.cos(orbitA) * 0.08,
        0.58 + Math.sin(t * 3.1) * 0.06,
        0.04 + Math.sin(orbitA) * 0.12,
      );
      secondary.orbitSpiritPivot.rotation.y = Math.sin(orbitA) * 0.35;
    }
    for (let i = 0; i < secondary.bouncyPivots.length; i++) {
      const p = secondary.bouncyPivots[i];
      const sign = i % 2 === 0 ? 1 : -1;
      p.rotation.z = lerpVal(p.rotation.z, bouncyRestZ[i] + bounceAmt * sign, alpha);
      p.rotation.x = lerpVal(p.rotation.x, bouncyRestX[i] + Math.abs(bounceAmt) * 0.45, alpha);
    }
  };

  return {
    group: rootGroup,
    presetId: normalizedId,
    updateAnimation,
    dispose: () => {
      sculptor.dispose();
    },
  };
}
