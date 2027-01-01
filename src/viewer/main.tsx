import { createRoot } from "react-dom/client";
import { useCallback, useEffect, useState } from "react";
import { LoaderCircle } from "lucide-react";
import type { PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { withPdf } from "../lib/open-pdf";
import { handler, incomingPdf } from "./source";
import { Reader } from "./Reader";
import "../index.css";
import "../styles/pdf-editor.css";
import "./viewer.css";

export function Viewer() {
  const [file, setFile] = useState<File>();
  const [opened, setOpened] = useState<{ pdf: PDFDocumentProxy; ratio: number }>();
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(location.search !== "?open");
  const [automatic, setAutomatic] = useState(loading);

  const fail = useCallback((reason: unknown) => {
    setFile(undefined);
    setOpened(undefined);
    setLoading(false);
    setError(reason instanceof Error ? reason.message : "Couldn’t open this PDF.");
    if (automatic && handler) void handler.abortAndFallbackToNativeHandler().catch(() => {});
  }, [automatic]);

  useEffect(() => {
    if (!automatic) return;
    const controller = new AbortController();
    const { signal } = controller;
    void incomingPdf(signal).then(
      next => { if (!signal.aborted) setFile(next); },
      reason => { if (!signal.aborted) fail(reason); },
    );
    return () => controller.abort();
  }, [automatic, fail]);

  useEffect(() => {
    if (!file) return;
    const controller = new AbortController();
    const { signal } = controller;
    document.title = file.name + " · FileSmith";
    void withPdf(file, signal, async (pdf) => {
      const view = (await pdf.getPage(1)).getViewport({ scale: 1 });
      signal.throwIfAborted();
      setOpened({ pdf, ratio: view.height / view.width });
      await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }));
    }, "preview", "document").catch((reason) => {
      if (!signal.aborted) fail(reason);
    });
    return () => controller.abort();
  }, [file, fail]);

  if (opened && file) return <Reader key={`${file.name}:${file.size}:${file.lastModified}`} {...opened} file={file} />;
  return (
    <main className="reader-start">
      {loading ? <LoaderCircle className="spin" aria-label="Opening PDF" /> : (
        <>
          <img src="/favicon.svg" width="62" height="62" alt="" />
          <h1>FileSmith PDF Viewer</h1>
          {error && <p role="alert">{error}</p>}
          <label className="reader-open">
            Open PDF
            <input type="file" accept=".pdf,application/pdf" onChange={(event) => {
              const next = event.target.files?.[0];
              if (!next) return;
              setAutomatic(false);
              setLoading(true);
              setFile(next);
            }} />
          </label>
        </>
      )}
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<Viewer />);
