import {
  PDFArray,
  PDFCheckBox,
  PDFDict,
  PDFDocument,
  PDFDropdown,
  type PDFFont,
  PDFName,
  PDFNumber,
  PDFObject,
  PDFOptionList,
  type PDFPage,
  PDFRadioGroup,
  PDFRef,
  PDFStream,
  PDFTextField,
  StandardFonts,
  concatTransformationMatrix,
  popGraphicsState,
  pushGraphicsState,
  rgb,
} from "pdf-lib";
import { AnnotationMode, type PDFDocumentProxy, type PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { canvasScale } from "./canvas-limits";
import { withPdf } from "./open-pdf";

// All positions are relative to the visible, rotated page. Sizes are points
// at PDF.js scale 1, independent of screen zoom or device pixel ratio.
export type PdfRect = { x: number; y: number; w: number; h: number };
type TextEdit = PdfRect & {
  page: number;
  type: "text" | "replace";
  text: string;
  size: number;
  color: string;
};
type FieldEdit = { page: number; type: "field"; name: string; value: string | boolean };
type Mark = (PdfRect & { page: number; type: "redact" }) | TextEdit;
export type PdfEdit = Mark | FieldEdit;

const saveOptions = { updateFieldAppearances: false };
const pdfFile = (bytes: Uint8Array, name: string) =>
  new File([bytes as BlobPart], name, { type: "application/pdf" });

function checkEdit(edit: PdfEdit, count: number) {
  if (!Number.isInteger(edit.page) || edit.page < 1 || edit.page > count)
    throw new Error("An edit refers to a missing page. Undo that edit and try again.");
  if (edit.type === "field") return;
  const { x, y, w, h } = edit;
  if (
    ![x, y, w, h].every(Number.isFinite) ||
    x < 0 ||
    y < 0 ||
    x >= 1 ||
    y >= 1 ||
    (edit.type !== "text" && (w <= 0 || h <= 0))
  )
    throw new Error("An edit falls outside the page. Undo it and draw inside the page.");
  if (
    edit.type !== "redact" &&
    (!Number.isFinite(edit.size) || edit.size <= 0 || !/^#[\da-f]{6}$/i.test(edit.color))
  )
    throw new Error("Choose a valid text size and color.");
}

function updateField(doc: PDFDocument, { name, value }: FieldEdit, font: PDFFont) {
  const field = doc.getForm().getFieldMaybe(name);
  if (!field || field.isReadOnly()) throw new Error("This form field is missing or read-only.");
  try {
    if (field instanceof PDFCheckBox && typeof value === "boolean") {
      if (value) field.check();
      else field.uncheck();
    } else if (field instanceof PDFRadioGroup && typeof value === "string") {
      const index = field.acroField.getOnValues().findIndex((v) => v.decodeText() === value);
      field.select(field.getOptions()[index] ?? value);
    } else if (field instanceof PDFTextField && typeof value === "string" && !field.isPassword()) {
      field.setText(value);
      field.defaultUpdateAppearances(font);
    } else if ((field instanceof PDFDropdown || field instanceof PDFOptionList) && typeof value === "string") {
      const option = field.acroField.getOptions().find((o) => o.value.decodeText() === value);
      field.select(option?.display.decodeText() ?? value);
      field.defaultUpdateAppearances(font);
      // The appearance shows the display label. The submitted /V must be
      // the export value even when the two strings differ.
      if (option) field.acroField.dict.set(PDFName.of("V"), option.value);
    } else throw new Error("Unsupported widget");
  } catch (error) {
    if (error instanceof Error && /WinAnsi/.test(error.message))
      throw new Error("The form font can’t display these characters. Try Latin letters or use Add text.");
    throw new Error("Couldn’t save this field. Check its length and available choices.");
  }
}

function paintText(ctx: CanvasRenderingContext2D, edit: TextEdit, x: number, y: number) {
  ctx.fillStyle = edit.color;
  ctx.font = `${edit.size}px Arial, sans-serif`;
  for (const [i, line] of edit.text.split(/\r\n?|\n/).entries())
    ctx.fillText(line, x, y + (0.94 + 1.2 * i) * edit.size);
}

function encodeCanvas(canvas: HTMLCanvasElement, type: "image/jpeg" | "image/png") {
  return new Promise<Blob>((resolve, reject) =>
    canvas.toBlob(
      (blob) => {
        if (!blob?.size || blob.type !== type)
          reject(new Error("Couldn’t render the edited PDF. Try a smaller document."));
        else resolve(blob);
      },
      type,
      0.94,
    ),
  );
}

function coverRect(ctx: CanvasRenderingContext2D, width: number, height: number, rect: PdfRect, color: string) {
  const left = Math.floor(width * rect.x) - 1;
  const top = Math.floor(height * rect.y) - 1;
  const right = Math.ceil(width * (rect.x + rect.w)) + 1;
  const bottom = Math.ceil(height * (rect.y + rect.h)) + 1;
  ctx.fillStyle = color;
  ctx.fillRect(left, top, right - left, bottom - top);
}

function paintMarks(ctx: CanvasRenderingContext2D, edits: Mark[], { width, height, scale }: Viewport, flatten: boolean) {
  ctx.resetTransform();
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
  for (const edit of edits) if (edit.type === "replace") coverRect(ctx, width, height, edit, "#fff");
  if (!flatten) return;
  ctx.scale(scale, scale);
  for (const edit of edits)
    if (edit.type !== "redact") paintText(ctx, edit, (width * edit.x) / scale, (height * edit.y) / scale);
  ctx.resetTransform();
  for (const edit of edits) if (edit.type === "redact") coverRect(ctx, width, height, edit, "#000");
}

// The opaque marks are burned into the only copy of the pixels BEFORE
// encoding. Redacted pages never inherit a source PDF object or stream.
async function pageImage(page: PDFPageProxy, edits: Mark[], redact: boolean, signal: AbortSignal) {
  signal.throwIfAborted();
  const { width, height } = page.getViewport({ scale: 1 });
  const scale = canvasScale(width, height, 300 / 72);
  if (!scale) throw new Error("This page is too large to edit.");
  const viewport = page.getViewport({ scale });
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(viewport.width));
  canvas.height = Math.max(1, Math.round(viewport.height));
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) throw new Error("Unable to open a drawing surface. Try a smaller PDF.");
  const task = page.render({
    canvas,
    viewport,
    background: "#fff",
    annotationMode: redact ? AnnotationMode.ENABLE : AnnotationMode.DISABLE,
  });
  const abort = () => task.cancel();
  signal.addEventListener("abort", abort, { once: true });
  try {
    await task.promise;
    signal.throwIfAborted();
    paintMarks(ctx, edits, viewport, redact);
    const jpeg = await encodeCanvas(canvas, "image/jpeg");
    signal.throwIfAborted();
    return await jpeg.arrayBuffer();
  } finally {
    signal.removeEventListener("abort", abort);
    canvas.width = canvas.height = 0;
    page.cleanup();
  }
}

