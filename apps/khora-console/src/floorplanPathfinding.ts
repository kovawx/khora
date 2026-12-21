import type { FloorplanComponent, FloorplanDocument } from './floorplanSchema';

export interface NavPoint2D {
  x: number;
  y: number;
}

const CELL_SIZE = 10;
const WALL_COST = 255;
const FLOOR_COST = 1;
const FURNITURE_COST = 48;
const TABLE_COST = 64;
const NEAR_WALL_PENALTY = 4; // gently prefer walking through center of hallways & doorways

export interface FloorplanNavGrid {
  originX: number;
  originY: number;
  cols: number;
  rows: number;
  cellSize: number;
  costs: Uint8Array;
}

function getRotatedBounds(comp: FloorplanComponent): { x: number; y: number; w: number; h: number } {
  const rot = (((comp.rotation || 0) % 360) + 360) % 360;
  if (rot === 90 || rot === 270) {
    const cx = comp.x + comp.w / 2;
    const cy = comp.y + comp.h / 2;
    return {
      x: cx - comp.h / 2,
      y: cy - comp.w / 2,
      w: comp.h,
      h: comp.w,
    };
  }
  return { x: comp.x, y: comp.y, w: comp.w, h: comp.h };
}

function getWorkstationDeskFootprint(ws: FloorplanComponent): { x: number; y: number; w: number; h: number } {
  // Unrotated workstation has desk on top ~60% (y..y+h*0.58) and swivel chair on bottom ~40%
  const rot = (((ws.rotation || 0) % 360) + 360) % 360;
  const cx = ws.x + ws.w / 2;
  const cy = ws.y + ws.h / 2;
  const deskW = ws.w * 0.84;
  const deskH = ws.h * 0.48;
  // Offset of desk center relative to workstation center when rot === 0
  const localDx = 0;
  const localDy = -ws.h * 0.16;
  const rad = (rot * Math.PI) / 180;
  const rx = localDx * Math.cos(rad) - localDy * Math.sin(rad);
  const ry = localDx * Math.sin(rad) + localDy * Math.cos(rad);
  const finalW = rot === 90 || rot === 270 ? deskH : deskW;
  const finalH = rot === 90 || rot === 270 ? deskW : deskH;
  return {
    x: cx + rx - finalW / 2,
    y: cy + ry - finalH / 2,
    w: finalW,
    h: finalH,
  };
}

/**
 * Builds a 16px-resolution 2D architectural navigation grid from the live floorplan.
 * - Outer building shell walls, `room_zone` perimeter walls, and `partition_wall` are HARD IMPASSABLE (255).
 * - Exact 48px doorway openings (`door_side` = bottom | left | right | top) are carved cleanly open.
 * - Furniture bodies receive high traversal cost so actors naturally walk around desks, sofas, and tables.
 */
