/**
 * Chrome / FileSmith Desktop-style PDF annotation model, coordinate transforms,
 * simplification, hit-testing, and shared palette constants.
 *
 * Canonical coordinates are normalized [0..1] x [0..1] in upright, visible
 * (CropBox + PDF /Rotate) page space with origin at the top-left and +Y down,
 * matching desktop/src/pdf_annot/mod.rs.
 */

export type AnnotTool = "select" | "pen" | "highlighter" | "eraser";
export type MarkupKind = "Highlight" | "Underline" | "StrikeOut";
export type DockEdge = "top" | "bottom" | "left" | "right";

export const DOCK_EDGES: readonly DockEdge[] = ["top", "bottom", "left", "right"];

export const MAX_UNDO_STEPS = 200;
export const RDP_EPSILON_NORM = 0.00045;
export const SAMPLE_MIN_DIST_NORM = 0.00075;
export const HIGHLIGHT_OPACITY = 0.55;
export const HIGHLIGHT_INK_OPACITY = 0.50;
export const ERASER_TOL_PT = 9.0;
export const SELECT_TOL_PT = 7.0;

export interface NormPoint {
  x: number;
  y: number;
}

export interface PdfRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface AnnotColor {
  name: string;
  hex: string;
  rgb: readonly [number, number, number]; // 0..255
}

export const HIGHLIGHT_COLORS: readonly AnnotColor[] = [
  { name: "Yellow", hex: "#ffeb3b", rgb: [255, 235, 59] },
  { name: "Green", hex: "#69f082", rgb: [105, 240, 130] },
  { name: "Blue", hex: "#64c6ff", rgb: [100, 198, 255] },
  { name: "Pink", hex: "#ff8ab8", rgb: [255, 138, 184] },
  { name: "Orange", hex: "#ffb347", rgb: [255, 179, 71] },
];

export const PEN_COLORS: readonly AnnotColor[] = [
  { name: "Black", hex: "#181a20", rgb: [24, 26, 32] },
  { name: "Blue", hex: "#1a73e8", rgb: [26, 115, 232] },
  { name: "Red", hex: "#d93025", rgb: [217, 48, 37] },
  { name: "Green", hex: "#188038", rgb: [24, 128, 56] },
  { name: "Purple", hex: "#8430ce", rgb: [132, 48, 206] },
  { name: "Orange", hex: "#e8710a", rgb: [232, 113, 10] },
];

export const PEN_WIDTHS: readonly { name: string; pt: number; dot: number }[] = [
  { name: "Fine", pt: 1.5, dot: 5 },
  { name: "Medium", pt: 3.0, dot: 9 },
  { name: "Thick", pt: 6.0, dot: 13 },
];

export const HIGHLIGHTER_WIDTHS: readonly { name: string; pt: number; dot: number }[] = [
  { name: "Narrow", pt: 12.0, dot: 5 },
  { name: "Medium", pt: 18.0, dot: 9 },
  { name: "Wide", pt: 28.0, dot: 13 },
];

export type AnnotKind =
  | {
      type: "markup";
      kind: MarkupKind;
      rects: PdfRect[];
    }
  | {
      type: "ink";
      highlighter: boolean;
      widthPt: number;
      strokes: NormPoint[][];
    };

export interface Annotation {
  id: number;
  /** PDF /NM identifier (preserved for loaded annotations so delete/update matches on save). */
  nm: string;
  /** Original PDF.js annotation ID if loaded from the PDF. */
  sourceId?: string;
  /** True when the untouched annotation is already painted by PDF.js on the base canvas. */
  inBaseRaster: boolean;
  color: readonly [number, number, number]; // sRGB 0..255
  opacity: number;
  kind: AnnotKind;
  contents?: string;
  author?: string;
  modified?: string;
  bbox: PdfRect;
}

export type UndoAction =
  | { type: "add"; page: number; annot: Annotation }
  | { type: "remove"; page: number; index: number; annot: Annotation }
  | { type: "update"; page: number; before: Annotation; after: Annotation }
  | { type: "batch"; actions: UndoAction[] };

