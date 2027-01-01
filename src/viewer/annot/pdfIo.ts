/**
 * Standards-compliant PDF annotation import (from PDF.js), canvas rendering
 * (for Print), and export/persistence (via pdf-lib with /QuadPoints, /InkList,
 * /ExtGState Multiply blend, and /AP /N appearance Form XObjects).
 */

import {
  PDFArray,
  PDFDict,
  PDFDocument,
  PDFName,
  PDFNumber,
  PDFRef,
  PDFString,
  PDFHexString,
} from "pdf-lib";
import type { PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { isSharpPolyline } from "./shape.ts";
import {
  HIGHLIGHT_OPACITY,
  clampPoint,
  clampRect,
  colorToRgba,
  computeBbox,
  formatPdfDate,
  isHighlighterLayer,
  normToDisplay,
  rectToDisplay,
  type Annotation,
  type AnnotKind,
  type MarkupKind,
  type NormPoint,
  type PdfRect,
} from "./types.ts";

type PageViewport = ReturnType<PDFPageProxy["getViewport"]>;

function toRgbTuple(raw: unknown, fallback: readonly [number, number, number]): readonly [number, number, number] {
  if (raw && (Array.isArray(raw) || ArrayBuffer.isView(raw)) && "length" in raw) {
    const arr = raw as ArrayLike<number>;
    if (arr.length >= 3) {
      const r = Number(arr[0]);
      const g = Number(arr[1]);
      const b = Number(arr[2]);
      if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(b)) {
        // PDF.js sometimes returns 0..255 Uint8ClampedArray for `color`.
        const maxVal = Math.max(r, g, b);
        const scale = maxVal > 1.001 ? 1 : 255;
        return [
          Math.max(0, Math.min(255, Math.round(r * scale))),
          Math.max(0, Math.min(255, Math.round(g * scale))),
          Math.max(0, Math.min(255, Math.round(b * scale))),
        ];
      }
    }
  }
  return fallback;
}

function pdfQuadToNormRect(quad: ArrayLike<number>, view: PageViewport): PdfRect | undefined {
  if (quad.length < 8) return undefined;
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (let i = 0; i < 8; i += 2) {
    const px = Number(quad[i]);
    const py = Number(quad[i + 1]);
    if (!Number.isFinite(px) || !Number.isFinite(py)) return undefined;
    const [vx, vy] = view.convertToViewportPoint(px, py);
    const nx = vx / Math.max(1, view.width);
    const ny = vy / Math.max(1, view.height);
    if (nx < x0) x0 = nx;
    if (ny < y0) y0 = ny;
    if (nx > x1) x1 = nx;
    if (ny > y1) y1 = ny;
  }
  const r = clampRect(x0, y0, x1, y1);
  return r.w > 0 || r.h > 0 ? r : undefined;
}

function pdfRectToNormRect(rect: ArrayLike<number>, view: PageViewport): PdfRect | undefined {
  if (rect.length < 4) return undefined;
  const [x1, y1] = view.convertToViewportPoint(Number(rect[0]), Number(rect[1]));
  const [x2, y2] = view.convertToViewportPoint(Number(rect[2]), Number(rect[3]));
  const r = clampRect(
    x1 / Math.max(1, view.width),
    y1 / Math.max(1, view.height),
    x2 / Math.max(1, view.width),
    y2 / Math.max(1, view.height),
  );
  return r.w > 0 || r.h > 0 ? r : undefined;
}

