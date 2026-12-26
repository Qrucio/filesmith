import {
  AudioSample,
  AudioSampleSource,
  BufferTarget,
  FlacOutputFormat,
  Mp3OutputFormat,
  Mp4OutputFormat,
  Output,
  Quality,
  WavOutputFormat,
} from "mediabunny";
import type { AudioEncodeInput } from "./audio-encode";

const codecs = {
  mp3: { container: Mp3OutputFormat, codec: "mp3", mime: "audio/mpeg" },
  m4a: { container: Mp4OutputFormat, codec: "aac", mime: "audio/mp4" },
  flac: { container: FlacOutputFormat, codec: "flac", mime: "audio/flac" },
  wav: { container: WavOutputFormat, codec: "pcm-s16", mime: "audio/wav" },
} as const;

// The MP3 muxer writes the encoder delay but assumes zero end trim. Include
// the actual final frame padding so re-imported cuts and loops stay in time.
// Only adjust a recognizable Xing/Info frame with Mediabunny's LAME layout.
function setMp3EndPadding(buffer: ArrayBuffer, length: number) {
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);
  const header = String.fromCharCode(...bytes.subarray(0, 192));
  const info = header.search(/Info|Xing/);
  const lame = info + 116;
  if (
    info < 0 ||
    lame + 36 > bytes.length ||
    view.getUint32(info + 4) !== 7 ||
    header.slice(lame, lame + 4) !== "LAME"
  )
    return;
  const frameCount = view.getUint32(info + 8);
  const samplesPerFrame = (bytes[1] & 24) === 24 ? 1152 : 576;
  const delay = view.getUint16(lame + 21) >> 4;
  const padding = frameCount * samplesPerFrame - length - delay;
  if (padding < 529 || padding > 0xfff) return;
  view.setUint16(lame + 22, ((delay & 15) << 12) | padding);
  // CRC-16/ARC covers the frame header through the last LAME field.
  let crc = 0;
  for (const value of bytes.subarray(0, lame + 34)) {
    crc ^= value;
    for (let i = 0; i < 8; i++) crc = (crc >>> 1) ^ (crc & 1 ? 0xa001 : 0);
  }
  view.setUint16(lame + 34, crc);
}

let saved: AudioEncodeInput | undefined;
let encoderReady: AudioEncodeInput["format"] | undefined;

async function ensureEncoder(format: AudioEncodeInput["format"]) {
  if (encoderReady === format) return;
  if (format === "mp3") (await import("@mediabunny/mp3-encoder")).registerMp3Encoder();
  if (format === "m4a") (await import("@mediabunny/aac-encoder")).registerAacEncoder();
  if (format === "flac") (await import("@mediabunny/flac-encoder")).registerFlacEncoder();
  encoderReady = format;
}

async function encode({ channels, sampleRate, bitrate, format }: AudioEncodeInput) {
  await ensureEncoder(format);

  const { container, codec, mime } = codecs[format];
  const output = new Output({ format: new container(), target: new BufferTarget() });
  const source = new AudioSampleSource({
    codec,
    quality:
      codec === "pcm-s16"
        ? undefined
        : codec === "flac"
          ? new Quality("high")
          : new Quality({ bitrate: bitrate * 1000 }),
  });
  output.addAudioTrack(source);
  await output.start();

  const length = channels[0].length;
  let last = 0;
  // Bounded chunks limit extra PCM copies. Awaiting each write applies encoder backpressure.
  const frames = 16384;
  for (let offset = 0; offset < length; offset += frames) {
    const count = Math.min(frames, length - offset);
    const data = new Float32Array(channels.length * count);
    for (let i = 0; i < channels.length; i++) {
      data.set(channels[i].subarray(offset, offset + count), i * count);
    }
    const sample = new AudioSample({
      format: "f32-planar",
      numberOfChannels: channels.length,
      sampleRate,
      timestamp: offset / sampleRate,
      data,
    });
    try {
      await source.add(sample);
    } finally {
      sample.close();
    }
    const progress = Math.floor(((offset + count) * 100) / length);
    if (progress > last && progress < 100) {
      self.postMessage({ progress: `Encoding ${format.toUpperCase()} · ${progress}%` });
      last = progress;
    }
  }
  source.close();
  await output.finalize();
  const buffer = output.target.buffer;
  if (!buffer?.byteLength) throw new Error("No encoded samples.");
  if (format === "mp3") setMp3EndPadding(buffer, length);
  return { buffer, type: mime };
}

self.onmessage = async ({ data }: MessageEvent<AudioEncodeInput | { bitrate: number }>) => {
  const job = "channels" in data ? data : saved ? { ...saved, bitrate: data.bitrate } : undefined;
  if (!job) {
    self.postMessage({ error: "Encoder input is missing. Reload and try again." });
    return;
  }
  if ("channels" in data && data.keep) saved = data;
  try {
    const result = await encode(job);
    self.postMessage({ result }, { transfer: [result.buffer] });
  } catch {
    self.postMessage({
      error: `Couldn't encode ${job.format.toUpperCase()}. Try a different sample rate or format.`,
    });
  }
};
