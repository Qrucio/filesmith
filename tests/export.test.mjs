import assert from "node:assert/strict";
import { test } from "node:test";
import { unzipSync } from "fflate";
import { safeName, zipFiles } from "../src/lib/export.ts";

test("output names preserve interior dots and Unicode while removing unsafe path characters", () => {
  assert.equal(safeName("  夏.Été.2026... ", ".jpg"), "夏.Été.2026.jpg");
  assert.equal(safeName("  .. ", "pdf"), "file.pdf");
  assert.equal(safeName("CoM1.preview", "webp"), "_CoM1.preview.webp");
  assert.equal(safeName("aux", "png"), "_aux.png");
  assert.equal(safeName("family/photo\\a:b\u202e", "png"), "family_photo_a_b_.png");
  assert.doesNotMatch(safeName("../..\\x\0", "a/b"), /[\\/\0]|^\./);
});

test("names stay within a 255-byte limit without cutting Unicode characters", () => {
  const name = safeName("🖼".repeat(100), "webp");
  assert.equal(name, "🖼".repeat(62) + ".webp");
  assert.ok(Buffer.byteLength(name) <= 255);
});

test("ZIP entries are unique after sanitizing, normalizing Unicode and truncating", async () => {
  const long = "a".repeat(275);
  const names = [
    "photo.jpg",
    "photo (2).jpg",
    "PHOTO.jpg",
    "photo.jpg",
    "é.jpg",
    "e\u0301.jpg",
    "../scan.pdf",
    "\\scan.pdf",
    long + ".png",
    long + ".png",
  ];
  const inputs = names.map((name, i) => ({ name, blob: new Blob([String(i)]) }));
  const progress = [];
  const result = await zipFiles(inputs, new AbortController().signal, (count) => progress.push(count));
  assert.equal(result.type, "application/zip");
  assert.deepEqual(
    progress,
    names.map((_, i) => i + 1),
  );
  const entries = unzipSync(new Uint8Array(await result.arrayBuffer()));
  assert.deepEqual(Object.keys(entries), [
    "photo.jpg",
    "photo (2).jpg",
    "PHOTO (3).jpg",
    "photo (4).jpg",
    "é.jpg",
    "é (2).jpg",
    "_scan.pdf",
    "_scan (2).pdf",
    "a".repeat(251) + ".png",
    "a".repeat(247) + " (2).png",
  ]);
  assert.deepEqual(
    Object.values(entries).map((data) => new TextDecoder().decode(data)),
    names.map((_, i) => String(i)),
  );
});

test("ZIP round-trips binary content in bounded chunks and handles empty entries", async () => {
  const payload = Uint8Array.from({ length: 2 ** 21 + 1 }, (_, i) => i % 251);
  const blob = new Blob([payload]);
  let reads = 0;
  blob.slice = (start, end) => {
    assert.ok(end - start <= 2 ** 20);
    reads++;
    return Blob.prototype.slice.call(blob, start, end);
  };
  const result = await zipFiles(
    [
      { name: "photo.jpg", blob },
      { name: "empty.png", blob: new Blob() },
    ],
    new AbortController().signal,
    () => {},
  );
  assert.equal(reads, 3);
  const entries = unzipSync(new Uint8Array(await result.arrayBuffer()));
  assert.deepEqual(entries["photo.jpg"], payload);
  assert.equal(entries["empty.png"].length, 0);
});

test("ZIP cancellation stops the batch without producing a partial download", async () => {
  const controller = new AbortController();
  const file = { name: "scan.pdf", blob: new Blob(["test"]) };
  const progress = [];
  await assert.rejects(
    zipFiles([file, file], controller.signal, (count) => {
      progress.push(count);
      controller.abort();
    }),
    { name: "AbortError" },
  );
  assert.deepEqual(progress, [1]);
  await assert.rejects(zipFiles([file], controller.signal, assert.fail), { name: "AbortError" });
});

test("ZIP size checks include overhead and run before any source reads", async () => {
  const signal = new AbortController().signal;
  await assert.rejects(zipFiles([], signal, assert.fail), /No files/);
  await assert.rejects(zipFiles(Array(65_536), signal, assert.fail), /65,536/);
  const file = { name: "scan.pdf", blob: { size: 2 ** 32 - 40, slice: assert.fail } };
  await assert.rejects(zipFiles([file], signal, assert.fail), /4 GiB/);
});
