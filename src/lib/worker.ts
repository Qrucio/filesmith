// A job owns its decoder and WASM heap. Terminating the worker also
// interrupts synchronous codecs when a file is removed or settings change.
export function runWorker<T, Progress = string>(
  worker: Worker,
  job: unknown,
  failure: string,
  signal?: AbortSignal,
  progress?: (label: Progress) => void,
  transfer: Transferable[] = [],
  recycle?: (worker: Worker) => void,
): Promise<T> {
  return new Promise((resolve, reject) => {
    const dispose = (success = false) => {
      signal?.removeEventListener("abort", abort);
      worker.onmessage = worker.onerror = worker.onmessageerror = null;
      if (success && recycle) recycle(worker);
      else worker.terminate();
    };
    const abort = () => {
      dispose();
      reject(signal?.reason);
    };
    if (signal?.aborted) return abort();
    signal?.addEventListener("abort", abort, { once: true });
    worker.onmessage = ({ data }) => {
      if (data.progress) return progress?.(data.progress);
      dispose(!data.error);
      if (data.error) reject(new Error(data.error));
      else resolve(data.result);
    };
    worker.onerror = worker.onmessageerror = () => {
      dispose();
      reject(new Error(failure));
    };
    try {
      worker.postMessage(job, transfer);
    } catch (error) {
      dispose();
      reject(error);
    }
  });
}
