import { useEffect, useMemo, useState } from "react";
import type { Node } from "@tiptap/pm/model";
import { binary, type Draft } from "../../lib/text";
import { serialize } from "../../lib/text-engine";
import { runWorker } from "../../lib/worker";

export interface Output {
  source?: string;
  blob?: Blob;
  error?: string;
}

export function useOutput(doc: Node, draft: Draft, inspect: boolean): Output {
  const { title, body, settings } = draft;
  const job = useMemo(() => ({ title, body, settings }), [title, body, settings]);
  const [render, setRender] = useState<Output & { job: typeof job }>();
  useEffect(() => {
    if (!binary(job.settings.format)) return;
    const controller = new AbortController();
    const timer = window.setTimeout(async () => {
      try {
        const blob = await runWorker<Blob>(
          new Worker(new URL("../../lib/text-output.worker.ts", import.meta.url), { type: "module" }),
          job,
          "Couldn’t create the document.",
          controller.signal,
        );
        if (!controller.signal.aborted) setRender({ job, blob });
      } catch (error) {
        if (!controller.signal.aborted)
          setRender({ job, error: error instanceof Error ? error.message : "Export failed." });
      }
    }, 350);
    return () => {
      clearTimeout(timer);
      controller.abort();
    };
  }, [job]);
  const result = useMemo(() => {
    try {
      if (binary(settings.format) && !inspect) return {};
      const source = serialize(doc, draft);
      if (binary(settings.format)) return { source };
      const type =
        settings.format === "html" ? "text/html" : settings.format === "md" ? "text/markdown" : "text/plain";
      return { source, blob: new Blob([source], { type: type + ";charset=utf-8" }) };
    } catch {
      return { error: "Couldn’t serialize this document. Try another format." };
    }
  }, [doc, draft, settings.format, inspect]);
  if (render?.job === job) return { source: result.source, blob: render.blob, error: render.error };
  return result;
}
