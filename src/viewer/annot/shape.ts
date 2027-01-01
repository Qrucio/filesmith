/**
 * GoodNotes / Apple Notes-style hold-to-snap shape recognition, highlighter
 * text-aware snapping, morph interpolation, and post-snap live reshaping.
 *
 * Ported directly from desktop/src/pdf_annot/shape.rs. All geometry runs in
 * isotropic upright PDF points so circles stay circular and squares stay square
 * on Letter, A4, landscape, and rotated pages.
 */

import { clampPoint, mergeLineRects, simplifyRdp, type NormPoint, type PdfRect } from "./types.ts";

export const PEN_HOLD_MS = 360;
export const HIGHLIGHTER_HOLD_MS = 320;
export const HOLD_STILL_RADIUS_PT = 5.5;
export const SNAP_MORPH_MS = 160;
export const SNAP_PULSE_MS = 280;
export const LINE_ANGLE_SNAP_DEG = 6.5;
export const MIN_SHAPE_LEN_PT = 16.0;
export const ELLIPSE_SEGMENTS = 64;
const MORPH_SAMPLES = 64;
const SHARP_TURN_MIN_DEG = 28.0;

type Pt = [number, number];

export function easeOutCubic(t: number): number {
  const u = 1 - Math.max(0, Math.min(1, t));
  return 1 - u * u * u;
}

const toPt = (p: NormPoint, pagePt: readonly [number, number]): Pt => [
  p.x * Math.max(1, pagePt[0]),
  p.y * Math.max(1, pagePt[1]),
];
const fromPt = (p: Pt, pagePt: readonly [number, number]): NormPoint =>
  clampPoint(p[0] / Math.max(1, pagePt[0]), p[1] / Math.max(1, pagePt[1]));
const dist = (a: Pt, b: Pt) => Math.hypot(b[0] - a[0], b[1] - a[1]);
const distSqPt = (a: Pt, b: Pt) => {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  return dx * dx + dy * dy;
};
const sub = (a: Pt, b: Pt): Pt => [a[0] - b[0], a[1] - b[1]];
const add = (a: Pt, b: Pt): Pt => [a[0] + b[0], a[1] + b[1]];
const dot = (a: Pt, b: Pt) => a[0] * b[0] + a[1] * b[1];
const lerpPt = (a: NormPoint, b: NormPoint, t: number): NormPoint => ({
  x: a.x + (b.x - a.x) * t,
  y: a.y + (b.y - a.y) * t,
});

function pointSegDist(p: Pt, a: Pt, b: Pt): number {
  const ab = sub(b, a);
  const lenSq = dot(ab, ab);
  if (lenSq <= 1e-8) return dist(p, a);
  const t = Math.max(0, Math.min(1, dot(sub(p, a), ab) / lenSq));
  return dist(p, [a[0] + t * ab[0], a[1] + t * ab[1]]);
}

function arcLength(pts: readonly Pt[]): number {
  let sum = 0;
  for (let i = 1; i < pts.length; i++) sum += dist(pts[i - 1], pts[i]);
  return sum;
}

export function resamplePolyline(pts: readonly Pt[], n: number): Pt[] {
  if (!pts.length || n <= 0) return [];
  if (pts.length === 1 || n === 1) return Array.from({ length: n }, () => pts[0]);
  const total = arcLength(pts);
  if (total <= 1e-5) return Array.from({ length: n }, () => pts[0]);
  const step = total / (n - 1);
  const out: Pt[] = [pts[0]];
  let seg = 0;
  let segStart = 0;
  for (let i = 1; i < n - 1; i++) {
    const target = step * i;
    while (seg + 1 < pts.length) {
      const d = dist(pts[seg], pts[seg + 1]);
      if (segStart + d >= target || seg + 2 === pts.length) {
        const frac = d > 1e-6 ? Math.max(0, Math.min(1, (target - segStart) / d)) : 0;
        out.push([
          pts[seg][0] + (pts[seg + 1][0] - pts[seg][0]) * frac,
          pts[seg][1] + (pts[seg + 1][1] - pts[seg][1]) * frac,
        ]);
        break;
      }
      segStart += d;
      seg++;
    }
  }
  out.push(pts[pts.length - 1]);
  return out;
}