export function buildFloorplanNavGrid(
  shell: FloorplanDocument['shell'],
  components: FloorplanComponent[],
): FloorplanNavGrid {
  const originX = shell.x;
  const originY = shell.y;
  const cols = Math.max(8, Math.ceil(shell.w / CELL_SIZE));
  const rows = Math.max(8, Math.ceil(shell.h / CELL_SIZE));
  const costs = new Uint8Array(cols * rows);
  costs.fill(FLOOR_COST);

  const stampRect = (
    rx: number,
    ry: number,
    rw: number,
    rh: number,
    value: number,
    onlyIfLower = false,
  ) => {
    const c0 = Math.max(0, Math.floor((rx - originX) / CELL_SIZE));
    const c1 = Math.min(cols - 1, Math.floor((rx + rw - originX) / CELL_SIZE));
    const r0 = Math.max(0, Math.floor((ry - originY) / CELL_SIZE));
    const r1 = Math.min(rows - 1, Math.floor((ry + rh - originY) / CELL_SIZE));
    for (let r = r0; r <= r1; r += 1) {
      const rowOff = r * cols;
      for (let c = c0; c <= c1; c += 1) {
        if (!onlyIfLower || value > costs[rowOff + c]) {
          costs[rowOff + c] = value;
        }
      }
    }
  };

  const stampHorizWall = (x0: number, x1: number, y: number) => {
    const r = Math.max(0, Math.min(rows - 1, Math.round((y - originY) / CELL_SIZE)));
    const c0 = Math.max(0, Math.floor((x0 - originX) / CELL_SIZE));
    const c1 = Math.min(cols - 1, Math.ceil((x1 - originX) / CELL_SIZE));
    const rowOff = r * cols;
    for (let c = c0; c <= c1; c += 1) {
      costs[rowOff + c] = WALL_COST;
    }
  };

  const stampVertWall = (x: number, y0: number, y1: number) => {
    const c = Math.max(0, Math.min(cols - 1, Math.round((x - originX) / CELL_SIZE)));
    const r0 = Math.max(0, Math.floor((y0 - originY) / CELL_SIZE));
    const r1 = Math.min(rows - 1, Math.ceil((y1 - originY) / CELL_SIZE));
    for (let r = r0; r <= r1; r += 1) {
      costs[r * cols + c] = WALL_COST;
    }
  };

  // 1. Outer building perimeter walls (crisp 1-cell border, leaving interior hallways wide open)
  stampRect(shell.x, shell.y, shell.w, 16, WALL_COST);
  stampHorizWall(shell.x, shell.x + shell.w, shell.y + shell.h - 4);
  stampVertWall(shell.x + 4, shell.y, shell.y + shell.h);
  stampVertWall(shell.x + shell.w - 4, shell.y, shell.y + shell.h);

  const zones = components.filter((c) => c.type === 'room_zone');

  // 2. Stamp all room_zone perimeter walls as crisp 1-cell HARD WALLS (never bloating into 40px corridors!)
  for (const zone of zones) {
    if (zone.w <= 130 && zone.h <= 130) continue;
    stampHorizWall(zone.x, zone.x + zone.w, zone.y);
    stampHorizWall(zone.x, zone.x + zone.w, zone.y + zone.h);
    stampVertWall(zone.x, zone.y, zone.y + zone.h);
    stampVertWall(zone.x + zone.w, zone.y, zone.y + zone.h);
  }

  // 3. Carve exact 48px doorway openings (matching BlueprintFloorplan.tsx doorway rendering!)
  // Clear a generous 18px deep threshold across each open door so actors step squarely through the doorway.
  for (const zone of zones) {
    const doorSide =
      typeof zone.custom_props?.door_side === 'string' ? zone.custom_props.door_side : 'bottom';
    if (doorSide === 'bottom' && zone.w > 130) {
      stampRect(zone.x + zone.w * 0.5 - 22, zone.y + zone.h - 16, 44, 32, FLOOR_COST);
    } else if (doorSide === 'top' && zone.w > 130) {
      stampRect(zone.x + zone.w * 0.5 - 22, zone.y - 16, 44, 32, FLOOR_COST);
    } else if (doorSide === 'left' && zone.h > 130) {
      stampRect(zone.x - 16, zone.y + zone.h * 0.5 - 22, 32, 44, FLOOR_COST);
    } else if (doorSide === 'right' && zone.h > 130) {
      stampRect(zone.x + zone.w - 16, zone.y + zone.h * 0.5 - 22, 32, 44, FLOOR_COST);
    }
  }

  // 4. Stamp interior partition walls (HARD WALL) & solid furniture (HIGH-COST SOFT OBSTACLES)
  for (const comp of components) {
    if (comp.type === 'room_zone') continue;
    if (comp.type === 'partition_wall') {
      const b = getRotatedBounds(comp);
      stampRect(b.x - 2, b.y - 2, b.w + 4, b.h + 4, WALL_COST);
    } else if (comp.type === 'workstation') {
      const desk = getWorkstationDeskFootprint(comp);
      stampRect(desk.x, desk.y, desk.w, desk.h, FURNITURE_COST, true);
    } else if (comp.type === 'meeting_table') {
      const b = getRotatedBounds(comp);
      // Inset slightly so perimeter meeting chairs remain crisp FLOOR_COST walkable
      stampRect(b.x + 12, b.y + 12, Math.max(16, b.w - 24), Math.max(16, b.h - 24), TABLE_COST, true);
    } else if (
      comp.type === 'memory_vault' ||
      comp.type === 'approval_beacon' ||
      comp.type === 'coffee_bar' ||
      comp.type === 'lounge_sofa' ||
      comp.type === 'whiteboard' ||
      comp.type === 'plant_decor' ||
      comp.type === 'lamp_floor'
    ) {
      const b = getRotatedBounds(comp);
      const inset = comp.type === 'plant_decor' || comp.type === 'lamp_floor' ? 4 : 6;
      stampRect(
        b.x + inset,
        b.y + inset,
        Math.max(10, b.w - inset * 2),
        Math.max(10, b.h - inset * 2),
        FURNITURE_COST,
        true,
      );
    }
  }

  // 5. Gentle buffer penalty on cells directly adjacent to hard walls so actors walk centered in corridors/doors
  const baseCopy = new Uint8Array(costs);
  for (let r = 1; r < rows - 1; r += 1) {
    for (let c = 1; c < cols - 1; c += 1) {
      const idx = r * cols + c;
      if (baseCopy[idx] !== FLOOR_COST) continue;
      if (
        baseCopy[idx - 1] === WALL_COST ||
        baseCopy[idx + 1] === WALL_COST ||
        baseCopy[idx - cols] === WALL_COST ||
        baseCopy[idx + cols] === WALL_COST
      ) {
        costs[idx] = NEAR_WALL_PENALTY;
      }
    }
  }

  return { originX, originY, cols, rows, cellSize: CELL_SIZE, costs };
}

