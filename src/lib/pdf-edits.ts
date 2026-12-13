import {
  PDFArray,
  PDFCheckBox,
  PDFDocument,
  PDFDropdown,
  type PDFFont,
  PDFName,
  PDFOptionList,
  type PDFPage,
  PDFRadioGroup,
  PDFTextField,
  StandardFonts,
  concatTransformationMatrix,
  popGraphicsState,
  pushGraphicsState,
  rgb,
} from "pdf-lib";
import { AnnotationMode, type PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { canvasScale } from "./canvas-limits";
import { withPdf } from "./pdf";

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

// The opaque marks are burned into the only copy of the pixels BEFORE
// encoding. Redacted output never inherits a source PDF object or stream.
async function pageImage(page: PDFPageProxy, edits: Mark[], redact: boolean, signal: AbortSignal) {
  signal.throwIfAborted();
  const { width, height } = page.getViewport({ scale: 1 });
  const scale = canvasScale(width, height, 200 / 72);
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
    ctx.resetTransform();
    ctx.globalAlpha = 1;
    ctx.globalCompositeOperation = "source-over";
    const cover = (rect: PdfRect, color: string) => {
      const left = Math.floor(viewport.width * rect.x) - 1;
      const top = Math.floor(viewport.height * rect.y) - 1;
      const right = Math.ceil(viewport.width * (rect.x + rect.w)) + 1;
      const bottom = Math.ceil(viewport.height * (rect.y + rect.h)) + 1;
      ctx.fillStyle = color;
      ctx.fillRect(left, top, right - left, bottom - top);
    };
    for (const edit of edits) if (edit.type === "replace") cover(edit, "#fff");
    if (redact) {
      ctx.scale(scale, scale);
      for (const edit of edits)
        if (edit.type !== "redact") paintText(ctx, edit, width * edit.x, height * edit.y);
      ctx.resetTransform();
      for (const edit of edits) if (edit.type === "redact") cover(edit, "#000");
    }
    const jpeg = await encodeCanvas(canvas, "image/jpeg");
    signal.throwIfAborted();
    return await jpeg.arrayBuffer();
  } finally {
    signal.removeEventListener("abort", abort);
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
  canvas.width = Math.max(1, Math.round(w * scale));
  canvas.height = Math.max(1, Math.round(h * scale));
  ctx.scale(scale, scale);
  paintText(ctx, edit, size / 2, size / 2);
  const png = await encodeCanvas(canvas, "image/png");
  canvas.width = canvas.height = 0;
  const image = await page.doc.embedPng(await png.arrayBuffer());
  page.drawImage(image, { x: x - size / 2, y: y + size / 2 - h, width: w, height: h });
}

async function editPage(
  doc: PDFDocument,
  source: PDFPageProxy,
  marks: Mark[],
  redact: boolean,
  signal: AbortSignal,
) {
  const view = source.getViewport({ scale: 1 });
  const { width, height } = view;
  if (redact) {
    const image = await doc.embedJpg(await pageImage(source, marks, true, signal));
    doc.addPage([width, height]).drawImage(image, { x: 0, y: 0, width, height });
    return;
  }
  const page = doc.getPage(source.pageNumber - 1);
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

export async function applyPdfEdits(
  file: File,
  edits: PdfEdit[],
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<File> {
  signal.throwIfAborted();
  if (!edits.length) return file;
  const redact = edits.some((edit) => edit.type === "redact");
  const fields = new Map<string, FieldEdit>();
  const pages = new Map<number, Mark[]>();
  for (const edit of edits) {
    if (edit.type === "field") fields.set(edit.name, edit);
    else {
      const marks = pages.get(edit.page) ?? [];
      marks.push(edit);
      pages.set(edit.page, marks);
    }
  }

  progress("Applying PDF edits…");
  let source = file;
  const doc = redact
    ? await PDFDocument.create({ updateMetadata: false })
    : await PDFDocument.load(await file.arrayBuffer(), { updateMetadata: false });
  if (fields.size) {
    const formDoc = redact ? await PDFDocument.load(await file.arrayBuffer(), { updateMetadata: false }) : doc;
    const font = await formDoc.embedFont(StandardFonts.Helvetica);
    for (const edit of fields.values()) {
      signal.throwIfAborted();
      checkEdit(edit, formDoc.getPageCount());
      updateField(formDoc, edit, font);
    }
    if (redact) source = pdfFile(await formDoc.save(saveOptions), file.name);
  }

  if (pages.size)
    await withPdf(
      source,
      signal,
      async (pdf) => {
        for (const edit of edits) checkEdit(edit, pdf.numPages);
        const targets = redact
          ? Array.from({ length: pdf.numPages }, (_, i) => i + 1)
          : Array.from(pages.keys());
        for (const n of targets) {
          signal.throwIfAborted();
          progress(`${redact ? "Redacting" : "Editing"} page ${n} of ${pdf.numPages}…`);
          const page = await pdf.getPage(n);
          await editPage(doc, page, pages.get(n) ?? [], redact, signal);
        }
      },
      "render",
    );
  signal.throwIfAborted();
  const result = await doc.save(saveOptions);
  signal.throwIfAborted();
  return pdfFile(result, file.name);
}