export function resampleNorm(points: readonly NormPoint[], n: number, pagePt: readonly [number, number]): NormPoint[] {
  return resamplePolyline(points.map((p) => toPt(p, pagePt)), n).map((p) => fromPt(p, pagePt));
}

function bounds(pts: readonly Pt[]): [number, number, number, number] {
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const [x, y] of pts) {
    if (x < x0) x0 = x;
    if (y < y0) y0 = y;
    if (x > x1) x1 = x;
    if (y > y1) y1 = y;
  }
  return [x0, y0, x1, y1];
}

function signedArea(pts: readonly Pt[]): number {
  if (pts.length < 3) return 0;
  let s = 0;
  for (let i = 0; i < pts.length; i++) {
    const a = pts[i];
    const b = pts[(i + 1) % pts.length];
    s += a[0] * b[1] - b[0] * a[1];
  }
  return 0.5 * s;
}

function windingRevolutions(pts: readonly Pt[], center: Pt): number {
  if (pts.length < 3) return 0;
  let sum = 0;
  let prev = Math.atan2(pts[0][1] - center[1], pts[0][0] - center[0]);
  for (let i = 1; i < pts.length; i++) {
    const p = pts[i];
    if (distSqPt(p, center) < 4) continue;
    const a = Math.atan2(p[1] - center[1], p[0] - center[0]);
    let da = a - prev;
    while (da > Math.PI) da -= Math.PI * 2;
    while (da < -Math.PI) da += Math.PI * 2;
    sum += da;
    prev = a;
  }
  return Math.abs(sum / (Math.PI * 2));
}

function snapAngleStep(angle: number, stepRad: number, tolRad: number): number {
  const snapped = Math.round(angle / stepRad) * stepRad;
  return Math.abs(angle - snapped) <= tolRad ? snapped : angle;
}

export function snapLineEndpoint(
  start: NormPoint,
  end: NormPoint,
  pagePt: readonly [number, number],
  allow45: boolean,
): NormPoint {
  const a = toPt(start, pagePt);
  const b = toPt(end, pagePt);
  const len = dist(a, b);
  if (len < 6) return end;
  const angle = Math.atan2(b[1] - a[1], b[0] - a[0]);
  const step = allow45 ? Math.PI * 0.25 : Math.PI * 0.5;
  const tol = (LINE_ANGLE_SNAP_DEG * Math.PI) / 180;
  const snapped = snapAngleStep(angle, step, tol);
  if (Math.abs(snapped - angle) < 1e-6) return end;
  return fromPt([a[0] + len * Math.cos(snapped), a[1] + len * Math.sin(snapped)], pagePt);
}

export function arrowBarbs(
  tail: NormPoint,
  tip: NormPoint,
  pagePt: readonly [number, number],
): [NormPoint, NormPoint] {
  const a = toPt(tail, pagePt);
  const b = toPt(tip, pagePt);
  const d = sub(b, a);
  const len = Math.max(1, dist(a, b));
  const back: Pt = [-d[0] / len, -d[1] / len];
  const headLen = Math.max(10, Math.min(26, len * 0.22));
  const theta = (28 * Math.PI) / 180;
  const s = Math.sin(theta);
  const c = Math.cos(theta);
  return [
    fromPt([b[0] + headLen * (back[0] * c - back[1] * s), b[1] + headLen * (back[0] * s + back[1] * c)], pagePt),
    fromPt([b[0] + headLen * (back[0] * c + back[1] * s), b[1] + headLen * (-back[0] * s + back[1] * c)], pagePt),
  ];
}

