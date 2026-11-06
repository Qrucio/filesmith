import type { CurvePoint, Format, Verdict } from "./types";
import { mimeFor } from "./format";

export interface Dims {
  w: number;
  h: number;
}

export function outputSize(w: number, h: number, maxEdge: number | null): Dims {
  if (!maxEdge || Math.max(w, h) <= maxEdge) return { w, h };
  const s = maxEdge / Math.max(w, h);
  return { w: Math.max(1, Math.round(w * s)), h: Math.max(1, Math.round(h * s)) };
}

function canvasOf(w: number, h: number) {
  return new OffscreenCanvas(w, h);
}

export async function decodeImage(file: File): Promise<ImageBitmap> {
  return createImageBitmap(file);
}

export async function encode(
  bitmap: ImageBitmap,
  dims: Dims,
  format: Format,
  quality: number,
): Promise<Blob> {
  const c = canvasOf(dims.w, dims.h);
  const ctx = c.getContext("2d", { alpha: format !== "jpeg" })!;
  if (format === "jpeg") {
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, dims.w, dims.h);
  }
  ctx.imageSmoothingEnabled = true;
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(bitmap, 0, 0, dims.w, dims.h);
  return c.convertToBlob({
    type: mimeFor(format),
    quality: format === "png" ? undefined : quality,
  });
}

const CURVE_QUALITIES = [0.94, 0.82, 0.7, 0.56, 0.4, 0.26];

/**
 * A size model, built by encoding a proxy. Fast, and only used to interpolate
 * while the user drags. Any number the app stands behind comes from a real
 * full-resolution encode.
 */
export async function buildCurve(
  bitmap: ImageBitmap,
  format: Format,
  maxEdge: number | null,
): Promise<CurvePoint[]> {
  const native = outputSize(bitmap.width, bitmap.height, maxEdge);
  const proxy = outputSize(native.w, native.h, 800);
  const pixelRatio = (native.w * native.h) / Math.max(1, proxy.w * proxy.h);
  // Realistic compression scaling: file size scales sublinearly with pixel count due to spatial redundancy
  const areaRatio = Math.pow(pixelRatio, 0.84);

  const points: CurvePoint[] = [];
  for (const q of CURVE_QUALITIES) {
    const blob = await encode(bitmap, proxy, format, q);
    points.push({ q, bytes: Math.max(1, Math.round(blob.size * areaRatio)) });
  }
  points.sort((a, b) => a.q - b.q);

  return points;
}

/** Interpolate the quality that lands closest under a byte ceiling. */
export function solveQuality(curve: CurvePoint[], target: number): number {
  if (!curve.length) return 0.72;
  const pts = [...curve].sort((a, b) => a.bytes - b.bytes);
  if (target <= pts[0].bytes) return pts[0].q;
  if (target >= pts[pts.length - 1].bytes) return pts[pts.length - 1].q;
  for (let i = 1; i < pts.length; i++) {
    const a = pts[i - 1];
    const b = pts[i];
    if (target <= b.bytes) {
      const t = (target - a.bytes) / Math.max(1, b.bytes - a.bytes);
      return a.q + t * (b.q - a.q);
    }
  }
  return pts[pts.length - 1].q;
}

export function estimateBytes(curve: CurvePoint[], q: number): number | null {
  if (!curve.length) return null;
  const pts = [...curve].sort((a, b) => a.q - b.q);
  if (q <= pts[0].q) return pts[0].bytes;
  if (q >= pts[pts.length - 1].q) return pts[pts.length - 1].bytes;
  for (let i = 1; i < pts.length; i++) {
    const a = pts[i - 1];
    const b = pts[i];
    if (q <= b.q) {
      const t = (q - a.q) / Math.max(0.0001, b.q - a.q);
      // bytes are roughly exponential in quality, interpolate in log space
      return Math.round(Math.exp(Math.log(a.bytes) + t * (Math.log(b.bytes) - Math.log(a.bytes))));
    }
  }
  return pts[pts.length - 1].bytes;
}

