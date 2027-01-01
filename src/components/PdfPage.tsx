import { positioned } from "./pdfGeometry";
import { useEffect, useRef, useState, type CSSProperties, type PointerEvent, type ReactNode } from "react";
import { Check, LoaderCircle, Move, Trash2 } from "lucide-react";
import { Util, type PDFDocumentProxy, type PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { takePainting, rememberPaint } from "../lib/pdf-paintings";
import { canvasScale } from "../lib/canvas-limits";
import type { PdfEdit, PdfRect } from "../lib/pdf-edits";

export type Mode = "Read" | "Edit text" | "Add text" | "Fill forms" | "Redact";
export type TextEdit = Extract<PdfEdit, { text: string }>;
type Replacement = TextEdit & { type: "replace" };
export type Draft = { edit: Replacement; index?: number; width: number; height: number };
export type ActiveText = TextEdit & { index?: number };
export type PageMetrics = { ratio: number; width: number; height: number };
type View = ReturnType<PDFPageProxy["getViewport"]>;

interface Field extends PdfRect {
  name: string;
  id: string;
  value: string | boolean;
  type: "text" | "multiline" | "checkbox" | "radio" | "choice";
  option?: string;
  choices?: { displayValue: string; exportValue: string }[];
  maxLength?: number;
  fontSize?: number;
}

const clamp = (n: number) => Math.max(0, Math.min(1, n));
function rect(x1: number, y1: number, x2: number, y2: number): PdfRect {
  const x = clamp(Math.min(x1, x2)),
    y = clamp(Math.min(y1, y2));
  return { x, y, w: clamp(Math.max(x1, x2)) - x, h: clamp(Math.max(y1, y2)) - y };
}
// PDF.js reports widget rectangles in page coordinates. Use the same viewport
// transformation as the rendered page so CropBox offsets and rotation agree.
async function getFields(page: PDFPageProxy, view: View) {
  const fields: Field[] = [];
  for (const a of await page.getAnnotations({ intent: "display" })) {
    if (a.subtype !== "Widget" || !a.fieldName || a.readOnly || a.hidden || a.password || !a.rect) continue;
    const [x1, y1] = view.convertToViewportPoint(a.rect[0], a.rect[1]);
    const [x2, y2] = view.convertToViewportPoint(a.rect[2], a.rect[3]);
    const box = rect(x1 / view.width, y1 / view.height, x2 / view.width, y2 / view.height);
    if (!box.w || !box.h) continue;
    const value = Array.isArray(a.fieldValue) ? a.fieldValue[0] : a.fieldValue;
    const field = { ...box, name: a.fieldName, id: a.id, value: String(value ?? "") };
    if (a.fieldType === "Tx") {
      fields.push({
        ...field,
        type: a.multiLine ? "multiline" : "text",
        maxLength: a.maxLen || undefined,
        fontSize: a.defaultAppearanceData?.fontSize,
      });
    } else if (a.checkBox) {
      fields.push({ ...field, type: "checkbox", value: !!value && value !== "Off" });
    } else if (a.radioButton && a.buttonValue) {
      fields.push({ ...field, type: "radio", option: a.buttonValue });
    } else if (a.fieldType === "Ch" && !a.multiSelect && a.options?.length) {
      fields.push({ ...field, type: "choice", choices: a.options });
    }
  }
  return fields;
}

// Remounting a nearby page after a scroll should not re-extract its text.
// Keep the cache tied to this document and bound dense pages separately.
const textCache = new WeakMap<PDFDocumentProxy, Map<number, Replacement[]>>();

async function getRuns(pdf: PDFDocumentProxy, page: PDFPageProxy, view: View) {
  let cache = textCache.get(pdf);
  if (!cache) {
    cache = new Map();
    textCache.set(pdf, cache);
  }
  const cached = cache.get(page.pageNumber);
  if (cached) return cached;
  const { items, styles } = await page.getTextContent();
  const runs: Replacement[] = [];
  for (const item of items) {
    if (!("str" in item) || !item.str.trim() || !item.width) continue;
    const style = styles[item.fontName];
    const [a, b, c, d, x, y] = Util.transform(view.transform, item.transform);
    // Rotated or vertical type cannot be replaced by the horizontal text tool.
    if (a <= 0 || Math.abs(b) > a * 0.01 || style?.vertical) continue;
    const size = Math.hypot(c, d);
    if (!size) continue;
    const top = y - Math.max(0.82, Math.min(1, style?.ascent || 0.85)) * size;
    const box = rect(
      (x - 0.02 * size) / view.width,
      top / view.height,
      (x + item.width * page.userUnit + 0.04 * size) / view.width,
      (y + 0.24 * size) / view.height,
    );
    if (!box.w || !box.h) continue;
    runs.push({
      ...box,
      type: "replace",
      page: page.pageNumber,
      text: item.str,
      color: "#111111",
      size: Math.round(size * 10) / 10,
    });
  }
  if (runs.length <= 1500) {
    if (cache.size >= 16) cache.delete(cache.keys().next().value!);
    cache.set(page.pageNumber, runs);
  }
  return runs;
}

function Widget({
  field,
  value,
  change,
  width,
  view,
  editable,
}: {
  field: Field;
  value: string | boolean;
  change: (next: string | boolean) => void;
  width: number;
  view: View;
  editable: boolean;
}) {
  const check = field.type === "checkbox" || field.type === "radio";
  const height = field.h * view.height;
  const font = field.fontSize || (field.type === "multiline" ? 12 : Math.min(16, height * 0.74));
  const props = {
    className: "pdf-widget",
    style: { ...positioned(field), fontSize: (font * width) / view.width + "px" },
    "aria-label": field.option ? field.name + " " + field.option : field.name,
    disabled: !editable,
  };
  if (check)
    return (
      <input
        {...props}
        type={field.type}
        checked={field.type === "checkbox" ? !!value : value === field.option}
        onChange={(e) => change(field.option ?? e.currentTarget.checked)}
      />
    );
  if (field.type === "choice")
    return (
      <select {...props} value={String(value)} onChange={(e) => change(e.currentTarget.value)}>
        {!value && <option value="" />}
        {field.choices?.map((choice, i) => (
          <option key={i} value={choice.exportValue}>
            {choice.displayValue}
          </option>
        ))}
      </select>
    );
  const Text = field.type === "multiline" ? "textarea" : "input";
  return (
    <Text
      {...props}
      maxLength={field.maxLength}
      value={String(value)}
      onChange={(e) => change(e.currentTarget.value)}
    />
  );
}

function DraggableText({
  edit,
  width,
  viewWidth,
  onMove,
  onActivate,
}: {
  edit: TextEdit;
  width: number;
  viewWidth: number;
  onMove: (x: number, y: number) => void;
  onActivate: () => void;
}) {
  const [dragPos, setDragPos] = useState<{ x: number; y: number }>();
  const drag = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
    pageW: number;
    pageH: number;
    position?: { x: number; y: number };
  } | null>(null);

  const style: CSSProperties = {
    ...positioned({ ...edit, ...dragPos }),
    color: edit.color,
    fontSize: (edit.size * width) / viewWidth,
    background: "transparent",
  };
  return (
    <button
      type="button"
      className={dragPos ? "pdf-written pdf-run pdf-movable dragging" : "pdf-written pdf-run pdf-movable"}
      style={style}
      aria-label={"Edit or move " + edit.text}
      title="Drag to move, click to edit"
      onPointerDown={(e) => {
        if (e.button !== 0 || !e.isPrimary) return;
        const pageRect = e.currentTarget.parentElement?.getBoundingClientRect();
        if (!pageRect?.width || !pageRect.height) return;
        e.stopPropagation();
        e.currentTarget.setPointerCapture(e.pointerId);
        drag.current = {
          pointerId: e.pointerId,
          startX: e.clientX,
          startY: e.clientY,
          origX: edit.x,
          origY: edit.y,
          pageW: pageRect.width,
          pageH: pageRect.height,
        };
      }}
      onPointerMove={(e) => {
        const state = drag.current;
        if (!state || e.pointerId !== state.pointerId) return;
        const dx = e.clientX - state.startX;
        const dy = e.clientY - state.startY;
        if (!state.position && Math.hypot(dx, dy) < 4) return;
        const maxX = Math.max(0, 1 - edit.w);
        const maxY = Math.max(0, 1 - edit.h);
        state.position = {
          x: Math.max(0, Math.min(maxX, state.origX + dx / state.pageW)),
          y: Math.max(0, Math.min(maxY, state.origY + dy / state.pageH)),
        };
        setDragPos(state.position);
      }}
      onPointerUp={(e) => {
        const state = drag.current;
        if (!state || e.pointerId !== state.pointerId) return;
        drag.current = null;
        setDragPos(undefined);
        if (state.position) onMove(state.position.x, state.position.y);
        else onActivate();
      }}
      onPointerCancel={() => {
        drag.current = null;
        setDragPos(undefined);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onActivate();
        }
      }}
    >
      {edit.text}
    </button>
  );
}

