import { useCallback, useEffect, useRef, useState } from "react";
import type { Timeline } from "../lib/audio-edits";
import { convert, inspect, unchangedImage } from "../lib/conversion";
import type { Doc, Preferences } from "../lib/types";

const concurrency = navigator.hardwareConcurrency >= 6 ? 2 : 1;
let seq = 0;

function revise(doc: Doc, preferences: Preferences, pinned: boolean, readyAt: number): Doc {
  // Image-only edits shouldn't restart a PDF and vice versa.
  const relevant = (prefs: Preferences) => {
    const { compress, format, maxEdge, keepDimensions, reencode, dpi, pdfMode, quality, ceiling } = prefs;
    if (doc.kind === "video") return { compress, ceiling, video: prefs.video };
    if (doc.kind === "audio") {
      const { audioFormat, bitrate, mono, gainDb, fadeIn, fadeOut, sampleRate } = prefs;
      return { compress, ceiling, audioFormat, bitrate, mono, gainDb, fadeIn, fadeOut, sampleRate };
    }
    if (doc.kind === "image")
      return { compress, format, maxEdge, keepDimensions, reencode, quality, ceiling };
    return pdfMode === "lossless"
      ? { compress, pdfMode, ceiling }
      : { compress, pdfMode, dpi, pdfQuality: ceiling ? undefined : prefs.pdfQuality, ceiling };
  };
  if (JSON.stringify(relevant(doc.preferences)) === JSON.stringify(relevant(preferences))) {
    return { ...doc, preferences, pinned };
  }
  return {
    ...doc,
    preferences,
    pinned,
    readyAt,
    revision: doc.revision + 1,
    error: undefined,
    // A no-op setting should never flash "Updating…" or disable downloads.
    result: doc.kind === "image" && doc.info ? unchangedImage(doc.file, doc.info, preferences) : undefined,
    progress: undefined,
  };
}