type Viewport = ReturnType<PDFPageProxy["getViewport"]>;

async function paintFieldEdits(
  ctx: CanvasRenderingContext2D,
  page: PDFPageProxy,
  viewport: Viewport,
  scale: number,
  fieldEdits: FieldEdit[],
) {
  if (!fieldEdits.length) return;
  const byName = new Map(fieldEdits.map((e) => [e.name, e.value]));
  for (const a of await page.getAnnotations({ intent: "display" })) {
    if (a.subtype !== "Widget" || !a.fieldName || a.readOnly || a.hidden || a.password || !a.rect) continue;
    if (!byName.has(a.fieldName)) continue;
    const value = byName.get(a.fieldName)!;
    const [x1, y1] = viewport.convertToViewportPoint(a.rect[0], a.rect[1]);
    const [x2, y2] = viewport.convertToViewportPoint(a.rect[2], a.rect[3]);
    const left = Math.min(x1, x2);
    const top = Math.min(y1, y2);
    const boxW = Math.abs(x2 - x1);
    const boxH = Math.abs(y2 - y1);
    if (boxW <= 0 || boxH <= 0) continue;

    ctx.fillStyle = "#fff";
    ctx.fillRect(left - 1, top - 1, boxW + 2, boxH + 2);

    if (a.checkBox) {
      ctx.strokeStyle = "#555";
      ctx.lineWidth = Math.max(1, scale);
      ctx.strokeRect(left + 0.5, top + 0.5, Math.max(1, boxW - 1), Math.max(1, boxH - 1));
      if (value === true) {
        ctx.save();
        ctx.strokeStyle = "#195fc2";
        ctx.lineWidth = Math.max(1.5, Math.min(boxW, boxH) * 0.16);
        ctx.lineCap = "round";
        ctx.lineJoin = "round";
        ctx.beginPath();
        ctx.moveTo(left + boxW * 0.22, top + boxH * 0.52);
        ctx.lineTo(left + boxW * 0.44, top + boxH * 0.74);
        ctx.lineTo(left + boxW * 0.8, top + boxH * 0.28);
        ctx.stroke();
        ctx.restore();
      }
    } else if (a.radioButton && a.buttonValue) {
      const cx = left + boxW / 2;
      const cy = top + boxH / 2;
      const r = Math.max(1, Math.min(boxW, boxH) / 2 - scale);
      ctx.strokeStyle = "#555";
      ctx.lineWidth = Math.max(1, scale);
      ctx.beginPath();
      ctx.arc(cx, cy, r, 0, Math.PI * 2);
      ctx.stroke();
      if (value === a.buttonValue) {
        ctx.fillStyle = "#195fc2";
        ctx.beginPath();
        ctx.arc(cx, cy, r * 0.55, 0, Math.PI * 2);
        ctx.fill();
      }
    } else if (a.fieldType === "Tx" || (a.fieldType === "Ch" && !a.multiSelect)) {
      const text =
        a.fieldType === "Ch"
          ? ((a.options as { displayValue: string; exportValue: string }[] | undefined)?.find(
              (o) => o.exportValue === value,
            )?.displayValue ?? String(value))
          : String(value);
      if (!text) continue;
      const font = a.defaultAppearanceData?.fontSize || (a.multiLine ? 12 : Math.min(16, (boxH / scale) * 0.74));
      ctx.save();
      ctx.beginPath();
      ctx.rect(left, top, boxW, boxH);
      ctx.clip();
      ctx.fillStyle = "#111";
      ctx.font = `${font * scale}px Arial, sans-serif`;
      const padX = 3 * scale;
      if (a.multiLine) {
        for (const [i, line] of text.split(/\r\n?|\n/).entries()) {
          ctx.fillText(line, left + padX, top + (0.94 + 1.2 * i) * font * scale);
        }
      } else {
        ctx.textBaseline = "middle";
        ctx.fillText(text, left + padX, top + boxH / 2);
      }
      ctx.restore();
    }
  }
}