/** Extract existing Highlight/Underline/StrikeOut/Ink annotations via PDF.js. */
export async function extractAnnotationsFromPdfJs(
  page: PDFPageProxy,
  view: PageViewport,
  allocId: () => number,
): Promise<Annotation[]> {
  const raw = await page.getAnnotations({ intent: "display" });
  const uprightPt: readonly [number, number] = [view.width, view.height];
  const out: Annotation[] = [];

  for (const a of raw as Record<string, unknown>[]) {
    const subtype = String(a.subtype ?? "");
    if (subtype !== "Highlight" && subtype !== "Underline" && subtype !== "StrikeOut" && subtype !== "Ink") {
      continue;
    }
    const id = allocId();
    const nm = typeof a.id === "string" ? a.id : `loaded-${id}`;
    const opacity = typeof a.opacity === "number" && Number.isFinite(a.opacity)
      ? Math.max(0.05, Math.min(1, a.opacity))
      : subtype === "Highlight" ? HIGHLIGHT_OPACITY : 1;
    const defaultRgb: readonly [number, number, number] =
      subtype === "Highlight" ? [255, 235, 59] : subtype === "Ink" ? [26, 115, 232] : [217, 48, 37];
    const color = toRgbTuple(a.color, defaultRgb);

    let kind: AnnotKind | undefined;
    if (subtype === "Ink") {
      const inkLists = a.inkLists as ArrayLike<ArrayLike<number>> | undefined;
      const strokes: NormPoint[][] = [];
      if (inkLists && inkLists.length > 0) {
        for (let i = 0; i < inkLists.length; i++) {
          const list = inkLists[i];
          if (!list || list.length < 2) continue;
          const pts: NormPoint[] = [];
          for (let j = 0; j + 1 < list.length; j += 2) {
            const rawItem = list[j] as unknown;
            if (rawItem && typeof rawItem === "object" && "x" in (rawItem as Record<string, unknown>)) {
              // PDF.js v4+ may return { x, y } point objects in inkLists.
              const listObj = list as unknown as { x: number; y: number }[];
              for (const pt of listObj) {
                const [vx, vy] = view.convertToViewportPoint(pt.x, pt.y);
                pts.push(clampPoint(vx / Math.max(1, view.width), vy / Math.max(1, view.height)));
              }
              break;
            }
            const [vx, vy] = view.convertToViewportPoint(Number(list[j]), Number(list[j + 1]));
            pts.push(clampPoint(vx / Math.max(1, view.width), vy / Math.max(1, view.height)));
          }
          if (pts.length > 0) strokes.push(pts);
        }
      }
      if (!strokes.length) continue;
      const borderStyle = a.borderStyle as { width?: number } | undefined;
      const widthPt = typeof borderStyle?.width === "number" && borderStyle.width > 0 ? borderStyle.width : 2.5;
      const subject = String(a.subject ?? "").toLowerCase();
      const highlighter = subject.includes("highlight") || (opacity < 0.85 && widthPt >= 8);
      kind = { type: "ink", highlighter, widthPt, strokes };
    } else {
      const rects: PdfRect[] = [];
      const quads = a.quadPoints as ArrayLike<number> | ArrayLike<ArrayLike<{ x: number; y: number }>> | undefined;
      if (quads && quads.length >= 8 && typeof quads[0] === "number") {
        const flat = quads as ArrayLike<number>;
        for (let i = 0; i + 7 < flat.length; i += 8) {
          const r = pdfQuadToNormRect(
            [flat[i], flat[i + 1], flat[i + 2], flat[i + 3], flat[i + 4], flat[i + 5], flat[i + 6], flat[i + 7]],
            view,
          );
          if (r) rects.push(r);
        }
      } else if (quads && quads.length > 0 && typeof quads[0] === "object") {
        for (let i = 0; i < quads.length; i++) {
          const q = quads[i] as ArrayLike<{ x: number; y: number }>;
          if (!q || q.length < 4) continue;
          const flat: number[] = [];
          for (let j = 0; j < 4; j++) flat.push(q[j].x, q[j].y);
          const r = pdfQuadToNormRect(flat, view);
          if (r) rects.push(r);
        }
      } else if (a.rect && Array.isArray(a.rect)) {
        const r = pdfRectToNormRect(a.rect, view);
        if (r) rects.push(r);
      }
      if (!rects.length) continue;
      kind = { type: "markup", kind: subtype as MarkupKind, rects };
    }

    const contentsObj = a.contentsObj as { str?: string } | undefined;
    const titleObj = a.titleObj as { str?: string } | undefined;
    out.push({
      id,
      nm,
      sourceId: typeof a.id === "string" ? a.id : undefined,
      inBaseRaster: true,
      color,
      opacity,
      kind,
      contents: contentsObj?.str || undefined,
      author: titleObj?.str || undefined,
      modified: typeof a.modificationDate === "string" ? a.modificationDate : undefined,
      bbox: computeBbox(kind, uprightPt),
    });
  }

  return out;
}

