import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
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
    if (!blob) {
      setEntry(undefined);
      return;
    }
    const next = URL.createObjectURL(blob);
    queueMicrotask(() => setEntry({ blob, url: next }));
    return () => {
      window.setTimeout(() => URL.revokeObjectURL(next), 1000);
    };
  }, [blob]);
  return blob ? entry?.url : undefined;
}

const modes = ["Output", "Compare", "Difference"] as const;
type ViewMode = (typeof modes)[number] | "Original";

export function Specimen({ doc, loupe, onToggleLoupe, diff }: Props) {
  const [mode, setMode] = useState<ViewMode>("Output");
  const [box, setBox] = useState({ w: 0, h: 0 });
  const [loaded, setLoaded] = useState(0);
  const [lastOutput, setLastOutput] = useState<Blob>();
  const stage = useRef<HTMLDivElement>(null);
  const source = useRef<HTMLImageElement>(null);
  const output = useRef<HTMLImageElement>(null);
  const outputLayer = useRef<HTMLDivElement>(null);
  const splitLine = useRef<HTMLDivElement>(null);
  const leftBadge = useRef<HTMLSpanElement>(null);
  const rightBadge = useRef<HTMLSpanElement>(null);
  const lens = useRef<HTMLCanvasElement>(null);
  const splitValue = useRef(50);
  const pointerValue = useRef({ x: 0.5, y: 0.5 });
  const wipeRaf = useRef(0);
  const loupeRaf = useRef(0);
  const { result, info } = doc;
  const frame = info;

  useLayoutEffect(() => {
    if (doc.error || result?.original) setLastOutput(undefined);
    else if (result?.blob) setLastOutput(result.blob);
  }, [doc.error, result]);

  const activeAfterBlob = result ? (result.original ? undefined : result.blob) : doc.error ? undefined : lastOutput;
  const before = useUrl(info ? doc.file : undefined);
  const after = useUrl(activeAfterBlob);
  const current = after ? (diff ? "Difference" : mode) : "Output";
  const compare = current === "Compare";
  const magnify = loupe && !!after && current !== "Difference";
  const scale = frame ? Math.min(box.w / frame.width, box.h / frame.height) : 0;
  const width = (frame?.width ?? 0) * scale;
  const height = (frame?.height ?? 0) * scale;
  const failed = doc.error && !info;

  const paintWipe = useCallback(
    (pct: number) => {
      if (outputLayer.current) {
        outputLayer.current.style.clipPath = compare ? `inset(-1px -1px -1px ${pct}%)` : "";
      }
      if (splitLine.current) {
        splitLine.current.style.transform = `translateX(${(pct / 100) * width}px)`;
      }
      if (leftBadge.current) {
        leftBadge.current.style.opacity = String(Math.max(0, Math.min(1, (pct - 22) / 4)));
      }
      if (rightBadge.current) {
        rightBadge.current.style.opacity = String(Math.max(0, Math.min(1, (78 - pct) / 4)));
      }
    },
    [compare, width],
  );

  const paintLoupe = useCallback(() => {
    const a = source.current,
      b = output.current,
      canvas = lens.current;
    if (!canvas || !info) return;
    const { x, y } = pointerValue.current;
    const lx = Math.max(0, Math.min(width - 178, x * width - 89));
    const ly = Math.max(0, Math.min(height - 178, y * height - 89));
    canvas.style.transform = `translate(${lx}px, ${ly}px)`;
    if (!a?.naturalWidth || !b?.naturalWidth) return;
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
      ctx.drawImage(img, Math.round(r - x * w), Math.round(r - y * h), w, h);
      ctx.restore();
    }
    ctx.fillStyle = "white";
    ctx.fillRect(r, 0, 1, r * 2);
  }, [height, info, scale, width]);

  useLayoutEffect(() => {
    const resize = new ResizeObserver(([entry]) =>
      setBox({ w: entry.contentRect.width, h: entry.contentRect.height }),
    );
    resize.observe(stage.current!);
    return () => {
      resize.disconnect();
      cancelAnimationFrame(wipeRaf.current);
      cancelAnimationFrame(loupeRaf.current);
    };
  }, []);

  useLayoutEffect(() => {
    paintWipe(splitValue.current);
  }, [paintWipe]);

  useEffect(() => {
    if (magnify) paintLoupe();
  }, [magnify, loaded, paintLoupe]);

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
            aria-pressed={loupe && !!after}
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
              pointerValue.current = {
                x: Math.max(0, Math.min(1, (e.clientX - rect.left) / width)),
                y: Math.max(0, Math.min(1, (e.clientY - rect.top) / height)),
              };
              if (!loupeRaf.current) {
                loupeRaf.current = requestAnimationFrame(() => {
                  loupeRaf.current = 0;
                  paintLoupe();
                });
              }
            }}
          >
            <div className="layer source">
              <img
                ref={source}
                src={before}
                alt="Original"
                onLoad={() => setLoaded((v) => v + 1)}
                draggable={false}
              />
            </div>
            {after && (
              <div
                ref={outputLayer}
                className="layer output"
                style={{ clipPath: compare ? `inset(-1px -1px -1px ${splitValue.current}%)` : undefined }}
              >
                <img
                  ref={output}
                  src={after}
                  alt="Converted output"
                  onLoad={() => setLoaded((v) => v + 1)}
                  draggable={false}
                />
              </div>
            )}
            {compare && (
              <>
                <span ref={leftBadge} className="badge left" aria-hidden="true">
                  Original
                </span>
                <span ref={rightBadge} className="badge right" aria-hidden="true">
                  Output
                </span>
                <div
                  ref={splitLine}
                  className="split"
                  style={{ transform: `translateX(${(splitValue.current / 100) * width}px)` }}
                >
                  <ArrowLeftRight />
                </div>
                <input
                  type="range"
                  min="0"
                  max="100"
                  step="0.1"
                  defaultValue={50}
                  aria-label="Compare original with output"
                  onChange={(e) => {
                    splitValue.current = Number(e.currentTarget.value);
                    if (!wipeRaf.current) {
                      wipeRaf.current = requestAnimationFrame(() => {
                        wipeRaf.current = 0;
                        paintWipe(splitValue.current);
                      });
                    }
                  }}
                />
              </>
            )}
            {magnify && (
              <canvas
                ref={lens}
                width="178"
                height="178"
                className="lens"
                style={{
                  transform: `translate(${Math.max(0, Math.min(width - 178, pointerValue.current.x * width - 89))}px, ${Math.max(0, Math.min(height - 178, pointerValue.current.y * height - 89))}px)`,
                }}
              />
            )}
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
