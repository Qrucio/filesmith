import type { Format } from "./types";
import { runWorker } from "./worker";
import { fitsCanvas } from "./canvas-limits";
import { imageBounds } from "./image-fit";
import type { ImageInfo, ImageJob, ImageSettings, MeasureResult } from "./image-fit";

export { outputSize, type Dims, type ImageInfo, type MeasureResult } from "./image-fit";

function run<T>(job: ImageJob, signal?: AbortSignal, progress?: (label: string) => void): Promise<T> {
  return runWorker<T>(
    new Worker(new URL("./image.worker.ts", import.meta.url), { type: "module" }),
    job,
    "The image processor stopped. Try a smaller image or reload the app.",
    signal,
    progress,
  );
}

export function inspectImage(file: File, format: Format, signal?: AbortSignal) {
  return run<ImageInfo>({ type: "inspect", file, format }, signal);
}

export async function measure(
  source: File | ImageBitmap,
  settings: ImageSettings,
  signal?: AbortSignal,
  progress?: (label: string) => void,
) {
  const attempt = (options: ImageSettings) =>
    run<MeasureResult>({ type: "measure", source, settings: options }, signal, progress);
  const size = settings.sourceSize;
  if ((settings.format !== "webp" && !settings.indexedPng) || !size) return attempt(settings);
  const { dims } = imageBounds(size.w, size.h, settings);
  if (fitsCanvas(dims.w, dims.h) && !settings.indexedPng) return attempt(settings);
  try {
    return await attempt(settings);
  } catch {
    signal?.throwIfAborted();
    if (settings.keepDimensions && !fitsCanvas(dims.w, dims.h))
      throw new Error(
        "This browser couldn't encode the full-size image. Allow resizing or choose a smaller longest side.",
      );
    // A fresh worker frees the previous codec heap on memory-limited devices.
    return attempt({ ...settings, canvasOnly: true, tryLosslessWebP: false });
  }
}
