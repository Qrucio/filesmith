import {
  AudioSample,
  AudioSampleSink,
  AudioSampleSource,
  BlobSource,
  CanvasSink,
  Conversion,
  Input,
  MATROSKA,
  MP4,
  Mp4OutputFormat,
  Output,
  QTFF,
  Quality,
  StreamTarget,
  VideoSampleSink,
  VideoSampleSource,
  WEBM,
  WebMOutputFormat,
  canEncodeAudio,
  canEncodeVideo,
  type InputAudioTrack,
  type InputVideoTrack,
  type StreamTargetChunk,
} from "mediabunny";
import type { Clip } from "./audio-edits";
import { codecs, type Codec, type VideoInfo, type VideoSettings, type videoPlan } from "./video-plan";

type Job = {
  file: File;
  thumbnails?: boolean;
  clips: Clip[];
  plan: ReturnType<typeof videoPlan>;
  settings?: VideoSettings;
  temporary?: string;
  ceiling?: number;
  retryLimitRatio?: number;
};

async function inspect(
  input: Input,
  track: InputVideoTrack,
  audio: InputAudioTrack | null,
): Promise<VideoInfo> {
  const container = await input.getFormat();
  const format =
    container === WEBM ? "webm" : container === MATROSKA ? "mkv" : container === QTFF ? "mov" : "mp4";
  const width = await track.getDisplayWidth();
  const height = await track.getDisplayHeight();
  const first = await track.getFirstTimestamp();
  const duration = ((await track.getDurationFromMetadata()) ?? (await track.computeDuration())) - first;
  if (!Number.isFinite(duration) || duration <= 0 || !width || !height)
    throw new Error("No playable video frames.");
  const codec = (await track.getCodec()) ?? "unknown";
  const metrics = await track.computeFrameRateMetrics({ targetPacketCount: 90 });
  const fps =
    Number.isFinite(metrics.bestGuessFrameRate) && metrics.bestGuessFrameRate > 0
      ? metrics.bestGuessFrameRate
      : 30;
  const encoders: Codec[] = [];
  for (const c of Object.keys(codecs) as Codec[]) {
    if (await canEncodeVideo(c, { width: 640, height: 360 })) encoders.push(c);
  }
  const issue =
    width * height > 4096 * 2160
      ? "This frame exceeds the local editing budget of 8.85 megapixels. Use a smaller copy."
      : (await track.hasHighDynamicRange())
        ? "HDR conversion could change colors. Use an SDR copy to edit."
        : !(await track.canDecode())
          ? "This browser can’t decode " + codec.toUpperCase() + ". Try another device or an H.264 copy."
          : !encoders.length
            ? "Video encoding is unavailable in this browser."
            : undefined;
  return {
    width,
    height,
    duration,
    codec,
    format,
    fps,
    issue,
    encoders,
    audio: audio ? ((await audio.getCodec()) ?? "unknown") : undefined,
    extraTracks: (await input.getTracks()).length > (audio ? 2 : 1),
  };
}

async function filmstrip(track: InputVideoTrack) {
  const sink = new CanvasSink(track, { width: 144, height: 84, fit: "cover", poolSize: 1 });
  const start = await track.getFirstTimestamp();
  const duration = ((await track.getDurationFromMetadata()) ?? (await track.computeDuration())) - start;
  let index = 0;
  const times = Array.from({ length: 12 }, (_, i) => start + (duration * (i + 0.25)) / 12);
  for await (const frame of sink.canvasesAtTimestamps(times)) {
    if (frame) {
      const blob = await (frame.canvas as OffscreenCanvas).convertToBlob({ type: "image/jpeg", quality: 0.72 });
      self.postMessage({ progress: { index, total: times.length, blob } });
    }
    index++;
  }
}

