import { useEffect, useMemo, useRef, useState } from "react";
import type { Node } from "@tiptap/pm/model";
import { binary, type Draft } from "../../lib/text";
import { serialize } from "../../lib/text-engine";

export interface Output {
  source?: string;
  blob?: Blob;
  error?: string;
}

export function useOutput(doc: Node, draft: Draft, inspect: boolean): Output {
  const { title, body, settings } = draft;
  const isBinary = binary(settings.format);
  const job = useMemo(() => ({ title, body, settings }), [title, body, settings]);
  const [render, setRender] = useState<Output & { job: typeof job }>();
  const workerRef = useRef<Worker | null>(null);
  const busyRef = useRef(false);

  // Keep the binary export worker warm while editing DOCX/PDF so pdfmake/vfs_fonts
  // and docx are loaded once per session. Terminate only if aborted mid-flight or on leave.
  useEffect(() => {
    if (!isBinary) {
      workerRef.current?.terminate();
      workerRef.current = null;
      busyRef.current = false;
    }
  }, [isBinary]);

  useEffect(() => {
    return () => {
      workerRef.current?.terminate();
      workerRef.current = null;
      busyRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!isBinary) return;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      if (cancelled) return;
      const worker = (workerRef.current ??= new Worker(
        new URL("../../lib/text-output.worker.ts", import.meta.url),
        { type: "module" },
      ));
      busyRef.current = true;
      worker.onmessage = ({ data }: MessageEvent<{ result?: Blob; error?: string }>) => {
        busyRef.current = false;
        if (cancelled) return;
        if (data.error) setRender({ job, error: data.error });
        else if (data.result) setRender({ job, blob: data.result });
        else setRender({ job, error: "Couldn’t create the document." });
      };
      worker.onerror = (event) => {
        event.preventDefault();
        busyRef.current = false;
        worker.terminate();
        if (workerRef.current === worker) workerRef.current = null;
        if (!cancelled) setRender({ job, error: "Couldn’t create the document." });
      };
      worker.onmessageerror = () => {
        busyRef.current = false;
        worker.terminate();
        if (workerRef.current === worker) workerRef.current = null;
        if (!cancelled) setRender({ job, error: "Couldn’t create the document." });
      };
      worker.postMessage(job);
    }, 800);
    return () => {
      cancelled = true;
      clearTimeout(timer);
      if (busyRef.current && workerRef.current) {
        workerRef.current.terminate();
        workerRef.current = null;
        busyRef.current = false;
      }
    };
  }, [isBinary, job]);
  const result = useMemo(() => {
    try {
      if (isBinary && !inspect) return {};
      const source = serialize(doc, draft);
      if (isBinary) return { source };
      const type =
        settings.format === "html" ? "text/html" : settings.format === "md" ? "text/markdown" : "text/plain";
      return { source, blob: new Blob([source], { type: type + ";charset=utf-8" }) };
    } catch {
      return { error: "Couldn’t serialize this document. Try another format." };
    }
  }, [doc, draft, isBinary, settings.format, inspect]);
  if (render?.job === job) return { ...result, ...render };
  return result;
}
