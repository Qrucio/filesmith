import { frames, sliceClips, type Clip } from "./audio-edits";
import type { AudioFormat, AudioInfo, AudioSource, Doc, Info, Preferences, Result } from "./types";

const mime = { mp3: "mpeg", wav: "wav", m4a: "mp4", aac: "aac", webm: "webm", ogg: "ogg", flac: "flac" };
export const maxSamples = 120_000_000;
const maxFileSize = 512 * 1024 * 1024;
const tooLong =
  "This track is too long to edit safely here. Open a shorter section or a lower sample rate copy.";
const workingRate = (rate: number) => (rate <= 96000 ? rate : rate % 11025 === 0 ? 44100 : 48000);
const cache = new WeakMap<Blob, { rate: number; ref: WeakRef<AudioBuffer> }>();
const loading = new WeakMap<Blob, { rate: number; work: Promise<AudioBuffer> }>();

export async function decode(file: Blob, rate: number, signal?: AbortSignal) {
  signal?.throwIfAborted();
  const cached = cache.get(file);
  if (cached && cached.rate === rate) {
    const existing = cached.ref.deref();
    if (existing) return existing;
  }
  const pending = loading.get(file);
  if (pending && pending.rate === rate) {
    const buffer = await pending.work;
    signal?.throwIfAborted();
    return buffer;
  }
  const work = (async () => {
    const bytes = await file.arrayBuffer();
    signal?.throwIfAborted();
    const context = new OfflineAudioContext(1, 1, rate);
    const buffer = await context.decodeAudioData(bytes);
    if (buffer.length * buffer.numberOfChannels > maxSamples) throw new Error(tooLong);
    if (buffer.numberOfChannels > 2) throw new Error("Choose a mono or stereo track.");
    if (!signal?.aborted) cache.set(file, { rate, ref: new WeakRef(buffer) });
    return buffer;
  })();
  loading.set(file, { rate, work });
  try {
    return await work;
  } finally {
    if (loading.get(file)?.work === work) loading.delete(file);
  }
}

export async function inspectAudio(file: File, format: AudioSource, signal: AbortSignal) {
  if (file.size > maxFileSize) throw new Error(tooLong);

  const { Input, ALL_FORMATS, BlobSource } = await import("mediabunny");
  signal.throwIfAborted();
  const input = new Input({ formats: ALL_FORMATS, source: new BlobSource(file) });
  let rate: number;
  let decodeRate: number;
  try {
    const track = await input.getPrimaryAudioTrack();
    if (!track || (await input.getPrimaryVideoTrack())) throw new Error("Choose an audio-only file.");
    if (format === "mp3" && (await track.getCodec()) === "aac") format = "aac";
    const count = await track.getNumberOfChannels();
    if (count > 2) throw new Error("Choose a mono or stereo track.");
    rate = await track.getSampleRate();
    if (rate < 8000 || rate > 384000) throw new Error("Choose audio between 8 and 384 kHz.");
    decodeRate = workingRate(rate);
    const duration = (await track.getDurationFromMetadata()) ?? (await track.computeDuration());
    if (!Number.isFinite(duration) || duration * decodeRate * count > maxSamples) throw new Error(tooLong);
  } finally {
    input.dispose();
  }
  signal.throwIfAborted();
  const type = "audio/" + mime[format];
  if (file.type !== type) file = new File([file], file.name, { type, lastModified: file.lastModified });
  let buffer: AudioBuffer;
  try {
    buffer = await decode(file, decodeRate, signal);
  } catch (error) {
    signal.throwIfAborted();
    if (error instanceof Error && error.message === tooLong) throw error;
    throw new Error("This browser couldn’t decode that recording. Try a WAV or MP3 copy.");
  }
  signal.throwIfAborted();
  const { length, sampleRate, numberOfChannels: channels } = buffer;
  const peaks = new Float32Array(Math.min(65536, length));
  for (let ch = 0; ch < channels; ch++) {
    const data = buffer.getChannelData(ch);
    let i = 0;
    for (let b = 0; b < peaks.length; b++) {
      const end = Math.floor(((b + 1) * length) / peaks.length);
      let peak = peaks[b];
      for (; i < end; i++) peak = Math.max(peak, Math.abs(data[i]));
      peaks[b] = peak;
    }
  }
  const audio: AudioInfo = {
    format,
    channels,
    sampleRate,
    ...(rate !== sampleRate ? { sourceSampleRate: rate } : {}),
    length,
    peaks,
    initial: { clips: [{ start: 0, end: length }], past: [], future: [] },
  };
  const info: Info = { width: 0, height: 0, thumb: "", audio };
  return { file, kind: "audio" as const, info };
}

