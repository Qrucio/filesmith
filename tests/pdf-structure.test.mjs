import { test } from "node:test";
import assert from "node:assert/strict";
import { deflateSync, inflateSync } from "node:zlib";
import { PDFDocument, PDFName, PDFParser } from "pdf-lib";
import { createQpdfImageStreams } from "@lipoe/browser-qpdf";
import { compactStructure } from "../src/lib/pdf-structure.ts";
import { indexPixels, indexedImage } from "../src/lib/pdf-palette.ts";

async function rewrite(doc, useObjectStreams = false) {
  const qpdf = await createQpdfImageStreams();
  const source = await doc.save({ useObjectStreams });
  const pdf = qpdf.loadPdf(source);
  assert.ok(pdf.ok);
  try {
    const base = pdf.value.writePdf();
    assert.ok(base.ok);
    return base.value;
  } finally {
    pdf.value.close();
  }
}

test("font packing compares bytes and dictionaries and preserves other references", async () => {
  const doc = await PDFDocument.create();
  const page = doc.addPage();
  const ctx = doc.context;
  const glyph = (change = 0, extra = {}) =>
    ctx.register(
      ctx.flateStream(
        Array.from({ length: 300 }, (_, i) => `${i + change} ${i % 81} 2 2 re f`).join("\n"),
        extra,
      ),
    );
  const shared = glyph();
  page.node.set(PDFName.of("PrivateData"), shared);
  const font = ctx.obj({
    Type: "Font",
    Subtype: "Type3",
    CharProcs: {
      A: glyph(),
      B: glyph(),
      C: glyph(1),
      D: glyph(0, { PrivateFlag: true }),
      E: shared,
    },
  });
  page.node.set(PDFName.of("Resources"), ctx.obj({ Font: { Test: ctx.register(font) } }));
  const canonical = await rewrite(doc);
  assert.equal(await compactStructure(canonical, 2), undefined);
  const packed = await compactStructure(canonical, 1);
  assert.ok(packed.length < canonical.length);
  const output = await PDFDocument.load(packed, { updateMetadata: false });
  const node = output.getPage(0).node;
  const lookup = (dict, key) => dict.lookup(PDFName.of(key));
  const glyphs = lookup(lookup(lookup(node.Resources(), "Font"), "Test"), "CharProcs");
  assert.equal(lookup(glyphs, "A"), lookup(glyphs, "B"));
  assert.notEqual(lookup(glyphs, "A"), lookup(glyphs, "C"));
  assert.notEqual(lookup(glyphs, "A"), lookup(glyphs, "D"));
  assert.deepEqual(lookup(node, "PrivateData").contents, lookup(glyphs, "E").contents);
  assert.equal(await compactStructure(packed, 1), undefined);
});

test("lightly compressed page instructions round-trip byte for byte and archival intent prevents repacking", async () => {
  const doc = await PDFDocument.create();
  const page = doc.addPage();
  const operators = Buffer.from(
    Array.from({ length: 3000 }, (_, i) => `q ${i % 100} 0 0 ${i % 17} 0 0 cm Q`).join("\n"),
  );
  const fast = deflateSync(operators, { level: 1 });
  const ref = doc.context.register(doc.context.stream(fast, { Filter: "FlateDecode" }));
  page.node.set(PDFName.of("Contents"), ref);
  const data = await compactStructure(await rewrite(doc), 1);
  assert.ok(data);
  const context = await PDFParser.forBytesWithOptions(data, Infinity, true).parseDocument();
  const out = context
    .enumerateIndirectObjects()
    .find(([, o]) => o.get?.(PDFName.of("Type")) === PDFName.of("Page"))[1];
  const contents = out.lookup(PDFName.of("Contents")).contents;
  assert.ok(contents.length < fast.length);
  assert.deepEqual(inflateSync(contents), operators);
  doc.catalog.set(PDFName.of("OutputIntents"), doc.context.obj([]));
  assert.equal(await compactStructure(await rewrite(doc), 1), undefined);
});

