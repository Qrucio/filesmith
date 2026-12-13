// Keep both the worker's OffscreenCanvas and the page renderer within the
// same limits. Test the actual rounded dimensions, especially near 16 MP.
export function fitsCanvas(width: number, height: number) {
  const w = Math.max(1, Math.round(width));
  const h = Math.max(1, Math.round(height));
  return width > 0 && height > 0 && w <= 16_384 && h <= 16_384 && w * h <= 16_777_216;
}

export function canvasScale(width: number, height: number, requested: number) {
  if (fitsCanvas(width * requested, height * requested)) return requested;
  let low = 0;
  let high = requested;
  // A simple area ratio can still round both edges up past the limit.
  for (let i = 0; i < 28; i++) {
    const scale = (low + high) / 2;
    if (fitsCanvas(width * scale, height * scale)) low = scale;
    else high = scale;
  }
  return low;
}

export function rasterDpi(width: number, height: number, dpi: number) {
  const scale = canvasScale(width, height, dpi / 72);
  const safe = scale === dpi / 72 ? dpi : Math.floor(scale * 72);
  if (!safe) throw new Error("This page is too large to rasterize. Use Automatic or reduce the page size.");
  return safe;
}
