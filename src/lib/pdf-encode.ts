import { canvasScale } from "./canvas-limits";
import { MAX_SAMPLES, photographic } from "./pdf-images";

export type EncodeSource =
  | { kind: "jpeg"; blob: Blob }
  | { kind: "samples"; data: Uint8Array; classify: boolean };

export interface EncodePayload {
  source: EncodeSource;
  width: number;
  height: number;
  streamLength: number;
  nativeDpi: number;
  quality: number;
  budget: number;
  maxScale: number;
  decodeScale: number;
  gray: boolean;
}

export interface EncodedImage {
  data: ArrayBuffer;
  size: number;
  width: number;
  height: number;
  resolution: number;
}

export interface EncodeReply {
  id: number;
  result?: EncodedImage | "fallback";
  error?: string;
}

export function encodeScales(width: number, height: number, encoding: string | undefined, nativeDpi: number, dpi: number) {
  const maxScale = canvasScale(width, height, Math.min(1, dpi / nativeDpi));
  // Small scans benefit from a single high-quality resize of the original.
  // Bound larger scans at decode time to avoid full-size bitmaps per worker.
  const decodeScale = encoding === "jpeg" && width * height > 1_500_000 ? maxScale : 1;
  return { maxScale, decodeScale };
}

async function encodeJpeg(
  ctx: OffscreenCanvasRenderingContext2D,
  quality: number,
  gray: boolean,
  fullSize: boolean,
): Promise<{ data: ArrayBuffer; size: number } | undefined> {
  // Native JPEG is fast for resized RGB images. At native size, compression
  // relies entirely on the encoder. MozJPEG also preserves gray as one channel.
  if (!gray && !fullSize) {
    const blob = await ctx.canvas.convertToBlob({ type: "image/jpeg", quality });
    if (blob.type !== "image/jpeg" || !blob.size) return;
    const data = await blob.arrayBuffer();
    return { data, size: data.byteLength };
  }
  const { default: mozjpeg } = await import("@jsquash/jpeg/encode.js");
  const image = ctx.getImageData(0, 0, ctx.canvas.width, ctx.canvas.height);
  // Progressive scans cost roughly twice as much to encode and PDF viewers
  // decode the whole stream anyway.
  const bytes = await mozjpeg(image, {
    quality: Math.round(quality * 100),
    ...(gray ? { color_space: 1, progressive: false } : { quant_table: 2, progressive: false }),
  });
  return { data: bytes, size: bytes.byteLength };
}

// JPEG decoders commonly round requested dimensions down to eighths.
// Round up first and verify the returned frame before using it.
export function jpegScale(scale: number) {
  return Math.ceil(scale * 8) / 8;
}

async function scaledFrame(blob: Blob, width: number, height: number, scale: number) {
  if (typeof ImageDecoder === "undefined") return;
  const factor = jpegScale(scale);
  const decoder = new ImageDecoder({
    data: await blob.arrayBuffer(),
    type: "image/jpeg",
    colorSpaceConversion: "none",
    desiredWidth: Math.ceil(width * factor),
    desiredHeight: Math.ceil(height * factor),
  });
  try {
    const { image } = await decoder.decode();
    if (image.displayWidth >= Math.round(width * scale) && image.displayHeight >= Math.round(height * scale)
      && image.displayWidth <= Math.ceil(width * factor) && image.displayHeight <= Math.ceil(height * factor))
      return image;
    image.close();
  } finally {
    decoder.close();
  }
}

export async function encodeTask(task: EncodePayload): Promise<EncodedImage | "fallback" | undefined> {
  const { source: input, width, height, gray, decodeScale } = task;
  let source: ImageBitmap | VideoFrame | undefined;
  try {
    if (input.kind === "jpeg") {
      if (!gray && decodeScale < 1 && width * height <= MAX_SAMPLES)
        source = await scaledFrame(input.blob, width, height, decodeScale).catch(() => undefined);
      source ??= await createImageBitmap(input.blob, {
        colorSpaceConversion: "none",
        ...(decodeScale < 1 && {
          resizeWidth: Math.max(1, Math.round(width * decodeScale)),
          resizeHeight: Math.max(1, Math.round(height * decodeScale)),
          resizeQuality: "high",
        }),
      }).catch(() => undefined);
      if (!source) return "fallback";
    } else {
      if (width * height > MAX_SAMPLES) return;
      const data = input.data;
      const channels = gray ? 1 : 3;
      if (data.length !== width * height * channels) return;
      if (input.classify && !photographic(data, gray)) return;
      const pixels = new ImageData(width, height);
      for (let i = 0, j = 0; i < data.length; ) {
        const red = data[i++];
        pixels.data[j++] = red;
        pixels.data[j++] = gray ? red : data[i++];
        pixels.data[j++] = gray ? red : data[i++];
        pixels.data[j++] = 255;
      }
      source = await createImageBitmap(pixels);
    }
    const maxScale = task.maxScale;
    const canvas = new OffscreenCanvas(1, 1);
    const ctx = canvas.getContext("2d", { alpha: false });
    try {
      if (
        !ctx ||
        (source instanceof ImageBitmap && (source.width !== width || source.height !== height) &&
          (source.width !== Math.max(1, Math.round(width * decodeScale)) ||
            source.height !== Math.max(1, Math.round(height * decodeScale))))
      )
        return;
      let best: EncodedImage | undefined;
      let resolution = maxScale * task.nativeDpi;
      const floor = Math.min(72, resolution);
      let quality = task.quality;
      for (let attempt = 0; attempt < 4; attempt++) {
        const outputScale = Math.min(maxScale, resolution / task.nativeDpi);
        const w = Math.max(1, Math.round(width * outputScale));
        const h = Math.max(1, Math.round(height * outputScale));
        // Quality-only retries can encode the same pixels directly.
        if (!attempt || canvas.width !== w || canvas.height !== h) {
          canvas.width = w;
          canvas.height = h;
          ctx.imageSmoothingQuality = "high";
          ctx.drawImage(source, 0, 0, w, h);
        }
        const jpeg = await encodeJpeg(ctx, quality, gray, resolution === task.nativeDpi);
        if (!jpeg) return;
        if (jpeg.size < (best?.size ?? task.streamLength)) {
          best = { ...jpeg, width: canvas.width, height: canvas.height, resolution };
        }
        if (Math.min(jpeg.size, task.streamLength) <= task.budget || (resolution === floor && quality <= 0.35)) break;
        const ratio = Math.max(0, task.budget / jpeg.size) * 0.96;
        const next = Math.max(floor, Math.floor(resolution * Math.sqrt(ratio)));
        quality =
          attempt === 2 ? 0.35 : Math.max(0.35, quality * Math.min(0.94, ratio / (next / resolution) ** 1.6));
        resolution = attempt === 2 ? floor : next;
      }
      return best;
    } finally {
      canvas.width = canvas.height = 0;
    }
  } finally {
    source?.close();
  }
}
