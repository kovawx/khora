// Procedural 3D Architectural Model Library for Khora Studio
// Aesthetic: Marvis × Apple Studio × The Sims 3 — crisp architectural geometry, zero cartoon outlines.

import * as THREE from 'three';
import type {
  FloorMaterial,
  FloorplanComponent,
  FloorplanDocument,
} from '../floorplanSchema';

/** 1 floorplan pixel = 0.02 Three.js meters (1180×700 px -> 23.6m × 14.0m). */
export const WORLD_SCALE = 0.02;

export type MonitorScreenState =
  | 'ready'
  | 'busy'
  | 'sleeping'
  | 'blocked'
  | 'exhausted'
  | 'offboarded';

export interface WorkstationBuildOptions {
  isDark: boolean;
  screenState: MonitorScreenState;
  accent: string;
  isSelected: boolean;
  isHovered: boolean;
}

export interface FurnishingBuildOptions {
  isDark: boolean;
  isSelected: boolean;
  lampOn?: boolean;
  approvalAlert?: boolean;
}

export function floorToWorldX(px: number): number {
  return px * WORLD_SCALE;
}

export function floorToWorldZ(py: number): number {
  return py * WORLD_SCALE;
}

/**
 * Maps 2D top-down clockwise floorplan rotation (0|90|180|270 deg) to Three.js Y-axis rotation.
 * At 0 deg: desk is on -Z (North) and chair is on +Z (South).
 * At 90 deg CW: desk rotates to +X (East) and chair to -X (West) via rotation.y = -PI/2.
 */
export function floorRotationToThreeY(rotation?: number): number {
  return -(((rotation ?? 0) * Math.PI) / 180);
}

// ---------------------------------------------------------------------------
// Palette & Theme Tokens (Apple White Studio vs. Evening Studio)
// ---------------------------------------------------------------------------

interface StudioPalette {
  floorSlabTop: number;
  floorSlabSide: number;
  wallMain: number;
  wallCap: number;
  wallBaseboard: number;
  furniturePrimary: number;
  furnitureSecondary: number;
  oak: number;
  walnut: number;
  aluminum: number;
  darkMetal: number;
  brass: number;
  glassTint: number;
  glassOpacity: number;
  frostedGlass: number;
  frostedOpacity: number;
  drawerSeam: number;
  chairSeat: number;
  chairBack: number;
  chairFrame: number;
  deskMat: number;
  sofaFabric: number;
  sofaCushion: number;
  rugBase: number;
  rugBorder: number;
  serverBody: number;
  serverInterior: number;
  potCeramic: number;
  leafDark: number;
  leafMid: number;
  leafLight: number;
}

function getPalette(isDark: boolean): StudioPalette {
  if (isDark) {
    return {
      floorSlabTop: 0x1a2332,
      floorSlabSide: 0x0f172a,
      wallMain: 0x263347,
      wallCap: 0x3b4d68,
      wallBaseboard: 0x1e293b,
      furniturePrimary: 0x253041,
      furnitureSecondary: 0x1e293b,
      oak: 0x6b533e,
      walnut: 0x4e3b2c,
      aluminum: 0x64748b,
      darkMetal: 0x334155,
      brass: 0xc8a45c,
      glassTint: 0x38bdf8,
      glassOpacity: 0.24,
      frostedGlass: 0x7dd3fc,
      frostedOpacity: 0.24,
      drawerSeam: 0x0f172a,
      chairSeat: 0x334155,
      chairBack: 0x2a374b,
      chairFrame: 0x64748b,
      deskMat: 0x172030,
      sofaFabric: 0x334155,
      sofaCushion: 0x3f4f66,
      rugBase: 0x232f40,
      rugBorder: 0x334155,
      serverBody: 0x151e2e,
      serverInterior: 0x0b1220,
      potCeramic: 0x8f553d,
      leafDark: 0x1f5642,
      leafMid: 0x2e7a5c,
      leafLight: 0x3e9873,
    };
  }
  return {
    floorSlabTop: 0xf8fafc,
    floorSlabSide: 0xe2e8f0,
    wallMain: 0xffffff,
    wallCap: 0xdbe3ee,
    wallBaseboard: 0xe8edf4,
    furniturePrimary: 0xffffff,
    furnitureSecondary: 0xf4f7fb,
    oak: 0xdec4a6,
    walnut: 0xc29e78,
    aluminum: 0xcbd5e1,
    darkMetal: 0x475569,
    brass: 0xd4af63,
    glassTint: 0xbae6fd,
    glassOpacity: 0.3,
    frostedGlass: 0xe0f2fe,
    frostedOpacity: 0.32,
    drawerSeam: 0xcbd5e1,
    chairSeat: 0xf1f5f9,
    chairBack: 0xffffff,
    chairFrame: 0x94a3b8,
    deskMat: 0xe8eef5,
    sofaFabric: 0xeef2f6,
    sofaCushion: 0xf8fafc,
    rugBase: 0xe8e3da,
    rugBorder: 0xd8d0c3,
    serverBody: 0x1e293b,
    serverInterior: 0x0f172a,
    potCeramic: 0xc97b5d,
    leafDark: 0x2d6a4f,
    leafMid: 0x40916c,
    leafLight: 0x52b788,
  };
}

// ---------------------------------------------------------------------------
// Procedural Shared Texture Cache (VRAM-safe)
// ---------------------------------------------------------------------------

let cachedSoftShadowTex: THREE.CanvasTexture | null = null;
let cachedWarmGlowTex: THREE.CanvasTexture | null = null;
const floorTextureCache = new Map<string, THREE.CanvasTexture>();
const monitorScreenTextureCache = new Map<string, THREE.CanvasTexture>();

function markSharedTexture(tex: THREE.CanvasTexture): THREE.CanvasTexture {
  tex.userData = { ...(tex.userData ?? {}), shared: true };
  return tex;
}

/**
 * Radial soft alpha-gradient canvas texture for Marvis-style diffused ground AO contact shadows.
 */
export function createSoftShadowTexture(): THREE.CanvasTexture {
  if (cachedSoftShadowTex) return cachedSoftShadowTex;

  const size = 128;
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');
  if (ctx) {
    const cx = size / 2;
    const cy = size / 2;
    const grad = ctx.createRadialGradient(cx, cy, size * 0.04, cx, cy, size * 0.5);
    grad.addColorStop(0, 'rgba(15, 23, 42, 0.24)');
    grad.addColorStop(0.38, 'rgba(15, 23, 42, 0.14)');
    grad.addColorStop(0.7, 'rgba(15, 23, 42, 0.05)');
    grad.addColorStop(1, 'rgba(15, 23, 42, 0)');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
  }

  const tex = new THREE.CanvasTexture(canvas);
  tex.needsUpdate = true;
  cachedSoftShadowTex = markSharedTexture(tex);
  return cachedSoftShadowTex;
}

function createWarmLampGlowTexture(): THREE.CanvasTexture {
  if (cachedWarmGlowTex) return cachedWarmGlowTex;

  const size = 128;
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');
  if (ctx) {
    const cx = size / 2;
    const cy = size / 2;
    const grad = ctx.createRadialGradient(cx, cy, 2, cx, cy, size * 0.5);
    grad.addColorStop(0, 'rgba(255, 214, 138, 0.55)');
    grad.addColorStop(0.42, 'rgba(251, 191, 36, 0.22)');
    grad.addColorStop(0.75, 'rgba(245, 158, 11, 0.06)');
    grad.addColorStop(1, 'rgba(245, 158, 11, 0)');
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, size, size);
  }

  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.needsUpdate = true;
  cachedWarmGlowTex = markSharedTexture(tex);
  return cachedWarmGlowTex;
}

/**
 * Subtle, refined architectural floor textures cached by (material, isDark).
 */
export function createFloorMaterialTexture(
  material: FloorMaterial,
  isDark: boolean,
): THREE.CanvasTexture {
  const key = `${material}:${isDark ? 'dark' : 'light'}`;
  const existing = floorTextureCache.get(key);
  if (existing) return existing;

  const size = 512;
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');

  if (ctx) {
    if (material === 'wood') {
      const baseColors = isDark
        ? ['#47392C', '#423428', '#4D3E30', '#45372A']
        : ['#EBDAC5', '#E6D3BC', '#EFE0CD', '#E2CEB5'];
      ctx.fillStyle = baseColors[0];
      ctx.fillRect(0, 0, size, size);

      const rows = 8;
      const rowH = size / rows;
      const seamColor = isDark ? 'rgba(18, 13, 9, 0.36)' : 'rgba(148, 118, 86, 0.20)';
      const grainColor = isDark ? 'rgba(255, 232, 200, 0.028)' : 'rgba(130, 96, 62, 0.042)';

      for (let r = 0; r < rows; r += 1) {
        const y = r * rowH;
        const offset = (r % 2) * (size * 0.5) + ((r % 3) * 42);
        const cols = 2;
        const colW = size / cols;
        for (let c = -1; c <= cols; c += 1) {
          const x = c * colW + (offset % colW) - colW;
          const tone = baseColors[(r * 3 + Math.abs(c) * 5) % baseColors.length];
          ctx.fillStyle = tone;
          ctx.fillRect(x, y, colW, rowH);

          // Ultra-fine horizontal plank grain fibers
          ctx.strokeStyle = grainColor;
          ctx.lineWidth = 1;
          for (let g = 0; g < 6; g += 1) {
            const gy = y + ((g + 0.5) / 6) * rowH;
            ctx.beginPath();
            ctx.moveTo(x + 2, gy);
            ctx.bezierCurveTo(
              x + colW * 0.33,
              gy + ((r + g) % 2 === 0 ? 1.4 : -1.4),
              x + colW * 0.66,
              gy + ((r + g) % 2 === 0 ? -1.2 : 1.2),
              x + colW - 2,
              gy,
            );
            ctx.stroke();
          }

          // Vertical plank butt joint
          ctx.strokeStyle = seamColor;
          ctx.lineWidth = 1.2;
          ctx.beginPath();
          ctx.moveTo(x, y);
          ctx.lineTo(x, y + rowH);
          ctx.stroke();
        }
        // Horizontal plank seam
        ctx.strokeStyle = seamColor;
        ctx.lineWidth = 1.2;
        ctx.beginPath();
        ctx.moveTo(0, y);
        ctx.lineTo(size, y);
        ctx.stroke();
      }
    } else if (material === 'carpet') {
      ctx.fillStyle = isDark ? '#253244' : '#D7E2ED';
      ctx.fillRect(0, 0, size, size);

      // Subtle 2×2 modular carpet tile directional sheen variation
      const half = size / 2;
      ctx.fillStyle = isDark ? 'rgba(255, 255, 255, 0.018)' : 'rgba(255, 255, 255, 0.14)';
      ctx.fillRect(0, 0, half, half);
      ctx.fillRect(half, half, half, half);

      // Fine architectural woven micro-texture
      const step = 8;
      ctx.fillStyle = isDark ? 'rgba(148, 163, 184, 0.045)' : 'rgba(71, 85, 105, 0.045)';
      for (let y = 0; y < size; y += step) {
        for (let x = 0; x < size; x += step) {
          if (((x + y) / step) % 2 === 0) {
            ctx.fillRect(x, y, 4, 2);
          } else {
            ctx.fillRect(x + 2, y + 3, 2, 4);
          }
        }
      }

      // Whisper-thin carpet tile seams
      ctx.strokeStyle = isDark ? 'rgba(15, 23, 42, 0.32)' : 'rgba(100, 116, 139, 0.14)';
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(half, 0);
      ctx.lineTo(half, size);
      ctx.moveTo(0, half);
      ctx.lineTo(size, half);
      ctx.stroke();
    } else if (material === 'tile') {
      const tiles = 2;
      const tileSize = size / tiles;
      const tones = isDark
        ? ['#28313E', '#2B3543', '#262F3C', '#293341']
        : ['#F0EDE8', '#EDE9E3', '#F2EFEA', '#ECE8E1'];

      for (let r = 0; r < tiles; r += 1) {
        for (let c = 0; c < tiles; c += 1) {
          ctx.fillStyle = tones[(r * 2 + c) % tones.length];
          ctx.fillRect(c * tileSize, r * tileSize, tileSize, tileSize);
        }
      }

      // Very gentle ceramic mineral flecks (deterministic pseudo-random)
      ctx.fillStyle = isDark ? 'rgba(226, 232, 240, 0.03)' : 'rgba(120, 113, 108, 0.045)';
      for (let i = 0; i < 160; i += 1) {
        const px = ((i * 97 + 13) % 508) + 2;
        const py = ((i * 151 + 47) % 508) + 2;
        ctx.fillRect(px, py, 2, 2);
      }

      // Clean architectural grout lines
      ctx.strokeStyle = isDark ? 'rgba(15, 23, 42, 0.55)' : 'rgba(180, 176, 168, 0.45)';
      ctx.lineWidth = 2.5;
      for (let i = 0; i <= tiles; i += 1) {
        const pos = i * tileSize;
        ctx.beginPath();
        ctx.moveTo(pos, 0);
        ctx.lineTo(pos, size);
        ctx.moveTo(0, pos);
        ctx.lineTo(size, pos);
        ctx.stroke();
      }
    } else {
      // 'tech': clean raised server-room access floor panels with corner lifter dots
      ctx.fillStyle = isDark ? '#1D2635' : '#D9E0E8';
      ctx.fillRect(0, 0, size, size);

      const cells = 4;
      const cellSize = size / cells;

      for (let r = 0; r < cells; r += 1) {
        for (let c = 0; c < cells; c += 1) {
          const x = c * cellSize;
          const y = r * cellSize;
          if ((r + c) % 2 === 0) {
            ctx.fillStyle = isDark ? 'rgba(255,255,255,0.014)' : 'rgba(255,255,255,0.16)';
            ctx.fillRect(x + 2, y + 2, cellSize - 4, cellSize - 4);
          }
          // Subtle inner recessed panel bevel
          ctx.strokeStyle = isDark ? 'rgba(148, 163, 184, 0.08)' : 'rgba(255, 255, 255, 0.45)';
          ctx.lineWidth = 1;
          ctx.strokeRect(x + 4, y + 4, cellSize - 8, cellSize - 8);
        }
      }

      // Precision grid lines
      ctx.strokeStyle = isDark ? 'rgba(15, 23, 42, 0.58)' : 'rgba(100, 116, 139, 0.28)';
      ctx.lineWidth = 2;
      for (let i = 0; i <= cells; i += 1) {
        const p = i * cellSize;
        ctx.beginPath();
        ctx.moveTo(p, 0);
        ctx.lineTo(p, size);
        ctx.moveTo(0, p);
        ctx.lineTo(size, p);
        ctx.stroke();
      }

      // Muted corner dots
      ctx.fillStyle = isDark ? 'rgba(56, 189, 248, 0.25)' : 'rgba(100, 116, 139, 0.36)';
      for (let r = 0; r < cells; r += 1) {
        for (let c = 0; c < cells; c += 1) {
          const x = c * cellSize;
          const y = r * cellSize;
          const inset = 10;
          const dots = [
            [x + inset, y + inset],
            [x + cellSize - inset, y + inset],
            [x + inset, y + cellSize - inset],
            [x + cellSize - inset, y + cellSize - inset],
          ];
          for (const [dx, dy] of dots) {
            ctx.beginPath();
            ctx.arc(dx, dy, 1.8, 0, Math.PI * 2);
            ctx.fill();
          }
        }
      }
    }
  }

  const tex = new THREE.CanvasTexture(canvas);
  tex.wrapS = THREE.RepeatWrapping;
  tex.wrapT = THREE.RepeatWrapping;
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.anisotropy = 4;
  tex.needsUpdate = true;

  markSharedTexture(tex);
  floorTextureCache.set(key, tex);
  return tex;
}

