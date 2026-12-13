import assert from "node:assert/strict";
import { test } from "node:test";
import { bytes, parseSize, change, sliderLimit } from "../src/lib/format.ts";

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

test("typed units override the selected size unit", () => {
  assert.equal(parseSize("69kb", "MB"), 69_000);
  assert.equal(parseSize(" 70 kb ", "MB"), 70_000);
  assert.equal(parseSize("90 mB", "KB"), 90_000_000);
  assert.equal(parseSize("10000", "KB"), 10_000_000);
  assert.equal(parseSize("5", "KB"), 5_000);
  assert.equal(parseSize("70", "MB"), 70_000_000);
  assert.equal(parseSize("1.000001", "MB"), 1_000_001);
});

test("slider limits round down in readable steps and reserve the end for no limit", () => {
  assert.equal(sliderLimit(12_593_267, 50), 6_290_000);
  assert.equal(sliderLimit(1_293_267, 50), 646_000);
  assert.equal(sliderLimit(55_579, 50), 27_700);
  assert.equal(sliderLimit(12_593_267, 100), null);
  for (const size of [900, 1031, 12_345, 100_001, 1_065_231, 99_999_999]) {
    let previous = 0;
    for (let percent = 1; percent < 100; percent++) {
      const target = sliderLimit(size, percent);
      assert.ok(target > previous && target <= size * percent / 100);
      previous = target;
    }
  }
});
