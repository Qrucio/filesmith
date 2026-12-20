import test from "node:test";
import assert from "node:assert/strict";
import { pdfResources } from "../src/lib/pdf-resources.ts";

test("PDF parallelism honors memory hints and mobile browsers without hints", () => {
  for (const [device, jobs, pages, mib] of [
    [{ hardwareConcurrency: 16, deviceMemory: 8 }, 10, 4, 192],
    [{ hardwareConcurrency: 16, deviceMemory: 4 }, 3, 2, 64],
    [{ hardwareConcurrency: 16, deviceMemory: 2 }, 1, 1, 32],
    [{ hardwareConcurrency: 2 }, 1, 1, 32],
    [{ hardwareConcurrency: 8, userAgent: "iPhone Mobile" }, 3, 2, 64],
    [{ hardwareConcurrency: 8, userAgentData: { mobile: true } }, 3, 2, 64],
    [{}, 3, 2, 192],
  ]) {
    assert.deepEqual(pdfResources(device), {
      encoders: jobs, renderers: pages, pixelBytes: mib * 1024 ** 2, constrained: mib < 192,
    });
  }
});
