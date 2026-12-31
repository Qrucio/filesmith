import type { AudioFormat, AudioSource, Preferences } from "./types";

export const selectableBitrates = [32, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
export const lossyRates = [32000, 44100, 48000];
export const sampleRates = [16000, 22050, 24000, ...lossyRates, 88200, 96000];
export const defaultBitrate = (mono: boolean) => (mono ? 96 : 160);
export const maxBitrate = (format: AudioFormat | "auto", mono: boolean) =>
  format === "m4a" ? (mono ? 192 : 256) : 320;

export function audioOutputFormat(prefs: Preferences, source?: AudioSource): AudioFormat {
  if (prefs.audioFormat) return prefs.audioFormat;
  if (prefs.compress || prefs.ceiling || prefs.bitrate) return "mp3";
  if (source === "aac") return "m4a";
  return source === "wav" || source === "flac" || source === "m4a" ? source : "mp3";
}
