import { useCallback, useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { ArrowLeftRight, Eye, FileWarning, LoaderCircle, Maximize2, RotateCcw, ScanSearch } from "lucide-react";
import type { Doc } from "../lib/types";
import { outputFormat, sourceLabel } from "../lib/conversion";
import { formatLabel } from "../lib/format";
import { haptic } from "../lib/haptics";
import { useImageZoom } from "../lib/imageZoom";
import { ImageLightbox } from "./ImageLightbox";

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
    const url = URL.createObjectURL(blob);
    let active = true;
    queueMicrotask(() => {
      if (active) setEntry({ blob, url });
    });
    return () => {
      active = false;
      URL.revokeObjectURL(url);
    };
  }, [blob]);
  return entry?.blob === blob ? entry?.url : undefined;
}

const modes = ["Output", "Compare", "Difference"] as const;
type ViewMode = (typeof modes)[number] | "Original";

export function Specimen({ doc, loupe, onToggleLoupe, diff }: Props) {
  const [mode, setMode] = useState<ViewMode>("Output");
  const [peeking, setPeeking] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [panning, setPanning] = useState(false);
  const [loaded, setLoaded] = useState(0);
  const [lastOutput, setLastOutput] = useState<Blob>();
  const touchMode = useRef(false);
  const tapState = useRef<{
    id: number;
    x: number;
    y: number;
    baseX: number;
    baseY: number;
    moved: boolean;
  } | null>(null);
  const suppressClick = useRef(false);
  const peekTimer = useRef(0);
  const source = useRef<HTMLImageElement>(null);
  const output = useRef<HTMLImageElement>(null);
  const lens = useRef<HTMLCanvasElement>(null);
  const [split, setSplit] = useState(50);
  const pointerValue = useRef({ x: 0.5, y: 0.5 });
  const loupeRaf = useRef(0);
  const { result, info } = doc;

  const activeAfterBlob = doc.error || result?.original ? undefined : result?.blob ?? lastOutput;
  if (activeAfterBlob !== lastOutput) setLastOutput(activeAfterBlob);
  const before = useUrl(info ? doc.file : undefined);
  const after = useUrl(activeAfterBlob);
  const current = after ? (diff ? "Difference" : mode) : "Output";
  const compare = current === "Compare";
  const magnify = loupe && !!after && current !== "Difference";
  const { stage, frameRef, txRef, zoomPct, width, height, scale, clampOffsets, applyTransform } =
    useImageZoom(info, { disabled: expanded || !before, magnify });
  const zoomed = !magnify && zoomPct > 102;
  const canPeek = current === "Output" && !magnify;
  const isPeeking = peeking && canPeek;
  const display = isPeeking ? "Original" : current;
  const failed = doc.error && !info;

  const paintLoupe = useCallback(() => {
    const a = source.current,
      b = output.current,
      canvas = lens.current;
    if (!canvas || !info) return;
    const size = 178;
    const r = size / 2;
    const dpr = Math.min(window.devicePixelRatio || 1, 3);
    const backing = Math.round(size * dpr);
    if (canvas.width !== backing || canvas.height !== backing) {
      canvas.width = backing;
      canvas.height = backing;
    }
    const { x, y } = pointerValue.current;
    const lx = Math.max(0, Math.min(width - size, x * width - r));
    const yOffset = touchMode.current ? 135 : r;
    const ly = Math.max(0, Math.min(height - size, y * height - yOffset));
    canvas.style.transform = `translate(${lx}px, ${ly}px)`;
    if (!a?.naturalWidth || !b?.naturalWidth) return;
    const ctx = canvas.getContext("2d")!;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    const isLight = document.documentElement.dataset.theme === "light";
    const tile = 9;
    ctx.fillStyle = isLight ? "#ededed" : "#3e4254";
    ctx.fillRect(0, 0, size, size);
    ctx.fillStyle = isLight ? "#d0d0d0" : "#303342";
    for (let cy = 0; cy < size; cy += tile) {
      for (let cx = ((cy / tile) % 2) * tile; cx < size; cx += tile * 2) {
        ctx.fillRect(cx, cy, tile, tile);
      }
    }
    const zoom = Math.max(1, 2 * scale);
    for (const [index, img] of [a, b].entries()) {
      ctx.save();
      ctx.beginPath();
      ctx.rect(index * r, 0, r, size);
      ctx.clip();
      const w = info.width * zoom;
      const h = info.height * zoom;
      ctx.drawImage(img, Math.round(r - x * w), Math.round(r - y * h), w, h);
      ctx.restore();
    }
    ctx.fillStyle = "white";
    ctx.fillRect(r - 0.5, 0, 1, size);
  }, [height, info, scale, width]);

  useLayoutEffect(() => () => cancelAnimationFrame(loupeRaf.current), []);

  useEffect(() => {
    if (magnify) paintLoupe();
  }, [magnify, loaded, paintLoupe]);

  const stopPeek = useCallback(() => {
    if (peekTimer.current) {
      window.clearTimeout(peekTimer.current);
      peekTimer.current = 0;
    }
    tapState.current = null;
    setPanning(false);
    setPeeking(false);
  }, []);

  useEffect(() => {
    const end = () => {
      stopPeek();
      if (suppressClick.current) {
        window.setTimeout(() => {
          suppressClick.current = false;
        }, 60);
      }
    };
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
    window.addEventListener("blur", end);
    return () => {
      end();
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      window.removeEventListener("blur", end);
    };
  }, [stopPeek]);

  const updatePointer = (e: PointerEvent<HTMLDivElement>) => {
    if (!width || !height) return;
    touchMode.current = e.pointerType === "touch";
    const rect = e.currentTarget.getBoundingClientRect();
    pointerValue.current = {
      x: Math.max(0, Math.min(1, (e.clientX - rect.left) / width)),
      y: Math.max(0, Math.min(1, (e.clientY - rect.top) / height)),
    };
  };

  return (
    <section className="viewer" aria-label="File preview">
      <div className="view-tools">
        <div className="options" role="group" aria-label="Preview mode">
          {modes.map((m) => (
            <button
              key={m}
              disabled={!after && m !== "Output"}
              aria-pressed={current === m}
              onClick={() => {
                if (current !== m) haptic.tap();
                stopPeek();
                setMode(m);
              }}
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
            onClick={() => {
              haptic.tap();
              stopPeek();
              setMode(current === "Original" ? "Output" : "Original");
            }}
          >
            <Eye size={16} />
            <span>Show original</span>
          </button>
          <button
            className="icon"
            title="Expand preview"
            aria-label="Expand preview"
            disabled={!before || !info}
            onClick={() => {
              haptic.tap();
              stopPeek();
              setExpanded(true);
            }}
          >
            <Maximize2 size={18} />
          </button>
          <button
            className="icon loupe"
            title="Magnifier (L)"
            aria-label="Magnifier"
            aria-pressed={magnify}
            disabled={!after || current === "Difference"}
            onClick={() => {
              haptic.tap();
              onToggleLoupe();
            }}
          >
            <ScanSearch size={19} />
          </button>
        </div>
      </div>
      <div className={`stage${zoomed ? " zoomed" : ""}`} ref={stage}>
        {failed ? (
          <FileWarning size={48} />
        ) : !before || !info ? (
          <LoaderCircle className="spin" size={24} />
        ) : (
          <div
            ref={frameRef}
            className={`frame ${display.toLowerCase()}${after ? " has-output" : ""}${canPeek ? " peekable" : ""}${!magnify && !compare ? " expandable" : ""}${zoomed ? " zoomed" : ""}${panning ? " panning" : ""}`}
            style={{ width, height, touchAction: magnify ? "none" : undefined }}
            onContextMenu={(e) => {
              if (canPeek) e.preventDefault();
            }}
            onPointerDown={(e) => {
              if (magnify && width && height) {
                if (e.pointerType !== "mouse") {
                  try {
                    e.currentTarget.setPointerCapture(e.pointerId);
                  } catch {
                    /* Ignore synthetic events without an active pointer */
                  }
                }
                updatePointer(e);
                paintLoupe();
                return;
              }
              if (compare) return;
              if (e.pointerType === "mouse" && e.button !== 0) return;
              if (txRef.current.scale > 1.02) {
                try {
                  e.currentTarget.setPointerCapture(e.pointerId);
                } catch {
                  /* Ignore synthetic events without an active pointer */
                }
              }
              if (peekTimer.current) window.clearTimeout(peekTimer.current);
              suppressClick.current = false;
              tapState.current = {
                id: e.pointerId,
                x: e.clientX,
                y: e.clientY,
                baseX: txRef.current.x,
                baseY: txRef.current.y,
                moved: false,
              };
              if (canPeek) {
                peekTimer.current = window.setTimeout(() => {
                  peekTimer.current = 0;
                  suppressClick.current = true;
                  setPeeking(true);
                  haptic.tap();
                }, 260);
              }
            }}
            onPointerMove={(e) => {
              if (magnify && width && height) {
                updatePointer(e);
                if (!loupeRaf.current) {
                  loupeRaf.current = requestAnimationFrame(() => {
                    loupeRaf.current = 0;
                    paintLoupe();
                  });
                }
                return;
              }
              const tap = tapState.current;
              if (!tap || tap.id !== e.pointerId) return;
              const dx = e.clientX - tap.x;
              const dy = e.clientY - tap.y;
              const slop = txRef.current.scale > 1.02 && e.pointerType === "mouse" ? 6 : 16;
              if (!tap.moved && Math.hypot(dx, dy) > slop) {
                tap.moved = true;
                suppressClick.current = true;
                if (peekTimer.current) {
                  window.clearTimeout(peekTimer.current);
                  peekTimer.current = 0;
                }
                if (txRef.current.scale > 1.02) setPanning(true);
              }
              if (tap.moved && txRef.current.scale > 1.02 && width && height) {
                const clamped = clampOffsets(tap.baseX + dx, tap.baseY + dy, txRef.current.scale);
                applyTransform(clamped.x, clamped.y, txRef.current.scale, false);
              }
            }}
            onClick={() => {
              if (magnify || compare) return;
              if (suppressClick.current) {
                suppressClick.current = false;
                return;
              }
              haptic.tap();
              setExpanded(true);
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
                className="layer output"
                style={{ clipPath: compare ? `inset(-1px -1px -1px ${split}%)` : undefined }}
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
                <span style={{ opacity: (split - 22) / 4 }} className="badge left" aria-hidden="true">
                  Original
                </span>
                <span style={{ opacity: (78 - split) / 4 }} className="badge right" aria-hidden="true">
                  Output
                </span>
                <div
                  className="split"
                  style={{ transform: `translateX(${(split / 100) * width}px)` }}
                >
                  <ArrowLeftRight />
                </div>
                <input
                  type="range"
                  min="0"
                  max="100"
                  step="0.1"
                  value={split}
                  style={{ touchAction: magnify ? "none" : undefined }}
                  aria-label="Compare original with output"
                  onChange={(e) => {
                    const next = e.currentTarget.valueAsNumber;
                    const nearCenter = Math.abs(split - 50) <= 1.5;
                    const crosses = (split - 50) * (next - 50) <= 0;
                    if (next === 0 || next === 100 || (!nearCenter && (crosses || Math.abs(next - 50) <= 1.5))) {
                      haptic.snap();
                    }
                    setSplit(next);
                  }}
                />
              </>
            )}
            {magnify && <canvas ref={lens} width="178" height="178" className="lens" />}
          </div>
        )}
        {!result && lastOutput && !doc.error && (
          <span className="badge inline-updating" role="status" aria-live="polite">
            <LoaderCircle className="spin" size={12} />
            {doc.progress || "Updating…"}
          </span>
        )}
        {isPeeking && <span className="badge inline-peek">Original</span>}
        {zoomed && !magnify && (
          <button
            type="button"
            className="inline-zoom-pill"
            aria-label={`Reset zoom (${zoomPct}%)`}
            title="Reset zoom (0)"
            onPointerDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              haptic.tap();
              applyTransform(0, 0, 1, true);
            }}
          >
            <span>{zoomPct}%</span>
            <RotateCcw size={12} />
          </button>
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
      {expanded && before && info && (
        <ImageLightbox
          before={before}
          after={after}
          initialMode={current === "Compare" ? "Output" : current}
          title={doc.file.name}
          dimensions={info}
          onClose={() => setExpanded(false)}
        />
      )}
    </section>
  );
}
