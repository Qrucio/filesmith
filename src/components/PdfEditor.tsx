import { createPortal } from "react-dom";
import type { PdfRect } from "../viewer/annot/types";
import { FindBar, FindHits } from "../viewer/FindBar";
import { useFindPdf } from "../viewer/useFindPdf";
import { usePrintPdf } from "../viewer/usePrintPdf";
import { PrintPages } from "../viewer/PrintPages";
import { PageNumber } from "./PageNumber";
import { memo, useCallback, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  BookOpen,
  Camera,
  Check,
  Download,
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
  Printer,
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
import { bytes } from "../lib/format";
import { paintPageEdits, renderPagePng, type PdfEdit } from "../lib/pdf-edits";
import { withPdf } from "../lib/open-pdf";
import { haptic } from "../lib/haptics";
import { useSheetDrag } from "../lib/sheetDrag";
import { PdfPage, type ActiveText, type Draft, type Mode, type PageMetrics, type TextEdit } from "./PdfPage";
import { usePagePreviews } from "./usePagePreviews";
import { PdfThumbs } from "./PdfThumbs";
import "../styles/pdf-editor.css";

interface Props {
  doc: Doc;
  edits: PdfEdit[];
  onEdit: (edits: PdfEdit[]) => void;
  viewerOnly: boolean;
  onViewerOnlyChange: (viewerOnly: boolean) => void;
  exportOpen: boolean;
  onExportOpenChange: (open: boolean) => void;
  exportPanel: ReactNode;
  onRemove: () => void;
  onNotice?: (next: { text: string; error?: boolean }) => void;
}

const MemoPdfPage = memo(PdfPage);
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
          <h2 id="pdf-dialog-title">Edit text</h2>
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
        <p>
          The original page becomes a background image. Your changes use a standard font. Use Redact for
          sensitive content.
        </p>
        {error && (
          <p className="bad" role="alert">
            {error}
          </p>
        )}
        <div className="line">
          {draft.index !== undefined ? (
            <button className="quiet" type="button" onClick={remove}>
              <Trash2 />
              Restore original
            </button>
          ) : (
            <button className="quiet" type="button" onClick={close}>
              Cancel
            </button>
          )}
          <button className="primary" type="submit">
            Apply
          </button>
        </div>
      </form>
    </dialog>
  );
}

