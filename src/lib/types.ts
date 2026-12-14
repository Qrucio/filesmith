import type { VideoInfo, VideoSettings, VideoFormat, Codec } from "./video-plan";
import type { PdfEdit } from "./pdf-edits";
import type { Timeline } from "./audio-edits";

export type AudioFormat = "mp3" | "wav" | "flac" | "m4a";
export type AudioSource = AudioFormat | "ogg" | "aac" | "webm";
export interface AudioInfo {
  format: AudioSource;
  channels: number;
  sampleRate: number;
  sourceSampleRate?: number;
  length: number;
  peaks: Float32Array;
  initial: Timeline;
}

export type Format = "jpeg" | "webp" | "png" | "avif";
export type PdfMode = "smart" | "lossless" | "raster";
export type Verdict = "indistinguishable" | "softened" | "artifacted";

export interface Settings {
  format: Format;
  ceiling: number | null;
  quality: number;
  maxEdge: number | null;
  dpi: number;
  pdfMode: PdfMode;
  reencode: boolean;
  keepDimensions: boolean;
}

// Missing fields inherit the recommendations for that particular file.
export type Preferences = Partial<Settings> & {
  video?: VideoSettings;
  compress?: boolean;
  pdfQuality?: number;
  audioFormat?: AudioFormat;
  bitrate?: number;
  mono?: boolean;
  gainDb?: number;
  fadeIn?: number;
  fadeOut?: number;
  sampleRate?: number;
};

export interface ImageColor {
  graphic?: boolean;

  jpegTrim?: Blob;
  hasProfile?: boolean;
  bitDepth?: number;
}

export interface ImageChanges {
  imageFormat?: Format;
  comparedFormats?: boolean;
  detailWarning?: boolean;
  paletteSize?: number;
  lossless?: boolean;
  resizeReason?: "canvas" | "webp" | "limit";
  originalSamples?: boolean;
}

export interface Info extends ImageColor {
  width: number;
  height: number;
  thumb: string;
  format?: Format;
  quality?: number;
  hasAlpha?: boolean;
  sourceFormat?: Format;
  pages?: number;
  video?: VideoInfo;
  audio?: AudioInfo;
  pdfRestriction?: string;
}

export interface Result extends ImageChanges {
  blob: Blob;
  width: number;
  height: number;
  quality?: number;
  dpi?: number;
  thumb?: string;
  psnr?: number;
  verdict?: Verdict;
  original?: boolean;
  blockedReason?: string;
  blockedBytes?: number;
  pdfMode?: PdfMode;
  imagesOptimized?: number;
  noEligibleImages?: boolean;
  pdfNote?: string;
  video?: { format: VideoFormat; codec: Codec; duration: number; audio: boolean; temporary?: string };
  audio?: { format: AudioSource; duration: number; channels: number; sampleRate: number; bitrate?: number };
}

export interface Doc {
  id: string;
  file: File;
  kind: "image" | "pdf" | "audio" | "video";
  timeline?: Timeline;
  pdfEdits?: PdfEdit[];
  info?: Info;
  preferences: Preferences;
  pinned: boolean;
  stem?: string;
  result?: Result;
  error?: string;
  progress?: string;
  revision: number;
  readyAt?: number;
}
