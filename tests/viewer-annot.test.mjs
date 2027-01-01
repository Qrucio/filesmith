import assert from "node:assert/strict";
import test from "node:test";
import { PDFDocument, PDFName, PDFArray, PDFDict, degrees } from "pdf-lib";
import {
  HIGHLIGHT_COLORS,
  HIGHLIGHT_OPACITY,
  PEN_COLORS,
  computeBbox,
  displayToNorm,
  hitTestAnnot,
  mergeLineRects,
  normToDisplay,
  pickAnnotationsAlongSegment,
  rectToDisplay,
  simplifyRdp,
} from "../src/viewer/annot/types.ts";
import {
  recognizeShape,
  shapeToStrokes,
  snapHighlighterToText,
} from "../src/viewer/annot/shape.ts";
import { saveAnnotationsToPdf } from "../src/viewer/annot/pdfIo.ts";

const LETTER = [612, 792];

test("rotation transforms round-trip cleanly across all 90° orientations", () => {
  const pt = { x: 0.23, y: 0.61 };
  for (let rot = 0; rot < 4; rot++) {
    const back = displayToNorm(normToDisplay(pt, rot), rot);
    assert.ok(Math.abs(back.x - pt.x) < 1e-6, `rot ${rot} x mismatch`);
    assert.ok(Math.abs(back.y - pt.y) < 1e-6, `rot ${rot} y mismatch`);
  }
  const r = rectToDisplay({ x: 0.1, y: 0.2, w: 0.3, h: 0.1 }, 1);
  assert.ok(Math.abs(r.x - 0.7) < 1e-6);
  assert.ok(Math.abs(r.y - 0.1) < 1e-6);
  assert.ok(Math.abs(r.w - 0.1) < 1e-6);
  assert.ok(Math.abs(r.h - 0.3) < 1e-6);
});

test("RDP simplifies collinear points and swept eraser catches crossed strokes", () => {
  const pts = Array.from({ length: 20 }, (_, i) => ({ x: 0.1 + i * 0.02, y: 0.5 }));
  const simp = simplifyRdp(pts, 0.001);
  assert.equal(simp.length, 2);

  const kind = { type: "ink", highlighter: false, widthPt: 3, strokes: [[{ x: 0.5, y: 0.2 }, { x: 0.5, y: 0.8 }]] };
  const annot = {
    id: 42,
    nm: "filesmith-42",
    inBaseRaster: false,
    color: PEN_COLORS[1].rgb,
    opacity: 1,
    kind,
    bbox: computeBbox(kind, LETTER),
  };
  assert.equal(hitTestAnnot(annot, { x: 0.5, y: 0.5 }, 7, LETTER), true);
  assert.equal(hitTestAnnot(annot, { x: 0.2, y: 0.5 }, 7, LETTER), false);
  const swept = pickAnnotationsAlongSegment([annot], { x: 0.3, y: 0.5 }, { x: 0.7, y: 0.5 }, 7, LETTER);
  assert.deepEqual(swept, [42]);
});

test("mergeLineRects merges adjacent words on the same line only", () => {
  const merged = mergeLineRects([
    { x: 0.1, y: 0.2, w: 0.1, h: 0.02 },
    { x: 0.203, y: 0.201, w: 0.12, h: 0.02 },
    { x: 0.1, y: 0.25, w: 0.1, h: 0.02 },
  ]);
  assert.equal(merged.length, 2);
  assert.ok(merged[0].w > 0.22);
});