/** Sharp-cornered closed polygon check (keeps crisp straight lines instead of Bezier rounding). */
export function isSharpPolyline(points: readonly NormPoint[], pagePt: readonly [number, number]): boolean {
  const n = points.length;
  if (n < 4 || n > 13) return false;
  const f = points[0], l = points[n - 1];
  if ((f.x - l.x) * (f.x - l.x) + (f.y - l.y) * (f.y - l.y) > 1e-6) return false;
  const minCos = Math.cos(((180 - SHARP_TURN_MIN_DEG) * Math.PI) / 180);
  for (let i = 1; i < n - 1; i++) {
    const a = toPt(points[i - 1], pagePt);
    const b = toPt(points[i], pagePt);
    const c = toPt(points[i + 1], pagePt);
    const u = sub(a, b);
    const v = sub(c, b);
    const lu = Math.hypot(u[0], u[1]);
    const lv = Math.hypot(v[0], v[1]);
    if (lu < 1.5 || lv < 1.5) return false;
    const cosInterior = Math.max(-1, Math.min(1, dot(u, v) / (lu * lv)));
    if (cosInterior < minCos) return false;
  }
  return true;
}

export type RecognizedShape =
  | { type: "line"; start: NormPoint; end: NormPoint; allow45Snap: boolean }
  | { type: "arrow"; tail: NormPoint; tip: NormPoint }
  | { type: "rect"; center: NormPoint; halfWPt: number; halfHPt: number; angle: number; anchor: NormPoint }
  | { type: "ellipse"; center: NormPoint; rxPt: number; ryPt: number; angle: number; anchor: NormPoint }
  | {
      type: "polygon";
      vertices: NormPoint[];
      center: NormPoint;
      baseVertices: NormPoint[];
      baseHandlePt: Pt;
    };

export function shapePulseCenter(shape: RecognizedShape): NormPoint {
  if (shape.type === "line") return shape.end;
  if (shape.type === "arrow") return shape.tip;
  return shape.center;
}

export function rectCorners(shape: Extract<RecognizedShape, { type: "rect" }>, pagePt: readonly [number, number]): NormPoint[] {
  const c = toPt(shape.center, pagePt);
  const s = Math.sin(shape.angle);
  const cs = Math.cos(shape.angle);
  const u: Pt = [cs * shape.halfWPt, s * shape.halfWPt];
  const v: Pt = [-s * shape.halfHPt, cs * shape.halfHPt];
  return [
    fromPt(sub(sub(c, u), v), pagePt),
    fromPt(sub(add(c, u), v), pagePt),
    fromPt(add(add(c, u), v), pagePt),
    fromPt(add(sub(c, u), v), pagePt),
  ];
}

export function shapeToStrokes(shape: RecognizedShape, pagePt: readonly [number, number]): NormPoint[][] {
  switch (shape.type) {
    case "line":
      return [[shape.start, shape.end]];
    case "arrow": {
      const [bl, br] = arrowBarbs(shape.tail, shape.tip, pagePt);
      return [
        [shape.tail, shape.tip],
        [shape.tip, bl],
        [shape.tip, br],
      ];
    }
    case "rect": {
      const [p0, p1, p2, p3] = rectCorners(shape, pagePt);
      return [[p0, p1, p2, p3, p0]];
    }
    case "ellipse": {
      const c = toPt(shape.center, pagePt);
      const s = Math.sin(shape.angle);
      const cs = Math.cos(shape.angle);
      const pts: NormPoint[] = [];
      for (let i = 0; i <= ELLIPSE_SEGMENTS; i++) {
        const t = (i / ELLIPSE_SEGMENTS) * Math.PI * 2;
        const lx = shape.rxPt * Math.cos(t);
        const ly = shape.ryPt * Math.sin(t);
        pts.push(fromPt([c[0] + lx * cs - ly * s, c[1] + lx * s + ly * cs], pagePt));
      }
      return [pts];
    }
    case "polygon": {
      if (!shape.vertices.length) return [];
      return [[...shape.vertices, shape.vertices[0]]];
    }
  }
}

