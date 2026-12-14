import { useEffect, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { ArrowLeftRight, FileWarning, LoaderCircle, Maximize2, RotateCcw, ScanSearch } from "lucide-react";
import type { Doc } from "../lib/types";
import { outputFormat, sourceLabel } from "../lib/conversion";
import { formatLabel } from "../lib/format";
import { haptic } from "../lib/haptics";
import { clampPanOffsets, computeZoomAt, MAX_ZOOM, MIN_ZOOM, type ZoomTransform } from "../lib/imageZoom";
import { ImageLightbox, type LightboxMode } from "./ImageLightbox";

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

const modes = ["Original", "Compare", "Output", "Difference"] as const;

export function Specimen({ doc, loupe, onToggleLoupe, diff }: Props) {
  const [mode, setMode] = useState<(typeof modes)[number]>("Compare");
  const [split, setSplit] = useState(50);
  const [draggingSplit, setDraggingSplit] = useState(false);
  const [peeking, setPeeking] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const [zoomPct, setZoomPct] = useState(100);
  const [panning, setPanning] = useState(false);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const pointer = useRef({ x: 0.5, y: 0.5 });
  const touchMode = useRef(false);
  const splitZone = useRef<"center" | "min" | "max" | null>("center");
  const tapState = useRef<{
    id: number;
    x: number;
    y: number;
    baseX: number;
    baseY: number;
    moved: boolean;
    wasPeeking: boolean;
  } | null>(null);
  const txRef = useRef<ZoomTransform>({ scale: 1, x: 0, y: 0 });
  const suppressClick = useRef(false);
  const peekTimer = useRef(0);
  const raf = useRef(0);
  const stage = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLDivElement>(null);
  const source = useRef<HTMLImageElement>(null);
  const output = useRef<HTMLImageElement>(null);
  const lens = useRef<HTMLCanvasElement>(null);
  const { result, info } = doc;
  const frame = info;
  const before = useUrl(info ? doc.file : undefined);
  const after = useUrl(!result?.original ? result?.blob : undefined);
  const current = after ? (diff ? "Difference" : mode) : "Original";
  const compare = current === "Compare";
  const magnify = loupe && !!after && current !== "Difference";
  const zoomed = !magnify && zoomPct > 102;
  const canPeek = current === "Output" && !magnify;
  const isPeeking = peeking && canPeek;
  const display = isPeeking ? "Original" : current;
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
    const yOffset = touchMode.current ? 135 : 89;
    canvas.style.top = Math.max(0, Math.min(height - 178, pointer.current.y * height - yOffset)) + "px";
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
  }, [magnify, info, scale, width, height]);

  const applyTransform = (x: number, y: number, nextScale: number, animate: boolean) => {
    txRef.current = { x, y, scale: nextScale };
    const el = frameRef.current;
    if (el) {
      el.style.transition = animate ? "transform 220ms var(--ease-out)" : "none";
      el.style.transform =
        nextScale === 1 && x === 0 && y === 0 ? "" : `translate3d(${x}px, ${y}px, 0) scale(${nextScale})`;
    }
    setZoomPct(Math.round(nextScale * 100));
  };

  const setZoomAt = (nextScaleRaw: number, clientX?: number, clientY?: number, animate = true) => {
    const el = stage.current;
    if (!el || !width || !height) return;
    const next = computeZoomAt(
      txRef.current,
      nextScaleRaw,
      el.getBoundingClientRect(),
      width,
      height,
      box.w,
      box.h,
      clientX,
      clientY,
    );
    if (next.scale === MIN_ZOOM || next.scale === MAX_ZOOM) {
      if (txRef.current.scale !== next.scale) haptic.snap();
    }
    applyTransform(next.x, next.y, next.scale, animate);
  };

  useLayoutEffect(() => {
    if (magnify) {
      txRef.current = { scale: 1, x: 0, y: 0 };
      if (frameRef.current) {
        frameRef.current.style.transition = "none";
        frameRef.current.style.transform = "";
      }
      queueMicrotask(() => setZoomPct(100));
      return;
    }
    const { scale: z, x, y } = txRef.current;
    if (z <= 1 || !width || !height) return;
    const clamped = clampPanOffsets(x, y, z, width, height, box.w, box.h);
    if (clamped.x !== x || clamped.y !== y) {
      txRef.current = { scale: z, x: clamped.x, y: clamped.y };
      if (frameRef.current) {
        frameRef.current.style.transition = "none";
        frameRef.current.style.transform = `translate3d(${clamped.x}px, ${clamped.y}px, 0) scale(${z})`;
      }
    }
  }, [magnify, box.w, box.h, width, height]);

  const wheelRef = useRef<(e: WheelEvent) => void>(() => {});
  useLayoutEffect(() => {
    wheelRef.current = (e: WheelEvent) => {
      if (expanded || failed || !before || !frame || magnify || !width || !height) return;
      const zoomingOutAtMin = txRef.current.scale <= 1.01 && e.deltaY > 0 && !e.ctrlKey;
      const mobileScroll = window.innerWidth <= 760 || window.innerHeight <= 520;
      if (zoomingOutAtMin && mobileScroll) return;
      e.preventDefault();
      if (zoomingOutAtMin) return;
      const factor = Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0025));
      setZoomAt(txRef.current.scale * factor, e.clientX, e.clientY, false);
    };
  });

  useEffect(() => {
    const el = stage.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => wheelRef.current(e);
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const zoomKeyRef = useRef<(e: globalThis.KeyboardEvent) => void>(() => {});
  useLayoutEffect(() => {
    zoomKeyRef.current = (e: globalThis.KeyboardEvent) => {
      if (expanded || magnify || failed || !before || !frame) return;
      if (document.querySelector("dialog[open]") || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
      if (
        e.target instanceof HTMLElement &&
        e.target.closest("input, textarea, select, [contenteditable], [role=slider]")
      )
        return;
      if (e.key === "=" || e.key === "+") {
        e.preventDefault();
        setZoomAt(txRef.current.scale * 1.4);
      } else if (e.key === "-" || e.key === "_") {
        e.preventDefault();
        setZoomAt(txRef.current.scale / 1.4);
      } else if (e.key === "0" && txRef.current.scale > 1.02) {
        e.preventDefault();
        applyTransform(0, 0, 1, true);
      }
    };
  });

  useEffect(() => {
    const onKeyDown = (e: globalThis.KeyboardEvent) => zoomKeyRef.current(e);
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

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

  const stopPeek = () => {
    if (peekTimer.current) {
      window.clearTimeout(peekTimer.current);
      peekTimer.current = 0;
    }
    tapState.current = null;
    setPanning(false);
    setPeeking(false);
  };

  useEffect(() => {
    const end = () => {
      if (peekTimer.current) {
        window.clearTimeout(peekTimer.current);
        peekTimer.current = 0;
      }
      tapState.current = null;
      setPanning(false);
      setPeeking(false);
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
  }, []);

  const updatePointer = (e: PointerEvent<HTMLDivElement>) => {
    if (!width || !height) return;
    touchMode.current = e.pointerType === "touch";
    const rect = e.currentTarget.getBoundingClientRect();
    pointer.current = {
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
              disabled={!after && m !== "Original"}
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
        <div className="view-actions">
          <button
            className="icon"
            title="Expand preview"
            aria-label="Expand preview"
            disabled={!before || !frame || !!failed}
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
        ) : !before || !frame ? (
          <LoaderCircle className="spin" size={24} />
        ) : (
          <div
            ref={frameRef}
            className={`frame ${display.toLowerCase()}${canPeek ? " peekable" : ""}${!magnify && !compare ? " expandable" : ""}${zoomed ? " zoomed" : ""}${panning ? " panning" : ""}`}
            style={{ width, height, touchAction: magnify ? "none" : undefined }}
            onContextMenu={(e) => {
              if (canPeek || isPeeking) e.preventDefault();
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
                paintRef.current();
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
                wasPeeking: false,
              };
              if (canPeek) {
                peekTimer.current = window.setTimeout(() => {
                  peekTimer.current = 0;
                  if (tapState.current) tapState.current.wasPeeking = true;
                  suppressClick.current = true;
                  setPeeking(true);
                  haptic.tap();
                }, 260);
              }
            }}
            onPointerMove={(e) => {
              if (magnify && width && height) {
                updatePointer(e);
                if (!raf.current) {
                  raf.current = requestAnimationFrame(() => {
                    raf.current = 0;
                    paintRef.current();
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
                const clamped = clampPanOffsets(
                  tap.baseX + dx,
                  tap.baseY + dy,
                  txRef.current.scale,
                  width,
                  height,
                  box.w,
                  box.h,
                );
                txRef.current = { ...txRef.current, x: clamped.x, y: clamped.y };
                if (frameRef.current) {
                  frameRef.current.style.transition = "none";
                  frameRef.current.style.transform = `translate3d(${clamped.x}px, ${clamped.y}px, 0) scale(${txRef.current.scale})`;
                }
              }
            }}
            onPointerUp={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                e.currentTarget.releasePointerCapture(e.pointerId);
              }
            }}
            onPointerCancel={(e) => {
              if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                e.currentTarget.releasePointerCapture(e.pointerId);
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
                  <ArrowLeftRight
                    style={{
                      transform: draggingSplit ? "translate(-50%, -50%) scale(1.12)" : undefined,
                      transition: "transform 140ms cubic-bezier(0.23, 1, 0.32, 1)",
                    }}
                  />
                </div>
                <input
                  type="range"
                  min="0"
                  max="100"
                  step="0.1"
                  value={split}
                  style={{ touchAction: magnify ? "none" : undefined }}
                  aria-label="Compare original with output"
                  onPointerDown={() => {
                    setDraggingSplit(true);
                    splitZone.current =
                      split <= 0 ? "min" : split >= 100 ? "max" : Math.abs(split - 50) <= 1.5 ? "center" : null;
                  }}
                  onPointerUp={() => setDraggingSplit(false)}
                  onPointerCancel={() => setDraggingSplit(false)}
                  onLostPointerCapture={() => setDraggingSplit(false)}
                  onChange={(e) => {
                    const next = Number(e.target.value);
                    const crossedCenter = (split < 50 && next >= 50) || (split > 50 && next <= 50);
                    const zone =
                      next <= 0 ? "min" : next >= 100 ? "max" : Math.abs(next - 50) <= 1.5 ? "center" : null;
                    if ((zone && zone !== splitZone.current) || (crossedCenter && splitZone.current !== "center")) {
                      haptic.snap();
                    }
                    splitZone.current = zone;
                    setSplit(next);
                  }}
                />
              </>
            )}
            {magnify && <canvas ref={lens} width="178" height="178" className="lens" />}
          </div>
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
      {expanded && before && frame && (
        <ImageLightbox
          before={before}
          after={after}
          initialMode={(current === "Compare" ? "Output" : current) as LightboxMode}
          title={doc.file.name}
          dimensions={{ width: frame.width, height: frame.height }}
          onClose={() => setExpanded(false)}
        />
      )}
    </section>
  );
}
