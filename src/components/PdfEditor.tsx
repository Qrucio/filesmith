import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  BookOpen,
  Camera,
  Check,
  ChevronLeft,
  ChevronRight,
  Eye,
  FileWarning,
  FormInput,
  LoaderCircle,
  Maximize,
  Maximize2,
  Minimize2,
  Minus,
  PanelLeft,
  Plus,
  Redo2,
  SquareDashed,
  TextCursorInput,
  Trash2,
  Type,
  Undo2,
  X,
} from "lucide-react";
import type { PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import type { Doc } from "../lib/types";
import { copyPng } from "../lib/export";
import { renderPagePng, type PdfEdit } from "../lib/pdf-edits";
import { withPdf } from "../lib/pdf";
import { haptic } from "../lib/haptics";
import { useSheetDrag } from "../lib/sheetDrag";
import { PdfPage, type ActiveText, type Draft, type Mode, type PageMetrics, type TextEdit } from "./PdfPage";
import { PdfThumbs } from "./PdfThumbs";
import "../styles/pdf-editor.css";

interface Props {
  doc: Doc;
  edits: PdfEdit[];
  onEdit: (edits: PdfEdit[]) => void;
  viewerOnly: boolean;
  onViewerOnlyChange: (viewerOnly: boolean) => void;
  onNotice?: (next: { text: string; error?: boolean }) => void;
}

const tools = [
  ["Read", BookOpen],
  ["Edit text", TextCursorInput],
  ["Add text", Type],
  ["Fill forms", FormInput],
  ["Redact", SquareDashed],
] as const;
const hints = {
  "Edit text": "Select a highlighted line to change it. Use Redact to remove sensitive information.",
  "Add text": "Click anywhere to type inline. Drag any note to move it, or click to edit.",
  "Fill forms": "Type in the highlighted fields. For printed forms, use Add text.",
  Redact:
    "Drag across sensitive content. Redaction permanently flattens redacted pages to images and removes their text, links and forms.",
};

function measureTextBox(text: string, size: number, pageWidth: number, pageHeight: number) {
  const ctx = document.createElement("canvas").getContext("2d")!;
  ctx.font = `${size}px Arial, sans-serif`;
  const lines = (text || " ").split(/\r\n?|\n/);
  const maxLine = Math.max(size * 0.6, ...lines.map((line) => ctx.measureText(line).width));
  return {
    w: Math.min(1, maxLine / pageWidth + 0.004),
    h: Math.min(1, (size * 1.2 * lines.length) / pageHeight),
  };
}

function TextDialog({
  draft,
  apply,
  remove,
  close,
}: {
  draft: Draft;
  apply: (edit: TextEdit) => void;
  remove: () => void;
  close: () => void;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const sheetDrag = useSheetDrag(dialog);
  const [text, setText] = useState(draft.edit.text);
  const [size, setSize] = useState(String(draft.edit.size));
  const [color, setColor] = useState(draft.edit.color);
  const [error, setError] = useState("");
  const replace = draft.edit.type === "replace";
  useEffect(() => {
    dialog.current?.showModal();
    dialog.current?.querySelector("textarea")?.select();
  }, []);
  function submit() {
    const pt = Number(size);
    if (!Number.isFinite(pt) || pt <= 0 || pt > Math.max(draft.width, draft.height)) {
      setError("Enter a valid font size.");
      return;
    }
    const ctx = document.createElement("canvas").getContext("2d")!;
    ctx.font = pt + "px Arial, sans-serif";
    const lines = text.split("\n");
    const w = Math.max(...lines.map((line) => ctx.measureText(line).width)) / draft.width;
    const h = (pt * 1.2 * lines.length) / draft.height;
    if (w + draft.edit.x > 1.001 || h + draft.edit.y > 1.001) {
      setError("This text extends past the page. Reduce the size or insert a line break.");
      return;
    }
    apply({
      ...draft.edit,
      text,
      size: pt,
      color,
      ...(replace ? {} : { w: Math.min(1 - draft.edit.x, w + 0.003), h }),
    });
  }
  return (
    <dialog
      ref={dialog}
      className="pdf-dialog"
      aria-labelledby="pdf-dialog-title"
      onClose={close}
      {...sheetDrag}
      onClick={(e) => {
        if (e.target === dialog.current) close();
      }}
    >
      <div className="sheet-handle" aria-hidden="true" />
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <div className="line">
          <h2 id="pdf-dialog-title">
            {replace ? "Edit text" : draft.index === undefined ? "Add text" : "Edit added text"}
          </h2>
          <button type="button" className="icon" onClick={close} aria-label="Cancel text edit">
            <X />
          </button>
        </div>
        <textarea
          aria-label="Text"
          rows={3}
          value={text}
          placeholder="Enter text"
          maxLength={5000}
          onChange={(e) => {
            setText(e.target.value);
            setError("");
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              submit();
            }
          }}
        />
        <div className="line">
          <label>
            Font size
            <input
              type="number"
              aria-label="Font size"
              value={size}
              step="any"
              min="0.1"
              onChange={(e) => setSize(e.currentTarget.value)}
            />
            pt
          </label>
          <label>
            Color
            <input
              type="color"
              aria-label="Text color"
              value={color}
              onChange={(e) => setColor(e.currentTarget.value)}
            />
          </label>
        </div>
        {replace && (
          <p>
            The original page becomes a background image. Your changes use a standard font. Use Redact for
            sensitive content.
          </p>
        )}
        {error && (
          <p className="bad" role="alert">
            {error}
          </p>
        )}
        <div className="line">
          {draft.index !== undefined ? (
            <button className="quiet" type="button" onClick={remove}>
              <Trash2 />
              {replace ? "Restore original" : "Remove"}
            </button>
          ) : (
            <button className="quiet" type="button" onClick={close}>
              Cancel
            </button>
          )}
          <button className="primary" type="submit" disabled={!replace && !text.trim()}>
            Apply
          </button>
        </div>
      </form>
    </dialog>
  );
}

function PageNumber({ current, count, jump }: { current: number; count: number; jump: (n: number) => void }) {
  const [input, setInput] = useState<string>();
  return (
    <div className="pdf-paging">
      <button
        className="icon"
        aria-label="Previous page"
        disabled={current === 1}
        onClick={() => {
          haptic.tap();
          jump(current - 1);
        }}
      >
        <ChevronLeft />
      </button>
      {input === undefined ? (
        <button
          className="quiet"
          title="Go to page"
          onClick={() => {
            haptic.tap();
            setInput(String(current));
          }}
        >
          Page {current} of {count}
        </button>
      ) : (
        <input
          aria-label="Go to page"
          autoFocus
          inputMode="numeric"
          value={input}
          onFocus={(e) => e.target.select()}
          onChange={(e) => setInput(e.target.value)}
          onBlur={() => setInput(undefined)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setInput(undefined);
            if (e.key === "Enter") {
              e.preventDefault();
              if (Number.isInteger(Number(input)) && input) jump(Math.max(1, Math.min(count, Number(input))));
              setInput(undefined);
            }
          }}
        />
      )}
      <button
        className="icon"
        aria-label="Next page"
        disabled={current === count}
        onClick={() => {
          haptic.tap();
          jump(current + 1);
        }}
      >
        <ChevronRight />
      </button>
    </div>
  );
}

