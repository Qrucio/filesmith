import { formatLabel } from "./format";
import { imageMetadata } from "./image-metadata";
import { fitsCanvas } from "./canvas-limits";
import type { Format, Verdict } from "./types";
import {
  detailScore,
  fitImage,
  imageBounds,
  outputSize,
  WEBP_MAX_EDGE,
  type Dims,
  type ImageInfo,
  type ImageJob,
  type ImageSettings,
  type MeasureResult,
} from "./image-fit";

const invalid = "This image couldn't be decoded. Try another JPEG, PNG, WebP or AVIF file.";

function surface(w: number, h: number) {
  if (!fitsCanvas(w, h)) throw new Error("This canvas is too large. Choose a smaller longest side.");
  const canvas = new OffscreenCanvas(w, h);
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("Unable to allocate an image canvas. Try a smaller image.");
  ctx.imageSmoothingQuality = "high";
  return ctx;
}

function draw(bitmap: ImageBitmap, dims: Dims, matte = false) {
  const ctx = surface(dims.w, dims.h);
  if (matte) {
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, dims.w, dims.h);
  }
  ctx.drawImage(bitmap, 0, 0, dims.w, dims.h);
  return ctx;
}

// Thumbnail sampling misses isolated transparent pixels. Inspect the entire
// alpha channel, one band at a time so scratch space stays bounded.
function transparent(bitmap: ImageBitmap) {
  const { width, height } = bitmap;
  const cols = Math.min(width, 8192);
  const rows = Math.min(height, 8192, Math.floor(1_048_576 / cols));
  const ctx = surface(cols, rows);
  ctx.globalCompositeOperation = "copy";
  try {
    for (let y = 0; y < height; y += rows) {
      const h = Math.min(rows, height - y);
      for (let x = 0; x < width; x += cols) {
        const w = Math.min(cols, width - x);
        ctx.drawImage(bitmap, x, y, w, h, 0, 0, w, h);
        const { data } = ctx.getImageData(0, 0, w, h);
        for (let i = 3; i < data.length; i += 4) if (data[i] < 255) return true;
      }
    }
    return false;
  } finally {
    ctx.canvas.width = 0;
  }
}

function dataURL(blob: Blob) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

// Downsampling creates thousands of intermediate colors in even a two-color
// drawing. Sample the original pixel grid for both classification and sizing.
function mosaic(bitmap: ImageBitmap, tile: number) {
  const w = Math.min(tile * 4, bitmap.width);
  const h = Math.min(tile * 4, bitmap.height);
  const ctx = surface(w, h);
  for (let x = 0; x < w; x += tile) {
    for (let y = 0; y < h; y += tile) {
      const tw = Math.min(tile, w - x);
      const th = Math.min(tile, h - y);
      const sx = Math.round(((x + tw / 2) * bitmap.width) / w - tw / 2);
      const sy = Math.round(((y + th / 2) * bitmap.height) / h - th / 2);
      ctx.drawImage(bitmap, sx, sy, tw, th, x, y, tw, th);
    }
  }
  return ctx;
}

function classify(bitmap: ImageBitmap, gray: boolean) {
  // Sample more than 256 positions on each axis for large one-directional gradients.
  const ctx = mosaic(bitmap, fitsCanvas(bitmap.width, bitmap.height) ? 40 : 256);
  try {
    const { width, height } = ctx.canvas;
    const pixels = new Uint32Array(ctx.getImageData(0, 0, width, height).data.buffer);
    const colors = new Set<number>();
    let repeated = 0;
    for (let i = 0; i < pixels.length; i++) {
      if (colors.size <= 256) colors.add(pixels[i]);
      if (i % width && pixels[i] === pixels[i - 1]) repeated++;
    }
    const palette = colors.size <= (gray ? 64 : 256);
    return palette || repeated > pixels.length * 0.5;
  } finally {
    ctx.canvas.width = 0;
  }
}