/** Paint a smooth round-capped polyline path onto a Canvas 2D context. */
export function traceStrokePath(
  ctx: CanvasRenderingContext2D,
  points: readonly NormPoint[],
  width: number,
  height: number,
  uiRot: number,
  uprightPagePt: readonly [number, number],
) {
  if (points.length === 0) return;
  const pts = points.map((p) => {
    const dp = normToDisplay(p, uiRot);
    return { x: dp.x * width, y: dp.y * height };
  });
  ctx.beginPath();
  if (pts.length === 1) {
    ctx.moveTo(pts[0].x, pts[0].y);
    ctx.lineTo(pts[0].x + 0.01, pts[0].y);
    return;
  }
  if (pts.length === 2 || isSharpPolyline(points, uprightPagePt)) {
    ctx.moveTo(pts[0].x, pts[0].y);
    for (let i = 1; i < pts.length; i++) ctx.lineTo(pts[i].x, pts[i].y);
    return;
  }
  ctx.moveTo(pts[0].x, pts[0].y);
  for (let i = 1; i < pts.length - 1; i++) {
    const midX = (pts[i].x + pts[i + 1].x) * 0.5;
    const midY = (pts[i].y + pts[i + 1].y) * 0.5;
    ctx.quadraticCurveTo(pts[i].x, pts[i].y, midX, midY);
  }
  const last = pts[pts.length - 1];
  ctx.lineTo(last.x, last.y);
}

/** Composite annotations onto a 2D canvas (used for printing with annotations). */
export function renderAnnotationsToCanvas(
  ctx: CanvasRenderingContext2D,
  annots: readonly Annotation[],
  width: number,
  height: number,
  uiRot: number,
  uprightPagePt: readonly [number, number],
) {
  if (!annots.length) return;
  const scale = uiRot % 2 === 1 ? width / Math.max(1, uprightPagePt[1]) : width / Math.max(1, uprightPagePt[0]);
  const sorted = [
    ...annots.filter(isHighlighterLayer),
    ...annots.filter((a) => !isHighlighterLayer(a)),
  ];

  for (const a of sorted) {
    ctx.save();
    if (a.kind.type === "markup") {
      if (a.kind.kind === "Highlight") {
        ctx.globalCompositeOperation = "multiply";
        ctx.fillStyle = colorToRgba(a.color, a.opacity);
        for (const r of a.kind.rects) {
          const dr = rectToDisplay(r, uiRot);
          ctx.fillRect(dr.x * width, dr.y * height, dr.w * width, dr.h * height);
        }
      } else {
        ctx.strokeStyle = colorToRgba(a.color, a.opacity);
        ctx.lineCap = "round";
        for (const r of a.kind.rects) {
          const dr = rectToDisplay(r, uiRot);
          const x = dr.x * width;
          const y = dr.y * height;
          const w = dr.w * width;
          const h = dr.h * height;
          const thickness = Math.max(1.2, Math.min(3.5, Math.min(w, h) * 0.1));
          ctx.lineWidth = thickness;
          ctx.beginPath();
          if (a.kind.kind === "Underline") {
            const ly = y + h - thickness * 0.5;
            ctx.moveTo(x, ly);
            ctx.lineTo(x + w, ly);
          } else {
            const ly = y + h * 0.52;
            ctx.moveTo(x, ly);
            ctx.lineTo(x + w, ly);
          }
          ctx.stroke();
        }
      }
    } else {
      ctx.lineCap = "round";
      ctx.lineJoin = "round";
      ctx.lineWidth = Math.max(1, a.kind.widthPt * scale);
      if (a.kind.highlighter) {
        ctx.globalCompositeOperation = "multiply";
        // Draw each highlighter annotation as a single path so overlapping bends don't double-darken.
        ctx.strokeStyle = colorToRgba(a.color, a.opacity);
        for (const s of a.kind.strokes) {
          traceStrokePath(ctx, s, width, height, uiRot, uprightPagePt);
          ctx.stroke();
        }
      } else {
        ctx.strokeStyle = colorToRgba(a.color, a.opacity);
        for (const s of a.kind.strokes) {
          traceStrokePath(ctx, s, width, height, uiRot, uprightPagePt);
          ctx.stroke();
        }
      }
    }
    ctx.restore();
  }
}

interface PdfPageBox {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  rotate: number;
}

function getPageBox(page: ReturnType<PDFDocument["getPages"]>[number]): PdfPageBox {
  const crop = page.getCropBox();
  const box = crop && crop.width > 1 && crop.height > 1 ? crop : page.getMediaBox();
  const rot = ((page.getRotation().angle % 360) + 360) % 360;
  return {
    x0: box.x,
    y0: box.y,
    x1: box.x + box.width,
    y1: box.y + box.height,
    rotate: Math.floor(rot / 90) * 90,
  };
}

