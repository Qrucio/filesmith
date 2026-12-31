import type { PDFDocumentProxy } from "pdfjs-dist/legacy/build/pdf.mjs";

// Retain only finished, detached page paintings. The document proxy scopes
// them to a single revision, including when switching to redacted output.
const paintings = new WeakMap<PDFDocumentProxy, Map<number, HTMLCanvasElement>>();

export function releasePaintings(pdf: PDFDocumentProxy) {
  const cache = paintings.get(pdf);
  if (!cache) return;
  for (const canvas of cache.values()) canvas.width = canvas.height = 0;
  paintings.delete(pdf);
}

export function rememberPaint(pdf: PDFDocumentProxy, number: number, canvas: HTMLCanvasElement) {
  canvas.remove();
  let cache = paintings.get(pdf);
  if (!cache) {
    cache = new Map();
    paintings.set(pdf, cache);
  }
  const previous = cache.get(number);
  if (previous && previous !== canvas) previous.width = previous.height = 0;
  cache.delete(number);
  cache.set(number, canvas);
  let pixels = 0;
  for (const item of cache.values()) pixels += item.width * item.height;
  const limit = innerWidth <= 760 ? 4_000_000 : 12_000_000;
  for (const [key, item] of cache) {
    if (cache.size <= 4 && pixels <= limit) break;
    cache.delete(key);
    pixels -= item.width * item.height;
    item.width = item.height = 0;
  }
}

export function takePainting(pdf: PDFDocumentProxy, number: number, width: number, height: number) {
  const cache = paintings.get(pdf);
  const canvas = cache?.get(number);
  if (!canvas) return;
  cache?.delete(number);
  if (canvas.width === width && canvas.height === height) return canvas;
  canvas.width = canvas.height = 0;
}