function worldToCell(grid: FloorplanNavGrid, pt: NavPoint2D): { c: number; r: number } {
  const c = Math.max(0, Math.min(grid.cols - 1, Math.floor((pt.x - grid.originX) / grid.cellSize)));
  const r = Math.max(0, Math.min(grid.rows - 1, Math.floor((pt.y - grid.originY) / grid.cellSize)));
  return { c, r };
}

function cellToWorld(grid: FloorplanNavGrid, c: number, r: number): NavPoint2D {
  return {
    x: grid.originX + (c + 0.5) * grid.cellSize,
    y: grid.originY + (r + 0.5) * grid.cellSize,
  };
}

function findNearestPassableCell(
  grid: FloorplanNavGrid,
  startC: number,
  startR: number,
): { c: number; r: number } {
  if (grid.costs[startR * grid.cols + startC] < WALL_COST) {
    return { c: startC, r: startR };
  }
  for (let radius = 1; radius <= 5; radius += 1) {
    let best: { c: number; r: number; score: number } | null = null;
    for (let dr = -radius; dr <= radius; dr += 1) {
      for (let dc = -radius; dc <= radius; dc += 1) {
        if (Math.abs(dr) !== radius && Math.abs(dc) !== radius) continue;
        const nc = startC + dc;
        const nr = startR + dr;
        if (nc < 0 || nc >= grid.cols || nr < 0 || nr >= grid.rows) continue;
        const cost = grid.costs[nr * grid.cols + nc];
        if (cost < WALL_COST) {
          const score = Math.hypot(dc, dr) + cost * 0.05;
          if (!best || score < best.score) best = { c: nc, r: nr, score };
        }
      }
    }
    if (best) return { c: best.c, r: best.r };
  }
  return { c: startC, r: startR };
}

/**
 * Checks whether a straight segment between two world points stays completely clear of HARD WALLS
 * (and optionally furniture), using fine step sampling.
 */
function isSegmentClear(
  grid: FloorplanNavGrid,
  a: NavPoint2D,
  b: NavPoint2D,
  maxAllowedCost: number,
): boolean {
  const dist = Math.hypot(b.x - a.x, b.y - a.y);
  const steps = Math.max(2, Math.ceil(dist / (grid.cellSize * 0.4)));
  for (let i = 1; i < steps; i += 1) {
    const t = i / steps;
    const x = a.x + (b.x - a.x) * t;
    const y = a.y + (b.y - a.y) * t;
    const { c, r } = worldToCell(grid, { x, y });
    if (grid.costs[r * grid.cols + c] > maxAllowedCost) {
      return false;
    }
  }
  return true;
}

/**
 * Fast binary min-heap for A* open set.
 */