function drawRoundedRect(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
): void {
  const radius = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.arcTo(x + w, y, x + w, y + h, radius);
  ctx.arcTo(x + w, y + h, x, y + h, radius);
  ctx.arcTo(x, y + h, x, y, radius);
  ctx.arcTo(x, y, x + w, y, radius);
  ctx.closePath();
}

/**
 * Crisp 256×144 Marvis-style macOS/Khora live desktop UI rendered onto a CanvasTexture.
 */
export function createMonitorScreenTexture(
  state: MonitorScreenState,
  accent: string,
  isDark: boolean,
): THREE.CanvasTexture {
  const safeAccent = accent || '#0284C7';
  const key = `${state}:${safeAccent}:${isDark ? 'dark' : 'light'}`;
  const existing = monitorScreenTextureCache.get(key);
  if (existing) return existing;

  const w = 256;
  const h = 144;
  const canvas = document.createElement('canvas');
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext('2d');

  if (ctx) {
    if (state === 'ready') {
      // Bright Marvis sky-blue desktop wallpaper
      const bg = ctx.createLinearGradient(0, 0, w, h);
      bg.addColorStop(0, '#4EA8FF');
      bg.addColorStop(0.55, '#8FD0FF');
      bg.addColorStop(1, '#CFEAFF');
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, w, h);

      // Soft translucent top menu bar
      ctx.fillStyle = 'rgba(255, 255, 255, 0.55)';
      ctx.fillRect(0, 0, w, 12);
      ctx.fillStyle = 'rgba(15, 23, 42, 0.5)';
      ctx.fillRect(8, 4, 18, 4);
      ctx.fillRect(w - 28, 4, 20, 4);

      // Clean floating white macOS/Khora app window
      ctx.save();
      ctx.shadowColor = 'rgba(15, 23, 42, 0.22)';
      ctx.shadowBlur = 10;
      ctx.shadowOffsetY = 4;
      ctx.fillStyle = '#FFFFFF';
      drawRoundedRect(ctx, 28, 20, 200, 100, 8);
      ctx.fill();
      ctx.restore();

      // Window sidebar
      ctx.fillStyle = '#F1F5F9';
      drawRoundedRect(ctx, 28, 20, 48, 100, 8);
      ctx.fill();
      ctx.fillRect(68, 20, 8, 100);

      // macOS window traffic-light dots
      const dots = ['#FF5F56', '#FFBD2E', '#27C93F'];
      dots.forEach((col, idx) => {
        ctx.fillStyle = col;
        ctx.beginPath();
        ctx.arc(39 + idx * 9, 30, 2.7, 0, Math.PI * 2);
        ctx.fill();
      });

      // Sidebar nav pills
      for (let i = 0; i < 4; i += 1) {
        ctx.fillStyle = i === 0 ? safeAccent : '#CBD5E1';
        drawRoundedRect(ctx, 36, 44 + i * 14, 30, 6, 3);
        ctx.fill();
      }

      // Main pane header + clean UI cards
      ctx.fillStyle = safeAccent;
      drawRoundedRect(ctx, 86, 28, 64, 7, 3);
      ctx.fill();

      ctx.fillStyle = '#E2E8F0';
      drawRoundedRect(ctx, 86, 42, 130, 28, 5);
      ctx.fill();
      ctx.fillStyle = '#FFFFFF';
      drawRoundedRect(ctx, 92, 48, 46, 16, 3);
      ctx.fill();
      ctx.fillStyle = '#BAE6FD';
      drawRoundedRect(ctx, 144, 48, 66, 16, 3);
      ctx.fill();

      // Content rows
      for (let i = 0; i < 3; i += 1) {
        ctx.fillStyle = i === 0 ? '#CBD5E1' : '#E2E8F0';
        drawRoundedRect(ctx, 86, 78 + i * 11, 126 - i * 18, 6, 3);
        ctx.fill();
      }

      // Bottom macOS dock pill
      ctx.fillStyle = 'rgba(255, 255, 255, 0.72)';
      drawRoundedRect(ctx, 88, 127, 80, 11, 5);
      ctx.fill();
      const dockCols = ['#38BDF8', '#22C55E', '#F59E0B', '#A855F7', '#F43F5E'];
      dockCols.forEach((c, idx) => {
        ctx.fillStyle = c;
        drawRoundedRect(ctx, 96 + idx * 14, 129, 8, 7, 2);
        ctx.fill();
      });
    } else if (state === 'busy') {
      // Luminous blue-cyan active IDE & agent streaming workspace
      const bg = ctx.createLinearGradient(0, 0, w, h);
      bg.addColorStop(0, '#0B172A');
      bg.addColorStop(1, '#122B4A');
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, w, h);

      // Top IDE titlebar
      ctx.fillStyle = '#1E293B';
      ctx.fillRect(0, 0, w, 16);
      ['#FF5F56', '#FFBD2E', '#27C93F'].forEach((col, idx) => {
        ctx.fillStyle = col;
        ctx.beginPath();
        ctx.arc(11 + idx * 9, 8, 2.6, 0, Math.PI * 2);
        ctx.fill();
      });

      // Active accent tab
      ctx.fillStyle = '#0EA5E9';
      drawRoundedRect(ctx, 46, 3, 56, 10, 3);
      ctx.fill();

      // Left file tree rail
      ctx.fillStyle = '#0F1F38';
      ctx.fillRect(0, 16, 48, h - 16);
      for (let i = 0; i < 6; i += 1) {
        ctx.fillStyle = i === 1 ? '#38BDF8' : '#334155';
        drawRoundedRect(ctx, 8, 24 + i * 13, 30 - (i % 2) * 8, 5, 2);
        ctx.fill();
      }

      // Luminous syntax-highlighted code lines
      const codeColors = ['#38BDF8', '#34D399', '#FBBF24', '#A78BFA', '#60A5FA', '#E2E8F0'];
      for (let i = 0; i < 7; i += 1) {
        const y = 26 + i * 12;
        const indent = (i % 3) * 10;
        ctx.fillStyle = codeColors[i % codeColors.length];
        drawRoundedRect(ctx, 58 + indent, y, 42 + ((i * 19) % 44), 5, 2);
        ctx.fill();
        ctx.fillStyle = codeColors[(i + 2) % codeColors.length];
        drawRoundedRect(ctx, 112 + indent + ((i * 11) % 30), y, 36 + ((i * 17) % 32), 5, 2);
        ctx.fill();
      }

      // Live agent progress bar at bottom
      ctx.fillStyle = '#1E293B';
      drawRoundedRect(ctx, 58, 118, 182, 12, 6);
      ctx.fill();
      const progGrad = ctx.createLinearGradient(58, 0, 200, 0);
      progGrad.addColorStop(0, safeAccent);
      progGrad.addColorStop(1, '#38BDF8');
      ctx.fillStyle = progGrad;
      drawRoundedRect(ctx, 60, 120, 134, 8, 4);
      ctx.fill();
    } else if (state === 'sleeping') {
      // Sleek matte dark off-screen with subtle grey z z Z glyph (Marvis signature)
      const bg = ctx.createRadialGradient(w * 0.5, h * 0.5, 10, w * 0.5, h * 0.5, w * 0.65);
      bg.addColorStop(0, '#243042');
      bg.addColorStop(1, '#111827');
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, w, h);

      ctx.fillStyle = '#64748B';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.font = '600 18px system-ui, -apple-system, sans-serif';
      ctx.fillText('z', 96, 82);
      ctx.font = '600 24px system-ui, -apple-system, sans-serif';
      ctx.fillStyle = '#7C8BA1';
      ctx.fillText('z', 124, 72);
      ctx.font = '700 32px system-ui, -apple-system, sans-serif';
      ctx.fillStyle = '#94A3B8';
      ctx.fillText('Z', 158, 60);
    } else if (state === 'blocked') {
      // Warm amber security approval dialog with lock badge
      const bg = ctx.createLinearGradient(0, 0, w, h);
      bg.addColorStop(0, '#451A03');
      bg.addColorStop(1, '#291003');
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, w, h);

      // Modal dialog card
      ctx.fillStyle = '#FFFBEB';
      drawRoundedRect(ctx, 34, 18, 188, 108, 10);
      ctx.fill();

      // Amber top header bar
      ctx.fillStyle = '#F59E0B';
      drawRoundedRect(ctx, 34, 18, 188, 28, 10);
      ctx.fill();
      ctx.fillRect(34, 34, 188, 12);

      // Lock badge circle
      ctx.fillStyle = '#FEF3C7';
      ctx.beginPath();
      ctx.arc(128, 68, 18, 0, Math.PI * 2);
      ctx.fill();

      // Padlock shackle & body
      ctx.strokeStyle = '#D97706';
      ctx.lineWidth = 3;
      ctx.beginPath();
      ctx.arc(128, 63, 6.5, Math.PI, 0);
      ctx.stroke();
      ctx.fillStyle = '#D97706';
      drawRoundedRect(ctx, 118, 64, 20, 14, 3);
      ctx.fill();

      // Action buttons
      ctx.fillStyle = '#E2E8F0';
      drawRoundedRect(ctx, 64, 96, 56, 18, 5);
      ctx.fill();
      ctx.fillStyle = '#F59E0B';
      drawRoundedRect(ctx, 136, 96, 56, 18, 5);
      ctx.fill();
    } else if (state === 'exhausted') {
      // Rose-red quota alert banner
      const bg = ctx.createLinearGradient(0, 0, w, h);
      bg.addColorStop(0, '#3B0A18');
      bg.addColorStop(1, '#1A0810');
      ctx.fillStyle = bg;
      ctx.fillRect(0, 0, w, h);

      // Alert banner
      ctx.fillStyle = '#F43F5E';
      drawRoundedRect(ctx, 24, 22, 208, 42, 8);
      ctx.fill();

      // Warning triangle icon
      ctx.fillStyle = '#FFF1F2';
      ctx.beginPath();
      ctx.moveTo(52, 31);
      ctx.lineTo(65, 53);
      ctx.lineTo(39, 53);
      ctx.closePath();
      ctx.fill();
      ctx.fillStyle = '#E11D48';
      ctx.fillRect(50.5, 38, 3, 7);
      ctx.fillRect(50.5, 47, 3, 3);

      // Banner text bars
      ctx.fillStyle = '#FFFFFF';
      drawRoundedRect(ctx, 76, 33, 98, 7, 3);
      ctx.fill();
      ctx.fillStyle = 'rgba(255,255,255,0.72)';
      drawRoundedRect(ctx, 76, 45, 130, 5, 2.5);
      ctx.fill();

      // Depleted quota bar (100% full rose)
      ctx.fillStyle = '#4C0519';
      drawRoundedRect(ctx, 24, 82, 208, 22, 6);
      ctx.fill();
      ctx.fillStyle = '#FB7185';
      drawRoundedRect(ctx, 28, 86, 200, 14, 4);
      ctx.fill();
    } else {
      // 'offboarded': flat dark charcoal powered-off monitor with subtle glass sheen
      ctx.fillStyle = '#181D26';
      ctx.fillRect(0, 0, w, h);
      ctx.fillStyle = 'rgba(255, 255, 255, 0.035)';
      ctx.beginPath();
      ctx.moveTo(0, 0);
      ctx.lineTo(w * 0.58, 0);
      ctx.lineTo(w * 0.22, h);
      ctx.lineTo(0, h);
      ctx.closePath();
      ctx.fill();
    }
  }

  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  tex.anisotropy = 4;
  tex.needsUpdate = true;

  markSharedTexture(tex);
  monitorScreenTextureCache.set(key, tex);
  return tex;
}

