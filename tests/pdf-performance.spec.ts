import { expect, test, type Page } from "@playwright/test";
import { execFile, execFileSync } from "node:child_process";
import { readFile, writeFile } from "node:fs/promises";
import { readdirSync } from "node:fs";
import { promisify } from "node:util";
import { PDFDocument } from "pdf-lib";
import sharp from "sharp";
import { photo } from "./pdf-fixture";

// Distinct full-page streams at 216 DPI. Generate the large fixture once,
// outside the browser, without checking a 20 MiB document into the repo.
async function scans(archive: boolean) {
  const pdf = await PDFDocument.create();
  const base = await sharp(photo).resize(1836, 2376, { fit: "fill" }).jpeg().toBuffer();

  for (let i = 0; i < (archive ? 10 : 40); i++) {
    const stamp = Buffer.from(`<svg width="1836" height="2376" xmlns="http://www.w3.org/2000/svg">
      <text x="110" y="190" font-size="55" fill="white">Page ${i + 1}</text></svg>`);
    const data = archive && i < 2
      ? await readFile(`tests/fixtures/pdf/${i ? "patent" : "receipt"}.jpg`)
      : await sharp(base).composite([{ input: stamp }]).jpeg({ quality: 75 }).toBuffer();
    const image = await pdf.embedJpg(data);
    const size = image.scale(1 / 3);
    pdf.addPage([size.width, size.height]).drawImage(image, size);
  }
  return Buffer.from(await pdf.save({ useObjectStreams: false }));
}

// Sum proportional resident memory for this browser tree only. PSS apportions
// shared pages between processes. It includes native codecs, WASM and canvases.
async function browserMiB(root: number) {
  if (process.platform !== "linux") return null;
  const { stdout } = await promisify(execFile)("ps", ["-eo", "pid=,ppid="]);
  const rows = stdout.trim().split("\n").map(line => line.trim().split(/\s+/).map(Number));
  const tree = new Set([root]);
  for (const parent of tree) for (const [pid, ppid] of rows) if (ppid === parent) tree.add(pid);
  const values = await Promise.all([...tree].map(async pid => {
    const rollup = await readFile(`/proc/${pid}/smaps_rollup`, "utf8").catch(() => "");
    return Number(/^Pss:\s+(\d+)/m.exec(rollup)?.[1]);
  }));
  return values.every(Number.isFinite) ? Math.round(values.reduce((a, b) => a + b, 0) / 1024) : null;
}

declare global {
  interface Window {
    inputPdf: File;
    outputPdf: Blob;
  }
}

async function load(page: Page, bytes: Buffer) {
  await page.route("**/fixture.pdf", route => route.fulfill({ body: bytes, contentType: "application/pdf" }));
  await page.goto("/");
  await page.evaluate(async () => {
    const blob = await (await fetch("/fixture.pdf")).blob();
    Object.assign(window, { inputPdf: new File([blob], "fixture.pdf", { type: blob.type }) });
  });
}

async function convert(page: Page) {
  const asset = readdirSync("dist/assets").find(name => /^pdf-[\w-]{8}\.js$/.test(name));
  expect(asset).toBeTruthy();
  return page.evaluate(async url => {
    const file = window.inputPdf;
    const start = performance.now();
    // Vite may group the dynamic PDF exports into a namespace when the
    // editor statically imports the shared page reader in the same chunk.
    const chunk = await import(url);
    const engine = [chunk, ...Object.values(chunk)].find(entry => typeof entry?.prepareAutomatic === "function");
    if (!engine) throw Error("Cannot find Automatic in the production PDF chunk");
    const { prepareAutomatic } = engine;
    const { info, finishPdf } = await prepareAutomatic(file, {
      format: "jpeg", pdfMode: "smart", quality: 0.75, dpi: 150, ceiling: null,
      maxEdge: null, reencode: false, keepDimensions: false,
    }, new AbortController().signal, () => {});
    const output = await finishPdf();
    const ms = Math.round(performance.now() - start);
    if (output.blockedReason) throw Error(output.blockedReason);
    Object.assign(window, { outputPdf: output.blob });
    return { ms, pages: info.pages, optimized: output.imagesOptimized, bytes: output.blob.size };
  }, "/assets/" + asset);
}