export function useWorkbench() {
  const [docs, setDocs] = useState<Doc[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [baseline, setBaseline] = useState<Preferences>({});
  const active = docs.find((d) => d.id === activeId) ?? docs[0];
  const jobs = useRef(new Map<string, { controller: AbortController; revision: number }>());

  useEffect(() => {
    const running = jobs.current;
    return () => {
      for (const job of running.values()) job.controller.abort();
      running.clear();
    };
  }, []);

  const previousRenders = useRef<string[]>([]);
  useEffect(() => {
    const names = docs.flatMap((d) => d.result?.video?.temporary ?? []);
    const prev = previousRenders.current;
    if (names.length === prev.length && names.every((name, i) => name === prev[i])) return;
    for (const name of prev) {
      // Give downloads that have just started time to acquire the file.
      if (!names.includes(name))
        window.setTimeout(() => void import("../lib/video").then((m) => m.removeTemporary(name)), 30000);
    }
    previousRenders.current = names;
  }, [docs]);

  // Deduplicate queued edits and immediately discard stale results, even during the debounce.
  useEffect(() => {
    const running = jobs.current;
    for (const [id, job] of running) {
      if (!docs.some((d) => d.id === id && d.revision === job.revision)) {
        job.controller.abort();
        running.delete(id);
      }
    }
    const pending = docs.filter((d) => !d.result && !d.error && !running.has(d.id));
    const preferred = pending.findIndex((d) => d.id === activeId);
    if (preferred > 0) pending.unshift(...pending.splice(preferred, 1));
    // A large bitmap and its codec buffers can occupy hundreds of MB.
    // Keep only one such job resident, including the initial decode.
    // PDF pipelines already parallelize encoding internally via EncodePool,
    // so running two concurrently can spawn 18-20 WASM workers at once.
    const large = (doc: Doc) =>
      doc.kind === "pdf" ||
      doc.kind === "video" ||
      doc.kind === "audio" ||
      doc.file.size >= 32 * 1024 * 1024 ||
      (doc.kind === "image" && !doc.info && doc.file.size >= 4 * 1024 * 1024) ||
      (doc.info && doc.info.width * doc.info.height > 16_777_216);
    for (const doc of pending.slice(0, concurrency - running.size)) {
      if (running.size && (large(doc) || docs.some((d) => running.has(d.id) && large(d)))) break;
      const controller = new AbortController();
      const { signal } = controller;
      running.set(doc.id, { controller, revision: doc.revision });
      const patch = (fields: Partial<Doc>) => {
        if (signal.aborted) return;
        setDocs((list) =>
          list.map((d) => (d.id === doc.id && d.revision === doc.revision ? { ...d, ...fields } : d)),
        );
      };
      const timer = window.setTimeout(
        async () => {
          signal.removeEventListener("abort", cancelTimer);
          try {
            const report = (progress: string) => patch({ progress });
            const input = doc.info
              ? { file: doc.file, kind: doc.kind, info: doc.info }
              : await inspect(doc.file, signal, doc.pdfEdits?.length ? undefined : doc.preferences, report);
            signal.throwIfAborted();
            const { file, kind, info } = input;
            patch({ file, kind, info, progress: kind === "image" ? "Reading pixels…" : "Optimizing…" });
            const result = input.finishPdf
              ? await input.finishPdf()
              : await convert({ ...doc, file, kind, info }, info, signal, report);
            patch({ result, progress: undefined });
          } catch (error) {
            patch({
              error:
                error instanceof Error ? error.message : "Unable to read the file. Try a different file.",
              progress: undefined,
            });
          } finally {
            if (!signal.aborted) {
              running.delete(doc.id);
            }
          }
        },
        Math.max(0, (doc.readyAt ?? 0) - performance.now()),
      );
      const cancelTimer = () => window.clearTimeout(timer);
      signal.addEventListener("abort", cancelTimer, { once: true });
    }
  }, [docs, activeId]);

  const addFiles = useCallback(
    (files: File[], override?: Preferences) => {
      if (!files.length) return;
      const preferences = override ?? baseline;
      if (override) setBaseline(override);
      const added = files.map((file): Doc => ({
        id: String(++seq),
        file,
        preferences,
        revision: 0,
        pinned: false,
        kind:
          file.type.startsWith("video/") || /\.(mp4|m4v|mov|mkv)$/i.test(file.name)
            ? "video"
            : file.type.startsWith("audio/") || /\.(mp3|wav|flac|m4a|ogg|opus|aac|webm)$/i.test(file.name)
              ? "audio"
              : file.type === "application/pdf" || /\.pdf$/i.test(file.name)
                ? "pdf"
                : "image",
      }));
      setDocs((list) => [...list, ...added]);
      setActiveId(added[0].id);
    },
    [baseline],
  );

  function update(id: string, preferences?: Preferences) {
    const readyAt = performance.now() + 160;
    setDocs((list) =>
      list.map((d) => (d.id === id ? revise(d, preferences ?? baseline, !!preferences, readyAt) : d)),
    );
  }

  function edit(id: string, changes: { timeline: Timeline } | { pdfEdits: NonNullable<Doc["pdfEdits"]> }) {
    const readyAt = performance.now() + 320;
    setDocs((list) =>
      list.map((d) =>
        d.id === id
          ? {
              ...d,
              ...changes,
              readyAt,
              revision: d.revision + 1,
              result: undefined,
              progress: undefined,
              error: undefined,
            }
          : d,
      ),
    );
  }

  function rename(id: string, stem: string) {
    setDocs((list) => list.map((d) => (d.id === id ? { ...d, stem } : d)));
  }

  function updateAll(preferences: Preferences, includePinned = false) {
    // A batch shares one debounce window, including files still waiting for a worker.
    const readyAt = performance.now() + 160;
    setBaseline(preferences);
    setDocs((list) =>
      list.map((d) => (d.pinned && !includePinned ? d : revise(d, preferences, false, readyAt))),
    );
  }

  function remove(id: string) {
    if (docs.length === 1) setBaseline({});
    if (active?.id === id) {
      const index = docs.indexOf(active);
      setActiveId((docs[index + 1] ?? docs[index - 1])?.id ?? null);
    }
    setDocs((list) => list.filter((d) => d.id !== id));
  }

  function clear() {
    setDocs([]);
    setBaseline({});
    setActiveId(null);
  }

  return { docs, active, baseline, setActiveId, addFiles, update, edit, rename, updateAll, remove, clear };
}