async function inspect(
  bitmap: ImageBitmap,
  sourceFormat: Format,
  metadata: Awaited<ReturnType<typeof imageMetadata>>,
): Promise<ImageInfo> {
  const { jpegSize, bitDepth, hasProfile, pngColorType } = metadata;
  const width = jpegSize?.w ?? bitmap.width;
  const height = jpegSize?.h ?? bitmap.height;
  const hasAlpha = sourceFormat !== "jpeg" && transparent(bitmap);
  const dims = outputSize(width, height, 144);
  const ctx = draw(bitmap, dims);
  let thumb: string;
  try {
    thumb = await dataURL(
      await ctx.canvas.convertToBlob({
        type: hasAlpha ? "image/png" : "image/jpeg",
        quality: 0.8,
      }),
    );
  } finally {
    ctx.canvas.width = 0;
  }

  const graphic = (sourceFormat === "png" || sourceFormat === "webp") && classify(bitmap, pngColorType === 0);
  // Auto uses widely supported formats, even for WebP inputs. Preserve
  // transparency, artwork and color-managed PNGs unless explicitly converted.
  let format: Exclude<Format, "webp"> =
    sourceFormat === "webp" ? (hasAlpha || graphic ? "png" : "jpeg") : sourceFormat;
  if (
    sourceFormat === "png" &&
    !hasAlpha &&
    !graphic &&
    !hasProfile &&
    !metadata.preservePng &&
    bitDepth === 8 &&
    pngColorType !== 3
  )
    format = "jpeg";
  const quality = { jpeg: 0.8, avif: 0.5, png: 1 }[format];
  return {
    width,
    height,
    sourceFormat,
    format,
    quality,
    thumb,
    hasAlpha,
    hasProfile,
    bitDepth,
    graphic,
    jpegTrim: metadata.jpegTrim,
  };
}

// Use the single-threaded builds. The queue already runs workers in parallel,
// and these don't require cross-origin isolation or an extra thread pool.
async function avifCodec() {
  const { default: factory } = await import("@jsquash/avif/codec/enc/avif_enc.js");
  return factory({ noInitialRun: true });
}

let avif: Awaited<ReturnType<typeof avifCodec>>;

// Copy complete PNG chunks, preserving their checksums. If metadata removal
// would discard a color transform or orientation, use the rendered pixels.
async function pngSamples(file: File, strip: boolean) {
  const data = new Uint8Array(await file.arrayBuffer());
  const view = new DataView(data.buffer);
  let end = 8;
  for (let i = 8; i + 12 <= data.length;) {
    const length = view.getUint32(i) + 12;
    if (i + length > data.length) return;
    const type = String.fromCharCode(...data.subarray(i + 4, i + 8));
    if (strip && (type === "eXIf" || type === "iCCP")) return;
    if (
      ["IHDR", "PLTE", "tRNS", "IDAT", "IEND", "gAMA", "cHRM", "sRGB", "sBIT", "cICP"].includes(type) ||
      (!strip && (type === "iCCP" || type === "eXIf"))
    ) {
      data.copyWithin(end, i, i + length);
      end += length;
    }
    if (type === "IEND") return data.subarray(0, end);
    i += length;
  }
}

// Copy integer-aligned scanlines. Resizing individual strips would create
// seams. Any size change happens once on the whole bitmap before this step.
function tiledPixels(bitmap: ImageBitmap) {
  const { width, height } = bitmap;
  const pixels = new ImageData(width, height);
  const rows = Math.min(height, Math.floor(1_048_576 / width));
  const ctx = surface(width, rows);
  ctx.globalCompositeOperation = "copy";
  try {
    for (let y = 0; y < height; y += rows) {
      const h = Math.min(rows, height - y);
      ctx.drawImage(bitmap, 0, y, width, h, 0, 0, width, h);
      pixels.data.set(ctx.getImageData(0, 0, width, h).data, y * width * 4);
    }
    return pixels;
  } finally {
    ctx.canvas.width = 0;
  }
}