export async function paintPageEdits(ctx: CanvasRenderingContext2D, page: PDFPageProxy, viewport: Viewport, edits: PdfEdit[]) {
  if (edits.length) {
    await paintFieldEdits(
      ctx,
      page,
      viewport,
      viewport.scale,
      edits.filter((e): e is FieldEdit => e.type === "field"),
    );
    const marks = edits.filter((e): e is Mark => e.page === page.pageNumber && e.type !== "field");
    paintMarks(ctx, marks, viewport, true);
  }
}

/** Render a single PDF page (with any unbaked edits) as a PNG image blob. */
export async function renderPagePng(
  pdf: PDFDocumentProxy,
  pageNumber: number,
  options: { width?: number; edits?: PdfEdit[]; hideOverlays?: boolean } = {},
): Promise<Blob> {
  const page = await pdf.getPage(pageNumber);
  const view = page.getViewport({ scale: 1 });
  const targetWidth = options.width ?? view.width;
  const desiredScale = Math.max(2, (targetWidth / view.width) * Math.max(1.5, window.devicePixelRatio || 1));
  const scale = canvasScale(
    view.width,
    view.height,
    Math.min(desiredScale, Math.sqrt(6_000_000 / (view.width * view.height))),
  );
  if (!scale) throw new Error("This page is too large to capture.");
  const viewport = page.getViewport({ scale });
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(viewport.width));
  canvas.height = Math.max(1, Math.round(viewport.height));
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) throw new Error("Unable to open a drawing surface.");
  try {
    await page.render({ canvas, viewport, background: "#fff" }).promise;
    const edits = options.hideOverlays ? [] : (options.edits ?? []);
    await paintPageEdits(ctx, page, viewport, edits);
    return await encodeCanvas(canvas, "image/png");
  } finally {
    canvas.width = canvas.height = 0;
    page.cleanup();
  }
}

