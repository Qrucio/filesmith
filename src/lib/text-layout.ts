import type { TextSettings } from "./text.ts";

// Word stores page dimensions in twentieths of a point (1,440 per inch).
export const paper = {
  A4: { width: 11906, height: 16838, label: "210 × 297 mm" },
  Letter: { width: 12240, height: 15840, label: "8.5 × 11 in" },
};
export const margins = [0.5, 0.75, 1] as const;
export const bodySizes = [10, 11, 12, 14] as const;
export const pointSizes = [8, 9, 10, 11, 12, 14, 16, 18, 20, 22, 24, 26, 28, 32, 36, 48, 60, 72];

export function blockSize(size: number, level = 0) {
  return Math.round(size * ([1, 1.9, 1.55, 1.3, 1.2, 1.1, 1][level] ?? 1));
}

export function points(value: unknown) {
  if (typeof value !== "string") return;
  const match = /^(\d+(?:\.\d+)?)(pt|px)$/i.exec(value.trim());
  if (!match) return;
  const size = Math.round(Number(match[1]) * (match[2].toLowerCase() === "px" ? 0.75 : 1) * 2) / 2;
  return size >= 1 && size <= 400 ? size : undefined;
}

export function pageMargin(settings: TextSettings) {
  return settings.format === "docx" ? (settings.margin ?? 0.75) : 0.75;
}
