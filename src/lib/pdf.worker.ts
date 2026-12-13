import {
  createQpdfImageStreams,
  type PdfDocument,
  type ImageInfo,
  type QpdfImageStreams,
  type Result,
} from "@lipoe/browser-qpdf";
import wasmUrl from "@lipoe/browser-qpdf/qpdf-image-stream.wasm?url";
import { photographic, jpegForDecode, MAX_SAMPLES, planImages, type Candidate } from "./pdf-images";
import { canvasScale, fitsCanvas } from "./canvas-limits";
import type { Settings } from "./types";

const failure = "Couldn't safely optimize this PDF. Try exporting a new copy.";
const protectedFile = "This PDF is encrypted. Export an unlocked copy first.";

const memoryFailure = "Not enough memory to optimize this PDF. Try a lower resolution or split the document.";

function isMemoryError(error: unknown) {
  return (
    error instanceof RangeError ||
    /out of memory|not enough memory|memory access out of bounds|allocation failed|bad_alloc|cannot enlarge memory/i.test(
      String(error),
    )
  );
}

function checked<T>(result: Result<T>): T {
  if (!result.ok) {
    if (isMemoryError(result.error)) throw new Error(memoryFailure);
    if (result.code === "PASSWORD_REQUIRED" || result.code === "INVALID_PASSWORD")
      throw new Error(protectedFile);
    throw new Error(failure);
  }
  return result.value;
}

async function write(doc: PdfDocument, qpdf: QpdfImageStreams, pages: number) {
  const bytes = checked(doc.writePdf());
  const blob = (data: Uint8Array) => new Blob([data as BlobPart], { type: "application/pdf" });
  // Keep a safe fallback for unsupported files. Bound the second parser's
  // memory, and have QPDF independently reopen the more compact candidate.
  if (bytes.length <= 32 * 1024 * 1024) {
    try {
      const { compactStructure } = await import("./pdf-structure");
      const packed = await compactStructure(bytes, pages);
      if (packed) {
        const check = checked(qpdf.loadPdf(packed));
        try {
          if (checked(check.getPageCount()) === pages && !checked(check.isEncrypted()))
            return { blob: blob(packed), packed };
        } finally {
          check.close();
        }
      }
    } catch (error) {
      if (isMemoryError(error)) throw error;
      // A failed optional packing pass does not invalidate QPDF's rewrite.
    }
  }
  return { blob: blob(bytes), packed: undefined };
}

async function decode(doc: PdfDocument, image: ImageInfo, scale: number) {
  const { objId, generation, width, height, encoding } = image;
  if (encoding?.kind === "jpeg") {
    const encoded = doc.readImage(objId, generation);
    const jpeg = encoded.ok && jpegForDecode(encoded.value.data, image);
    if (jpeg) {
      const bitmap = await createImageBitmap(jpeg, {
        colorSpaceConversion: "none",
        ...(scale < 1 && {
          resizeWidth: Math.max(1, Math.round(width * scale)),
          resizeHeight: Math.max(1, Math.round(height * scale)),
          resizeQuality: "high",
        }),
      }).catch(() => undefined);
      if (bitmap) return bitmap;
    }
  }
  if (width * height > MAX_SAMPLES) return;
  const samples = doc.getImageStreamData(objId, generation);
  const gray = image.colorSpaceInfo?.components === 1;
  if (!samples.ok || samples.value.length !== width * height * (gray ? 1 : 3)) return;
  const data = samples.value;
  if (encoding?.kind === "samples" && !photographic(data, gray)) return;
  const pixels = new ImageData(width, height);
  for (let i = 0, j = 0; i < data.length;) {
    const red = data[i++];
    pixels.data[j++] = red;
    pixels.data[j++] = gray ? red : data[i++];
    pixels.data[j++] = gray ? red : data[i++];
    pixels.data[j++] = 255;
  }
  return createImageBitmap(pixels);
}