export default function PdfEditor(props: Props) {
  const { doc, exportOpen, onExportOpenChange, exportPanel, onRemove } = props;
  // Open the selected document while inspection prepares its first thumbnail.
  const view = useDocumentSource(props);
  if (!doc.info?.pages) {
    if (!doc.error) {
      return (
        <section className="stage" aria-label="PDF preview">
          <LoaderCircle className="spin" />
        </section>
      );
    }
    return (
      <section className="pdf-editor" aria-label="PDF editor">
        <div className="pdf-body">
          <section className="stage pdf-error-stage" aria-label="PDF preview">
            <FileWarning size={40} />
            <p className="failure" role={exportOpen ? undefined : "alert"}>
              {doc.error}
            </p>
            <div className="pdf-error-actions">
              <button
                className="secondary"
                onClick={() => {
                  haptic.tap();
                  onRemove();
                }}
              >
                Remove file
              </button>
              <button
                className="secondary"
                aria-expanded={exportOpen}
                onClick={() => {
                  haptic.tap();
                  onExportOpenChange(!exportOpen);
                }}
              >
                Save options
              </button>
            </div>
          </section>
          {exportOpen && (
            <div className="pdf-drawer-backdrop" aria-hidden="true" onClick={() => onExportOpenChange(false)} />
          )}
          <div className={exportOpen ? "pdf-drawer open" : "pdf-drawer"} inert={!exportOpen}>
            {exportPanel}
          </div>
        </div>
      </section>
    );
  }
  return <DocumentView {...props} view={view} count={doc.info.pages} ratio={doc.info.height / doc.info.width} />;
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
        // PDF.js shares this request with the first mounted page.
        void pdf.getPage(1).catch(() => {});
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

function useDocumentSource({ doc, edits }: Props) {
  const [mode, setMode] = useState<Mode>("Read");
  const [showOriginal, setShowOriginal] = useState(false);
  const [lastOutput, setLastOutput] = useState<Blob>();
  const outputBlob = doc.result?.blob && doc.result.blob !== doc.file ? doc.result.blob : undefined;
  if ((edits.length > 0 || doc.result?.original) && lastOutput) setLastOutput(undefined);
  else if (edits.length === 0 && outputBlob && lastOutput !== outputBlob) setLastOutput(outputBlob);

  const hasOutput = !!outputBlob || !!lastOutput || edits.length > 0;
  const viewingOriginal = showOriginal && hasOutput;
  const isRead = mode === "Read";
  const bakedBlob = isRead && !viewingOriginal ? (outputBlob ?? (edits.length === 0 ? lastOutput : undefined)) : undefined;
  const activeBlob = viewingOriginal ? doc.file : (bakedBlob ?? doc.file);
  const isBakedOutput = !!bakedBlob;
  const source = usePdfSlot(doc.error && !doc.info ? undefined : activeBlob);
  // Display only a preview made from this exact revision. Never flash
  // unedited content behind a redaction while an edited page loads.
  const firstPreview = activeBlob === outputBlob ? doc.result?.thumb
    : activeBlob === doc.file && !edits.length ? doc.info?.thumb : undefined;
  return { mode, setMode, setShowOriginal, hasOutput, viewingOriginal, activeBlob, isBakedOutput, source, firstPreview };
}

function DocumentView({
  view,
  doc,
  count,
  ratio,
  edits,
  onEdit,
  viewerOnly,
  onViewerOnlyChange,
  exportOpen,
  onExportOpenChange,
  exportPanel,
  onNotice,
}: Props & { view: ReturnType<typeof useDocumentSource>; count: number; ratio: number }) {
  const [showPages, setShowPages] = useState(() => count > 1 && matchMedia("(min-width: 761px)").matches);
  const [draft, setDraft] = useState<Draft>();
  const [activeText, setActiveText] = useState<ActiveText>();
  const [zoom, setZoom] = useState(1);
  const [area, setArea] = useState(0);
  const [current, setCurrent] = useState(1);
  const [visible, setVisible] = useState(() => new Set([1]));
  const [metrics, setMetrics] = useState<Record<number, PageMetrics>>({});
  const [past, setPast] = useState<PdfEdit[][]>([]);
  const [future, setFuture] = useState<PdfEdit[][]>([]);
  const [capturing, setCapturing] = useState(false);
  const [copiedPage, setCopiedPage] = useState<number>();
  const [chromeVisible, setChromeVisible] = useState(true);
  const [atTopEdge, setAtTopEdge] = useState(false);
  const [hoveringChrome, setHoveringChrome] = useState(false);
  const [focusInChrome, setFocusInChrome] = useState(false);
  const [chromeBump, setChromeBump] = useState(0);
  const copyTimer = useRef<number>(0);
  useEffect(() => () => window.clearTimeout(copyTimer.current), []);
  const editorRef = useRef<HTMLElement>(null);
  const chromeRef = useRef<HTMLDivElement>(null);
  const scroll = useRef<HTMLDivElement>(null);
  const stack = useRef<HTMLDivElement>(null);
  const programmaticScrollUntil = useRef(0);
  const currentRef = useRef(current);
  useEffect(() => {
    currentRef.current = current;
  }, [current]);
  const lastArea = useRef(0);
  const lastField = useRef<{ name: string; time: number } | undefined>(undefined);
  const { mode, setMode, setShowOriginal, hasOutput, viewingOriginal, activeBlob, isBakedOutput, source, firstPreview } = view;
  const available = Math.max(1, area - (area < 500 ? 24 : 56));
  const width = Math.max(1, Math.round(available * zoom));
  // Keep the same layout nodes for offscreen pages during edits and scrolling.
  const placeholders = useMemo(() => Array.from({ length: count }, (_, i) => (
    <div className="pdf-page" key={i + 1} data-page={i + 1} aria-label={"Page " + (i + 1)}
      style={{ height: Math.max(1, Math.round(width * (metrics[i + 1]?.ratio ?? ratio))) }} />
  )), [count, width, metrics, ratio]);
  const restricted = !!doc.info?.pdfRestriction;
  const hasRedactions = edits.some((e) => e.type === "redact");
  const hasEdits = edits.length > 0;
  const hasCompression = !!(
    doc.preferences.compress ||
    doc.preferences.ceiling ||
    doc.preferences.pdfMode ||
    doc.preferences.pdfQuality !== undefined
  );
  const hasChanges = hasEdits || (hasCompression && !doc.result?.original);
  const isUpdating = !doc.result && !doc.error;
  const isBlocked = !!doc.error || !!doc.result?.blockedReason;
  const exportBadge = doc.result?.blockedReason
    ? "Over limit"
    : doc.error
      ? "Blocked"
      : bytes(doc.result ? doc.result.blob.size : doc.file.size);
  const notice = viewingOriginal
    ? hasRedactions
      ? "Showing the original unredacted PDF."
      : "Showing the original PDF."
    : mode !== "Read"
      ? hints[mode]
      : doc.error
        ? doc.error
        : hasRedactions
          ? "Redacted pages are image-only; underlying text, links and forms on those pages are removed."
          : "";

  const covered = useMemo(() => {
    if (viewingOriginal || isBakedOutput) return;
    const masks = new Map<number, PdfRect[]>();
    for (const edit of edits) {
      if (edit.type !== "redact" && edit.type !== "replace") continue;
      const list = masks.get(edit.page) ?? [];
      list.push(edit);
      masks.set(edit.page, list);
    }
    return masks;
  }, [edits, viewingOriginal, isBakedOutput]);
  const find = useFindPdf(source?.pdf, jump, covered);
  const print = usePrintPdf(source?.pdf, {
    paintEdits: isBakedOutput || viewingOriginal || (!hasEdits && !activeText) ? undefined
      : (ctx, page, viewport) => paintPageEdits(ctx, page, viewport, currentEdits()),
  });

  const chromePinned = find.open || exportOpen || !!draft || !!activeText || atTopEdge || hoveringChrome || focusInChrome;
  const chromeShown = !viewerOnly || chromeVisible || chromePinned;

  const revealChrome = useCallback(() => {
    setChromeVisible(true);
    setChromeBump((n) => n + 1);
  }, []);

  const hideChrome = useCallback(() => {
    const activeEl = document.activeElement;
    if (activeEl instanceof HTMLElement && chromeRef.current?.contains(activeEl)) {
      activeEl.blur();
    }
    setFocusInChrome(false);
    setChromeVisible(false);
  }, []);

  useEffect(() => {
    if (!viewerOnly || !chromeVisible || chromePinned) return;
    const timer = window.setTimeout(hideChrome, 2200);
    return () => window.clearTimeout(timer);
  }, [viewerOnly, chromeVisible, chromePinned, chromeBump, hideChrome]);

  useLayoutEffect(() => {
    const editor = editorRef.current;
    const chrome = chromeRef.current;
    if (!editor || !chrome) return;
    const syncHeight = () => editor.style.setProperty("--pdf-chrome-h", `${chrome.offsetHeight}px`);
    syncHeight();
    const ro = new ResizeObserver(syncHeight);
    ro.observe(chrome);
    return () => ro.disconnect();
  }, []);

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
    setAtTopEdge(false);
    setHoveringChrome(false);
    setFocusInChrome(false);
    revealChrome();
    onViewerOnlyChange(true);
  }
  function exitViewerOnly() {
    haptic.tap();
    setAtTopEdge(false);
    setHoveringChrome(false);
    setFocusInChrome(false);
    onViewerOnlyChange(false);
  }
  function currentEdits() {
    let snapshotEdits = edits;
    if (activeText) {
      if (activeText.text.trim()) {
        snapshotEdits = edits.slice();
        snapshotEdits[activeText.index ?? snapshotEdits.length] = resolveInlineTextEdit(activeText, metrics);
      } else if (activeText.index !== undefined) {
        snapshotEdits = edits.filter((_, i) => i !== activeText.index);
      }
    }
    return snapshotEdits;
  }
  async function capturePage() {
    const pdf = source?.pdf;
    if (!pdf || capturing) return;
    const targetPage = current;
    const snapshotEdits = currentEdits();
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
  const onInlinePointerDown = useEffectEvent((e: globalThis.PointerEvent) => {
    const target = e.target;
    if (!(target instanceof Element)) return;
    if (target.closest(".pdf-inline-box, .pdf-insert, .pdf-written")) return;
    finishInline();
  });
  const hasActiveText = !!activeText;
  useEffect(() => {
    if (!hasActiveText) return;
    document.addEventListener("pointerdown", onInlinePointerDown, true);
    return () => document.removeEventListener("pointerdown", onInlinePointerDown, true);
  }, [hasActiveText]);
  const onGlobalKey = useEffectEvent((e: KeyboardEvent) => {
    if (viewerOnly && !chromeShown && e.key === "Tab" && !e.defaultPrevented) {
      revealChrome();
    }
    if (e.defaultPrevented || e.isComposing || document.querySelector("dialog[open]")) return;
    const key = e.key.toLowerCase();
    if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && (key === "f" || key === "p")) {
      e.preventDefault();
      if (key === "f") find.show();
      else if (!e.repeat) void print.start();
      return;
    }
    if (e.key === "Escape" && (print.busy || find.open)) {
      e.preventDefault();
      e.stopPropagation();
      if (print.busy) print.cancel();
      else find.close();
      return;
    }
    if (e.target instanceof HTMLElement && e.target.closest("input, textarea, select, [contenteditable]")) return;
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "z") {
      e.preventDefault();
      if (e.shiftKey) redo();
      else undo();
      return;
    }
    if (e.key === "Escape") {
      if (activeText) {
        e.preventDefault();
        finishInline();
      } else if (mode !== "Read") {
        e.preventDefault();
        setMode("Read");
      } else if (exportOpen) {
        e.preventDefault();
        onExportOpenChange(false);
      }
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === "Home" || e.key === "End") {
      if (e.target instanceof Element && e.target.closest(".pdf-thumbs")) return;
      e.preventDefault();
      jump(e.key === "Home" ? 1 : count);
    } else if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      magnify(Math.min(3, (Math.floor(zoom * 4) + 1) / 4));
    } else if (e.key === "-" || e.key === "_") {
      e.preventDefault();
      magnify(Math.max(0.25, (Math.ceil(zoom * 4) - 1) / 4));
    } else if (e.key === "0") {
      e.preventDefault();
      magnify(1);
    } else if (e.key === "1") {
      e.preventDefault();
      fitPage();
    } else if (e.key.toLowerCase() === "f" && !e.repeat) {
      if (e.target instanceof Element && e.target.closest("button, a")) return;
      e.preventDefault();
      if (viewerOnly) exitViewerOnly();
      else enterViewerOnly();
    }
  });
  useEffect(() => {
    window.addEventListener("keydown", onGlobalKey, true);
    return () => window.removeEventListener("keydown", onGlobalKey, true);
  }, []);

  const onWheelZoom = useEffectEvent((e: WheelEvent) => {
    if (!e.ctrlKey && !e.metaKey) return;
    e.preventDefault();
    const next = Math.max(0.25, Math.min(3, Number((zoom * Math.exp(-e.deltaY * 0.004)).toFixed(3))));
    magnify(next);
  });
  useEffect(() => {
    const el = scroll.current;
    if (!el) return;
    el.addEventListener("wheel", onWheelZoom, { passive: false });
    return () => el.removeEventListener("wheel", onWheelZoom);
  }, []);

  const onMeasure = useCallback((n: number, value: PageMetrics) => {
    setMetrics((old) =>
      old[n]?.ratio === value.ratio && old[n]?.width === value.width && old[n]?.height === value.height
        ? old
        : { ...old, [n]: value },
    );
  }, []);
  const startInline = (next: ActiveText) => {
    setShowOriginal(false);
    setMode("Add text");
    setActiveText(next);
  };
  const pageHandlers = useRef<{
    startInline: (next: ActiveText) => void;
    finishInline: () => void;
    removeInline: () => void;
    commit: (edit: PdfEdit, index?: number) => void;
  }>({ startInline, finishInline, removeInline, commit });
  useLayoutEffect(() => {
    pageHandlers.current = { startInline, finishInline, removeInline, commit };
  });
  const handleStartInline = useCallback((next: ActiveText) => pageHandlers.current.startInline(next), []);
  const handleCommitInline = useCallback(() => pageHandlers.current.finishInline(), []);
  const handleRemoveInline = useCallback(() => pageHandlers.current.removeInline(), []);
  const handleCommit = useCallback(
    (edit: PdfEdit, index?: number) => pageHandlers.current.commit(edit, index),
    [],
  );
  const { previews, setRail } = usePagePreviews(
    activeBlob, count, current, showPages && !doc.progress, onMeasure, { first: firstPreview },
  );
  useLayoutEffect(() => {
    const el = scroll.current!;
    const resize = new ResizeObserver(() => {
      const nextArea = el.clientWidth;
      if (nextArea === lastArea.current) return;
      if (lastArea.current > 0 && nextArea > 0 && !beforeZoom.current) {
        const page = pageAt(currentRef.current);
        if (page) {
          const topPad = parseFloat(getComputedStyle(el).paddingTop) || 16;
          beforeZoom.current = {
            page: currentRef.current,
            fraction: Math.max(0, (el.scrollTop + topPad - page.offsetTop) / Math.max(1, page.clientHeight)),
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
          let changed = false;
          for (const entry of entries) {
            const n = Number((entry.target as HTMLElement).dataset.page);
            if (entry.isIntersecting) {
              if (!updated.has(n)) {
                updated.add(n);
                changed = true;
              }
            } else if (updated.has(n)) {
              updated.delete(n);
              changed = true;
            }
          }
          return changed ? updated : old;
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

  function getTopPad() {
    const el = scroll.current;
    return el ? parseFloat(getComputedStyle(el).paddingTop) || 16 : 16;
  }
  function pageAt(n: number) {
    return stack.current!.children[n - 1] as HTMLElement;
  }
  function jump(n: number) {
    const el = scroll.current!;
    programmaticScrollUntil.current = performance.now() + 140;
    el.scrollTop = pageAt(n).offsetTop - getTopPad();
    setCurrent(n);
    if (innerWidth <= 600) setShowPages(false);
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
  const scrollRaf = useRef(0);
  useEffect(() => () => cancelAnimationFrame(scrollRaf.current), []);
  function handleScroll() {
    if (viewerOnly && chromeVisible && !chromePinned && performance.now() > programmaticScrollUntil.current) {
      hideChrome();
    }
    if (scrollRaf.current) return;
    scrollRaf.current = requestAnimationFrame(() => {
      scrollRaf.current = 0;
      locate();
    });
  }
  const beforeZoom = useRef<{ page: number; fraction: number } | undefined>(undefined);
  function magnify(value: number, alignTop = false) {
    const page = pageAt(current);
    if (value === zoom) {
      if (alignTop) jump(current);
      return;
    }
    const topPad = getTopPad();
    beforeZoom.current = {
      page: current,
      fraction: alignTop ? 0 : (scroll.current!.scrollTop + topPad - page.offsetTop) / page.clientHeight,
    };
    setZoom(value);
  }
  function fitPage() {
    const height = scroll.current!.clientHeight - 32;
    magnify(Math.max(0.1, Math.min(1, height / (available * (metrics[current]?.ratio ?? ratio)))), true);
  }
  useLayoutEffect(() => {
    const previous = beforeZoom.current;
    if (!previous) return;
    const el = scroll.current!;
    const page = pageAt(previous.page);
    if (page) {
      const topPad = getTopPad();
      programmaticScrollUntil.current = performance.now() + 140;
      el.scrollTop = page.offsetTop - topPad + previous.fraction * page.clientHeight;
      el.scrollLeft = (el.scrollWidth - el.clientWidth) / 2;
    }
    beforeZoom.current = undefined;
  }, [zoom, width, area]);

  const zoomControls = (
    <div className="pdf-zoom">
      <button
        className="icon fit-page"
        aria-label="Fit page"
        aria-keyshortcuts="1"
        title="Fit page (1)"
        onClick={() => {
          haptic.tap();
          fitPage();
        }}
      >
        <Maximize size={16} />
      </button>
      <button
        className="icon"
        aria-label="Zoom out"
        title="Zoom out"
        disabled={zoom <= 0.25}
        onClick={() => {
          haptic.tap();
          magnify(Math.max(0.25, (Math.ceil(zoom * 4) - 1) / 4));
        }}
      >
        <Minus size={16} />
      </button>
      <button
        className="quiet pdf-zoom-reset"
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
        title="Zoom in"
        disabled={zoom >= 3}
        onClick={() => {
          haptic.tap();
          magnify((Math.floor(zoom * 4) + 1) / 4);
        }}
      >
        <Plus size={16} />
      </button>
    </div>
  );

  const exportButtonClass = [
    "pdf-export-toggle",
    isBlocked ? "has-error" : hasChanges ? "has-changes" : "secondary",
  ]
    .join(" ");

  return (
    <section
      ref={editorRef}
      className={viewerOnly ? "pdf-editor viewer-only" : "pdf-editor"}
      aria-label="PDF editor"
      onPointerMove={(e) => {
        if (!viewerOnly || e.pointerType !== "mouse") return;
        const rect = e.currentTarget.getBoundingClientRect();
        // A delayed scroll can arrive before the revealed toolbar receives pointerenter.
        const nearTop = e.clientY - rect.top <= 28;
        setAtTopEdge(nearTop);
        if (nearTop) setChromeVisible(true);
      }}
      onPointerLeave={(e) => {
        if (e.pointerType === "mouse") setAtTopEdge(false);
      }}
    >
      {viewerOnly && (
        <div
          className="pdf-top-trigger"
          aria-hidden="true"
          onPointerEnter={revealChrome}
          onClick={revealChrome}
        />
      )}
      <div
        ref={chromeRef}
        className={chromeShown ? "pdf-chrome" : "pdf-chrome hidden"}
        inert={!chromeShown}
        onPointerEnter={(e) => {
          if (!viewerOnly || e.pointerType !== "mouse") return;
          setHoveringChrome(true);
          setChromeVisible(true);
        }}
        onPointerLeave={(e) => {
          if (!viewerOnly || e.pointerType !== "mouse") return;
          setHoveringChrome(false);
          setChromeBump((n) => n + 1);
        }}
        onFocusCapture={(e) => {
          if (!viewerOnly) return;
          const target = e.target;
          const pin =
            target instanceof HTMLElement &&
            (!!target.closest("input, textarea, select") || target.matches(":focus-visible"));
          setFocusInChrome(pin);
          setChromeVisible(true);
        }}
        onBlurCapture={(e) => {
          if (!viewerOnly) return;
          if (!e.currentTarget.contains(e.relatedTarget)) {
            setFocusInChrome(false);
            setChromeBump((n) => n + 1);
          }
        }}
      >
        <div className="pdf-toolbar">
          <div className="pdf-toolbar-left">
            <button
              className="icon"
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
          <div className="pdf-tools" role="group" aria-label="PDF tools">
            {tools.map(([name, Icon]) => (
              <button
                key={name}
                aria-label={name}
                title={name}
                aria-pressed={!viewingOriginal && mode === name}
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
          <div className="pdf-toolbar-right">
            <div className="pdf-toolbar-utility">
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
                  <Undo2 size={16} />
                </button>
                <button className="icon" title="Redo" aria-label="Redo" disabled={!future.length} onClick={redo}>
                  <Redo2 size={16} />
                </button>
                <button
                  className="icon"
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
                </button>
              </div>
              <span className="pdf-sep" aria-hidden="true" />
              {zoomControls}
              <span className="pdf-sep" aria-hidden="true" />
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
              <button className="icon" aria-label="Print" aria-keyshortcuts="Control+P Meta+P"
                title="Print PDF" disabled={!source?.pdf || print.busy} onClick={() => void print.start()}>
                {print.busy ? <LoaderCircle className="spin" size={16} /> : <Printer size={16} />}
              </button>
              <button
                className="icon"
                aria-label={viewerOnly ? "Exit fullscreen" : "Fullscreen"}
                title={viewerOnly ? "Exit fullscreen (Esc)" : "Fullscreen viewer"}
                onClick={viewerOnly ? exitViewerOnly : enterViewerOnly}
              >
                {viewerOnly ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
              </button>
            </div>
            <button
              className={exportButtonClass}
              aria-label="Save options"
              aria-expanded={exportOpen}
              title={exportOpen ? "Close save options" : "Save and compression options"}
              onClick={() => {
                haptic.tap();
                onExportOpenChange(!exportOpen);
              }}
            >
              {isUpdating ? <LoaderCircle className="spin" size={15} /> : <Download size={15} />}
              <span>Save options</span>
              <span className="pdf-export-badge">{exportBadge}</span>
            </button>
          </div>
        </div>
        <p
          className={mode === "Redact" || hasRedactions || doc.error ? "pdf-hint sensitive" : "pdf-hint"}
          role={doc.error && mode === "Read" && !viewingOriginal && !exportOpen ? "alert" : undefined}
        >
          {notice}
        </p>
      </div>
      <div className="pdf-body">
        {find.open && <FindBar query={find.query} onQueryChange={find.setQuery}
          totalMatches={find.matches.length} activeIndex={find.activeIndex} searching={find.searching}
          onPrev={find.prev} onNext={find.next} onClose={find.close} />}
        {print.progress && <div className="reader-print-status" role="status">
          Preparing pages {print.progress.done} / {print.progress.total}
          <button onClick={print.cancel}>Cancel</button>
        </div>}
        {print.error && <div className="reader-print-status error" role="alert">
          {print.error}<button onClick={print.dismissError}>Dismiss</button>
        </div>}
        {print.pages.length > 0 && createPortal(<PrintPages {...print} />, document.body)}
        {showPages && (
          <>
            <div className="pdf-thumbs-backdrop" aria-hidden="true" onClick={() => setShowPages(false)} />
            <PdfThumbs
              previews={previews}
              setVisible={setRail}
              count={count}
              current={current}
              ratio={ratio}
              metrics={metrics}
              edits={edits}
              showUnbakedEdits={!isBakedOutput && !viewingOriginal}
              onSelect={jump}
            />
          </>
        )}
        <div
          className="pdf-scroll"
          ref={scroll}
          onScroll={handleScroll}
          onClick={(e) => {
            if (!viewerOnly || chromeVisible || mode !== "Read") return;
            if (e.target instanceof Element && e.target.closest("button, a, input, textarea, select, [role=button]"))
              return;
            if (window.getSelection()?.toString()) return;
            revealChrome();
          }}
          tabIndex={0}
          aria-label="PDF pages"
          onKeyDown={(e) => {
            if (e.metaKey || e.ctrlKey || e.altKey) return;
            if (
              e.target instanceof Element &&
              e.target.closest("input, textarea, select, button, a, [contenteditable], [role='slider']")
            )
              return;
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
            {placeholders.map((placeholder, i) => {
              const n = i + 1;
              // Start the next sheet before it crosses the observer margin on tall pages.
              if (!area || (!visible.has(n) && n !== current && n !== current + 1 && activeText?.page !== n)) return placeholder;
              // Never stretch a low-resolution preview over page 1 when opening a PDF.
              const preview = n > 1 && (isBakedOutput || !hasEdits) ? previews[n] : undefined;
              return (
                <div
                  className="pdf-page"
                  key={n}
                  data-page={n}
                  aria-label={"Page " + n}
                  style={{ height: Math.max(1, Math.round(width * (metrics[n]?.ratio ?? ratio))) }}
                >
                  {preview && !doc.error && (!source || source.pdf) && (
                    <img className="pdf-page-preview" src={preview} alt="" draggable={false} />
                  )}
                  {source?.pdf ? (
                    <MemoPdfPage
                      key={n}
                      pdf={source.pdf}
                      overlay={find.open ? <FindHits hits={find.hitsByPage.get(n)} active={find.activeIndex} /> : undefined}
                      number={n}
                      width={width}
                      mode={viewingOriginal ? "Read" : mode}
                      hideOverlays={isBakedOutput || viewingOriginal}
                      edits={edits}
                      activeText={activeText}
                      onStartInline={handleStartInline}
                      onChangeInline={setActiveText}
                      onCommitInline={handleCommitInline}
                      onRemoveInline={handleRemoveInline}
                      onMeasure={onMeasure}
                      commit={handleCommit}
                      open={setDraft}
                    />
                  ) : source || doc.error ? (
                    <span className="pdf-page-message">Preview unavailable</span>
                  ) : (
                    <LoaderCircle className="spin" />
                  )}
                </div>
              );
            })}
          </div>
        </div>
        {exportOpen && (
          <div className="pdf-drawer-backdrop" aria-hidden="true" onClick={() => onExportOpenChange(false)} />
        )}
        <div className={exportOpen ? "pdf-drawer open" : "pdf-drawer"} inert={!exportOpen}>
          {exportPanel}
        </div>
        {viewerOnly && !chromeShown && (
          <div className="pdf-page-pill" aria-hidden="true">
            {current} / {count}
          </div>
        )}
      </div>
      {draft && (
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
