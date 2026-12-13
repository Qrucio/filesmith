import { test } from "node:test";
import assert from "node:assert/strict";
import sharp from "sharp";
import { encodeLargePng } from "../src/lib/indexed-png.ts";

test("indexed PNG preserves rare colors and exact transparency on odd-width rows", async () => {
  const width = 1001,
    height = 831;
  const data = new Uint8ClampedArray(width * height * 4);
  data.fill(255);
  data.set([100, 120, 13, 255], 4);
  data.set([21, 118, 91, 17], width * 4);
  data.set([122, 56, 33, 0], data.length - 4);
  const { colors, blob } = await encodeLargePng({ width, height, data });
  assert.equal(colors, 4);
  const output = sharp(Buffer.from(await blob.arrayBuffer()));
  assert.equal((await output.metadata()).isPalette, true);
  assert.deepEqual(await output.raw().toBuffer(), Buffer.from(data));
});

test("complex alpha and high color error select full RGBA and preserve every row", async () => {
  const width = 291,
    height = 151;
  for (const alpha of [true, false]) {
    const data = new Uint8ClampedArray(width * height * 4);
    for (let i = 0; i < width * height; i++)
      data.set([i % 256, Math.floor(i / 256), (i * 67) % 255, alpha ? i % 256 : 255], i * 4);
    const { colors, blob } = await encodeLargePng({ width, height, data });
    assert.equal(colors, undefined);
    const output = sharp(Buffer.from(await blob.arrayBuffer()));
    assert.equal((await output.metadata()).isPalette, false);
    assert.deepEqual(await output.raw().toBuffer(), Buffer.from(data));
  }
});
