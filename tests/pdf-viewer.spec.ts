import { PDFArray, PDFDocument, PDFName } from "pdf-lib";
import { chromium, expect, test } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { existsSync, readFileSync } from "node:fs";

test.beforeAll(({ browserName }) => {
  test.skip(browserName !== "chromium", "Chrome MIME handler");
  const dir = resolve("dist-extension/chrome");
  if (!process.env.SKIP_VIEWER_BUILD && !(process.env.CI && existsSync(resolve(dir, "manifest.json")))) {
    execFileSync("npm", ["run", "build:viewer"], { stdio: "pipe" });
  }
});

function launchViewer() {
  const dir = resolve("dist-extension/chrome");
  return chromium.launchPersistentContext("", {
    channel: "chromium",
    args: ["--disable-extensions-except=" + dir, "--load-extension=" + dir],
  });
}

test("Chrome releases idle preview workers and resumes on cache misses", async () => {
  const context = await launchViewer();
  try {
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    const tab = await context.newPage();
    const errors: string[] = [];
    tab.on("pageerror", error => errors.push(error.message));
    await tab.goto(new URL("viewer.html?open", worker.url()).href);
    const pdf = await PDFDocument.create();
    for (let i = 0; i < 80; i++) pdf.addPage();
    await tab.locator("input").setInputFiles({
      name: "long.pdf", mimeType: "application/pdf", buffer: Buffer.from(await pdf.save()),
    });
    const visibility = (hidden: boolean) => tab.evaluate(value => {
      Object.defineProperty(document, "hidden", { configurable: true, value });
      document.dispatchEvent(new Event("visibilitychange"));
    }, hidden);
    await expect(tab.locator('[data-page="2"] canvas')).toBeAttached();
    await expect.poll(() => tab.workers().length).toBe(2);
    await visibility(true);
    await expect(tab.locator(".pdf-paint canvas")).toHaveCount(1);
    await expect.poll(() => tab.workers().length).toBe(1);
    await visibility(false);
    const input = tab.getByLabel("Go to page");
    await input.fill("42");
    await input.press("Escape");
    await expect(input).toHaveValue("1");
    for (const n of [60, 20, 75]) {
      await input.fill(String(n));
      await input.press("Enter");
    }
    await expect(tab.locator('[data-page="75"] canvas')).toBeAttached();
    await expect(tab.locator('[data-thumb="75"] img')).toBeAttached();
    await expect.poll(() => tab.workers().length).toBe(1);
    await input.fill("42");
    await input.press("Enter");
    await expect(tab.locator('[data-thumb="42"] img')).toBeAttached();
    expect(errors).toEqual([]);
  } finally {
    await context.close();
  }
});

