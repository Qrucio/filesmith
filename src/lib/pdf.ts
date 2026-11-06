import * as pdfjs from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";

pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;

export interface PdfInfo {
  pages: number;
  thumb: string;
  width: number;
  height: number;
  /** mean edge energy across sampled pages, 0..1 */
  density: number;
}

export async function inspectPdf(file: File): Promise<PdfInfo> {
  const data = new Uint8Array(await file.arrayBuffer());
  const pdf = await pdfjs.getDocument({ data, isEvalSupported: false }).promise;
  const count = pdf.numPages;
  const sample = Math.min(count, 5);
  const step = Math.max(1, Math.floor(count / sample));

  let density = 0;
  let thumb = "";
  let width = 0;
  let height = 0;

  for (let i = 1; i <= count && i <= sample * step; i += step) {
    const page = await pdf.getPage(i);
    const base = page.getViewport({ scale: 1 });
    if (!width) {
      width = Math.round(base.width);
      height = Math.round(base.height);
    }
    const viewport = page.getViewport({ scale: 0.35 });
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(viewport.width));
    canvas.height = Math.max(1, Math.round(viewport.height));
    const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    await page.render({ canvasContext: ctx, viewport }).promise;

    if (!thumb) {
      const big = document.createElement("canvas");
      big.width = Math.max(1, Math.round(base.width * 0.5));
      big.height = Math.max(1, Math.round(base.height * 0.5));
      const bctx = big.getContext("2d")!;
      bctx.fillStyle = "#fff";
      bctx.fillRect(0, 0, big.width, big.height);
      const vp2 = page.getViewport({ scale: 0.5 });
      await page.render({ canvasContext: bctx, viewport: vp2 }).promise;
      thumb = big.toDataURL("image/jpeg", 0.7);
    }

    density += edgeEnergy(ctx.getImageData(0, 0, canvas.width, canvas.height));
    page.cleanup();
  }

  await pdf.destroy();
  return { pages: count, thumb, width, height, density: density / Math.max(1, sample) };
}

function edgeEnergy(img: ImageData): number {
  const { data, width, height } = img;
  let edges = 0;
  let total = 0;
  for (let y = 1; y < height - 1; y += 2) {
    for (let x = 1; x < width - 1; x += 2) {
      const i = (y * width + x) * 4;
      const v = data[i];
      const right = data[i + 4];
      const down = data[i + width * 4];
      if (Math.abs(v - right) > 26 || Math.abs(v - down) > 26) edges++;
      total++;
    }
  }
  return total ? edges / total : 0;
}

/**
 * A PDF is re-rendered page by page and rebuilt as a raster PDF, so the size
 * of the file you get is set by the pixels you asked for. We price one real
 * page at a reference setting and scale from that, which keeps the readout
 * within a page's worth of noise without rendering all nine up front.
 */
const CAL_DPI = 150;
const CAL_QUALITY = 0.75;

export async function pageCost(file: File, dpi: number, quality: number): Promise<number> {
  const data = new Uint8Array(await file.arrayBuffer());
  const pdf = await pdfjs.getDocument({ data, isEvalSupported: false }).promise;
  const page = await pdf.getPage(1);
  const viewport = page.getViewport({ scale: dpi / 72 });
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(viewport.width));
  canvas.height = Math.max(1, Math.round(viewport.height));
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  await page.render({ canvasContext: ctx, viewport }).promise;
  const blob = await new Promise<Blob | null>((r) => canvas.toBlob(r, "image/jpeg", quality));
  page.cleanup();
  await pdf.destroy();
  return blob?.size ?? 0;
}

/** Total bytes from the measured cost of one page at the reference setting. */
export function pdfBytesFromCost(pageBytes: number, pages: number, dpi: number, quality: number): number {
  const scale = Math.pow(dpi / CAL_DPI, 2);
  const q = Math.pow(quality / CAL_QUALITY, 1.35);
  return Math.round(Math.max(20 * 1024, pageBytes * pages * scale * q));
}

/** Last resort before a page has been priced: guess from the source file. */
export function estimatePdfBytes(sourceSize: number, dpi: number, quality: number): number {
  const scale = Math.pow(dpi / 200, 2);
  const q = Math.pow(quality / CAL_QUALITY, 1.35);
  return Math.round(Math.max(28 * 1024, sourceSize * scale * q * 0.85));
}

