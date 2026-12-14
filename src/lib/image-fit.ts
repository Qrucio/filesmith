import { canvasScale, fitsCanvas } from "./canvas-limits.ts";
import type { Format, Settings, Verdict, ImageColor, ImageChanges } from "./types";

export interface Dims {
  w: number;
  h: number;
}

export const WEBP_MAX_EDGE = 16_383;
// The tiled encoder never allocates a full canvas. Still bound the RGBA
// buffer and encoder heap separately from the browser's canvas dimensions.
export const TILED_MAX_PIXELS = 40_000_000;

export interface ImageInfo extends ImageColor {
  width: number;
  height: number;
  sourceFormat?: Format;
  format: Format;
  quality: number;
  thumb: string;
  hasAlpha: boolean;
}

export type ImageSettings = Pick<
  Settings,
  "format" | "quality" | "ceiling" | "maxEdge" | "keepDimensions" | "reencode"
> & {
  sourceFormat?: Format;
  automatic?: boolean;
  graphic?: boolean;
  tryLosslessWebP?: boolean;
  canvasOnly?: boolean;
  indexedPng?: boolean;
  nativePng?: boolean;
  autoFormats?: Format[];
  sourceSize?: Dims;
};
export type ImageJob =
  | { type: "inspect"; file: File; format: Format }
  | { type: "measure"; source: File | ImageBitmap; settings: ImageSettings };

export interface MeasureResult extends ImageChanges {
  blob: Blob;
  bytes: number;
  quality: number;
  width: number;
  height: number;
  verdict: Verdict;
  psnr: number;
  blockedReason?: string;
}

// PSNR compares samples at the encoded resolution. Discount downscaling
// separately so a tiny, perfectly encoded thumbnail cannot win on PSNR alone.
export function detailScore(psnr: number, retainedArea: number) {
  return Math.min(42, psnr) + 6 * Math.log2(Math.min(1, retainedArea));
}

export function outputSize(w: number, h: number, maxEdge: number | null): Dims {
  if (!maxEdge || Math.max(w, h) <= maxEdge) return { w, h };
  const scale = maxEdge / Math.max(w, h);
  return { w: Math.max(1, Math.round(w * scale)), h: Math.max(1, Math.round(h * scale)) };
}

export function imageBounds(width: number, height: number, settings: ImageSettings) {
  let dims = outputSize(width, height, settings.maxEdge);
  let resizeReason: ImageChanges["resizeReason"];
  if (settings.format === "webp" && Math.max(dims.w, dims.h) > WEBP_MAX_EDGE) {
    if (settings.keepDimensions)
      throw new Error("WebP supports up to 16,383 px per side. Allow resizing or choose a different format.");
    dims = outputSize(width, height, WEBP_MAX_EDGE);
    resizeReason = "webp";
  }
  if (
    (settings.format === "webp" ||
      (settings.format === "png" && settings.indexedPng && Math.max(dims.w, dims.h) <= 16_384)) &&
    !settings.canvasOnly &&
    dims.w * dims.h <= TILED_MAX_PIXELS
  )
    return { dims, resizeReason };
  const scale = canvasScale(dims.w, dims.h, 1);
  if (scale < 1) {
    // Use an integer longest side so entering the suggested size yields
    // exactly the same dimensions, even near the rounded area boundary.
    let edge = Math.round(Math.max(dims.w, dims.h) * scale);
    dims = outputSize(width, height, edge);
    while (!fitsCanvas(dims.w, dims.h) && edge > 1) dims = outputSize(width, height, --edge);
    if (settings.keepDimensions)
      throw new Error(
        `This image exceeds the canvas limit. Allow resizing or set the longest side to ${edge} px or less.`,
      );
    resizeReason = "canvas";
  }
  return { dims, resizeReason };
}

type Encode = (dims: Dims, quality: number) => Promise<Blob>;

// At lower qualities it is generally better to reduce dimensions than to
// keep introducing block artifacts. PNG has no quality dial.
const QUALITY = {
  jpeg: { low: 50, high: 96, start: 76 },
  webp: { low: 44, high: 96, start: 72 },
  avif: { low: 32, high: 88, start: 54 },
  png: { low: 100, high: 100, start: 100 },
};