export function reshapeShape(
  shape: RecognizedShape,
  pointer: NormPoint,
  pagePt: readonly [number, number],
): RecognizedShape {
  switch (shape.type) {
    case "line":
      return { ...shape, end: snapLineEndpoint(shape.start, pointer, pagePt, shape.allow45Snap) };
    case "arrow":
      return { ...shape, tip: snapLineEndpoint(shape.tail, pointer, pagePt, true) };
    case "rect":
    case "ellipse": {
      const a = toPt(shape.anchor, pagePt);
      const p = toPt(pointer, pagePt);
      const d = sub(p, a);
      const s = Math.sin(shape.angle);
      const cs = Math.cos(shape.angle);
      const projU = dot(d, [cs, s]);
      const projV = dot(d, [-s, cs]);
      const minEdge = shape.type === "rect" ? 8 : 10;
      let w = Math.max(minEdge, Math.abs(projU));
      let h = Math.max(minEdge, Math.abs(projV));
      const sx = projU >= 0 ? 1 : -1;
      const sy = projV >= 0 ? 1 : -1;
      const ratio = w / Math.max(1e-3, h);
      if (ratio >= 0.9 && ratio <= 1.11) {
        const sq = (w + h) * 0.5;
        w = sq;
        h = sq;
      }
      const center = fromPt(
        add(add(a, [cs * w * 0.5 * sx, s * w * 0.5 * sx]), [-s * h * 0.5 * sy, cs * h * 0.5 * sy]),
        pagePt,
      );
      return shape.type === "rect"
        ? { ...shape, center, halfWPt: w * 0.5, halfHPt: h * 0.5 }
        : { ...shape, center, rxPt: w * 0.5, ryPt: h * 0.5 };
    }
    case "polygon": {
      const c = toPt(shape.center, pagePt);
      const cur = sub(toPt(pointer, pagePt), c);
      const baseLen = Math.max(8, Math.hypot(shape.baseHandlePt[0], shape.baseHandlePt[1]));
      const curLen = Math.max(6, Math.hypot(cur[0], cur[1]));
      const k = Math.max(0.25, Math.min(4, curLen / baseLen));
      const deltaAng = Math.atan2(cur[1], cur[0]) - Math.atan2(shape.baseHandlePt[1], shape.baseHandlePt[0]);
      const s = Math.sin(deltaAng);
      const cs = Math.cos(deltaAng);
      const vertices = shape.baseVertices.map((bv) => {
        const rel = sub(toPt(bv, pagePt), c);
        return fromPt(add(c, [(rel[0] * cs - rel[1] * s) * k, (rel[0] * s + rel[1] * cs) * k]), pagePt);
      });
      return { ...shape, vertices };
    }
  }
}

function alignClosedContour(from: readonly NormPoint[], to: NormPoint[], pagePt: readonly [number, number]) {
  const n = from.length;
  if (n < 4 || to.length !== n) return;
  const m = n - 1;
  let bestCost = Infinity;
  let bestShift = 0;
  let bestRev = false;
  for (const rev of [false, true]) {
    for (let shift = 0; shift < m; shift += 2) {
      let cost = 0;
      for (let i = 0; i < m; i += 4) {
        const j = rev ? (m + shift - i) % m : (i + shift) % m;
        cost += distSqPt(toPt(from[i], pagePt), toPt(to[j], pagePt));
      }
      if (cost < bestCost) {
        bestCost = cost;
        bestShift = shift;
        bestRev = rev;
      }
    }
  }
  const old = to.slice();
  for (let i = 0; i < m; i++) {
    const j = bestRev ? (m + bestShift - i) % m : (i + bestShift) % m;
    to[i] = old[j];
  }
  to[m] = to[0];
}

