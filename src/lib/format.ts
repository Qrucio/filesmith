export const KB = 1024;
export const MB = 1024 * 1024;

export function splitBytes(n: number): { value: string; unit: string } {
  if (n >= MB) return { value: trim(n / MB), unit: "MB" };
  if (n >= KB) return { value: trim(n / KB), unit: "KB" };
  return { value: String(Math.round(n)), unit: "B" };
}

function trim(n: number) {
  // If value is negligibly close to nearest integer (e.g. 99.9 vs 100, 149.9 vs 150), round off
  const rounded = Math.round(n);
  if (Math.abs(n - rounded) <= 0.15 && rounded >= 10) {
    return String(rounded);
  }
  const digits = n >= 100 ? 0 : n >= 10 ? 1 : 2;
  const formatted = n.toFixed(digits);
  if (formatted.endsWith(".0")) return formatted.slice(0, -2);
  if (formatted.endsWith(".00")) return formatted.slice(0, -3);
  return formatted;
}

export function snapSize(bytes: number, maxBytes: number): number {
  if (bytes >= maxBytes) return maxBytes;
  if (bytes <= 25 * 1024) {
    return Math.max(1024, Math.round(bytes / 1024) * 1024);
  }
  if (bytes <= 200 * 1024) {
    return Math.round(bytes / (5 * 1024)) * (5 * 1024);
  }
  if (bytes <= 1024 * 1024) {
    return Math.round(bytes / (25 * 1024)) * (25 * 1024);
  }
  if (bytes <= 5 * 1024 * 1024) {
    return Math.round(bytes / (100 * 1024)) * (100 * 1024);
  }
  if (bytes <= 20 * 1024 * 1024) {
    return Math.round(bytes / (500 * 1024)) * (500 * 1024);
  }
  return Math.round(bytes / MB) * MB;
}

export function bytes(n: number): string {
  const s = splitBytes(n);
  return `${s.value} ${s.unit}`;
}

export function bytesCompact(n: number): string {
  const s = splitBytes(n);
  return `${s.value} ${s.unit}`;
}

export function deltaPct(from: number, to: number): number {
  if (from <= 0) return 0;
  return Math.round(((to - from) / from) * 100);
}

export function pctText(from: number, to: number): string {
  const d = deltaPct(from, to);
  if (d === 0) return "same size";
  return d > 0 ? `+${d}%` : `${d}%`;
}

export function parseSize(input: string): number | null {
  const m = input.trim().toLowerCase().match(/^([\d.,]+)\s*(b|kb|k|mb|m|gb|g)?$/);
  if (!m) return null;
  const value = Number(m[1].replace(",", "."));
  if (!Number.isFinite(value) || value <= 0) return null;
  const unit = m[2] ?? "";
  if (unit.startsWith("g")) return Math.round(value * 1024 * MB);
  if (unit.startsWith("m")) return Math.round(value * MB);
  if (unit.startsWith("k")) return Math.round(value * KB);
  if (unit.startsWith("b")) return Math.round(value);
  // Default when unit omitted: >= 10 -> KB, < 10 -> MB
  return Math.round(value >= 10 ? value * KB : value * MB);
}

export function formatLabel(f: string): string {
  switch (f) {
    case "jpeg":
      return "JPEG";
    case "webp":
      return "WebP";
    case "png":
      return "PNG";
    case "avif":
      return "AVIF";
    default:
      return f.toUpperCase();
  }
}

export function mimeFor(f: string): string {
  return f === "jpeg" ? "image/jpeg" : `image/${f}`;
}

export function extFor(f: string): string {
  return f === "jpeg" ? "jpg" : f;
}

export function megapixels(w: number, h: number): string {
  return `${((w * h) / 1e6).toFixed(1)} MP`;
}