// Playback and export share one sample-based timeline and fade envelope.
export function schedule(
  context: BaseAudioContext,
  buffer: AudioBuffer,
  clips: Clip[],
  prefs: Preferences,
  from = 0,
  to = frames(clips),
) {
  const start = context.currentTime;
  const rate = buffer.sampleRate;
  const volume = context.createGain();
  const gain = 10 ** ((prefs.gainDb ?? 0) / 20);
  const duration = frames(clips) / rate;
  const fadeIn = Math.min(prefs.fadeIn || 0, duration / 2);
  const fadeOut = Math.min(prefs.fadeOut || 0, duration / 2);
  volume.channelCount = prefs.mono ? 1 : buffer.numberOfChannels;
  volume.channelCountMode = "explicit";
  const at = (t: number) => gain * Math.min(1, fadeIn ? t / fadeIn : 1, fadeOut ? (duration - t) / fadeOut : 1);
  volume.gain.setValueAtTime(at(from / rate), start);
  for (const t of [fadeIn, duration - fadeOut, duration]) {
    if (t > from / rate) volume.gain.linearRampToValueAtTime(at(t), start + (t - from / rate));
  }
  volume.connect(context.destination);
  let offset = 0;
  const sources = sliceClips(clips, from, to).map((clip) => {
    const source = context.createBufferSource();
    source.buffer = buffer;
    source.connect(volume);
    source.start(start + offset / rate, clip.start / rate, (clip.end - clip.start) / rate);
    offset += clip.end - clip.start;
    return source;
  });
  return {
    start,
    stop: () => {
      volume.disconnect();
      for (const source of sources) source.stop();
    },
  };
}

export const bitrates = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];

