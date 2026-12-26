import { chromium, expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { existsSync, readFileSync } from "node:fs";

test("Chrome opens a PDF stream in the standalone reader", async ({ browserName, baseURL }) => {
  test.skip(browserName !== "chromium", "Chrome MIME handler");
  const dir = resolve("dist-extension/chrome");
  if (!process.env.SKIP_VIEWER_BUILD && !(process.env.CI && existsSync(resolve(dir, "manifest.json")))) {
    execFileSync("npx", ["vite", "build", "--config", "extension/vite.config.mjs"], { stdio: "pipe" });
  }
  const context = await chromium.launchPersistentContext("", {
    channel: "chromium",
    args: ["--disable-extensions-except=" + dir, "--load-extension=" + dir],
  });
  try {
    const tab = await context.newPage();
    const url = baseURL + "/samples/scan-pack.pdf";
    let requests = 0;
    context.on("request", (req) => { if (req.url() === url) requests++; });
    await tab.goto(url, { waitUntil: "commit" });
    const isReader = (frame: import("@playwright/test").Frame) => frame.url().endsWith("/viewer.html");
    await expect.poll(() => tab.frames().some(isReader)).toBe(true);
    const viewer = tab.frames().find(isReader)!;
    await expect(viewer.locator(".pdf-paint canvas").first()).toBeVisible();
    expect(tab.url()).toBe(url);
    expect(requests).toBe(1);
    await expect(viewer.getByRole("button", { name: "Redact" })).toHaveCount(0);
    await expect(viewer.locator(".brand")).toHaveText("filesmith");
    expect(await viewer.locator(".brand img").evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    const surface = viewer.getByLabel("PDF pages", { exact: true });
    await expect(surface).toHaveCSS("outline-style", "none");
    await surface.press("Tab");
    for (const label of ["Pages", "Go to page", "Next page", "Zoom out", "Fit width", "Zoom in", "Download original PDF"]) {
      const control = viewer.getByLabel(label, { exact: true });
      await expect(control).toBeFocused();
      await control.press("Tab");
    }
    const first = viewer.locator('[data-thumb="1"]');
    await expect(first).toBeFocused();
    await expect(first).toHaveCSS("outline-style", "none");
    await expect(viewer.locator('.pdf-thumb[tabindex="0"]')).toHaveCount(1);
    await first.press("ArrowDown");
    await expect(viewer.locator('[data-thumb="2"]')).toBeFocused();
    await viewer.locator('[data-thumb="2"]').press("Shift+Tab");
    await expect(viewer.getByLabel("Download original PDF")).toBeFocused();
    await expect(viewer.getByLabel("Go to page")).toHaveValue("2");
    const pages = viewer.getByRole("button", { name: "Pages", exact: true });
    const toggleBox = await pages.boundingBox();
    const logoBox = await viewer.locator(".brand").boundingBox();
    expect(toggleBox!.x + toggleBox!.width).toBeLessThan(logoBox!.x);
    const rail = viewer.getByLabel("Page thumbnails");
    const canvas = viewer.locator('[data-page="2"] canvas');
    const thumb = rail.locator('[data-thumb="2"] img');
    await expect(thumb).toBeVisible();
    await expect(canvas).toBeVisible();
    const image = await thumb.elementHandle();
    const painted = await canvas.elementHandle();
    const originalWidth = await canvas.evaluate((el) => el.clientWidth);
    await pages.click();
    await expect(rail).toBeHidden();
    await expect.poll(() => canvas.evaluate((el) => el.clientWidth)).toBeGreaterThan(originalWidth);
    await viewer.getByLabel("Go to page").press("s");
    await expect(pages).toHaveAttribute("aria-pressed", "false");
    await viewer.getByLabel("Go to page").press("Escape");
    await pages.press("s");
    await expect(rail).toBeVisible();
    await expect.poll(() => canvas.evaluate((el) => el.clientWidth)).toBe(originalWidth);
    await expect(viewer.getByLabel("Go to page")).toHaveValue("2");
    expect(await image!.evaluate((el) => el.isConnected)).toBe(true);
    expect(await painted!.evaluate((el) => el.isConnected)).toBe(true);
    await pages.press("s");
    await pages.press("s");
    await expect(pages).toHaveAttribute("aria-pressed", "true");
    await expect(rail).toBeVisible();
    await tab.emulateMedia({ reducedMotion: "reduce" });
    await pages.press("s");
    await expect(rail).toBeHidden();
    expect(await canvas.evaluate((el) => el.closest(".pdf-page")!.getAnimations().length)).toBe(0);
    await pages.press("s");
    await expect(rail).toBeVisible();
    await viewer.getByLabel("Zoom in").click();
    await expect(viewer.getByLabel("Fit width")).toHaveText("125%");
    await expect(viewer.getByLabel("Fit page")).toHaveCount(0);
    await viewer.getByLabel("Fit width").click();
    await expect(viewer.getByLabel("Go to page")).toHaveValue("2");
    // A page outside the full-size render window still has a decoded preview.
    await expect(viewer.locator('[data-page="1"] .reader-preview')).toHaveCount(0);
    await pages.click();
    await expect(rail).toBeHidden();
    const preview = viewer.locator('[data-page="2"] .reader-preview');
    await expect.poll(() => preview.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    await surface.evaluate((el) => el.scrollTo({ top: el.scrollHeight, behavior: "instant" }));
    await expect(viewer.locator('[data-page="9"] canvas')).toBeVisible();
    await expect(canvas).toHaveCount(0);
    await expect(preview).toBeAttached();
    await expect(viewer.locator('[data-page="8"] .reader-preview')).toBeAttached();
    await surface.evaluate((el) => el.scrollTo({ top: 0, behavior: "smooth" }));
    await expect(viewer.getByLabel("Go to page")).toHaveValue("1");
    await expect(viewer.locator('[data-page="1"] canvas')).toBeVisible();
    const download = tab.waitForEvent("download", { timeout: 5000 });
    await viewer.getByLabel("Download original PDF").click();
    expect(readFileSync(await (await download).path()).equals(readFileSync("public/samples/scan-pack.pdf"))).toBe(true);
  } finally {
    await context.close();
  }
});