test("Chrome opens a PDF stream in the standalone reader", async ({ baseURL }) => {
  const context = await launchViewer();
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
    await expect(viewer.locator(".brand")).toHaveText("FileSmith");
    expect(await viewer.locator(".brand img").evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
    const surface = viewer.getByLabel("PDF pages", { exact: true });
    await expect(surface).toHaveCSS("outline-style", "none");
    await surface.press("Tab");
    for (const label of ["Pages", "Go to page", "Next page", "Find", "Annotate", "Rotate", "Grid view", "Zoom out", "Fit width", "Zoom in", "Print", "Download original PDF"]) {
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

test("Print button and shortcut paginate every PDF page with mixed sizes", async () => {
  const context = await launchViewer();
  try {
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    const tab = await context.newPage();
    await tab.goto(new URL("viewer.html?open", worker.url()).href);
    const pdf = await PDFDocument.create();
    pdf.addPage([612, 792]);
    pdf.addPage([792, 612]);
    pdf.addPage([595, 842]);
    await tab.locator("input").setInputFiles({
      name: "mixed.pdf", mimeType: "application/pdf", buffer: Buffer.from(await pdf.save()),
    });
    await expect(tab.locator('[data-page="1"] canvas')).toBeVisible();
    await tab.evaluate(() => {
      const decode = HTMLImageElement.prototype.decode;
      HTMLImageElement.prototype.decode = function () {
        if (!this.closest('[data-print-page="2"]')) return decode.call(this);
        HTMLImageElement.prototype.decode = decode;
        return Promise.reject(new Error("Image unavailable"));
      };
      let calls = 0;
      window.print = () => {
        document.body.dataset.printCalls = String(++calls);
      };
    });

    await tab.getByRole("button", { name: "Print", exact: true }).click();
    await expect(tab.getByRole("alert")).toContainText("page 2");
    await expect(tab.locator(".reader-print-page")).toHaveCount(0);
    await tab.getByRole("button", { name: "Print", exact: true }).click();
    await expect(tab.locator("body")).toHaveAttribute("data-print-calls", "1");
    await expect(tab.locator(".reader-print-page")).toHaveCount(3);
    await tab.emulateMedia({ media: "print" });
    await expect(tab.locator(".pdf-toolbar")).toBeHidden();
    await expect(tab.locator(".reader-rail")).toBeHidden();
    await expect(tab.locator(".pdf-scroll")).toBeHidden();
    await expect(tab.locator(".reader-print-fallback")).toBeHidden();
    await expect(tab.locator(".reader-print-page").first()).toBeVisible();

    const printed = await tab.pdf({ preferCSSPageSize: true, printBackground: true });
    const parsed = await PDFDocument.load(printed);
    expect(parsed.getPageCount()).toBe(3);
    const sizes = parsed.getPages().map((page) => {
      const { width, height } = page.getSize();
      return [Math.round(width), Math.round(height)];
    });
    expect(sizes).toEqual([[612, 792], [792, 612], [595, 842]]);

    await tab.emulateMedia({ media: "screen" });
    await tab.evaluate(() => window.dispatchEvent(new Event("afterprint")));
    await expect(tab.locator(".reader-print-page")).toHaveCount(0);

    await tab.getByLabel("Go to page").focus();
    await tab.keyboard.press(process.platform === "darwin" ? "Meta+p" : "Control+p");
    await expect(tab.locator("body")).toHaveAttribute("data-print-calls", "2");
    await expect(tab.locator(".reader-print-page")).toHaveCount(3);
  } finally {
    await context.close();
  }
});

test("Annotations toolbar, drawing, undo/redo, save, find, rotate, fit page, and grid view", async () => {
  const context = await launchViewer();
  try {
    const worker = context.serviceWorkers()[0] ?? await context.waitForEvent("serviceworker");
    const tab = await context.newPage();
    const errors: string[] = [];
    tab.on("pageerror", (error) => errors.push(error.message));
    await tab.goto(new URL("viewer.html?open", worker.url()).href);

    const pdf = await PDFDocument.create();
    const p1 = pdf.addPage([612, 792]);
    p1.drawText("FileSmith annotation needle alpha", { x: 72, y: 700, size: 16 });
    const p2 = pdf.addPage([612, 792]);
    p2.drawText("Second page needle beta", { x: 72, y: 700, size: 16 });
    await tab.locator("input").setInputFiles({
      name: "annotate-test.pdf",
      mimeType: "application/pdf",
      buffer: Buffer.from(await pdf.save()),
    });

    await expect(tab.locator('[data-page="1"] canvas')).toBeVisible();

    // Verify manifest version bumped to 1.1.1.
    const manifest = JSON.parse(readFileSync(resolve("dist-extension/chrome/manifest.json"), "utf8"));
    expect(manifest.version).toBe("1.1.1");

    // Open annotation bar, verify desktop slate/cobalt theme, test drag -> orb collapse -> dock bottom/left/top.
    await tab.emulateMedia({ colorScheme: "dark" });
    await tab.getByRole("button", { name: "Annotate", exact: true }).click();
    const annotToolbar = tab.getByRole("toolbar", { name: "Annotation tools" });
    await expect(annotToolbar).toBeVisible();
    await expect(annotToolbar).toHaveClass(/dock-top/);
    const accent = await tab.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--accent").trim());
    expect(accent).toBe("#6b93ff");

    // Drag grip down toward center -> must collapse into orb under cursor (NOT lose capture or freeze).
    const grip = tab.getByRole("button", { name: "Drag to dock annotation bar" });
    const gripBox = await grip.boundingBox();
    expect(gripBox).not.toBeNull();
    const gx = gripBox!.x + gripBox!.width / 2;
    const gy = gripBox!.y + gripBox!.height / 2;
    const bodyBox = await tab.locator(".pdf-body").boundingBox();
    expect(bodyBox).not.toBeNull();

    await tab.mouse.move(gx, gy);
    await tab.mouse.down();
    await tab.mouse.move(gx, gy + 120, { steps: 10 });
    await expect(annotToolbar).toHaveClass(/is-collapsed/);
    await expect(annotToolbar).toHaveClass(/is-dragging/);
    // The collapsed class precedes the end of the width transition.
    await expect.poll(async () => (await annotToolbar.boundingBox())?.width).toBeLessThanOrEqual(48);
    const orbBox = await annotToolbar.boundingBox();
    expect(Math.abs(orbBox!.x + orbBox!.width / 2 - gx)).toBeLessThan(12);
    expect(Math.abs(orbBox!.y + orbBox!.height / 2 - (gy + 120))).toBeLessThan(12);

    // Continue dragging all the way to bottom edge and release -> docks to bottom cleanly.
    await tab.mouse.move(bodyBox!.x + bodyBox!.width / 2, bodyBox!.y + bodyBox!.height - 24, { steps: 10 });
    await tab.mouse.up();
    await expect(annotToolbar).not.toHaveClass(/is-dragging/);
    await expect(annotToolbar).not.toHaveClass(/is-collapsed/);
    await expect(annotToolbar).toHaveClass(/dock-bottom/);

    // Drag from bottom to left edge -> docks vertically on the left, clear of the thumbnail rail.
    const bottomGrip = await grip.boundingBox();
    await tab.mouse.move(bottomGrip!.x + bottomGrip!.width / 2, bottomGrip!.y + bottomGrip!.height / 2);
    await tab.mouse.down();
    await tab.mouse.move(bodyBox!.x + 36, bodyBox!.y + bodyBox!.height / 2, { steps: 10 });
    await expect(annotToolbar).toHaveClass(/is-collapsed/);
    await tab.mouse.up();
    await expect(annotToolbar).toHaveClass(/dock-left/);
    await expect(annotToolbar).toHaveClass(/is-vertical/);
    const railBox = await tab.locator(".reader-rail").boundingBox();
    const leftBarBox = await annotToolbar.boundingBox();
    expect(leftBarBox!.x).toBeGreaterThanOrEqual(railBox!.x + railBox!.width);

    // Light mode check matches desktop light palette (#2452ff cobalt accent).
    await tab.emulateMedia({ colorScheme: "light" });
    const lightAccent = await tab.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue("--accent").trim());
    expect(lightAccent).toBe("#2452ff");
    await tab.emulateMedia({ colorScheme: "dark" });

    // Drag back to top.
    const leftGrip = await grip.boundingBox();
    await tab.mouse.move(leftGrip!.x + leftGrip!.width / 2, leftGrip!.y + leftGrip!.height / 2);
    await tab.mouse.down();
    await tab.mouse.move(bodyBox!.x + bodyBox!.width / 2, bodyBox!.y + 28, { steps: 10 });
    await tab.mouse.up();
    await expect(annotToolbar).toHaveClass(/dock-top/);

    // Draw a pen stroke, undo, redo, and save.
    await tab.getByRole("button", { name: "Pen", exact: true }).click();
    const input = tab.getByRole("application", { name: "Annotate page 1 with pen" });
    const box = await input.boundingBox();
    expect(box).not.toBeNull();
    await tab.mouse.move(box!.x + 80, box!.y + 160);
    await tab.mouse.down();
    await tab.mouse.move(box!.x + 220, box!.y + 165, { steps: 6 });
    await tab.mouse.up();

    await expect(tab.locator(".annot-svg path").first()).toBeVisible();
    await expect(tab.getByRole("button", { name: "Save annotated PDF" })).toBeVisible();

    // Undo removes the stroke; redo restores it.
    await tab.getByRole("button", { name: "Undo", exact: true }).click();
    await expect(tab.locator(".annot-svg path")).toHaveCount(0);
    await tab.getByRole("button", { name: "Redo", exact: true }).click();
    await expect(tab.locator(".annot-svg path").first()).toBeVisible();

    // Saving produces a valid PDF containing an /Ink annotation.
    const dlPromise = tab.waitForEvent("download");
    await tab.getByRole("button", { name: "Save annotated PDF" }).click();
    const dl = await dlPromise;
    const savedBytes = readFileSync(await dl.path());
    const savedPdf = await PDFDocument.load(savedBytes);
    const annots = savedPdf.getPage(0).node.lookup(PDFName.of("Annots"));
    expect(annots).toBeInstanceOf(PDFArray);
    expect((annots as PDFArray).size()).toBe(1);

    // Find bar locates both occurrences and jumps to page 2 on Next match.
    await tab.getByRole("button", { name: "Close annotation toolbar" }).click();
    await tab.getByRole("button", { name: "Find", exact: true }).click();
    const findInput = tab.getByLabel("Find in document");
    await findInput.fill("needle");
    await expect(tab.locator(".reader-find-count")).toHaveText("1 / 2");
    await tab.getByRole("button", { name: "Next match" }).click();
    await expect(tab.locator(".reader-find-count")).toHaveText("2 / 2");
    await expect(tab.getByLabel("Go to page")).toHaveValue("2");
    await findInput.press("Escape");

    // Fit width -> Fit page toggle & Rotate CW.
    await tab.getByLabel("Fit width").click();
    await expect(tab.getByLabel("Fit width")).toHaveText("Fit page");
    await tab.getByLabel("Fit width").click();
    await expect(tab.getByLabel("Fit width")).toHaveText("Fit width");
    const page2 = tab.locator('[data-page="2"]');
    const beforeBox = await page2.boundingBox();
    await tab.getByRole("button", { name: "Rotate", exact: true }).click();
    await expect.poll(async () => (await page2.boundingBox())?.width ?? 0).toBeGreaterThanOrEqual(beforeBox!.width);

    // Grid view opens and jumps cleanly to page 1.
    await tab.getByRole("button", { name: "Grid view", exact: true }).click();
    await expect(tab.getByRole("region", { name: "Page grid" })).toBeVisible();
    await tab.locator('[data-grid-page="1"]').click();
    await expect(tab.getByLabel("Go to page")).toHaveValue("1");
    await expect(tab.getByRole("region", { name: "Page grid" })).toBeHidden();

    expect(errors).toEqual([]);
  } finally {
    await context.close();
  }
});
