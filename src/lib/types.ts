export type Format = "jpeg" | "webp" | "png" | "avif";

export type Verdict = "indistinguishable" | "softened" | "artifacted";

export type MeasureState = "idle" | "estimating" | "measuring" | "measured" | "blocked" | "exempt";

export interface Settings {
  format: Format;
  /** hard ceiling in bytes, null means use the knee */
  ceiling: number | null;
  /** 0..1 encoder quality */
  quality: number;
  /** longest edge in px, null means native */
  maxEdge: number | null;
  /** pdf raster resolution */
  dpi: number;
  /** pinned by the user, excluded from baseline edits */
  pinned: boolean;
  stripMeta: boolean;
}

export interface Measure {
  bytes: number;
  quality: number;
  width: number;
  height: number;
  verdict: Verdict;
  psnr: number;
  dpi?: number;
  /** true when the number is a model, not a real encode */
  estimated?: boolean;
  /** bytes for one page at 150 DPI, measured not modelled */
  pageCost?: number;
  state: MeasureState;
  /** object url of the last real encode */
  url?: string;
  /** set when the ceiling cannot be honored */
  blockedReason?: string;
}

export interface CurvePoint {
  q: number;
  bytes: number;
}

export interface Doc {
  id: string;
  name: string;
  size: number;
  kind: "image" | "pdf";
  width: number;
  height: number;
  pages?: number;
  /** object url of the original */
  url: string;
  bitmap?: ImageBitmap;
  curve?: CurvePoint[];
  settings: Settings;
  measure?: Measure;
  /** pdf only, a tiny render of page one */
  thumb?: string;
  /** format the source arrived in, before any choice */
  sourceFormat?: Format;
  /** kept so a pdf can be re-rendered on save */
  file?: File;
}

export interface Constraint {
  id: string;
  name: string;
  ceiling: number;
  format: Format | "any";
  note: string;
}