async function drawText(page: PDFPage, font: PDFFont, edit: TextEdit, width: number, height: number) {
  if (!edit.text) return;
  const { size, text } = edit;
  const x = edit.x * width;
  const y = height * (1 - edit.y);
  const color = parseInt(edit.color.slice(1), 16);
  if (
    Array.from(text).every(
      (c) => c === "\n" || c === "\r" || font.getCharacterSet().includes(c.codePointAt(0)!),
    )
  ) {
    page.drawText(text, {
      x,
      y: y - size * 0.94,
      size,
      lineHeight: size * 1.2,
      font,
      color: rgb((color >> 16) / 255, ((color >> 8) & 255) / 255, (color & 255) / 255),
    });
    return;
  }
  // Let the browser shape scripts outside Helvetica's WinAnsi repertoire.
  // Only the added text is rendered, with a transparent background.
  const canvas = document.createElement("canvas");
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Unable to render this text.");
  ctx.font = `${size}px Arial, sans-serif`;
  const lines = text.split(/\r\n?|\n/);
  const w = Math.max(...lines.map((s) => ctx.measureText(s).width)) + size;
  const h = size * (lines.length * 1.2 + 1);
  const scale = canvasScale(w, h, 4);
  let png: Blob;
  try {
    canvas.width = Math.max(1, Math.round(w * scale));
    canvas.height = Math.max(1, Math.round(h * scale));
    ctx.scale(scale, scale);
    paintText(ctx, edit, size / 2, size / 2);
    png = await encodeCanvas(canvas, "image/png");
  } finally {
    canvas.width = canvas.height = 0;
  }
  const image = await page.doc.embedPng(await png.arrayBuffer());
  page.drawImage(image, { x: x - size / 2, y: y + size / 2 - h, width: w, height: h });
}

async function editPage(
  doc: PDFDocument,
  source: PDFPageProxy,
  marks: Mark[],
  signal: AbortSignal,
) {
  const view = source.getViewport({ scale: 1 });
  const { width, height } = view;
  const page = doc.getPage(source.pageNumber - 1);
  if (marks.some((e) => e.type === "redact")) {
    const image = await doc.embedJpg(await pageImage(source, marks, true, signal));
    const parent = page.node.get(PDFName.of("Parent"));
    for (const key of page.node.keys()) page.node.delete(key);
    page.node.set(PDFName.of("Type"), PDFName.of("Page"));
    if (parent) page.node.set(PDFName.of("Parent"), parent);
    page.node.set(PDFName.of("MediaBox"), doc.context.obj([0, 0, width, height]));
    page.node.set(PDFName.of("CropBox"), doc.context.obj([0, 0, width, height]));
    page.node.set(PDFName.of("Rotate"), doc.context.obj(0));
    page.node.set(PDFName.Resources, doc.context.obj({}));
    page.drawImage(image, { x: 0, y: 0, width, height });
    page.node.delete(PDFName.Annots);
    return;
  }
  const replacing = marks.some((e) => e.type === "replace");
  if (replacing) {
    // Keep page geometry, links and widgets. Replace the page background
    // rather than covering live, selectable source text with a white box.
    page.node.delete(PDFName.Contents);
    page.node.set(PDFName.Resources, doc.context.obj({}));
  } else {
    const contents = page.node.Contents();
    if (contents instanceof PDFArray) page.node.set(PDFName.Contents, contents.clone());
  }

  // Map upright bottom-left coordinates back through crop, rotation and UserUnit.
  const [x, y] = view.convertToPdfPoint(0, height);
  const [rx, ry] = view.convertToPdfPoint(1, height);
  const [ux, uy] = view.convertToPdfPoint(0, height - 1);
  page.pushOperators(pushGraphicsState(), concatTransformationMatrix(rx - x, ry - y, ux - x, uy - y, x, y));
  if (replacing) {
    const image = await doc.embedJpg(await pageImage(source, marks, false, signal));
    page.drawImage(image, { x: 0, y: 0, width, height });
  }
  const font = await doc.embedFont(StandardFonts.Helvetica);
  for (const edit of marks) {
    signal.throwIfAborted();
    if (edit.type !== "redact") await drawText(page, font, edit, width, height);
  }
  page.pushOperators(popGraphicsState());
}