// Both containers seek backwards to finish their headers. Use fixed-size byte
// blocks for small exports (avoiding O(N^2) nested Blob slices), and let the
// file system absorb random writes for big ones.
const BLOCK_SIZE = 2 * 1024 ** 2;
async function destination(name: string | undefined, type: string) {
  let handle: FileSystemFileHandle | undefined;
  let stream: FileSystemWritableFileStream | undefined;
  if (name) {
    try {
      const root = await navigator.storage.getDirectory();
      handle = await root.getFileHandle(name, { create: true });
      stream = await handle.createWritable();
    } catch {
      // Private windows and some WebKit builds lack writable storage.
    }
  }
  const blocks = new Map<number, Uint8Array<ArrayBuffer>>();
  let totalSize = 0;
  const target = new StreamTarget(
    new WritableStream<StreamTargetChunk>({
      async write(chunk) {
        if (stream) return stream.write(chunk);
        const end = chunk.position + chunk.data.byteLength;
        if (end > 128 * 1024 ** 2)
          throw new Error("No writable browser storage. Keep output under 128 MiB or trim the video.");
        let srcOffset = 0;
        let pos = chunk.position;
        while (srcOffset < chunk.data.byteLength) {
          const idx = Math.floor(pos / BLOCK_SIZE);
          const off = pos % BLOCK_SIZE;
          const len = Math.min(BLOCK_SIZE - off, chunk.data.byteLength - srcOffset);
          let block = blocks.get(idx);
          if (!block) {
            block = new Uint8Array(BLOCK_SIZE);
            blocks.set(idx, block);
          }
          block.set(chunk.data.subarray(srcOffset, srcOffset + len), off);
          srcOffset += len;
          pos += len;
        }
        if (end > totalSize) totalSize = end;
      },
      close: () => stream?.close(),
      abort: () => {
        blocks.clear();
        return stream?.abort();
      },
    }),
    { chunked: true, chunkSize: BLOCK_SIZE },
  );
  return {
    target,
    async result() {
      if (!stream || !handle) {
        const parts: BlobPart[] = [];
        for (let pos = 0; pos < totalSize; pos += BLOCK_SIZE) {
          const len = Math.min(BLOCK_SIZE, totalSize - pos);
          const block = blocks.get(pos / BLOCK_SIZE);
          parts.push(block ? (len === BLOCK_SIZE ? block : block.subarray(0, len)) : new Uint8Array(len));
        }
        const blob = new Blob(parts, { type });
        blocks.clear();
        return { blob, stored: false };
      }
      const file = await handle.getFile();
      return { blob: file.slice(0, file.size, type), stored: true };
    },
  };
}

function cutAudio(sample: AudioSample, start: number, end: number, offset: number, gain: number) {
  const { numberOfChannels, numberOfFrames, sampleRate, timestamp } = sample;
  const from = Math.max(0, Math.round((start - timestamp) * sampleRate));
  const to = Math.min(numberOfFrames, Math.round((end - timestamp) * sampleRate));
  if (to <= from) return;
  const data = new Float32Array((to - from) * numberOfChannels);
  sample.copyTo(data, { planeIndex: 0, format: "f32", frameOffset: from, frameCount: to - from });
  if (gain !== 1) for (let i = 0; i < data.length; i++) data[i] *= gain;
  return new AudioSample({
    data,
    format: "f32",
    numberOfChannels,
    sampleRate,
    timestamp: offset + Math.max(0, timestamp + from / sampleRate - start),
  });
}

// WebKit/GStreamer can assign one timestamp to every Opus packet from
// a resampler block. Feed one 20 ms frame per encode to preserve sync.
function opusFrames(sample: AudioSample) {
  const frames: AudioSample[] = [];
  for (let i = 0; i < sample.numberOfFrames; i += 960) {
    const start = sample.timestamp + i / 48000;
    frames.push(cutAudio(sample, start, start + 0.02, start, 1)!);
  }
  return frames;
}