export interface MeasureResult {
  blob: Blob;
  bytes: number;
  quality: number;
  width: number;
  height: number;
  verdict: Verdict;
  psnr: number;
  blockedReason?: string;
}

export async function measure(
  bitmap: ImageBitmap,
  settings: { format: Format; quality: number; maxEdge: number | null; ceiling: number | null },
  _curve?: CurvePoint[],
): Promise<MeasureResult> {
  const native = outputSize(bitmap.width, bitmap.height, settings.maxEdge);
  let quality = settings.quality;
  let blob: Blob;
  let blockedReason: string | undefined;

  if (!settings.ceiling) {
    blob = await encode(bitmap, native, settings.format, quality);
  } else if (settings.format === "png") {
    blob = await encode(bitmap, native, "png", 1);
    quality = 1;
    if (blob.size > settings.ceiling) {
      blockedReason = "PNG is lossless. To meet this limit, select JPEG, WebP, or AVIF, or lower dimensions.";
    }
  } else {
    // Targeted compression to fit as close as possible under settings.ceiling
    const target = settings.ceiling;

    // Check near-max quality first (0.96)
    const highQ = 0.96;
    const highBlob = await encode(bitmap, native, settings.format, highQ);

    if (highBlob.size <= target) {
      blob = highBlob;
      quality = highQ;
    } else {
      // Check minimum quality (0.05)
      let lowQ = 0.05;
      const lowBlob = await encode(bitmap, native, settings.format, lowQ);

      if (lowBlob.size > target) {
        blob = lowBlob;
        quality = lowQ;
        blockedReason = "Even at 5% quality, file exceeds target. Lower dimensions or raise ceiling.";
      } else {
        // Target is bracketed between lowQ and highQ!
        // Secant / log-linear binary search to converge directly on target ceiling
        let bestBlob = lowBlob;
        let bestQ = lowQ;
        let lowSize = lowBlob.size;
        let highSize = highBlob.size;
        let currHighQ = highQ;

        for (let iter = 0; iter < 7; iter++) {
          const logTarget = Math.log(target);
          const logLow = Math.log(lowSize);
          const logHigh = Math.log(highSize);
          const t = Math.max(0.02, Math.min(0.98, (logTarget - logLow) / Math.max(0.001, logHigh - logLow)));
          const midQ = Math.round((lowQ + t * (currHighQ - lowQ)) * 200) / 200;

          if (Math.abs(midQ - lowQ) < 0.005 || Math.abs(midQ - currHighQ) < 0.005) {
            break;
          }

          const midBlob = await encode(bitmap, native, settings.format, midQ);

          if (midBlob.size <= target) {
            bestBlob = midBlob;
            bestQ = midQ;
            lowQ = midQ;
            lowSize = midBlob.size;
            if ((target - bestBlob.size) / target < 0.006) {
              break;
            }
          } else {
            currHighQ = midQ;
            highSize = midBlob.size;
          }
        }

        blob = bestBlob;
        quality = bestQ;
      }
    }
  }

  const { verdict, psnr } = await compare(bitmap, blob);
  return {
    blob,
    bytes: blob.size,
    quality,
    width: native.w,
    height: native.h,
    verdict,
    psnr,
    blockedReason,
  };
}

/* ---------- perceptual comparison ---------- */

const GRID = 8;
const PATCH = 128;

interface Anchor {
  x: number;
  y: number;
  w: number;
  h: number;
}

function lumaVariance(data: Uint8ClampedArray, idx: number, stride: number, cell: number) {
  let sum = 0;
  let sumSq = 0;
  let n = 0;
  for (let y = 0; y < cell; y++) {
    for (let x = 0; x < cell; x++) {
      const i = idx + (y * stride + x) * 4;
      const v = 0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2];
      sum += v;
      sumSq += v * v;
      n++;
    }
  }
  const mean = sum / n;
  return sumSq / n - mean * mean;
}