function pruneAcroForm(
  doc: PDFDocument,
  redactedPageRefs: Set<PDFRef>,
  redactedAnnotRefs: Set<PDFRef>,
) {
  const acroForm = doc.catalog.lookupMaybe(PDFName.of("AcroForm"), PDFDict);
  if (!acroForm) return;
  const removed = new Set<PDFRef>(redactedAnnotRefs);
  const pruneFields = (arr: PDFArray) => {
    for (let i = arr.size() - 1; i >= 0; i--) {
      const entry = arr.get(i);
      const dict = doc.context.lookupMaybe(entry, PDFDict);
      if (!dict) continue;
      const pageRef = dict.get(PDFName.of("P"));
      if (
        (entry instanceof PDFRef && redactedAnnotRefs.has(entry)) ||
        (pageRef instanceof PDFRef && redactedPageRefs.has(pageRef))
      ) {
        arr.remove(i);
        if (entry instanceof PDFRef) removed.add(entry);
        continue;
      }
      const kids = dict.lookupMaybe(PDFName.of("Kids"), PDFArray);
      if (kids) {
        pruneFields(kids);
        if (kids.size() === 0) {
          arr.remove(i);
          if (entry instanceof PDFRef) removed.add(entry);
        }
      }
    }
  };
  const fields = acroForm.lookupMaybe(PDFName.of("Fields"), PDFArray);
  if (fields) pruneFields(fields);
  const co = acroForm.lookupMaybe(PDFName.of("CO"), PDFArray);
  if (co) {
    for (let i = co.size() - 1; i >= 0; i--) {
      const entry = co.get(i);
      if (entry instanceof PDFRef && removed.has(entry)) co.remove(i);
    }
  }
  if (!fields || fields.size() === 0) doc.catalog.delete(PDFName.of("AcroForm"));
}

function pruneNumberTree(tree: PDFDict, dropKeys: Set<number>) {
  const nums = tree.lookupMaybe(PDFName.of("Nums"), PDFArray);
  if (nums) {
    for (let i = nums.size() - 2; i >= 0; i -= 2) {
      const key = nums.lookupMaybe(i, PDFNumber);
      if (key && dropKeys.has(key.asNumber())) {
        nums.remove(i + 1);
        nums.remove(i);
      }
    }
  }
  const kids = tree.lookupMaybe(PDFName.of("Kids"), PDFArray);
  if (kids) {
    for (let i = 0; i < kids.size(); i++) {
      const child = kids.lookupMaybe(i, PDFDict);
      if (child) pruneNumberTree(child, dropKeys);
    }
  }
}