class MinHeap {
  private indices: number[] = [];
  private scores: number[] = [];

  get size(): number {
    return this.indices.length;
  }

  push(index: number, score: number): void {
    this.indices.push(index);
    this.scores.push(score);
    let i = this.indices.length - 1;
    while (i > 0) {
      const p = (i - 1) >> 1;
      if (this.scores[p] <= this.scores[i]) break;
      this.swap(i, p);
      i = p;
    }
  }

  pop(): number {
    const top = this.indices[0];
    const lastIdx = this.indices.pop()!;
    const lastScore = this.scores.pop()!;
    if (this.indices.length > 0) {
      this.indices[0] = lastIdx;
      this.scores[0] = lastScore;
      let i = 0;
      const n = this.indices.length;
      while (true) {
        const l = i * 2 + 1;
        const r = l + 1;
        let smallest = i;
        if (l < n && this.scores[l] < this.scores[smallest]) smallest = l;
        if (r < n && this.scores[r] < this.scores[smallest]) smallest = r;
        if (smallest === i) break;
        this.swap(i, smallest);
        i = smallest;
      }
    }
    return top;
  }

  private swap(a: number, b: number): void {
    const ti = this.indices[a];
    this.indices[a] = this.indices[b];
    this.indices[b] = ti;
    const ts = this.scores[a];
    this.scores[a] = this.scores[b];
    this.scores[b] = ts;
  }
}

/**
 * Finds a wall-respecting, doorway-routing path between `start` and `end` on the floorplan.
 * Uses 4-way A* with a small turn penalty so characters walk cleanly through room doorways,
 * along corridors, and around partition walls & furniture — never clipping through solid walls.
 */
export function findFloorplanPath(
  grid: FloorplanNavGrid,
  start: NavPoint2D,
  end: NavPoint2D,
): NavPoint2D[] {
  const directDist = Math.hypot(end.x - start.x, end.y - start.y);
  if (directDist < 20) {
    return [start, end];
  }
  // Short same-room move with completely clear floor line-of-sight
  if (directDist < 120 && isSegmentClear(grid, start, end, NEAR_WALL_PENALTY)) {
    return [start, end];
  }

  const rawStart = worldToCell(grid, start);
  const rawGoal = worldToCell(grid, end);
  const sCell = findNearestPassableCell(grid, rawStart.c, rawStart.r);
  const gCell = findNearestPassableCell(grid, rawGoal.c, rawGoal.r);

  const cols = grid.cols;
  const rows = grid.rows;
  const total = cols * rows;
  const startIdx = sCell.r * cols + sCell.c;
  const goalIdx = gCell.r * cols + gCell.c;

  if (startIdx === goalIdx) {
    return [start, end];
  }

  const gScore = new Float32Array(total);
  gScore.fill(Infinity);
  const cameFrom = new Int32Array(total);
  cameFrom.fill(-1);
  // Track arrival direction per cell (0=none, 1=R, 2=L, 3=D, 4=U) to add small turn penalty
  const cameDir = new Uint8Array(total);
  const closed = new Uint8Array(total);

  gScore[startIdx] = 0;
  const open = new MinHeap();
  open.push(startIdx, Math.abs(gCell.c - sCell.c) + Math.abs(gCell.r - sCell.r));

  const dc = [1, -1, 0, 0];
  const dr = [0, 0, 1, -1];
  const dirCode = [1, 2, 3, 4];

  let found = false;
  while (open.size > 0) {
    const cur = open.pop();
    if (cur === goalIdx) {
      found = true;
      break;
    }
    if (closed[cur]) continue;
    closed[cur] = 1;

    const cc = cur % cols;
    const cr = (cur - cc) / cols;
    const prevDir = cameDir[cur];
    const curG = gScore[cur];

    for (let k = 0; k < 4; k += 1) {
      const nc = cc + dc[k];
      const nr = cr + dr[k];
      if (nc < 0 || nc >= cols || nr < 0 || nr >= rows) continue;
      const nIdx = nr * cols + nc;
      if (closed[nIdx]) continue;
      const cellCost = grid.costs[nIdx];
      if (cellCost >= WALL_COST) continue;

      const turnPenalty = prevDir !== 0 && prevDir !== dirCode[k] ? 0.35 : 0;
      const tentativeG = curG + cellCost + turnPenalty;
      if (tentativeG < gScore[nIdx]) {
        gScore[nIdx] = tentativeG;
        cameFrom[nIdx] = cur;
        cameDir[nIdx] = dirCode[k];
        const h = Math.abs(gCell.c - nc) + Math.abs(gCell.r - nr);
        open.push(nIdx, tentativeG + h);
      }
    }
  }

  if (!found) {
    // Fallback only if user explicitly sealed a room with zero doorways
    return [start, end];
  }

  // Reconstruct cell sequence
  const cellIndices: number[] = [];
  let trace = goalIdx;
  while (trace !== -1) {
    cellIndices.push(trace);
    trace = cameFrom[trace];
  }
  cellIndices.reverse();

  // Keep only direction-change corners (collinear reduction) so corridors are crisp straight legs
  const corners: NavPoint2D[] = [start];
  for (let i = 1; i < cellIndices.length - 1; i += 1) {
    const prev = cellIndices[i - 1];
    const curr = cellIndices[i];
    const next = cellIndices[i + 1];
    const dx1 = (curr % cols) - (prev % cols);
    const dy1 = Math.floor(curr / cols) - Math.floor(prev / cols);
    const dx2 = (next % cols) - (curr % cols);
    const dy2 = Math.floor(next / cols) - Math.floor(curr / cols);
    if (dx1 !== dx2 || dy1 !== dy2) {
      corners.push(cellToWorld(grid, curr % cols, Math.floor(curr / cols)));
    }
  }
  corners.push(end);

  // Deduplicate very close consecutive points
  const cleaned: NavPoint2D[] = [corners[0]];
  for (let i = 1; i < corners.length; i += 1) {
    const prev = cleaned[cleaned.length - 1];
    if (Math.hypot(corners[i].x - prev.x, corners[i].y - prev.y) >= 8) {
      cleaned.push(corners[i]);
    }
  }
  if (cleaned.length < 2) return [start, end];
  cleaned[cleaned.length - 1] = end;
  return smoothPathCorners(grid, cleaned, 18);
}

