import { useEffect, useRef, useState, type CSSProperties, type PointerEvent } from "react";
import { LoaderCircle } from "lucide-react";
import { Util, type PDFDocumentProxy, type PDFPageProxy } from "pdfjs-dist/legacy/build/pdf.mjs";
import { canvasScale } from "../lib/canvas-limits";
import type { PdfEdit, PdfRect } from "../lib/pdf-edits";

export type Mode = "Read" | "Edit text" | "Add text" | "Fill forms" | "Redact" | "Output";
export type TextEdit = Extract<PdfEdit, { text: string }>;
export type Draft = { edit: TextEdit; index?: number; width: number; height: number };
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
function positioned(r: PdfRect): CSSProperties {
  return { left: r.x * 100 + "%", top: r.y * 100 + "%", width: r.w * 100 + "%", height: r.h * 100 + "%" };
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

async function getRuns(page: PDFPageProxy, view: View) {
  const { items, styles } = await page.getTextContent();
  const runs: TextEdit[] = [];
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

interface Props {
  pdf: PDFDocumentProxy;
  number: number;
  width: number;
  mode: Mode;
  edits: PdfEdit[];
  commit: (edit: PdfEdit, index?: number) => void;
  open: (draft: Draft) => void;
  onMeasure: (n: number, ratio: number) => void;
}

export function PdfPage({ pdf, number, width, mode, edits, commit, open, onMeasure }: Props) {
  const layer = useRef<HTMLDivElement>(null);
  const [page, setPage] = useState<PDFPageProxy>();
  const [fields, setFields] = useState<Field[]>();
  const [runs, setRuns] = useState<TextEdit[]>();
  const [error, setError] = useState(false);
  const [annotationError, setAnnotationError] = useState(false);
  const [draw, setDraw] = useState<PdfRect>();
  const origin = useRef<{ x: number; y: number } | null>(null);
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    let disposed = false;
    let handle: PDFPageProxy | undefined;
    pdf
      .getPage(number)
      .then((next) => {
        if (disposed) return;
        handle = next;
        const view = next.getViewport({ scale: 1 });
        onMeasure(number, view.height / view.width);
        setPage(next);
      })
      .catch(() => {
        if (!disposed) setError(true);
      });
    return () => {
      disposed = true;
      handle?.cleanup();
    };
  }, [pdf, number, onMeasure]);

  useEffect(() => {
    if (!page || !width || !layer.current) return;
    const target = layer.current;
    const view = page.getViewport({ scale: 1 });
    const scale = canvasScale(
      view.width,
      view.height,
      Math.min(
        (width / view.width) * Math.max(1.5, devicePixelRatio),
        Math.sqrt(6000000 / (view.width * view.height)),
      ),
    );
    const viewport = page.getViewport({ scale });
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(viewport.width));
    canvas.height = Math.max(1, Math.round(viewport.height));
    let disposed = false;
    const task = page.render({ canvas, viewport, background: "#fff" });
    task.promise
      .then(() => {
        if (disposed) return;
        target.replaceChildren(canvas);
        setLoaded(true);
      })
      .catch(() => {
        if (!disposed) setError(true);
      });
    return () => {
      disposed = true;
      task.cancel();
      if (!target.isConnected) canvas.width = canvas.height = 0;
    };
  }, [page, width]);

  const needsFields = mode === "Fill forms" || (mode !== "Output" && edits.some((e) => e.type === "field"));
  useEffect(() => {
    if (!page || !needsFields || fields) return;
    let disposed = false;
    getFields(page, page.getViewport({ scale: 1 }))
      .then((list) => {
        if (!disposed) setFields(list);
      })
      .catch(() => {
        if (!disposed) setAnnotationError(true);
      });
    return () => {
      disposed = true;
    };
  }, [page, needsFields, fields]);
  useEffect(() => {
    if (!page || !loaded || (mode !== "Edit text" && mode !== "Read" && mode !== "Output") || runs) return;
    let disposed = false;
    getRuns(page, page.getViewport({ scale: 1 }))
      .then((list) => {
        if (!disposed) setRuns(list);
      })
      .catch(() => {
        if (!disposed) setAnnotationError(true);
      });
    return () => {
      disposed = true;
    };
  }, [page, loaded, mode, runs]);

  if (error) return <span className="pdf-page-message">Couldn’t display page {number}.</span>;
  const view = page?.getViewport({ scale: 1 });
  if (!view) return <LoaderCircle className="spin" />;
  const pageEdits = mode === "Output" ? [] : edits.filter((e) => e.page === number && e.type !== "field");
  function point(e: PointerEvent<HTMLDivElement>) {
    const box = e.currentTarget.getBoundingClientRect();
    return { x: clamp((e.clientX - box.left) / box.width), y: clamp((e.clientY - box.top) / box.height) };
  }
  function selection(e: PointerEvent<HTMLDivElement>) {
    const start = origin.current!;
    const last = point(e);
    return rect(start.x, start.y, last.x, last.y);
  }
  const empty =
    mode === "Edit text" ? runs?.length === 0 : mode === "Fill forms" ? fields?.length === 0 : false;
  return (
    <>
      <div className="pdf-paint" ref={layer} />
      {!loaded && <LoaderCircle className="spin" />}
      {loaded && (
        <>
          {(mode === "Read" || mode === "Output" || mode === "Edit text") &&
            runs?.map((run, i) => {
              if (
                pageEdits.some(
                  (e) =>
                    e.type !== "field" &&
                    e.type !== "text" &&
                    run.x + run.w > e.x &&
                    run.x < e.x + e.w &&
                    run.y + run.h > e.y &&
                    run.y < e.y + e.h,
                )
              )
                return null;
              const style = { ...positioned(run), fontSize: (run.size * width) / view.width };
              return mode === "Edit text" ? (
                <button
                  key={i}
                  className="pdf-run"
                  aria-label={"Edit " + run.text}
                  title={run.text}
                  style={style}
                  onClick={() => open({ edit: run, width: view.width, height: view.height })}
                />
              ) : (
                <span key={i} style={style} className="pdf-copy">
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
            const style = {
              ...positioned(e),
              color: e.color,
              fontSize: (e.size * width) / view.width,
              background: e.type === "replace" ? "white" : "transparent",
            };
            const index = edits.indexOf(e);
            return mode === "Edit text" || mode === "Add text" ? (
              <button
                key={index}
                className="pdf-written pdf-run"
                style={style}
                onClick={() => open({ edit: e, index, width: view.width, height: view.height })}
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
                const box = e.currentTarget.getBoundingClientRect();
                const x = e.detail ? clamp((e.clientX - box.left) / box.width) : 0.1;
                const y = e.detail ? clamp((e.clientY - box.top) / box.height) : 0.1;
                const size = Math.max(6, Math.round(view.width / 48));
                open({
                  width: view.width,
                  height: view.height,
                  edit: {
                    type: "text",
                    text: "",
                    color: "#111111",
                    size,
                    page: number,
                    x,
                    y,
                    w: 1 - x,
                    h: Math.min(1 - y, (1.2 * size) / view.height),
                  },
                });
              }}
            />
          )}
          {pageEdits.map(
            (e, i) => e.type === "redact" && <span key={i} className="pdf-blackout" style={positioned(e)} />,
          )}
          {mode === "Redact" && (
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
                if (box.w * width >= 2 && (box.h * width * view.height) / view.width >= 2)
                  commit({ type: "redact", page: number, ...box });
              }}
              onLostPointerCapture={() => {
                origin.current = null;
                setDraw(undefined);
              }}
            >
              {draw && <span className="pdf-blackout drawing" style={positioned(draw)} />}
            </div>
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
        </>
      )}
    </>
  );
}
