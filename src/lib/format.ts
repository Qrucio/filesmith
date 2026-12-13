// Decimal units match upload limits expressed in KB and MB.
export const KB = 1000;
export const MB = 1000 * KB;

export function bytes(n: number): string {
  if (n < KB) return `${n} B`;
  const unit = n >= MB * 1000 ? "GB" : n >= MB ? "MB" : "KB";
  const value = n / { GB: MB * 1000, MB, KB }[unit];
  return `${Number(value.toFixed(value >= 100 ? 0 : value >= 10 ? 1 : 2))} ${unit}`;
}

export function change(from: number, to: number): string {
  if (from === to || !from) return "Same size";
  const pct = Math.abs(to / from - 1) * 100;
  return `${pct < 1 ? "<1" : pct < 100 && pct > 99 ? ">99" : Math.round(pct)}% ${to < from ? "smaller" : "larger"}`;
}

export type SizeUnit = "KB" | "MB";

export function sliderLimit(size: number, percent: number): number | null {
  if (percent === 100 || !size) return null;
  const target = (size * percent) / 100;
  // Round down to readable increments, never coarser than one slider step.
  const step = target >= MB ? MB / 100 : size >= 100 * KB ? KB : size >= 10 * KB ? 100 : size >= KB ? 10 : 1;
  return Math.max(1, Math.floor(target / step) * step);
}

export function parseSize(input: string, defaultUnit?: SizeUnit): number | null {
  const match = input
    .trim()
    .toLowerCase()
    .match(/^((?:\d+([.,]\d+)?|[.,]\d+))\s*(b|kb?|mb?|gb?)?$/);
  if (!match) return null;
  const amount = match[1];
  const grouped = /^[1-9]\d{0,2},\d{3}$/.test(amount);
  const value = amount.replace(",", grouped ? "" : ".");
  const unit = match[3]?.[0] ?? defaultUnit?.[0].toLowerCase() ?? (Number(value) >= 10 ? "k" : "m");
  // Shift decimal digits directly. Binary rounding can drop a byte, e.g.
  // 1.001 KB can otherwise become 1000 when the limit is committed.
  const places = { b: 0, k: 3, m: 6, g: 9 }[unit] ?? 0;
  const [whole, fraction = ""] = value.split(".");
  const size = Number(whole + fraction.slice(0, places).padEnd(places, "0"));
  return Number.isSafeInteger(size) && size > 0 ? size : null;
}

export function formatLabel(f: string): string {
  return f === "webp" ? "WebP" : f.toUpperCase();
}

export function mimeFor(f: string): string {
  return `image/${f}`;
}

export function extFor(f: string): string {
  return f === "jpeg" ? "jpg" : f;
}