function normToPdf(box: PdfPageBox, p: NormPoint): [number, number] {
  const w = Math.max(1, box.x1 - box.x0);
  const h = Math.max(1, box.y1 - box.y0);
  switch (box.rotate) {
    case 90: return [box.x0 + p.y * w, box.y0 + p.x * h];
    case 180: return [box.x1 - p.x * w, box.y0 + p.y * h];
    case 270: return [box.x1 - p.y * w, box.y1 - p.x * h];
    default: return [box.x0 + p.x * w, box.y1 - p.y * h];
  }
}

function uprightSize(box: PdfPageBox): [number, number] {
  const w = Math.max(1, box.x1 - box.x0);
  const h = Math.max(1, box.y1 - box.y0);
  return box.rotate === 90 || box.rotate === 270 ? [h, w] : [w, h];
}

function f(n: number): string {
  return (Math.round(n * 100) / 100).toString();
}

function decodePdfNameOrString(obj: unknown): string | undefined {
  if (obj instanceof PDFString || obj instanceof PDFHexString) return obj.decodeText();
  return undefined;
}

function rectsOverlapClose(a: readonly [number, number, number, number], b: readonly [number, number, number, number]): boolean {
  return Math.abs(a[0] - b[0]) < 3 && Math.abs(a[1] - b[1]) < 3 && Math.abs(a[2] - b[2]) < 3 && Math.abs(a[3] - b[3]) < 3;
}

function readPdfRect(doc: PDFDocument, dict: PDFDict): [number, number, number, number] | undefined {
  const raw = dict.lookup(PDFName.of("Rect"));
  if (!(raw instanceof PDFArray) || raw.size() < 4) return undefined;
  const n = (i: number) => {
    const v = doc.context.lookup(raw.get(i));
    return v instanceof PDFNumber ? v.asNumber() : NaN;
  };
  const r: [number, number, number, number] = [n(0), n(1), n(2), n(3)];
  return r.every(Number.isFinite) ? [Math.min(r[0], r[2]), Math.min(r[1], r[3]), Math.max(r[0], r[2]), Math.max(r[1], r[3])] : undefined;
}

function annotToPdfRect(box: PdfPageBox, a: Annotation): [number, number, number, number] {
  const pts: [number, number][] = [];
  if (a.kind.type === "markup") {
    for (const r of a.kind.rects) {
      pts.push(
        normToPdf(box, { x: r.x, y: r.y }),
        normToPdf(box, { x: r.x + r.w, y: r.y }),
        normToPdf(box, { x: r.x, y: r.y + r.h }),
        normToPdf(box, { x: r.x + r.w, y: r.y + r.h }),
      );
    }
  } else {
    for (const s of a.kind.strokes) {
      for (const p of s) pts.push(normToPdf(box, p));
    }
  }
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (const [x, y] of pts) {
    if (x < x0) x0 = x;
    if (y < y0) y0 = y;
    if (x > x1) x1 = x;
    if (y > y1) y1 = y;
  }
  const pad = a.kind.type === "ink" ? a.kind.widthPt * 0.5 + 1 : 2;
  if (!Number.isFinite(x0)) return [0, 0, 1, 1];
  return [x0 - pad, y0 - pad, x1 + pad, y1 + pad];
}

