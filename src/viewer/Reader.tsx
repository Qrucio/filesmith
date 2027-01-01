import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { flushSync } from "react-dom";
import {
  Check,
  Download,
  LayoutGrid,
  LoaderCircle,
  Minus,
  PanelLeft,
  PenLine,
  Plus,
  Printer,
  RotateCw,
  Save,
  Search,
} from "lucide-react";
import { AnnotationMode, type PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { PageNumber } from "../components/PageNumber";
import { releasePaintings } from "../lib/pdf-paintings";
import { PdfPage, type PageMetrics } from "../components/PdfPage";
import { usePagePreviews } from "../components/usePagePreviews";
import { PdfThumbs } from "../components/PdfThumbs";
import { pdfResources } from "../lib/pdf-resources";
import { AnnotLayer } from "./AnnotLayer";
import { AnnotToolbar, SelectedAnnotBar, SelectionPicker } from "./AnnotToolbar";
import { PrintPages } from "./PrintPages";
import { FindBar, FindHits } from "./FindBar";
import { GridView } from "./GridView";
import { useAnnotations } from "./annot/useAnnotations";
import {
  HIGHLIGHT_COLORS,
  HIGHLIGHT_OPACITY,
  HIGHLIGHTER_WIDTHS,
  PEN_COLORS,
  PEN_WIDTHS,
  clampRect,
  colorsEqual,
  displayToNorm,
  mergeLineRects,
  type PdfRect,
} from "./annot/types";
import { useFindPdf } from "./useFindPdf";
import { usePrintPdf } from "./usePrintPdf";

const printShortcut = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘P" : "Ctrl+P";
const saveShortcut = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘S" : "Ctrl+S";
const findShortcut = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘F" : "Ctrl+F";

// Thumbnail arrivals and scroll counters should not rebuild selectable text.
const ReaderPage = memo(PdfPage);
const { constrained } = pdfResources(navigator);
const noop = () => {};
const readOnly = {
  edits: [], onStartInline: noop, onChangeInline: noop, onCommitInline: noop, onRemoveInline: noop, commit: noop, open: noop,
};

type ZoomMode = number | "width" | "page";

export function Reader({ pdf, ratio, file }: { pdf: PDFDocumentProxy; ratio: number; file: File }) {
  const count = pdf.numPages;
  const toolbar = useRef<HTMLButtonElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const [pages, setPages] = useState(count > 1 && innerWidth > 760);
  const [gridOpen, setGridOpen] = useState(false);
  const [rotation, setRotation] = useState(0); // 0..3 CW 90° steps
  const previous = useRef(new Map<HTMLElement, DOMRect>());

  const togglePages = useCallback(() => {
    const el = scroll.current;
    if (!el || gridOpen) {
      setPages((open) => !open);
      return;
    }
    const animate = el.clientWidth > 600 && !matchMedia("(prefers-reduced-motion: reduce)").matches;
    previous.current.clear();
    for (const canvas of el.querySelectorAll(".pdf-paint canvas")) {
      const page = canvas.closest<HTMLElement>(".pdf-page")!;
      if (animate) previous.current.set(page, page.getBoundingClientRect());
      else for (const animation of page.getAnimations()) animation.cancel();
    }
    if (el.parentElement!.querySelector(".pdf-thumbs")?.contains(document.activeElement)) el.focus();
    setPages((open) => !open);
  }, [gridOpen]);

  const annot = useAnnotations(pdf, file);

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
  } = usePrintPdf(pdf, {
    getPageAnnotations: annot.getPageAnnotations,
    isPageBaseModified: annot.isPageBaseModified,
  });

  const [metrics, setMetrics] = useState<Record<number, PageMetrics>>({});
  const [current, setCurrent] = useState(1);
  const [zoom, setZoom] = useState<ZoomMode>("width");
  const [size, setSize] = useState({ w: 0, h: 0, full: 0 });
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

  const { previews, setRail } = usePagePreviews(file, count, current, pages || gridOpen, measure, { readerHidden: hidden });

  useEffect(() => {
    const href = URL.createObjectURL(file);
    if (download.current) download.current.href = href;
    return () => URL.revokeObjectURL(href);
  }, [file]);

  useLayoutEffect(() => {
    const el = scroll.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) => {
      const full = el.clientWidth;
      const next = { w: Math.round(entry.contentRect.width), h: Math.round(entry.contentRect.height), full };
      if (previous.current.size) flushSync(() => setSize(next));
      else setSize(next);
    });
    observer.observe(el);
    el.focus();
    return () => observer.disconnect();
  }, [gridOpen]);

  const {
    ensurePageLoaded,
    setPendingSelection,
    setSelected,
    annotatedPages: getAnnotatedPages,
    version: annotVersion,
  } = annot;

  // Lazily load existing annotations for visible pages.
  useEffect(() => {
    if (hidden) return;
    for (const n of visible) void ensurePageLoaded(n);
  }, [visible, hidden, ensurePageLoaded]);

  const displayRatioOf = useCallback((pageNum: number) => {
    const base = metrics[pageNum]?.ratio ?? ratio;
    return rotation % 2 === 1 ? 1 / base : base;
  }, [metrics, ratio, rotation]);

  const uprightSizeOf = useCallback((pageNum: number): readonly [number, number] => {
    const m = metrics[pageNum];
    if (m) return [m.width, m.height];
    return [612, 612 * ratio];
  }, [metrics, ratio]);

  const availableW = Math.max(1, size.w - (size.w < 500 ? 24 : 56));
  const availableH = Math.max(1, size.h - 32);
  const currentRatio = displayRatioOf(current);
  const fitPageScale = Math.min(1, availableH / Math.max(1, availableW * currentRatio));
  const scale = zoom === "width" ? 1 : zoom === "page" ? fitPageScale : zoom;
  const width = Math.max(1, Math.round(availableW * scale));
  // Rasterize for the widest layout once. Sidebar changes only scale the cached canvas.
  const fullWidth = Math.max(1, size.full - (size.full < 500 ? 24 : 56));
  const rasterWidth = Math.round(fullWidth * scale);
  const heights = useMemo(() => Array.from({ length: count }, (_, i) =>
    Math.max(1, Math.round(width * displayRatioOf(i + 1)))), [count, width, displayRatioOf]);

  useEffect(() => {
    const el = scroll.current;
    if (!el || gridOpen) return;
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
  }, [count, gridOpen]);

  function pageEl(n: number) {
    return scroll.current?.firstElementChild?.children[n - 1] as HTMLElement | undefined;
  }

  const anchor = useRef({ n: 1, fraction: 0 });
  const jump = useCallback((n: number) => {
    const clamped = Math.max(1, Math.min(count, n));
    anchor.current = { n: clamped, fraction: 0 };
    setCurrent(clamped);
    if (gridOpen) {
      setGridOpen(false);
      requestAnimationFrame(() => {
        const target = scroll.current?.firstElementChild?.children[clamped - 1] as HTMLElement | undefined;
        if (target && scroll.current) scroll.current.scrollTop = target.offsetTop - 16;
      });
      return;
    }
    const target = pageEl(clamped);
    if (target && scroll.current) scroll.current.scrollTop = target.offsetTop - 16;
    if (innerWidth <= 600) setPages(false);
  }, [count, gridOpen]);

  const find = useFindPdf(pdf, jump);
  const { loadPageRuns } = find;

  // Preload page text rects when highlighter tool is active so hold-to-snap aligns to text lines.
  useEffect(() => {
    if (annot.tool !== "highlighter") return;
    for (const n of visible) void loadPageRuns(n);
  }, [annot.tool, visible, loadPageRuns]);

  // Keep the same document position when resizing, rotating, or changing zoom.
  const layout = useRef({ width, area: size.w, heights });
  useLayoutEffect(() => {
    const el = scroll.current;
    if (!el || gridOpen) return;
    const { n, fraction } = anchor.current;
    const before = layout.current;
    layout.current = { width, area: size.w, heights };
    const resized = before.width !== width || before.area !== size.w;
    if (!resized && !heights.some((h, i) => i < n && h !== before.heights[i])) return;
    const target = pageEl(n);
    if (!target) return;
    el.scrollTop = target.offsetTop - 16 + fraction * heights[n - 1];
    if (resized) el.scrollLeft = (el.scrollWidth - el.clientWidth) / 2;
  }, [heights, size.w, width, gridOpen]);

  // Animate only painted pages, from their on-screen positions to the final layout.
  useLayoutEffect(() => {
    const el = scroll.current;
    if (!el || !previous.current.size) return;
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

  // Capture text selections inside the PDF stage to show the Highlight/Underline/StrikeOut picker.
  useEffect(() => {
    function handleSelection() {
      if (annot.tool !== "select" || gridOpen) return;
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || !sel.rangeCount) {
        setPendingSelection(undefined);
        return;
      }
      const text = sel.toString().trim();
      if (!text) {
        setPendingSelection(undefined);
        return;
      }
      const range = sel.getRangeAt(0);
      const node = range.commonAncestorContainer instanceof Element
        ? range.commonAncestorContainer
        : range.commonAncestorContainer.parentElement;
      const pageNode = node?.closest<HTMLElement>(".pdf-page");
      if (!pageNode || !scroll.current?.contains(pageNode)) return;
      const pageNum = Number(pageNode.dataset.page);
      if (!pageNum) return;
      const pageBox = pageNode.getBoundingClientRect();
      if (pageBox.width <= 0 || pageBox.height <= 0) return;

      const rawRects: PdfRect[] = [];
      for (const clientRect of range.getClientRects()) {
        if (clientRect.width < 1 || clientRect.height < 1) continue;
        const p1 = displayToNorm({
          x: (clientRect.left - pageBox.left) / pageBox.width,
          y: (clientRect.top - pageBox.top) / pageBox.height,
        }, rotation);
        const p2 = displayToNorm({
          x: (clientRect.right - pageBox.left) / pageBox.width,
          y: (clientRect.bottom - pageBox.top) / pageBox.height,
        }, rotation);
        rawRects.push(clampRect(p1.x, p1.y, p2.x, p2.y));
      }
      const merged = mergeLineRects(rawRects);
      if (!merged.length) return;
      setSelected(undefined);
      setPendingSelection({ page: pageNum, rects: merged, textPreview: text.slice(0, 60) });
    }
    document.addEventListener("mouseup", handleSelection);
    document.addEventListener("keyup", handleSelection);
    return () => {
      document.removeEventListener("mouseup", handleSelection);
      document.removeEventListener("keyup", handleSelection);
    };
  }, [annot.tool, setPendingSelection, setSelected, gridOpen, rotation]);

  const cycleFit = useCallback(() => {
    setZoom((prev) => (prev === "width" ? "page" : "width"));
  }, []);

  const rotateCw = useCallback(() => {
    setRotation((r) => (r + 1) % 4);
  }, []);

  const toggleGrid = useCallback(() => {
    setGridOpen((open) => !open);
  }, []);

  // Keyboard shortcuts matching FileSmith Desktop.
  useEffect(() => {
    function key(event: KeyboardEvent) {
      if (event.defaultPrevented || event.isComposing) return;
      const inInput = event.target instanceof HTMLElement &&
        (event.target.isContentEditable || event.target.closest("input, textarea, select, [role=textbox]"));
      const mod = event.metaKey || event.ctrlKey;
      const k = event.key.toLowerCase();

      if (mod && !event.altKey) {
        if (!event.shiftKey && k === "p") {
          event.preventDefault();
          if (!event.repeat) void startPrint();
          return;
        }
        if (!event.shiftKey && k === "f") {
          event.preventDefault();
          find.show();
          return;
        }
        if (!event.shiftKey && k === "s") {
          event.preventDefault();
          if (annot.dirty) void annot.saveAnnotatedPdf();
          else download.current?.click();
          return;
        }
        if (k === "z" && !inInput) {
          event.preventDefault();
          if (event.shiftKey) annot.redo();
          else annot.undo();
          return;
        }
        if (k === "y" && !event.shiftKey && !inInput) {
          event.preventDefault();
          annot.redo();
          return;
        }
      }

      if (event.key === "Escape") {
        if (printBusy) { event.preventDefault(); cancelPrint(); return; }
        if (find.open) { event.preventDefault(); find.close(); return; }
        if (gridOpen) { event.preventDefault(); setGridOpen(false); return; }
        if (annot.pendingSelection) {
          event.preventDefault();
          annot.setPendingSelection(undefined);
          window.getSelection()?.removeAllRanges();
          return;
        }
        if (annot.selected) { event.preventDefault(); annot.setSelected(undefined); return; }
        if (annot.tool !== "select") { event.preventDefault(); annot.setTool("select"); return; }
        if (annot.toolbarOpen) { event.preventDefault(); annot.toggleToolbar(); return; }
      }

      if (inInput || event.repeat || mod || event.altKey || event.shiftKey) return;

      if ((event.key === "Delete" || event.key === "Backspace") && annot.selected) {
        event.preventDefault();
        annot.removeByIds(annot.selected.page, [annot.selected.id]);
        return;
      }

      if (k === "s") { event.preventDefault(); togglePages(); }
      else if (k === "a") { event.preventDefault(); annot.toggleToolbar(); }
      else if (k === "g") { event.preventDefault(); toggleGrid(); }
      else if (k === "r") { event.preventDefault(); rotateCw(); }
      else if (k === "p") { event.preventDefault(); annot.activateToolAndBar("pen"); }
      else if (k === "e") { event.preventDefault(); annot.activateToolAndBar("eraser"); }
      else if (k === "h") {
        event.preventDefault();
        if (annot.pendingSelection) {
          annot.applyPendingMarkup("Highlight", annot.highlightColor, uprightSizeOf(annot.pendingSelection.page));
        } else {
          annot.activateToolAndBar("highlighter");
        }
      } else if (k === "u" && annot.pendingSelection) {
        event.preventDefault();
        annot.applyPendingMarkup("Underline", PEN_COLORS[2].rgb, uprightSizeOf(annot.pendingSelection.page));
      } else if (k === "x" && annot.pendingSelection) {
        event.preventDefault();
        annot.applyPendingMarkup("StrikeOut", PEN_COLORS[2].rgb, uprightSizeOf(annot.pendingSelection.page));
      } else if (k === "v" && (annot.toolbarOpen || annot.tool !== "select")) {
        event.preventDefault();
        annot.setTool("select");
      } else if ((event.key === "[" || event.key === "]") && annot.toolbarOpen) {
        const delta = event.key === "]" ? 1 : -1;
        if (annot.tool === "pen") {
          const idx = Math.max(0, PEN_WIDTHS.findIndex((w) => Math.abs(w.pt - annot.penWidthPt) < 0.1));
          annot.setPenWidthPt(PEN_WIDTHS[Math.max(0, Math.min(PEN_WIDTHS.length - 1, idx + delta))].pt);
        } else if (annot.tool === "highlighter") {
          const idx = Math.max(0, HIGHLIGHTER_WIDTHS.findIndex((w) => Math.abs(w.pt - annot.highlighterWidthPt) < 0.1));
          annot.setHighlighterWidthPt(HIGHLIGHTER_WIDTHS[Math.max(0, Math.min(HIGHLIGHTER_WIDTHS.length - 1, idx + delta))].pt);
        }
      } else if (k === "c" && annot.toolbarOpen) {
        if (annot.tool === "pen") {
          const idx = Math.max(0, PEN_COLORS.findIndex((c) => colorsEqual(c.rgb, annot.penColor)));
          annot.setPenColor(PEN_COLORS[(idx + 1) % PEN_COLORS.length].rgb);
        } else if (annot.tool === "highlighter" || annot.tool === "select") {
          const idx = Math.max(0, HIGHLIGHT_COLORS.findIndex((c) => colorsEqual(c.rgb, annot.highlightColor)));
          annot.setHighlightColor(HIGHLIGHT_COLORS[(idx + 1) % HIGHLIGHT_COLORS.length].rgb);
        }
      }
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [
    togglePages,
    toggleGrid,
    gridOpen,
    rotateCw,
    startPrint,
    cancelPrint,
    printBusy,
    find,
    annot,
    uprightSizeOf,
  ]);

  const scrollRaf = useRef(0);
  useEffect(() => () => cancelAnimationFrame(scrollRaf.current), []);
  function trackScroll() {
    if (scrollRaf.current) return;
    scrollRaf.current = requestAnimationFrame(() => {
      scrollRaf.current = 0;
      const el = scroll.current;
      if (!el || gridOpen) return;
      let low = 1, high = count;
      while (low < high) {
        const mid = Math.ceil((low + high) / 2);
        const node = pageEl(mid);
        if (node && node.offsetTop <= el.scrollTop + 17) low = mid;
        else high = mid - 1;
      }
      const node = pageEl(low);
      if (node) {
        anchor.current = { n: low, fraction: (el.scrollTop + 16 - node.offsetTop) / heights[low - 1] };
      }
      setCurrent(el.scrollTop + el.clientHeight >= el.scrollHeight - 1 && el.scrollTop > 0 ? count : low);
    });
  }

  const annotatedPagesSet = useMemo(() => {
    void annotVersion;
    return getAnnotatedPages();
  }, [annotVersion, getAnnotatedPages]);
  const zoomLabel = zoom === "width" ? "Fit width" : zoom === "page" ? "Fit page" : Math.round(scale * 100) + "%";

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
          <button className="icon" aria-label="Find" aria-keyshortcuts="Control+F Meta+F"
            title={`Find (${findShortcut})`} aria-pressed={find.open}
            onClick={() => (find.open ? find.close() : find.setOpen(true))}>
            <Search size={16} />
          </button>
          <button className="icon" aria-label="Annotate" aria-keyshortcuts="A"
            title="Annotate (A)" aria-pressed={annot.toolbarOpen}
            onClick={annot.toggleToolbar}>
            <PenLine size={16} />
          </button>
          <button className="icon" aria-label="Rotate" aria-keyshortcuts="R"
            title="Rotate clockwise (R)" onClick={rotateCw}>
            <RotateCw size={16} />
          </button>
          <button className="icon" aria-label="Grid view" aria-keyshortcuts="G"
            title="Page grid (G)" aria-pressed={gridOpen} onClick={toggleGrid}>
            <LayoutGrid size={16} />
          </button>
          <span className="reader-sep" aria-hidden="true" />
          <button className="icon" aria-label="Zoom out" title="Zoom out" disabled={scale <= 0.25}
            onClick={() => setZoom(Math.max(0.25, scale - 0.25))}><Minus size={16} /></button>
          <button className="quiet pdf-zoom-reset" aria-label="Fit width" title="Toggle fit width / fit page"
            onClick={cycleFit}>
            {zoomLabel}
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
          {annot.dirty ? (
            <button
              type="button"
              className="icon reader-save-btn has-changes"
              aria-label="Save annotated PDF"
              title={`Save annotated PDF (${saveShortcut})`}
              disabled={annot.saving}
              onClick={() => void annot.saveAnnotatedPdf()}
            >
              {annot.saving ? (
                <LoaderCircle className="spin" size={16} />
              ) : annot.savedNotice ? (
                <Check size={16} />
              ) : (
                <Save size={16} />
              )}
              <span className="reader-dirty-dot" aria-hidden="true" />
            </button>
          ) : null}
          <a
            ref={download}
            download={file.name}
            title="Download original PDF"
            aria-label="Download original PDF"
            style={annot.dirty ? { display: "none" } : undefined}
          >
            <Download size={16} />
          </a>
        </div>
      </div>

      <div className={pages && !gridOpen ? "pdf-body has-thumbs" : "pdf-body"}>
        {pages && !gridOpen && <div className="pdf-thumbs-backdrop" onClick={() => setPages(false)} />}
        {!gridOpen && (
          <div className="reader-rail" inert={!pages}>
            <PdfThumbs
              previews={previews}
              setVisible={setRail}
              count={count}
              current={current}
              ratio={ratio}
              metrics={metrics}
              edits={[]}
              showUnbakedEdits={false}
              onSelect={jump}
            />
          </div>
        )}

        {find.open && (
          <FindBar
            query={find.query}
            onQueryChange={find.setQuery}
            totalMatches={find.matches.length}
            activeIndex={find.activeIndex}
            searching={find.searching}
            onPrev={find.prev}
            onNext={find.next}
            onClose={find.close}
          />
        )}

        {annot.toolbarOpen && !gridOpen && (
          <AnnotToolbar
            dock={annot.barDock}
            onDockChange={annot.setBarDock}
            tool={annot.tool}
            onToolChange={annot.setTool}
            highlightColor={annot.highlightColor}
            onHighlightColorChange={annot.setHighlightColor}
            penColor={annot.penColor}
            onPenColorChange={annot.setPenColor}
            penWidthPt={annot.penWidthPt}
            onPenWidthChange={annot.setPenWidthPt}
            highlighterWidthPt={annot.highlighterWidthPt}
            onHighlighterWidthChange={annot.setHighlighterWidthPt}
            canUndo={annot.canUndo}
            canRedo={annot.canRedo}
            onUndo={annot.undo}
            onRedo={annot.redo}
            onClose={annot.toggleToolbar}
          />
        )}

        {annot.pendingSelection && !gridOpen && (
          <SelectionPicker
            highlightColor={annot.highlightColor}
            onMarkup={(kind, color) => {
              const c = kind === "Highlight" ? color : PEN_COLORS[2].rgb;
              annot.applyPendingMarkup(kind, c, uprightSizeOf(annot.pendingSelection!.page));
            }}
            onDismiss={() => {
              annot.setPendingSelection(undefined);
              window.getSelection()?.removeAllRanges();
            }}
          />
        )}

        {annot.selectedAnnot && !annot.pendingSelection && !gridOpen && annot.selected && (
          <SelectedAnnotBar
            annot={annot.selectedAnnot}
            onRecolor={(c) => annot.updateAnnotation(annot.selected!.page, annot.selected!.id, c)}
            onChangeKind={(mk) => annot.updateAnnotation(annot.selected!.page, annot.selected!.id, annot.selectedAnnot!.color, mk)}
            onDelete={() => annot.removeByIds(annot.selected!.page, [annot.selected!.id])}
            onClose={() => annot.setSelected(undefined)}
          />
        )}

        {gridOpen ? (
          <GridView
            count={count}
            current={current}
            ratio={ratio}
            rotation={rotation}
            metrics={metrics}
            previews={previews}
            annotatedPages={annotatedPagesSet}
            onSelect={jump}
            onClose={() => setGridOpen(false)}
            setRail={setRail}
          />
        ) : (
          <div className="pdf-scroll" ref={scroll} tabIndex={-1} aria-label="PDF pages" onScroll={trackScroll}
            onKeyDown={(event) => {
              if (event.key === "Tab" && !event.shiftKey && event.target === event.currentTarget) {
                event.preventDefault();
                toolbar.current?.focus();
              }
            }}>
            <div className="pdf-stack" style={{ width }}>
              {heights.map((height, i) => {
                const pageNum = i + 1;
                const pageAnnots = annot.getPageAnnotations(pageNum);
                const baseModified = annot.isPageBaseModified(pageNum);
                const pageFindHits = find.hitsByPage.get(pageNum);
                const uprightPt = uprightSizeOf(pageNum);
                return (
                  <div className="pdf-page" key={i} data-page={pageNum} aria-label={"Page " + pageNum} style={{ height }}>
                    {rotation === 0 && !baseModified && i > 0 && previews[pageNum] && (
                      <img className="reader-preview" src={previews[pageNum]} alt="" draggable={false} />
                    )}
                    {size.w > 0 && (pageNum === current || (!hidden && (visible.has(pageNum) || i === current))) && (
                      <ReaderPage
                        pdf={pdf}
                        number={pageNum}
                        width={width}
                        rasterWidth={rasterWidth}
                        rotation={rotation}
                        annotationMode={baseModified ? AnnotationMode.DISABLE : undefined}
                        mode="Read"
                        hideOverlays
                        onMeasure={measure}
                        {...readOnly}
                        overlay={
                          <>
                            <FindHits hits={pageFindHits} active={find.activeIndex} rotation={rotation} />
                            <AnnotLayer
                              pageNumber={pageNum}
                              width={width}
                              height={height}
                              uprightPagePt={uprightPt}
                              rotation={rotation}
                              tool={annot.tool}
                              annotations={pageAnnots}
                              baseModified={baseModified}
                              selectedId={annot.selected?.page === pageNum ? annot.selected.id : undefined}
                              highlightColor={annot.highlightColor}
                              penColor={annot.penColor}
                              penWidthPt={annot.penWidthPt}
                              highlighterWidthPt={annot.highlighterWidthPt}
                              textRects={find.getPageTextRects(pageNum)}
                              version={annot.version}
                              onAddInk={(highlighter, color, opacity, widthPt, strokes) => {
                                annot.addAnnotation(
                                  pageNum,
                                  color,
                                  opacity,
                                  { type: "ink", highlighter, widthPt, strokes },
                                  uprightPt,
                                );
                              }}
                              onAddHighlightRects={(color, rects) => {
                                annot.addAnnotation(
                                  pageNum,
                                  color,
                                  HIGHLIGHT_OPACITY,
                                  { type: "markup", kind: "Highlight", rects },
                                  uprightPt,
                                );
                              }}
                              onEraseIds={(ids) => annot.removeByIds(pageNum, ids)}
                              onSelect={(id) => annot.setSelected(id !== undefined ? { page: pageNum, id } : undefined)}
                            />
                          </>
                        }
                      />
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        )}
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
      {annot.saveError && (
        <div className="reader-print-status error" role="alert">
          <span>{annot.saveError}</span>
          <button onClick={annot.dismissSaveError}>Dismiss</button>
        </div>
      )}
      <PrintPages pageCss={pageCss} pages={printPages} containerRef={printRef} />
      <div className="reader-print-fallback" aria-hidden="true">
        Use the Print button or press {printShortcut} to print all pages.
      </div>
    </main>
  );
}
