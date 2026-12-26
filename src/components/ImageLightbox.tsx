import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { Minus, Plus, RotateCcw, X } from "lucide-react";
import { haptic } from "../lib/haptics";
import { clampPanOffsets, computeZoomAt, MAX_ZOOM, MIN_ZOOM, type ZoomTransform } from "../lib/imageZoom";

export type LightboxMode = "Original" | "Output" | "Difference";

interface Props {
  before: string;
  after?: string;
  initialMode: LightboxMode;
  title: string;
  dimensions: { width: number; height: number };
  onClose: () => void;
}

export function ImageLightbox({ before, after, initialMode, title, dimensions, onClose }: Props) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLDivElement>(null);
  const zoomBadgeRef = useRef<HTMLSpanElement>(null);

  const [mode, setMode] = useState<LightboxMode>(after ? initialMode : "Original");
  const [peeking, setPeeking] = useState(false);
  const [zoomed, setZoomed] = useState(false);
  const [zoomPct, setZoomPct] = useState(100);
  const [stageBox, setStageBox] = useState({ w: 0, h: 0 });

  const txRef = useRef<ZoomTransform>({ scale: 1, x: 0, y: 0 });
  const pointersRef = useRef<Map<number, { x: number; y: number }>>(new Map());
  const singleStartRef = useRef<{
    id: number;
    x: number;
    y: number;
    baseX: number;
    baseY: number;
    moved: boolean;
    wasPinch: boolean;
    wasPeeking: boolean;
    lastY: number;
    lastT: number;
    vy: number;
    dismissY: number;
  } | null>(null);
  const pinchRef = useRef<{
    dist: number;
    midX: number;
    midY: number;
    scale: number;
    x: number;
    y: number;
  } | null>(null);
  const holdTimerRef = useRef(0);
  const lastTapRef = useRef<{ time: number; x: number; y: number } | null>(null);
  const skipBackdropClickRef = useRef(false);

  const activeMode: LightboxMode = after ? mode : "Original";
  const canPeek = activeMode === "Output" && !!after;
  const isPeeking = peeking && canPeek;
  const displayMode = isPeeking ? "Original" : activeMode;

  const fitScale = stageBox.w && stageBox.h ? Math.min(stageBox.w / dimensions.width, stageBox.h / dimensions.height) : 0;
  const baseW = dimensions.width * fitScale;
  const baseH = dimensions.height * fitScale;

  useEffect(() => {
    dialogRef.current?.showModal();
  }, []);

  useLayoutEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(([entry]) => {
      setStageBox({ w: entry.contentRect.width, h: entry.contentRect.height });
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const clampOffsets = (x: number, y: number, scale: number) =>
    clampPanOffsets(x, y, scale, baseW, baseH, stageBox.w, stageBox.h);

  const syncZoomUi = (scale: number) => {
    const pct = Math.round(scale * 100);
    if (zoomBadgeRef.current) zoomBadgeRef.current.textContent = `${pct}%`;
    setZoomPct(pct);
    setZoomed(scale > 1.02);
  };

  const applyTransform = (x: number, y: number, scale: number, animate: boolean) => {
    txRef.current = { x, y, scale };
    const frame = frameRef.current;
    if (frame) {
      frame.style.transition = animate ? "transform 220ms var(--ease-out)" : "none";
      frame.style.transform = `translate3d(${x}px, ${y}px, 0) scale(${scale})`;
    }
    if (zoomBadgeRef.current) {
      zoomBadgeRef.current.textContent = `${Math.round(scale * 100)}%`;
    }
  };

  const setZoomAt = (nextScaleRaw: number, clientX?: number, clientY?: number, animate = true) => {
    const stage = stageRef.current;
    if (!stage) return;
    const next = computeZoomAt(
      txRef.current,
      nextScaleRaw,
      stage.getBoundingClientRect(),
      baseW,
      baseH,
      stageBox.w,
      stageBox.h,
      clientX,
      clientY,
    );
    if (next.scale === MIN_ZOOM || next.scale === MAX_ZOOM) {
      if (txRef.current.scale !== next.scale) haptic.snap();
    }
    applyTransform(next.x, next.y, next.scale, animate);
    syncZoomUi(next.scale);
  };

  const clearHold = () => {
    if (holdTimerRef.current) {
      window.clearTimeout(holdTimerRef.current);
      holdTimerRef.current = 0;
    }
  };

  const onKeyDown = useEffectEvent((e: KeyboardEvent) => {
    if (e.key === " " && canPeek) {
      e.preventDefault();
      setPeeking(true);
    } else if (e.key === "=" || e.key === "+") {
      e.preventDefault();
      setZoomAt(txRef.current.scale * 1.4);
    } else if (e.key === "-" || e.key === "_") {
      e.preventDefault();
      setZoomAt(txRef.current.scale / 1.4);
    } else if (e.key === "0") {
      e.preventDefault();
      setZoomAt(1);
    }
  });
  const onKeyUp = useEffectEvent((e: KeyboardEvent) => {
    if (e.key === " ") setPeeking(false);
  });
  const onBlur = useEffectEvent(() => {
    clearHold();
    setPeeking(false);
  });
  useEffect(() => {
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      clearHold();
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  const onPointerDown = (e: PointerEvent<HTMLDivElement>) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    try {
      e.currentTarget.setPointerCapture(e.pointerId);
    } catch {
      /* Ignore synthetic pointer events */
    }
    pointersRef.current.set(e.pointerId, { x: e.clientX, y: e.clientY });

    if (pointersRef.current.size === 1) {
      singleStartRef.current = {
        id: e.pointerId,
        x: e.clientX,
        y: e.clientY,
        baseX: txRef.current.x,
        baseY: txRef.current.y,
        moved: false,
        wasPinch: false,
        wasPeeking: false,
        lastY: e.clientY,
        lastT: performance.now(),
        vy: 0,
        dismissY: 0,
      };
      pinchRef.current = null;
      clearHold();
      if (canPeek) {
        holdTimerRef.current = window.setTimeout(() => {
          holdTimerRef.current = 0;
          if (singleStartRef.current) singleStartRef.current.wasPeeking = true;
          setPeeking(true);
          haptic.tap();
        }, 260);
      }
    } else if (pointersRef.current.size === 2) {
      clearHold();
      setPeeking(false);
      if (singleStartRef.current) singleStartRef.current.wasPinch = true;
      const pts = Array.from(pointersRef.current.values());
      const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
      const midX = (pts[0].x + pts[1].x) / 2;
      const midY = (pts[0].y + pts[1].y) / 2;
      pinchRef.current = {
        dist,
        midX,
        midY,
        scale: txRef.current.scale,
        x: txRef.current.x,
        y: txRef.current.y,
      };
    }
  };

  const onPointerMove = (e: PointerEvent<HTMLDivElement>) => {
    if (!pointersRef.current.has(e.pointerId)) return;
    pointersRef.current.set(e.pointerId, { x: e.clientX, y: e.clientY });

    if (pointersRef.current.size === 2 && pinchRef.current && stageRef.current) {
      const pts = Array.from(pointersRef.current.values());
      const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
      const midX = (pts[0].x + pts[1].x) / 2;
      const midY = (pts[0].y + pts[1].y) / 2;
      const p = pinchRef.current;
      const rawScale = p.scale * (dist / p.dist);
      const nextScale = Math.max(0.8, Math.min(MAX_ZOOM, rawScale));
      const rect = stageRef.current.getBoundingClientRect();
      const cx = midX - (rect.left + rect.width / 2);
      const cy = midY - (rect.top + rect.height / 2);
      const origCx = p.midX - (rect.left + rect.width / 2);
      const origCy = p.midY - (rect.top + rect.height / 2);
      const nextX = cx - ((origCx - p.x) / p.scale) * nextScale;
      const nextY = cy - ((origCy - p.y) / p.scale) * nextScale;
      applyTransform(nextX, nextY, nextScale, false);
      return;
    }

    const s = singleStartRef.current;
    if (pointersRef.current.size !== 1 || !s || s.id !== e.pointerId) return;
    const dx = e.clientX - s.x;
    const dy = e.clientY - s.y;
    const slop = e.pointerType === "mouse" ? 6 : 14;
    if (!s.moved && Math.hypot(dx, dy) > slop) {
      s.moved = true;
      clearHold();
    }
    if (!s.moved) return;

    if (txRef.current.scale > 1.02) {
      const clamped = clampOffsets(s.baseX + dx, s.baseY + dy, txRef.current.scale);
      const overX = s.baseX + dx - clamped.x;
      const overY = s.baseY + dy - clamped.y;
      applyTransform(clamped.x + overX * 0.25, clamped.y + overY * 0.25, txRef.current.scale, false);
    } else if (e.pointerType !== "mouse" && !s.wasPeeking && dy > 0 && Math.abs(dy) > Math.abs(dx)) {
      const now = performance.now();
      const dt = now - s.lastT;
      if (dt > 0) s.vy = (e.clientY - s.lastY) / dt;
      s.lastY = e.clientY;
      s.lastT = now;
      s.dismissY = dy;
      const frame = frameRef.current;
      if (frame) {
        const shrink = Math.max(0.9, 1 - dy / 1800);
        frame.style.transition = "none";
        frame.style.transform = `translate3d(0, ${dy}px, 0) scale(${shrink})`;
      }
      if (dialogRef.current) {
        dialogRef.current.style.background = `rgba(7, 8, 10, ${Math.max(0.35, 0.96 - dy / 500)})`;
      }
    }
  };

  const onPointerEnd = (e: PointerEvent<HTMLDivElement>) => {
    if (e.currentTarget.hasPointerCapture(e.pointerId)) {
      e.currentTarget.releasePointerCapture(e.pointerId);
    }
    pointersRef.current.delete(e.pointerId);

    if (pointersRef.current.size === 1) {
      pinchRef.current = null;
      const [remId, remPos] = Array.from(pointersRef.current.entries())[0];
      singleStartRef.current = {
        id: remId,
        x: remPos.x,
        y: remPos.y,
        baseX: txRef.current.x,
        baseY: txRef.current.y,
        moved: true,
        wasPinch: true,
        wasPeeking: false,
        lastY: remPos.y,
        lastT: performance.now(),
        vy: 0,
        dismissY: 0,
      };
      return;
    }

    if (pointersRef.current.size > 0) return;

    clearHold();
    setPeeking(false);
    pinchRef.current = null;
    const s = singleStartRef.current;
    singleStartRef.current = null;
    if (s?.wasPeeking || s?.wasPinch || s?.moved) {
      skipBackdropClickRef.current = true;
    }

    if (dialogRef.current) dialogRef.current.style.background = "";

    if (s && s.dismissY > 0) {
      if (e.type === "pointerup" && (s.dismissY > 96 || s.vy > 0.45)) {
        haptic.snap();
        dialogRef.current?.close();
        return;
      }
      applyTransform(0, 0, 1, true);
      syncZoomUi(1);
      return;
    }

    if (txRef.current.scale < 1) {
      applyTransform(0, 0, 1, true);
      syncZoomUi(1);
      return;
    }

    if (txRef.current.scale > 1.02) {
      const clamped = clampOffsets(txRef.current.x, txRef.current.y, txRef.current.scale);
      if (clamped.x !== txRef.current.x || clamped.y !== txRef.current.y) {
        applyTransform(clamped.x, clamped.y, txRef.current.scale, true);
      }
      syncZoomUi(txRef.current.scale);
      return;
    }

    if (s && !s.moved && !s.wasPinch && !s.wasPeeking && e.type === "pointerup") {
      const now = performance.now();
      const prev = lastTapRef.current;
      if (prev && now - prev.time < 280 && Math.hypot(e.clientX - prev.x, e.clientY - prev.y) < 32) {
        lastTapRef.current = null;
        haptic.tap();
        setZoomAt(txRef.current.scale > 1.2 ? 1 : 2.5, e.clientX, e.clientY, true);
      } else {
        lastTapRef.current = { time: now, x: e.clientX, y: e.clientY };
      }
    }
  };

  const wheelRef = useRef<(e: WheelEvent) => void>(() => {});
  useLayoutEffect(() => {
    wheelRef.current = (e: WheelEvent) => {
      e.preventDefault();
      const factor = Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0025));
      setZoomAt(txRef.current.scale * factor, e.clientX, e.clientY, false);
    };
  });

  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => wheelRef.current(e);
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const visibleModes: LightboxMode[] = after ? ["Original", "Output", "Difference"] : ["Original"];

  return (
    <dialog
      ref={dialogRef}
      className="lightbox"
      aria-label={`Expanded preview: ${title}`}
      onClose={onClose}
    >
      <div className="lightbox-bar">
        <div className="lightbox-meta">
          <strong className="truncate">{title}</strong>
          <span ref={zoomBadgeRef} className="lightbox-zoom-pill">
            {zoomPct}%
          </span>
        </div>
        {after && (
          <div className="options lightbox-modes" role="group" aria-label="Expanded view mode">
            {visibleModes.map((m) => (
              <button
                key={m}
                type="button"
                aria-pressed={activeMode === m}
                onClick={() => {
                  if (activeMode !== m) haptic.tap();
                  setPeeking(false);
                  setMode(m);
                }}
              >
                {m}
              </button>
            ))}
          </div>
        )}
        <div className="lightbox-controls">
          <button
            type="button"
            className="icon"
            aria-label="Zoom out"
            title="Zoom out (-)"
            disabled={zoomPct <= 100}
            onClick={() => {
              haptic.tap();
              setZoomAt(txRef.current.scale / 1.5);
            }}
          >
            <Minus size={18} />
          </button>
          <button
            type="button"
            className="icon"
            aria-label="Reset zoom"
            title="Reset zoom (0)"
            disabled={!zoomed}
            onClick={() => {
              haptic.tap();
              setZoomAt(1);
            }}
          >
            <RotateCcw size={16} />
          </button>
          <button
            type="button"
            className="icon"
            aria-label="Zoom in"
            title="Zoom in (+)"
            disabled={zoomPct >= MAX_ZOOM * 100}
            onClick={() => {
              haptic.tap();
              setZoomAt(txRef.current.scale * 1.5);
            }}
          >
            <Plus size={18} />
          </button>
          <button
            type="button"
            className="icon lightbox-close"
            aria-label="Close expanded preview"
            title="Close (Esc)"
            onClick={() => {
              haptic.tap();
              dialogRef.current?.close();
            }}
          >
            <X size={20} />
          </button>
        </div>
      </div>

      <div
        ref={stageRef}
        className="lightbox-stage"
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerEnd}
        onPointerCancel={onPointerEnd}
        onContextMenu={(e) => e.preventDefault()}
        onClick={(e) => {
          const skip = skipBackdropClickRef.current;
          skipBackdropClickRef.current = false;
          if (!skip && e.target === stageRef.current && !zoomed) {
            dialogRef.current?.close();
          }
        }}
      >
        <div
          ref={frameRef}
          className={`frame lightbox-frame ${displayMode.toLowerCase()}${canPeek ? " peekable" : ""}`}
          style={{ width: baseW, height: baseH }}
        >
          <div className="layer source">
            <img src={before} alt="Original" draggable={false} />
          </div>
          {after && (
            <div className="layer output">
              <img src={after} alt="Converted output" draggable={false} />
            </div>
          )}
        </div>

        {isPeeking && <span className="badge lightbox-peek">Original</span>}
      </div>

      <div className="lightbox-hint">
        {canPeek
          ? "Hold image for original · Scroll, pinch, or double-click to zoom"
          : "Scroll, pinch, or double-click to zoom"}
      </div>
    </dialog>
  );
}
