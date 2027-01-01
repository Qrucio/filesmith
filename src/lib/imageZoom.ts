import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react";
import { haptic } from "./haptics";

export const MIN_ZOOM = 1;
export const MAX_ZOOM = 8;

export interface ZoomTransform {
  scale: number;
  x: number;
  y: number;
}

export function clampPanOffsets(
  x: number,
  y: number,
  scale: number,
  baseW: number,
  baseH: number,
  boxW: number,
  boxH: number,
) {
  const maxX = Math.max(0, (baseW * scale - boxW) / 2);
  const maxY = Math.max(0, (baseH * scale - boxH) / 2);
  return {
    x: Math.max(-maxX, Math.min(maxX, x)),
    y: Math.max(-maxY, Math.min(maxY, y)),
  };
}

export function computeZoomAt(
  current: ZoomTransform,
  nextScaleRaw: number,
  rect: DOMRect,
  baseW: number,
  baseH: number,
  boxW: number,
  boxH: number,
  clientX?: number,
  clientY?: number,
): ZoomTransform {
  const clampedScale = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, nextScaleRaw));
  const nextScale = clampedScale < 1.03 ? MIN_ZOOM : clampedScale;
  if (nextScale === MIN_ZOOM) {
    return { scale: MIN_ZOOM, x: 0, y: 0 };
  }
  const cx = clientX !== undefined ? clientX - (rect.left + rect.width / 2) : 0;
  const cy = clientY !== undefined ? clientY - (rect.top + rect.height / 2) : 0;
  const rawX = cx - ((cx - current.x) / current.scale) * nextScale;
  const rawY = cy - ((cy - current.y) / current.scale) * nextScale;
  const clamped = clampPanOffsets(rawX, rawY, nextScale, baseW, baseH, boxW, boxH);
  return { scale: nextScale, x: clamped.x, y: clamped.y };
}

export function useImageZoom(
  dimensions: { width: number; height: number } | undefined,
  { expanded = false, disabled = false, magnify = false } = {},
) {
  const stage = useRef<HTMLDivElement>(null);
  const frameRef = useRef<HTMLDivElement>(null);
  const txRef = useRef<ZoomTransform>({ scale: 1, x: 0, y: 0 });
  const [zoomPct, setZoomPct] = useState(100);
  const [box, setBox] = useState({ w: 0, h: 0 });
  const scale = dimensions ? Math.min(box.w / dimensions.width, box.h / dimensions.height) : 0;
  const width = (dimensions?.width ?? 0) * scale;
  const height = (dimensions?.height ?? 0) * scale;

  function clampOffsets(x: number, y: number, z: number) {
    return clampPanOffsets(x, y, z, width, height, box.w, box.h);
  }

  function paintTransform(x: number, y: number, z: number, animate: boolean) {
    txRef.current = { x, y, scale: z };
    const frame = frameRef.current;
    if (frame) {
      frame.style.transition = animate ? "transform 220ms var(--ease-out)" : "none";
      frame.style.transform =
        z === 1 && !x && !y ? "" : `translate3d(${x}px, ${y}px, 0) scale(${z})`;
    }
  }

  function applyTransform(x: number, y: number, z: number, animate: boolean) {
    paintTransform(x, y, z, animate);
    setZoomPct(Math.round(z * 100));
  }

  function setZoomAt(z: number, clientX?: number, clientY?: number, animate = true) {
    if (!stage.current || !width || !height) return;
    const next = computeZoomAt(txRef.current, z, stage.current.getBoundingClientRect(),
      width, height, box.w, box.h, clientX, clientY);
    if (txRef.current.scale !== next.scale && (next.scale === MIN_ZOOM || next.scale === MAX_ZOOM)) haptic.snap();
    applyTransform(next.x, next.y, next.scale, animate);
  }

  useLayoutEffect(() => {
    const resize = new ResizeObserver(([entry]) =>
      setBox({ w: entry.contentRect.width, h: entry.contentRect.height }),
    );
    resize.observe(stage.current!);
    return () => resize.disconnect();
  }, []);

  if (magnify && zoomPct !== 100) setZoomPct(100);
  const reclamp = useEffectEvent(() => {
    const { scale: z, x, y } = txRef.current;
    if (magnify) return paintTransform(0, 0, 1, false);
    if (z <= 1 || !width || !height) return;
    const next = clampOffsets(x, y, z);
    if (next.x !== x || next.y !== y) paintTransform(next.x, next.y, z, false);
  });
  useLayoutEffect(() => reclamp(), [magnify, width, height, box.w, box.h]);

  const onWheel = useEffectEvent((e: WheelEvent) => {
    if (disabled || magnify || !width || !height) return;
    const atMin = !expanded && txRef.current.scale <= 1.01 && e.deltaY > 0 && !e.ctrlKey;
    if (atMin && (window.innerWidth <= 760 || window.innerHeight <= 520)) return;
    e.preventDefault();
    if (!atMin) setZoomAt(txRef.current.scale * Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : 0.0025)), e.clientX, e.clientY, false);
  });

  const onKeyDown = useEffectEvent((e: KeyboardEvent) => {
    if (disabled || magnify || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
    if (!expanded && document.querySelector("dialog[open]")) return;
    if (e.target instanceof Element && e.target.closest("input, textarea, select, [contenteditable], [role=slider]")) return;
    const z = txRef.current.scale;
    if (z > 1.02 && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(e.key)) {
      const step = e.shiftKey ? 160 : 60;
      const dx = e.key === "ArrowLeft" ? step : e.key === "ArrowRight" ? -step : 0;
      const dy = e.key === "ArrowUp" ? step : e.key === "ArrowDown" ? -step : 0;
      const clamped = clampOffsets(txRef.current.x + dx, txRef.current.y + dy, z);
      if (clamped.x !== txRef.current.x || clamped.y !== txRef.current.y) {
        applyTransform(clamped.x, clamped.y, z, true);
      }
      e.preventDefault();
      return;
    }
    if (e.key === "=" || e.key === "+") setZoomAt(z * 1.4);
    else if (e.key === "-" || e.key === "_") setZoomAt(z / 1.4);
    else if (e.key === "0" && z > 1) setZoomAt(1);
    else return;
    e.preventDefault();
  });

  useEffect(() => {
    const el = stage.current!;
    el.addEventListener("wheel", onWheel, { passive: false });
    window.addEventListener("keydown", onKeyDown);
    return () => {
      el.removeEventListener("wheel", onWheel);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, []);

  return { stage, frameRef, txRef, zoomPct, width, height, scale, clampOffsets, applyTransform, setZoomAt };
}