// ---------------------------------------------------------------------------
// Internal Geometry & Material Helpers
// ---------------------------------------------------------------------------

function makeMatte(
  color: number | string,
  roughness = 0.56,
  metalness = 0.04,
): THREE.MeshStandardMaterial {
  return new THREE.MeshStandardMaterial({
    color,
    roughness,
    metalness,
  });
}

function makeMetal(
  color: number | string,
  roughness = 0.34,
  metalness = 0.58,
): THREE.MeshStandardMaterial {
  return new THREE.MeshStandardMaterial({
    color,
    roughness,
    metalness,
  });
}

function makeGlass(
  color: number | string,
  opacity: number,
  roughness = 0.14,
): THREE.MeshPhysicalMaterial {
  return new THREE.MeshPhysicalMaterial({
    color,
    roughness,
    metalness: 0.05,
    transparent: true,
    opacity,
    depthWrite: false,
  });
}

function addBox(
  parent: THREE.Object3D,
  w: number,
  h: number,
  d: number,
  mat: THREE.Material,
  x: number,
  y: number,
  z: number,
  castShadow = true,
  receiveShadow = true,
): THREE.Mesh {
  const mesh = new THREE.Mesh(new THREE.BoxGeometry(w, h, d), mat);
  mesh.position.set(x, y, z);
  mesh.castShadow = castShadow;
  mesh.receiveShadow = receiveShadow;
  parent.add(mesh);
  return mesh;
}

function addSoftGroundShadow(
  parent: THREE.Object3D,
  w: number,
  d: number,
  x = 0,
  z = 0,
  y = 0.008,
  opacity = 0.9,
): THREE.Mesh {
  const geo = new THREE.PlaneGeometry(w, d);
  const mat = new THREE.MeshBasicMaterial({
    map: createSoftShadowTexture(),
    transparent: true,
    opacity,
    depthWrite: false,
  });
  const mesh = new THREE.Mesh(geo, mat);
  mesh.rotation.x = -Math.PI / 2;
  mesh.position.set(x, y, z);
  mesh.castShadow = false;
  mesh.receiveShadow = false;
  parent.add(mesh);
  return mesh;
}

function createRoundedRectShape(w: number, d: number, r: number): THREE.Shape {
  const hw = w / 2;
  const hd = d / 2;
  const radius = Math.min(r, hw, hd);
  const shape = new THREE.Shape();
  shape.moveTo(-hw + radius, -hd);
  shape.lineTo(hw - radius, -hd);
  shape.quadraticCurveTo(hw, -hd, hw, -hd + radius);
  shape.lineTo(hw, hd - radius);
  shape.quadraticCurveTo(hw, hd, hw - radius, hd);
  shape.lineTo(-hw + radius, hd);
  shape.quadraticCurveTo(-hw, hd, -hw, hd - radius);
  shape.lineTo(-hw, -hd + radius);
  shape.quadraticCurveTo(-hw, -hd, -hw + radius, -hd);
  return shape;
}

/**
 * Adds a crisp architectural floor highlight frame (used for selection, hover, or drop zones).
 */
function addFloorHighlightFrame(
  parent: THREE.Object3D,
  w: number,
  d: number,
  accent: string,
  thickness: number,
  opacity: number,
  y = 0.018,
  fillAlpha = 0,
): void {
  const color = new THREE.Color(accent || '#0284C7');
  const frameMat = new THREE.MeshStandardMaterial({
    color,
    emissive: color,
    emissiveIntensity: opacity > 0.7 ? 0.75 : 0.42,
    roughness: 0.35,
    metalness: 0.1,
    transparent: opacity < 1,
    opacity,
    depthWrite: false,
  });

  const h = 0.012;
  addBox(parent, w, h, thickness, frameMat, 0, y, -d / 2 + thickness / 2, false, false);
  addBox(parent, w, h, thickness, frameMat, 0, y, d / 2 - thickness / 2, false, false);
  addBox(
    parent,
    thickness,
    h,
    Math.max(0.05, d - thickness * 2),
    frameMat,
    -w / 2 + thickness / 2,
    y,
    0,
    false,
    false,
  );
  addBox(
    parent,
    thickness,
    h,
    Math.max(0.05, d - thickness * 2),
    frameMat,
    w / 2 - thickness / 2,
    y,
    0,
    false,
    false,
  );

  if (fillAlpha > 0) {
    const fillMat = new THREE.MeshBasicMaterial({
      color,
      transparent: true,
      opacity: fillAlpha,
      depthWrite: false,
    });
    const fill = new THREE.Mesh(new THREE.PlaneGeometry(w, d), fillMat);
    fill.rotation.x = -Math.PI / 2;
    fill.position.y = y - 0.002;
    fill.castShadow = false;
    fill.receiveShadow = false;
    parent.add(fill);
  }
}

function tagComponentHierarchy(
  root: THREE.Object3D,
  comp: Pick<FloorplanComponent, 'id' | 'type'>,
): void {
  root.userData = { ...(root.userData ?? {}), compId: comp.id, compType: comp.type };
  root.traverse((child) => {
    child.userData = { ...(child.userData ?? {}), compId: comp.id, compType: comp.type };
  });
}

/**
 * Builds a sculpted 3D ergonomic swivel chair centered on its seat post at local (0, 0, 0),
 * facing -Z (so its backrest stands at local z = +0.22m).
 * When placed at workstation z = +0.52m, the curved backrest lands at z = +0.74m!
 */
function buildErgonomicSwivelChair(
  palette: StudioPalette,
  accent?: string,
  compact = false,
): THREE.Group {
  const chair = new THREE.Group();
  const s = compact ? 0.88 : 1.0;

  const chromeMat = makeMetal(palette.chairFrame, 0.3, 0.62);
  const darkWheelMat = makeMatte(palette.darkMetal, 0.55, 0.25);
  const seatMat = makeMatte(palette.chairSeat, 0.62, 0.04);
  const backMat = makeMatte(palette.chairBack, 0.54, 0.04);

  // 5-star radial base with tiny caster wheels (y = 0.06m)
  const hub = new THREE.Mesh(new THREE.CylinderGeometry(0.042 * s, 0.048 * s, 0.05, 14), chromeMat);
  hub.position.set(0, 0.065, 0);
  hub.castShadow = true;
  hub.receiveShadow = true;
  chair.add(hub);

  const armLen = 0.25 * s;
  for (let i = 0; i < 5; i += 1) {
    const angle = (i / 5) * Math.PI * 2 + Math.PI / 10;
    const dx = Math.sin(angle);
    const dz = Math.cos(angle);

    const leg = new THREE.Mesh(new THREE.BoxGeometry(0.028 * s, 0.024, armLen), chromeMat);
    leg.position.set(dx * (armLen * 0.5), 0.056, dz * (armLen * 0.5));
    leg.rotation.y = angle;
    leg.castShadow = true;
    leg.receiveShadow = true;
    chair.add(leg);

    const caster = new THREE.Mesh(
      new THREE.CylinderGeometry(0.024 * s, 0.024 * s, 0.028 * s, 10),
      darkWheelMat,
    );
    caster.rotation.z = Math.PI / 2;
    caster.rotation.y = angle;
    caster.position.set(dx * (armLen - 0.015), 0.024 * s, dz * (armLen - 0.015));
    caster.castShadow = true;
    chair.add(caster);
  }

  // Central gas-lift cylinder (y = 0.06 .. 0.42m)
  const piston = new THREE.Mesh(
    new THREE.CylinderGeometry(0.028 * s, 0.032 * s, 0.35, 14),
    chromeMat,
  );
  piston.position.set(0, 0.24, 0);
  piston.castShadow = true;
  piston.receiveShadow = true;
  chair.add(piston);

  // Under-seat tilt housing
  addBox(chair, 0.16 * s, 0.045, 0.18 * s, darkWheelMat, 0, 0.405, 0.01);

  // Rounded matte seat cushion (0.50m × 0.07m × 0.46m at y = 0.44m)
  const seatShape = createRoundedRectShape(0.5 * s, 0.46 * s, 0.1 * s);
  const seatGeo = new THREE.ExtrudeGeometry(seatShape, {
    depth: 0.055,
    bevelEnabled: true,
    bevelThickness: 0.012,
    bevelSize: 0.012,
    bevelSegments: 2,
  });
  seatGeo.rotateX(Math.PI / 2);
  const seatMesh = new THREE.Mesh(seatGeo, seatMat);
  seatMesh.position.set(0, 0.468, 0);
  seatMesh.castShadow = true;
  seatMesh.receiveShadow = true;
  chair.add(seatMesh);

  // Slender L-shaped ergonomic armrests
  for (const side of [-1, 1]) {
    const ax = side * 0.265 * s;
    addBox(chair, 0.026 * s, 0.15, 0.032 * s, chromeMat, ax, 0.51, 0.04 * s);
    addBox(chair, 0.045 * s, 0.024, 0.24 * s, backMat, ax, 0.585, 0.01 * s);
  }

  // Spine bracket linking under-seat to vertical backrest
  addBox(chair, 0.07 * s, 0.032, 0.22 * s, chromeMat, 0, 0.425, 0.13 * s);
  addBox(chair, 0.065 * s, 0.34, 0.032 * s, chromeMat, 0, 0.59, 0.245 * s);

  // Curved ergonomic vertical backrest (0.48m × 0.54m × 0.07m, y = 0.46 .. 1.00m, z = +0.22m)
  const backGroup = new THREE.Group();
  backGroup.position.set(0, 0.73, 0.22 * s);
  backGroup.rotation.x = 0.06; // subtle ergonomic recline

  // Center lumbar panel
  addBox(backGroup, 0.32 * s, 0.52 * s, 0.062 * s, backMat, 0, 0, 0);

  // Gently angled left/right ergonomic bolster wings
  for (const side of [-1, 1]) {
    const wing = new THREE.Mesh(
      new THREE.BoxGeometry(0.105 * s, 0.5 * s, 0.056 * s),
      backMat,
    );
    wing.position.set(side * 0.195 * s, 0, -0.022 * s);
    wing.rotation.y = side * 0.34;
    wing.castShadow = true;
    wing.receiveShadow = true;
    backGroup.add(wing);
  }

  // Optional crisp subtle accent lumbar trim strip on the outer rear of backrest
  if (accent) {
    const trimMat = makeMatte(accent, 0.42, 0.12);
    addBox(backGroup, 0.22 * s, 0.032, 0.014, trimMat, 0, 0.18 * s, 0.035 * s, false, false);
  }

  chair.add(backGroup);
  return chair;
}

// ---------------------------------------------------------------------------
// 1. Hero Studio Shell Builder
// ---------------------------------------------------------------------------

/**
 * Builds the beveled architectural floor slab and cutaway perimeter walls
 * with dynamic recessed North panoramic glass bay windows and a low South entrance curb.
 */
