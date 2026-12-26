import { pdfResources } from "./pdf-resources";
import { withPdf } from "./open-pdf";
export { withPdf };
import type * as pdfjs from "pdfjs-dist/legacy/build/pdf.mjs";
import { fitsCanvas, rasterDpi } from "./canvas-limits";
import { runWorker } from "./worker";
import type { Settings, Result } from "./types";
import { fitPdf, type RenderedPage } from "./pdf-fit";

// The inspection thumbnail doubles as the first screen while the full page paints.
const PREVIEW_EDGE = 672;
export interface PdfInfo {
  pages: number;
  pdfRestriction?: string;
  thumb: string;
  width: number;
  height: number;
}

function makeCanvas(width: number, height: number) {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  if (!fitsCanvas(width, height)) {
    throw new Error("This page is too large to render. Choose a lower DPI or a smaller page size.");
  }
  const canvas = document.createElement("canvas");
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext("2d", { alpha: false });
  if (!ctx) throw new Error("Unable to render this page. Try a lower DPI.");
  return ctx;
}

function previewScale(width: number, height: number) {
  return PREVIEW_EDGE / Math.max(width, height);
}

async function renderPage<T>(
  page: pdfjs.PDFPageProxy,
  scale: number,
  signal: AbortSignal,
  consume: (canvas: HTMLCanvasElement) => Promise<T>,
): Promise<T> {
  signal.throwIfAborted();
  const viewport = page.getViewport({ scale });
  const ctx = makeCanvas(viewport.width, viewport.height);
  const render = page.render({ canvas: ctx.canvas, viewport, background: "#fff" });
  const cancel = () => render.cancel();
  signal.addEventListener("abort", cancel, { once: true });
  try {
    await render.promise;
    signal.throwIfAborted();
    return await consume(ctx.canvas);
  } finally {
    signal.removeEventListener("abort", cancel);
    ctx.canvas.width = ctx.canvas.height = 0;
    page.cleanup();
  }
}

async function preview(pdf: pdfjs.PDFDocumentProxy, pageNumber: number, signal: AbortSignal) {
  const page = await pdf.getPage(pageNumber);
  const { width, height } = page.getViewport({ scale: 1 });
  const thumb = await renderPage(page, previewScale(width, height), signal, async (canvas) =>
    canvas.toDataURL("image/jpeg", 0.94),
  );
  return { thumb, width: Math.round(width), height: Math.round(height) };
}

async function restriction(pdf: pdfjs.PDFDocumentProxy) {
  const { info } = await pdf.getMetadata();
  if ("EncryptFilterName" in info && info.EncryptFilterName)
    return "This PDF is encrypted. Export an unlocked copy first.";
  if ("IsSignaturesPresent" in info && info.IsSignaturesPresent)
    return "Compression would invalidate digital signatures. Use an unsigned copy.";
  if ("IsXFAPresent" in info && info.IsXFAPresent)
    return "This PDF uses XFA forms. Export a static copy before compressing.";
  if ("IsAcroFormPresent" in info && info.IsAcroFormPresent) {
    const fields = await pdf.getFieldObjects();
    if (
      fields &&
      [...fields.values()].some((group) => group.some((field) => "type" in field && field.type === "signature"))
    )
      return "This PDF contains signature fields. Use a copy without signatures.";
  }
}

export function inspectPdf(file: File, signal = new AbortController().signal): Promise<PdfInfo> {
  return withPdf(
    file,
    signal,
    async (pdf) => {
      const [pdfRestriction, first] = await Promise.all([restriction(pdf), preview(pdf, 1, signal)]);
      return { pages: pdf.numPages, pdfRestriction, ...first };
    },
    "inspect",
  );
}

async function encodePage(page: pdfjs.PDFPageProxy, dpi: number, quality: number, signal: AbortSignal) {
  const { width, height } = page.getViewport({ scale: 1 });
  return renderPage(page, dpi / 72, signal, async (canvas): Promise<RenderedPage> => {
    const jpeg = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", quality));
    signal.throwIfAborted();
    if (!jpeg || jpeg.type !== "image/jpeg") throw new Error("Page encoding failed. Try a lower DPI.");
    return {
      jpeg,
      pxW: canvas.width,
      pxH: canvas.height,
      ptW: Number(width.toFixed(4)),
      ptH: Number(height.toFixed(4)),
    };
  });
}