/**
 * Two probes, because compression damage hides in different places.
 * Busy texture hides detail loss. Smooth gradients expose banding.
 */
async function anchors(bitmap: ImageBitmap): Promise<{ detail: Anchor; smooth: Anchor }> {
  const sw = 160;
  const sh = Math.max(1, Math.round((bitmap.height / bitmap.width) * sw));
  const c = canvasOf(sw, sh);
  const ctx = c.getContext("2d", { willReadFrequently: true })!;
  ctx.drawImage(bitmap, 0, 0, sw, sh);
  const data = ctx.getImageData(0, 0, sw, sh).data;

  const cw = Math.floor(sw / GRID);
  const ch = Math.floor(sh / GRID);
  let best = { v: -1, x: 0, y: 0 };
  let flattest = { v: Infinity, x: 0, y: 0 };

  for (let gy = 0; gy < GRID; gy++) {
    for (let gx = 0; gx < GRID; gx++) {
      const idx = (gy * ch * sw + gx * cw) * 4;
      const v = lumaVariance(data, idx, sw, Math.min(cw, ch));
      if (v > best.v) best = { v, x: gx, y: gy };
      // a "smooth" probe wants low variance but not a dead flat region
      if (v < flattest.v && v > best.v * 0.02) flattest = { v, x: gx, y: gy };
    }
  }
  if (!Number.isFinite(flattest.v)) flattest = best;

  const toNative = (gx: number, gy: number): Anchor => {
    const x = Math.round((gx / GRID) * bitmap.width);
    const y = Math.round((gy / GRID) * bitmap.height);
    return {
      x,
      y,
      w: Math.min(PATCH, bitmap.width - x),
      h: Math.min(PATCH, bitmap.height - y),
    };
  };

  return { detail: toNative(best.x, best.y), smooth: toNative(flattest.x, flattest.y) };
}

async function patchPsnr(src: ImageBitmap, out: ImageBitmap, box: Anchor): Promise<number> {
  const sx = out.width / src.width;
  const sy = out.height / src.height;
  const outBox = {
    x: Math.round(box.x * sx),
    y: Math.round(box.y * sy),
    w: Math.max(1, Math.round(box.w * sx)),
    h: Math.max(1, Math.round(box.h * sy)),
  };

  const a = canvasOf(PATCH, PATCH);
  const b = canvasOf(PATCH, PATCH);
  const ca = a.getContext("2d", { willReadFrequently: true })!;
  const cb = b.getContext("2d", { willReadFrequently: true })!;
  ca.imageSmoothingQuality = "high";
  cb.imageSmoothingQuality = "high";
  ca.drawImage(src, box.x, box.y, box.w, box.h, 0, 0, PATCH, PATCH);
  cb.drawImage(out, outBox.x, outBox.y, outBox.w, outBox.h, 0, 0, PATCH, PATCH);

  const da = ca.getImageData(0, 0, PATCH, PATCH).data;
  const db = cb.getImageData(0, 0, PATCH, PATCH).data;

  let mse = 0;
  for (let i = 0; i < da.length; i += 4) {
    const dy = da[i] - db[i];
    const dcb = da[i + 1] - db[i + 1];
    const dc = da[i + 2] - db[i + 2];
    mse += (dy * dy + dcb * dcb + dc * dc) / 3;
  }
  mse /= da.length / 4;
  if (mse <= 0.0001) return 60;
  return 10 * Math.log10((255 * 255) / mse);
}

export async function compare(
  src: ImageBitmap,
  blob: Blob,
): Promise<{ verdict: Verdict; psnr: number }> {
  const out = await createImageBitmap(blob);
  const { detail, smooth } = await anchors(src);
  const p1 = await patchPsnr(src, out, detail);
  const p2 = await patchPsnr(src, out, smooth);
  out.close();
  const psnr = Math.min(p1, p2);
  const verdict: Verdict = psnr >= 38 ? "indistinguishable" : psnr >= 29 ? "softened" : "artifacted";
  return { verdict, psnr: Math.round(psnr * 10) / 10 };
}

