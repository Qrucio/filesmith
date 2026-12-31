import type { Clip } from "./audio-edits";
import type { Preferences } from "./types";

export const codecs = { avc: "H.264", vp9: "VP9", vp8: "VP8" };
export type Codec = keyof typeof codecs;
export type VideoFormat = "mp4" | "webm";
const AUTO_RESOLUTIONS = [1440, 1080, 720] as const;
const MIN_AUTO_RESOLUTION = AUTO_RESOLUTIONS.at(-1)!;

export type VideoSettings = {
  format?: VideoFormat;
  codec?: Codec;
  crop?: "1:1" | "16:9" | "9:16" | "4:3";
  position?: number;
  height?: number;
  fps?: number;
  kbps?: number;
  quality?: "smaller" | "balanced" | "higher";
  mute?: boolean;
  volume?: number;
  audioKbps?: number;
};
export interface VideoInfo {
  format: VideoFormat | "mov" | "mkv";
  duration: number;
  width: number;
  height: number;
  fps: number;
  codec: string;
  encoders: Codec[];
  audio?: string;
  issue?: string;
  extraTracks: boolean;
}

const even = (value: number) => Math.max(2, Math.floor(value / 2) * 2);

export function geometry(video: VideoInfo, settings: VideoSettings) {
  let { width, height } = video;
  if (settings.crop) {
    const [x, y] = settings.crop.split(":").map(Number);
    const ratio = x / y;
    width = even(Math.min(width, height * ratio));
    height = even(Math.min(height, width / ratio));
  }
  const position = (settings.position ?? 50) / 100;
  const crop = settings.crop && (width !== video.width || height !== video.height)
    ? {
        left: Math.round((video.width - width) * position),
        top: Math.round((video.height - height) * position),
        width,
        height,
      }
    : undefined;
  const scale = Math.min(1, (settings.height || height) / height);
  return { crop, width: even(width * scale), height: even(height * scale) };
}