export function morphedShapeStrokes(
  shape: RecognizedShape,
  fromPoints: readonly NormPoint[],
  t: number,
  pagePt: readonly [number, number],
): NormPoint[][] {
  if (t >= 0.999 || fromPoints.length < 2) return shapeToStrokes(shape, pagePt);
  const from = fromPoints.length === MORPH_SAMPLES ? fromPoints : resampleNorm(fromPoints, MORPH_SAMPLES, pagePt);
  if (shape.type === "arrow") {
    const targetShaft = resampleNorm([shape.tail, shape.tip], MORPH_SAMPLES, pagePt);
    const shaft = from.map((p, i) => lerpPt(p, targetShaft[i], t));
    const [bl, br] = arrowBarbs(shape.tail, shape.tip, pagePt);
    const headT = Math.max(0, Math.min(1, (t - 0.18) / 0.82));
    const out: NormPoint[][] = [shaft];
    if (headT > 0.02) {
      out.push([shape.tip, lerpPt(shape.tip, bl, headT)]);
      out.push([shape.tip, lerpPt(shape.tip, br, headT)]);
    }
    return out;
  }
  const contour = shapeToStrokes(shape, pagePt)[0];
  if (!contour || contour.length < 2) return [];
  const to = resampleNorm(contour, MORPH_SAMPLES, pagePt);
  if (shape.type !== "line") {
    alignClosedContour(from, to, pagePt);
  } else {
    const dFwd = distSqPt(toPt(from[0], pagePt), toPt(to[0], pagePt)) +
      distSqPt(toPt(from[from.length - 1], pagePt), toPt(to[to.length - 1], pagePt));
    const dRev = distSqPt(toPt(from[0], pagePt), toPt(to[to.length - 1], pagePt)) +
      distSqPt(toPt(from[from.length - 1], pagePt), toPt(to[0], pagePt));
    if (dRev < dFwd) to.reverse();
  }
  return [from.map((p, i) => lerpPt(p, to[i], t))];
}

function recognizeLine(pts: readonly Pt[], totalLen: number, pagePt: readonly [number, number], allow45: boolean): RecognizedShape | undefined {
  const a = pts[0];
  const b = pts[pts.length - 1];
  const chord = dist(a, b);
  if (chord < 14 || totalLen > chord * 1.18) return undefined;
  let maxDev = 0;
  let sumDev = 0;
  for (const p of pts) {
    const d = pointSegDist(p, a, b);
    if (d > maxDev) maxDev = d;
    sumDev += d;
  }
  const meanDev = sumDev / pts.length;
  if (maxDev > Math.max(7, chord * 0.085) || meanDev > Math.max(3.5, chord * 0.04)) return undefined;
  const start = fromPt(a, pagePt);
  const end = snapLineEndpoint(start, fromPt(b, pagePt), pagePt, allow45);
  return { type: "line", start, end, allow45Snap: allow45 };
}

function recognizeArrow(pts: readonly Pt[], totalLen: number, pagePt: readonly [number, number]): RecognizedShape | undefined {
  if (pts.length < 5 || totalLen < 28) return undefined;
  const start = pts[0];
  // Find furthest point from start as candidate tip for single-stroke arrows.
  let tipIdx = 0;
  let maxD = 0;
  for (let i = 1; i < pts.length; i++) {
    const d = dist(start, pts[i]);
    if (d > maxD) {
      maxD = d;
      tipIdx = i;
    }
  }
  if (maxD < 24 || tipIdx < 2 || tipIdx >= pts.length - 2) return undefined;
  const tip = pts[tipIdx];
  const shaft = pts.slice(0, tipIdx + 1);
  const tailPart = pts.slice(tipIdx);
  const shaftLen = arcLength(shaft);
  const barbLen = arcLength(tailPart);
  if (shaftLen > maxD * 1.22 || barbLen < 8 || barbLen > shaftLen * 0.55) return undefined;
  for (const p of shaft) {
    if (pointSegDist(p, start, tip) > Math.max(8, maxD * 0.1)) return undefined;
  }
  const last = tailPart[tailPart.length - 1];
  const backVec = sub(start, tip);
  const barbVec = sub(last, tip);
  const bLen = Math.hypot(barbVec[0], barbVec[1]);
  if (bLen < 6) return undefined;
  const cosAng = dot(backVec, barbVec) / Math.max(1e-5, maxD * bLen);
  if (cosAng < 0.25 || cosAng > 0.98) return undefined;
  const tailNorm = fromPt(start, pagePt);
  const tipNorm = snapLineEndpoint(tailNorm, fromPt(tip, pagePt), pagePt, true);
  return { type: "arrow", tail: tailNorm, tip: tipNorm };
}