function encoder(bitmap: ImageBitmap, format: Format, settings?: ImageSettings, file?: File) {
  let ctx: OffscreenCanvasRenderingContext2D;
  let pixels: ImageData | undefined;
  let nativeWebP: boolean | undefined;
  let tiled: ImageBitmap | undefined;
  function releaseTile() {
    if (tiled && tiled !== bitmap) tiled.close();
    tiled = undefined;
    pixels = undefined;
  }
  let originalSamples = false;
  let paletteSize: number | undefined;

  return {
    get originalSamples() {
      return originalSamples;
    },
    get paletteSize() {
      return paletteSize;
    },
    get reference() {
      return tiled ?? ctx.canvas;
    },
    dispose() {
      releaseTile();
      if (ctx) {
        ctx.canvas.width = 0;
        pixels = undefined;
      }
    },
    async encode({ w, h }: Dims, quality: number) {
      paletteSize = undefined;
      if ((format === "webp" && !fitsCanvas(w, h)) || (settings?.indexedPng && !settings.canvasOnly)) {
        if (tiled?.width !== w || tiled.height !== h) {
          releaseTile();
          tiled =
            w === bitmap.width && h === bitmap.height
              ? bitmap
              : await createImageBitmap(bitmap, { resizeWidth: w, resizeHeight: h, resizeQuality: "high" });
          if (tiled.width !== w || tiled.height !== h)
            throw new Error("This browser couldn't resize the image.");
          pixels = tiledPixels(tiled);
        }
        if (format === "png") {
          const { encodeLargePng } = await import("./indexed-png");
          const result = await encodeLargePng(pixels!, settings?.ceiling);
          paletteSize = result.colors;
          return result.blob;
        }
        const { default: encode } = await import("@jsquash/webp/encode.js");
        const data = await encode(
          pixels!,
          quality === 1
            ? { lossless: 1, exact: 1, method: 3 }
            : { quality: Math.round(quality * 100), alpha_quality: 100, method: 3 },
        );
        return new Blob([data], { type: "image/webp" });
      }
      if (tiled) releaseTile();
      if (!ctx || ctx.canvas.width !== w || ctx.canvas.height !== h) {
        if (ctx) ctx.canvas.width = 0;
        ctx = draw(bitmap, { w, h }, format === "jpeg");
        pixels = undefined;
      }
      const type = "image/" + format;
      if (format === "avif") {
        const { defaultOptions } = await import("@jsquash/avif/meta.js");
        avif ??= await avifCodec();
        pixels ??= ctx.getImageData(0, 0, w, h);
        const encoded = avif.encode(new Uint8Array(pixels.data.buffer), w, h, {
          ...defaultOptions,
          quality: Math.round(quality * 100),
          qualityAlpha: 100,
          // Trade a little more CPU for detail on single, small encodes.
          speed: settings && !settings.ceiling && w * h <= 1_000_000 ? 8 : 9,
        });
        if (!encoded) throw new Error("AVIF encoding failed. Try WebP or a smaller image.");
        return new Blob([encoded], { type });
      }
      // Plain format changes use the lossless canvas encoder below. Running
      // OxiPNG on a full photo can take seconds even with compression off.
      if (format === "png" && !settings?.nativePng) {
        const codec = await import("@jsquash/oxipng/codec/pkg/squoosh_oxipng.js");
        await codec.default();
        const level = w * h > 1_000_000 ? 1 : 2;
        // A canvas round trip premultiplies alpha and reduces 16-bit PNGs to
        // 8 bits. Optimize the original samples directly whenever possible.
        const samples =
          settings?.sourceFormat === "png" &&
          file &&
          w === (settings.sourceSize?.w ?? bitmap.width) &&
          h === (settings.sourceSize?.h ?? bitmap.height)
            ? await pngSamples(file, settings.reencode)
            : undefined;
        originalSamples = !!samples;
        const png = samples
          ? codec.optimise(samples, level, false, false)
          : codec.optimise_raw(ctx.getImageData(0, 0, w, h).data, w, h, level, false, false);
        return new Blob([png as BlobPart], { type });
      }
      if (format === "jpeg") {
        const { default: mozjpeg } = await import("@jsquash/jpeg/encode.js");
        pixels ??= ctx.getImageData(0, 0, w, h);
        const jpeg = await mozjpeg(pixels, {
          quality: Math.round(quality * 100),
          quant_table: 2,
          ...(settings?.graphic && { auto_subsample: false, chroma_subsample: 1 }),
        });
        return new Blob([jpeg], { type });
      }
      if (format === "webp") {
        // Unsupported canvas formats silently fall back to PNG in some browsers.
        nativeWebP ??= (await surface(1, 1).canvas.convertToBlob({ type })).type === type;
        if (!nativeWebP) {
          const { default: encode } = await import("@jsquash/webp/encode.js");
          pixels ??= ctx.getImageData(0, 0, w, h);
          return new Blob([await encode(pixels, { quality: quality * 100 })], { type });
        }
      }
      const blob = await ctx.canvas.convertToBlob({ type, quality });
      if (!blob.size || blob.type !== type) throw new Error("Encoding failed. Try a smaller image.");
      return blob;
    },
  };
}