export function verdictLabel(v: Verdict): string {
  switch (v) {
    case "indistinguishable":
      return "indistinguishable";
    case "softened":
      return "softened";
    default:
      return "artifacted";
  }
}

export function verdictTone(v: Verdict): string {
  switch (v) {
    case "indistinguishable":
      return "good";
    case "softened":
      return "warn";
    default:
      return "bad";
  }
}

/** Lossless-ish sources with few distinct colours are screenshots; ship PNG. */
export async function guessFormat(bitmap: ImageBitmap): Promise<Format> {
  const w = 72;
  const h = Math.max(1, Math.round((bitmap.height / bitmap.width) * w));
  const c = canvasOf(w, h);
  const ctx = c.getContext("2d", { willReadFrequently: true })!;
  ctx.drawImage(bitmap, 0, 0, w, h);
  const d = ctx.getImageData(0, 0, w, h).data;
  const seen = new Set<number>();
  const total = w * h;
  for (let i = 0; i < d.length; i += 4) {
    seen.add((d[i] << 16) | (d[i + 1] << 8) | d[i + 2]);
  }
  // a screenshot has large flat runs, a photograph almost never repeats a colour
  return seen.size / total > 0.4 ? "jpeg" : "png";
}

export async function probes(
  src: ImageBitmap,
  blob: Blob,
): Promise<{ detail: string; smooth: string } | null> {
  const out = await createImageBitmap(blob);
  const { detail, smooth } = await anchors(src);
  const draw = (box: Anchor) => {
    const c = document.createElement("canvas");
    c.width = 176;
    c.height = 176;
    const ctx = c.getContext("2d")!;
    const sx = out.width / src.width;
    const sy = out.height / src.height;
    ctx.drawImage(src, box.x, box.y, box.w, box.h, 0, 0, 176, 176);
    ctx.save();
    ctx.beginPath();
    ctx.rect(88, 0, 88, 176);
    ctx.clip();
    ctx.drawImage(out, box.x * sx, box.y * sy, box.w * sx, box.h * sy, 0, 0, 176, 176);
    ctx.restore();
    ctx.strokeStyle = "rgba(255,255,255,0.5)";
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(88.5, 0);
    ctx.lineTo(88.5, 176);
    ctx.stroke();
    return c.toDataURL("image/png");
  };
  const result = { detail: draw(detail), smooth: draw(smooth) };
  out.close();
  return result;
}

/** The quality that buys the most fidelity per byte. */
export function kneeQuality(curve: CurvePoint[]): number {
  if (!curve.length) return 0.78;
  let best = curve[0];
  let bestScore = -Infinity;
  for (const p of curve) {
    const score = p.q / Math.max(1, p.bytes);
    if (score > bestScore) {
      bestScore = score;
      best = p;
    }
  }
  return best.q;
}

/**
 * The lowest quality that still reads as indistinguishable from the source at
 * review resolution. This is the honest version of "best quality per byte".
 */
export async function findKnee(bitmap: ImageBitmap, format: Format): Promise<number> {
  if (format === "png") return 1;
  const proxy = outputSize(bitmap.width, bitmap.height, 1400);
  const src = await createImageBitmap(bitmap, {
    resizeWidth: proxy.w,
    resizeHeight: proxy.h,
    resizeQuality: "high",
  });
  for (const q of [0.42, 0.55, 0.66, 0.76]) {
    const blob = await encode(bitmap, proxy, format, q);
    const { verdict } = await compare(src, blob);
    if (verdict === "indistinguishable") {
      src.close();
      return q;
    }
  }
  src.close();
  return 0.84;
}