export default function PdfEditor(props: Props) {
  const { doc } = props;
  if (!doc.info?.pages)
    return (
      <section className="stage" aria-label="PDF preview">
        {doc.error ? <FileWarning size={40} /> : <LoaderCircle className="spin" />}
      </section>
    );
  return <DocumentView {...props} count={doc.info.pages} ratio={doc.info.height / doc.info.width} />;
}

function usePdfSlot(blob?: Blob) {
  const [opened, setOpened] = useState<{ blob: Blob; pdf?: PDFDocumentProxy }>();
  useEffect(() => {
    if (!blob) return;
    const controller = new AbortController();
    const { signal } = controller;
    withPdf(
      blob,
      signal,
      async (pdf) => {
        setOpened({ blob, pdf });
        await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }));
      },
      "preview",
    ).catch(() => {
      if (!signal.aborted) setOpened({ blob });
    });
    return () => {
      // Returning to the same blob must not reuse a destroyed PDF.js worker.
      controller.abort();
      setOpened(undefined);
    };
  }, [blob]);
  return opened?.blob === blob ? opened : undefined;
}

function resolveInlineTextEdit(currentText: ActiveText, metrics: Record<number, PageMetrics>): TextEdit {
  const pageMetrics = metrics[currentText.page];
  const viewW = pageMetrics?.width ?? 612;
  const viewH = pageMetrics?.height ?? 792;
  const pt = Number.isFinite(currentText.size) && currentText.size > 0 ? currentText.size : 12;
  const measured = measureTextBox(currentText.text, pt, viewW, viewH);
  const x = Math.max(0, Math.min(currentText.x, 0.98));
  const y = Math.max(0, Math.min(currentText.y, 0.98));
  return {
    type: "text",
    page: currentText.page,
    x,
    y,
    w: Math.min(1 - x, measured.w),
    h: Math.min(1 - y, measured.h),
    text: currentText.text,
    size: pt,
    color: /^#[\da-f]{6}$/i.test(currentText.color) ? currentText.color : "#111111",
  };
}