function pruneStructTree(
  doc: PDFDocument,
  redactedPageRefs: Set<PDFRef>,
  redactedAnnotRefs: Set<PDFRef>,
  redactedStructParents: Set<number>,
) {
  const structRoot = doc.catalog.lookupMaybe(PDFName.of("StructTreeRoot"), PDFDict);
  if (!structRoot) return;
  if (redactedStructParents.size > 0) {
    const parentTree = structRoot.lookupMaybe(PDFName.of("ParentTree"), PDFDict);
    if (parentTree) pruneNumberTree(parentTree, redactedStructParents);
  }
  const visiting = new Set<PDFDict>();
  let prunedAny = false;
  const pruneElem = (entry: PDFObject | undefined, inheritedPage = false): boolean => {
    const isRoot = entry === structRoot;
    const dict = doc.context.lookupMaybe(entry, PDFDict);
    if (!dict) return true;
    if (visiting.has(dict)) return true;
    visiting.add(dict);
    try {
      const obj = dict.get(PDFName.of("Obj"));
      if (obj instanceof PDFRef && redactedAnnotRefs.has(obj)) {
        prunedAny = true;
        return false;
      }
      const pg = dict.get(PDFName.of("Pg"));
      const onRedactedPage = pg instanceof PDFRef ? redactedPageRefs.has(pg) : inheritedPage;
      const k = dict.get(PDFName.of("K"));
      if (!k) {
        if (onRedactedPage && !isRoot) {
          prunedAny = true;
          return false;
        }
        return true;
      }
      const resolvedK = doc.context.lookup(k);
      if (resolvedK instanceof PDFArray) {
        for (let i = resolvedK.size() - 1; i >= 0; i--) {
          const item = resolvedK.get(i);
          const keep = onRedactedPage && item instanceof PDFNumber ? false : pruneElem(item, onRedactedPage);
          if (!keep) {
            resolvedK.remove(i);
            prunedAny = true;
          }
        }
        if (resolvedK.size() === 0) {
          dict.delete(PDFName.of("K"));
          if (!isRoot) return false;
        }
      } else {
        const keep = onRedactedPage && resolvedK instanceof PDFNumber ? false : pruneElem(k, onRedactedPage);
        if (!keep) {
          dict.delete(PDFName.of("K"));
          prunedAny = true;
          if (!isRoot) return false;
        }
      }
      if (onRedactedPage && !isRoot) {
        dict.delete(PDFName.of("Pg"));
        dict.delete(PDFName.of("ActualText"));
        dict.delete(PDFName.of("Alt"));
        dict.delete(PDFName.of("E"));
      }
      return true;
    } finally {
      visiting.delete(dict);
    }
  };
  pruneElem(structRoot);
  if (!structRoot.has(PDFName.of("K"))) {
    doc.catalog.delete(PDFName.of("StructTreeRoot"));
  } else if (prunedAny) {
    structRoot.delete(PDFName.of("IDTree"));
  }
}

function pruneThreads(doc: PDFDocument, redactedPageRefs: Set<PDFRef>) {
  const threads = doc.catalog.lookupMaybe(PDFName.of("Threads"), PDFArray);
  if (!threads) return;
  for (let i = threads.size() - 1; i >= 0; i--) {
    const thread = threads.lookupMaybe(i, PDFDict);
    if (!thread) continue;
    const first = thread.get(PDFName.of("F"));
    if (!first) continue;
    const beads: PDFDict[] = [];
    const seen = new Set<PDFDict>();
    let cur: PDFObject | undefined = first;
    while (cur) {
      const bead: PDFDict | undefined = doc.context.lookupMaybe(cur, PDFDict);
      if (!bead || seen.has(bead)) break;
      seen.add(bead);
      beads.push(bead);
      cur = bead.get(PDFName.of("N"));
    }
    const kept = beads.filter((bead) => {
      const p = bead.get(PDFName.of("P"));
      return !(p instanceof PDFRef && redactedPageRefs.has(p));
    });
    if (kept.length === 0) {
      threads.remove(i);
    } else if (kept.length < beads.length) {
      const refFor = (bead: PDFDict) => doc.context.getObjectRef(bead) ?? bead;
      thread.set(PDFName.of("F"), refFor(kept[0]));
      for (let j = 0; j < kept.length; j++) {
        kept[j].set(PDFName.of("N"), refFor(kept[(j + 1) % kept.length]));
        kept[j].set(PDFName.of("V"), refFor(kept[(j - 1 + kept.length) % kept.length]));
      }
    }
  }
  if (threads.size() === 0) doc.catalog.delete(PDFName.of("Threads"));
}

