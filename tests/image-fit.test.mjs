import assert from "node:assert/strict";
import { test } from "node:test";
import { detailScore, fitImage, outputSize, imageBounds } from "../src/lib/image-fit.ts";

const dims = { w: 1600, h: 900 };
const settings = { format: "jpeg", quality: 0.82, ceiling: null, maxEdge: null };
const blob = (bytes) => new Blob([new Uint8Array(Math.round(bytes))]);

test("image dimensions keep the aspect ratio, never upscale and stay nonzero", () => {
  assert.deepEqual(outputSize(1600, 900, null), dims);
  assert.deepEqual(outputSize(1600, 900, 4000), dims);
  assert.deepEqual(outputSize(900, 1600, 800), { w: 450, h: 800 });
  assert.deepEqual(outputSize(1, 4000, 120), { w: 1, h: 120 });
});

test("manual export performs one encode with the user's quality, except for lossless PNG", async () => {
  for (const format of ["jpeg", "webp", "avif", "png"]) {
    const calls = [];
    const output = blob(500);
    const result = await fitImage(dims, { ...settings, format }, async (size, quality) => {
      calls.push({ size, quality });
      return output;
    });
    assert.deepEqual(calls, [{ size: dims, quality: format === "png" ? 1 : settings.quality }]);
    assert.equal(result.blob, output);
  }
});

test("an exact fit is accepted and the returned bytes always belong to the selected quality", async () => {
  const seen = new Map();
  const result = await fitImage(dims, { ...settings, ceiling: 760 }, async (size, quality) => {
    const encoded = blob(quality * 1000);
    seen.set(quality, encoded);
    return encoded;
  });
  assert.equal(result.blob, seen.get(result.quality));
  assert.equal(result.blob.size, 760);
  assert.equal(result.quality, 0.76);
  assert.equal(seen.size, 1);
});

test("optimistic sample predictions cannot bypass verification of the final file", async () => {
  for (const format of ["jpeg", "webp", "avif", "png"]) {
    const encode = async ({ w, h }, q) => blob(100 + (w * h * q) / 10);
    const ceiling = 10_000;
    const result = await fitImage(dims, { ...settings, format, ceiling }, encode, {
      quality: format === "png" ? 1 : 0.85,
    });
    assert.ok(!result.blockedReason);
    assert.ok(result.w < dims.w && result.w >= 64);
    assert.equal(result.h, Math.round((result.w * dims.h) / dims.w));
    assert.ok(result.blob.size <= ceiling);
    assert.equal(result.blob.size, (await encode(result, result.quality)).size);
  }
});

test("a limit below encoder overhead is blocked without collapsing the image to a pixel", async () => {
  for (const size of [dims, { w: 20, h: 10 }]) {
    const result = await fitImage(size, { ...settings, ceiling: 10 }, async () => blob(400));
    assert.ok(result.blockedReason);
    assert.equal(result.w, Math.min(size.w, 64));
  }
});

test("locked dimensions permit lower quality but never an implicit downscale", async () => {
  const fits = await fitImage(dims, { ...settings, ceiling: 200, keepDimensions: true }, async (_, q) =>
    blob(q * 1000),
  );
  assert.equal(fits.w, dims.w);
  assert.ok(fits.blob.size <= 200);
  const blocked = await fitImage(
    dims,
    { ...settings, format: "png", ceiling: 100, keepDimensions: true },
    async () => blob(200),
  );
  assert.ok(blocked.blockedReason);
  assert.equal(blocked.w, dims.w);
});

test("a pessimistic mosaic estimate never discards resolution when the real image fits", async () => {
  for (const format of ["png", "avif", "webp"]) {
    const result = await fitImage(dims, { ...settings, format, ceiling: 1000 }, async () => blob(990), {
      quality: 0.4,
    });
    assert.equal(result.w, dims.w);
    assert.equal(result.h, dims.h);
    if (format === "png") assert.equal(result.quality, 1);
  }
});