async function encode(job: Job, track: InputVideoTrack, audio: InputAudioTrack | null, retry = false) {
  const { plan, clips, settings } = job;
  const { width, height, duration, audioRate, codec, bitrate, format, fps, crop } = plan;
  const mp4 = format === "mp4";
  const muxer = mp4 ? new Mp4OutputFormat({ fastStart: false }) : new WebMOutputFormat();
  if (plan.copyVideo) {
    const dest = await destination(job.temporary, "video/" + format);
    const output = new Output({ target: dest.target, format: muxer });
    const copy = await Conversion.init({
      input: track.input,
      output,
      tracks: "primary",
      audio: { discard: true },
      copy: { mode: "forced", shiftTolerance: Infinity },
      tags: {},
      showWarnings: false,
    });
    if (!copy.isValid) throw new Error("Can’t copy the video stream. Select a different codec.");
    let last = -1;
    copy.onProgress = (p) => {
      const pct = Math.floor(p * 100);
      if (pct !== last) self.postMessage({ progress: "Copying video · " + pct + "%" });
      last = pct;
    };
    await copy.execute();
    return dest.result();
  }
  const quality = new Quality({ bitrate });
  if (!(await canEncodeVideo(codec, { width, height, quality, frameRate: fps })))
    throw new Error("This encoder can’t handle these settings. Try a smaller resolution or another format.");
  const videoIn = new VideoSampleSink(track);
  const transform =
    crop ||
    (await track.getRotation()) ||
    (await track.getFlip()) ||
    (await track.getCodedWidth()) !== width ||
    (await track.getCodedHeight()) !== height;
  const videoOut = new VideoSampleSource({
    codec,
    quality,
    keyFrameInterval: 3,
    transform: transform ? { width, height, fit: "fill", crop, frameRate: fps } : { frameRate: fps },
  });
  let audioIn: AudioSampleSink | undefined;
  let audioOut: AudioSampleSource | undefined;
  if (audio && audioRate) {
    if (!(await audio.canDecode()))
      throw new Error("Audio decoding unavailable. Remove audio or try another browser.");
    const audioCodec = mp4 ? "aac" : "opus";
    const numberOfChannels = Math.min(2, await audio.getNumberOfChannels());
    const options = { sampleRate: 48000, numberOfChannels, quality: new Quality({ bitrate: audioRate }) };
    if (mp4) {
      // Use the bundled encoder consistently, including on builds where
      // native AAC reports support but emits repeated packet timestamps.
      if (!retry) (await import("@mediabunny/aac-encoder")).registerAacEncoder();
    } else if (!(await canEncodeAudio(audioCodec, options))) {
      throw new Error("Opus encoding unavailable. Choose MP4 or remove audio.");
    }
    audioIn = new AudioSampleSink(audio);
    audioOut = new AudioSampleSource({
      codec: audioCodec,
      quality: options.quality,
      transform: { sampleRate: 48000, numberOfChannels, process: mp4 ? undefined : opusFrames },
    });
  }
  const dest = await destination(job.temporary, "video/" + format);
  const output = new Output({ target: dest.target, format: muxer });
  output.addVideoTrack(videoOut);
  if (audioOut) output.addAudioTrack(audioOut);
  const origin = await track.getFirstTimestamp();
  let offset = 0;
  let lastProgress = -1;
  let audioSamples = 0;
  await output.start();
  try {
    for (const clip of clips) {
      const start = origin + clip.start;
      const end = origin + clip.end;
      const sounds = audioIn?.samples(start, end);
      let sound = (await sounds?.next())?.value;
      // Bound interleaving even if audio encodes far faster than video.
      async function pump(until: number) {
        while (sound && sound.timestamp < until) {
          const sample = cutAudio(sound, start, end, offset, (settings?.volume ?? 100) / 100);
          sound.close();
          if (sample) {
            try {
              await audioOut!.add(sample);
              audioSamples++;
            } finally {
              sample.close();
            }
          }
          sound = (await sounds?.next())?.value;
        }
      }
      let count = 0;
      for await (const frame of videoIn.samples(start, end)) {
        try {
          const time = Math.max(start, frame.timestamp);
          await pump(time);
          frame.setDuration(Math.min(end - time, Math.max(0, frame.timestamp + frame.duration - time)));
          frame.setTimestamp(offset + time - start);
          await videoOut.add(frame);
          count++;
          const pct = Math.min(100, Math.floor((100 * (offset + time - start)) / duration));
          if (pct !== lastProgress) {
            self.postMessage({
              progress: (retry ? "Fitting size" : "Encoding " + format.toUpperCase()) + " · " + pct + "%",
            });
            lastProgress = pct;
          }
        } finally {
          frame.close();
        }
      }
      if (!count) throw new Error("No frames in this clip. Move its boundary or use a longer clip.");
      await pump(Infinity);
      offset += clip.end - clip.start;
    }
    if (audioOut && !audioSamples) throw new Error("No audio in the selected clips. Remove audio to export.");
    videoOut.close();
    audioOut?.close();
    await output.finalize();
  } catch (error) {
    await output.cancel().catch(() => {});
    throw error;
  }
  const result = await dest.result();
  if (!result.blob.size) throw new Error("The encoder produced an empty file.");
  if (
    !retry &&
    job.ceiling &&
    result.blob.size > job.ceiling &&
    (!job.retryLimitRatio || result.blob.size <= job.ceiling * job.retryLimitRatio)
  ) {
    const next = Math.floor((((bitrate + audioRate) * job.ceiling) / result.blob.size) * 0.9 - audioRate);
    if (next >= 24000) return encode({ ...job, plan: { ...plan, bitrate: next } }, track, audio, true);
  }
  return result;
}

self.onmessage = async ({ data: job }: MessageEvent<Job>) => {
  const input = new Input({ source: new BlobSource(job.file), formats: [MP4, QTFF, WEBM, MATROSKA] });
  try {
    const track = await input.getPrimaryVideoTrack();
    const audio = await input.getPrimaryAudioTrack();
    const result = !track
      ? null
      : job.thumbnails
        ? await filmstrip(track)
        : job.plan
          ? await encode(job, track, audio)
          : await inspect(input, track, audio);
    self.postMessage({ result });
  } catch (err) {
    self.postMessage({
      error:
        err instanceof DOMException && err.name === "QuotaExceededError"
          ? "Not enough local storage. Trim the video or free disk space."
          : err instanceof Error
            ? err.message
            : "Video processing failed. Try a different format.",
    });
  } finally {
    input.dispose();
  }
};