function InlineTextBox({
  active,
  width,
  viewWidth,
  onChange,
  onCommit,
  onRemove,
}: {
  active: ActiveText;
  width: number;
  viewWidth: number;
  onChange: (next: ActiveText) => void;
  onCommit: () => void;
  onRemove: () => void;
}) {
  const boxRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [sizeDraft, setSizeDraft] = useState<string>();
  const drag = useRef<{
    pointerId: number;
    startX: number;
    startY: number;
    origX: number;
    origY: number;
    pageW: number;
    pageH: number;
    maxX: number;
    maxY: number;
  } | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
  }, [active.index, active.page]);

  const fontSize = (active.size * width) / viewWidth;
  const barClasses = [
    "pdf-inline-bar",
    active.y < 0.09 ? "below" : "",
    active.x > 0.62 ? "align-right" : "",
  ]
    .filter(Boolean)
    .join(" ");

  function startDrag(e: PointerEvent<HTMLElement>) {
    if (e.button !== 0 || !e.isPrimary) return;
    const box = boxRef.current;
    const page = box?.parentElement;
    if (!box || !page) return;
    const pageRect = page.getBoundingClientRect();
    const boxRect = box.getBoundingClientRect();
    if (!pageRect.width || !pageRect.height) return;
    e.preventDefault();
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = {
      pointerId: e.pointerId,
      startX: e.clientX,
      startY: e.clientY,
      origX: active.x,
      origY: active.y,
      pageW: pageRect.width,
      pageH: pageRect.height,
      maxX: Math.max(0, 1 - boxRect.width / pageRect.width),
      maxY: Math.max(0, 1 - boxRect.height / pageRect.height),
    };
  }

  function moveDrag(e: PointerEvent<HTMLElement>) {
    const state = drag.current;
    if (!state || e.pointerId !== state.pointerId) return;
    const x = Math.max(0, Math.min(state.maxX, state.origX + (e.clientX - state.startX) / state.pageW));
    const y = Math.max(0, Math.min(state.maxY, state.origY + (e.clientY - state.startY) / state.pageH));
    onChange({ ...active, x, y });
  }

  function endDrag(e: PointerEvent<HTMLElement>) {
    const state = drag.current;
    if (!state || e.pointerId !== state.pointerId) return;
    drag.current = null;
    inputRef.current?.focus();
  }

  return (
    <div
      ref={boxRef}
      className="pdf-inline-box"
      style={{ left: active.x * 100 + "%", top: active.y * 100 + "%" }}
      onPointerDown={(e) => e.stopPropagation()}
    >
      <div className={barClasses}>
        <button
          type="button"
          className="pdf-inline-drag"
          aria-label="Move text box"
          title="Drag to move"
          onPointerDown={startDrag}
          onPointerMove={moveDrag}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          <Move size={14} />
        </button>
        <label className="pdf-inline-size" title="Font size (pt)">
          <input
            type="number"
            aria-label="Font size"
            min={4}
            max={200}
            step={1}
            value={sizeDraft ?? String(active.size)}
            onChange={(e) => {
              const raw = e.currentTarget.value;
              setSizeDraft(raw);
              const pt = Number(raw);
              if (Number.isFinite(pt) && pt >= 1 && pt <= 400) {
                onChange({ ...active, size: pt });
              }
            }}
            onBlur={() => setSizeDraft(undefined)}
          />
          <span>pt</span>
        </label>
        <input
          type="color"
          aria-label="Text color"
          title="Text color"
          value={active.color}
          onChange={(e) => onChange({ ...active, color: e.currentTarget.value })}
        />
        <button
          type="button"
          className="pdf-inline-action"
          aria-label="Remove text"
          title="Remove text"
          onClick={onRemove}
        >
          <Trash2 size={14} />
        </button>
        <button
          type="button"
          className="pdf-inline-action done"
          aria-label="Done editing text"
          title="Done (Esc)"
          onClick={onCommit}
        >
          <Check size={14} />
        </button>
      </div>
      <div
        className="pdf-inline-editor"
        style={{
          fontSize: fontSize + "px",
          color: active.color,
        }}
      >
        <span className="pdf-inline-mirror" aria-hidden="true">
          {(active.text || " ") + (active.text.endsWith("\n") ? " " : "")}
        </span>
        <textarea
          ref={inputRef}
          className="pdf-inline-textarea"
          aria-label="Text"
          placeholder="Type text…"
          maxLength={5000}
          rows={1}
          value={active.text}
          onChange={(e) => onChange({ ...active, text: e.currentTarget.value })}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              onCommit();
            } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              onCommit();
            }
          }}
        />
      </div>
    </div>
  );
}

