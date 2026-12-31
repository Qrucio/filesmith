import { useEffect, useMemo, useRef, useState } from "react";
import type { PDFDocumentProxy, PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { canvasScale } from "../lib/canvas-limits";
import { withPdf } from "../lib/open-pdf";
import { pdfResources } from "../lib/pdf-resources";
import type { PageMetrics } from "./PdfPage";

type Urls = Record<number, string>;
const { constrained, renderers } = pdfResources(navigator);

function encodePreviewBlob(canvas: HTMLCanvasElement, quality: number) {
  return new Promise<Blob>((resolve, reject) => {
    canvas.toBlob(
      (blob) => (blob ? resolve(blob) : reject(new Error("Preview encode failed"))),
      "image/jpeg",
      quality,
    );
  });
}

async function paint(pdf: PDFDocumentProxy, n: number, signal: AbortSignal, nearby: boolean) {
  const page = await pdf.getPage(n);
  const canvas = document.createElement("canvas");
  let task: ReturnType<PDFPageProxy["render"]> | undefined;
  const cancel = () => task?.cancel();
  try {
    signal.throwIfAborted();
    const { width, height } = page.getViewport({ scale: 1 });
    // Only nearby pages need to double as a full-width reading surface.
    const scale = canvasScale(width, height, nearby
      ? Math.min(512 / width, 672 / height)
      : Math.min(288 / width, 512 / height));
    const viewport = page.getViewport({ scale });
    canvas.width = Math.max(1, Math.round(viewport.width));
    canvas.height = Math.max(1, Math.round(viewport.height));
    task = page.render({ canvas, viewport, background: "#fff" });
    signal.addEventListener("abort", cancel);
    await task.promise;
    signal.throwIfAborted();
    const encoded = await encodePreviewBlob(canvas, nearby ? 0.9 : 0.85);
    signal.throwIfAborted();
    return {
      url: URL.createObjectURL(encoded),
      pixels: canvas.width * canvas.height,
      metrics: { width, height, ratio: height / width },
    };
  } finally {
    signal.removeEventListener("abort", cancel);
    canvas.width = canvas.height = 0;
    page.cleanup();
  }
}

export function usePagePreviews(
  blob: Blob, count: number, current: number, active: boolean,
  onMeasure: (n: number, value: PageMetrics) => void,
  options: { first?: string; readerHidden?: boolean },
) {
  const { first, readerHidden } = options;
  const [rail, setRail] = useState(() => new Set([1, 2, 3, 4]));
  const [cache, setCache] = useState<{ blob: Blob; urls: Urls }>();
  const schedule = useRef<(pages: number[], center: number) => void>(undefined);
  const standalone = readerHidden !== undefined;
  const skipFirst = !!first;

  useEffect(() => {
    if (count === 1 && skipFirst) return;
    let session: AbortController | undefined;
    let idle: number | undefined;
    const ready = new Map<number, { url: string; pixels: number }>();
    const failed = new Set<number>();
    let cachedPixels = 0;
    const busy = new Set<number>();
    let queue: number[] = [];
    let center = 1;
    const measures = new Map<number, PageMetrics>();
    let frame = 0;
    function publish() {
      frame = 0;
      for (const [n, metrics] of measures) onMeasure(n, metrics);
      measures.clear();
      setCache({ blob, urls: Object.fromEntries(Array.from(ready, ([n, image]) => [n, image.url])) });
    }
    let pdf: PDFDocumentProxy | undefined;
    function close() {
      clearTimeout(idle);
      pdf = undefined;
      session?.abort();
      session = undefined;
      busy.clear();
    }

    // Keep the bounded image cache across idle periods. Reopen the second
    // document only on a cache miss, never just because the tab regained focus.
    function open() {
      const controller = new AbortController();
      session = controller;
      const { signal } = controller;
      void withPdf(blob, signal, async opened => {
        signal.throwIfAborted();
        pdf = opened;
        const finished = new Promise<void>(resolve =>
          signal.addEventListener("abort", () => resolve(), { once: true }));
        pump();
        await finished;
      }, "inspect", standalone ? "document" : "shared").catch(() => {
        if (session === controller) close();
      });
    }

    // Only reorder pending work on scroll. Canceling in-flight PDF.js tasks
    // on every intersection change used to starve fast scrolling.
    function pump() {
      if (!session) {
        if (queue.length) open();
        return;
      }
      const { signal } = session;
      // Leave room for the first two full-size pages while the viewer opens.
      const lanes = ready.size < 2 ? Math.min(2, renderers) : renderers;
      while (pdf && !signal.aborted && busy.size < lanes && queue.length) {
        const n = queue.shift()!;
        if (ready.has(n) || busy.has(n) || failed.has(n)) continue;
        busy.add(n);
        paint(pdf, n, signal, Math.abs(n - center) <= 3).then(({ url, pixels, metrics }) => {
          if (signal.aborted) {
            URL.revokeObjectURL(url);
            return;
          }
          measures.set(n, metrics);
          const previous = ready.get(n);
          if (previous) {
            cachedPixels -= previous.pixels;
            URL.revokeObjectURL(previous.url);
          }
          ready.set(n, { url, pixels });
          cachedPixels += pixels;
          // Repeated jumps can fill the cache with larger reading previews.
          while (ready.size > (constrained ? 48 : 128) || cachedPixels > (constrained ? 6_000_000 : 16_000_000)) {
            const [oldest, image] = ready.entries().next().value!;
            cachedPixels -= image.pixels;
            URL.revokeObjectURL(image.url);
            ready.delete(oldest);
          }
          frame ||= requestAnimationFrame(publish);
        }).catch(() => {
          if (!signal.aborted) failed.add(n);
          // Full-resolution rendering is independent of optional previews.
        }).finally(() => {
          // An old session may finish after a hide/show and a new render
          // of the same page. It must not free the new session's lane.
          if (signal.aborted) return;
          busy.delete(n);
          pump();
        });
      }
      if (!busy.size && !queue.length) {
        if (ready.size === count - Number(skipFirst)) close();
        else if (standalone) idle = window.setTimeout(close, 8000);
      }
    }
    schedule.current = (pages, page) => {
      clearTimeout(idle);
      if (!pages.length) {
        queue = [];
        close();
        return;
      }
      center = page;
      // Keep visible pages hot when older previews are evicted.
      for (const n of pages) {
        const image = ready.get(n);
        if (image) {
          ready.delete(n);
          ready.set(n, image);
        }
      }
      queue = pages.filter(n => !ready.has(n) && !busy.has(n));
      pump();
    };
    return () => {
      schedule.current = undefined;
      cancelAnimationFrame(frame);
      close();
      for (const image of ready.values()) URL.revokeObjectURL(image.url);
      ready.clear();
    };
  }, [blob, count, skipFirst, onMeasure, standalone]);

  useEffect(() => {
    if (readerHidden) {
      schedule.current?.([], current);
      return;
    }
    const pages = new Set([current]);
    if (active) for (const n of rail) pages.add(n);
    const warmAll = active && !constrained && count <= 48 && blob.size <= 32 * 1024 ** 2;
    const ahead = warmAll ? count : active ? 10 : 5;
    for (let i = 1; i <= ahead; i++) {
      pages.add(current + i);
      pages.add(current - i);
    }
    if (first || (standalone && !active)) pages.delete(1);
    schedule.current?.([...pages].filter(n => n >= 1 && n <= count), current);
  }, [blob, count, current, active, first, rail, onMeasure, standalone, readerHidden]);

  // Never expose a cached page from a different revision, even for one frame.
  const urls = cache?.blob === blob ? cache.urls : undefined;
  const previews = useMemo(() => {
    if (!first) return urls ?? {};
    return urls ? { ...urls, 1: first } : { 1: first };
  }, [urls, first]);
  return { previews, setRail };
}
