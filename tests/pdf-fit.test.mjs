import assert from "node:assert/strict";
import { test } from "node:test";
import { getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";
import sharp from "sharp";
import { canvasScale, fitsCanvas, rasterDpi } from "../src/lib/canvas-limits.ts";
import { fitPdf } from "../src/lib/pdf-fit.ts";

const settings = { dpi: 150, quality: 0.82, ceiling: null };
const signal = new AbortController().signal;

test("a rebuilt PDF preserves page order and fractional or rotated dimensions", async () => {
  const sizes = [
    [595.276, 841.89],
    [500, 280],
  ];
  const result = await fitPdf(2, settings, signal, async (page, dpi, quality) => {
    assert.equal(dpi, settings.dpi);
    assert.equal(quality, settings.quality);
    const [ptW, ptH] = sizes[page - 1];
    const pixels = await sharp({ create: { width: 10, height: 10, channels: 3, background: "white" } })
      .jpeg()
      .toBuffer();
    return { ptW, ptH, pxW: 10, pxH: 10, jpeg: new Blob([pixels]) };
  });
  assert.equal(result.blob.type, "application/pdf");
  const task = getDocument({ data: await result.blob.arrayBuffer(), stopAtErrors: true });
  try {
    const pdf = await task.promise;
    assert.equal(pdf.numPages, sizes.length);
    for (const [index, expected] of sizes.entries()) {
      const page = await pdf.getPage(index + 1);
      const { width, height } = page.getViewport({ scale: 1 });
      assert.deepEqual([width, height], expected);
    }
  } finally {
    await task.destroy();
  }
});

const pageWithBytes = (size) => ({
  jpeg: new Blob([new Uint8Array(Math.round(size))]),
  pxW: 100,
  pxH: 150,
  ptW: 100,
  ptH: 150,
});

test("a mostly empty first page cannot hide a heavy last page from a size limit", async () => {
  const target = { ...settings, ceiling: 60_000 };
  const encode = async (page, dpi, quality) => pageWithBytes(page * page * dpi * dpi * quality);
  const output = await fitPdf(3, target, signal, encode);
  assert.ok(!output.blockedReason);
  assert.ok(output.blob.size <= target.ceiling);
  assert.ok(output.dpi < settings.dpi);
  assert.equal(output.first.jpeg.size, (await encode(1, output.dpi, output.quality)).jpeg.size);
});

test("a limit smaller than the PDF structure itself is blocked at the readability floor", async () => {
  const result = await fitPdf(2, { ...settings, ceiling: 100 }, signal, async () => pageWithBytes(10));
  assert.ok(result.blob.size > 100);
  assert.equal(result.dpi, 72);
  assert.equal(result.quality, 0.35);
  assert.ok(result.blockedReason);
});

test("cancelling a conversion skips all remaining pages", async () => {
  const controller = new AbortController();
  const visited = [];
  const job = fitPdf(
    10,
    settings,
    controller.signal,
    async (index) => {
      visited.push(index);
      return pageWithBytes(10);
    },
    () => controller.abort(),
  );
  await assert.rejects(job, { name: "AbortError" });
  assert.deepEqual(visited, [1]);
});

test("Smart bounds 20 and 30 MP photos and Rasterize fits rounded A3 and tabloid pages", () => {
  for (const [width, height] of [
    [5000, 4000],
    [6000, 5000],
    [16384, 16384],
    [8000, 4001],
  ]) {
    const scale = canvasScale(width, height, 1);
    assert.ok(scale < 1 && scale > 0);
    assert.ok(fitsCanvas(width * scale, height * scale));
    assert.ok(!fitsCanvas(width * (scale + 0.001), height * (scale + 0.001)));
  }
  for (const [width, height] of [
    [841.89, 1190.55],
    [1224, 792],
    [8000, 54],
  ]) {
    const dpi = rasterDpi(width, height, 300);
    assert.ok(dpi < 300);
    assert.ok(fitsCanvas((width * dpi) / 72, (height * dpi) / 72));
    assert.ok(!fitsCanvas((width * (dpi + 1)) / 72, (height * (dpi + 1)) / 72));
  }
  assert.equal(rasterDpi(612, 792, 300), 300);
  assert.throws(() => rasterDpi(Infinity, 10, 300), /too large/);
});

test("a dense first page can recover quality even at 72 DPI, retaining the good fit on overshoot", async () => {
  const params = { ...settings, dpi: 72, ceiling: 60000 };
  for (const overshoot of [false, true]) {
    const qualities = [];
    const output = await fitPdf(3, params, signal, async (page, dpi, quality) => {
      if (page === 1) qualities.push(quality);
      return pageWithBytes(page === 1 ? 66000 * quality : overshoot && quality > 0.4 ? 18000 : 100);
    });
    assert.equal(qualities.at(-2), 0.35);
    assert.ok(qualities.at(-1) > 0.7);
    assert.equal(output.quality, overshoot ? 0.35 : qualities.at(-1));
    assert.ok(output.blob.size <= params.ceiling);
  }
});

test("without a target the first page joins the bounded render queue", async () => {
  const started = [];
  const progress = [];
  const first = Promise.withResolvers();
  const job = fitPdf(4, settings, signal, async (index) => {
    started.push(index);
    if (index === 1) await first.promise;
    return pageWithBytes(index * 10);
  }, (done) => progress.push(done), 2);
  assert.deepEqual(started, [1, 2]);
  first.resolve();
  const result = await job;
  assert.deepEqual(started, [1, 2, 3, 4]);
  assert.deepEqual(progress, [1, 2, 3, 4]);
  assert.equal(result.first.jpeg.size, 10);
});

test("a failed render cancels sibling pages and preserves the original error", async () => {
  const started = [];
  let cancelled = false;
  const failure = new Error("failed page");
  await assert.rejects(fitPdf(6, settings, signal, async (index, _dpi, _quality, run) => {
    started.push(index);
    if (index === 2) throw failure;
    await new Promise((resolve) => run.addEventListener("abort", resolve, { once: true }));
    cancelled = true;
    run.throwIfAborted();
  }, undefined, 2), (error) => error === failure);
  assert.deepEqual(started, [1, 2]);
  assert.equal(cancelled, true);
});
