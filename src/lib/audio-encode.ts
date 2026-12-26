import type { AudioFormat } from "./types";
import { runWorker } from "./worker";

export interface AudioEncodeInput {
  /** Disposable PCM planes. Ownership transfers to the encoder. */
  channels: Float32Array[];
  sampleRate: number;
  format: AudioFormat;
  /** Target kbps for MP3 and AAC. */
  bitrate: number;
  /** Keep transferred PCM resident inside the worker for bitrate retries. */
  keep?: boolean;
}

export function openAudioEncoder(
  input: AudioEncodeInput,
  signal: AbortSignal,
  progress: (label: string) => void,
) {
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
  const worker = new Worker(new URL("./audio-encode.worker.ts", import.meta.url), { type: "module" });
  const transfer = [...new Set(channels.map((channel) => channel.buffer))];
  let first = true;
  let closed = false;
  let activeReject: ((error: Error) => void) | undefined;

  const close = () => {
    if (closed) return;
    closed = true;
    signal.removeEventListener("abort", onAbort);
    worker.terminate();
    activeReject?.(signal.reason instanceof Error ? signal.reason : new DOMException("Aborted", "AbortError"));
    activeReject = undefined;
  };
  const onAbort = () => close();
  signal.addEventListener("abort", onAbort, { once: true });

  const encode = async (bitrate: number): Promise<Blob> => {
    signal.throwIfAborted();
    if (closed) throw new Error(`Couldn't start the ${label} encoder. Reload and try again.`);
    progress(`Encoding ${label}…`);
    const result = await new Promise<{ buffer: ArrayBuffer; type: string }>((resolve, reject) => {
      activeReject = reject;
      worker.onmessage = ({
        data,
      }: MessageEvent<{ progress?: string; result?: { buffer: ArrayBuffer; type: string }; error?: string }>) => {
        if (data.progress) {
          progress(data.progress);
          return;
        }
        activeReject = undefined;
        if (data.error) reject(new Error(data.error));
        else if (data.result) resolve(data.result);
        else reject(new Error(`Couldn't encode ${label}.`));
      };
      worker.onerror = (event) => {
        event.preventDefault();
        activeReject = undefined;
        close();
        reject(new Error(`Couldn't start the ${label} encoder. Reload and try again.`));
      };
      worker.onmessageerror = () => {
        activeReject = undefined;
        close();
        reject(new Error(`Couldn't encode ${label}.`));
      };
      if (first) {
        first = false;
        worker.postMessage({ ...input, bitrate }, transfer);
      } else {
        worker.postMessage({ bitrate });
      }
    });
    return new Blob([result.buffer], { type: result.type });
  };

  return { encode, close };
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
