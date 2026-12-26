import type { EncodePayload, EncodedImage } from "./pdf-encode";

interface Job {
  payload: EncodePayload;
  resolve: (result: EncodedImage | "fallback" | undefined) => void;
  reject: (error: Error) => void;
}

interface Result {
  id: number;
  result?: EncodedImage | "fallback";
  error?: string;
}

export class EncodePool {
  readonly size: number;
  private workers: Worker[] = [];
  private idle: Worker[] = [];
  private queue: Job[] = [];
  private active = new Map<Worker, Job & { id: number }>();
  private nextId = 0;
  private closed = false;

  constructor(size: number) {
    this.size = size;
  }

  private spawn() {
    const worker = new Worker(new URL("./pdf-encode.worker.ts", import.meta.url), { type: "module" });
    worker.onmessage = ({ data }: MessageEvent<Result>) => {
      const job = this.active.get(worker);
      if (!job || job.id !== data.id) return;
      this.active.delete(worker);
      this.idle.push(worker);
      if (data.error) job.reject(new Error(data.error));
      else job.resolve(data.result);
      this.next();
    };
    const failed = (event: Event) => {
      event.preventDefault();
      const job = this.active.get(worker);
      this.active.delete(worker);
      this.workers = this.workers.filter((candidate) => candidate !== worker);
      this.idle = this.idle.filter((candidate) => candidate !== worker);
      worker.terminate();
      if (job) job.reject(new Error("The image encoder stopped."));
      if (!this.closed) {
        // Without workers left the main worker falls back to encoding inline.
        if (!this.workers.length) this.close();
        else this.next();
      }
    };
    worker.onerror = worker.onmessageerror = failed;
    return worker;
  }

  private next() {
    if (this.closed) return;
    while (this.queue.length) {
      if (!this.idle.length) {
        if (this.workers.length >= this.size) return;
        try {
          const worker = this.spawn();
          this.workers.push(worker);
          this.idle.push(worker);
        } catch {
          this.close();
          return;
        }
      }
      const worker = this.idle.pop()!;
      const job = this.queue.shift()!;
      const id = this.nextId++;
      this.active.set(worker, { ...job, id });
      const transfer = job.payload.source.kind === "samples" ? [job.payload.source.data.buffer] : [];
      try {
        worker.postMessage({ ...job.payload, id }, transfer);
      } catch (error) {
        this.active.delete(worker);
        this.idle.push(worker);
        job.reject(error instanceof Error ? error : new Error(String(error)));
      }
    }
  }

  run(payload: EncodePayload): Promise<EncodedImage | "fallback" | undefined> {
    if (this.closed) return Promise.reject(new Error("The image encoder stopped."));
    return new Promise((resolve, reject) => {
      this.queue.push({ payload, resolve, reject });
      this.next();
    });
  }

  close() {
    this.closed = true;
    for (const job of this.queue) job.reject(new Error("The image encoder stopped."));
    this.queue = [];
    for (const worker of this.workers) worker.terminate();
    this.workers = [];
    this.idle = [];
    for (const job of this.active.values()) job.reject(new Error("The image encoder stopped."));
    this.active.clear();
  }
}
