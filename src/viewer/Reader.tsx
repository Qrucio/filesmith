import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { Download, LoaderCircle, Minus, PanelLeft, Plus, Printer } from "lucide-react";
import type { PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { PageNumber } from "../components/PageNumber";
import { releasePaintings } from "../lib/pdf-paintings";
import { PdfPage, type PageMetrics } from "../components/PdfPage";
import { usePagePreviews } from "../components/usePagePreviews";
import { PdfThumbs } from "../components/PdfThumbs";
import { pdfResources } from "../lib/pdf-resources";
import { usePrintPdf } from "./usePrintPdf";

const printShortcut = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘P" : "Ctrl+P";

// Thumbnail arrivals and scroll counters should not rebuild selectable text.
const ReaderPage = memo(PdfPage);
const { constrained } = pdfResources(navigator);
const noop = () => {};
const readOnly = {
  edits: [], onStartInline: noop, onChangeInline: noop, onCommitInline: noop, onRemoveInline: noop, commit: noop, open: noop,
};

export function Reader({ pdf, ratio, file }: { pdf: PDFDocumentProxy; ratio: number; file: File }) {
  const count = pdf.numPages;
  const toolbar = useRef<HTMLButtonElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const [pages, setPages] = useState(count > 1 && innerWidth > 760);
  const previous = useRef(new Map<HTMLElement, DOMRect>());
  const togglePages = useCallback(() => {
    const el = scroll.current!;
    const animate = el.clientWidth > 600 && !matchMedia("(prefers-reduced-motion: reduce)").matches;
    previous.current.clear();
    for (const canvas of el.querySelectorAll(".pdf-paint canvas")) {
      const page = canvas.closest<HTMLElement>(".pdf-page")!;
      if (animate) previous.current.set(page, page.getBoundingClientRect());
      else for (const animation of page.getAnimations()) animation.cancel();
    }
    if (el.parentElement!.querySelector(".pdf-thumbs")?.contains(document.activeElement)) el.focus();
    setPages((open) => !open);
  }, []);

  const {
    containerRef: printRef,
    pages: printPages,
    pageCss,
    busy: printBusy,
    progress: printProgress,
    error: printError,
    start: startPrint,
    cancel: cancelPrint,
    dismissError: dismissPrintError,
  } = usePrintPdf(pdf);

  useEffect(() => {
    function key(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing) return;
      if ((event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey && event.key.toLowerCase() === "p") {
        event.preventDefault();
        if (!event.repeat) void startPrint();
        return;
      }
      if (event.repeat || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return;
      if (event.key === "Escape" && printBusy) {
        event.preventDefault();
        cancelPrint();
        return;
      }
      if (event.key.toLowerCase() !== "s") return;
      if (event.target instanceof HTMLElement &&
          (event.target.isContentEditable || event.target.closest("input, textarea, select, [role=textbox]"))) return;
      event.preventDefault();
      togglePages();
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [togglePages, startPrint, cancelPrint, printBusy]);

  const [metrics, setMetrics] = useState<Record<number, PageMetrics>>({});
  const [current, setCurrent] = useState(1);
  const [zoom, setZoom] = useState<number | "width">("width");
  const [size, setSize] = useState({ w: 0, full: 0 });
  const [visible, setVisible] = useState(() => new Set([1]));
  const download = useRef<HTMLAnchorElement>(null);
  const measure = useCallback((n: number, next: PageMetrics) => {
    setMetrics((old) => old[n] ? old : { ...old, [n]: next });
  }, []);

  const [hidden, setHidden] = useState(document.hidden);
  useEffect(() => {
    const update = () => setHidden(document.hidden);
    document.addEventListener("visibilitychange", update);
    update();
    return () => document.removeEventListener("visibilitychange", update);
  }, []);

  useEffect(() => {
    if (hidden) releasePaintings(pdf);
  }, [hidden, pdf]);

  const { previews, setRail } = usePagePreviews(file, count, current, pages, measure, { readerHidden: hidden });

  useEffect(() => {
    const href = URL.createObjectURL(file);
    download.current!.href = href;
    return () => URL.revokeObjectURL(href);
  }, [file]);

  useLayoutEffect(() => {
    const el = scroll.current!;
    const observer = new ResizeObserver(([entry]) => {
      const full = el.clientWidth;
      // Commit the final geometry before the browser paints the new rail padding.
      const next = { w: Math.round(entry.contentRect.width), full };
      if (previous.current.size) flushSync(() => setSize(next));
      else setSize(next);
    });
    observer.observe(el);
    el.focus();
    return () => observer.disconnect();
  }, []);

  const available = Math.max(1, size.w - (size.w < 500 ? 24 : 56));
  const scale = zoom === "width" ? 1 : zoom;
  const width = Math.max(1, Math.round(available * scale));
  // Rasterize for the widest layout once. Sidebar changes only scale the cached canvas.
  const fullWidth = Math.max(1, size.full - (size.full < 500 ? 24 : 56));
  const rasterWidth = Math.round(fullWidth * scale);
  const heights = useMemo(() => Array.from({ length: count }, (_, i) =>
    Math.max(1, Math.round(width * (metrics[i + 1]?.ratio ?? ratio)))), [count, width, metrics, ratio]);

  useEffect(() => {
    const el = scroll.current!;
    const observer = new IntersectionObserver((entries) => {
      setVisible((old) => {
        const next = new Set(old);
        let changed = false;
        for (const entry of entries) {
          const n = Number((entry.target as HTMLElement).dataset.page);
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
    }, { root: el, rootMargin: constrained ? "360px 0px" : "640px 0px" });
    el.querySelectorAll(".pdf-page").forEach((page) => observer.observe(page));
    return () => observer.disconnect();
  }, [count]);

  function page(n: number) {
    return scroll.current!.firstElementChild!.children[n - 1] as HTMLElement;
  }

  const anchor = useRef({ n: 1, fraction: 0 });
  function jump(n: number) {
    // A resize or late measurement can run before the scroll event.
    anchor.current = { n, fraction: 0 };
    scroll.current!.scrollTop = page(n).offsetTop - 16;
    setCurrent(n);
    if (innerWidth <= 600) setPages(false);
  }

  // Keep the same document position when resizing or changing zoom.
  const layout = useRef({ width, area: size.w, heights });
  useLayoutEffect(() => {
    const el = scroll.current!;
    const { n, fraction } = anchor.current;
    const before = layout.current;
    layout.current = { width, area: size.w, heights };
    const resized = before.width !== width || before.area !== size.w;
    // Even writing the same scrollTop can interrupt a browser smooth scroll.
    // A new thumbnail measurement normally changes nothing above the viewport.
    if (!resized && !heights.some((h, i) => i < n && h !== before.heights[i])) return;
    el.scrollTop = page(n).offsetTop - 16 + fraction * heights[n - 1];
    if (resized) el.scrollLeft = (el.scrollWidth - el.clientWidth) / 2;
  }, [heights, size.w, width]);

  // Animate only painted pages, from their on-screen positions to the final layout.
  // A second toggle can start midway through the previous transition.
  useLayoutEffect(() => {
    const el = scroll.current!;
    if (!previous.current.size) return;
    const padding = parseFloat(getComputedStyle(el).paddingLeft);
    if (Math.abs(el.clientWidth - padding - size.w) > 1) return;
    for (const node of previous.current.keys()) {
      for (const animation of node.getAnimations()) animation.cancel();
    }
    const frames = Array.from(previous.current, ([node, from]) => ({ node, from, to: node.getBoundingClientRect() }));
    previous.current.clear();
    for (const { node, from, to } of frames) {
      if (!to.width) continue;
      const transform = `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width})`;
      node.animate([{ transform }, { transform: "none" }], { duration: 180, easing: "cubic-bezier(.2,0,0,1)" });
    }
  }, [pages, size.w]);

  const scrollRaf = useRef(0);
  useEffect(() => () => cancelAnimationFrame(scrollRaf.current), []);
  function trackScroll() {
    if (scrollRaf.current) return;
    scrollRaf.current = requestAnimationFrame(() => {
      scrollRaf.current = 0;
      const el = scroll.current;
      if (!el) return;
      let low = 1, high = count;
      while (low < high) {
        const mid = Math.ceil((low + high) / 2);
        if (page(mid).offsetTop <= el.scrollTop + 17) low = mid;
        else high = mid - 1;
      }
      anchor.current = { n: low, fraction: (el.scrollTop + 16 - page(low).offsetTop) / heights[low - 1] };
      setCurrent(el.scrollTop + el.clientHeight >= el.scrollHeight - 1 && el.scrollTop > 0 ? count : low);
    });
  }

  return (
    <main className="pdf-editor reader" aria-label="FileSmith PDF Viewer">
      <div className="pdf-toolbar">
        <div className="reader-document">
          <button ref={toolbar} className="icon" aria-label="Pages" aria-keyshortcuts="S"
            title={pages ? "Hide pages (S)" : "Show pages (S)"} aria-pressed={pages} onClick={togglePages}>
            <PanelLeft size={16} />
          </button>
          <div className="brand">
            <img src="/favicon.svg" alt="" width="22" height="22" />
            <span>FileSmith</span>
          </div>
          <span className="reader-name" title={file.name}>{file.name}</span>
        </div>
        <div className="pdf-toolbar-left">
          <PageNumber current={current} count={count} jump={jump} />
        </div>
        <div className="pdf-zoom">
          <button className="icon" aria-label="Zoom out" title="Zoom out" disabled={scale <= 0.25}
            onClick={() => setZoom(Math.max(0.25, scale - 0.25))}><Minus size={16} /></button>
          <button className="quiet pdf-zoom-reset" aria-label="Fit width" title="Fit width" onClick={() => setZoom("width")}>
            {zoom === "width" ? "Fit width" : Math.round(scale * 100) + "%"}
          </button>
          <button className="icon" aria-label="Zoom in" title="Zoom in" disabled={scale >= 3}
            onClick={() => setZoom(Math.min(3, scale + 0.25))}><Plus size={16} /></button>
          <button
            className="icon"
            aria-label="Print"
            aria-keyshortcuts="Control+P Meta+P"
            aria-busy={printBusy || undefined}
            title={printBusy ? "Preparing pages for printing…" : `Print (${printShortcut})`}
            disabled={printBusy}
            onClick={() => void startPrint()}
          >
            {printBusy ? <LoaderCircle className="spin" size={16} /> : <Printer size={16} />}
          </button>
          <a ref={download} download={file.name} title="Download original PDF" aria-label="Download original PDF">
            <Download size={16} />
          </a>
        </div>
      </div>
      <div className={pages ? "pdf-body has-thumbs" : "pdf-body"}>
        {pages && <div className="pdf-thumbs-backdrop" onClick={() => setPages(false)} />}
        <div className="reader-rail" inert={!pages}>
          <PdfThumbs previews={previews} setVisible={setRail} count={count} current={current} ratio={ratio} metrics={metrics}
            edits={[]} showUnbakedEdits={false} onSelect={jump} />
        </div>
        <div className="pdf-scroll" ref={scroll} tabIndex={-1} aria-label="PDF pages" onScroll={trackScroll}
          onKeyDown={(event) => {
            if (event.key === "Tab" && !event.shiftKey && event.target === event.currentTarget) {
              event.preventDefault();
              toolbar.current?.focus();
            }
          }}>
          <div className="pdf-stack" style={{ width }}>
            {heights.map((height, i) => (
              <div className="pdf-page" key={i} data-page={i + 1} aria-label={"Page " + (i + 1)} style={{ height }}>
                {i > 0 && previews[i + 1] && <img className="reader-preview" src={previews[i + 1]} alt="" draggable={false} />}
                {size.w > 0 && (i + 1 === current || (!hidden && (visible.has(i + 1) || i === current))) && <ReaderPage pdf={pdf} number={i + 1} width={width} rasterWidth={rasterWidth} mode="Read"
                  hideOverlays onMeasure={measure} {...readOnly} />}
              </div>
            ))}
          </div>
        </div>
      </div>
      {printProgress && (
        <div className="reader-print-status" role="status" aria-live="polite">
          <span>Preparing page {Math.min(printProgress.total, printProgress.done + 1)} of {printProgress.total}…</span>
          <button onClick={cancelPrint}>Cancel</button>
        </div>
      )}
      {printError && (
        <div className="reader-print-status error" role="alert">
          <span>{printError}</span>
          <button onClick={dismissPrintError}>Dismiss</button>
        </div>
      )}
      {pageCss && <style media="print">{pageCss}</style>}
      <div className="reader-print" ref={printRef} aria-hidden="true">
        {printPages.map((item) => (
          <div
            className="reader-print-page"
            key={item.number}
            data-print-page={item.number}
            style={{
              page: item.pageName,
              width: `${item.widthPt}pt`,
              height: `${item.heightPt}pt`,
            }}
          >
            <img src={item.url} alt="" draggable={false} />
          </div>
        ))}
      </div>
      <div className="reader-print-fallback" aria-hidden="true">
        Use the Print button or press {printShortcut} to print all pages.
      </div>
    </main>
  );
}