async function encodeJpeg(
  ctx: OffscreenCanvasRenderingContext2D,
  quality: number,
  gray: boolean,
  fullSize: boolean,
) {
  // Native JPEG is fast for resized RGB images. At native size, compression
  // relies entirely on the encoder. MozJPEG also preserves gray as one channel.
  if (!gray && !fullSize) return ctx.canvas.convertToBlob({ type: "image/jpeg", quality });
  const { default: mozjpeg } = await import("@jsquash/jpeg/encode.js");
  const data = ctx.getImageData(0, 0, ctx.canvas.width, ctx.canvas.height);
  const bytes = await mozjpeg(data, {
    quality: Math.round(quality * 100),
    // Table 2 retained fine pen strokes in full-resolution scan tests.
    ...(gray ? { color_space: 1, progressive: false } : { quant_table: 2 }),
  });
  return new Blob([bytes], { type: "image/jpeg" });
}

async function encode(
  doc: PdfDocument,
  { image, nativeDpi }: Candidate,
  dpi: number,
  quality: number,
  budget: number,
) {
  const { width, height, streamLength } = image;
  // Oversized JPEGs must be reduced by the native decoder, never expanded
  // to a full RGB buffer on the WASM heap.
  const maxScale = canvasScale(width, height, Math.min(1, dpi / nativeDpi));
  const scale = image.encoding?.kind === "jpeg" && !fitsCanvas(width, height) ? maxScale : 1;
  const source = await decode(doc, image, scale);
  if (!source) return;
  const canvas = new OffscreenCanvas(1, 1);
  const ctx = canvas.getContext("2d", { alpha: false });
  try {
    if (
      !ctx ||
      ((source.width !== width || source.height !== height) &&
        (source.width !== Math.max(1, Math.round(width * scale)) ||
          source.height !== Math.max(1, Math.round(height * scale))))
    )
      return;
    let best: { jpeg: Blob; width: number; height: number; resolution: number } | undefined;
    let resolution = maxScale * nativeDpi;
    const floor = Math.min(72, resolution);
    for (let attempt = 0; attempt < 4; attempt++) {
      const outputScale = Math.min(maxScale, resolution / nativeDpi);
      canvas.width = Math.max(1, Math.round(width * outputScale));
      canvas.height = Math.max(1, Math.round(height * outputScale));
      ctx.imageSmoothingQuality = "high";
      ctx.drawImage(source, 0, 0, canvas.width, canvas.height);
      const jpeg = await encodeJpeg(
        ctx,
        quality,
        image.colorSpaceInfo?.components === 1,
        resolution === nativeDpi,
      );
      if (jpeg.type !== "image/jpeg") return;
      if (jpeg.size < (best?.jpeg.size ?? streamLength)) {
        best = { jpeg, width: canvas.width, height: canvas.height, resolution };
      }
      if (Math.min(jpeg.size, streamLength) <= budget || (resolution === floor && quality <= 0.35)) break;
      const ratio = Math.max(0, budget / jpeg.size) * 0.96;
      const next = Math.max(floor, Math.floor(resolution * Math.sqrt(ratio)));
      quality =
        attempt === 2 ? 0.35 : Math.max(0.35, quality * Math.min(0.94, ratio / (next / resolution) ** 1.6));
      resolution = attempt === 2 ? floor : next;
    }
    return best;
  } finally {
    source.close();
    canvas.width = canvas.height = 0;
  }
}

interface Job {
  file: File;
  pages: number;
  settings: Settings;
}