export interface PendingSelection {
  page: number;
  rects: PdfRect[];
  textPreview: string;
}

export function colorToHex(rgb: readonly [number, number, number]): string {
  const h = (n: number) => Math.max(0, Math.min(255, Math.round(n))).toString(16).padStart(2, "0");
  return `#${h(rgb[0])}${h(rgb[1])}${h(rgb[2])}`;
}

export function colorToRgba(rgb: readonly [number, number, number], alpha: number): string {
  return `rgba(${Math.round(rgb[0])}, ${Math.round(rgb[1])}, ${Math.round(rgb[2])}, ${Math.max(0, Math.min(1, alpha))})`;
}

export function colorsEqual(a: readonly [number, number, number], b: readonly [number, number, number]): boolean {
  return a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
}

export function isHighlighterLayer(a: Annotation): boolean {
  return (a.kind.type === "markup" && a.kind.kind === "Highlight") ||
    (a.kind.type === "ink" && a.kind.highlighter);
}

export function clamp01(n: number): number {
  return n < 0 ? 0 : n > 1 ? 1 : n;
}

export function clampPoint(x: number, y: number): NormPoint {
  return { x: clamp01(x), y: clamp01(y) };
}

export function clampRect(x0: number, y0: number, x1: number, y1: number): PdfRect {
  const cx0 = clamp01(Math.min(x0, x1));
  const cy0 = clamp01(Math.min(y0, y1));
  const cx1 = clamp01(Math.max(x0, x1));
  const cy1 = clamp01(Math.max(y0, y1));
  return { x: cx0, y: cy0, w: cx1 - cx0, h: cy1 - cy0 };
}

export function distSq(a: NormPoint, b: NormPoint): number {
  const dx = a.x - b.x;
  const dy = a.y - b.y;
  return dx * dx + dy * dy;
}

/** Convert normalized upright coords to UI-rotated (CW 90° steps) display coords. */
export function normToDisplay(p: NormPoint, uiRot: number): NormPoint {
  switch (((uiRot % 4) + 4) % 4) {
    case 1: return { x: 1 - p.y, y: p.x };
    case 2: return { x: 1 - p.x, y: 1 - p.y };
    case 3: return { x: p.y, y: 1 - p.x };
    default: return p;
  }
}

/** Convert UI-rotated (CW 90° steps) display coords back to normalized upright coords. */
export function displayToNorm(p: NormPoint, uiRot: number): NormPoint {
  switch (((uiRot % 4) + 4) % 4) {
    case 1: return clampPoint(p.y, 1 - p.x);
    case 2: return clampPoint(1 - p.x, 1 - p.y);
    case 3: return clampPoint(1 - p.y, p.x);
    default: return clampPoint(p.x, p.y);
  }
}

/** Rotate a normalized rect CW by `uiRot` 90° steps. */
export function rectToDisplay(r: PdfRect, uiRot: number): PdfRect {
  const rot = ((uiRot % 4) + 4) % 4;
  if (rot === 0) return r;
  const p1 = normToDisplay({ x: r.x, y: r.y }, rot);
  const p2 = normToDisplay({ x: r.x + r.w, y: r.y + r.h }, rot);
  return clampRect(p1.x, p1.y, p2.x, p2.y);
}

/** Compute tight upright normalized bounding box for an annotation. */
export function computeBbox(kind: AnnotKind, uprightPagePt: readonly [number, number]): PdfRect {
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  if (kind.type === "markup") {
    for (const r of kind.rects) {
      x0 = Math.min(x0, r.x);
      y0 = Math.min(y0, r.y);
      x1 = Math.max(x1, r.x + r.w);
      y1 = Math.max(y1, r.y + r.h);
    }
  } else {
    for (const stroke of kind.strokes) {
      for (const p of stroke) {
        x0 = Math.min(x0, p.x);
        y0 = Math.min(y0, p.y);
        x1 = Math.max(x1, p.x);
        y1 = Math.max(y1, p.y);
      }
    }
    if (Number.isFinite(x0)) {
      const padX = (kind.widthPt * 0.5) / Math.max(1, uprightPagePt[0]);
      const padY = (kind.widthPt * 0.5) / Math.max(1, uprightPagePt[1]);
      x0 -= padX;
      y0 -= padY;
      x1 += padX;
      y1 += padY;
    }
  }
  if (!Number.isFinite(x0)) return { x: 0, y: 0, w: 0, h: 0 };
  return clampRect(x0, y0, x1, y1);
}