/**
 * Each candidate is an actual encoded blob. We cache the best passing one
 * so even a non-monotonic encoder cannot break a size limit. Interpolate in
 * log space between known sizes, rounding to the next encoder quality step.
 */
export async function fitImage(
  native: Dims,
  settings: ImageSettings,
  encode: Encode,
  seed?: { quality: number; blob?: Blob; minimumQuality?: number },
): Promise<Dims & { quality: number; blob: Blob; blockedReason?: string }> {
  const { format, ceiling } = settings;
  if (ceiling === null) {
    const quality = format === "png" ? 1 : settings.quality;
    return { ...native, quality, blob: seed?.blob ?? (await encode(native, quality)) };
  }

  const { high } = QUALITY[format];
  const low = seed?.minimumQuality ?? (settings.keepDimensions && format !== "png" ? 5 : QUALITY[format].low);
  const start = seed ? Math.max(low, Math.min(high, Math.round(seed.quality * 100))) : QUALITY[format].start;
  const maxEdge = Math.max(native.w, native.h);
  const minEdge = Math.min(64, maxEdge);
  // Sample tiles can contain all the detail in an otherwise empty image.
  // Never discard resolution based on the estimate alone.
  let dims = native;
  let upper: number | undefined;
  let max = high;
  let q = start;
  let blob = seed?.blob ?? (await encode(dims, q / 100));
  if (blob.size > ceiling && low < start) {
    upper = blob.size;
    max = q;
    q = low;
    blob = await encode(dims, low / 100);
  }
  // The automatic savings target is optional. Never shrink or degrade a
  // photo past the moderate quality floor just to meet it.
  if (seed?.minimumQuality && blob.size > ceiling) {
    const first = seed.blob;
    if (first && first.size < blob.size) return { ...native, quality: seed.quality, blob: first };
    return { ...native, quality: q / 100, blob };
  }
  // Estimate the new pixel count from measured bytes. Always resample the
  // original, never the previous attempt, and verify the estimate by encoding.
  while (blob.size > ceiling) {
    const edge = Math.max(dims.w, dims.h);
    if (settings.keepDimensions || edge <= minEdge) {
      // At the smallest useful dimensions, try the same quality floor
      // available with resizing disabled before declaring the limit impossible.
      if (format !== "png" && q > 5) {
        upper = blob.size;
        max = q;
        q = 5;
        blob = await encode(dims, q / 100);
        if (blob.size <= ceiling) break;
      }
      return {
        ...dims,
        blob,
        quality: q / 100,
        blockedReason: settings.keepDimensions
          ? "This resolution won't fit. Allow resizing, raise the limit or change format."
          : "This limit would leave too little detail. Raise it or try another format.",
      };
    }
    const next = Math.max(minEdge, Math.floor(edge * 0.94 * Math.sqrt(ceiling / blob.size)));
    dims = outputSize(native.w, native.h, next);
    upper = undefined;
    max = high;
    blob = await encode(dims, q / 100);
  }

  const attempts = seed?.minimumQuality ? 2 : format === "avif" ? 4 : 6;
  const sufficient = format === "jpeg" || seed?.minimumQuality ? 0.98 : 0.93;
  for (let i = 0; i < attempts && q < max && blob.size < ceiling * sufficient; i++) {
    let next = max;
    if (!upper) {
      // Avoid an expensive maximum-quality encode just to find an upper bound.
      // This approximate local slope only guides the next probe.
      const slope = format === "avif" ? 0.04 : q < 70 ? 0.014 : 0.028;
      next = Math.min(max, q + Math.max(1, Math.round(Math.log(ceiling / blob.size) / slope)));
    }
    if (upper) {
      if (max - q <= 1) break;
      const fraction = Math.log(ceiling / blob.size) / Math.log(upper / blob.size);
      next = Math.min(max - 1, Math.max(q + 1, Math.round(q + (max - q) * fraction)));
    }
    const candidate = await encode(dims, next / 100);
    if (candidate.size <= ceiling) {
      q = next;
      blob = candidate;
    } else {
      max = next;
      upper = candidate.size;
    }
  }
  return { ...dims, quality: q / 100, blob };
}
