import type { AudioFormat } from "./types";
import { runWorker } from "./worker";

export interface AudioEncodeInput {
  /** Disposable PCM planes. Ownership transfers to the encoder. */
  channels: Float32Array[];
  sampleRate: number;
  format: AudioFormat;
  /** Target kbps for MP3 and AAC. */
  bitrate: number;
}

export async function encodeAudio(
  input: AudioEncodeInput,
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<Blob> {
  signal.throwIfAborted();
  const { channels, format } = input;
  if (
    !channels.length ||
    channels.length > 2 ||
    !channels[0].length ||
    channels.some((channel) => channel.length !== channels[0].length)
  ) {
    throw new Error("Choose a non-empty mono or stereo clip.");
  }

  const label = format.toUpperCase();
  progress(`Encoding ${label}…`);
  const { buffer, type } = await runWorker<{ buffer: ArrayBuffer; type: string }>(
    new Worker(new URL("./audio-encode.worker.ts", import.meta.url), { type: "module" }),
    input,
    `Couldn't start the ${label} encoder. Reload and try again.`,
    signal,
    progress,
    [...new Set(channels.map((channel) => channel.buffer))],
  );
  return new Blob([buffer], { type });
}
