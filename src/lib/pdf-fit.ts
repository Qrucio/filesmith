import type { Settings } from "./types";

const MIN_DPI = 72;
const MIN_QUALITY = 0.35;

export interface RenderedPage {
  jpeg: Blob;
  pxW: number;
  pxH: number;
  ptW: number;
  ptH: number;
}

export interface PdfFit {
  blob: Blob;
  dpi: number;
  quality: number;
  first: RenderedPage;
  blockedReason?: string;
}

/** Keep JPEGs as Blob parts so a large document doesn't need a second byte buffer. */
function buildPdf(pages: RenderedPage[]): Blob {
  const chunks: BlobPart[] = [];
  const offsets: number[] = [0];
  let offset = 0;
  // The PDF syntax emitted here is ASCII, so character counts are byte offsets.
  const push = (part: string | Blob) => {
    chunks.push(part);
    offset += typeof part === "string" ? part.length : part.size;
  };
  const object = (...body: (string | Blob)[]) => {
    const id = offsets.push(offset) - 1;
    push(`${id} 0 obj\n`);
    body.forEach(push);
    push("\nendobj\n");
  };
  push("%PDF-1.4\n%");
  push(new Blob([new Uint8Array([0xe2, 0xe3, 0xcf, 0xd3, 10])]));
  object("<< /Type /Catalog /Pages 2 0 R >>");
  const kids = pages.map((_, i) => `${3 + i * 3} 0 R`).join(" ");
  object(`<< /Type /Pages /Kids [${kids}] /Count ${pages.length} >>`);

  for (const { ptW, ptH, pxW, pxH, jpeg } of pages) {
    const page = offsets.length;
    const stream = `q ${ptW} 0 0 ${ptH} 0 0 cm /Im0 Do Q`;
    object(
      `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${ptW} ${ptH}] /Contents ${page + 1} 0 R ` +
        `/Resources << /XObject << /Im0 ${page + 2} 0 R >> >> >>`,
    );
    object(`<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`);
    object(
      `<< /Type /XObject /Subtype /Image /Width ${pxW} /Height ${pxH} /ColorSpace /DeviceRGB ` +
        `/BitsPerComponent 8 /Filter /DCTDecode /Length ${jpeg.size} >>\nstream\n`,
      jpeg,
      "\nendstream",
    );
  }

  const xrefAt = offset;
  push(`xref\n0 ${offsets.length}\n0000000000 65535 f \n`);
  for (let i = 1; i < offsets.length; i++) push(`${String(offsets[i]).padStart(10, "0")} 00000 n \n`);
  push(`trailer\n<< /Size ${offsets.length} /Root 1 0 R >>\nstartxref\n${xrefAt}\n%%EOF\n`);
  return new Blob(chunks, { type: "application/pdf" });
}

export type EncodePage = (
  index: number,
  dpi: number,
  quality: number,
  signal: AbortSignal,
) => Promise<RenderedPage>;

async function renderPages(
  encode: EncodePage,
  pageCount: number,
  first: RenderedPage | undefined,
  dpi: number,
  quality: number,
  signal: AbortSignal,
  concurrency: number,
  onPage?: (done: number, total: number) => void,
): Promise<RenderedPage[]> {
  const pages = new Array<RenderedPage>(pageCount);
  let done = 0;
  if (first) {
    pages[0] = first;
    done = 1;
    onPage?.(done, pageCount);
  }
  signal.throwIfAborted();
  const start = first ? 2 : 1;
  if (start > pageCount) return pages;
  const run = new AbortController();
  const abort = () => run.abort(signal.reason);
  if (signal.aborted) abort();
  else signal.addEventListener("abort", abort, { once: true });
  let next = start;
  let failed = false;
  let failure: unknown;
  const worker = async () => {
    while (!run.signal.aborted) {
      const index = next++;
      if (index > pageCount) return;
      try {
        const page = await encode(index, dpi, quality, run.signal);
        if (run.signal.aborted) return;
        pages[index - 1] = page;
        onPage?.(++done, pageCount);
      } catch (error) {
        if (!failed) {
          failed = true;
          failure = error;
          run.abort();
        }
        return;
      }
    }
  };
  try {
    const workers = Math.min(Math.max(1, concurrency), pageCount - start + 1);
    await Promise.all(Array.from({ length: workers }, () => worker()));
  } finally {
    signal.removeEventListener("abort", abort);
  }
  signal.throwIfAborted();
  if (failed) throw failure;
  return pages;
}

export async function fitPdf(
  pageCount: number,
  settings: Pick<Settings, "ceiling" | "quality" | "dpi">,
  signal: AbortSignal,
  encode: EncodePage,
  onPage?: (done: number, total: number) => void,
  concurrency = 1,
): Promise<PdfFit> {
  signal.throwIfAborted();
  const { ceiling } = settings;
  const minDpi = Math.min(MIN_DPI, settings.dpi);
  const minQuality = Math.min(MIN_QUALITY, settings.quality);
  let { dpi, quality } = settings;
  const atFloor = () => dpi === minDpi && quality === minQuality;
  const tune = (ratio: number) => {
    // Reduce both dimensions together with JPEG quality. At the DPI floor
    // only the encoder can shrink the page further.
    const nextDpi = Math.min(settings.dpi, Math.max(minDpi, Math.floor(dpi * Math.sqrt(ratio))));
    const residual = ratio / (nextDpi / dpi) ** 1.65;
    const nextQuality = Math.floor(quality * residual * 100) / 100;
    quality = Math.min(settings.quality, Math.max(minQuality, nextQuality));
    dpi = nextDpi;
  };

  // Use page one only to pick the initial settings. A few extra JPEGs here
  // avoid re-encoding an entire scan for each adjustment.
  let sample: RenderedPage | undefined;
  if (ceiling && pageCount > 1) {
    sample = await encode(1, dpi, quality, signal);
    const budget = Math.max(0, ceiling / pageCount - 520);
    for (let i = 0; i < 3 && sample.jpeg.size > budget && !atFloor(); i++) {
      signal.throwIfAborted();
      tune((budget / sample.jpeg.size) * 0.97);
      sample = await encode(1, dpi, quality, signal);
    }
  }

  // Heterogeneous pages can upset the prediction in either direction. Only
  // compare complete files, including page objects and the cross-reference.
  let best: PdfFit | undefined;
  for (let attempt = 0; ; attempt++) {
    const pages = await renderPages(
      encode,
      pageCount,
      attempt ? undefined : sample,
      dpi,
      quality,
      signal,
      concurrency,
      onPage,
    );
    signal.throwIfAborted();
    const blob = buildPdf(pages);
    if (!ceiling || blob.size <= ceiling) {
      const alreadyFits = !!best;
      best = { blob, dpi, quality, first: pages[0] };
      if (
        !ceiling ||
        alreadyFits ||
        blob.size >= ceiling * 0.9 ||
        (dpi === settings.dpi && quality === settings.quality)
      )
        break;
      // A dense cover over blank or text-only pages can leave plenty of room.
      tune((ceiling / blob.size) * 0.95);
      if (dpi === best.dpi && quality === best.quality) break;
    } else if (best) {
      break;
    } else if (atFloor()) {
      best = {
        blob,
        dpi,
        quality,
        first: pages[0],
        blockedReason: `The PDF still exceeds the limit at ${minDpi} DPI. Raise the limit or split the PDF.`,
      };
      break;
    } else if (attempt >= 2) {
      dpi = minDpi;
      quality = minQuality;
    } else {
      tune((ceiling / blob.size) * 0.95);
    }
  }
  return best;
}