const rasterTooLarge = Symbol("rasterTooLarge");

type PdfResult = Omit<Result, "width" | "height">;

// Keep at most one idle WASM heap between setting changes. Each running
// job still owns its worker exclusively and abort terminates it immediately.
let idle: { worker: Worker; timer: number } | undefined;
const fileIds = new WeakMap<File, number>();
let nextFileId = 0;

function takeWorker() {
  if (!idle) return new Worker(new URL("./pdf.worker.ts", import.meta.url), { type: "module" });
  const { worker, timer } = idle;
  window.clearTimeout(timer);
  idle = undefined;
  return worker;
}

function recycle(worker: Worker) {
  if (idle) return worker.terminate();
  const timer = window.setTimeout(() => {
    worker.terminate();
    idle = undefined;
  }, 15000);
  idle = { worker, timer };
}

function optimize(
  file: File,
  pages: number | MessagePort,
  settings: Settings,
  signal: AbortSignal,
  progress: (label: string) => void,
) {
  // File identity survives setting changes but never crosses edited copies.
  const fileId = fileIds.get(file) ?? ++nextFileId;
  fileIds.set(file, fileId);
  return runWorker<PdfResult>(
    takeWorker(),
    { file, fileId, pages, settings },
    "The PDF processor stopped. Try a smaller document or reload the app.",
    signal,
    progress,
    typeof pages === "number" ? [] : [pages],
    file.size <= 32 * 1024 * 1024 ? recycle : undefined,
  );
}

// Start both parsers on the same immutable input. Until inspection succeeds,
// the speculative worker is disposable and its output cannot enter the cache.
export async function prepareAutomatic(
  file: File,
  settings: Settings,
  signal: AbortSignal,
  progress: (label: string) => void,
) {
  signal.throwIfAborted();
  const controller = new AbortController();
  const { port1, port2 } = new MessageChannel();
  const pending = optimize(file, port2, settings, AbortSignal.any([signal, controller.signal]), progress);
  // The worker can fail before PDF.js has identified a protected file.
  // Its original rejection is still propagated when finishPdf awaits it.
  pending.catch(() => {});
  try {
    const info = await inspectPdf(file, signal);
    if (info.pdfRestriction) controller.abort();
    else port1.postMessage(info.pages);
    const finishPdf = async (): Promise<Result> => {
      if (info.pdfRestriction) throw new Error(info.pdfRestriction);
      const pdf = await measurePdf(file, info.pages, settings, signal, progress, pending);
      return { ...pdf, width: info.width, height: info.height };
    };
    return { info, finishPdf };
  } catch (error) {
    controller.abort();
    throw error;
  } finally {
    port1.close();
  }
}

// Cache only completed, verified conversions for the most recent File.
// File identity distinguishes edited copies even with identical names and sizes.
let recentFile = new WeakMap<File, Map<string, PdfResult>>();

export async function measurePdf(
  file: File,
  pages: number,
  settings: Settings,
  signal: AbortSignal,
  progress: (label: string) => void,
  pending?: ReturnType<typeof optimize>,
): Promise<PdfResult> {
  signal.throwIfAborted();
  const { pdfMode, dpi, quality, ceiling } = settings;
  const prefix = [pages, pdfMode, dpi, quality].join("/") + "/";
  const key = prefix + (ceiling ?? "");
  let recent = recentFile.get(file);
  if (!recent) {
    recent = new Map();
    recentFile = new WeakMap([[file, recent]]);
  }
  const hit = recent.get(key);
  if (hit) return { ...hit };
  // Rasterize only reduces quality to meet a limit. An unrestricted render
  // that fits is already the highest-quality result for these settings.
  if (pdfMode === "raster" && ceiling) {
    const full = recent.get(prefix);
    if (full?.pdfMode === "raster" && full.blob.size <= ceiling) return { ...full };
  }
  const result = await processPdf(file, pages, settings, signal, progress, pending);
  signal.throwIfAborted();
  if (recentFile.get(file) === recent && !result.blockedReason && !result.original && result.thumb) {
    const limit = 32 * 1024 * 1024;
    if (result.blob.size <= limit) {
      recent.set(key, { ...result });
      let bytes = 0;
      for (const entry of recent.values()) bytes += entry.blob.size;
      for (const [id, entry] of recent) {
        if (recent.size <= 4 && bytes <= limit) break;
        recent.delete(id);
        bytes -= entry.blob.size;
      }
    }
  }
  return result;
}