test("shape recognizer detects lines, rectangles, circles, and highlighter text snap", () => {
  // Slightly wobbly horizontal line -> snaps flat.
  const line = Array.from({ length: 12 }, (_, i) => ({
    x: 0.15 + i * 0.04,
    y: 0.3 + Math.sin(i) * 0.002,
  }));
  const recLine = recognizeShape(line, LETTER);
  assert.equal(recLine?.type, "line");
  assert.ok(Math.abs(recLine.start.y - recLine.end.y) < 1e-4);

  // Hand-drawn circle -> ellipse/circle.
  const circle = Array.from({ length: 40 }, (_, i) => {
    const a = (i / 39) * Math.PI * 2;
    return { x: 0.5 + (60 * Math.cos(a)) / LETTER[0], y: 0.5 + (60 * Math.sin(a)) / LETTER[1] };
  });
  const recCircle = recognizeShape(circle, LETTER);
  assert.equal(recCircle?.type, "ellipse");
  assert.ok(Math.abs(recCircle.rxPt - recCircle.ryPt) < 1);
  assert.equal(shapeToStrokes(recCircle, LETTER)[0].length, 65);

  // Hand-drawn rectangle -> rect.
  const rectPts = [
    ...Array.from({ length: 8 }, (_, i) => ({ x: 0.2 + i * 0.03, y: 0.2 })),
    ...Array.from({ length: 8 }, (_, i) => ({ x: 0.41, y: 0.2 + i * 0.02 })),
    ...Array.from({ length: 8 }, (_, i) => ({ x: 0.41 - i * 0.03, y: 0.34 })),
    ...Array.from({ length: 8 }, (_, i) => ({ x: 0.2, y: 0.34 - i * 0.02 })),
  ];
  const recRect = recognizeShape(rectPts, LETTER);
  assert.equal(recRect?.type, "rect");

  // Highlighter text snap.
  const textRects = [
    { x: 0.1, y: 0.4, w: 0.3, h: 0.02 },
    { x: 0.1, y: 0.6, w: 0.3, h: 0.02 },
  ];
  const snapped = snapHighlighterToText([{ x: 0.12, y: 0.41 }, { x: 0.38, y: 0.41 }], textRects, LETTER);
  assert.equal(snapped?.length, 1);
  assert.ok(Math.abs(snapped[0].y - 0.4) < 1e-6);
});

test("saveAnnotationsToPdf writes standards-compliant Highlight and Ink with /AP and handles deletion", async () => {
  const doc = await PDFDocument.create();
  doc.addPage([612, 792]);
  const rotated = doc.addPage([612, 792]);
  rotated.setRotation(degrees(90));
  const initialBytes = await doc.save();

  const hlKind = { type: "markup", kind: "Highlight", rects: [{ x: 0.1, y: 0.1, w: 0.4, h: 0.03 }] };
  const inkKind = { type: "ink", highlighter: false, widthPt: 3, strokes: [[{ x: 0.2, y: 0.3 }, { x: 0.6, y: 0.4 }]] };
  const hlAnnot = {
    id: 1,
    nm: "filesmith-1",
    inBaseRaster: false,
    color: HIGHLIGHT_COLORS[0].rgb,
    opacity: HIGHLIGHT_OPACITY,
    kind: hlKind,
    contents: "Key note — café",
    bbox: computeBbox(hlKind, LETTER),
  };
  const inkAnnot = {
    id: 2,
    nm: "filesmith-2",
    inBaseRaster: false,
    color: PEN_COLORS[1].rgb,
    opacity: 1,
    kind: inkKind,
    bbox: computeBbox(inkKind, [792, 612]),
  };

  const savedBytes = await saveAnnotationsToPdf(initialBytes, new Map([
    [1, [hlAnnot]],
    [2, [inkAnnot]],
  ]));

  const loaded = await PDFDocument.load(savedBytes);
  const p1Annots = loaded.getPage(0).node.lookup(PDFName.of("Annots"));
  assert.ok(p1Annots instanceof PDFArray);
  assert.equal(p1Annots.size(), 1);
  const d1 = loaded.context.lookup(p1Annots.get(0));
  assert.ok(d1 instanceof PDFDict);
  assert.equal(d1.get(PDFName.of("Subtype"))?.toString(), "/Highlight");
  assert.ok(d1.lookup(PDFName.of("QuadPoints")) instanceof PDFArray);
  assert.ok(d1.lookup(PDFName.of("AP")) instanceof PDFDict);

  const p2Annots = loaded.getPage(1).node.lookup(PDFName.of("Annots"));
  assert.ok(p2Annots instanceof PDFArray);
  assert.equal(p2Annots.size(), 1);
  const d2 = loaded.context.lookup(p2Annots.get(0));
  assert.ok(d2 instanceof PDFDict);
  assert.equal(d2.get(PDFName.of("Subtype"))?.toString(), "/Ink");
  assert.ok(d2.lookup(PDFName.of("InkList")) instanceof PDFArray);

  // Now delete the Highlight by /NM and confirm it is stripped cleanly.
  const afterDelete = await saveAnnotationsToPdf(savedBytes, new Map(), new Map([[1, [hlAnnot]]]));
  const reloaded = await PDFDocument.load(afterDelete);
  const afterAnnots = reloaded.getPage(0).node.lookup(PDFName.of("Annots"));
  assert.ok(afterAnnots instanceof PDFArray);
  assert.equal(afterAnnots.size(), 0);
});
