import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  BookOpen,
  ChevronLeft,
  ChevronRight,
  Eye,
  FileWarning,
  FormInput,
  LoaderCircle,
  Maximize,
  Minus,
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
import type { PdfEdit } from "../lib/pdf-edits";
import { withPdf } from "../lib/pdf";
import { haptic } from "../lib/haptics";
import { useSheetDrag } from "../lib/sheetDrag";
import { PdfPage, type Draft, type Mode, type TextEdit } from "./PdfPage";
import "../styles/pdf-editor.css";

interface Props {
  doc: Doc;
  edits: PdfEdit[];
  onEdit: (edits: PdfEdit[]) => void;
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
  "Add text": "Click the page to place text. Select a note to edit it.",
  "Fill forms": "Type in the highlighted fields. For printed forms, use Add text.",
  Redact:
    "Drag across sensitive content. Redaction turns every page into an image and removes links, forms and searchable text.",
};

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

function DocumentView({ doc, count, ratio, edits, onEdit }: Props & { count: number; ratio: number }) {
  const [mode, setMode] = useState<Mode>("Read");
  const [draft, setDraft] = useState<Draft>();
  const [zoom, setZoom] = useState(1);
  const [area, setArea] = useState(0);
  const [current, setCurrent] = useState(1);
  const [visible, setVisible] = useState(() => new Set([1]));
  const [dimensions, setDimensions] = useState<Record<number, number>>({});
  const [outputTarget, setOutputTarget] = useState<Blob>();
  const [past, setPast] = useState<PdfEdit[][]>([]);
  const [future, setFuture] = useState<PdfEdit[][]>([]);
  const scroll = useRef<HTMLDivElement>(null);
  const stack = useRef<HTMLDivElement>(null);
  const lastField = useRef<{ name: string; time: number } | undefined>(undefined);
  const outputBlob = doc.result?.blob && doc.result.blob !== doc.file ? doc.result.blob : undefined;
  const cachedOutput = mode === "Output" ? outputBlob : outputTarget === outputBlob ? outputBlob : undefined;
  const inputSource = usePdfSlot(doc.file);
  const outputSource = usePdfSlot(cachedOutput);
  const usingOutput = mode === "Output" && !!outputBlob;
  const source = usingOutput ? outputSource : inputSource;
  const available = Math.max(1, area - (area < 500 ? 24 : 56));
  const width = Math.max(1, Math.round(available * zoom));
  const restricted = !!doc.info?.pdfRestriction;
  const hasRedactions = edits.some((e) => e.type === "redact");
  const notice =
    mode !== "Read" && mode !== "Output"
      ? hints[mode]
      : hasRedactions
        ? "Redacted export is image-only. Check every mark in Output before sharing."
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
  function undo() {
    if (!past.length && !edits.length) return;
    haptic.tap();
    lastField.current = undefined;
    setFuture((list) => [edits, ...list]);
    onEdit(past.at(-1) ?? edits.slice(0, -1));
    setPast((list) => list.slice(0, -1));
  }
  function redo() {
    if (!future.length) return;
    haptic.tap();
    lastField.current = undefined;
    setPast((list) => [...list, edits]);
    onEdit(future[0]);
    setFuture((list) => list.slice(1));
  }
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (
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
      if (e.key === "Escape" && mode !== "Read") {
        e.preventDefault();
        setMode("Read");
      }
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  });

  const onMeasure = useCallback((n: number, value: number) => {
    setDimensions((old) => (old[n] === value ? old : { ...old, [n]: value }));
  }, []);
  useLayoutEffect(() => {
    const el = scroll.current!;
    const resize = new ResizeObserver(() => setArea(el.clientWidth));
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
    el.scrollTop = page.offsetTop - 16 + previous.fraction * page.clientHeight;
    el.scrollLeft = (el.scrollWidth - el.clientWidth) / 2;
    beforeZoom.current = undefined;
  }, [zoom]);

  return (
    <section className="pdf-editor" aria-label="PDF editor">
      <div className="pdf-toolbar">
        <div role="group" aria-label="PDF tools">
          {tools.map(([name, Icon]) => (
            <button
              key={name}
              aria-label={name}
              title={name}
              aria-pressed={mode === name}
              disabled={restricted && name !== "Read"}
              onClick={() => {
                if (mode !== name) haptic.tap();
                setMode(name);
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
            disabled={!edits.length && !past.length}
            onClick={undo}
          >
            <Undo2 />
          </button>
          <button className="icon" title="Redo" aria-label="Redo" disabled={!future.length} onClick={redo}>
            <Redo2 />
          </button>
          <button
            aria-label="Output"
            title="Preview exported PDF"
            aria-pressed={mode === "Output"}
            disabled={mode !== "Output" && !doc.result}
            onClick={() => {
              haptic.tap();
              if (outputBlob) setOutputTarget(outputBlob);
              setMode(mode === "Output" ? "Read" : "Output");
            }}
          >
            <Eye />
            <span>Output</span>
          </button>
        </div>
      </div>
      {notice && (
        <p className={mode === "Redact" || hasRedactions ? "pdf-hint sensitive" : "pdf-hint"}>{notice}</p>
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
                style={{ height: Math.max(1, Math.round(width * (dimensions[n] ?? ratio))) }}
              >
                {visible.has(n) &&
                  area > 0 &&
                  (source?.pdf ? (
                    <PdfPage
                      key={usingOutput ? `${n}-out` : n}
                      pdf={source.pdf}
                      number={n}
                      width={width}
                      mode={mode}
                      edits={edits}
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
      <div className="pdf-footer">
        <PageNumber current={current} count={count} jump={jump} />
        <div className="pdf-zoom">
          <button
            className="icon fit-page"
            aria-label="Fit page"
            title="Fit page"
            onClick={() => {
              haptic.tap();
              const height = scroll.current!.clientHeight - 32;
              magnify(Math.max(0.1, Math.min(1, height / (available * (dimensions[current] ?? ratio)))), true);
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
