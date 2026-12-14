import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ArrowLeftRight, Eye, FileWarning, LoaderCircle, ScanSearch } from "lucide-react";
import type { Doc } from "../lib/types";
import { outputFormat, sourceLabel } from "../lib/conversion";
import { formatLabel } from "../lib/format";

interface Props {
  doc: Doc;
  loupe: boolean;
  onToggleLoupe: () => void;
  diff: boolean;
}

function useUrl(blob?: Blob) {
  const [entry, setEntry] = useState<{ blob: Blob; url: string }>();
  useLayoutEffect(() => {
    if (!blob) return;
    const next = URL.createObjectURL(blob);
    queueMicrotask(() => setEntry({ blob, url: next }));
    return () => URL.revokeObjectURL(next);
  }, [blob]);
  return entry && entry.blob === blob ? entry.url : undefined;
}

const modes = ["Output", "Compare", "Difference"] as const;
type ViewMode = (typeof modes)[number] | "Original";

export function Specimen({ doc, loupe, onToggleLoupe, diff }: Props) {
  const [mode, setMode] = useState<ViewMode>("Output");
  const [split, setSplit] = useState(50);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const pointer = useRef({ x: 0.5, y: 0.5 });
  const raf = useRef(0);
  const stage = useRef<HTMLDivElement>(null);
  const source = useRef<HTMLImageElement>(null);
  const output = useRef<HTMLImageElement>(null);
  const lens = useRef<HTMLCanvasElement>(null);
  const { result, info } = doc;
  const frame = info;
  const before = useUrl(info ? doc.file : undefined);
  const after = useUrl(!result?.original ? result?.blob : undefined);
  const current = after ? (diff ? "Difference" : mode) : "Output";
  const compare = current === "Compare";
  const magnify = loupe && !!after && current !== "Difference";
  const scale = frame ? Math.min(box.w / frame.width, box.h / frame.height) : 0;
  const width = (frame?.width ?? 0) * scale;
  const height = (frame?.height ?? 0) * scale;
  const failed = doc.error && !info;

  useLayoutEffect(() => {
    const resize = new ResizeObserver(([entry]) =>
      setBox({ w: entry.contentRect.width, h: entry.contentRect.height }),
    );
    resize.observe(stage.current!);
    return () => resize.disconnect();
  }, []);

  const paintRef = useRef<() => void>(() => {});
  const paintLens = () => {
    const a = source.current,
      b = output.current,
      canvas = lens.current;
    if (!canvas || !width || !height) return;
    canvas.style.left = Math.max(0, Math.min(width - 178, pointer.current.x * width - 89)) + "px";
    canvas.style.top = Math.max(0, Math.min(height - 178, pointer.current.y * height - 89)) + "px";
    if (!a?.naturalWidth || !b?.naturalWidth || !info) return;
    const ctx = canvas.getContext("2d")!;
    const r = canvas.width / 2;
    ctx.fillStyle = "#777";
    ctx.fillRect(0, 0, r * 2, r * 2);
    const zoom = Math.max(1, 2 * scale);
    for (const [index, img] of [a, b].entries()) {
      ctx.save();
      ctx.beginPath();
      ctx.rect(index * r, 0, r, r * 2);
      ctx.clip();
      const w = info.width * zoom;
      const h = info.height * zoom;
      ctx.drawImage(
        img,
        Math.round(r - pointer.current.x * w),
        Math.round(r - pointer.current.y * h),
        w,
        h,
      );
      ctx.restore();
    }
    ctx.fillStyle = "white";
    ctx.fillRect(r, 0, 1, r * 2);
  };
  useLayoutEffect(() => {
    paintRef.current = paintLens;
  });
  useLayoutEffect(() => {
    paintRef.current();
  }, [magnify, info, scale, width, height, before, after]);

  useEffect(() => {
    if (!magnify && raf.current) {
      cancelAnimationFrame(raf.current);
      raf.current = 0;
    }
    return () => {
      if (raf.current) {
        cancelAnimationFrame(raf.current);
        raf.current = 0;
      }
    };
  }, [magnify]);

  return (
    <section className="viewer" aria-label="File preview">
      <div className="view-tools">
        <div className="options" role="group" aria-label="Preview mode">
          {modes.map((m) => (
            <button
              key={m}
              disabled={!after && m !== "Output"}
              aria-pressed={current === m}
              onClick={() => setMode(m)}
            >
              {m}
            </button>
          ))}
        </div>
        <div className="view-tools-right">
          <button
            className="quiet show-original"
            aria-label="Show original"
            title="Show original image"
            aria-pressed={current === "Original"}
            disabled={!after}
            onClick={() => setMode(current === "Original" ? "Output" : "Original")}
          >
            <Eye size={16} />
            <span>Show original</span>
          </button>
          <button
            className="icon loupe"
            title="Magnifier (L)"
            aria-label="Magnifier"
            aria-pressed={magnify}
            disabled={!after || current === "Difference"}
            onClick={onToggleLoupe}
          >
            <ScanSearch size={19} />
          </button>
        </div>
      </div>
      <div className="stage" ref={stage}>
        {failed ? (
          <FileWarning size={48} />
        ) : !before || !frame ? (
          <LoaderCircle className="spin" size={24} />
        ) : (
          <div
            className={`frame ${current.toLowerCase()}${after ? " has-output" : ""}`}
            style={{ width, height }}
            onPointerMove={(e) => {
              if (!magnify || !width || !height) return;
              const rect = e.currentTarget.getBoundingClientRect();
              pointer.current = { x: (e.clientX - rect.left) / width, y: (e.clientY - rect.top) / height };
              if (!raf.current) {
                raf.current = requestAnimationFrame(() => {
                  raf.current = 0;
                  paintRef.current();
                });
              }
            }}
          >
            <div className="layer source">
              <img
                ref={source}
                src={before}
                alt="Original"
                onLoad={() => paintRef.current()}
                draggable={false}
              />
            </div>
            {after && (
              <div
                className="layer output"
                style={{ clipPath: compare ? `inset(-1px -1px -1px ${split}%)` : undefined }}
              >
                <img
                  ref={output}
                  src={after}
                  alt="Converted output"
                  onLoad={() => paintRef.current()}
                  draggable={false}
                />
              </div>
            )}
            {compare && (
              <>
                {split > 24 && <span className="badge left">Original</span>}
                {split < 76 && <span className="badge right">Output</span>}
                <div className="split" style={{ left: `${split}%` }}>
                  <ArrowLeftRight />
                </div>
                <input
                  type="range"
                  min="0"
                  max="100"
                  step="0.1"
                  value={split}
                  aria-label="Compare original with output"
                  onChange={(e) => setSplit(Number(e.target.value))}
                />
              </>
            )}
            {magnify && <canvas ref={lens} width="178" height="178" className="lens" />}
          </div>
        )}
      </div>
      <div className="view-details">
        {failed ? (
          <span>Preview unavailable</span>
        ) : (
          info && (
            <>
              <span>
                {sourceLabel(doc)} · {info.width} × {info.height} px
              </span>
              {!result && doc.progress ? (
                <span className="preview-progress" aria-hidden="true">{doc.progress}</span>
              ) : current === "Difference" ? (
                <span>Differences amplified 8×</span>
              ) : magnify ? (
                <span>Original on left · Output on right</span>
              ) : !result?.original && after && result?.psnr !== undefined ? (
                <span title="Peak signal-to-noise ratio, sampled at output resolution">
                  {formatLabel(outputFormat(doc))} ·{" "}
                  {Number.isFinite(result.psnr) ? `${result.psnr.toFixed(1)} dB PSNR` : "Identical samples"}
                </span>
              ) : null}
            </>
          )
        )}
      </div>
    </section>
  );
}
