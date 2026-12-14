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