export function buildStudioShellGroup(
  shell: FloorplanDocument['shell'],
  isDark: boolean,
): THREE.Group {
  const palette = getPalette(isDark);
  const group = new THREE.Group();
  group.name = 'studio_shell';

  const w = shell.w * WORLD_SCALE;
  const h = shell.h * WORLD_SCALE;
  const cx = (shell.x + shell.w * 0.5) * WORLD_SCALE;
  const cz = (shell.y + shell.h * 0.5) * WORLD_SCALE;
  group.position.set(cx, 0, cz);

  const floorTopMat = makeMatte(palette.floorSlabTop, 0.76, 0.02);
  const floorSideMat = makeMatte(palette.floorSlabSide, 0.68, 0.04);
  const wallMat = makeMatte(palette.wallMain, 0.58, 0.03);
  const wallCapMat = makeMatte(palette.wallCap, 0.48, 0.08);
  const baseboardMat = makeMatte(palette.wallBaseboard, 0.52, 0.05);
  const alumMat = makeMetal(palette.aluminum, 0.32, 0.62);
  const glassMat = makeGlass(palette.glassTint, palette.glassOpacity, 0.08);

  // Two-tier beveled architectural plinth floor slab (y = -0.28 .. 0)
  addBox(group, w, 0.19, h, floorTopMat, 0, -0.095, 0, false, true);
  addBox(group, w + 0.18, 0.09, h + 0.18, floorSideMat, 0, -0.235, 0, true, true);

  // Outer wall dimensions
  const northH = 1.45;
  const northT = 0.24;
  const sideH = 1.25;
  const sideT = 0.22;
  const southH = 0.24;
  const southT = 0.22;

  // --- NORTH WALL (z = -h / 2) with dynamic recessed panoramic glass bay windows ---
  const northZ = -h / 2 + northT / 2;
  const bayCount = Math.max(2, Math.min(5, Math.floor((w - 2.4) / 4.2)));
  const outerMargin = 1.1;
  const pierW = 0.58;
  const usableW = Math.max(2.0, w - outerMargin * 2);
  const bayW = Math.max(1.4, (usableW - pierW * (bayCount - 1)) / bayCount);
  const sillH = 0.36;
  const lintelH = 0.14;
  const winH = northH - sillH - lintelH;
  const winY = sillH + winH / 2;

  // Left & right solid corner sections
  addBox(group, outerMargin, northH, northT, wallMat, -w / 2 + outerMargin / 2, northH / 2, northZ);
  addBox(group, outerMargin, northH, northT, wallMat, w / 2 - outerMargin / 2, northH / 2, northZ);

  // Continuous low sill & top lintel across window span
  const spanW = w - outerMargin * 2;
  addBox(group, spanW, sillH, northT, wallMat, 0, sillH / 2, northZ);
  addBox(group, spanW, lintelH, northT, wallMat, 0, northH - lintelH / 2, northZ);

  // Continuous crisp cutaway top cap on North wall
  addBox(group, w, 0.026, northT + 0.02, wallCapMat, 0, northH + 0.013, northZ, false, true);
  // Inner baseboard along North wall
  addBox(
    group,
    w - sideT * 2,
    0.08,
    0.025,
    baseboardMat,
    0,
    0.04,
    -h / 2 + northT + 0.012,
    false,
    true,
  );

  // Populate recessed panoramic glass bays and structural piers
  let cursorX = -w / 2 + outerMargin;
  for (let i = 0; i < bayCount; i += 1) {
    const bayCenterX = cursorX + bayW / 2;

    // Aluminum perimeter frame (recessed slightly inside northT)
    const frameDepth = 0.07;
    addBox(group, bayW, 0.045, frameDepth, alumMat, bayCenterX, sillH + 0.022, northZ, false, true);
    addBox(
      group,
      bayW,
      0.045,
      frameDepth,
      alumMat,
      bayCenterX,
      sillH + winH - 0.022,
      northZ,
      false,
      true,
    );
    addBox(group, 0.045, winH, frameDepth, alumMat, cursorX + 0.022, winY, northZ, false, true);
    addBox(
      group,
      0.045,
      winH,
      frameDepth,
      alumMat,
      cursorX + bayW - 0.022,
      winY,
      northZ,
      false,
      true,
    );

    // Intermediate vertical aluminum mullions
    const subPanes = bayW > 3.2 ? 3 : 2;
    for (let m = 1; m < subPanes; m += 1) {
      const mx = cursorX + (bayW * m) / subPanes;
      addBox(group, 0.036, winH - 0.04, 0.055, alumMat, mx, winY, northZ, false, true);
    }

    // Translucent panoramic sky-blue glass pane
    addBox(
      group,
      bayW - 0.06,
      winH - 0.06,
      0.022,
      glassMat,
      bayCenterX,
      winY,
      northZ,
      false,
      false,
    );

    // Subtle interior sill ledge
    addBox(
      group,
      bayW + 0.04,
      0.024,
      northT + 0.06,
      wallCapMat,
      bayCenterX,
      sillH + 0.008,
      northZ + 0.02,
      false,
      true,
    );

    cursorX += bayW;
    if (i < bayCount - 1) {
      addBox(group, pierW, winH, northT, wallMat, cursorX + pierW / 2, winY, northZ);
      cursorX += pierW;
    }
  }

  // --- WEST & EAST CUTAWAY WALLS (height 1.25m, thickness 0.22m) ---
  const sideLen = h - northT;
  const sideCenterZ = northT / 2;
  for (const dir of [-1, 1]) {
    const wx = dir * (w / 2 - sideT / 2);
    addBox(group, sideT, sideH, sideLen, wallMat, wx, sideH / 2, sideCenterZ);
    addBox(
      group,
      sideT + 0.02,
      0.026,
      sideLen,
      wallCapMat,
      wx,
      sideH + 0.013,
      sideCenterZ,
      false,
      true,
    );
    // Inner architectural baseboard
    addBox(
      group,
      0.025,
      0.08,
      sideLen - southT,
      baseboardMat,
      dir * (w / 2 - sideT - 0.012),
      0.04,
      (northT - southT) / 2,
      false,
      true,
    );
  }

  // --- SOUTH ENTRANCE LOW CUTAWAY CURB (height 0.24m) with open main entrance gap ---
  const southZ = h / 2 - southT / 2;
  const entLocalX = (shell.entrance_x - (shell.x + shell.w * 0.5)) * WORLD_SCALE;
  const doorHalfW = 1.2; // 2.4m wide main entrance
  const minEdge = -w / 2 + sideT;
  const maxEdge = w / 2 - sideT;
  const gapLeft = Math.max(minEdge + 0.3, Math.min(maxEdge - doorHalfW * 2 - 0.3, entLocalX - doorHalfW));
  const gapRight = Math.min(maxEdge - 0.3, gapLeft + doorHalfW * 2);

  const leftLen = gapLeft - minEdge;
  if (leftLen > 0.05) {
    const lx = minEdge + leftLen / 2;
    addBox(group, leftLen, southH, southT, wallMat, lx, southH / 2, southZ);
    addBox(group, leftLen, 0.022, southT + 0.02, wallCapMat, lx, southH + 0.011, southZ, false, true);
  }

  const rightLen = maxEdge - gapRight;
  if (rightLen > 0.05) {
    const rx = gapRight + rightLen / 2;
    addBox(group, rightLen, southH, southT, wallMat, rx, southH / 2, southZ);
    addBox(group, rightLen, 0.022, southT + 0.02, wallCapMat, rx, southH + 0.011, southZ, false, true);
  }

  // Entrance threshold welcome plate & sleek low aluminum entry posts
  const gapCenter = (gapLeft + gapRight) / 2;
  const gapWidth = gapRight - gapLeft;
  addBox(group, gapWidth, 0.014, 0.36, alumMat, gapCenter, 0.007, southZ, false, true);
  addBox(group, 0.08, southH + 0.06, southT + 0.02, alumMat, gapLeft, (southH + 0.06) / 2, southZ);
  addBox(group, 0.08, southH + 0.06, southT + 0.02, alumMat, gapRight, (southH + 0.06) / 2, southZ);

  group.userData = { isStudioShell: true };
  return group;
}

// ---------------------------------------------------------------------------
// 2. Room Zone Builder (Floor Inlay + Cutaway Frosted-Glass Partitions)
// ---------------------------------------------------------------------------

function buildGlassPartitionSpan(
  length: number,
  height: number,
  thickness: number,
  alumMat: THREE.Material,
  glassMat: THREE.Material,
): THREE.Group {
  const seg = new THREE.Group();
  if (length <= 0.08) return seg;

  const baseH = 0.085;
  const topH = 0.055;
  const paneH = Math.max(0.1, height - baseH - topH);
  const paneY = baseH + paneH / 2;

  // Brushed aluminum base rail & top cap rail
  addBox(seg, length, baseH, thickness, alumMat, 0, baseH / 2, 0);
  addBox(seg, length, topH, thickness, alumMat, 0, height - topH / 2, 0);

  // Translucent frosted glass panel
  addBox(seg, Math.max(0.04, length - 0.04), paneH, 0.026, glassMat, 0, paneY, 0, false, false);

  // Vertical aluminum end posts + intermediate mullions every ~2.2m
  const postW = 0.042;
  addBox(seg, postW, height, thickness * 0.96, alumMat, -length / 2 + postW / 2, height / 2, 0);
  addBox(seg, postW, height, thickness * 0.96, alumMat, length / 2 - postW / 2, height / 2, 0);

  const panels = Math.max(1, Math.round(length / 2.2));
  for (let i = 1; i < panels; i += 1) {
    const mx = -length / 2 + (length * i) / panels;
    addBox(seg, 0.032, paneH + 0.02, thickness * 0.72, alumMat, mx, paneY, 0, false, true);
  }

  return seg;
}

/**
 * Builds an interior zoned room with world-tiled architectural flooring and
 * real 3D cutaway frosted-glass partition walls with an open 48px (0.96m) doorway gap.
 */
export function buildRoomZoneGroup(
  zone: FloorplanComponent,
  isDark: boolean,
  isSelected: boolean,
  isDropHighlight: boolean,
): THREE.Group {
  const palette = getPalette(isDark);
  const group = new THREE.Group();
  group.name = `room_zone_${zone.id}`;

  const w = zone.w * WORLD_SCALE;
  const d = zone.h * WORLD_SCALE;
  group.position.set(
    (zone.x + zone.w * 0.5) * WORLD_SCALE,
    0,
    (zone.y + zone.h * 0.5) * WORLD_SCALE,
  );

  // World-scaled UV floor inlay plane (y = 0.012) so textures stay physically consistent across sizes
  const floorMatType: FloorMaterial = zone.floor_material ?? 'wood';
  const floorTex = createFloorMaterialTexture(floorMatType, isDark);
  const tileMeters = floorMatType === 'tech' ? 1.8 : 2.4;
  const inlayW = Math.max(0.2, w - 0.06);
  const inlayD = Math.max(0.2, d - 0.06);
  const floorGeo = new THREE.PlaneGeometry(inlayW, inlayD);
  const uv = floorGeo.attributes.uv;
  const repeatX = inlayW / tileMeters;
  const repeatY = inlayD / tileMeters;
  for (let i = 0; i < uv.count; i += 1) {
    uv.setXY(i, uv.getX(i) * repeatX, uv.getY(i) * repeatY);
  }
  uv.needsUpdate = true;

  const floorMeshMat = new THREE.MeshStandardMaterial({
    map: floorTex,
    roughness: floorMatType === 'tile' ? 0.45 : floorMatType === 'carpet' ? 0.92 : 0.62,
    metalness: floorMatType === 'tech' ? 0.14 : 0.02,
  });
  const floorMesh = new THREE.Mesh(floorGeo, floorMeshMat);
  floorMesh.rotation.x = -Math.PI / 2;
  floorMesh.position.y = 0.012;
  floorMesh.castShadow = false;
  floorMesh.receiveShadow = true;
  group.add(floorMesh);

  // Cutaway frosted-glass partition walls (height = 1.08m, thickness = 0.09m)
  const wallH = 1.08;
  const wallT = 0.09;
  const doorGap = 48 * WORLD_SCALE; // exact 0.96m doorway matching pathfinding
  const rawDoorSide =
    typeof zone.custom_props?.door_side === 'string' ? zone.custom_props.door_side : 'bottom';
  const doorSide: 'bottom' | 'left' | 'right' | 'top' =
    rawDoorSide === 'top' || rawDoorSide === 'left' || rawDoorSide === 'right'
      ? rawDoorSide
      : 'bottom';

  const alumMat = makeMetal(palette.aluminum, 0.32, 0.6);
  const glassMat = makeGlass(palette.frostedGlass, palette.frostedOpacity, 0.22);
  const thresholdMat = makeMetal(isDark ? 0x475569 : 0xb8c4d2, 0.38, 0.48);

  const addWallSide = (
    side: 'top' | 'bottom' | 'left' | 'right',
    totalLen: number,
    hasDoor: boolean,
  ) => {
    const isHorizontal = side === 'top' || side === 'bottom';
    const sideContainer = new THREE.Group();
    if (side === 'top') {
      sideContainer.position.set(0, 0, -d / 2);
    } else if (side === 'bottom') {
      sideContainer.position.set(0, 0, d / 2);
    } else if (side === 'left') {
      sideContainer.position.set(-w / 2, 0, 0);
      sideContainer.rotation.y = Math.PI / 2;
    } else {
      sideContainer.position.set(w / 2, 0, 0);
      sideContainer.rotation.y = Math.PI / 2;
    }

    const canCarveDoor = hasDoor && totalLen > doorGap + 0.5;
    if (canCarveDoor) {
      const segLen = (totalLen - doorGap) / 2;
      const leftSeg = buildGlassPartitionSpan(segLen, wallH, wallT, alumMat, glassMat);
      leftSeg.position.x = -(doorGap / 2 + segLen / 2);
      sideContainer.add(leftSeg);

      const rightSeg = buildGlassPartitionSpan(segLen, wallH, wallT, alumMat, glassMat);
      rightSeg.position.x = doorGap / 2 + segLen / 2;
      sideContainer.add(rightSeg);

      // Sleek recessed doorway threshold strip on floor
      addBox(sideContainer, doorGap, 0.008, 0.16, thresholdMat, 0, 0.016, 0, false, true);
    } else {
      const fullSeg = buildGlassPartitionSpan(
        isHorizontal ? totalLen : totalLen - wallT,
        wallH,
        wallT,
        alumMat,
        glassMat,
      );
      sideContainer.add(fullSeg);
    }

    group.add(sideContainer);
  };

  if (zone.w > 130 || zone.h > 130) {
    addWallSide('top', w, doorSide === 'top');
    addWallSide('bottom', w, doorSide === 'bottom');
    addWallSide('left', d, doorSide === 'left');
    addWallSide('right', d, doorSide === 'right');

    // Clean corner architectural posts
    for (const sx of [-1, 1]) {
      for (const sz of [-1, 1]) {
        addBox(group, wallT + 0.012, wallH + 0.01, wallT + 0.012, alumMat, sx * (w / 2), wallH / 2, sz * (d / 2));
      }
    }
  }

  // Selection or drop-target glowing accent floor perimeter frame
  if (isDropHighlight || isSelected) {
    addFloorHighlightFrame(
      group,
      w - 0.14,
      d - 0.14,
      zone.accent ?? '#0284C7',
      isDropHighlight ? 0.09 : 0.065,
      isDropHighlight ? 0.96 : 0.82,
      0.022,
      isDropHighlight ? 0.12 : 0.04,
    );
  }

  tagComponentHierarchy(group, zone);
  return group;
}