function fitEllipseOrCircle(pts: readonly Pt[], pagePt: readonly [number, number]): RecognizedShape | undefined {
  const resampled = resamplePolyline(pts, 48);
  let cx = 0, cy = 0;
  for (const p of resampled) { cx += p[0]; cy += p[1]; }
  cx /= resampled.length;
  cy /= resampled.length;
  const center: Pt = [cx, cy];
  const revs = windingRevolutions(resampled, center);
  if (revs < 0.72 || revs > 1.38) return undefined;

  let cxx = 0, cyy = 0, cxy = 0;
  for (const p of resampled) {
    const dx = p[0] - cx, dy = p[1] - cy;
    cxx += dx * dx; cyy += dy * dy; cxy += dx * dy;
  }
  cxx /= resampled.length; cyy /= resampled.length; cxy /= resampled.length;
  let angle = 0.5 * Math.atan2(2 * cxy, cxx - cyy);
  const diff = cxx - cyy;
  const root = Math.hypot(diff, 2 * cxy);
  const l1 = Math.max(1, 0.5 * (cxx + cyy + root));
  const l2 = Math.max(1, 0.5 * (cxx + cyy - root));
  let rx = Math.sqrt(2 * l1);
  let ry = Math.sqrt(2 * l2);
  if (rx < 9 || ry < 9) return undefined;

  // Measure normalized radial fit error.
  const s = Math.sin(angle), cs = Math.cos(angle);
  let errSum = 0;
  for (const p of resampled) {
    const dx = p[0] - cx, dy = p[1] - cy;
    const lx = (dx * cs + dy * s) / rx;
    const ly = (-dx * s + dy * cs) / ry;
    errSum += Math.abs(Math.hypot(lx, ly) - 1);
  }
  const meanErr = errSum / resampled.length;
  if (meanErr > 0.16) return undefined;

  // Snap nearly circular shapes to exact circle, and nearly axis-aligned ellipses to 0°.
  const ratio = rx / ry;
  if (ratio >= 0.84 && ratio <= 1.19) {
    const r = (rx + ry) * 0.5;
    rx = r; ry = r; angle = 0;
  } else {
    const deg = ((angle * 180) / Math.PI + 180) % 180;
    if (deg < 10 || deg > 170) angle = 0;
    else if (Math.abs(deg - 90) < 10) {
      angle = 0;
      const tmp = rx; rx = ry; ry = tmp;
    }
  }
  const s2 = Math.sin(angle), cs2 = Math.cos(angle);
  const anchorPt: Pt = [cx - cs2 * rx + s2 * ry, cy - s2 * rx - cs2 * ry];
  return {
    type: "ellipse",
    center: fromPt(center, pagePt),
    rxPt: rx,
    ryPt: ry,
    angle,
    anchor: fromPt(anchorPt, pagePt),
  };
}