async function processPdf(
  file: File,
  pages: number,
  settings: Settings,
  signal: AbortSignal,
  progress: (label: string) => void,
  pending?: ReturnType<typeof optimize>,
): Promise<PdfResult> {
  let result: PdfResult;
  if (settings.pdfMode === "raster") {
    const raster = await withPdf(
      file,
      signal,
      async (pdf) => {
        progress("Checking page sizes…");
        let safeDpi = settings.dpi;
        let maxArea = 0;
        // Pipeline page metadata requests without queuing the entire document.
        for (let index = 1; index <= pdf.numPages; index += 16) {
          signal.throwIfAborted();
          const count = Math.min(16, pdf.numPages - index + 1);
          const batch = await Promise.all(Array.from({ length: count }, (_, i) => pdf.getPage(index + i)));
          for (const page of batch) {
            const { width, height } = page.getViewport({ scale: 1 });
            maxArea = Math.max(maxArea, width * height);
            safeDpi = rasterDpi(width, height, safeDpi);
            page.cleanup();
          }
        }
        // Keep concurrent canvases within a bounded memory budget while
        // overlapping PDF.js page decoding and JPEG encoding.
        const { renderers, pixelBytes } = pdfResources(navigator);
        const pageBytes = maxArea * (safeDpi / 72) ** 2 * 4;
        const concurrency = Math.max(
          1,
          Math.min(renderers, Math.floor(pixelBytes / Math.max(1, pageBytes))),
        );
        let renderedBytes = 0;
        const { blob, dpi, quality, blockedReason } = await fitPdf(
          pdf.numPages,
          { ...settings, dpi: safeDpi },
          signal,
          async (index, dpi, quality, runSignal) => {
            const page = await encodePage(await pdf.getPage(index), dpi, quality, runSignal);
            renderedBytes += page.jpeg.size;
            // With no requested byte target the settings stay fixed. Stop
            // rendering once even the JPEGs alone exceed the original.
            if (!settings.ceiling && renderedBytes >= file.size) throw rasterTooLarge;
            return page;
          },
          (page, total) => progress(`Rendering page ${page} of ${total}…`),
          concurrency,
        );
        if (blockedReason) {
          if (file.size <= (settings.ceiling ?? 0)) throw rasterTooLarge;
          return { blob, dpi, quality, pdfMode: "raster" as const, blockedReason };
        }
        return { blob, dpi, quality, pdfMode: "raster" as const };
      },
      "render",
    ).catch((error) => {
      if (error !== rasterTooLarge) throw error;
      return undefined;
    });
    if (!raster || raster.blob.size >= file.size) {
      const preserved = await processPdf(file, pages, { ...settings, pdfMode: "lossless" }, signal, progress);
      return { ...preserved, pdfNote: "Rasterizing would increase the file size." };
    }
    result = raster;
  } else {
    if (!pending) progress("Optimizing PDF structure…");
    result = await (pending ?? optimize(file, pages, settings, signal, progress));
    if (result.blob.size >= file.size && (!settings.ceiling || file.size <= settings.ceiling)) {
      return {
        blob: file,
        original: true,
        pdfNote: result.pdfMode === "lossless" ? result.pdfNote : undefined,
        noEligibleImages: result.noEligibleImages,
      };
    }
    if (settings.ceiling && result.blob.size > settings.ceiling) {
      const suggestion =
        settings.pdfMode === "lossless"
          ? "Try Automatic or raise the limit."
          : result.noEligibleImages
            ? "There are no photos to reduce safely. Raise the limit or split the PDF."
            : "Raise the limit or split the PDF.";
      const best =
        result.blob.size >= file.size
          ? {
              blob: file,
              original: true,
              pdfMode: result.pdfMode,
              noEligibleImages: result.noEligibleImages,
              pdfNote: result.pdfMode === "lossless" ? result.pdfNote : undefined,
            }
          : result;
      return { ...best, blockedReason: `This PDF still exceeds the limit. ${suggestion}` };
    }
  }
  if (result.blockedReason) return result;
  progress("Checking output…");
  const thumb = await withPdf(
    result.blob,
    signal,
    async (pdf) => {
      if (pdf.numPages !== pages) throw new Error("Page count changed during compression. Export a new copy.");
      return (await preview(pdf, 1, signal)).thumb;
    },
    "verify",
  );
  return { ...result, thumb };
}
