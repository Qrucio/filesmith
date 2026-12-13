import { runWorker } from "./worker";
import { videoPlan, type VideoInfo } from "./video-plan";
import type { Doc, Info, Result } from "./types";

function worker() {
  return new Worker(new URL("./video.worker.ts", import.meta.url), { type: "module" });
}

export async function inspectVideo(file: File, signal: AbortSignal) {
  const video = await runWorker<VideoInfo | null>(worker(), { file }, "Couldn’t read this video.", signal);
  if (!video) return null;
  const type = { mp4: "video/mp4", mov: "video/quicktime", webm: "video/webm", mkv: "video/x-matroska" }[
    video.format
  ];
  if (type !== file.type) file = new File([file], file.name, { type, lastModified: file.lastModified });
  const info: Info = { width: video.width, height: video.height, thumb: "", video };
  return { file, kind: "video" as const, info };
}

export function thumbnails(file: File, signal: AbortSignal) {
  return runWorker<Blob[]>(worker(), { file, thumbnails: true }, "Preview unavailable", signal);
}

// An OPFS file must stay in place while its File snapshot is used by the
// preview, a ZIP, or a download. Track in-flight jobs as well as finished ones.
const prefix = "filesmith-video-";
const temporaryFiles = new Map<string, () => void>();
window.addEventListener("pagehide", (event) => {
  if (!event.persisted) for (const name of temporaryFiles.keys()) void removeTemporary(name);
});

// A crashed tab cannot run cleanup. Reclaim only our own abandoned renders,
// taking the same lock as the writer so other tabs' previews stay readable.
async function reclaim() {
  if (!navigator.locks || !navigator.storage?.getDirectory) return;
  const root = await navigator.storage.getDirectory();
  for await (const name of root.keys()) {
    if (!/^filesmith-video-[0-9a-f-]{36}$/.test(name)) continue;
    await navigator.locks.request(name, { ifAvailable: true }, async (lock) => {
      if (lock) await root.removeEntry(name);
    });
  }
}
void reclaim().catch(() => {});

async function reserve() {
  if (!navigator.locks || !navigator.storage?.getDirectory) return;
  const name = prefix + crypto.randomUUID();
  return new Promise<string | undefined>((resolve) => {
    void navigator.locks
      .request(
        name,
        () =>
          new Promise<void>((release) => {
            temporaryFiles.set(name, release);
            resolve(name);
          }),
      )
      .catch(() => resolve(undefined));
  });
}

export async function removeTemporary(name: string) {
  try {
    const root = await navigator.storage.getDirectory();
    await root.removeEntry(name);
  } catch {
    // Storage may already be gone or unavailable in this browser.
  } finally {
    temporaryFiles.get(name)?.();
    temporaryFiles.delete(name);
  }
}

export async function convertVideo(
  doc: Doc,
  video: VideoInfo,
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<Result> {
  const { file, preferences, timeline } = doc;
  const clips = timeline?.clips ?? [{ start: 0, end: video.duration }];
  const plan = videoPlan(video, preferences, file.size, clips);
  const original = { blob: file, width: video.width, height: video.height, original: true };
  if (!plan.edited && !plan.compress) return original;
  if (video.issue) throw new Error(video.issue);
  if (!plan.codec || !video.encoders.includes(plan.codec))
    throw new Error("No compatible video encoder here. Try another format or browser.");
  if (plan.bitrate < 24000) throw new Error("This limit is too small. Trim the video or raise the limit.");
  const temporary = file.size > 32 * 1024 ** 2 ? await reserve() : undefined;
  let keep = false;
  try {
    const { blob, stored } = await runWorker<{ blob: Blob; stored: boolean }>(
      worker(),
      { file, clips, plan, settings: preferences.video, ceiling: preferences.ceiling, temporary },
      "Video export stopped. Try a lower resolution.",
      signal,
      progress,
    );
    signal.throwIfAborted();
    if (!blob.size) throw new Error("The encoder produced an empty file.");
    if (preferences.ceiling && blob.size > preferences.ceiling)
      throw new Error("The encoded video exceeded the limit. Reduce resolution or raise the limit.");
    if (blob.size >= file.size && !plan.edited) return original;
    if (blob.size > file.size && !preferences.video?.format)
      throw new Error(
        "Try a lower resolution to save space, or select MP4 or WebM to keep these edits at the encoded size.",
      );
    keep = stored;
    return {
      blob,
      width: plan.width,
      height: plan.height,
      video: {
        format: plan.format,
        codec: plan.codec,
        audio: !!plan.audioRate,
        duration: plan.duration,
        temporary: stored ? temporary : undefined,
      },
    };
  } finally {
    if (temporary && !keep) void removeTemporary(temporary);
  }
}
