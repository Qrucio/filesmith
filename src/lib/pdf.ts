import * as pdfjs from "pdfjs-dist/legacy/build/pdf.mjs";
import workerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import { fitsCanvas, rasterDpi } from "./canvas-limits";
import { runWorker } from "./worker";
import type { Settings, Result } from "./types";
import { fitPdf, type RenderedPage } from "./pdf-fit";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

const assetDir = import.meta.env.DEV
  ? "node_modules/pdfjs-dist/"
  : (import.meta.env.VITE_PDFJS_ASSET_DIR || "pdfjs/");
const assets = new URL(import.meta.env.BASE_URL + assetDir, document.baseURI).href;
const PREVIEW_EDGE = 1100;
export interface PdfInfo {
  pages: number;
  pdfRestriction?: string;
  thumb: string;
  width: number;
  height: number;
}

export async function withPdf<T>(
  file: Blob,
  signal: AbortSignal,
  read: (pdf: pdfjs.PDFDocumentProxy) => Promise<T>,
  phase: "preview" | "render" | "verify",
): Promise<T> {
  signal.throwIfAborted();
  // For previews, let PDF.js fetch just the sections needed for this page.
  // Full conversions visit every page, so they use a single buffer transfer.
  const rangeChunkSize = 256 * 1024;
  const partial = phase !== "render" && file.size > 4 * rangeChunkSize;
  const data = partial ? undefined : await file.arrayBuffer();
  signal.throwIfAborted();
  let fail!: (reason: unknown) => void;
  const stopped = new Promise<never>((_, reject) => {
    fail = reject;
  });
  const range = partial ? new pdfjs.PDFDataRangeTransport(file.size, null) : undefined;
  if (range) {
    let closed = false;
    range.abort = () => {
      closed = true;
    };
    range.requestDataRange = (begin, end) => {
      file
        .slice(begin, end)
        .arrayBuffer()
        .then((buffer) => {
          if (!closed && !signal.aborted) range.onDataRange(begin, new Uint8Array(buffer));
        })
        .catch(fail);
    };
  }
  const task = pdfjs.getDocument({
    data,
    range,
    rangeChunkSize,
    disableStream: partial,
    disableAutoFetch: partial,
    wasmUrl: assets + "wasm/",
    iccUrl: assets + "iccs/",
    stopAtErrors: phase !== "preview",
    cMapUrl: assets + "cmaps/",
    cMapPacked: true,
    standardFontDataUrl: assets + "standard_fonts/",
    useSystemFonts: false,
  });

  // Destroying a PDF.js worker mid-load can leave its promise pending.
  const abort = () => fail(signal.reason);
  signal.addEventListener("abort", abort, { once: true });
  try {
    const pdf = await Promise.race([task.promise, stopped]);
    if (!pdf.numPages) throw new Error("This PDF contains no pages.");
    return await Promise.race([read(pdf), stopped]);
  } catch (error) {
    signal.throwIfAborted();
    if (error instanceof Error && error.name === "PasswordException") {
      throw new Error("This PDF needs a password. Open it and export an unlocked copy first.");
    }
    if (error instanceof Error && error.name === "InvalidPDFException") {
      throw new Error("This PDF is empty or damaged. Try exporting it again.");
    }
    throw error;
  } finally {
    signal.removeEventListener("abort", abort);
    await task.destroy();
  }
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
    async (pdf) => ({
      pages: pdf.numPages,
      pdfRestriction: await restriction(pdf),
      ...(await preview(pdf, 1, signal)),
    }),
    "preview",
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

export async function measurePdf(
  file: File,
  pages: number,
  settings: Settings,
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<PdfResult> {
  let result: PdfResult;
  if (settings.pdfMode === "raster") {
    const raster = await withPdf(
      file,
      signal,
      async (pdf) => {
        progress("Checking page sizes…");
        let safeDpi = settings.dpi;
        for (let index = 1; index <= pdf.numPages; index++) {
          signal.throwIfAborted();
          const page = await pdf.getPage(index);
          const { width, height } = page.getViewport({ scale: 1 });
          safeDpi = rasterDpi(width, height, safeDpi);
        }
        let renderedBytes = 0;
        const { blob, dpi, quality, blockedReason } = await fitPdf(
          pdf.numPages,
          { ...settings, dpi: safeDpi },
          signal,
          async (index, dpi, quality) => {
            const page = await encodePage(await pdf.getPage(index), dpi, quality, signal);
            renderedBytes += page.jpeg.size;
            // With no requested byte target the settings stay fixed. Stop
            // rendering once even the JPEGs alone exceed the original.
            if (!settings.ceiling && renderedBytes >= file.size) throw rasterTooLarge;
            return page;
          },
          (page, total) => progress(`Rendering page ${page} of ${total}…`),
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
      const preserved = await measurePdf(file, pages, { ...settings, pdfMode: "lossless" }, signal, progress);
      return { ...preserved, pdfNote: "Rasterizing would increase the file size." };
    }
    result = raster;
  } else {
    progress("Optimizing PDF structure…");
    result = await runWorker<PdfResult>(
      new Worker(new URL("./pdf.worker.ts", import.meta.url), { type: "module" }),
      { file, pages, settings },
      "The PDF processor stopped. Try a smaller document or reload the app.",
      signal,
      progress,
    );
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
