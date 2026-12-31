import type { PdfRect } from "../lib/pdf-edits";

export function positioned(r: PdfRect) {
  return { left: r.x * 100 + "%", top: r.y * 100 + "%", width: r.w * 100 + "%", height: r.h * 100 + "%" };
}