async function optimize({ file, pages, settings }: Job) {
  const { ceiling, pdfMode, dpi } = settings;
  const qpdf = await createQpdfImageStreams({ locateFile: () => wasmUrl });
  let bytes: Uint8Array = new Uint8Array(await file.arrayBuffer());
  const open = () => checked(qpdf.loadPdf(bytes));
  let doc = open();
  try {
    if (checked(doc.isEncrypted())) throw new Error(protectedFile);
    if (checked(doc.getPageCount()) !== pages) throw new Error(failure);

    // QPDF discards unreachable objects and compresses eligible data streams.
    // Avoid any image loss if this alone achieves the requested file size.
    const { blob: lossless, packed } = await write(doc, qpdf, pages);
    if (pdfMode === "lossless" || (ceiling && lossless.size <= ceiling)) {
      return { blob: lossless, pdfMode: "lossless" };
    }
    // Plan against the actual compacted document. Shared photos now have
    // one object, one budget and one resolution based on their largest use.
    if (packed) {
      doc.close();
      bytes = packed;
      doc = open();
    }
    const candidates = planImages(doc, pages);
    const unchanged = (pdfNote: string) => ({ blob: lossless, pdfMode: "lossless", pdfNote });
    if (!candidates.length) return { blob: lossless, pdfMode: "lossless", noEligibleImages: true };
    const imageBytes = candidates.reduce((sum, c) => sum + c.image.streamLength, 0);
    const overhead = lossless.size - imageBytes;
    // Allocate the remaining budget by source bytes. Roll savings forward.
    // If uneven images defeat the estimate, retry from pristine samples at
    // the supported floor. Never re-encode a previously compressed result.
    const startAtFloor = ceiling !== null && ceiling <= overhead;
    let skippedId: number | undefined;
    let restart = false;
    passes: for (let pass = startAtFloor ? 1 : 0; pass < 2; pass++) {
      if (restart || (pass && !startAtFloor)) {
        doc.close();
        doc = open();
        restart = false;
      }
      let remaining = imageBytes;
      let available = ceiling ? ceiling - overhead - 128 : Infinity;
      let imagesOptimized = 0;
      let reducedDpi = Infinity;
      for (const [index, candidate] of candidates.entries()) {
        const { objId, generation, streamLength } = candidate.image;
        if (objId === skippedId) {
          remaining -= streamLength;
          available -= streamLength;
          continue;
        }
        const budget = available * (streamLength / remaining);
        self.postMessage({ progress: `Optimizing image ${index + 1} of ${candidates.length}…` });
        const output = await encode(
          doc,
          candidate,
          pass ? 72 : dpi,
          pass ? 0.35 : settings.quality,
          budget,
        ).catch((error) => {
          if (isMemoryError(error)) throw error;
          return undefined;
        });
        if (output) {
          const { jpeg, width, height } = output;
          const replaced = doc.replaceImageStream(objId, generation, new Uint8Array(await jpeg.arrayBuffer()), {
            width,
            height,
            filter: "DCTDecode",
          });
          if (!replaced.ok) {
            if (isMemoryError(replaced.error)) throw new Error(memoryFailure);
            // Never serialize a possibly partially mutated document. Allow
            // one clean restart without the problematic image.
            if (skippedId !== undefined) return unchanged("Image replacement failed.");
            skippedId = objId;
            restart = true;
            pass--;
            continue passes;
          }
          if (output.resolution < Math.min(candidate.nativeDpi, dpi) - 0.5) {
            reducedDpi = Math.min(reducedDpi, output.resolution);
          }
          imagesOptimized++;
        }
        available -= output?.jpeg.size ?? streamLength;
        remaining -= streamLength;
      }
      let blob = lossless;
      if (imagesOptimized) {
        try {
          blob = packed
            ? new Blob([checked(doc.writePdf()) as BlobPart], { type: "application/pdf" })
            : (await write(doc, qpdf, pages)).blob;
        } catch (error) {
          if (isMemoryError(error)) throw error;
          return unchanged("Couldn’t save image changes.");
        }
      }
      if (pass || !ceiling || blob.size <= ceiling) {
        if (blob.size >= lossless.size) return unchanged("The embedded images couldn’t be reduced further.");
        const pdfNote =
          skippedId !== undefined
            ? "One image skipped."
            : Number.isFinite(reducedDpi)
              ? `Resolution reduced to ${Math.max(1, Math.round(reducedDpi))} DPI`
              : undefined;
        return { blob, pdfMode: "smart", imagesOptimized, pdfNote };
      }
    }
    throw new Error(failure);
  } finally {
    doc.close();
  }
}

self.onmessage = async ({ data }: MessageEvent<Job>) => {
  try {
    self.postMessage({ result: await optimize(data) });
  } catch (error) {
    self.postMessage({
      error: isMemoryError(error)
        ? memoryFailure
        : error instanceof Error && error.message === protectedFile
          ? protectedFile
          : failure,
    });
  }
};