/** Sample aligned pixels at output resolution, so resizing is reported
 * separately from compression noise. Compare both over white for alpha. */
async function compare(input: OffscreenCanvas | ImageBitmap, blob: Blob, probing = false) {
  if (!probing) self.postMessage({ progress: "Checking output…" });
  const output = await createImageBitmap(blob);
  try {
    const { width, height } = input;
    if (output.width !== width || output.height !== height) {
      throw new Error(
        "Encoded dimensions changed unexpectedly. Choose a smaller longest side or another format.",
      );
    }
    const w = Math.min(96, width),
      h = Math.min(96, height);
    const ctx = surface(w, h);
    ctx.fillStyle = "#fff";
    const sample = (src: OffscreenCanvas | ImageBitmap, x: number, y: number) => {
      ctx.fillRect(0, 0, w, h);
      ctx.drawImage(src, x, y, w, h, 0, 0, w, h);
      return ctx.getImageData(0, 0, w, h).data;
    };
    const cols = Math.min(4, Math.ceil(width / w));
    const rows = Math.min(4, Math.ceil(height / h));
    let error = 0;
    for (let i = 0; i < cols; i++) {
      for (let j = 0; j < rows; j++) {
        const x = Math.round(((width - w) * (i + 0.5)) / cols);
        const y = Math.round(((height - h) * (j + 0.5)) / rows);
        const a = sample(input, x, y);
        const b = sample(output, x, y);
        for (let k = 0; k < a.length; k++) error += (a[k] - b[k]) ** 2;
      }
    }
    const mse = error / (w * h * rows * cols * 3);
    const psnr = mse ? Math.round(100 * Math.log10(255 ** 2 / mse)) / 10 : Infinity;
    const verdict: Verdict = psnr >= 38 ? "indistinguishable" : psnr >= 29 ? "softened" : "artifacted";
    return { psnr, verdict };
  } finally {
    output.close();
  }
}

// For expensive encoders, try the search on a mosaic of unscaled tiles first.
// A thumbnail would discard the fine detail that makes an image expensive.
// The estimate only seeds the search. The final blob is always verified.
async function seedSearch(bitmap: ImageBitmap, native: Dims, settings: ImageSettings) {
  const { ceiling, format } = settings;
  if (
    !ceiling ||
    format === "png" ||
    native.w * native.h < 2_000_000 ||
    native.w !== bitmap.width ||
    native.h !== bitmap.height ||
    Math.min(native.w, native.h) < 512
  )
    return;
  const tile = 128;
  const w = 4 * tile,
    h = 4 * tile;
  const sample = mosaic(bitmap, tile).canvas.transferToImageBitmap();
  try {
    const budget = Math.ceil((ceiling * w * h) / (native.w * native.h));
    const fit = await fitImage({ w, h }, { ...settings, ceiling: budget }, encoder(sample, format).encode);
    return { quality: fit.w === w ? fit.quality : 0 };
  } finally {
    sample.close();
  }
}

