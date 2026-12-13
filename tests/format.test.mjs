import assert from "node:assert/strict";
import { test } from "node:test";
import { bytes, parseSize, change } from "../src/lib/format.ts";

test("KB and MB use upload-safe decimal units", () => {
  assert.equal(bytes(500_000), "500 KB");
  assert.equal(parseSize("500 KB"), 500_000);
  assert.equal(parseSize("1,000 kb"), 1_000_000);
  assert.equal(parseSize("1,5 MB"), 1_500_000);
  assert.equal(parseSize("0.5mb"), 500_000);
  assert.equal(parseSize("10 B"), 10);
  assert.equal(parseSize("2"), 2_000_000);
  assert.equal(parseSize("250"), 250_000);
});

test("reject invalid sizes instead of removing a limit", () => {
  for (const input of ["0", "-1", "5.3.2", "", ".", "1mbx", "0.1 B", "987654321987654321 GB"]) {
    assert.equal(parseSize(input), null);
  }
});

test("size changes distinguish increases, reductions and untouched files", () => {
  assert.equal(change(800, 1000), "25% larger");
  assert.equal(change(1000, 250), "75% smaller");
  assert.equal(change(1000, 1000), "Same size");
  assert.equal(change(1000, 1), ">99% smaller");
});

test("exact decimal limits never lose a byte or round a fractional byte upward", () => {
  assert.equal(parseSize("1.001 KB"), 1001);
  assert.equal(parseSize("1.000001 MB"), 1000001);
  assert.equal(parseSize("1.001999 KB"), 1001);
  assert.equal(parseSize(".000000001 GB"), 1);
});