function fitClosedPolygon(pts: readonly Pt[], pagePt: readonly [number, number]): RecognizedShape | undefined {
  const [x0, y0, x1, y1] = bounds(pts);
  const diag = Math.hypot(x1 - x0, y1 - y0);
  if (diag < 20) return undefined;

  // Simplify in normalized coords via RDP, searching a gentle tolerance band for 3..=6 corners.
  const normPts = pts.map((p) => fromPt(p, pagePt));
  const areaRef = Math.abs(signedArea(pts));
  if (areaRef < diag * diag * 0.08) return undefined;

  const pageDiag = Math.hypot(pagePt[0], pagePt[1]);
  const baseEps = Math.max(4, diag * 0.055) / Math.max(1, pageDiag);
  let verts: Pt[] = [];
  for (const mult of [0.85, 1.0, 1.25, 1.55]) {
    const simp = simplifyRdp(normPts, baseEps * mult).map((p) => toPt(p, pagePt));
    if (simp.length >= 4 && dist(simp[0], simp[simp.length - 1]) < diag * 0.28) {
      simp.pop();
    }
    if (simp.length >= 3 && simp.length <= 6) {
      verts = simp;
      break;
    }
  }
  if (verts.length < 3 || verts.length > 6) return undefined;

  // Check polygon fit against raw samples.
  let maxErr = 0;
  let sumErr = 0;
  for (const p of pts) {
    let best = Infinity;
    for (let i = 0; i < verts.length; i++) {
      const d = pointSegDist(p, verts[i], verts[(i + 1) % verts.length]);
      if (d < best) best = d;
    }
    if (best > maxErr) maxErr = best;
    sumErr += best;
  }
  const meanErr = sumErr / pts.length;
  if (maxErr > Math.max(12, diag * 0.14) || meanErr > Math.max(5.5, diag * 0.065)) return undefined;

  // Upgrade axis-aligned/orthogonal 4-vertex quads into crisp Rect/Square.
  if (verts.length === 4) {
    let rightAngles = 0;
    for (let i = 0; i < 4; i++) {
      const prev = verts[(i + 3) % 4];
      const cur = verts[i];
      const next = verts[(i + 1) % 4];
      const u = sub(prev, cur);
      const v = sub(next, cur);
      const lu = Math.hypot(u[0], u[1]);
      const lv = Math.hypot(v[0], v[1]);
      if (lu < 6 || lv < 6) { rightAngles = 0; break; }
      const cos = Math.abs(dot(u, v) / (lu * lv));
      if (cos < 0.34) rightAngles++;
    }
    if (rightAngles >= 3) {
      // Check if nearly axis-aligned; otherwise keep oriented rect angle from longest edge.
      let cx = 0, cy = 0;
      for (const v of verts) { cx += v[0]; cy += v[1]; }
      cx /= 4; cy /= 4;
      let edgeAngle = Math.atan2(verts[1][1] - verts[0][1], verts[1][0] - verts[0][0]);
      const snapped = snapAngleStep(edgeAngle, Math.PI * 0.5, (14 * Math.PI) / 180);
      edgeAngle = snapped === 0 || Math.abs(snapped - Math.PI) < 0.01 || Math.abs(snapped + Math.PI) < 0.01 ? 0 : snapped;
      if (Math.abs(Math.abs(edgeAngle) - Math.PI * 0.5) < 0.01) edgeAngle = 0;
      const s = Math.sin(edgeAngle), cs = Math.cos(edgeAngle);
      let lx0 = Infinity, lx1 = -Infinity, ly0 = Infinity, ly1 = -Infinity;
      for (const p of pts) {
        const dx = p[0] - cx, dy = p[1] - cy;
        const lx = dx * cs + dy * s;
        const ly = -dx * s + dy * cs;
        if (lx < lx0) lx0 = lx;
        if (lx > lx1) lx1 = lx;
        if (ly < ly0) ly0 = ly;
        if (ly > ly1) ly1 = ly;
      }
      let w = lx1 - lx0;
      let h = ly1 - ly0;
      const ratio = w / Math.max(1e-3, h);
      if (ratio >= 0.88 && ratio <= 1.14) {
        const sq = (w + h) * 0.5;
        w = sq; h = sq;
      }
      const midLx = (lx0 + lx1) * 0.5;
      const midLy = (ly0 + ly1) * 0.5;
      const centerPt: Pt = [cx + midLx * cs - midLy * s, cy + midLx * s + midLy * cs];
      const anchorPt: Pt = [centerPt[0] - cs * w * 0.5 + s * h * 0.5, centerPt[1] - s * w * 0.5 - cs * h * 0.5];
      return {
        type: "rect",
        center: fromPt(centerPt, pagePt),
        halfWPt: w * 0.5,
        halfHPt: h * 0.5,
        angle: edgeAngle,
        anchor: fromPt(anchorPt, pagePt),
      };
    }
  }

  // Generic crisp closed polygon (triangle, diamond, pentagon, hexagon).
  let cx = 0, cy = 0;
  for (const v of verts) { cx += v[0]; cy += v[1]; }
  cx /= verts.length; cy /= verts.length;
  const centerPt: Pt = [cx, cy];
  const baseNorm = verts.map((v) => fromPt(v, pagePt));
  const lastPt = pts[pts.length - 1];
  return {
    type: "polygon",
    vertices: baseNorm.map((v) => ({ ...v })),
    center: fromPt(centerPt, pagePt),
    baseVertices: baseNorm,
    baseHandlePt: sub(lastPt, centerPt),
  };
}