async function convert(
  bitmap: ImageBitmap,
  settings: ImageSettings,
  file?: File,
  { probing = false, initialQuality }: { probing?: boolean; initialQuality?: number } = {},
): Promise<MeasureResult> {
  const size = settings.sourceSize ?? { w: bitmap.width, h: bitmap.height };
  const { dims: native, resizeReason } = imageBounds(size.w, size.h, settings);
  const codec = encoder(bitmap, settings.format, settings, file);
  try {
    const format = formatLabel(settings.format);
    if (!probing)
      self.postMessage({
        progress: settings.ceiling
          ? `Fitting ${format} to size limit…`
          : settings.format === "png" && !settings.nativePng
            ? "Optimizing PNG…"
            : `Encoding ${format}…`,
      });
    // Only an explicit WebP export can use the lossless WebP encoder.
    if (
      settings.format === "webp" &&
      settings.tryLosslessWebP &&
      fitsCanvas(native.w, native.h) &&
      Math.max(native.w, native.h) <= WEBP_MAX_EDGE
    ) {
      const { w, h } = native;
      const ctx = draw(bitmap, native);
      try {
        const { default: encode } = await import("@jsquash/webp/encode.js");
        const bytes = await encode(ctx.getImageData(0, 0, w, h), {
          quality: 75,
          method: 4,
          lossless: 1,
          exact: 1,
        });
        const blob = new Blob([bytes], { type: "image/webp" });
        if (!settings.ceiling || blob.size <= settings.ceiling) {
          const stats = await compare(ctx.canvas, blob);
          if (stats.psnr === Infinity)
            return {
              blob,
              bytes: blob.size,
              width: w,
              height: h,
              quality: 1,
              lossless: true,
              resizeReason,
              ...stats,
            };
        }
      } catch (error) {
        if (!settings.ceiling) throw error;
      } finally {
        ctx.canvas.width = 0;
      }
    }
    const seed =
      initialQuality === undefined ? await seedSearch(bitmap, native, settings) : { quality: initialQuality };
    let result = await fitImage(native, settings, codec.encode, seed);
    // When the input is already compressed, the first encode may save nothing.
    // Reuse the first encode and search for a modest saving at the same size.
    if (
      file &&
      settings.automatic &&
      !settings.ceiling &&
      settings.format !== "png" &&
      file.size >= 8192 &&
      result.blob.size > file.size * 0.9
    ) {
      result = await fitImage(
        native,
        { ...settings, ceiling: Math.floor(file.size * 0.9), keepDimensions: true },
        codec.encode,
        {
          blob: result.blob,
          quality: result.quality,
          minimumQuality: { jpeg: 68, webp: 64, avif: 40 }[settings.format],
        },
      );
    }
    const { w, h, blob, quality, blockedReason } = result;
    const stats = await compare(codec.reference, blob, probing);
    const reason = w < native.w || h < native.h ? "limit" : resizeReason;
    return {
      blob,
      bytes: blob.size,
      width: w,
      height: h,
      quality,
      blockedReason,
      ...stats,
      resizeReason: reason,
      originalSamples: codec.originalSamples,
      paletteSize: codec.paletteSize,
      lossless: settings.format === "webp" && quality === 1 && !fitsCanvas(w, h),
    };
  } finally {
    codec.dispose();
  }
}