// ---------------------------------------------------------------------------
// 3. Hero Marvis Workstation Builder
// ---------------------------------------------------------------------------

/**
 * Builds the hero Marvis workstation (desk + pedestal drawers + standing Retina monitor +
 * accessories + sculpted 3D ergonomic swivel chair at z = +0.52m with backrest at z = +0.74m).
 */
export function buildWorkstationGroup(
  comp: FloorplanComponent,
  opts: WorkstationBuildOptions,
): THREE.Group {
  const palette = getPalette(opts.isDark);
  const group = new THREE.Group();
  group.name = `workstation_${comp.id}`;

  group.position.set(
    (comp.x + comp.w * 0.5) * WORLD_SCALE,
    0,
    (comp.y + comp.h * 0.5) * WORLD_SCALE,
  );
  group.rotation.y = floorRotationToThreeY(comp.rotation);

  // Match BlueprintFloorplan.tsx furnScale formula for exact footprint parity
  const furnScale = Math.min(comp.w / 140, Math.max(0.7, (comp.h - 26) / 92), 1.15);
  const rig = new THREE.Group();
  rig.scale.set(furnScale, 1, furnScale);
  group.add(rig);

  // Diffused Marvis ground AO contact shadow underneath desk & chair
  addSoftGroundShadow(rig, 2.55, 2.05, 0, 0.08, 0.008, opts.isDark ? 0.55 : 0.85);

  const deskMat = makeMatte(palette.furniturePrimary, 0.54, 0.04);
  const deskTrimMat = makeMatte(palette.oak, 0.62, 0.03);
  const seamMat = makeMatte(palette.drawerSeam, 0.65, 0.06);
  const alumMat = makeMetal(palette.aluminum, 0.3, 0.6);
  const darkMetalMat = makeMetal(palette.darkMetal, 0.38, 0.52);

  // --- MATTE-WHITE ARCHITECTURAL TABLETOP (1.95m × 0.065m × 0.82m, y = 0.72m) ---
  const deskZ = -0.30;
  addBox(rig, 1.95, 0.065, 0.82, deskMat, 0, 0.72, deskZ);
  // Subtle warm pale-oak / walnut underside chamfer shadow reveal
  addBox(rig, 1.91, 0.016, 0.78, deskTrimMat, 0, 0.682, deskZ, false, true);

  // --- LEFT PAIR OF SLENDER TAPERED DESK LEGS (0.055m × 0.70m) ---
  const legGeo = new THREE.CylinderGeometry(0.028, 0.02, 0.69, 12);
  for (const lz of [deskZ - 0.31, deskZ + 0.31]) {
    const leg = new THREE.Mesh(legGeo, deskMat);
    leg.position.set(-0.84, 0.345, lz);
    leg.castShadow = true;
    leg.receiveShadow = true;
    rig.add(leg);

    // Brushed-aluminum foot ferrule
    const foot = new THREE.Mesh(new THREE.CylinderGeometry(0.022, 0.022, 0.03, 12), alumMat);
    foot.position.set(-0.84, 0.015, lz);
    rig.add(foot);
  }
  // Subtle structural stretcher bar connecting left legs
  addBox(rig, 0.028, 0.032, 0.62, alumMat, -0.84, 0.65, deskZ);

  // --- RIGHT-SIDE 3-DRAWER WHITE PEDESTAL CABINET (0.42m × 0.70m × 0.74m) ---
  const pedX = 0.68;
  addBox(rig, 0.42, 0.69, 0.74, deskMat, pedX, 0.345, deskZ);
  // Recessed plinth base under pedestal
  addBox(rig, 0.38, 0.032, 0.7, seamMat, pedX, 0.016, deskZ, false, true);
  // 3 crisp recessed drawer seam lines & minimal finger-pull slots on front face (+Z)
  const frontZ = deskZ + 0.371;
  const drawerYs = [0.22, 0.44, 0.64];
  for (const dy of drawerYs) {
    addBox(rig, 0.39, 0.01, 0.008, seamMat, pedX, dy, frontZ, false, false);
    addBox(rig, 0.14, 0.016, 0.012, alumMat, pedX, dy - 0.042, frontZ + 0.003, false, false);
  }

  // --- STANDING 16:9 THIN-BEZEL WIDESCREEN MONITOR (0.84m × 0.48m, y = 0.75 .. 1.38m) ---
  const monX = -0.10;
  const monZ = deskZ - 0.21;
  const deskTopY = 0.7525;

  // Flat brushed-aluminum stand base & sleek angled neck
  addBox(rig, 0.26, 0.014, 0.18, alumMat, monX, deskTopY + 0.007, monZ);
  const neck = new THREE.Mesh(new THREE.BoxGeometry(0.068, 0.28, 0.022), alumMat);
  neck.position.set(monX, deskTopY + 0.145, monZ - 0.035);
  neck.rotation.x = 0.16;
  neck.castShadow = true;
  neck.receiveShadow = true;
  rig.add(neck);

  // Monitor housing & brushed-aluminum rear shell
  const monCenterY = 1.14;
  const bezelMat = makeMatte(opts.isDark ? 0x111827 : 0x1e293b, 0.42, 0.18);
  addBox(rig, 0.86, 0.5, 0.028, bezelMat, monX, monCenterY, monZ);
  // Crisp brushed-aluminum Apple-style rear casing & bottom chin
  addBox(rig, 0.855, 0.495, 0.012, alumMat, monX, monCenterY, monZ - 0.016, true, true);
  addBox(rig, 0.86, 0.032, 0.03, alumMat, monX, monCenterY - 0.258, monZ, true, true);

  // Live screen plane facing chair (+Z)
  const screenTex = createMonitorScreenTexture(opts.screenState, opts.accent, opts.isDark);
  const emissiveStrength =
    opts.screenState === 'offboarded'
      ? 0
      : opts.screenState === 'sleeping'
        ? opts.isDark
          ? 0.22
          : 0.12
        : opts.isDark
          ? 0.78
          : 0.44;
  const screenMat = new THREE.MeshStandardMaterial({
    map: screenTex,
    emissiveMap: screenTex,
    emissive: new THREE.Color(0xffffff),
    emissiveIntensity: emissiveStrength,
    roughness: 0.16,
    metalness: 0.05,
  });
  const screenPlane = new THREE.Mesh(new THREE.PlaneGeometry(0.81, 0.455), screenMat);
  screenPlane.position.set(monX, monCenterY + 0.004, monZ + 0.0155);
  screenPlane.castShadow = false;
  screenPlane.receiveShadow = false;
  rig.add(screenPlane);

  // --- DESK ACCESSORIES (Felt Mat + Wireless Keyboard + Mouse + Coffee Mug + Desk Succulent) ---
  const matMat = makeMatte(palette.deskMat, 0.88, 0.01);
  addBox(rig, 0.78, 0.006, 0.34, matMat, monX, deskTopY + 0.003, deskZ + 0.16, false, true);

  // Slim wireless keyboard
  const kbMat = makeMatte(opts.isDark ? 0x334155 : 0xf8fafc, 0.46, 0.08);
  const kb = new THREE.Mesh(new THREE.BoxGeometry(0.38, 0.014, 0.13), kbMat);
  kb.position.set(monX - 0.06, deskTopY + 0.013, deskZ + 0.15);
  kb.rotation.x = 0.06;
  kb.castShadow = true;
  kb.receiveShadow = true;
  rig.add(kb);
  // Subtle keycap field
  addBox(
    rig,
    0.35,
    0.004,
    0.105,
    makeMatte(opts.isDark ? 0x1e293b : 0xe2e8f0, 0.6, 0.04),
    monX - 0.06,
    deskTopY + 0.021,
    deskZ + 0.15,
    false,
    false,
  );

  // Wireless mouse
  const mouse = new THREE.Mesh(new THREE.SphereGeometry(0.048, 12, 10), kbMat);
  mouse.scale.set(0.7, 0.38, 1.15);
  mouse.position.set(monX + 0.23, deskTopY + 0.018, deskZ + 0.16);
  mouse.castShadow = true;
  rig.add(mouse);

  // Tiny ceramic coffee mug + dark espresso surface + handle
  const mugGroup = new THREE.Group();
  mugGroup.position.set(0.38, deskTopY, deskZ + 0.14);
  const mugMat = makeMatte(opts.isDark ? 0xe2e8f0 : 0xffffff, 0.32, 0.06);
  const mugBody = new THREE.Mesh(new THREE.CylinderGeometry(0.038, 0.034, 0.082, 14), mugMat);
  mugBody.position.y = 0.041;
  mugBody.castShadow = true;
  mugGroup.add(mugBody);
  const coffeeDisc = new THREE.Mesh(
    new THREE.CylinderGeometry(0.032, 0.032, 0.005, 12),
    makeMatte(0x3b2314, 0.25, 0.05),
  );
  coffeeDisc.position.y = 0.078;
  mugGroup.add(coffeeDisc);
  const mugHandle = new THREE.Mesh(new THREE.TorusGeometry(0.022, 0.006, 8, 14, Math.PI), mugMat);
  mugHandle.rotation.z = -Math.PI / 2;
  mugHandle.position.set(0.036, 0.044, 0);
  mugGroup.add(mugHandle);
  rig.add(mugGroup);

  // Miniature desk succulent on far left corner
  const succGroup = new THREE.Group();
  succGroup.position.set(-0.74, deskTopY, deskZ - 0.18);
  const miniPot = new THREE.Mesh(
    new THREE.CylinderGeometry(0.052, 0.04, 0.08, 12),
    makeMatte(palette.potCeramic, 0.72, 0.03),
  );
  miniPot.position.y = 0.04;
  miniPot.castShadow = true;
  succGroup.add(miniPot);
  const succMat = makeMatte(palette.leafMid, 0.58, 0.02);
  for (let i = 0; i < 6; i += 1) {
    const angle = (i / 6) * Math.PI * 2;
    const petal = new THREE.Mesh(new THREE.ConeGeometry(0.024, 0.065, 6), succMat);
    petal.position.set(Math.cos(angle) * 0.022, 0.095, Math.sin(angle) * 0.022);
    petal.rotation.z = -Math.cos(angle) * 0.55;
    petal.rotation.x = Math.sin(angle) * 0.55;
    petal.castShadow = true;
    succGroup.add(petal);
  }
  rig.add(succGroup);

  // --- OFFBOARDED KRAFT MOVING BOX ON DESK ---
  if (opts.screenState === 'offboarded') {
    const boxGroup = new THREE.Group();
    boxGroup.position.set(0.46, deskTopY + 0.145, deskZ - 0.04);
    boxGroup.rotation.y = 0.16;
    const kraftMat = makeMatte(opts.isDark ? 0x9c7b56 : 0xcba67c, 0.82, 0.02);
    const tapeMat = makeMatte(opts.isDark ? 0xb8966e : 0xdec29b, 0.5, 0.05);
    addBox(boxGroup, 0.42, 0.29, 0.32, kraftMat, 0, 0, 0);
    addBox(boxGroup, 0.424, 0.008, 0.055, tapeMat, 0, 0.146, 0, false, false);
    addBox(boxGroup, 0.09, 0.022, 0.012, darkMetalMat, 0, 0.04, 0.162, false, false);
    rig.add(boxGroup);
  }

  // --- SCULPTED 3D ERGONOMIC SWIVEL CHAIR AT z = +0.52m (BACKREST AT z = +0.74m) ---
  const chair = buildErgonomicSwivelChair(palette, opts.accent, false);
  chair.position.set(0, 0, 0.52);
  rig.add(chair);

  // --- SELECTION / HOVER ACCENT FLOOR FRAME ---
  if (opts.isSelected || opts.isHovered) {
    const fw = Math.max(1.8, comp.w * WORLD_SCALE - 0.18);
    const fd = Math.max(1.6, comp.h * WORLD_SCALE - 0.18);
    addFloorHighlightFrame(
      group,
      fw,
      fd,
      opts.accent || '#0284C7',
      opts.isSelected ? 0.065 : 0.045,
      opts.isSelected ? 0.92 : 0.55,
      0.018,
      opts.isSelected ? 0.07 : 0.03,
    );
  }

  tagComponentHierarchy(group, comp);
  return group;
}