function buildAppearanceStream(
  doc: PDFDocument,
  box: PdfPageBox,
  a: Annotation,
  bbox: [number, number, number, number],
  pdfRgb: readonly [number, number, number],
): PDFRef {
  const [x0, y0, x1, y1] = bbox;
  const local = (ux: number, uy: number) => `${f(ux - x0)} ${f(uy - y0)}`;
  const [r, g, b] = pdfRgb.map((v) => (Math.round(v * 1000) / 1000).toString());
  const useMultiply = isHighlighterLayer(a);
  const ca = Math.round(Math.max(0.05, Math.min(1, a.opacity)) * 1000) / 1000;

  let cmd = "q\n/GS0 gs\n";
  if (a.kind.type === "markup") {
    if (a.kind.kind === "Highlight") {
      cmd += `${r} ${g} ${b} rg\n`;
      for (const rect of a.kind.rects) {
        const tl = normToPdf(box, { x: rect.x, y: rect.y });
        const tr = normToPdf(box, { x: rect.x + rect.w, y: rect.y });
        const bl = normToPdf(box, { x: rect.x, y: rect.y + rect.h });
        const br = normToPdf(box, { x: rect.x + rect.w, y: rect.y + rect.h });
        cmd += `${local(bl[0], bl[1])} m ${local(br[0], br[1])} l ${local(tr[0], tr[1])} l ${local(tl[0], tl[1])} l h f\n`;
      }
    } else {
      const up = uprightSize(box);
      const t = a.kind.kind === "Underline" ? 0.92 : 0.48;
      const lw = Math.max(0.9, Math.min(2.4, (a.kind.rects[0]?.h ?? 0.015) * up[1] * 0.09));
      cmd += `${r} ${g} ${b} RG\n${f(lw)} w\n1 J\n`;
      for (const rect of a.kind.rects) {
        const p0 = normToPdf(box, { x: rect.x, y: rect.y + rect.h * t });
        const p1 = normToPdf(box, { x: rect.x + rect.w, y: rect.y + rect.h * t });
        cmd += `${local(p0[0], p0[1])} m ${local(p1[0], p1[1])} l S\n`;
      }
    }
  } else {
    cmd += `${r} ${g} ${b} RG\n${f(a.kind.widthPt)} w\n1 J\n1 j\n`;
    const up = uprightSize(box);
    for (const stroke of a.kind.strokes) {
      if (!stroke.length) continue;
      if (stroke.length === 1) {
        const p = normToPdf(box, stroke[0]);
        cmd += `${local(p[0], p[1])} m ${local(p[0] + 0.01, p[1])} l S\n`;
        continue;
      }
      const pdfPts = stroke.map((p) => normToPdf(box, p));
      cmd += `${local(pdfPts[0][0], pdfPts[0][1])} m\n`;
      if (stroke.length === 2 || isSharpPolyline(stroke, up)) {
        for (let i = 1; i < pdfPts.length; i++) {
          cmd += `${local(pdfPts[i][0], pdfPts[i][1])} l\n`;
        }
      } else {
        // Quadratic midpoint spline -> cubic Bezier segments for smooth PDF viewers.
        let prev = pdfPts[0];
        for (let i = 1; i < pdfPts.length - 1; i++) {
          const cur = pdfPts[i];
          const mid: [number, number] = [(cur[0] + pdfPts[i + 1][0]) * 0.5, (cur[1] + pdfPts[i + 1][1]) * 0.5];
          const c1: [number, number] = [prev[0] + (2 / 3) * (cur[0] - prev[0]), prev[1] + (2 / 3) * (cur[1] - prev[1])];
          const c2: [number, number] = [mid[0] + (2 / 3) * (cur[0] - mid[0]), mid[1] + (2 / 3) * (cur[1] - mid[1])];
          cmd += `${local(c1[0], c1[1])} ${local(c2[0], c2[1])} ${local(mid[0], mid[1])} c\n`;
          prev = mid;
        }
        const last = pdfPts[pdfPts.length - 1];
        cmd += `${local(last[0], last[1])} l\n`;
      }
      cmd += "S\n";
    }
  }
  cmd += "Q\n";

  const gs = doc.context.obj({
    Type: "ExtGState",
    ca,
    CA: ca,
    BM: useMultiply ? "Multiply" : "Normal",
  });
  const resources = doc.context.obj({ ExtGState: { GS0: gs } });
  const stream = doc.context.stream(cmd, {
    Type: "XObject",
    Subtype: "Form",
    FormType: 1,
    BBox: [0, 0, Math.max(1, x1 - x0), Math.max(1, y1 - y0)],
    Resources: resources,
  });
  return doc.context.register(stream);
}

export interface SaveAnnotationsOptions {
  /** Deleted original annotations keyed by 1-based page number. */
  deleted?: Map<number, { nm: string; bboxPdf?: [number, number, number, number] }[]>;
}

function encodePdfText(s: string): PDFString | PDFHexString {
  // Keep ASCII compact; encode Unicode as UTF-16BE hex string per ISO 32000-1 §7.9.2.2.
  for (let i = 0; i < s.length; i++) {
    if (s.charCodeAt(i) > 0x7f) return PDFHexString.fromText(s);
  }
  return PDFString.of(s);
}

/**
 * Save annotations into a PDF copy using pdf-lib, preserving existing untouched
 * annotations, removing erased/replaced ones, and embedding real /AP /N streams.
 */