export function unionRects(rects: readonly PdfRect[]): PdfRect | undefined {
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  for (const r of rects) {
    x0 = Math.min(x0, r.x);
    y0 = Math.min(y0, r.y);
    x1 = Math.max(x1, r.x + r.w);
    y1 = Math.max(y1, r.y + r.h);
  }
  return Number.isFinite(x0) ? clampRect(x0, y0, x1, y1) : undefined;
}

export function pointToSegmentDistSq(p: NormPoint, a: NormPoint, b: NormPoint): number {
  const abx = b.x - a.x;
  const aby = b.y - a.y;
  const lenSq = abx * abx + aby * aby;
  if (lenSq <= 1e-12) return distSq(p, a);
  const t = clamp01(((p.x - a.x) * abx + (p.y - a.y) * aby) / lenSq);
  return distSq(p, { x: a.x + t * abx, y: a.y + t * aby });
}

function rectContainsExpanded(r: PdfRect, p: NormPoint, tolX: number, tolY: number): boolean {
  return p.x >= r.x - tolX && p.x <= r.x + r.w + tolX && p.y >= r.y - tolY && p.y <= r.y + r.h + tolY;
}

/** Fast hit-test against a single annotation in normalized upright coordinates. */
export function hitTestAnnot(
  a: Annotation,
  p: NormPoint,
  tolPt: number,
  uprightPagePt: readonly [number, number],
): boolean {
  const sx = Math.max(1, uprightPagePt[0]);
  const sy = Math.max(1, uprightPagePt[1]);
  const tolX = tolPt / sx;
  const tolY = tolPt / sy;
  if (!rectContainsExpanded(a.bbox, p, tolX, tolY)) return false;
  if (a.kind.type === "markup") {
    return a.kind.rects.some((r) => rectContainsExpanded(r, p, tolX, tolY));
  }
  const pp = { x: p.x * sx, y: p.y * sy };
  const threshold = tolPt + a.kind.widthPt * 0.5;
  const thresholdSq = threshold * threshold;
  for (const stroke of a.kind.strokes) {
    if (stroke.length === 0) continue;
    if (stroke.length === 1) {
      if (distSq(pp, { x: stroke[0].x * sx, y: stroke[0].y * sy }) <= thresholdSq) return true;
      continue;
    }
    for (let i = 0; i < stroke.length - 1; i++) {
      const a0 = { x: stroke[i].x * sx, y: stroke[i].y * sy };
      const b0 = { x: stroke[i + 1].x * sx, y: stroke[i + 1].y * sy };
      if (pointToSegmentDistSq(pp, a0, b0) <= thresholdSq) return true;
    }
  }
  return false;
}

/** Find topmost annotation index intersecting normalized point `p`. */
export function pickAnnotation(
  annots: readonly Annotation[],
  p: NormPoint,
  tolPt: number,
  uprightPagePt: readonly [number, number],
): number {
  for (let i = annots.length - 1; i >= 0; i--) {
    if (hitTestAnnot(annots[i], p, tolPt, uprightPagePt)) return i;
  }
  return -1;
}