test("allowing resizing does not make an achievable tiny file limit fail", async () => {
  for (const format of ["jpeg", "webp", "avif"]) {
    const result = await fitImage({ w: 64, h: 32 }, { ...settings, format, ceiling: 200 }, async (_, q) =>
      blob(q * 1000),
    );
    assert.equal(result.blockedReason, undefined);
    assert.ok(result.blob.size <= 200);
    assert.equal(result.w, 64);
  }
});

test("canvas limits constrain area, extreme edges and locked dimensions independently", () => {
  for (const [w, h] of [
    [8064, 6048],
    [16000, 16000],
    [20000, 60],
    [1, 30000],
  ]) {
    const bounded = imageBounds(w, h, settings);
    assert.equal(bounded.resizeReason, "canvas");
    const { w: x, h: y } = bounded.dims;
    assert.ok(x * y <= 16777216 && x <= 16384 && y <= 16384);
    assert.ok(Math.abs(w * y - h * x) <= Math.max(w, h));
    assert.throws(() => imageBounds(w, h, { ...settings, keepDimensions: true }), /canvas limit/);
    assert.equal(
      imageBounds(w, h, { ...settings, keepDimensions: true, maxEdge: 4000 }).resizeReason,
      undefined,
    );
  }
  assert.equal(imageBounds(4096, 4096, settings).resizeReason, undefined);
});

test("Auto reuses the first JPEG, searches above its quality floor and never downscales", async () => {
  const calls = [];
  const output = await fitImage(
    dims,
    { ...settings, ceiling: 730, keepDimensions: true },
    async (size, q) => {
      assert.deepEqual(size, dims);
      calls.push(q);
      return blob(1000 * q);
    },
    { blob: blob(800), quality: 0.8, minimumQuality: 68 },
  );
  assert.ok(output.quality >= 0.72 && output.quality <= 0.73);
  assert.ok(output.blob.size <= 730 && !calls.includes(0.8) && calls.length <= 3);
  const stubborn = await fitImage(
    dims,
    { ...settings, ceiling: 100, keepDimensions: true },
    async (size, q) => blob(q * 1000),
    { blob: blob(800), quality: 0.8, minimumQuality: 68 },
  );
  assert.equal(stubborn.quality, 0.68);
  assert.equal(stubborn.w, dims.w);
  assert.equal(stubborn.blockedReason, undefined);
});

test("large WebP output can use strips within a separate bounded pixel budget", () => {
  const webp = { ...settings, format: "webp", keepDimensions: true };
  assert.deepEqual(imageBounds(6016, 6016, webp).dims, { w: 6016, h: 6016 });
  assert.deepEqual(imageBounds(8000, 5000, webp).dims, { w: 8000, h: 5000 });
  assert.throws(() => imageBounds(8000, 5001, webp), /canvas limit/);
  assert.throws(() => imageBounds(6016, 6016, { ...webp, canvasOnly: true }), /canvas limit/);
  assert.throws(() => imageBounds(16384, 1200, webp), /16,383/);
  const fallback = imageBounds(6016, 6016, { ...webp, canvasOnly: true, keepDimensions: false });
  assert.equal(fallback.resizeReason, "canvas");
  assert.deepEqual(fallback.dims, { w: 4096, h: 4096 });
  assert.deepEqual(imageBounds(6016, 6016, { ...webp, maxEdge: 5000 }).dims, { w: 5000, h: 5000 });
});

test("large automatic PNGs retain resolution without lifting the canvas limits on other paths", () => {
  const png = { ...settings, format: "png", indexedPng: true, keepDimensions: true };
  assert.deepEqual(imageBounds(6016, 6016, png).dims, { w: 6016, h: 6016 });
  assert.throws(() => imageBounds(6016, 6016, { ...png, canvasOnly: true }), /canvas limit/);
  assert.throws(() => imageBounds(8000, 5001, png), /canvas limit/);
});

test("Auto rewards fidelity while discounting lost resolution", () => {
  assert.ok(detailScore(37, 1) > detailScore(32, 1));
  assert.ok(detailScore(35, 1) > detailScore(Infinity, 0.25));
  assert.ok(detailScore(40, 0.85) > detailScore(22, 1));
});