// Delete every indirect object unreachable from the catalog or trailer info
// so stripped page streams, images, fonts, links, and widgets leave no residue.
function collectReachable(doc: PDFDocument) {
  const { context } = doc;
  const seen = new Set<PDFRef>();
  const queue: unknown[] = [];
  const visit = (value: unknown) => {
    if (value instanceof PDFRef) {
      if (!seen.has(value)) {
        seen.add(value);
        const target = context.lookup(value);
        if (target !== undefined) queue.push(target);
      }
    } else if (value instanceof PDFArray) {
      for (let i = 0; i < value.size(); i++) visit(value.get(i));
    } else if (value instanceof PDFDict) {
      for (const [, v] of value.entries()) visit(v);
    } else if (value instanceof PDFStream) {
      visit(value.dict);
    }
  };
  visit(context.trailerInfo.Root);
  visit(context.trailerInfo.Info);
  while (queue.length) visit(queue.pop());
  for (const [ref] of context.enumerateIndirectObjects()) {
    if (!seen.has(ref)) context.delete(ref);
  }
}

export async function applyPdfEdits(
  file: File,
  edits: PdfEdit[],
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<File> {
  signal.throwIfAborted();
  if (!edits.length) return file;
  progress("Applying PDF edits…");
  const doc = await PDFDocument.load(await file.arrayBuffer(), { updateMetadata: false });
  const fields = new Map<string, FieldEdit>();
  const pages = new Map<number, Mark[]>();
  const redactedPages = new Set<number>();
  for (const edit of edits) {
    checkEdit(edit, doc.getPageCount());
    if (edit.type === "field") fields.set(edit.name, edit);
    else {
      const marks = pages.get(edit.page) ?? [];
      marks.push(edit);
      pages.set(edit.page, marks);
      if (edit.type === "redact") redactedPages.add(edit.page);
    }
  }

  let source = file;
  if (fields.size) {
    const font = await doc.embedFont(StandardFonts.Helvetica);
    for (const edit of fields.values()) {
      signal.throwIfAborted();
      updateField(doc, edit, font);
    }
    if (redactedPages.size) source = pdfFile(await doc.save(saveOptions), file.name);
  }

  const redactedPageRefs = new Set<PDFRef>();
  const redactedAnnotRefs = new Set<PDFRef>();
  const redactedStructParents = new Set<number>();
  for (const pageNum of redactedPages) {
    const page = doc.getPage(pageNum - 1);
    redactedPageRefs.add(page.ref);
    const annots = page.node.Annots();
    if (annots) {
      for (let i = 0; i < annots.size(); i++) {
        const annot = annots.get(i);
        if (annot instanceof PDFRef) redactedAnnotRefs.add(annot);
        // An annotation has its own ParentTree key, independent of the page's StructParents.
        const key = annots.lookupMaybe(i, PDFDict)?.lookupMaybe(PDFName.of("StructParent"), PDFNumber);
        if (key) redactedStructParents.add(key.asNumber());
      }
    }
    const sp = page.node.lookupMaybe(PDFName.of("StructParents"), PDFNumber);
    if (sp) redactedStructParents.add(sp.asNumber());
  }

  if (pages.size)
    await withPdf(
      source,
      signal,
      async (pdf) => {
        for (const [n, marks] of pages) {
          signal.throwIfAborted();
          progress(`${redactedPages.has(n) ? "Redacting" : "Editing"} page ${n} of ${pdf.numPages}…`);
          const page = await pdf.getPage(n);
          await editPage(doc, page, marks, signal);
        }
      },
      "render",
    );

  if (redactedPages.size) {
    pruneAcroForm(doc, redactedPageRefs, redactedAnnotRefs);
    pruneStructTree(doc, redactedPageRefs, redactedAnnotRefs, redactedStructParents);
    pruneThreads(doc, redactedPageRefs);
    await doc.flush();
    collectReachable(doc);
  }
  signal.throwIfAborted();
  const result = await doc.save(saveOptions);
  signal.throwIfAborted();
  return pdfFile(result, file.name);
}