interface Props {
  pdf: PDFDocumentProxy;
  number: number;
  width: number;
  rasterWidth?: number;
  rotation?: number;
  annotationMode?: number;
  overlay?: ReactNode;
  mode: Mode;
  hideOverlays: boolean;
  edits: PdfEdit[];
  activeText?: ActiveText;
  onStartInline: (next: ActiveText) => void;
  onChangeInline: (next: ActiveText) => void;
  onCommitInline: () => void;
  onRemoveInline: () => void;
  commit: (edit: PdfEdit, index?: number) => void;
  open: (draft: Draft) => void;
  onMeasure: (n: number, metrics: PageMetrics) => void;
}

export function PdfPage({
  pdf,
  number,
  width,
  rasterWidth = width,
  rotation = 0,
  annotationMode,
  overlay,
  mode,
  hideOverlays,
  edits,
  activeText,
  onStartInline,
  onChangeInline,
  onCommitInline,
  onRemoveInline,
  commit,
  open,
  onMeasure,
}: Props) {
  const layer = useRef<HTMLDivElement>(null);
  const [pageState, setPageState] = useState<{ pdf: PDFDocumentProxy; page: PDFPageProxy }>();
  const [fieldsState, setFieldsState] = useState<{ page: PDFPageProxy; list: Field[] }>();
  const [runsState, setRunsState] = useState<{ page: PDFPageProxy; list: Replacement[] }>();
  const [errorPdf, setErrorPdf] = useState<PDFDocumentProxy>();
  const [fieldError, setFieldError] = useState<PDFPageProxy>();
  const [textError, setTextError] = useState<PDFPageProxy>();

  const [loadedPage, setLoadedPage] = useState<PDFPageProxy>();

  const page = pageState?.pdf === pdf ? pageState.page : undefined;
  const fields = page && fieldsState?.page === page ? fieldsState.list : undefined;
  const runs = page && runsState?.page === page ? runsState.list : undefined;
  const error = errorPdf === pdf;
  const annotationError = !!page && (mode === "Fill forms" ? !fields && fieldError === page : !runs && textError === page);
  const loaded = !!page && loadedPage === page;

  useEffect(() => {
    let disposed = false;
    let handle: PDFPageProxy | undefined;
    pdf
      .getPage(number)
      .then((next) => {
        if (disposed) return;
        handle = next;
        const view = next.getViewport({ scale: 1 });
        onMeasure(number, { ratio: view.height / view.width, width: view.width, height: view.height });
        setPageState({ pdf, page: next });
      })
      .catch(() => {
        if (!disposed) setErrorPdf(pdf);
      });
    return () => {
      disposed = true;
      handle?.cleanup();
    };
  }, [pdf, number, onMeasure]);

  useEffect(() => {
    if (!page || !rasterWidth || !layer.current) return;
    const target = layer.current;
    const rotDeg = (((rotation % 4) + 4) % 4) * 90;
    const baseView = page.getViewport({ scale: 1 });
    const view = rotDeg ? page.getViewport({ scale: 1, rotation: (page.rotate + rotDeg) % 360 }) : baseView;
    const scale = canvasScale(
      view.width,
      view.height,
      Math.min(
        (rasterWidth / view.width) * Math.max(1.5, devicePixelRatio),
        Math.sqrt(6000000 / (view.width * view.height)),
      ),
    );
    const viewport = rotDeg
      ? page.getViewport({ scale, rotation: (page.rotate + rotDeg) % 360 })
      : page.getViewport({ scale });
    const w = Math.max(1, Math.round(viewport.width));
    const h = Math.max(1, Math.round(viewport.height));
    const canCache = !rotDeg && annotationMode === undefined;
    const cached = canCache ? takePainting(pdf, number, w, h) : undefined;
    const canvas = cached ?? document.createElement("canvas");
    let task: ReturnType<PDFPageProxy["render"]> | undefined;
    if (!cached) {
      canvas.width = w;
      canvas.height = h;
      task = page.render({
        canvas,
        viewport,
        background: "#fff",
        ...(annotationMode !== undefined ? { annotationMode } : {}),
      });
    }
    let disposed = false;
    (task?.promise ?? Promise.resolve())
      .then(() => {
        if (disposed) return;
        const previous = target.firstElementChild;
        target.replaceChildren(canvas);
        if (previous instanceof HTMLCanvasElement && previous !== canvas) previous.width = previous.height = 0;
        setLoadedPage(page);
      })
      .catch(() => {
        if (!disposed) setErrorPdf(pdf);
      });
    return () => {
      disposed = true;
      if (canCache && !target.isConnected && canvas.parentNode === target) rememberPaint(pdf, number, canvas);
      else {
        task?.cancel();
        // Keep the displayed canvas until its replacement is ready during zoom.
        if (canvas.parentNode !== target) canvas.width = canvas.height = 0;
        if (!target.isConnected) {
          const previous = target.firstElementChild;
          if (previous instanceof HTMLCanvasElement) previous.width = previous.height = 0;
        }
      }
    };
  }, [pdf, page, number, rasterWidth, rotation, annotationMode]);

  const needsFields =
    !hideOverlays && (mode === "Fill forms" || edits.some((e) => e.type === "field"));
  useEffect(() => {
    if (!page || !needsFields || fields) return;
    let disposed = false;
    getFields(page, page.getViewport({ scale: 1 }))
      .then((list) => {
        if (!disposed) setFieldsState({ page, list });
      })
      .catch(() => {
        if (!disposed) setFieldError(page);
      });
    return () => {
      disposed = true;
    };
  }, [page, needsFields, fields]);

  useEffect(() => {
    if (!page || !loaded || (mode !== "Edit text" && mode !== "Read") || runs) return;
    let disposed = false;
    getRuns(pdf, page, page.getViewport({ scale: 1 }))
      .then((list) => {
        if (!disposed) setRunsState({ page, list });
      })
      .catch(() => {
        if (!disposed) setTextError(page);
      });
    return () => {
      disposed = true;
    };
  }, [pdf, page, loaded, mode, runs]);

  if (error) return <span className="pdf-page-message">Couldn’t display page {number}.</span>;
  const view = page?.getViewport({ scale: 1 });
  if (!view) return <LoaderCircle className="spin" />;
  const rotMod = ((rotation % 4) + 4) % 4;
  const displayViewW = rotMod % 2 === 1 ? view.height : view.width;
  const pageEdits = hideOverlays ? [] : edits.filter((e) => e.page === number && e.type !== "field");
  const coverEdits = pageEdits.filter(
    (e): e is Extract<PdfEdit, { type: "replace" | "redact" }> =>
      e.type === "replace" || e.type === "redact",
  );
  const empty =
    mode === "Edit text" ? runs?.length === 0 : mode === "Fill forms" ? fields?.length === 0 : false;
  const pageActiveText = activeText?.page === number ? activeText : undefined;

  return (
    <>
      <div className="pdf-paint" ref={layer} />
      {!loaded && <LoaderCircle className="spin" />}
      {loaded && (
        <>
          {(mode === "Read" || mode === "Edit text") &&
            runs?.map((run, i) => {
              if (
                coverEdits.some(
                  (e) =>
                    run.x + run.w > e.x &&
                    run.x < e.x + e.w &&
                    run.y + run.h > e.y &&
                    run.y < e.y + e.h,
                )
              )
                return null;
                const baseStyle = { ...positioned(run), fontSize: (run.size * width) / displayViewW };
                const rotStyle: CSSProperties = rotMod === 0 ? baseStyle : rotMod === 1 ? {
                  left: `${(1 - run.y) * 100}%`,
                  top: `${run.x * 100}%`,
                  width: `${(run.w * view.width / view.height) * 100}%`,
                  height: `${(run.h * view.height / view.width) * 100}%`,
                  transformOrigin: "top left",
                  transform: "rotate(90deg)",
                  fontSize: baseStyle.fontSize,
                } : rotMod === 2 ? {
                  left: `${(1 - run.x) * 100}%`,
                  top: `${(1 - run.y) * 100}%`,
                  width: `${run.w * 100}%`,
                  height: `${run.h * 100}%`,
                  transformOrigin: "top left",
                  transform: "rotate(180deg)",
                  fontSize: baseStyle.fontSize,
                } : {
                  left: `${run.y * 100}%`,
                  top: `${(1 - run.x) * 100}%`,
                  width: `${(run.w * view.width / view.height) * 100}%`,
                  height: `${(run.h * view.height / view.width) * 100}%`,
                  transformOrigin: "top left",
                  transform: "rotate(270deg)",
                  fontSize: baseStyle.fontSize,
                };
              return mode === "Edit text" ? (
                <button
                  key={i}
                  className="pdf-run"
                  aria-label={"Edit " + run.text}
                  title={run.text}
                  style={rotStyle}
                  onClick={() => open({ edit: run, width: view.width, height: view.height })}
                />
              ) : (
                <span key={i} style={rotStyle} className="pdf-copy">
                  {run.text}
                </span>
              );
            })}
          {needsFields &&
            fields?.map((field) => {
              const index = edits.findIndex((e) => e.type === "field" && e.name === field.name);
              const edited = edits[index];
              if (mode !== "Fill forms" && !edited) return null;
              return (
                <Widget
                  key={field.id}
                  field={field}
                  value={edited?.type === "field" ? edited.value : field.value}
                  change={(value) =>
                    commit(
                      { type: "field", page: number, name: field.name, value },
                      index < 0 ? undefined : index,
                    )
                  }
                  editable={mode === "Fill forms"}
                  width={width}
                  view={view}
                />
              );
            })}
          {pageEdits.map((e) => {
            if (e.type === "field" || e.type === "redact") return null;
            const index = edits.indexOf(e);
            if (pageActiveText?.index === index) return null;
            const style = {
              ...positioned(e),
              color: e.color,
              fontSize: (e.size * width) / view.width,
              "--pdf-fill": e.type === "replace" ? "white" : "transparent",
            } as CSSProperties;
            if (mode === "Add text" && e.type === "text") {
              return (
                <DraggableText
                  key={index}
                  edit={e}
                  width={width}
                  viewWidth={view.width}
                  onMove={(x, y) => commit({ ...e, x, y }, index)}
                  onActivate={() => {
                    onCommitInline();
                    onStartInline({ ...e, index });
                  }}
                />
              );
            }
            return mode === "Edit text" && e.type === "replace" ? (
              <button
                key={index}
                className="pdf-written pdf-run"
                style={style}
                onClick={() => open({ edit: { ...e, type: "replace" }, index, width: view.width, height: view.height })}
                aria-label={"Edit " + e.text}
              >
                {e.text}
              </button>
            ) : mode === "Edit text" && e.type === "text" ? (
              <button
                key={index}
                className="pdf-written pdf-run"
                style={style}
                onClick={() => onStartInline({ ...e, index })}
                aria-label={"Edit " + e.text}
              >
                {e.text}
              </button>
            ) : (
              <span key={index} className="pdf-written" style={style}>
                {e.text}
              </span>
            );
          })}
          {mode === "Add text" && (
            <button
              className="pdf-insert"
              aria-label={"Add text to page " + number}
              onClick={(e) => {
                if (activeText) {
                  onCommitInline();
                  return;
                }
                const box = e.currentTarget.getBoundingClientRect();
                const clickX = e.detail ? clamp((e.clientX - box.left) / box.width) : 0.1;
                const clickY = e.detail ? clamp((e.clientY - box.top) / box.height) : 0.1;
                const size = Math.max(8, Math.round(view.width / 48));
                const minW = Math.min(0.2, 48 / view.width);
                const minH = Math.min(0.2, (size * 1.2) / view.height);
                const x = Math.min(clickX, Math.max(0, 1 - minW));
                const y = Math.min(clickY, Math.max(0, 1 - minH));
                onStartInline({
                  type: "text",
                  text: "",
                  color: "#111111",
                  size,
                  page: number,
                  x,
                  y,
                  w: minW,
                  h: minH,
                });
              }}
            />
          )}
          {mode === "Add text" && pageActiveText && (
            <InlineTextBox
              active={pageActiveText}
              width={width}
              viewWidth={view.width}
              onChange={onChangeInline}
              onCommit={onCommitInline}
              onRemove={onRemoveInline}
            />
          )}
          {pageEdits.map(
            (e, i) => e.type === "redact" && <span key={i} className="pdf-blackout" style={positioned(e)} />,
          )}
          {mode === "Redact" && (
            <RedactionMask
              number={number}
              width={width}
              height={width * view.height / view.width}
              onDraw={(box) => commit({ type: "redact", page: number, ...box })}
            />
          )}
          {(empty || annotationError) && (mode === "Edit text" || mode === "Fill forms") && (
            <p className="pdf-page-note">
              {annotationError
                ? "Couldn’t read this page’s fields or text."
                : mode === "Edit text"
                  ? "No editable text here. Use Add text for scans."
                  : "No editable fields here. Use Add text to fill a printed form."}
            </p>
          )}
          {overlay}
        </>
      )}
    </>
  );
}