let fixture: Promise<Buffer>;
test.describe.serial("cold Automatic profile", () => {
  for (const profile of ["desktop", "mobile-emulated"]) {
    test(`cold Automatic on 40 scans, ${profile}`, async ({ playwright, browserName, baseURL }, info) => {
      test.setTimeout(120_000);
      const bytes = await (fixture ??= process.env.PDF_SCAN_40 ? readFile(process.env.PDF_SCAN_40) : scans(false));
      expect(bytes.length).toBeGreaterThan(4 * 1024 ** 2);
      const type = playwright[browserName];
      const server = await type.launchServer();
      try {
        const browser = await type.connect(server.wsEndpoint());
        const page = await browser.newPage({
          baseURL,
          ...(profile === "desktop" ? {} : {
            userAgent: "Mozilla/5.0 (Linux; Android 13; Mobile)", hasTouch: true, viewport: { width: 390, height: 844 },
          }),
        });
        await load(page, bytes);
        const pid = server.process().pid!;
        let baselineMiB = await browserMiB(pid);
        for (let retry = 0; baselineMiB === null && process.platform === "linux" && retry < 4; retry++) {
          await new Promise(resolve => setTimeout(resolve, 100));
          baselineMiB = await browserMiB(pid);
        }
        let peakMiB = baselineMiB;
        let samples = 0;
        let done = false;
        const monitor = async () => {
          while (!done && baselineMiB !== null) {
            const value = await browserMiB(pid);
            if (value !== null) {
              peakMiB = Math.max(value, peakMiB ?? 0);
              samples++;
            }
            await new Promise(resolve => setTimeout(resolve, 40));
          }
        };
        const sampling = monitor();
        const result = await convert(page).finally(async () => {
          done = true;
          await sampling;
        });
        const metrics = { browserName, profile, inputBytes: bytes.length, ...result, baselineMiB, peakMiB, samples };
        console.log(metrics);
        await writeFile(info.outputPath("pdf-metrics.json"), JSON.stringify(metrics, null, 2));
        expect(result).toMatchObject({ pages: 40, optimized: 40 });
        expect(result.bytes).toBeLessThan(bytes.length);
        if (baselineMiB !== null || (process.env.CI && process.platform === "linux")) expect(samples).toBeGreaterThan(0);
      } finally {
        await server.close();
      }
    });
  }
});

function render(bytes: Buffer, page: number) {
  // Supersample to avoid measuring Poppler pixel rounding as stroke damage.
  const pgm = execFileSync("pdftoppm", ["-gray", "-r", "432", "-f", String(page), "-singlefile", "-"], {
    input: bytes, maxBuffer: 20 * 1024 ** 2,
  });
  const header = /^P5\s+(\d+)\s+(\d+)\s+255\s/.exec(pgm.toString("ascii", 0, 64));
  if (!header) throw Error("Unexpected Poppler output");
  const width = Number(header[1]), height = Number(header[2]);
  return sharp(pgm.subarray(header[0].length), { raw: { width, height, channels: 1 } })
    .resize(Math.round(width * 150 / 432)).greyscale().raw().toBuffer({ resolveWithObject: true });
}

// Weight fine strokes separately so large blank margins cannot hide damage.
test("Automatic preserves handwritten amounts, fine type and patent lines", async ({ page }) => {
  const bytes = await scans(true);
  await load(page, bytes);
  const result = await convert(page);
  expect(result.optimized).toBe(10);
  const output = Buffer.from(await page.evaluate(async () => {
    const blob = window.outputPdf;
    return new Uint8Array(await blob.arrayBuffer()).toBase64();
  }), "base64");
  for (const n of [1, 2, 3]) {
    const source = await render(bytes, n);
    const target = await render(output, n);
    expect(target.info).toEqual(source.info);
    const a = source.data, b = target.data;
    let error = 0, edgeError = 0, edges = 0;
    for (let i = 0; i < a.length; i++) {
      const delta = (a[i] - b[i]) ** 2;
      error += delta;
      if ((i % source.info.width && Math.abs(a[i] - a[i - 1]) > 20) || Math.abs(a[i] - a[i - source.info.width]) > 20) {
        edges++;
        edgeError += delta;
      }
    }
    console.log({ n, edges, rms: Math.sqrt(error / a.length), edgeRms: Math.sqrt(edgeError / edges) });
    expect(edges).toBeGreaterThan(1000);
    // The numbered photograph also exercises scaled decoding on large scans.
    expect(Math.sqrt(error / a.length)).toBeLessThan(n === 3 ? 10 : 6);
    expect(Math.sqrt(edgeError / edges)).toBeLessThan(n === 3 ? 22 : 18);
  }
});