test("indexed colors round-trip exactly, including odd row widths and palette boundaries", () => {
  const w = 13,
    h = 23;
  for (const [count, bits] of [
    [1, 1],
    [2, 1],
    [3, 2],
    [4, 2],
    [5, 4],
    [16, 4],
    [17, 8],
    [256, 8],
    [257, 0],
  ]) {
    const data = Buffer.from(Array.from({ length: w * h }, (_, i) => [i % count, (i % count) >> 8, 99]).flat());
    const indexed = indexPixels(data, w, h, 3);
    if (!bits) {
      assert.equal(indexed, undefined);
      continue;
    }
    assert.equal(indexed.bits, bits);
    assert.equal(indexed.count, count);
    const stride = Math.ceil((w * bits) / 8);
    const restored = Buffer.alloc(data.length);
    for (let i = 0; i < w * h; i++) {
      const start = (i % w) * bits;
      const byte = indexed.indices[Math.floor(i / w) * stride + Math.floor(start / 8)];
      const index = (byte >> (8 - bits - (start % 8))) & ((1 << bits) - 1);
      restored.set(indexed.palette.slice(3 * index, 3 * index + 3), 3 * i);
    }
    assert.deepEqual(restored, data);
  }
});

test("indexed optimization honors masks, render settings, and decompression budgets", async () => {
  const ctx = (await PDFDocument.create()).context;
  const pixels = Buffer.alloc(723 * 96 * 3);
  for (let i = 0; i < pixels.length; i += 3) pixels[i] = Math.floor(i / 45) % 3;
  const compressed = deflateSync(pixels, { level: 0 });
  const image = (extra = {}) =>
    ctx.stream(compressed, {
      Type: "XObject",
      Subtype: "Image",
      ColorSpace: "DeviceRGB",
      Width: 723,
      Height: 96,
      BitsPerComponent: 8,
      Filter: "FlateDecode",
      ...extra,
    });
  const candidate = await indexedImage(ctx, image(), { remaining: pixels.length });
  assert.equal(candidate.dict.get(PDFName.of("BitsPerComponent")).asNumber(), 2);
  assert.equal(candidate.dict.get(PDFName.of("ColorSpace")).get(0), PDFName.of("Indexed"));
  assert.equal(inflateSync(candidate.contents).length, Math.ceil(723 / 4) * 96);
  assert.equal(await indexedImage(ctx, image(), { remaining: pixels.length - 1 }), undefined);
  for (const extra of [
    { Mask: [0, 1] },
    { Decode: [1, 0] },
    { Interpolate: true },
    { StructParent: 2 },
    { DecodeParms: { Predictor: 12 } },
    { Height: 95 },
  ]) {
    assert.equal(await indexedImage(ctx, image(extra), { remaining: pixels.length }), undefined);
  }
});

test("QPDF packed tables retain masks, independent image dictionaries and shared profile bytes", async () => {
  const doc = await PDFDocument.create();
  const ctx = doc.context;
  const page = doc.addPage();
  const pixels = Uint8Array.from({ length: 64000 }, (_, i) => i % 251);
  const profile = () => ctx.register(ctx.flateStream(pixels, { N: 1 }));
  const photo = (extra = {}) =>
    ctx.register(
      ctx.flateStream(pixels, {
        Type: "XObject",
        Subtype: "Image",
        Width: 320,
        Height: 200,
        BitsPerComponent: 8,
        ColorSpace: ["ICCBased", profile()],
        ...extra,
      }),
    );
  const mask = photo({ ColorSpace: "DeviceGray" });
  const images = ctx.obj({
    A: photo(),
    B: photo(),
    C: photo({ Decode: [1, 0] }),
    D: photo({ SMask: mask }),
    E: photo({ SMask: mask }),
  });
  page.node.set(PDFName.of("Resources"), ctx.obj({ XObject: images }));
  const base = await rewrite(doc, true);
  const packed = await compactStructure(base, 1);
  assert.ok(packed.length < base.length);
  const out = await PDFDocument.load(packed, { updateMetadata: false });
  const refs = out.getPage(0).node.Resources().lookup(PDFName.of("XObject"));
  const entry = (key) => refs.lookup(PDFName.of(key));
  assert.equal(entry("A"), entry("B"));
  assert.notEqual(entry("C"), entry("A"));
  assert.notEqual(entry("D"), entry("E"));
  const icc = (key) => entry(key).dict.lookup(PDFName.of("ColorSpace")).lookup(1);
  assert.equal(icc("A"), icc("C"));
  assert.deepEqual(inflateSync(icc("A").contents), Buffer.from(pixels));
});