// ---------------------------------------------------------------------------
// 4. Furnishing Builders (All Other Studio Architectural Components)
// ---------------------------------------------------------------------------

function buildMeetingTable(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const fitScale = Math.min(comp.w / 260, Math.max(0.7, (comp.h - 14) / 146));
  const rig = new THREE.Group();
  rig.scale.set(fitScale, 1, fitScale);
  group.add(rig);

  addSoftGroundShadow(rig, 4.4, 2.75, 0, 0, 0.009, isDark ? 0.55 : 0.82);

  const rimMat = makeMatte(palette.furniturePrimary, 0.52, 0.04);
  const topMat = makeMatte(isDark ? palette.walnut : palette.oak, 0.56, 0.04);
  const alumMat = makeMetal(palette.aluminum, 0.3, 0.62);
  const aquaGlassMat = makeGlass(0x38bdf8, isDark ? 0.32 : 0.38, 0.12);

  // Sculpted oval tabletop (stadium shape: 3.16m × 1.34m, y = 0.74m)
  const outerShape = createRoundedRectShape(3.16, 1.34, 0.64);
  const outerGeo = new THREE.ExtrudeGeometry(outerShape, {
    depth: 0.068,
    bevelEnabled: true,
    bevelThickness: 0.01,
    bevelSize: 0.01,
    bevelSegments: 2,
  });
  outerGeo.rotateX(Math.PI / 2);
  const outerMesh = new THREE.Mesh(outerGeo, rimMat);
  outerMesh.position.set(0, 0.768, 0);
  outerMesh.castShadow = true;
  outerMesh.receiveShadow = true;
  rig.add(outerMesh);

  // Warm walnut / oak recessed inner tabletop inlay
  const innerShape = createRoundedRectShape(2.96, 1.14, 0.54);
  const innerGeo = new THREE.ExtrudeGeometry(innerShape, { depth: 0.012, bevelEnabled: false });
  innerGeo.rotateX(Math.PI / 2);
  const innerMesh = new THREE.Mesh(innerGeo, topMat);
  innerMesh.position.set(0, 0.782, 0);
  innerMesh.castShadow = false;
  innerMesh.receiveShadow = true;
  rig.add(innerMesh);

  // Frosted aqua glass center tech strip + subtle holographic accent core
  addBox(rig, 1.56, 0.018, 0.24, aquaGlassMat, 0, 0.785, 0, false, false);
  const accentCol = new THREE.Color(comp.accent ?? '#0EA5E9');
  const hubMat = new THREE.MeshStandardMaterial({
    color: accentCol,
    emissive: accentCol,
    emissiveIntensity: isDark ? 0.9 : 0.45,
    roughness: 0.25,
    metalness: 0.2,
  });
  addBox(rig, 0.92, 0.01, 0.04, hubMat, 0, 0.786, 0, false, false);

  // Dual brushed-aluminum architectural pedestal legs
  for (const px of [-0.92, 0.92]) {
    const col = new THREE.Mesh(new THREE.CylinderGeometry(0.085, 0.11, 0.7, 16), alumMat);
    col.position.set(px, 0.35, 0);
    col.castShadow = true;
    col.receiveShadow = true;
    rig.add(col);

    const foot = new THREE.Mesh(new THREE.CylinderGeometry(0.26, 0.28, 0.032, 18), alumMat);
    foot.scale.set(0.85, 1, 1.45);
    foot.position.set(px, 0.016, 0);
    foot.castShadow = true;
    foot.receiveShadow = true;
    rig.add(foot);
  }
  addBox(rig, 1.84, 0.045, 0.09, alumMat, 0, 0.68, 0);

  // 6 surrounding 3D swivel chairs matching BlueprintFloorplan.tsx meetingOffsets
  const meetingOffsets: Array<[number, number]> = [
    [-56, -50],
    [56, -50],
    [-56, 50],
    [56, 50],
    [0, -54],
    [0, 54],
  ];
  for (const [ox, oz] of meetingOffsets) {
    const chair = buildErgonomicSwivelChair(palette, comp.accent, true);
    chair.position.set(ox * WORLD_SCALE, 0, oz * WORLD_SCALE);
    // North chairs (oz < 0) face +Z (rotY = PI); South chairs (oz > 0) face -Z (rotY = 0)
    chair.rotation.y = oz < 0 ? Math.PI : 0;
    rig.add(chair);
  }
}

function buildMemoryVault(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const w = Math.min(2.6, Math.max(1.5, comp.w * WORLD_SCALE * 0.72));
  const d = Math.min(1.15, Math.max(0.75, comp.h * WORLD_SCALE * 0.5));
  const h = 1.65;

  addSoftGroundShadow(group, w + 0.7, d + 0.7, 0, 0, 0.009, isDark ? 0.55 : 0.8);

  const bodyMat = makeMatte(palette.serverBody, 0.44, 0.25);
  const interiorMat = makeMatte(palette.serverInterior, 0.55, 0.2);
  const alumMat = makeMetal(palette.aluminum, 0.3, 0.65);
  const smokedGlassMat = makeGlass(0x0f172a, 0.34, 0.1);

  // Main server cabinet chassis (recessed front bay)
  addBox(group, w, h, d * 0.82, bodyMat, 0, h / 2, -d * 0.09);
  // Side architectural aluminum framing pillars
  addBox(group, 0.08, h + 0.02, d, alumMat, -w / 2 + 0.04, (h + 0.02) / 2, 0);
  addBox(group, 0.08, h + 0.02, d, alumMat, w / 2 - 0.04, (h + 0.02) / 2, 0);
  addBox(group, w, 0.07, d, alumMat, 0, h - 0.035, 0);
  addBox(group, w, 0.08, d, alumMat, 0, 0.04, 0);

  // Recessed interior rack bay
  addBox(group, w - 0.2, h - 0.18, 0.06, interiorMat, 0, h / 2, d * 0.34, false, true);

  // Hot / Warm / Cold glowing horizontal telemetry LED bars (3 tiers × 3 blades)
  const tierColors = [
    0xf43f5e, 0xfb7185, 0xf59e0b, // Hot memory tier
    0x8b5cf6, 0x6366f1, 0x38bdf8, // Warm memory tier
    0x10b981, 0x14b8a6, 0x06b6d4, // Cold archive tier
  ];
  const bladeW = w - 0.34;
  for (let i = 0; i < tierColors.length; i += 1) {
    const by = h - 0.26 - i * 0.145;
    addBox(group, bladeW, 0.085, 0.08, bodyMat, 0, by, d * 0.37, false, true);

    const ledCol = new THREE.Color(tierColors[i]);
    const ledMat = new THREE.MeshStandardMaterial({
      color: ledCol,
      emissive: ledCol,
      emissiveIntensity: isDark ? 1.55 : 1.05,
      roughness: 0.2,
      metalness: 0.1,
    });
    const barW = bladeW * (0.48 + ((i * 23) % 36) * 0.01);
    addBox(group, barW, 0.02, 0.014, ledMat, -bladeW / 2 + barW / 2 + 0.06, by, d * 0.415, false, false);

    // Status dot on right
    addBox(group, 0.028, 0.02, 0.014, ledMat, bladeW / 2 - 0.05, by, d * 0.415, false, false);
  }

  // Top accent telemetry strip
  const accentCol = new THREE.Color(comp.accent ?? '#7C3AED');
  const accentLedMat = new THREE.MeshStandardMaterial({
    color: accentCol,
    emissive: accentCol,
    emissiveIntensity: isDark ? 1.35 : 0.85,
  });
  addBox(group, w - 0.24, 0.022, 0.024, accentLedMat, 0, h - 0.035, d / 2 + 0.004, false, false);

  // Smoked translucent front glass door
  addBox(group, w - 0.18, h - 0.16, 0.02, smokedGlassMat, 0, h / 2, d / 2 - 0.01, false, false);
}

function buildApprovalBeacon(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
  approvalAlert: boolean,
): void {
  const scale = Math.min(comp.w / 160, comp.h / 120, 1.15);
  const rig = new THREE.Group();
  rig.scale.set(scale, 1, scale);
  group.add(rig);

  addSoftGroundShadow(rig, 2.5, 1.85, 0, 0, 0.009, isDark ? 0.55 : 0.82);

  const consoleMat = makeMatte(palette.furniturePrimary, 0.5, 0.05);
  const topMat = makeMatte(isDark ? palette.walnut : palette.oak, 0.55, 0.04);
  const alumMat = makeMetal(palette.aluminum, 0.3, 0.62);
  const holoGlassMat = makeGlass(approvalAlert ? 0xfbbf24 : 0x38bdf8, approvalAlert ? 0.34 : 0.26, 0.1);

  // Curved matte-white architectural security console desk
  const bodyShape = createRoundedRectShape(2.08, 0.88, 0.34);
  const bodyGeo = new THREE.ExtrudeGeometry(bodyShape, { depth: 0.92, bevelEnabled: false });
  bodyGeo.rotateX(Math.PI / 2);
  const bodyMesh = new THREE.Mesh(bodyGeo, consoleMat);
  bodyMesh.position.set(0, 0.94, 0);
  bodyMesh.castShadow = true;
  bodyMesh.receiveShadow = true;
  rig.add(bodyMesh);

  // Brushed-aluminum recessed base plinth
  const plinthShape = createRoundedRectShape(1.94, 0.76, 0.28);
  const plinthGeo = new THREE.ExtrudeGeometry(plinthShape, { depth: 0.05, bevelEnabled: false });
  plinthGeo.rotateX(Math.PI / 2);
  const plinthMesh = new THREE.Mesh(plinthGeo, alumMat);
  plinthMesh.position.set(0, 0.05, 0);
  rig.add(plinthMesh);

  // Countertop inlay
  const counterShape = createRoundedRectShape(1.92, 0.74, 0.26);
  const counterGeo = new THREE.ExtrudeGeometry(counterShape, { depth: 0.025, bevelEnabled: false });
  counterGeo.rotateX(Math.PI / 2);
  const counterMesh = new THREE.Mesh(counterGeo, topMat);
  counterMesh.position.set(0, 0.962, 0);
  counterMesh.receiveShadow = true;
  rig.add(counterMesh);

  // Twin angled security console displays on desk
  const tabletMat = makeMatte(0x0f172a, 0.32, 0.25);
  for (const tx of [-0.52, 0.52]) {
    const tab = new THREE.Mesh(new THREE.BoxGeometry(0.36, 0.02, 0.24), tabletMat);
    tab.position.set(tx, 1.0, 0.04);
    tab.rotation.x = 0.24;
    tab.castShadow = true;
    rig.add(tab);
  }

  // Vertical holographic glass shield panel with aluminum stanchions
  addBox(rig, 0.042, 0.62, 0.042, alumMat, -0.62, 1.27, -0.2);
  addBox(rig, 0.042, 0.62, 0.042, alumMat, 0.62, 1.27, -0.2);
  addBox(rig, 1.2, 0.56, 0.024, holoGlassMat, 0, 1.27, -0.2, false, false);

  // Floating glowing amber ring (intensifies & emits real warm PointLight during op=404 alert!)
  const ringColor = new THREE.Color(approvalAlert ? '#F59E0B' : comp.accent ?? '#D97706');
  const ringMat = new THREE.MeshStandardMaterial({
    color: ringColor,
    emissive: ringColor,
    emissiveIntensity: approvalAlert ? 1.8 : isDark ? 0.55 : 0.3,
    roughness: 0.2,
    metalness: 0.25,
    transparent: !approvalAlert,
    opacity: approvalAlert ? 1 : 0.78,
  });
  const ring = new THREE.Mesh(new THREE.TorusGeometry(0.28, 0.028, 14, 32), ringMat);
  ring.rotation.x = Math.PI / 2;
  ring.position.set(0, 1.56, 0);
  ring.castShadow = false;
  rig.add(ring);

  // Central beacon emitter pedestal
  const emitter = new THREE.Mesh(new THREE.CylinderGeometry(0.11, 0.14, 0.06, 16), alumMat);
  emitter.position.set(0, 0.99, 0);
  rig.add(emitter);

  if (approvalAlert) {
    const alertLight = new THREE.PointLight(0xf59e0b, isDark ? 2.2 : 1.4, 5.0, 1.8);
    alertLight.position.set(0, 1.56, 0);
    rig.add(alertLight);
  }
}

