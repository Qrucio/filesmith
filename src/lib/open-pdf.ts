import * as pdfjs from "pdfjs-dist/legacy/build/pdf.mjs";
import workerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

const assetDir = import.meta.env.DEV
  ? "node_modules/pdfjs-dist/"
  : (import.meta.env.VITE_PDFJS_ASSET_DIR || "pdfjs/");
const assets = new URL(import.meta.env.BASE_URL + assetDir, document.baseURI).href;

// PDF.js remembers its image size limit per worker. Keep thumbnail
// decoding isolated so it never reduces editor or export resolution.
let thumbnailWorker: pdfjs.PDFWorker | undefined;
let sharedWorker: pdfjs.PDFWorker | undefined;
function pdfWorker(thumbnail: boolean) {
  if (thumbnail) {
    if (!thumbnailWorker || thumbnailWorker.destroyed) thumbnailWorker = new pdfjs.PDFWorker();
    return thumbnailWorker;
  }
  if (!sharedWorker || sharedWorker.destroyed) sharedWorker = new pdfjs.PDFWorker();
  return sharedWorker;
}

export async function withPdf<T>(
  file: Blob,
  signal: AbortSignal,
  read: (pdf: pdfjs.PDFDocumentProxy) => Promise<T>,
  phase: "inspect" | "preview" | "render" | "verify",
  workerLifetime: "shared" | "document" = "shared",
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
  const thumbnail = phase === "inspect" || phase === "verify";
  const task = pdfjs.getDocument({
    // Without an external worker, PDF.js terminates its worker on task.destroy().
    worker: workerLifetime === "shared" ? pdfWorker(thumbnail) : undefined,
    canvasMaxAreaInBytes: thumbnail ? 2 * 1024 * 1024 : -1,
    data,
    range,
    rangeChunkSize,
    disableStream: partial,
    disableAutoFetch: partial,
    wasmUrl: assets + "wasm/",
    iccUrl: assets + "iccs/",
    stopAtErrors: phase !== "preview" && phase !== "inspect",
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