/**
 * Replaces sharp 90-degree corridor corners with gentle wall-safe quadratic Bézier arcs
 * so characters glide fluidly around doorways and hallway intersections instead of snapping.
 */
function smoothPathCorners(
  grid: FloorplanNavGrid,
  points: NavPoint2D[],
  maxRadius: number,
): NavPoint2D[] {
  if (points.length < 3) return points;
  const out: NavPoint2D[] = [points[0]];

  for (let i = 1; i < points.length - 1; i += 1) {
    const prev = points[i - 1];
    const curr = points[i];
    const next = points[i + 1];

    const v1x = prev.x - curr.x;
    const v1y = prev.y - curr.y;
    const len1 = Math.hypot(v1x, v1y);
    const v2x = next.x - curr.x;
    const v2y = next.y - curr.y;
    const len2 = Math.hypot(v2x, v2y);

    if (len1 < 14 || len2 < 14) {
      out.push(curr);
      continue;
    }

    const r = Math.min(maxRadius, len1 * 0.36, len2 * 0.36);
    const pIn: NavPoint2D = { x: curr.x + (v1x / len1) * r, y: curr.y + (v1y / len1) * r };
    const pOut: NavPoint2D = { x: curr.x + (v2x / len2) * r, y: curr.y + (v2y / len2) * r };

    // Only round the corner if the smoothed curve stays strictly clear of hard walls
    if (!isSegmentClear(grid, pIn, pOut, WALL_COST - 1)) {
      out.push(curr);
      continue;
    }

    const steps = 4;
    for (let s = 0; s <= steps; s += 1) {
      const t = s / steps;
      const omt = 1 - t;
      out.push({
        x: omt * omt * pIn.x + 2 * omt * t * curr.x + t * t * pOut.x,
        y: omt * omt * pIn.y + 2 * omt * t * curr.y + t * t * pOut.y,
      });
    }
  }

  out.push(points[points.length - 1]);
  return out;
}
