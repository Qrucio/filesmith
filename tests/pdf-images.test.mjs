import { test } from "node:test";
import assert from "node:assert/strict";
import sharp from "sharp";
import { photographic, planImages, jpegForDecode } from "../src/lib/pdf-images.ts";

const image = {
  objId: 4,
  generation: 0,
  width: 1200,
  height: 600,
  streamLength: 90_000,
  bitsPerComponent: 8,
  encoding: { kind: "jpeg" },
  colorSpace: "/DeviceRGB",
  colorSpaceInfo: { components: 3 },
  masks: { softMaskOf: [], maskOf: [] },
};

function documentFor(images) {
  return {
    getImages: ({ recursive }) => ({ ok: recursive, value: images }),
    getPageInfo: (page) => ({ ok: true, value: { userUnit: page + 1 } }),
    getImagePaints: (page) => ({
      ok: true,
      value: [{ ref: image, matrix: page ? [0, -300, 120, 0, 10, 24] : [100, 0, 0, 50, 0, 0] }],
    }),
  };
}

test("a shared image uses its largest painted scale including rotation and UserUnit", () => {
  const doc = documentFor([image, { ...image, objId: 5 }]);
  assert.deepEqual(planImages(doc, 2), [{ image, nativeDpi: 144 }]);
  doc.getImagePaints = () => ({ ok: false });
  assert.deepEqual(planImages(doc, 2), []);
});

test("Smart leaves masks, decoded color maps, uncommon encodings and huge images alone", () => {
  for (const change of [
    { colorSpace: "/DeviceCMYK" },
    { colorSpace: "/ICCBased" },
    { encoding: { kind: "jpeg2000" } },
    { bitsPerComponent: 1 },
    { decode: [1, 0] },
    { width: 9000, height: 8000 },
    ...[{ softMask: image }, { maskOf: [image] }, { mask: { kind: "colorKey" } }, { isStencilMask: true }].map(
      (extra) => ({ masks: { ...image.masks, ...extra } }),
    ),
  ])
    assert.deepEqual(planImages(documentFor([{ ...image, ...change }]), 1), []);
});

test("the PDF decoder validates JPEG dimensions and ignores embedded rotation and ICC hints", async () => {
  const input = sharp({ create: { width: 1200, height: 600, channels: 3, background: "red" } });
  const plain = await input.clone().jpeg().toBuffer();
  assert.ok(jpegForDecode(plain, image));
  assert.equal(jpegForDecode(plain, { ...image, width: 600 }), undefined);
  const tagged = await input.withMetadata({ orientation: 6 }).jpeg().toBuffer();
  const decoded = jpegForDecode(tagged, image);
  const meta = await sharp(await decoded.arrayBuffer()).metadata();
  assert.equal(meta.orientation, undefined);
  assert.equal(meta.hasProfile, false);
  assert.equal(meta.width, 1200);
  assert.equal(jpegForDecode(plain.subarray(0, 21), image), undefined);
});

test("losslessly stored flat artwork is not treated as a photograph", () => {
  assert.equal(photographic(new Uint8Array(12000).fill(255)), false);
  const gradient = Uint8Array.from({ length: 12000 }, (_, i) => (i % 3 === 1 ? i >> 6 : i));
  assert.equal(photographic(gradient), true);
});

test("ICC images need a readable profile whose header matches the declared channels", () => {
  const profiled = {
    ...image,
    colorSpace: "6 0 R",
    colorSpaceInfo: { family: "ICCBased", components: 3, iccProfile: { objId: 7, generation: 0 } },
  };
  const doc = documentFor([profiled]);
  doc.readImage = () => ({ ok: false });
  assert.deepEqual(planImages(doc, 1), []);
  const data = Buffer.alloc(128);
  doc.readImage = () => ({ ok: true, value: { data, encoding: { kind: "samples" } } });
  data.write("RGB ", 16);
  assert.deepEqual(planImages(doc, 1), []);
  data.write("acsp", 36);
  assert.equal(planImages(doc, 1).length, 1);
  data.write("GRAY", 16);
  assert.deepEqual(planImages(doc, 1), []);
  profiled.colorSpaceInfo.components = 1;
  assert.equal(planImages(doc, 1).length, 1);
  data.write("CMYK", 16);
  profiled.colorSpaceInfo.components = 4;
  assert.deepEqual(planImages(doc, 1), []);
});

test("indirect device colors and identity decode arrays are eligible, inverted maps are not", () => {
  const rgb = {
    ...image,
    colorSpace: "6 0 R",
    colorSpaceInfo: { family: "DeviceRGB", components: 3 },
    decode: [0, 1, 0, 1, 0, 1],
  };
  assert.equal(planImages(documentFor([rgb]), 1).length, 1);
  assert.equal(planImages(documentFor([{ ...rgb, decode: [1, 0, 0, 1, 0, 1] }]), 1).length, 0);
});

test("a bad page leaves images used only on readable pages eligible", () => {
  const doc = documentFor([{ ...image, pages: [0] }]);
  const paints = doc.getImagePaints;
  doc.getImagePaints = (page) => (page === 1 ? { ok: false } : paints(page));
  assert.equal(planImages(doc, 2).length, 1);
});

test("large JPEGs require a bounded decode target and grayscale detection looks beyond a blank header", () => {
  const large = { ...image, width: 6000, height: 5000 };
  assert.equal(planImages(documentFor([large]), 1).length, 1);
  assert.equal(planImages(documentFor([{ ...large, encoding: { kind: "samples" } }]), 1).length, 0);
  const gray = new Uint8Array(200000);
  for (let i = 100000; i < gray.length; i++) gray[i] = i % 251;
  assert.equal(photographic(gray, true), true);
  assert.equal(photographic(new Uint8Array(200000), true), false);
});

test("valid Adobe RGB JPEGs retain their transform, invalid and CMYK markers do not use native decode", async () => {
  const jpeg = await sharp({ create: { width: 1200, height: 600, channels: 3, background: "red" } })
    .jpeg()
    .toBuffer();
  const marker = Buffer.from([0xff, 0xee, 0, 14, 65, 100, 111, 98, 101, 0, 100, 0, 0, 0, 0, 1]);
  const input = Buffer.concat([jpeg.subarray(0, 2), marker, jpeg.subarray(2)]);
  assert.deepEqual(Buffer.from(await jpegForDecode(input, image).arrayBuffer()), input);
  input[17] = 2;
  assert.equal(jpegForDecode(input, image), undefined);
  input[17] = 0;
  input[6] = 0;
  assert.equal(jpegForDecode(input, image), undefined);
});

test("antialiased lettering on a flat background stays out of JPEG", () => {
  const samples = new Uint8Array(12000);
  for (let i = 0; i < 3000; i++) samples[i] = i % 3 === 1 ? i >> 4 : i;
  assert.equal(photographic(samples), false);
});
