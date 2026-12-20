import { pdfResources } from "./pdf-resources";
import {
  createQpdfImageStreams,
  type PdfDocument,
  type QpdfImageStreams,
  type Result,
} from "@lipoe/browser-qpdf";
import wasmUrl from "@lipoe/browser-qpdf/qpdf-image-stream.wasm?url";
import { jpegForDecode, MAX_SAMPLES, planImages, type Candidate } from "./pdf-images";
import type { Settings } from "./types";
import { jpegScale, encodeScales, encodeTask, type EncodePayload, type EncodeSource } from "./pdf-encode";
import { EncodePool } from "./pdf-encode-pool";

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

function readSource(doc: PdfDocument, { image }: Candidate, forceSamples = false): EncodeSource | undefined {
  const { objId, generation, width, height, encoding } = image;
  if (!forceSamples && encoding?.kind === "jpeg") {
    const encoded = doc.readImage(objId, generation);
    const blob = encoded.ok && jpegForDecode(encoded.value.data, image);
    if (blob) return { kind: "jpeg", blob };
  }
  if (width * height > MAX_SAMPLES) return;
  const samples = doc.getImageStreamData(objId, generation);
  if (samples.ok) return { kind: "samples", data: samples.value, classify: encoding?.kind === "samples" };
}

function payloadFor(
  candidate: Candidate,
  dpi: number,
  quality: number,
  budget: number,
  source: EncodeSource,
): EncodePayload {
  const { image, nativeDpi } = candidate;
  const { width, height, streamLength } = image;
  const { maxScale, decodeScale } = encodeScales(width, height, image.encoding?.kind, nativeDpi, dpi);
  return {
    source,
    width,
    height,
    streamLength,
    nativeDpi,
    quality,
    budget,
    maxScale,
    decodeScale,
    gray: image.colorSpaceInfo?.components === 1,
  };
}

function candidateBytes(candidate: Candidate, dpi: number) {
  const { image, nativeDpi } = candidate;
  const { width, height } = image;
  const { maxScale, decodeScale } = encodeScales(width, height, image.encoding?.kind, nativeDpi, dpi);
  // Raw samples also need the channel buffer and an RGBA conversion.
  const extra = image.encoding?.kind === "samples" ? 7 : 0;
  return width * height * (4 * (jpegScale(decodeScale) ** 2 + maxScale ** 2) + extra);
}

const { pixelBytes: poolMemory, encoders } = pdfResources(globalThis.navigator ?? {});

function poolSizeFor(candidates: Candidate[], dpi: number) {
  const max = Math.min(candidates.length, encoders);
  if (max < 2) return 0;
  const pixels = candidates.reduce((sum, candidate) => sum + candidate.image.width * candidate.image.height, 0);
  if (pixels < 1_500_000) return 0;
  // Avoid starting workers that could never fit even the smallest images.
  const smallest = candidates.reduce((min, c) => Math.min(min, candidateBytes(c, dpi)), Infinity);
  return Math.min(max, Math.floor(poolMemory / smallest));
}

// Distinct, unwrapped JPEG streams survive lossless packing verbatim.
// Their combined length bounds the smallest possible lossless rewrite.
// Any possible duplicate goes through normal deduplication and planning.
function scanImages(doc: PdfDocument, pages: number) {
  const candidates = planImages(doc, pages);
  if (candidates.length < 8) return;
  const lengths = new Set<number>();
  const collisions = new Set<number>();
  for (const { image } of candidates) {
    if (image.filter !== "/DCTDecode" || image.encoding?.kind !== "jpeg") return;
    if (lengths.has(image.streamLength)) collisions.add(image.streamLength);
    lengths.add(image.streamLength);
  }
  const seen = new Set<string>();
  for (const { image } of candidates) {
    if (!collisions.has(image.streamLength)) continue;
    const encoded = doc.readImage(image.objId, image.generation);
    if (!encoded.ok) return;
    const data = encoded.value.data;
    let hash = 0;
    for (let i = 0; i < data.length; i += 127) hash = Math.imul(hash ^ data[i], 16777619);
    const key = image.streamLength + ":" + hash;
    if (seen.has(key)) return;
    seen.add(key);
  }
  return candidates;
}

interface Job {
  file: File;
  fileId: number;
  pages: number | MessagePort;
  settings: Settings;
}

let engine: QpdfImageStreams | undefined;
// Only cache the immutable rewrite. Never reuse a mutated QPDF document.
interface Rewrite {
  fileId: number;
  pages: number;
  blob: Blob;
  packed: boolean;
  noImages?: boolean;
  smart?: { dpi: number; quality: number; result: { blob: Blob; imagesOptimized: number; pdfMode: "smart" } };
}
let previous: Rewrite | undefined;
let lastScan: { fileId: number; pages: number; minimum: number; smart: NonNullable<Rewrite["smart"]> } | undefined;