export function videoPlan(
  video: VideoInfo,
  prefs: Preferences,
  size: number,
  clips: Clip[],
  overrides?: { shortSide?: number; format?: VideoFormat },
) {
  const settings = prefs.video ?? {};
  const { ceiling } = prefs;
  const duration = clips.reduce((sum, clip) => sum + clip.end - clip.start, 0);
  const cut =
    clips.some((clip, i) => clip.start !== (clips[i - 1]?.end ?? 0)) || clips.at(-1)?.end !== video.duration;
  const base = geometry(video, { crop: settings.crop, position: settings.position });
  const fps = settings.fps && settings.fps < video.fps ? settings.fps : undefined;
  const effectiveFps = fps ?? video.fps;
  const audio = !!video.audio && !settings.mute;
  const changeAudio = !!video.audio && (!audio || settings.audioKbps || settings.volume != null);
  const compress = !!(prefs.compress || settings.quality || settings.kbps || (ceiling && ceiling < size));
  const formatChange =
    !!settings.format &&
    (settings.format !== video.format ||
      (settings.format === "mp4" && video.codec !== "avc") ||
      (settings.format === "webm" && !["vp8", "vp9"].includes(video.codec)));
  const manualGeometry = settings.height ? geometry(video, settings) : base;
  const edited = !!(
    cut ||
    base.crop ||
    (settings.height && manualGeometry.height < video.height - 1) ||
    fps ||
    changeAudio ||
    formatChange ||
    (settings.codec && settings.codec !== video.codec)
  );
  const preferred: VideoFormat =
    overrides?.format ??
    settings.format ??
    (settings.codec
      ? settings.codec === "avc"
        ? "mp4"
        : "webm"
      : !compress && video.format === "webm"
        ? "webm"
        : "mp4");
  const choices = video.encoders.filter(
    (c) => (!settings.format && !overrides?.format) || (c === "avc") === (preferred === "mp4"),
  );
  const codec = settings.codec ?? choices.find((c) => (c === "avc") === (preferred === "mp4")) ?? choices[0];
  const format: VideoFormat = codec === "avc" ? "mp4" : "webm";
  const sourceRate = (size * 8) / video.duration;
  const sourceEditedSize = (size * duration) / video.duration;
  // Leave 2 KB plus 7.5% for headers, indexing and rate-control variance.
  const budget = ceiling ? Math.max(0, ((ceiling - 2048) * 7.4) / duration) : Infinity;
  const audioRate = audio
    ? Math.floor(
        Math.min((settings.audioKbps ?? 128) * 1000, Math.max(32000, Math.min(budget, sourceRate) * 0.22)),
      )
    : 0;
  const sourceVideo = Math.max(32000, sourceRate - audioRate);
  // Bound automatic bitrate by source rate and bits per pixel per frame.
  const [factor, density] = !compress
    ? [1, 0.18]
    : {
        higher: [0.9, 0.14],
        balanced: [0.72, 0.095],
        smaller: [0.5, 0.065],
      }[settings.quality ?? "balanced"];

  const bitrateFor = (w: number, h: number) => {
    const rate = Math.min(sourceVideo * factor, w * h * effectiveFps * density);
    return Math.floor(
      Math.min(
        budget - audioRate,
        settings.kbps && !ceiling ? Math.min(settings.kbps * 1000, sourceVideo) : Math.max(48000, rate),
      ),
    );
  };

  const baseShort = Math.min(base.width, base.height);
  const tiers =
    !settings.height && baseShort > MIN_AUTO_RESOLUTION
      ? [baseShort, ...AUTO_RESOLUTIONS.filter((h) => h < baseShort)]
      : [baseShort];
  const dimsForShort = (targetShort: number) => {
    if (targetShort >= baseShort) return { width: base.width, height: base.height };
    const scale = targetShort / baseShort;
    return { width: even(base.width * scale), height: even(base.height * scale) };
  };

  let width = manualGeometry.width;
  let height = manualGeometry.height;
  if (!settings.height) {
    if (overrides?.shortSide) {
      ({ width, height } = dimsForShort(overrides.shortSide));
    } else if (compress && (!settings.kbps || !!ceiling) && tiers.length > 1) {
      let chosen = tiers[tiers.length - 1];
      const minHealthyBpp =
        settings.quality === "higher" ? 0.065 : settings.quality === "smaller" ? 0.07 : 0.075;
      for (let i = 0; i < tiers.length - 1; i++) {
        const tier = tiers[i];
        const dims = dimsForShort(tier);
        const br = bitrateFor(dims.width, dims.height);
        const pps = dims.width * dims.height * effectiveFps;
        const bpp = br / pps;
        const estBytes = ((br + audioRate) * duration) / 8;
        const rateCap = Math.min(sourceVideo * factor, pps * density);
        const ceilingBinding = !!ceiling && budget - audioRate < rateCap;
        const stepDown = ceilingBinding
          ? bpp < (tier > 1080 ? 0.06 : 0.055)
          : bpp < minHealthyBpp ||
            (settings.quality !== "higher" && tier > 1080 && estBytes > 5_000_000) ||
            (settings.quality !== "higher" &&
              tier <= 1080 &&
              estBytes > sourceEditedSize * 0.72 &&
              estBytes > 2_000_000);
        if (!stepDown) {
          chosen = tier;
          break;
        }
      }
      ({ width, height } = dimsForShort(chosen));
    }
  }

  const bitrate = bitrateFor(width, height);
  const shortSide = Math.min(width, height);
  const bpp = bitrate / (width * height * effectiveFps);
  const copyVideo =
    !compress &&
    !cut &&
    !base.crop &&
    !fps &&
    !audio &&
    codec === video.codec &&
    width === video.width &&
    height === video.height;
  return {
    width,
    height,
    shortSide,
    tiers,
    crop: base.crop,
    fps,
    duration,
    codec,
    format,
    bitrate,
    audioRate,
    bpp,
    autoResized: !settings.height && shortSide < baseShort,
    edited,
    compress,
    copyVideo,
  };
}