export async function convertAudio(
  doc: Doc,
  audio: AudioInfo,
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<Result> {
  const { file, preferences: prefs } = doc;
  const clips = (doc.timeline ?? audio.initial).clips;
  const seconds = frames(clips) / audio.sampleRate;
  const { ceiling } = prefs;
  const compressing = !!(prefs.compress || ceiling || prefs.bitrate);
  const channels = prefs.mono ? 1 : audio.channels;
  const sourceOut: AudioFormat =
    audio.format === "mp3" || audio.format === "m4a" || audio.format === "flac" || audio.format === "wav"
      ? audio.format
      : audio.format === "aac"
        ? "m4a"
        : "mp3";
  const format = prefs.audioFormat ?? (compressing ? "mp3" : sourceOut);
  const lossy = format === "mp3" || format === "m4a";
  const supportedRates = lossy
    ? [32000, 44100, 48000]
    : format === "flac"
      ? [8000, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000]
      : null;
  const rate =
    prefs.sampleRate ??
    (supportedRates && !supportedRates.includes(audio.sampleRate) ? 44100 : audio.sampleRate);
  const original: Result = {
    blob: file,
    original: true,
    width: 0,
    height: 0,
    audio: {
      format: audio.format,
      duration: audio.length / audio.sampleRate,
      channels: audio.channels,
      sampleRate: audio.sampleRate,
    },
  };
  const untouched =
    clips.every((clip, i) => clip.start === (clips[i - 1]?.end ?? 0)) &&
    clips.at(-1)?.end === audio.length &&
    !prefs.gainDb &&
    !prefs.fadeIn &&
    !prefs.fadeOut &&
    channels === audio.channels &&
    (!prefs.sampleRate || prefs.sampleRate === (audio.sourceSampleRate ?? audio.sampleRate));
  const canKeep =
    untouched &&
    (!prefs.audioFormat || format === audio.format) &&
    !prefs.bitrate &&
    (!ceiling || file.size <= ceiling);
  const standard = channels === 1 ? 96 : 160;
  if (
    canKeep &&
    (!compressing || ceiling || !lossy || file.size * 8 <= seconds * standard * 1000)
  )
    return original;
  const maxBitrate = format === "m4a" ? (channels === 1 ? 192 : 256) : 320;
  const targetBitrate =
    prefs.bitrate ?? (compressing || prefs.audioFormat ? standard : Math.min(maxBitrate, 256));
  const budget = ceiling ? Math.min(targetBitrate, (ceiling * 8) / (1000 * seconds)) : targetBitrate;
  let bitrate = bitrates.filter((b) => b <= Math.min(maxBitrate, budget)).at(-1) ?? 32;
  const length = Math.round(seconds * rate);
  if (length * channels > maxSamples || !length) throw new Error(tooLong);
  if (ceiling && format === "wav" && length * channels * 2 + 44 > ceiling) {
    return {
      blob: new Blob([], { type: "audio/wav" }),
      blockedBytes: length * channels * 2 + 44,
      width: 0,
      height: 0,
      audio: { format, channels, sampleRate: rate, duration: seconds },
      blockedReason: "Uncompressed WAV won’t fit. Choose MP3 or M4A, trim the audio or increase the limit.",
    };
  }
  signal.throwIfAborted();
  let buffer: AudioBuffer | undefined = await decode(file, audio.sampleRate, signal);
  const { openAudioEncoder } = await import("./audio-encode");
  signal.throwIfAborted();
  const native = untouched && rate === audio.sampleRate;
  let rendered = buffer;
  if (!native) {
    progress("Rendering edits…");
    const context = new OfflineAudioContext(channels, length, rate);
    schedule(context, buffer, clips, prefs);
    // Drop the local reference before rendering completes so callers do not
    // pin both source and rendered PCM longer than necessary.
    buffer = undefined;
    rendered = await context.startRendering();
  }
  const pcm = Array.from({ length: channels }, (_, i) => rendered.getChannelData(i).slice());
  // Release rendered buffer reference before transferring PCM to the worker.
  if (!native) rendered = undefined as unknown as AudioBuffer;
  const keep = !!(ceiling && lossy);
  const encoder = openAudioEncoder(
    { format, channels: pcm, sampleRate: rate, bitrate, keep },
    signal,
    progress,
  );
  let last: { blob: Blob; bitrate: number } | undefined;
  try {
    for (let attempt = 0; attempt < 4; attempt++) {
      signal.throwIfAborted();
      progress("Encoding " + format.toUpperCase() + "…");
      const blob = await encoder.encode(bitrate);
      if (!blob.size) throw new Error("Empty audio export. Try another format.");
      if (canKeep && blob.size >= file.size) return original;
      last = { blob, bitrate };
      if (!ceiling || blob.size <= ceiling)
        return {
          blob,
          width: 0,
          height: 0,
          audio: { format, channels, sampleRate: rate, duration: seconds, bitrate: lossy ? bitrate : undefined },
        };
      if (!lossy || bitrate === 32) break;
      const next = (bitrate * ceiling) / blob.size;
      bitrate = attempt === 2 ? 32 : (bitrates.filter((b) => b < bitrate && b <= next).at(-1) ?? 32);
    }
  } finally {
    encoder.close();
  }
  const best = canKeep && file.size < last!.blob.size ? original : { blob: last!.blob };
  return {
    ...best,
    width: 0,
    height: 0,
    audio: {
      format,
      channels,
      sampleRate: rate,
      duration: seconds,
      bitrate: lossy ? last!.bitrate : undefined,
    },
    blockedReason: "Audio exceeds this limit. Trim the track, raise the limit or choose a compressed format.",
  };
}
