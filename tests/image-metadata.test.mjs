import { test } from "node:test";
import assert from "node:assert/strict";
import sharp from "sharp";
import { imageMetadata } from "../src/lib/image-metadata.ts";

const picture = () => sharp({ create: { width: 801, height: 601, channels: 3, background: "red" } });
test("embedded profiles are recognized in JPEG, PNG, WebP and AVIF", async () => {
  for (const format of ["jpeg", "png", "webp", "avif"]) {
    const tagged = await picture().withIccProfile("p3").toFormat(format).toBuffer();
    assert.equal((await imageMetadata(new Blob([tagged]), format)).hasProfile, true, format);
    const ordinary = await picture().toFormat(format).toBuffer();
    assert.ok(!(await imageMetadata(new Blob([ordinary]), format)).hasProfile, format);
  }
});

test("JPEG dimensions account for orientation even with a profile before the frame", async () => {
  const rotated = await picture().withMetadata({ orientation: 6 }).jpeg().toBuffer();
  assert.deepEqual((await imageMetadata(new Blob([rotated]), "jpeg")).jpegSize, { w: 601, h: 801 });
});

test("optional JPEG metadata excludes EXIF, color transforms and offset-based MPF files", async () => {
  const jpeg = await picture().withMetadata({ orientation: 6 }).jpeg().toBuffer();
  const segment = (marker, text) => {
    const data = Buffer.from(text);
    return Buffer.concat([Buffer.from([255, marker, 0, data.length + 2]), data]);
  };
  const xmp = segment(0xe1, "http://ns.adobe.com/xap/1.0/\0<metadata/>");
  const comment = segment(0xfe, "data");
  const withTags = (...tags) =>
    imageMetadata(new Blob([jpeg.subarray(0, 2), ...tags, jpeg.subarray(2)]), "jpeg");
  const { jpegTrim } = await withTags(xmp, comment);
  assert.deepEqual(Buffer.from(await jpegTrim.arrayBuffer()), jpeg);
  assert.equal((await withTags(segment(0xe2, "MPF\0"), comment)).jpegTrim, undefined);
  assert.equal((await withTags(segment(0xe1, "http://ns.adobe.com/xam/"))).jpegTrim, undefined);
});