interface RenderedPage {
  jpeg: Uint8Array;
  pxW: number;
  pxH: number;
  ptW: number;
  ptH: number;
}

const ascii = (s: string) => new TextEncoder().encode(s);

/** Minimal PDF writer: one image per page, DCTDecode, correct xref. */
export function buildPdf(pages: RenderedPage[]): Blob {
  const chunks: Uint8Array[] = [];
  let offset = 0;
  const push = (u: Uint8Array) => {
    chunks.push(u);
    offset += u.length;
  };
  const put = (id: number, body: Uint8Array) => {
    offsets[id] = offset;
    push(ascii(`${id} 0 obj\n`));
    push(body);
    push(ascii("\nendobj\n"));
  };

  push(ascii("%PDF-1.4\n"));

  const count = 2 + pages.length * 3;
  const offsets: number[] = [];
  const kids: number[] = [];
  const perPage: { page: number; content: number; image: number }[] = [];
  let id = 3;
  for (let i = 0; i < pages.length; i++) {
    perPage.push({ page: id, content: id + 1, image: id + 2 });
    kids.push(id);
    id += 3;
  }

  put(1, ascii("<< /Type /Catalog /Pages 2 0 R >>"));
  put(
    2,
    ascii(
      `<< /Type /Pages /Kids [${kids.map((k) => `${k} 0 R`).join(" ")}] /Count ${pages.length} >>`,
    ),
  );

  pages.forEach((p, i) => {
    const { page, content, image } = perPage[i];
    const stream = `q ${p.ptW} 0 0 ${p.ptH} 0 0 cm /Im0 Do Q`;
    put(
      page,
      ascii(
        `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${p.ptW} ${p.ptH}] /Contents ${content} 0 R /Resources << /XObject << /Im0 ${image} 0 R >> >> >>`,
      ),
    );
    put(content, ascii(`<< /Length ${stream.length} >>\nstream\n${stream}\nendstream`));

    offsets[image] = offset;
    push(ascii(`${image} 0 obj\n`));
    push(
      ascii(
        `<< /Type /XObject /Subtype /Image /Width ${p.pxW} /Height ${p.pxH} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${p.jpeg.length} >>\nstream\n`,
      ),
    );
    push(p.jpeg);
    push(ascii("\nendstream\nendobj\n"));
  });

  const xrefAt = offset;
  let xref = `xref\n0 ${count + 1}\n0000000000 65535 f \n`;
  for (let i = 1; i <= count; i++) {
    xref += `${String(offsets[i] ?? 0).padStart(10, "0")} 00000 n \n`;
  }
  xref += `trailer\n<< /Size ${count + 1} /Root 1 0 R >>\nstartxref\n${xrefAt}\n%%EOF\n`;
  push(ascii(xref));

  return new Blob(chunks as BlobPart[], { type: "application/pdf" });
}

export async function renderPdf(
  file: File,
  dpi: number,
  quality: number,
  onPage?: (done: number, total: number) => void,
): Promise<Blob> {
  const data = new Uint8Array(await file.arrayBuffer());
  const pdf = await pdfjs.getDocument({ data, isEvalSupported: false }).promise;
  const pages: RenderedPage[] = [];

  for (let i = 1; i <= pdf.numPages; i++) {
    const page = await pdf.getPage(i);
    const base = page.getViewport({ scale: 1 });
    const viewport = page.getViewport({ scale: dpi / 72 });
    const canvas = document.createElement("canvas");
    canvas.width = Math.max(1, Math.round(viewport.width));
    canvas.height = Math.max(1, Math.round(viewport.height));
    const ctx = canvas.getContext("2d")!;
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    await page.render({ canvasContext: ctx, viewport }).promise;

    const blob = await new Promise<Blob | null>((r) => canvas.toBlob(r, "image/jpeg", quality));
    if (!blob) throw new Error("page encode failed");
    pages.push({
      jpeg: new Uint8Array(await blob.arrayBuffer()),
      pxW: canvas.width,
      pxH: canvas.height,
      ptW: Math.round(base.width),
      ptH: Math.round(base.height),
    });

    page.cleanup();
    onPage?.(i, pdf.numPages);
  }

  await pdf.destroy();
  return buildPdf(pages);
}