/** Find all annotation ids intersecting swept segment `a -> b` (topmost first). */
export function pickAnnotationsAlongSegment(
  annots: readonly Annotation[],
  a: NormPoint,
  b: NormPoint,
  tolPt: number,
  uprightPagePt: readonly [number, number],
): number[] {
  const sx = Math.max(1, uprightPagePt[0]);
  const sy = Math.max(1, uprightPagePt[1]);
  const distPt = Math.hypot((b.x - a.x) * sx, (b.y - a.y) * sy);
  const stepPt = Math.max(3, tolPt * 0.65);
  const steps = Math.max(1, Math.min(24, Math.ceil(distPt / stepPt)));
  const hits: number[] = [];
  for (let i = 0; i <= steps; i++) {
    const t = i / steps;
    const p = { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t };
    const idx = pickAnnotation(annots, p, tolPt, uprightPagePt);
    if (idx >= 0) {
      const id = annots[idx].id;
      if (!hits.includes(id)) hits.push(id);
    }
  }
  return hits;
}

/** Iterative Ramer-Douglas-Peucker polyline simplification. */
export function simplifyRdp(points: readonly NormPoint[], epsilon: number): NormPoint[] {
  if (points.length <= 2 || epsilon <= 0) return points.slice();
  const epsSq = epsilon * epsilon;
  const keep = new Uint8Array(points.length);
  keep[0] = 1;
  keep[points.length - 1] = 1;
  const stack: [number, number][] = [[0, points.length - 1]];
  while (stack.length > 0) {
    const [start, end] = stack.pop()!;
    if (end <= start + 1) continue;
    const a = points[start];
    const b = points[end];
    let maxDSq = -1;
    let split = start;
    for (let i = start + 1; i < end; i++) {
      const dSq = pointToSegmentDistSq(points[i], a, b);
      if (dSq > maxDSq) {
        maxDSq = dSq;
        split = i;
      }
    }
    if (maxDSq > epsSq) {
      keep[split] = 1;
      stack.push([start, split], [split, end]);
    }
  }
  const out: NormPoint[] = [];
  for (let i = 0; i < points.length; i++) {
    if (keep[i]) out.push(points[i]);
  }
  return out;
}

/** Merge adjacent/overlapping text highlight rects on the same line into clean quads. */
export function mergeLineRects(rects: readonly PdfRect[]): PdfRect[] {
  if (rects.length <= 1) return rects.slice();
  const sorted = rects.slice().sort((a, b) => a.y - b.y || a.x - b.x);
  const out: PdfRect[] = [];
  for (const r of sorted) {
    if (r.w <= 0 || r.h <= 0) continue;
    const last = out[out.length - 1];
    if (last) {
      const yOverlap = Math.min(last.y + last.h, r.y + r.h) - Math.max(last.y, r.y);
      const minH = Math.max(0.001, Math.min(last.h, r.h));
      const closeX = r.x <= last.x + last.w + 0.006 && r.x + r.w >= last.x - 0.006;
      if (yOverlap > minH * 0.45 && closeX) {
        out[out.length - 1] = clampRect(
          Math.min(last.x, r.x),
          Math.min(last.y, r.y),
          Math.max(last.x + last.w, r.x + r.w),
          Math.max(last.y + last.h, r.y + r.h),
        );
        continue;
      }
    }
    out.push(r);
  }
  return out;
}

/** Format a Date as an ISO 32000-1 UTC PDF date string (D:YYYYMMDDHHmmSSZ). */
export function formatPdfDate(date: Date = new Date()): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `D:${date.getUTCFullYear()}${p(date.getUTCMonth() + 1)}${p(date.getUTCDate())}${p(date.getUTCHours())}${p(date.getUTCMinutes())}${p(date.getUTCSeconds())}Z`;
}

/** Clone an annotation safely for undo/redo history snapshots. */
export function cloneAnnotation(a: Annotation): Annotation {
  return {
    ...a,
    color: [a.color[0], a.color[1], a.color[2]],
    bbox: { ...a.bbox },
    kind:
      a.kind.type === "markup"
        ? { type: "markup", kind: a.kind.kind, rects: a.kind.rects.map((r) => ({ ...r })) }
        : {
            type: "ink",
            highlighter: a.kind.highlighter,
            widthPt: a.kind.widthPt,
            strokes: a.kind.strokes.map((s) => s.map((pt) => ({ ...pt }))),
          },
  };
}