async function autoFit(bitmap: ImageBitmap, settings: ImageSettings, file?: File): Promise<MeasureResult> {
  const { autoFormats, ceiling } = settings;
  if (!autoFormats || !ceiling) return convert(bitmap, settings, file);

  const dims = outputSize(bitmap.width, bitmap.height, settings.maxEdge);
  const area = dims.w * dims.h;
  // Fit small images directly. For large photos, compare identical unscaled
  // crops at the target bytes per pixel before spending time on a full encode.
  let probe: ImageBitmap | undefined;
  if (area > 1_000_000) {
    if (dims.w === bitmap.width && dims.h === bitmap.height) {
      probe = mosaic(bitmap, 96).canvas.transferToImageBitmap();
    } else {
      const scaled = await createImageBitmap(bitmap, {
        resizeWidth: dims.w,
        resizeHeight: dims.h,
        resizeQuality: "high",
      }).catch(() => undefined);
      if (scaled) {
        try {
          probe = mosaic(scaled, 96).canvas.transferToImageBitmap();
        } finally {
          scaled.close();
        }
      }
    }
  }
  const sampleArea = probe ? probe.width * probe.height : area;
  const ranked: { format: Format; score: number; result?: MeasureResult; initialQuality?: number }[] = [];
  let failure: unknown;
  try {
    for (const format of autoFormats) {
      self.postMessage({ progress: `Comparing formats · ${formatLabel(format)}…` });
      try {
        const options = { ...settings, format };
        const result = probe
          ? await convert(
              probe,
              {
                ...options,
                sourceSize: undefined,
                ceiling: Math.max(1, Math.ceil((ceiling * sampleArea) / area)),
              },
              undefined,
              { probing: true },
            )
          : await convert(bitmap, options, file, { probing: true });
        if (
          !probe &&
          format === "png" &&
          !result.blockedReason &&
          result.width === dims.w &&
          result.height === dims.h
        ) {
          // Nothing can improve on a full-size, lossless PNG that already fits.
          return { ...result, imageFormat: format };
        }
        const score = detailScore(result.psnr, (result.width * result.height) / sampleArea);
        // Prefer the input format when the difference is negligible.
        ranked.push({
          format,
          score: result.blockedReason ? -Infinity : score + (format === settings.sourceFormat ? 0.5 : 0),
          result: probe ? undefined : result,
          // Reuse the trial instead of running a second crop search.
          initialQuality:
            probe && !result.blockedReason && format !== "png"
              ? result.width === probe.width
                ? result.quality
                : 0
              : undefined,
        });
      } catch (error) {
        // A browser may lack a particular decoder or run out of codec memory.
        failure ??= error;
        if (probe) ranked.push({ format, score: -Infinity });
      }
    }
  } finally {
    probe?.close();
  }
  ranked.sort((a, b) => b.score - a.score);
  let best: MeasureResult | undefined;
  let bestScore = -Infinity;
  for (const candidate of ranked) {
    try {
      const { format } = candidate;
      const result =
        candidate.result ??
        (await convert(bitmap, { ...settings, format }, file, {
          initialQuality: candidate.initialQuality,
        }));
      if (result.blob.type !== "image/" + format) continue;
      const retained = (result.width * result.height) / area;
      const score = detailScore(result.psnr, retained);
      const output = {
        ...result,
        imageFormat: format,
        comparedFormats: ranked.length > 1,
        detailWarning: score < 29 || retained < 0.25,
      };
      if (result.blockedReason || result.bytes > ceiling) {
        best ??= output;
        continue;
      }
      if (score > bestScore) {
        best = output;
        bestScore = score;
      }
      // A crop can be unrepresentative. Try the alternatives if the full
      // result would lose substantial detail, or if it missed the limit.
      if (!probe || !output.detailWarning) break;
    } catch (error) {
      failure ??= error;
    }
  }
  if (best) return best;
  throw failure ?? new Error("No supported image encoder could produce an output.");
}

function decodeSize({ w, h }: Dims, settings: ImageSettings) {
  if (!settings.autoFormats) return imageBounds(w, h, settings).dims;
  // Decode once for the largest viable candidate. A tiled WebP may preserve
  // pixels that JPEG and AVIF would discard to fit the canvas.
  const candidates = settings.autoFormats.map((format) =>
    imageBounds(w, h, { ...settings, format, keepDimensions: false }),
  );
  const largest = candidates.reduce((a, b) => (a.dims.w * a.dims.h >= b.dims.w * b.dims.h ? a : b));
  if (settings.keepDimensions && largest.resizeReason) return imageBounds(w, h, settings).dims;
  return largest.dims;
}

self.onmessage = async ({ data }: MessageEvent<ImageJob>) => {
  try {
    const source = data.type === "inspect" ? data.file : data.source;
    const metadata = data.type === "inspect" ? await imageMetadata(data.file, data.format) : {};
    const size = data.type === "inspect" ? metadata.jpegSize : data.settings.sourceSize;
    let resize: Dims | undefined;
    if (size && !fitsCanvas(size.w, size.h)) {
      resize =
        data.type === "inspect"
          ? outputSize(size.w, size.h, 144)
          : decodeSize(size, data.settings);
      if (resize.w === size.w && resize.h === size.h) resize = undefined;
    } else {
      // At ordinary sizes the decoder is authoritative about orientation.
      delete metadata.jpegSize;
    }
    const bitmap = await createImageBitmap(
      source,
      resize ? { resizeWidth: resize.w, resizeHeight: resize.h, resizeQuality: "high" } : {},
    ).catch(() => {
      throw new Error(resize ? "This browser couldn't decode the large image. Try a smaller source." : invalid);
    });
    try {
      const result =
        data.type === "measure"
          ? await autoFit(bitmap, data.settings, source)
          : await inspect(bitmap, data.format, metadata);
      self.postMessage({ result });
    } finally {
      bitmap.close();
    }
  } catch (error) {
    self.postMessage({ error: (error instanceof Error && error.message) || invalid });
  }
};