function buildCoffeeBar(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const w = Math.max(1.8, comp.w * WORLD_SCALE * 0.86);
  const d = Math.max(0.84, comp.h * WORLD_SCALE * 0.72);
  const h = 0.92;

  addSoftGroundShadow(group, w + 0.55, d + 0.55, 0, 0, 0.009, isDark ? 0.55 : 0.8);

  const counterMat = makeMatte(palette.furniturePrimary, 0.5, 0.04);
  const oakMat = makeMatte(palette.oak, 0.62, 0.03);
  const chromeMat = makeMetal(isDark ? 0x94a3b8 : 0xdbe3ee, 0.22, 0.78);
  const darkMat = makeMatte(0x1e293b, 0.42, 0.2);

  // Counter body + stone countertop overhang
  addBox(group, w, h - 0.06, d - 0.06, oakMat, 0, (h - 0.06) / 2, 0);
  addBox(group, w + 0.08, 0.06, d + 0.04, counterMat, 0, h - 0.03, 0);

  // Architectural vertical fluted wood slats across front face (+Z)
  const slatCount = Math.max(6, Math.floor(w / 0.16));
  const slatW = 0.045;
  for (let i = 0; i < slatCount; i += 1) {
    const sx = -w / 2 + 0.1 + ((w - 0.2) * i) / Math.max(1, slatCount - 1);
    addBox(group, slatW, h - 0.12, 0.025, makeMatte(palette.walnut, 0.64, 0.03), sx, (h - 0.12) / 2 + 0.02, (d - 0.06) / 2 + 0.01);
  }

  // Brushed-chrome Italian espresso machine on left-center
  const espX = -w * 0.22;
  const topY = h;
  addBox(group, 0.58, 0.34, 0.38, chromeMat, espX, topY + 0.17, -0.06);
  // Drip tray & groupheads
  addBox(group, 0.52, 0.035, 0.18, darkMat, espX, topY + 0.018, 0.14);
  for (const gx of [-0.14, 0.14]) {
    const head = new THREE.Mesh(new THREE.CylinderGeometry(0.042, 0.036, 0.06, 12), chromeMat);
    head.position.set(espX + gx, topY + 0.2, 0.14);
    group.add(head);
    addBox(group, 0.024, 0.022, 0.13, darkMat, espX + gx, topY + 0.175, 0.21, false, false);
  }

  // Coffee grinder with tinted bean hopper in center
  const grindX = espX + 0.5;
  addBox(group, 0.18, 0.24, 0.2, darkMat, grindX, topY + 0.12, -0.04);
  const hopper = new THREE.Mesh(
    new THREE.CylinderGeometry(0.082, 0.042, 0.16, 14),
    makeGlass(0x78350f, 0.52, 0.15),
  );
  hopper.position.set(grindX, topY + 0.31, -0.04);
  group.add(hopper);

  // Wooden serving tray with 3 tiny white espresso mugs on right
  const trayX = w * 0.26;
  addBox(group, 0.48, 0.018, 0.32, oakMat, trayX, topY + 0.009, 0.04);
  const mugMat = makeMatte(0xffffff, 0.3, 0.06);
  for (const [mx, mz] of [
    [-0.13, -0.04],
    [0.01, 0.06],
    [0.14, -0.03],
  ]) {
    const mug = new THREE.Mesh(new THREE.CylinderGeometry(0.034, 0.03, 0.072, 12), mugMat);
    mug.position.set(trayX + mx, topY + 0.054, 0.04 + mz);
    mug.castShadow = true;
    group.add(mug);
  }
}

function buildLoungeSofa(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const scale = Math.min(comp.w / 200, comp.h / 140, 1.15);
  const rig = new THREE.Group();
  rig.scale.set(scale, 1, scale);
  group.add(rig);

  // Woven Scandinavian area rug on floor (y = 0.016)
  const rugMat = makeMatte(palette.rugBase, 0.94, 0.0);
  const rugBorderMat = makeMatte(palette.rugBorder, 0.94, 0.0);
  addBox(rig, 3.55, 0.012, 2.38, rugBorderMat, 0, 0.015, 0.06, false, true);
  addBox(rig, 3.32, 0.014, 2.16, rugMat, 0, 0.017, 0.06, false, true);

  addSoftGroundShadow(rig, 2.85, 1.25, 0, -0.42, 0.026, isDark ? 0.45 : 0.65);

  const fabricMat = makeMatte(palette.sofaFabric, 0.86, 0.01);
  const cushionMat = makeMatte(palette.sofaCushion, 0.84, 0.01);
  const oakMat = makeMatte(palette.oak, 0.58, 0.04);

  // --- PLUSH 3-SEATER MODERN SOFA (z = -0.44m) ---
  const sofaZ = -0.44;
  // Tapered oak legs
  const legGeo = new THREE.CylinderGeometry(0.028, 0.018, 0.16, 10);
  for (const lx of [-1.12, 1.12]) {
    for (const lz of [sofaZ - 0.34, sofaZ + 0.34]) {
      const leg = new THREE.Mesh(legGeo, oakMat);
      leg.position.set(lx, 0.08, lz);
      leg.castShadow = true;
      rig.add(leg);
    }
  }

  // Upholstered base platform + rear backrest frame + rounded armrests
  addBox(rig, 2.46, 0.14, 0.84, fabricMat, 0, 0.22, sofaZ);
  addBox(rig, 2.46, 0.58, 0.18, fabricMat, 0, 0.56, sofaZ - 0.34);
  for (const side of [-1, 1]) {
    addBox(rig, 0.19, 0.44, 0.84, fabricMat, side * 1.15, 0.47, sofaZ);
  }

  // 3 sculpted plush seat cushions & 3 gently reclined back cushions
  for (let i = -1; i <= 1; i += 1) {
    const cx = i * 0.705;
    addBox(rig, 0.68, 0.14, 0.64, cushionMat, cx, 0.36, sofaZ + 0.06);

    const backCush = new THREE.Mesh(new THREE.BoxGeometry(0.67, 0.38, 0.16), cushionMat);
    backCush.position.set(cx, 0.61, sofaZ - 0.18);
    backCush.rotation.x = -0.16;
    backCush.castShadow = true;
    backCush.receiveShadow = true;
    rig.add(backCush);
  }

  // Two warm accent throw pillows (terracotta & muted studio teal)
  const pillowTerracotta = new THREE.Mesh(
    new THREE.BoxGeometry(0.32, 0.3, 0.11),
    makeMatte(0xd97757, 0.82, 0.02),
  );
  pillowTerracotta.position.set(-0.84, 0.55, sofaZ - 0.02);
  pillowTerracotta.rotation.set(-0.22, 0.36, 0.16);
  pillowTerracotta.castShadow = true;
  rig.add(pillowTerracotta);

  const pillowTeal = new THREE.Mesh(
    new THREE.BoxGeometry(0.32, 0.3, 0.11),
    makeMatte(0x2a9d8f, 0.82, 0.02),
  );
  pillowTeal.position.set(0.84, 0.55, sofaZ - 0.02);
  pillowTeal.rotation.set(-0.2, -0.34, -0.14);
  pillowTeal.castShadow = true;
  rig.add(pillowTeal);

  // --- LOW OAK COFFEE TABLE (z = +0.58m) ---
  const ctZ = 0.58;
  addSoftGroundShadow(rig, 1.75, 0.95, 0, ctZ, 0.025, isDark ? 0.4 : 0.6);

  const tableShape = createRoundedRectShape(1.46, 0.68, 0.22);
  const tableGeo = new THREE.ExtrudeGeometry(tableShape, {
    depth: 0.045,
    bevelEnabled: true,
    bevelThickness: 0.008,
    bevelSize: 0.008,
    bevelSegments: 2,
  });
  tableGeo.rotateX(Math.PI / 2);
  const tableTop = new THREE.Mesh(tableGeo, oakMat);
  tableTop.position.set(0, 0.38, ctZ);
  tableTop.castShadow = true;
  tableTop.receiveShadow = true;
  rig.add(tableTop);

  const ctLegGeo = new THREE.CylinderGeometry(0.024, 0.016, 0.34, 10);
  for (const lx of [-0.52, 0.52]) {
    for (const lz of [ctZ - 0.22, ctZ + 0.22]) {
      const leg = new THREE.Mesh(ctLegGeo, oakMat);
      leg.position.set(lx, 0.17, lz);
      leg.castShadow = true;
      rig.add(leg);
    }
  }

  // Minimal art book & ceramic vessel on coffee table
  addBox(rig, 0.3, 0.028, 0.22, makeMatte(palette.furniturePrimary, 0.5, 0.04), -0.24, 0.4, ctZ + 0.02);
  const vase = new THREE.Mesh(
    new THREE.CylinderGeometry(0.045, 0.062, 0.14, 14),
    makeMatte(palette.potCeramic, 0.46, 0.05),
  );
  vase.position.set(0.32, 0.455, ctZ - 0.04);
  vase.castShadow = true;
  rig.add(vase);
}

function buildPartitionWall(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const w = Math.max(0.8, comp.w * WORLD_SCALE);
  const d = Math.max(0.14, Math.min(0.45, comp.h * WORLD_SCALE));
  const h = 1.35;

  addSoftGroundShadow(group, w + 0.35, d + 0.45, 0, 0, 0.008, isDark ? 0.45 : 0.7);

  const alumMat = makeMetal(palette.aluminum, 0.32, 0.6);
  const slatMat = makeMatte(isDark ? palette.oak : palette.walnut, 0.6, 0.03);
  const glassMat = makeGlass(palette.frostedGlass, palette.frostedOpacity * 0.8, 0.24);

  // Slim aluminum outer frame (base, top, left & right stiles)
  addBox(group, w, 0.065, d, alumMat, 0, 0.0325, 0);
  addBox(group, w, 0.055, d, alumMat, 0, h - 0.0275, 0);
  addBox(group, 0.055, h, d, alumMat, -w / 2 + 0.0275, h / 2, 0);
  addBox(group, 0.055, h, d, alumMat, w / 2 - 0.0275, h / 2, 0);

  // Center acoustic frosted-glass core
  addBox(group, Math.max(0.1, w - 0.12), h - 0.14, 0.018, glassMat, 0, h / 2, 0, false, false);

  // Repeating vertical architectural wood slats
  const innerW = Math.max(0.2, w - 0.18);
  const slatSpacing = 0.135;
  const count = Math.max(3, Math.floor(innerW / slatSpacing));
  for (let i = 0; i < count; i += 1) {
    const sx = -innerW / 2 + (count === 1 ? 0 : (innerW * i) / (count - 1));
    addBox(group, 0.048, h - 0.12, d * 0.78, slatMat, sx, h / 2, 0);
  }
}

function buildPlantDecor(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const scale = Math.min(comp.w / 60, comp.h / 60, 1.35);
  const rig = new THREE.Group();
  rig.scale.set(scale, scale, scale);
  group.add(rig);

  addSoftGroundShadow(rig, 0.92, 0.92, 0, 0, 0.009, isDark ? 0.5 : 0.75);

  const potMat = makeMatte(palette.potCeramic, 0.72, 0.03);
  const soilMat = makeMatte(0x3a2b20, 0.92, 0.0);

  // Tapered ceramic/terracotta planter pot with rolled top lip
  const pot = new THREE.Mesh(new THREE.CylinderGeometry(0.22, 0.155, 0.42, 18), potMat);
  pot.position.y = 0.21;
  pot.castShadow = true;
  pot.receiveShadow = true;
  rig.add(pot);

  const rim = new THREE.Mesh(new THREE.TorusGeometry(0.22, 0.022, 10, 20), potMat);
  rim.rotation.x = Math.PI / 2;
  rim.position.y = 0.415;
  rim.castShadow = true;
  rig.add(rim);

  const soil = new THREE.Mesh(new THREE.CylinderGeometry(0.2, 0.2, 0.02, 16), soilMat);
  soil.position.y = 0.395;
  rig.add(soil);

  // Multi-layered broad botanical 3D foliage leaves
  const species =
    typeof comp.custom_props?.species === 'string' ? comp.custom_props.species : 'monstera';
  const leafMats = [
    makeMatte(palette.leafDark, 0.56, 0.03),
    makeMatte(palette.leafMid, 0.52, 0.03),
    makeMatte(palette.leafLight, 0.48, 0.03),
  ];
  const stemMat = makeMatte(palette.leafDark, 0.68, 0.02);

  // Sculpted organic teardrop leaf shape
  const leafShape = new THREE.Shape();
  const lw = species === 'bird_of_paradise' ? 0.095 : 0.14;
  const lh = species === 'bird_of_paradise' ? 0.42 : 0.32;
  leafShape.moveTo(0, 0);
  leafShape.bezierCurveTo(lw, lh * 0.28, lw * 1.15, lh * 0.72, 0, lh);
  leafShape.bezierCurveTo(-lw * 1.15, lh * 0.72, -lw, lh * 0.28, 0, 0);
  const leafGeo = new THREE.ExtrudeGeometry(leafShape, {
    depth: 0.01,
    bevelEnabled: false,
  });

  const tiers = [
    { count: 6, y: 0.44, stemLen: 0.26, tilt: 0.85, scale: 0.92 },
    { count: 5, y: 0.58, stemLen: 0.34, tilt: 0.58, scale: 1.04 },
    { count: 4, y: 0.74, stemLen: 0.32, tilt: 0.32, scale: 0.88 },
  ];

  tiers.forEach((tier, tIdx) => {
    for (let i = 0; i < tier.count; i += 1) {
      const yaw = (i / tier.count) * Math.PI * 2 + tIdx * 0.55;
      const frond = new THREE.Group();
      frond.position.set(0, 0.39, 0);
      frond.rotation.y = yaw;

      // Slender arched stem
      const stem = new THREE.Mesh(
        new THREE.CylinderGeometry(0.008, 0.012, tier.stemLen, 6),
        stemMat,
      );
      stem.position.set(0, tier.stemLen * 0.5, 0.04);
      stem.rotation.x = tier.tilt * 0.35;
      stem.castShadow = true;
      frond.add(stem);

      // Broad angled leaf blade
      const blade = new THREE.Mesh(leafGeo, leafMats[(i + tIdx) % leafMats.length]);
      blade.scale.setScalar(tier.scale);
      blade.position.set(0, tier.y - 0.38, 0.06 + tIdx * 0.01);
      blade.rotation.x = tier.tilt;
      blade.castShadow = true;
      blade.receiveShadow = true;
      frond.add(blade);

      rig.add(frond);
    }
  });
}