function RedactionMask({ number, width, height, onDraw }: {
  number: number;
  width: number;
  height: number;
  onDraw: (box: PdfRect) => void;
}) {
  const [draw, setDraw] = useState<PdfRect>();
  const origin = useRef<{ x: number; y: number } | null>(null);
  function point(e: PointerEvent<HTMLDivElement>) {
    const box = e.currentTarget.getBoundingClientRect();
    return { x: clamp((e.clientX - box.left) / box.width), y: clamp((e.clientY - box.top) / box.height) };
  }
  function selection(e: PointerEvent<HTMLDivElement>) {
    const start = origin.current!;
    const last = point(e);
    return rect(start.x, start.y, last.x, last.y);
  }
  return (
    <div
      className="pdf-mask"
      aria-label={"Redact page " + number}
      onPointerDown={(e) => {
        if (e.button !== 0 || !e.isPrimary) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        origin.current = point(e);
      }}
      onPointerMove={(e) => {
        if (origin.current && e.isPrimary) setDraw(selection(e));
      }}
      onPointerUp={(e) => {
        if (!origin.current || !e.isPrimary) return;
        const box = selection(e);
        origin.current = null;
        setDraw(undefined);
        if (box.w * width >= 2 && box.h * height >= 2) onDraw(box);
      }}
      onLostPointerCapture={() => {
        origin.current = null;
        setDraw(undefined);
      }}
    >
      {draw && <span className="pdf-blackout drawing" style={positioned(draw)} />}
    </div>
  );
}