function DocumentView({
  doc,
  count,
  ratio,
  edits,
  onEdit,
  viewerOnly,
  onViewerOnlyChange,
  onNotice,
}: Props & { count: number; ratio: number }) {
  const [mode, setMode] = useState<Mode>("Read");
  const [showOriginal, setShowOriginal] = useState(false);
  const [showPages, setShowPages] = useState(() => count > 1 && matchMedia("(min-width: 761px)").matches);
  const [draft, setDraft] = useState<Draft>();
  const [activeText, setActiveText] = useState<ActiveText>();
  const [zoom, setZoom] = useState(1);
  const [area, setArea] = useState(0);
  const [current, setCurrent] = useState(1);
  const [visible, setVisible] = useState(() => new Set([1]));
  const [metrics, setMetrics] = useState<Record<number, PageMetrics>>({});
  const [lastOutput, setLastOutput] = useState<Blob>();
  const [past, setPast] = useState<PdfEdit[][]>([]);
  const [future, setFuture] = useState<PdfEdit[][]>([]);
  const [capturing, setCapturing] = useState(false);
  const [copiedPage, setCopiedPage] = useState<number>();
  const copyTimer = useRef<number>(0);
  useEffect(() => () => window.clearTimeout(copyTimer.current), []);
  const scroll = useRef<HTMLDivElement>(null);
  const stack = useRef<HTMLDivElement>(null);
  const currentRef = useRef(current);
  useEffect(() => {
    currentRef.current = current;
  }, [current]);
  const lastArea = useRef(0);
  const lastField = useRef<{ name: string; time: number } | undefined>(undefined);
  const outputBlob = doc.result?.blob && doc.result.blob !== doc.file ? doc.result.blob : undefined;
  if ((edits.length > 0 || doc.result?.original) && lastOutput) setLastOutput(undefined);
  else if (edits.length === 0 && outputBlob && lastOutput !== outputBlob) setLastOutput(outputBlob);

  const hasOutput = !!outputBlob || !!lastOutput || edits.length > 0;
  const effectiveMode: Mode = viewerOnly ? "Read" : mode;
  const viewingOriginal = !viewerOnly && showOriginal && hasOutput;
  const isRead = effectiveMode === "Read";
  const bakedBlob = isRead && !viewingOriginal ? (outputBlob ?? (edits.length === 0 ? lastOutput : undefined)) : undefined;
  const activeBlob = viewingOriginal ? doc.file : (bakedBlob ?? doc.file);
  const isBakedOutput = !!bakedBlob;
  const source = usePdfSlot(activeBlob);
  const available = Math.max(1, area - (area < 500 ? 24 : 56));
  const width = Math.max(1, Math.round(available * zoom));
  const restricted = !!doc.info?.pdfRestriction;
  const hasRedactions = edits.some((e) => e.type === "redact");
  const notice = viewingOriginal
    ? hasRedactions
      ? "Showing the original unredacted PDF."
      : "Showing the original PDF."
    : effectiveMode !== "Read"
      ? hints[effectiveMode]
      : hasRedactions
        ? "Redacted pages are image-only; underlying text, links and forms on those pages are removed."
        : "";

  function save(next: PdfEdit[], field?: string) {
    const last = lastField.current;
    const now = performance.now();
    if (!field || field !== last?.name || now - last.time > 1200)
      setPast((list) => [...list.slice(-49), edits]);
    lastField.current = field ? { name: field, time: now } : undefined;
    setFuture([]);
    onEdit(next);
  }
  function commit(edit: PdfEdit, index?: number) {
    const next = edits.slice();
    next[index ?? next.length] = edit;
    if (edit.type === "redact") haptic.snap();
    save(next, edit.type === "field" ? edit.name : undefined);
  }
  function finishInline(currentText = activeText) {
    if (!currentText) return;
    setActiveText(undefined);
    if (!currentText.text.trim()) {
      if (currentText.index !== undefined) {
        save(edits.filter((_, i) => i !== currentText.index));
      }
      return;
    }
    commit(resolveInlineTextEdit(currentText, metrics), currentText.index);
  }
  function removeInline() {
    if (!activeText) return;
    const index = activeText.index;
    setActiveText(undefined);
    if (index !== undefined) save(edits.filter((_, i) => i !== index));
  }
  function switchMode(next: Mode) {
    finishInline();
    setShowOriginal(false);
    setMode(next);
  }
  function toggleOriginal() {
    finishInline();
    setDraft(undefined);
    if (!viewingOriginal) setMode("Read");
    setShowOriginal(!viewingOriginal);
  }
  function enterViewerOnly() {
    haptic.tap();
    finishInline();
    setDraft(undefined);
    setShowOriginal(false);
    setMode("Read");
    onViewerOnlyChange(true);
  }
  function exitViewerOnly() {
    haptic.tap();
    onViewerOnlyChange(false);
  }
  async function capturePage() {
    const pdf = source?.pdf;
    if (!pdf || capturing) return;
    const targetPage = current;
    let snapshotEdits = edits;
    if (activeText?.page === targetPage) {
      if (activeText.text.trim()) {
        snapshotEdits = edits.slice();
        snapshotEdits[activeText.index ?? snapshotEdits.length] = resolveInlineTextEdit(activeText, metrics);
      } else if (activeText.index !== undefined) {
        snapshotEdits = edits.filter((_, i) => i !== activeText.index);
      }
    }
    const hideOverlays = isBakedOutput || viewingOriginal;
    setCapturing(true);
    try {
      await copyPng(() =>
        renderPagePng(pdf, targetPage, {
          width,
          edits: snapshotEdits,
          hideOverlays,
        }),
      );
      haptic.success();
      setCopiedPage(targetPage);
      window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopiedPage(undefined), 1300);
      onNotice?.({ text: `Page ${targetPage} copied to clipboard` });
    } catch {
      haptic.warning();
      onNotice?.({
        text: "Couldn't access the clipboard. Allow clipboard access and try again.",
        error: true,
      });
    } finally {
      setCapturing(false);
    }
  }
  function undo() {
    if (activeText) {
      const hadUnsavedNew = activeText.index === undefined && activeText.text.trim().length > 0;
      setActiveText(undefined);
      if (hadUnsavedNew) return;
    }
    if (!past.length && !edits.length) return;
    haptic.tap();
    lastField.current = undefined;
    setFuture((list) => [edits, ...list]);
    onEdit(past.at(-1) ?? edits.slice(0, -1));
    setPast((list) => list.slice(0, -1));
  }
  function redo() {
    setActiveText(undefined);
    if (!future.length) return;
    haptic.tap();
    lastField.current = undefined;
    setPast((list) => [...list, edits]);
    onEdit(future[0]);
    setFuture((list) => list.slice(1));
  }
  useEffect(() => {
    if (!activeText) return;
    const onPointerDown = (e: globalThis.PointerEvent) => {
      const target = e.target;
      if (!(target instanceof Element)) return;
      if (target.closest(".pdf-inline-box, .pdf-insert, .pdf-written")) return;
      finishInline();
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    return () => document.removeEventListener("pointerdown", onPointerDown, true);
  });
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (
        viewerOnly ||
        e.defaultPrevented ||
        document.querySelector("dialog[open]") ||
        (e.target instanceof HTMLElement && e.target.closest("input, textarea, select"))
      )
        return;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        if (e.shiftKey) redo();
        else undo();
      }
      if (e.key === "Escape") {
        if (activeText) {
          e.preventDefault();
          finishInline();
        } else if (mode !== "Read") {
          e.preventDefault();
          setMode("Read");
        }
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  });

  const onMeasure = useCallback((n: number, value: PageMetrics) => {
    setMetrics((old) =>
      old[n]?.ratio === value.ratio && old[n]?.width === value.width && old[n]?.height === value.height
        ? old
        : { ...old, [n]: value },
    );
  }, []);
  useLayoutEffect(() => {
    const el = scroll.current!;
    const resize = new ResizeObserver(() => {
      const nextArea = el.clientWidth;
      if (nextArea === lastArea.current) return;
      if (lastArea.current > 0 && nextArea > 0 && !beforeZoom.current) {
        const page = pageAt(currentRef.current);
        if (page) {
          beforeZoom.current = {
            page: currentRef.current,
            fraction: Math.max(0, (el.scrollTop + 16 - page.offsetTop) / Math.max(1, page.clientHeight)),
          };
        }
      }
      lastArea.current = nextArea;
      setArea(nextArea);
    });
    lastArea.current = el.clientWidth;
    setArea(el.clientWidth);
    resize.observe(el);
    // Keep page placeholders for natural scroll height, with canvases only
    // around the viewport. This also releases the decoded images on scroll.
    const observer = new IntersectionObserver(
      (entries) => {
        setVisible((old) => {
          const updated = new Set(old);
          for (const entry of entries) {
            const n = Number((entry.target as HTMLElement).dataset.page);
            if (entry.isIntersecting) updated.add(n);
            else updated.delete(n);
          }
          return updated;
        });
      },
      { root: el, rootMargin: "360px 0px" },
    );
    for (const el of stack.current!.children) observer.observe(el);
    return () => {
      observer.disconnect();
      resize.disconnect();
    };
  }, [count]);

  function pageAt(n: number) {
    return stack.current!.children[n - 1] as HTMLElement;
  }
  function jump(n: number) {
    const el = scroll.current!;
    el.scrollTop = pageAt(n).offsetTop - 16;
    setCurrent(n);
  }
  function locate() {
    const el = scroll.current!;
    const target = el.scrollTop + el.clientHeight * 0.32;
    let low = 1,
      high = count;
    while (low < high) {
      const mid = Math.ceil((low + high) / 2);
      if (pageAt(mid).offsetTop <= target) low = mid;
      else high = mid - 1;
    }
    if (el.scrollHeight - el.scrollTop - el.clientHeight < 2 && el.scrollTop > 0) low = count;
    setCurrent(low);
  }
  const beforeZoom = useRef<{ page: number; fraction: number } | undefined>(undefined);
  function magnify(value: number, alignTop = false) {
    const page = pageAt(current);
    if (value === zoom) {
      if (alignTop) jump(current);
      return;
    }
    beforeZoom.current = {
      page: current,
      fraction: alignTop ? 0 : (scroll.current!.scrollTop + 16 - page.offsetTop) / page.clientHeight,
    };
    setZoom(value);
  }
  useLayoutEffect(() => {
    const previous = beforeZoom.current;
    if (!previous) return;
    const el = scroll.current!;
    const page = pageAt(previous.page);
    if (page) {
      el.scrollTop = page.offsetTop - 16 + previous.fraction * page.clientHeight;
      el.scrollLeft = (el.scrollWidth - el.clientWidth) / 2;
    }
    beforeZoom.current = undefined;
  }, [zoom, width]);

  const zoomControls = (
    <div className="pdf-zoom">
      <button
        className="icon fit-page"
        aria-label="Fit page"
        title="Fit page"
        onClick={() => {
          haptic.tap();
          const height = scroll.current!.clientHeight - 32;
          magnify(Math.max(0.1, Math.min(1, height / (available * (metrics[current]?.ratio ?? ratio)))), true);
        }}
      >
        <Maximize />
      </button>
      <button
        className="icon"
        aria-label="Zoom out"
        disabled={zoom <= 0.25}
        onClick={() => {
          haptic.tap();
          magnify(Math.max(0.25, (Math.ceil(zoom * 4) - 1) / 4));
        }}
      >
        <Minus />
      </button>
      <button
        className="quiet"
        aria-label="Fit width"
        title="Fit width"
        onClick={() => {
          haptic.tap();
          magnify(1);
        }}
      >
        {zoom === 1 ? "Fit width" : Math.round(zoom * 100) + "%"}
      </button>
      <button
        className="icon"
        aria-label="Zoom in"
        disabled={zoom >= 3}
        onClick={() => {
          haptic.tap();
          magnify((Math.floor(zoom * 4) + 1) / 4);
        }}
      >
        <Plus />
      </button>
    </div>
  );

  return (
    <section className={viewerOnly ? "pdf-editor viewer-only" : "pdf-editor"} aria-label="PDF editor">
      {!viewerOnly && (
        <>
          <div className="pdf-toolbar">
            <div className="pdf-tools" role="group" aria-label="PDF tools">
              {tools.map(([name, Icon]) => (
                <button
                  key={name}
                  aria-label={name}
                  title={name}
                  aria-pressed={!viewingOriginal && effectiveMode === name}
                  disabled={restricted && name !== "Read"}
                  onClick={() => {
                    if (mode !== name || viewingOriginal) haptic.tap();
                    switchMode(name);
                  }}
                >
                  <Icon size={16} />
                  <span>
                    {name.split(" ")[0]}
                    {name.includes(" ") && <span className="pdf-label-detail"> {name.split(" ")[1]}</span>}
                  </span>
                </button>
              ))}
            </div>
            <div className="pdf-actions">
              <button
                className="icon"
                title="Undo"
                aria-label="Undo"
                disabled={
                  !edits.length && !past.length && !(activeText?.index === undefined && activeText?.text.trim())
                }
                onClick={undo}
              >
                <Undo2 />
              </button>
              <button className="icon" title="Redo" aria-label="Redo" disabled={!future.length} onClick={redo}>
                <Redo2 />
              </button>
              <button
                className="quiet pdf-show-original"
                aria-label="Show original"
                title="Show original PDF without edits or compression"
                aria-pressed={viewingOriginal}
                disabled={!viewingOriginal && !hasOutput}
                onClick={() => {
                  haptic.tap();
                  toggleOriginal();
                }}
              >
                <Eye size={16} />
                <span>Show original</span>
              </button>
            </div>
          </div>
          <p className={effectiveMode === "Redact" || hasRedactions ? "pdf-hint sensitive" : "pdf-hint"}>{notice}</p>
        </>
      )}
      <div className={showPages ? "pdf-body has-thumbs" : "pdf-body"}>
        {showPages && (
          <>
            <div className="pdf-thumbs-backdrop" aria-hidden="true" onClick={() => setShowPages(false)} />
            <PdfThumbs
              pdf={source?.pdf}
              count={count}
              current={current}
              ratio={ratio}
              metrics={metrics}
              edits={edits}
              showUnbakedEdits={!isBakedOutput && !viewingOriginal}
              onSelect={jump}
              onMeasure={onMeasure}
            />
          </>
        )}
        <div
          className="pdf-scroll"
          ref={scroll}
          onScroll={locate}
          tabIndex={0}
          aria-label="PDF pages"
          onKeyDown={(e) => {
            if (e.target !== e.currentTarget) return;
            if (e.key === " ") {
              e.preventDefault();
              e.currentTarget.scrollBy({ top: e.currentTarget.clientHeight * (e.shiftKey ? -0.9 : 0.9) });
            }
            if (e.key === "ArrowDown" || e.key === "ArrowUp") {
              e.preventDefault();
              e.currentTarget.scrollBy({ top: e.key === "ArrowUp" ? 48 * -1 : 48 });
            }
          }}
        >
          <div className="pdf-stack" ref={stack} style={{ width }}>
            {Array.from({ length: count }, (_, i) => {
              const n = i + 1;
              return (
                <div
                  className="pdf-page"
                  key={n}
                  data-page={n}
                  aria-label={"Page " + n}
                  style={{ height: Math.max(1, Math.round(width * (metrics[n]?.ratio ?? ratio))) }}
                >
                  {(visible.has(n) || activeText?.page === n) &&
                    area > 0 &&
                    (source?.pdf ? (
                      <PdfPage
                        key={n}
                        pdf={source.pdf}
                        number={n}
                        width={width}
                        mode={viewingOriginal ? "Read" : effectiveMode}
                        hideOverlays={isBakedOutput || viewingOriginal}
                        edits={edits}
                        activeText={viewerOnly ? undefined : activeText}
                        onStartInline={(next) => {
                          setShowOriginal(false);
                          setMode("Add text");
                          setActiveText(next);
                        }}
                        onChangeInline={setActiveText}
                        onCommitInline={() => finishInline()}
                        onRemoveInline={removeInline}
                        onMeasure={onMeasure}
                        commit={commit}
                        open={setDraft}
                      />
                    ) : source || doc.error ? (
                      <span className="pdf-page-message">Preview unavailable</span>
                    ) : (
                      <LoaderCircle className="spin" />
                    ))}
                </div>
              );
            })}
          </div>
        </div>
      </div>
      <div className={viewerOnly ? "pdf-footer viewer-only" : "pdf-footer"}>
        <div className="pdf-footer-left">
          <button
            className="icon pdf-pages-toggle"
            aria-label="Pages"
            title={showPages ? "Hide pages" : "Show pages"}
            aria-pressed={showPages}
            onClick={() => {
              haptic.tap();
              setShowPages((v) => !v);
            }}
          >
            <PanelLeft size={16} />
          </button>
          <PageNumber current={current} count={count} jump={jump} />
        </div>
        <div className="pdf-footer-right">
          {zoomControls}
          <button
            className="icon pdf-snapshot"
            aria-label="Capture page screenshot"
            title={copiedPage === current ? "Copied to clipboard" : "Capture page screenshot"}
            data-copied={copiedPage === current || undefined}
            disabled={!source?.pdf || capturing}
            onClick={() => void capturePage()}
          >
            {capturing ? (
              <LoaderCircle className="spin" size={16} />
            ) : copiedPage === current ? (
              <Check size={16} />
            ) : (
              <Camera size={16} />
            )}
          </button>
          <button
            className="quiet pdf-fullscreen-toggle"
            aria-label={viewerOnly ? "Exit fullscreen" : "Fullscreen"}
            title={viewerOnly ? "Exit fullscreen (Esc)" : "Fullscreen viewer"}
            onClick={viewerOnly ? exitViewerOnly : enterViewerOnly}
          >
            {viewerOnly ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
            <span>{viewerOnly ? "Exit fullscreen" : "Fullscreen"}</span>
          </button>
        </div>
      </div>
      {draft && !viewerOnly && (
        <TextDialog
          draft={draft}
          close={() => setDraft(undefined)}
          apply={(value) => {
            haptic.tap();
            commit(value, draft.index);
            setDraft(undefined);
          }}
          remove={() => {
            haptic.tap();
            save(edits.filter((_, i) => draft.index !== i));
            setDraft(undefined);
          }}
        />
      )}
    </section>
  );
}