function buildFloorLamp(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
  lampOn: boolean,
): void {
  addSoftGroundShadow(group, 0.72, 0.72, 0, 0, 0.009, isDark ? 0.45 : 0.72);

  const brassMat = makeMetal(palette.brass, 0.28, 0.76);

  // Brushed-brass weighted circular base & slender tall stem (height ~ 1.55m)
  const base = new THREE.Mesh(new THREE.CylinderGeometry(0.2, 0.21, 0.032, 20), brassMat);
  base.position.y = 0.016;
  base.castShadow = true;
  base.receiveShadow = true;
  group.add(base);

  const stem = new THREE.Mesh(new THREE.CylinderGeometry(0.015, 0.018, 1.44, 12), brassMat);
  stem.position.y = 0.74;
  stem.castShadow = true;
  group.add(stem);

  // Warm linen tapered drum shade (open-ended, glows softly when lampOn)
  const shadeMat = new THREE.MeshStandardMaterial({
    color: lampOn ? 0xfff8eb : isDark ? 0x94a3b8 : 0xf5f0e6,
    emissive: new THREE.Color(lampOn ? 0xfbbf24 : 0x000000),
    emissiveIntensity: lampOn ? (isDark ? 0.95 : 0.55) : 0,
    roughness: 0.78,
    metalness: 0.02,
    side: THREE.DoubleSide,
  });
  const shade = new THREE.Mesh(
    new THREE.CylinderGeometry(0.16, 0.24, 0.32, 24, 1, true),
    shadeMat,
  );
  shade.position.y = 1.42;
  shade.castShadow = true;
  shade.receiveShadow = true;
  group.add(shade);

  // Inner brass spider ring & warm glowing bulb
  const bulbMat = new THREE.MeshStandardMaterial({
    color: lampOn ? 0xfffbeb : 0xcbd5e1,
    emissive: new THREE.Color(lampOn ? 0xffe4a0 : 0x000000),
    emissiveIntensity: lampOn ? 2.2 : 0,
    roughness: 0.2,
  });
  const bulb = new THREE.Mesh(new THREE.SphereGeometry(0.052, 14, 12), bulbMat);
  bulb.position.y = 1.38;
  group.add(bulb);

  if (lampOn) {
    // Real warm atmospheric PointLight
    const accentLight = new THREE.PointLight(
      comp.accent && comp.accent !== '#F59E0B' ? comp.accent : 0xffcf7d,
      isDark ? 2.4 : 1.05,
      6.4,
      1.8,
    );
    accentLight.position.set(0, 1.32, 0);
    group.add(accentLight);

    // Subtle warm floor pool glow decal
    const glowMesh = new THREE.Mesh(
      new THREE.PlaneGeometry(2.1, 2.1),
      new THREE.MeshBasicMaterial({
        map: createWarmLampGlowTexture(),
        transparent: true,
        opacity: isDark ? 0.72 : 0.36,
        depthWrite: false,
      }),
    );
    glowMesh.rotation.x = -Math.PI / 2;
    glowMesh.position.y = 0.015;
    glowMesh.castShadow = false;
    glowMesh.receiveShadow = false;
    group.add(glowMesh);
  }
}

function buildWhiteboard(
  group: THREE.Group,
  comp: FloorplanComponent,
  palette: StudioPalette,
  isDark: boolean,
): void {
  const w = Math.min(2.3, Math.max(1.4, comp.w * WORLD_SCALE * 0.82));
  const h = 1.55;

  addSoftGroundShadow(group, w + 0.4, 0.85, 0, 0, 0.009, isDark ? 0.45 : 0.72);

  const alumMat = makeMetal(palette.aluminum, 0.3, 0.62);
  const darkWheelMat = makeMatte(palette.darkMetal, 0.5, 0.25);
  const boardMat = makeMatte(isDark ? 0xeef4fb : 0xffffff, 0.28, 0.04);

  // Freestanding aluminum T-leg studio stand with caster feet
  for (const side of [-1, 1]) {
    const sx = side * (w / 2);
    addBox(group, 0.045, h, 0.045, alumMat, sx, h / 2, 0);
    addBox(group, 0.048, 0.042, 0.56, alumMat, sx, 0.055, 0);
    for (const fz of [-0.24, 0.24]) {
      const wheel = new THREE.Mesh(new THREE.CylinderGeometry(0.024, 0.024, 0.032, 10), darkWheelMat);
      wheel.rotation.z = Math.PI / 2;
      wheel.position.set(sx, 0.024, fz);
      group.add(wheel);
    }
  }
  // Lower stabilizer crossbar & marker tray
  addBox(group, w, 0.035, 0.035, alumMat, 0, 0.24, 0);
  addBox(group, w - 0.06, 0.022, 0.1, alumMat, 0, 0.64, 0.04);

  // Writing board panel framed by top/bottom rails
  const boardH = 0.86;
  const boardY = 0.65 + boardH / 2;
  addBox(group, w - 0.04, boardH, 0.038, boardMat, 0, boardY, 0);
  addBox(group, w, 0.035, 0.052, alumMat, 0, boardY + boardH / 2 + 0.01, 0);
  addBox(group, w, 0.035, 0.052, alumMat, 0, boardY - boardH / 2 - 0.01, 0);

  // 3 miniature colored dry-erase markers on tray
  const markerCols = [0x0284c7, 0xe11d48, 0x059669];
  markerCols.forEach((col, idx) => {
    const mk = new THREE.Mesh(
      new THREE.CylinderGeometry(0.01, 0.01, 0.11, 8),
      makeMatte(col, 0.4, 0.1),
    );
    mk.rotation.z = Math.PI / 2;
    mk.position.set(-0.34 + idx * 0.16, 0.662, 0.055);
    group.add(mk);
  });

  // Colorful miniature 3D sticky notes on front face (+Z)
  const stickySpecs: Array<[number, number, number, number]> = [
    [-0.56, 0.22, 0xfef08a, 0.06],
    [-0.36, 0.19, 0xbae6fd, -0.05],
    [-0.14, 0.23, 0xfecdd3, 0.04],
    [0.14, 0.21, 0xbbf7d0, -0.07],
    [0.36, 0.18, 0xfde68a, 0.05],
    [-0.48, -0.04, 0xe9d5ff, -0.04],
    [-0.24, -0.08, 0xfef08a, 0.08],
    [0.08, -0.05, 0xbae6fd, -0.03],
    [0.44, -0.09, 0xfecdd3, 0.06],
  ];
  const spreadScale = Math.min(1, (w - 0.35) / 1.45);
  for (const [nx, ny, col, rot] of stickySpecs) {
    const note = new THREE.Mesh(
      new THREE.BoxGeometry(0.145, 0.145, 0.008),
      makeMatte(col, 0.65, 0.01),
    );
    note.position.set(nx * spreadScale, boardY + ny, 0.024);
    note.rotation.z = rot;
    note.castShadow = false;
    group.add(note);
  }
}

/**
 * Builds clean, realistic Marvis-style 3D models for every non-zone, non-workstation furnishing.
 */
export function buildFurnishingGroup(
  comp: FloorplanComponent,
  opts: FurnishingBuildOptions,
): THREE.Group {
  const palette = getPalette(opts.isDark);
  const group = new THREE.Group();
  group.name = `${comp.type}_${comp.id}`;

  group.position.set(
    (comp.x + comp.w * 0.5) * WORLD_SCALE,
    0,
    (comp.y + comp.h * 0.5) * WORLD_SCALE,
  );
  group.rotation.y = floorRotationToThreeY(comp.rotation);

  const lampOn =
    opts.lampOn !== undefined
      ? opts.lampOn
      : typeof comp.custom_props?.lit === 'boolean'
        ? comp.custom_props.lit
        : true;
  const approvalAlert = Boolean(opts.approvalAlert);

  switch (comp.type) {
    case 'meeting_table':
      buildMeetingTable(group, comp, palette, opts.isDark);
      break;
    case 'memory_vault':
      buildMemoryVault(group, comp, palette, opts.isDark);
      break;
    case 'approval_beacon':
      buildApprovalBeacon(group, comp, palette, opts.isDark, approvalAlert);
      break;
    case 'coffee_bar':
      buildCoffeeBar(group, comp, palette, opts.isDark);
      break;
    case 'lounge_sofa':
      buildLoungeSofa(group, comp, palette, opts.isDark);
      break;
    case 'partition_wall':
      buildPartitionWall(group, comp, palette, opts.isDark);
      break;
    case 'plant_decor':
      buildPlantDecor(group, comp, palette, opts.isDark);
      break;
    case 'lamp_floor':
      buildFloorLamp(group, comp, palette, opts.isDark, lampOn);
      break;
    case 'whiteboard':
      buildWhiteboard(group, comp, palette, opts.isDark);
      break;
    case 'workstation':
    case 'room_zone':
      // Fallback placeholder if called directly; prefer buildWorkstationGroup / buildRoomZoneGroup.
      addBox(
        group,
        comp.w * WORLD_SCALE * 0.8,
        0.5,
        comp.h * WORLD_SCALE * 0.8,
        makeMatte(palette.furniturePrimary),
        0,
        0.25,
        0,
      );
      break;
  }

  if (opts.isSelected) {
    const fw = Math.max(0.7, comp.w * WORLD_SCALE);
    const fd = Math.max(0.4, comp.h * WORLD_SCALE);
    addFloorHighlightFrame(
      group,
      fw,
      fd,
      comp.accent ?? '#0284C7',
      0.06,
      0.9,
      0.02,
      0.06,
    );
  }

  tagComponentHierarchy(group, comp);
  return group;
}

// ---------------------------------------------------------------------------
// 5. Safe VRAM Disposal Utility
// ---------------------------------------------------------------------------

const TEXTURE_MATERIAL_KEYS = [
  'map',
  'emissiveMap',
  'alphaMap',
  'roughnessMap',
  'metalnessMap',
  'normalMap',
  'bumpMap',
  'aoMap',
] as const;

function disposeMaterialSafe(mat: THREE.Material): void {
  if (mat.userData?.shared === true) return;
  const record = mat as unknown as Record<string, unknown>;
  for (const key of TEXTURE_MATERIAL_KEYS) {
    const tex = record[key];
    if (tex instanceof THREE.Texture && tex.userData?.shared !== true) {
      tex.dispose();
    }
  }
  mat.dispose();
}

/**
 * Recursively disposes non-shared geometries, materials, and uncached textures under `obj`.
 * Shared cached procedural textures (marked `userData.shared = true`) are preserved.
 */
export function disposeObject3D(obj: THREE.Object3D): void {
  const seenGeos = new Set<THREE.BufferGeometry>();
  const seenMats = new Set<THREE.Material>();

  obj.traverse((child) => {
    const meshLike = child as THREE.Mesh;
    if (
      meshLike.geometry &&
      meshLike.geometry.userData?.shared !== true &&
      !seenGeos.has(meshLike.geometry)
    ) {
      seenGeos.add(meshLike.geometry);
      meshLike.geometry.dispose();
    }
    if (meshLike.material) {
      const mats = Array.isArray(meshLike.material) ? meshLike.material : [meshLike.material];
      for (const m of mats) {
        if (!seenMats.has(m)) {
          seenMats.add(m);
          disposeMaterialSafe(m);
        }
      }
    }
  });
}