// Inspection can run alongside image encoding, but the worker must not
// modify, serialize or cache a document until PDF.js clears it.
function inspectedPages(port: MessagePort) {
  return new Promise<number>((resolve) => {
    port.onmessage = ({ data }) => {
      port.close();
      resolve(data);
    };
  });
}

async function optimize({ file, fileId, settings, pages: expected }: Job) {
  const { ceiling, pdfMode, dpi } = settings;
  if (lastScan?.fileId !== fileId || lastScan.pages !== expected) lastScan = undefined;
  if (lastScan && pdfMode === "smart" && (!ceiling || ceiling < lastScan.minimum)) {
    const { smart } = lastScan;
    if (smart.dpi === dpi && smart.quality === settings.quality && (!ceiling || smart.result.blob.size <= ceiling))
      return smart.result;
  }
  const cached = previous?.fileId === fileId && previous.pages === expected ? previous : undefined;
  if (cached && (pdfMode === "lossless" || (ceiling && cached.blob.size <= ceiling)))
    return { blob: cached.blob, pdfMode: "lossless" };
  if (cached?.noImages) return { blob: cached.blob, pdfMode: "lossless", noEligibleImages: true };
  // A full-quality result that already fits needs no budget search.
  const smart = cached?.smart;
  if (smart && smart.dpi === dpi && smart.quality === settings.quality && (!ceiling || smart.result.blob.size <= ceiling))
    return smart.result;
  previous = cached;
  const [qpdf, buffer] = await Promise.all([
    engine ?? createQpdfImageStreams({ locateFile: () => wasmUrl }),
    (cached?.packed ? cached.blob : file).arrayBuffer(),
  ]);
  engine = qpdf;
  let bytes: Uint8Array = new Uint8Array(buffer);
  const open = () => checked(qpdf.loadPdf(bytes));
  let doc = open();
  let pool: EncodePool | undefined;
  try {
    if (checked(doc.isEncrypted())) throw new Error(protectedFile);
    const pages = checked(doc.getPageCount());
    if (!pages || (typeof expected === "number" && pages !== expected)) throw new Error(failure);
    const inspection = typeof expected === "number" ? undefined : inspectedPages(expected);

    // QPDF discards unreachable objects and compresses eligible data streams.
    // Avoid any image loss if this alone achieves the requested file size.
    const direct = !cached && !ceiling && pdfMode === "smart" && pages >= 8 &&
      file.size >= 4 * 1024 * 1024 && file.size <= 32 * 1024 * 1024
      ? scanImages(doc, pages)
      : undefined;
    if (!direct && inspection && await inspection !== pages) throw new Error(failure);
    const rewrite = cached
      ? { blob: cached.blob, packed: cached.packed ? bytes : undefined }
      : direct ? undefined : await write(doc, qpdf, pages);
    let lossless = rewrite?.blob ?? file;
    const packed = rewrite?.packed;
    if (rewrite) previous = cached ?? { fileId, pages, blob: lossless, packed: !!packed };
    if (pdfMode === "lossless" || (ceiling && lossless.size <= ceiling)) {
      return { blob: lossless, pdfMode: "lossless" };
    }
    // Plan against the actual compacted document. Shared photos now have
    // one object, one budget and one resolution based on their largest use.
    if (packed && !cached) {
      doc.close();
      bytes = packed;
      doc = open();
    }
    const candidates = direct ?? planImages(doc, pages);
    const restoreLossless = async () => {
      doc.close();
      doc = open();
      const original = await write(doc, qpdf, pages);
      lossless = original.blob;
      previous = { fileId, pages, blob: lossless, packed: !!original.packed };
    };
    const unchanged = async (pdfNote: string) => {
      if (direct && lossless === file) await restoreLossless();
      return { blob: lossless, pdfMode: "lossless", pdfNote };
    };
    if (!candidates.length) {
      if (previous) previous.noImages = true;
      return { blob: lossless, pdfMode: "lossless", noEligibleImages: true };
    }
    const imageBytes = candidates.reduce((sum, c) => sum + c.image.streamLength, 0);
    const overhead = lossless.size - imageBytes;
    // Allocate the remaining budget by source bytes. Roll savings forward.
    // If uneven images defeat the estimate, retry from pristine samples at
    // the supported floor. Never re-encode a previously compressed result.
    const startAtFloor = ceiling !== null && ceiling <= overhead;
    if (direct) void import("./pdf-structure").catch(() => {});
    const poolSize = poolSizeFor(candidates, startAtFloor ? 72 : dpi);
    if (poolSize > 1) {
      try {
        pool = new EncodePool(poolSize);
      } catch {
        pool = undefined;
      }
    }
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
      let cursor = 0;
      const encodeDpi = pass ? 72 : dpi;
      const encodeQuality = pass ? 0.35 : settings.quality;
      const encode = async (candidate: Candidate, budget: number) => {
        try {
          const source = readSource(doc, candidate);
          if (!source) return;
          const payload = payloadFor(candidate, encodeDpi, encodeQuality, budget, source);
          if (pool) {
            try {
              const result = await pool.run(payload);
              // Undefined means the image was checked and should stay as-is.
              if (result !== "fallback") return result;
            } catch (error) {
              if (isMemoryError(error)) throw error;
              // A transferred buffer may have been detached before the failure.
              if (source.kind === "samples") {
                const fresh = readSource(doc, candidate);
                if (!fresh) return;
                payload.source = fresh;
              }
            }
          }
          const result = await encodeTask(payload);
          if (result !== "fallback") return result;
          const samples = readSource(doc, candidate, true);
          if (!samples) return;
          const fallback = await encodeTask({ ...payload, source: samples });
          return fallback === "fallback" ? undefined : fallback;
        } catch (error) {
          if (isMemoryError(error)) throw error;
          return undefined;
        }
      };
      // With no byte budget, independent images can run continuously.
      // Limit the window by the largest bitmap, and bound buffered outputs.
      const largest = direct ? candidates.reduce((max, c) => Math.max(max, candidateBytes(c, encodeDpi)), 1) : 0;
      const lanes = largest && pool ? Math.min(pool.size, Math.floor(poolMemory / largest)) : 0;
      while (cursor < candidates.length) {
        const batch: Candidate[] = [];
        let bytesForBatch = 0;
        while (cursor < candidates.length && batch.length < (lanes ? candidates.length : (pool?.size ?? 1))) {
          const candidate = candidates[cursor];
          if (candidate.image.objId === skippedId) {
            if (batch.length) break;
            remaining -= candidate.image.streamLength;
            available -= candidate.image.streamLength;
            cursor++;
            continue;
          }
          const estimate = candidateBytes(candidate, encodeDpi);
          if (!lanes && batch.length && bytesForBatch + estimate > poolMemory) break;
          bytesForBatch += estimate;
          batch.push(candidate);
          cursor++;
        }
        if (!batch.length) break;
        self.postMessage({ progress: `Optimizing image ${cursor - batch.length + 1} of ${candidates.length}…` });
        const outputs = new Array<Awaited<ReturnType<typeof encode>>>(batch.length);
        let next = 0;
        await Promise.all(Array.from({ length: lanes || batch.length }, async () => {
          while (next < batch.length) {
            const i = next++;
            if (lanes && i && i % lanes === 0)
              self.postMessage({progress: `Optimizing image ${i + 1} of ${candidates.length}…`});
            const candidate = batch[i];
            const budget = ceiling ? available * (candidate.image.streamLength / remaining) : Infinity;
            try {
              outputs[i] = await encode(candidate, budget);
            } catch (error) {
              next = batch.length;
              throw error;
            }
          }
        }));
        if (direct && inspection && await inspection !== pages) throw new Error(failure);
        for (const [index, candidate] of batch.entries()) {
          const { objId, generation, streamLength } = candidate.image;
          const output = outputs[index];
          if (output) {
            const replaced = doc.replaceImageStream(objId, generation, new Uint8Array(output.data), {
              width: output.width,
              height: output.height,
              filter: "DCTDecode",
            });
            if (!replaced.ok) {
              if (isMemoryError(replaced.error)) throw new Error(memoryFailure);
              if (skippedId !== undefined) return await unchanged("Image replacement failed.");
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
          available -= output?.size ?? streamLength;
          remaining -= streamLength;
        }
      }
      // Release decoder heaps before QPDF allocates the output and reopens
      // the packed copy. Only a pending size-limit retry needs these workers.
      if (!ceiling || pass) {
        pool?.close();
        pool = undefined;
      }
      let blob = lossless;
      if (imagesOptimized) {
        try {
          blob = packed
            ? new Blob([checked(doc.writePdf()) as BlobPart], { type: "application/pdf" })
            : (await write(doc, qpdf, pages)).blob;
        } catch (error) {
          if (isMemoryError(error)) throw error;
          return await unchanged("Couldn’t save image changes.");
        }
      }
      if (direct && blob.size >= imageBytes) await restoreLossless();
      if (pass || !ceiling || blob.size <= ceiling) {
        if (blob.size >= lossless.size) return await unchanged("The embedded images couldn’t be reduced further.");
        const pdfNote =
          skippedId !== undefined
            ? "One image skipped."
            : Number.isFinite(reducedDpi)
              ? `Resolution reduced to ${Math.max(1, Math.round(reducedDpi))} DPI`
              : undefined;
        const result = { blob, pdfMode: "smart" as const, imagesOptimized, pdfNote };
        if (direct && skippedId === undefined && blob.size < imageBytes)
          lastScan = { fileId, pages, minimum: imageBytes, smart: { dpi, quality: settings.quality, result } };
        if (previous && !ceiling && skippedId === undefined && blob.size + lossless.size <= 32 * 1024 * 1024)
          previous.smart = { dpi, quality: settings.quality, result };
        return result;
      }
    }
    throw new Error(failure);
  } finally {
    pool?.close();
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