export async function saveAnnotationsToPdf(
  bytes: Uint8Array,
  annotationsByPage: ReadonlyMap<number, readonly Annotation[]>,
  deletedByPage: ReadonlyMap<number, readonly Annotation[]> = new Map(),
): Promise<Uint8Array> {
  const doc = await PDFDocument.load(bytes, { updateMetadata: false });
  const pages = doc.getPages();
  const managedSubtypes = new Set(["Highlight", "Underline", "StrikeOut", "Ink"]);
  const nowStr = formatPdfDate();

  for (let i = 0; i < pages.length; i++) {
    const pageNum = i + 1;
    const page = pages[i];
    const box = getPageBox(page);
    const deleted = deletedByPage.get(pageNum) ?? [];
    const pageAnnots = annotationsByPage.get(pageNum) ?? [];
    const toAdd = pageAnnots.filter((a) => !a.inBaseRaster);
    if (!deleted.length && !toAdd.length) continue;

    // Collect existing /Annots array and strip removed/modified originals.
    const existingAnnots = page.node.lookup(PDFName.of("Annots"));
    const kept: PDFRef[] = [];
    const deletedNms = new Set(deleted.map((d) => d.nm));
    const deletedRects = deleted.map((d) => annotToPdfRect(box, d));

    if (existingAnnots instanceof PDFArray) {
      for (let j = 0; j < existingAnnots.size(); j++) {
        const entry = existingAnnots.get(j);
        const dict = doc.context.lookup(entry);
        if (!(dict instanceof PDFDict)) {
          if (entry instanceof PDFRef) kept.push(entry);
          continue;
        }
        const subtype = dict.get(PDFName.of("Subtype"))?.toString().replace(/^\//, "") ?? "";
        let drop = false;
        if (deleted.length && managedSubtypes.has(subtype)) {
          const nm = decodePdfNameOrString(dict.lookup(PDFName.of("NM")));
          if (nm && deletedNms.has(nm)) {
            drop = true;
          } else {
            const pdfRect = readPdfRect(doc, dict);
            if (pdfRect && deletedRects.some((dr) => rectsOverlapClose(pdfRect, dr))) {
              drop = true;
            }
          }
        }
        if (!drop && entry instanceof PDFRef) kept.push(entry);
      }
    }

    // Write each added or modified annotation as an ISO 32000-1 dictionary + /AP /N stream.
    for (const a of toAdd) {
      const pdfRgb: [number, number, number] = [a.color[0] / 255, a.color[1] / 255, a.color[2] / 255];
      const bbox = annotToPdfRect(box, a);
      const apRef = buildAppearanceStream(doc, box, a, bbox, pdfRgb);
      const subtype = a.kind.type === "markup" ? a.kind.kind : "Ink";
      const dict = doc.context.obj({
        Type: "Annot",
        Subtype: subtype,
        Rect: bbox,
        C: pdfRgb,
        CA: a.opacity,
        F: 4, // Print flag
        NM: encodePdfText(a.nm),
        M: encodePdfText(a.modified ?? nowStr),
        P: page.ref,
        AP: { N: apRef },
      });
      if (a.contents) dict.set(PDFName.of("Contents"), encodePdfText(a.contents));
      if (a.author) dict.set(PDFName.of("T"), encodePdfText(a.author));

      if (a.kind.type === "markup") {
        const quads: number[] = [];
        for (const r of a.kind.rects) {
          const tl = normToPdf(box, { x: r.x, y: r.y });
          const tr = normToPdf(box, { x: r.x + r.w, y: r.y });
          const bl = normToPdf(box, { x: r.x, y: r.y + r.h });
          const br = normToPdf(box, { x: r.x + r.w, y: r.y + r.h });
          quads.push(tl[0], tl[1], tr[0], tr[1], bl[0], bl[1], br[0], br[1]);
        }
        dict.set(PDFName.of("QuadPoints"), doc.context.obj(quads));
      } else {
        const inkList = a.kind.strokes.map((stroke) => {
          const flat: number[] = [];
          for (const p of stroke) {
            const [ux, uy] = normToPdf(box, p);
            flat.push(Math.round(ux * 100) / 100, Math.round(uy * 100) / 100);
          }
          return flat;
        });
        dict.set(PDFName.of("InkList"), doc.context.obj(inkList));
        dict.set(PDFName.of("BS"), doc.context.obj({ W: a.kind.widthPt, S: "S" }));
        if (a.kind.highlighter) dict.set(PDFName.of("Subj"), PDFString.of("Highlighter"));
      }

      const ref = doc.context.register(dict);
      kept.push(ref);
    }

    page.node.set(PDFName.of("Annots"), doc.context.obj(kept));
  }

  return doc.save();
}
