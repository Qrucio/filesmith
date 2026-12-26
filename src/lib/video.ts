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
  const original: Result = { blob: file, width: video.width, height: video.height, original: true };
  if (!plan.edited && !plan.compress) return original;
  if (video.issue) throw new Error(video.issue);
  if (!plan.codec || !video.encoders.includes(plan.codec))
    throw new Error("No compatible video encoder here. Try another format or browser.");

  const ceiling = preferences.ceiling;
  const settings = preferences.video;
  const blockedMessage = (forPlan: ReturnType<typeof videoPlan>, exceeded = false) => {
    const canLower = forPlan.shortSide > 144;
    if (forPlan.bitrate < 24000) {
      return canLower
        ? "This limit is too small. Lower the resolution, trim the video, or raise the limit."
        : "This limit is too small. Trim the video or raise the limit.";
    }
    if (exceeded && !settings?.height && forPlan.shortSide >= 720) {
      return "Couldn’t fit within this limit at 720p. Decrease the resolution, trim the video, or raise the limit.";
    }
    return canLower
      ? "The encoded video exceeded the limit. Lower the resolution, trim the video, or raise the limit."
      : "The encoded video exceeded the limit. Trim the video or raise the limit.";
  };

  if (plan.bitrate < 24000) {
    return {
      ...original,
      blockedBytes: file.size,
      blockedReason: blockedMessage(plan),
    };
  }

  type Attempt = {
    plan: ReturnType<typeof videoPlan>;
    blob: Blob;
    temporary?: string;
  };

  const runAttempt = async (
    attemptPlan: ReturnType<typeof videoPlan>,
    retryLimitRatio?: number,
  ): Promise<Attempt> => {
    const temporary = file.size > 32 * 1024 ** 2 ? await reserve() : undefined;
    try {
      const { blob, stored } = await runWorker<{ blob: Blob; stored: boolean }>(
        worker(),
        { file, clips, plan: attemptPlan, settings, ceiling, temporary, retryLimitRatio },
        "Video export stopped. Try a lower resolution.",
        signal,
        progress,
      );
      signal.throwIfAborted();
      if (!blob.size) throw new Error("The encoder produced an empty file.");
      if (temporary && !stored) void removeTemporary(temporary);
      return { plan: attemptPlan, blob, temporary: stored ? temporary : undefined };
    } catch (error) {
      if (temporary) void removeTemporary(temporary);
      throw error;
    }
  };

  const autoResolution = !settings?.height && plan.compress && (!settings?.kbps || !!ceiling);
  const autoFormat = !settings?.format && !settings?.codec;
  const webmEncoders = video.encoders.filter((c) => c !== "avc");
  const editedSourceSize = (file.size * plan.duration) / video.duration;

  let best: Attempt | undefined;
  let returned = false;
  const keepBest = (next: Attempt) => {
    if (!best || next.blob.size < best.blob.size) {
      if (best?.temporary) void removeTemporary(best.temporary);
      best = next;
    } else if (next.temporary) {
      void removeTemporary(next.temporary);
    }
  };
  const finish = (attempt: Attempt, detailWarning = false, blockedReason?: string): Result => {
    if (best && best !== attempt && best.temporary) void removeTemporary(best.temporary);
    returned = true;
    return {
      blob: attempt.blob,
      width: attempt.plan.width,
      height: attempt.plan.height,
      detailWarning: detailWarning || undefined,
      blockedReason,
      video: {
        format: attempt.plan.format,
        codec: attempt.plan.codec,
        audio: !!attempt.plan.audioRate,
        duration: attempt.plan.duration,
        temporary: attempt.temporary,
      },
    };
  };

  let currentPlan = plan;
  let tierIndex = Math.max(0, plan.tiers.indexOf(plan.shortSide));

  try {
    while (true) {
      let attempt: Attempt;
      // Avoid a wasted second encode at a high resolution tier when a lower
      // auto tier is available and the first pass overshoots heavily.
      const hasLowerTier = !!(ceiling && autoResolution && tierIndex + 1 < plan.tiers.length);
      try {
        attempt = await runAttempt(currentPlan, hasLowerTier ? 1.6 : undefined);
      } catch (error) {
        if (!signal.aborted && ceiling) {
          if (autoResolution && tierIndex + 1 < plan.tiers.length) {
            tierIndex++;
            currentPlan = videoPlan(video, preferences, file.size, clips, {
              shortSide: plan.tiers[tierIndex],
              format: currentPlan.format,
            });
            if (currentPlan.bitrate < 24000) break;
            continue;
          }
          if (autoFormat && currentPlan.format === "mp4" && webmEncoders.length) {
            currentPlan = videoPlan(video, preferences, file.size, clips, {
              shortSide: currentPlan.shortSide,
              format: "webm",
            });
            if (currentPlan.bitrate < 24000) break;
            continue;
          }
          if (best) break;
        }
        throw error;
      }

      if (ceiling) {
        if (attempt.blob.size <= ceiling) {
          if (attempt.blob.size >= file.size && !plan.edited) {
            if (attempt.temporary) void removeTemporary(attempt.temporary);
            return original;
          }
          return finish(attempt, currentPlan.bpp < 0.032);
        }
        keepBest(attempt);
        if (autoResolution && tierIndex + 1 < plan.tiers.length) {
          tierIndex++;
          currentPlan = videoPlan(video, preferences, file.size, clips, {
            shortSide: plan.tiers[tierIndex],
            format: currentPlan.format,
          });
          if (currentPlan.bitrate < 24000) break;
          continue;
        }
        if (autoFormat && currentPlan.format === "mp4" && webmEncoders.length) {
          currentPlan = videoPlan(video, preferences, file.size, clips, {
            shortSide: currentPlan.shortSide,
            format: "webm",
          });
          if (currentPlan.bitrate < 24000) break;
          continue;
        }
        break;
      }

      keepBest(attempt);
      if (
        autoResolution &&
        !settings?.quality &&
        !plan.edited &&
        attempt.blob.size >= editedSourceSize * 0.88 &&
        tierIndex + 1 < plan.tiers.length
      ) {
        tierIndex++;
        currentPlan = videoPlan(video, preferences, file.size, clips, {
          shortSide: plan.tiers[tierIndex],
        });
        continue;
      }
      break;
    }

    if (ceiling) {
      if (!best || (!plan.edited && file.size < best.blob.size)) {
        return {
          ...original,
          blockedBytes: file.size,
          blockedReason: blockedMessage(currentPlan, !!best),
        };
      }
      return finish(best, false, blockedMessage(currentPlan, true));
    }

    if (best!.blob.size >= file.size && !plan.edited) return original;
    if (best!.blob.size > file.size && !preferences.video?.format)
      throw new Error(
        "Try a lower resolution to save space, or select MP4 or WebM to keep these edits at the encoded size.",
      );
    return finish(best!);
  } finally {
    if (!returned && best?.temporary) void removeTemporary(best.temporary);
  }
}