/** Recognize a pen stroke into a crisp geometric shape, or undefined for handwriting/scribbles. */
export function recognizeShape(
  points: readonly NormPoint[],
  pagePt: readonly [number, number],
): RecognizedShape | undefined {
  if (points.length < 2) return undefined;
  const pts = points.map((p) => toPt(p, pagePt));
  const totalLen = arcLength(pts);
  if (totalLen < MIN_SHAPE_LEN_PT) return undefined;
  const [x0, y0, x1, y1] = bounds(pts);
  const diag = Math.hypot(x1 - x0, y1 - y0);
  if (diag < 14) return undefined;
  const gap = dist(pts[0], pts[pts.length - 1]);
  const closed = totalLen >= 48 && diag >= 18 && gap <= Math.min(diag * 0.42, Math.max(18, totalLen * 0.22));
  if (closed) {
    // Prefer sharp polygons when the contour fits well, otherwise smooth ellipses/circles.
    return fitClosedPolygon(pts, pagePt) ?? fitEllipseOrCircle(pts, pagePt);
  }
  return recognizeArrow(pts, totalLen, pagePt) ?? recognizeLine(pts, totalLen, pagePt, true);
}

/** Recognize a highlighter hold into a straight snapped horizontal/vertical line. */
export function recognizeHighlighterLine(
  points: readonly NormPoint[],
  pagePt: readonly [number, number],
): RecognizedShape | undefined {
  if (points.length < 2) return undefined;
  const start = points[0];
  const end = points[points.length - 1];
  if (dist(toPt(start, pagePt), toPt(end, pagePt)) < 10) return undefined;
  return {
    type: "line",
    start,
    end: snapLineEndpoint(start, end, pagePt, false),
    allow45Snap: false,
  };
}

/**
 * Snap a freehand highlighter stroke to overlapping selectable text rects
 * when the stroke passes cleanly across text lines.
 */
export function snapHighlighterToText(
  points: readonly NormPoint[],
  textRects: readonly PdfRect[],
  pagePt: readonly [number, number],
): PdfRect[] | undefined {
  if (points.length < 2 || !textRects.length) return undefined;
  const pts = points.map((p) => toPt(p, pagePt));
  const [bx0, by0, bx1, by1] = bounds(pts);
  const pad = 6;
  const hits: PdfRect[] = [];
  for (const r of textRects) {
    const rx0 = r.x * pagePt[0];
    const ry0 = r.y * pagePt[1];
    const rx1 = (r.x + r.w) * pagePt[0];
    const ry1 = (r.y + r.h) * pagePt[1];
    if (rx1 < bx0 - pad || rx0 > bx1 + pad || ry1 < by0 - pad || ry0 > by1 + pad) continue;
    // Check that the stroke actually crosses this line vertically near its midline.
    const midY = (ry0 + ry1) * 0.5;
    const lineH = Math.max(4, ry1 - ry0);
    const touches = pts.some(([x, y]) => x >= rx0 - pad && x <= rx1 + pad && Math.abs(y - midY) <= lineH * 0.72);
    if (touches) hits.push(r);
  }
  if (!hits.length) return undefined;
  const merged = mergeLineRects(hits);
  return merged.length ? merged : undefined;
}
