import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent } from "react";
import type { PDFDocumentProxy, PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { canvasScale } from "../lib/canvas-limits";
import type { PdfEdit, PdfRect } from "../lib/pdf-edits";
import { haptic } from "../lib/haptics";
import type { PageMetrics } from "./PdfPage";

interface Props {
  active?: boolean;
  onPreview?: (page: number, url: string) => void;
  pdf?: PDFDocumentProxy;
  count: number;
  current: number;
  ratio: number;
  metrics: Record<number, PageMetrics>;
  edits: PdfEdit[];
  showUnbakedEdits: boolean;
  onSelect: (page: number) => void;
  onMeasure: (n: number, metrics: PageMetrics) => void;
}

function positioned(r: PdfRect): CSSProperties {
  return { left: r.x * 100 + "%", top: r.y * 100 + "%", width: r.w * 100 + "%", height: r.h * 100 + "%" };
}

export function PdfThumbs({
  active = true,
  onPreview,
  pdf,
  count,
  current,
  ratio,
  metrics,
  edits,
  showUnbakedEdits,
  onSelect,
  onMeasure,
}: Props) {
  const containerRef = useRef<HTMLElement>(null);
  const [visible, setVisible] = useState<Set<number>>(() => new Set([1, 2, 3, 4]));
  const [cache, setCache] = useState<{ pdf?: PDFDocumentProxy; urls: Record<number, string> }>({ urls: {} });
  const renderedRef = useRef<{ pdf?: PDFDocumentProxy; pages: Set<number> }>({ pages: new Set() });
  const previewCenter = onPreview ? current : undefined;
  const currentRef = useRef(current);
  useEffect(() => {
    currentRef.current = current;
  }, [current]);

  const urls = cache.pdf === pdf ? cache.urls : {};

  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const observer = new IntersectionObserver(
      (entries) => {
        setVisible((old) => {
          const next = new Set(old);
          let changed = false;
          for (const entry of entries) {
            const n = Number((entry.target as HTMLElement).dataset.thumb);
            if (!n) continue;
            if (entry.isIntersecting) {
              if (!next.has(n)) {
                next.add(n);
                changed = true;
              }
            } else if (next.has(n)) {
              next.delete(n);
              changed = true;
            }
          }
          return changed ? next : old;
        });
      },
      { root: el, rootMargin: "320px 0px" },
    );
    for (const child of el.querySelectorAll<HTMLElement>("[data-thumb]")) {
      observer.observe(child);
    }
    return () => observer.disconnect();
  }, [count]);

  useEffect(() => {
    if (renderedRef.current.pdf !== pdf) {
      renderedRef.current = { pdf, pages: new Set() };
    }
    if (!pdf) return;

    // The reader also uses these small images while a full page is painting.
    // Warm nearby pages even when the thumbnail rail is collapsed.
    const requested = new Set(active ? visible : []);
    if (previewCenter !== undefined) {
      for (let n = previewCenter - 5; n <= previewCenter + 5; n++) requested.add(n);
    }
    const pending = Array.from(requested)
      .filter((n) => n >= 1 && n <= count && !renderedRef.current.pages.has(n))
      .sort((a, b) => Math.abs(a - currentRef.current) - Math.abs(b - currentRef.current));

    if (!pending.length) return;

    let disposed = false;
    let activeTask: ReturnType<PDFPageProxy["render"]> | undefined;
    let activeCanvas: HTMLCanvasElement | undefined;

    (async () => {
      for (const n of pending) {
        if (disposed) break;
        try {
          const page = await pdf.getPage(n);
          if (disposed) break;
          const view = page.getViewport({ scale: 1 });
          onMeasure(n, { ratio: view.height / view.width, width: view.width, height: view.height });
          const targetWidth = Math.round(112 * Math.min(2, window.devicePixelRatio || 1));
          const scale = canvasScale(view.width, view.height, targetWidth / view.width);
          const viewport = page.getViewport({ scale });
          const canvas = document.createElement("canvas");
          canvas.width = Math.max(1, Math.round(viewport.width));
          canvas.height = Math.max(1, Math.round(viewport.height));
          activeCanvas = canvas;
          const task = page.render({ canvas, viewport, background: "#fff" });
          activeTask = task;
          await task.promise;
          if (disposed) {
            canvas.width = canvas.height = 0;
            break;
          }
          const url = canvas.toDataURL("image/jpeg", 0.85);
          canvas.width = canvas.height = 0;
          activeCanvas = undefined;
          activeTask = undefined;
          renderedRef.current.pages.add(n);
          onPreview?.(n, url);
          setCache((prev) => ({
            pdf,
            urls: { ...(prev.pdf === pdf ? prev.urls : {}), [n]: url },
          }));
        } catch {
          if (activeCanvas) {
            activeCanvas.width = activeCanvas.height = 0;
            activeCanvas = undefined;
          }
          if (disposed) break;
        }
      }
    })();

    return () => {
      disposed = true;
      activeTask?.cancel();
      if (activeCanvas) activeCanvas.width = activeCanvas.height = 0;
    };
  }, [pdf, visible, count, onMeasure, active, previewCenter, onPreview]);

  useEffect(() => {
    const container = containerRef.current;
    if (!container) return;
    const btn = container.querySelector<HTMLElement>(`[data-thumb="${current}"]`);
    if (!btn) return;
    const pad = 12;
    const top = btn.offsetTop - pad;
    const bottom = btn.offsetTop + btn.offsetHeight + pad;
    if (top < container.scrollTop) {
      container.scrollTop = Math.max(0, top);
    } else if (bottom > container.scrollTop + container.clientHeight) {
      container.scrollTop = bottom - container.clientHeight;
    }
  }, [current]);

  function onKeyDown(e: KeyboardEvent<HTMLElement>) {
    if (e.altKey || e.metaKey || e.ctrlKey) return;
    const next = {
      ArrowUp: Math.max(1, current - 1),
      ArrowDown: Math.min(count, current + 1),
      Home: 1,
      End: count,
    }[e.key];
    if (next === undefined) return;
    e.preventDefault();
    if (next !== current) onSelect(next);
    containerRef.current?.querySelector<HTMLButtonElement>(`[data-thumb="${next}"]`)?.focus();
  }

  return (
    <nav className="pdf-thumbs" ref={containerRef} aria-label="Page thumbnails" onKeyDown={onKeyDown}>
      {Array.from({ length: count }, (_, i) => {
        const n = i + 1;
        const pageRatio = metrics[n]?.ratio ?? ratio;
        const pageWidth = metrics[n]?.width ?? 612;
        const pageEdits = showUnbakedEdits ? edits.filter((e) => e.page === n && e.type !== "field") : [];
        return (
          <button
            key={n}
            type="button"
            className="pdf-thumb"
            data-thumb={n}
            tabIndex={n === current ? 0 : -1}
            aria-label={`Page ${n}`}
            aria-current={n === current ? "page" : undefined}
            onClick={() => {
              haptic.tap();
              onSelect(n);
            }}
          >
            <span className="pdf-thumb-frame" style={{ aspectRatio: String(1 / pageRatio) }}>
              {urls[n] ? (
                <img src={urls[n]} alt="" draggable={false} />
              ) : (
                <span className="pdf-thumb-placeholder" aria-hidden="true" />
              )}
              {pageEdits.map((edit, idx) =>
                edit.type === "redact" ? (
                  <span key={idx} className="pdf-blackout" style={positioned(edit)} />
                ) : edit.type === "text" || edit.type === "replace" ? (
                  <span
                    key={idx}
                    className="pdf-thumb-text"
                    style={{
                      ...positioned(edit),
                      color: edit.color,
                      fontSize: (edit.size / pageWidth) * 100 + "cqw",
                      background: edit.type === "replace" ? "white" : "transparent",
                    }}
                  >
                    {edit.text}
                  </span>
                ) : null,
              )}
            </span>
            <span className="pdf-thumb-label">{n}</span>
          </button>
        );
      })}
    </nav>
  );
}
