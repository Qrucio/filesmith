import { button, field } from "./controls";
import { expect, test, type Page } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { unzipSync } from "fflate";
import { getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";
import sharp from "sharp";

const samples = "public/samples/";
async function save(page: Page, label = "Download", timeout?: number) {
  await expect(button(page, label)).toBeEnabled({ timeout });
  const [download] = await Promise.all([
    page.waitForEvent("download", { timeout: 5000 }),
    button(page, label).click(),
  ]);
  return { name: download.suggestedFilename(), data: await readFile(await download.path()) };
}

let errors: string[] = [];
test.beforeEach(async ({ page }) => {
  errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  await page.goto("/");
  await expect(button(page, "Choose files")).toBeVisible();
});
test.afterEach(() => expect(errors).toEqual([]));

test("landing page, help, comparison, native resolution and a real limit", async ({ page }) => {
  if (process.env.CI) test.slow();
  await page.keyboard.press("?");
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await button(page, "Use light theme").click();
  await page.reload();
  await expect(button(page, "Use dark theme")).toBeVisible();
  await page.getByText("fjord-export.png").click();
  await expect(button(page, "Download original")).toBeEnabled();
  await expect(button(page, "Output")).toHaveAttribute("aria-pressed", "true");
  await expect(button(page, "Show original")).toBeDisabled();
  await button(page, "Compress").click();
  await expect(button(page, "Download")).toBeEnabled();
  await expect(button(page, "Output")).toHaveAttribute("aria-pressed", "true");
  await expect(button(page, "Show original")).toBeEnabled();
  await button(page, "Compress").evaluate((el) => el.blur());
  await page.keyboard.down("Space");
  await expect(page.getByText("Differences amplified 8×")).toBeVisible();
  await page.keyboard.up("Space");
  await page.keyboard.press("l");
  await expect(page.locator(".lens")).toBeVisible();
  await page.keyboard.press("l");
  await button(page, "Compare").click();
  const slider = page.getByRole("slider", { name: "Compare original with output" });
  await slider.press("Home");
  await expect(slider).toHaveValue("0");
  await button(page, "Output").click();
  await button(page, "Compare").click();
  await expect(slider).toHaveValue("0");
  await button(page, "Expand preview").click();
  const expanded = page.getByRole("dialog");
  await expect(expanded.getByRole("button", { name: "Compare" })).toHaveAttribute("aria-pressed", "true");
  const split = expanded.getByRole("slider");
  await expect(split).toHaveValue("0");
  await split.dblclick({ position: { x: 30, y: 40 } });
  await expect(split).toHaveValue("50");
  await button(page, "Close expanded preview").click();
  await button(page, "JPEG").click();
  await field(page, "Size limit", "500 KB");
  const reduced = await save(page);
  expect(reduced.name).toBe("fjord-export.jpg");
  expect(reduced.data.byteLength).toBeLessThanOrEqual(500000);
  const meta = await sharp(reduced.data).metadata();
  expect(meta.format).toBe("jpeg");
  expect(meta.width).toBeLessThan(3200);
  await page.getByLabel("Allow resizing to fit").uncheck();
  // Fitting the full 3200px JPEG can take several encoder passes on shared runners.
  const native = await save(page, "Download", process.env.CI ? 45_000 : undefined);
  expect(native.data.byteLength).toBeLessThanOrEqual(500000);
  expect((await sharp(native.data).metadata()).width).toBe(3200);
  await field(page, "Size limit", "20 B");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator(".result .sizes span")).toContainText("12.6 MB");
  await expect(page.locator(".result .sizes strong")).toBeVisible();
  await expect(button(page, "Download")).toBeDisabled();
  await button(page, "Remove size limit").click();
  await expect(button(page, "Download")).toBeEnabled();
});

for (const format of ["PNG", "AVIF", "WebP"]) {
  test(`convert a transparent image to ${format} and verify its pixels`, async ({ page }) => {
    const source = await sharp({
      create: {
        width: 480,
        height: 320,
        channels: 4,
        background: { r: 80, g: 127, b: 230, alpha: 0.5 },
      },
    })
      .png()
      .toBuffer();
    await page
      .locator("input[type=file]")
      .setInputFiles({ name: "art.png", mimeType: "image/png", buffer: source });
    await field(page, "Longest side", "240");
    await button(page, format).click();
    const output = await save(page);
    const decoder = sharp(output.data);
    const metadata = await decoder.metadata();
    expect(metadata.width).toBe(240);
    expect(metadata.format).toBe(format === "AVIF" ? "heif" : format.toLowerCase());
    const pixels = await decoder.raw().toBuffer();
    expect(pixels[3]).toBeGreaterThanOrEqual(125);
    expect(pixels[3]).toBeLessThanOrEqual(130);
  });
}

test("manual conversion, rename, metadata, preset reuse and clipboard", async ({
  page,
  context,
  browserName,
}) => {
  if (browserName === "chromium") await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const source = await sharp("tests/fixtures/photo-1018.jpg")
    .resize(480)
    .withExif({ IFD0: { Artist: "Unit Test" } })
    .jpeg()
    .toBuffer();
  const file = { name: "green.jpg", mimeType: "image/jpeg", buffer: source };
  const input = page.locator("input[type=file]");
  await input.setInputFiles(file);
  await field(page, "Size limit", "1 MB");
  expect((await save(page, "Download original")).data.equals(source)).toBeTruthy();
  await page.getByLabel("Always re-encode").check();
  const encoded = await save(page);
  expect((await sharp(encoded.data).metadata()).exif).toBeUndefined();
  await button(page, "Remove size limit").click();
  await field(page, "Longest side", "240");
  await button(page, "WebP").click();
  await button(page, "Presets").click();
  await page.getByPlaceholder("Preset name").fill("Small web image");
  await button(page, "Save preset").click();
  await page.keyboard.press("Escape");
  await button(page, "Close file").click();
  await page.evaluate(() => {
    const key = "filesmith.presets.v1";
    const saved = JSON.parse(localStorage.getItem(key)!);
    localStorage.setItem(key, JSON.stringify([null, ...saved, {
      name: "Mixed", settings: { quality: 0.7, pdfMode: "smart" },
    }]));
  });
  await page.reload();
  await input.setInputFiles(file);
  await button(page, "Presets").click();
  await expect(page.locator(".saved").filter({ hasText: "Mixed" })).toContainText("70% quality");
  await expect(page.locator(".saved").filter({ hasText: "Mixed" })).not.toContainText("PDF quality");
  await page.getByText("Small web image").click();
  await expect(button(page, "Download")).toBeEnabled();
  await page.getByTitle("Rename output").click();
  await expect(button(page, "Confirm filename")).toHaveCount(0);
  const renameInput = page.getByLabel("Output filename", { exact: true });
  await renameInput.fill("meeting");
  await expect(page.locator(".file-nav strong")).toHaveText("meeting.webp");
  await renameInput.press("Enter");
  const renamed = await save(page);
  expect(renamed.name).toBe("meeting.webp");
  const zip = await save(page, "Download as ZIP");
  expect(Buffer.from(unzipSync(zip.data)[renamed.name]).equals(renamed.data)).toBeTruthy();
  if (browserName !== "chromium") return;
  await button(page, "Copy").click();
  await expect(page.getByText("Image copied to clipboard")).toBeVisible();
  expect(await page.evaluate(async () => (await navigator.clipboard.read())[0].types)).toContain("image/png");
});

test("multi-page PDF, pass-through, navigation, blocked export and recovery", async ({ page }) => {
  await page.getByText("scan-pack.pdf").click();
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await expect(button(page, "Save options")).toContainText("1.28 MB");
  await button(page, "Save options").click();
  await expect(page.locator(".pdf-drawer")).toHaveClass(/open/);
  await field(page, "Size limit", "2 MB");
  const untouched = await save(page, "Download original");
  expect(untouched.data.equals(await readFile(samples + "scan-pack.pdf"))).toBeTruthy();
  await field(page, "Size limit", "350 KB");
  await expect(button(page, "Download")).toBeEnabled();
  await button(page, "Next page").click();
  await expect(page.getByLabel("Go to page")).toHaveValue("2");
  await expect(page.locator('.pdf-page[data-page="2"] canvas')).toBeVisible();
  const output = await save(page);
  expect(output.data.length).toBeLessThanOrEqual(350_000);
  const task = getDocument({ data: new Uint8Array(output.data) });
  const pdf = await task.promise;
  expect(pdf.numPages).toBe(9);
  await task.destroy();
  await field(page, "Size limit", "1 KB");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator(".result .sizes span")).toContainText("1.28 MB");
  await expect(page.locator(".result .sizes strong")).toBeVisible();
  await expect(button(page, "Download")).toBeDisabled();
  await button(page, "Reset settings").click();
  await expect(button(page, "Download original")).toBeEnabled();
});

test("exclude broken files and keep individual settings in a ZIP with duplicate names", async ({ page }) => {
  const photo = {
    name: "scene.jpg",
    mimeType: "image/jpeg",
    buffer: await readFile("tests/fixtures/photo-1018.jpg"),
  };
  await page
    .locator("input[type=file]")
    .setInputFiles([photo, photo, { ...photo, name: "broken.jpg", buffer: Buffer.from("bad") }]);
  await expect(page.getByText("2 of 3 ready")).toBeVisible();
  await expect(button(page, "Download ZIP (2)")).toBeEnabled();
  await expect(button(page, "Download ZIP (2)")).toHaveClass("secondary");
  await button(page, "Adjust by percentage").click();
  await expect(page.getByRole("slider", { name: "Target size" })).toHaveCSS("background-size", "0% 100%");
  await page.locator(".file-info").first().click();
  await field(page, "Longest side", "900");
  await button(page, "Batch, 3 files").click();
  await field(page, "Longest side", "410");
  await expect(page.getByText("1 file has custom settings.")).toBeVisible();
  const zip = await save(page, "Download ZIP (2)");
  await expect(button(page, "Download ZIP (2)")).toHaveClass("primary");
  const entries = Object.values(unzipSync(zip.data));
  expect(entries.length).toBe(2);
  const widths = await Promise.all(entries.map(async (data) => (await sharp(data).metadata()).width));
  expect(widths).toEqual([900, 410]);
  await button(page, "Clear all").click();
  await button(page, "Remove all files").click();
  await expect(button(page, "Choose files")).toBeVisible();
});

test("mobile layout, pasted files, rapid edits, cancellation and a new session", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  const fits = async () =>
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBeTruthy();
  await fits();
  await page.route("**/__fixtures__/photo-1018.jpg", async (route) => {
    await route.fulfill({ contentType: "image/jpeg", body: await readFile("tests/fixtures/photo-1018.jpg") });
  });
  await page.evaluate(async () => {
    const blob = await (await fetch("/__fixtures__/photo-1018.jpg")).blob();
    const transfer = new DataTransfer();
    transfer.items.add(new File([blob], "sample.jpg", { type: blob.type }));
    const event = new Event("paste", { cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: transfer });
    window.dispatchEvent(event);
  });
  await button(page, "AVIF").click();
  await button(page, "WebP").click();
  await button(page, "JPEG").click();
  await field(page, "Longest side", "600");
  const output = await save(page);
  const metadata = await sharp(output.data).metadata();
  expect(metadata.format).toBe("jpeg");
  expect(metadata.width).toBe(600);
  await fits();
  // Hold the codec download so even a fast machine closes during a live job.
  const codec = "**/avif_enc-*.wasm";
  await page.route(codec, () => {});
  const loading = page.waitForRequest(codec);
  const started = page.waitForEvent("worker", (worker) => worker.url().includes("image.worker"));
  await button(page, "AVIF").click();
  const [worker] = await Promise.all([started, loading]);
  await button(page, "Close file").click();
  await expect.poll(() => page.workers().includes(worker)).toBe(false);
  await page.unroute(codec);
  await button(page, "Try a batch").click();
  await expect(page.getByText("4 of 4 ready")).toBeVisible();
  await fits();
});

test("pinned batch tab, scrolling, keyboard selection and adjacent tab close", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 800 });
  const buffer = await sharp("tests/fixtures/photo-1018.jpg").resize(240).jpeg().toBuffer();
  const files = Array.from({ length: 7 }, (_, i) => ({
    name: "Long filename for the mountain trip " + (i + 1) + ".jpg",
    mimeType: "image/jpeg",
    buffer,
  }));
  await page.locator("input[type=file]").setInputFiles(files);
  const batch = button(page, "Batch, 7 files");
  await expect(batch).toHaveAttribute("aria-current", "page");
  await expect(button(page, "Scroll tabs right")).toBeEnabled();
  await button(page, "Scroll tabs right").click();
  await expect(button(page, "Scroll tabs left")).toBeEnabled();
  await batch.press("End");
  const last = button(page, files[6].name);
  await expect(last).toHaveAttribute("aria-current", "page");
  await expect(last).toBeInViewport({ ratio: 0.95 });
  await button(page, "Adjust by percentage").click();
  await page.getByRole("slider", { name: "Target size" }).press("ArrowLeft");
  await expect(last).toHaveAttribute("aria-current", "page");
  await last.press("ArrowLeft");
  await expect(button(page, files[5].name)).toBeFocused();
  await button(page, "Close " + files[5].name).click();
  await expect(last).toHaveAttribute("aria-current", "page");
  await page.setViewportSize({ width: 320, height: 640 });
  await expect(last).toBeInViewport({ ratio: 0.95 });
  await button(page, "Batch, 6 files").click();
  await expect(page.locator(".batch")).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
  await page.locator(".file-info").nth(2).click();
  await expect(button(page, files[2].name)).toHaveAttribute("aria-current", "page");
  await expect(button(page, files[2].name)).toBeInViewport({ ratio: 0.95 });
  await page.keyboard.press("Escape");
  await expect(page.locator(".batch")).toBeVisible();
});

test("target slider scales with a small file, accepts exact units and resets to automatic", async ({
  page,
}) => {
  const jpeg = await sharp("tests/fixtures/photo-1018.jpg").resize(500).jpeg({ quality: 90 }).toBuffer();
  await page
    .locator("input[type=file]")
    .setInputFiles({ name: "small.jpg", mimeType: "image/jpeg", buffer: jpeg });
  const slider = page.getByRole("slider", { name: "Target size" });
  await expect(slider).toBeHidden();
  await button(page, "Adjust by percentage").click();
  await expect(slider).toHaveValue("100");
  await expect(slider).toHaveCSS("background-size", "0% 100%");
  await expect(page.getByText("Source · JPG")).toBeVisible();
  await expect(button(page, "Download original")).toHaveClass("secondary");
  await expect(button(page, "500 KB")).toHaveCount(0);
  await slider.fill("50");
  const target = Math.floor(jpeg.length / 200) * 100;
  await expect(page.locator("#limit")).toHaveValue(String(target / 1000));
  await expect(button(page, "KB")).toHaveAttribute("aria-pressed", "true");
  expect((await save(page)).data.length).toBeLessThanOrEqual(target);
  await field(page, "Size limit", "14 KB");
  expect((await save(page)).data.length).toBeLessThanOrEqual(14000);
  await slider.press("End");
  await expect(page.locator("#limit")).toHaveValue("");
  await expect(button(page, "Download original")).toBeEnabled();
});

test("size units follow the buttons, typed suffixes and slider in single and batch views", async ({ page }) => {
  for (const batch of [false, true]) {
    await page.goto(batch ? "/?demo=batch" : "/?demo=1");
    const name = batch ? "Size limit per file" : "Size limit";
    const input = page.getByLabel(name, { exact: true });
    const unit = page.getByRole("group", { name: "Size limit unit" });
    const slider = page.getByRole("slider", { name: "Target size" });
    await expect(button(page, batch ? "Download ZIP (4)" : "Download original")).toBeEnabled();
    await button(page, "Adjust by percentage").click();
    await unit.getByRole("button", { name: "KB" }).click();
    await expect(input).toHaveValue("");
    await input.fill("10000");
    await input.blur();
    await expect(input).toHaveValue("10");
    await expect(button(page, "MB")).toHaveAttribute("aria-pressed", "true");
    await unit.getByRole("button", { name: "KB" }).click();
    await expect(input).toHaveValue("10");
    await expect(slider).toHaveAttribute("aria-valuetext", "10 KB");
    await field(page, name, "5");
    await expect(slider).toHaveAttribute("aria-valuetext", "5 KB");
    await field(page, name, "90 mb");
    await expect(input).toHaveValue("90");
    await expect(button(page, "MB")).toHaveAttribute("aria-pressed", "true");
    await field(page, name, "69kb");
    await expect(input).toHaveValue("69");
    await expect(button(page, "KB")).toHaveAttribute("aria-pressed", "true");
    await field(page, name, "70 kb");
    await expect(input).toHaveValue("70");
    await field(page, name, "0.5 MB");
    await expect(input).toHaveValue("500");
    await expect(button(page, "KB")).toHaveAttribute("aria-pressed", "true");
    await slider.fill("50");
    await expect(input).toHaveValue(/^6(\.\d{1,2})?$/);
    await expect(button(page, "MB")).toHaveAttribute("aria-pressed", "true");
    await slider.fill("5");
    await expect(button(page, "KB")).toHaveAttribute("aria-pressed", "true");
    await expect(input).toHaveValue(/^\d{3}$/);
    await slider.press("ArrowRight");
    await expect(slider).toHaveValue("6");
    await button(page, "Remove size limit").click();
    await expect(input).toHaveValue("");
    await expect(slider).toHaveValue("100");
  }
});

test("settings stay anchored and the result shows the blocking error", async ({ page }) => {
  await page.goto("/?demo=1");
  await expect(button(page, "Download original")).toBeEnabled();
  const controlsTop = () => page.locator(".controls").evaluate((el) => el.getBoundingClientRect().top);
  const idleTop = await controlsTop();

  await button(page, "Compress").click();
  await expect(button(page, "Download")).toBeEnabled();
  await expect(page.locator(".result .size-meter")).toHaveCount(1);
  expect(await controlsTop()).toBe(idleTop);

  await field(page, "Size limit", "20 B");
  const result = page.locator(".result");
  await expect(result.getByRole("alert")).toBeVisible();
  await expect(result).toContainText("Over limit");
  await expect(result).not.toContainText("smaller");
  await expect(result.locator(".size-meter")).toHaveCount(0);
  await expect(result.locator(".warning")).toHaveCount(0);
  expect(await controlsTop()).toBe(idleTop);
});

test("default PDF sample supports text editing, forms, redaction and smart compression, and home includes video", async ({
  page,
}) => {
  await expect(page.getByText("ridge-clip.mp4")).toBeVisible();
  await page.getByText("ridge-clip.mp4").click();
  await expect(button(page, "Download original")).toBeEnabled({ timeout: 20000 });
  await expect(page.getByText("1280 × 720 · H.264 · 30 fps")).toBeVisible();
  await button(page, "Close file").click();

  await page.getByText("scan-pack.pdf").click();
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await expect(button(page, "Save options")).toContainText("1.28 MB");
  await button(page, "Edit text").click();
  await expect(page.locator(".pdf-run").first()).toBeVisible();
  await expect(button(page, "Edit Form FS-104")).toBeVisible();
  await button(page, "Fill forms").click();
  await expect(page.getByLabel("Full name")).toHaveValue("Jordan Rivera");
  await expect(page.getByLabel("Department")).toHaveValue("Field Survey");
  await expect(page.getByLabel("Certify accuracy")).toBeChecked();
  await page.getByLabel("Full name").fill("Taylor Brooks");
  await expect(button(page, "Save options")).toHaveClass(/has-changes/);
  await button(page, "Save options").click();
  await expect(button(page, "Download")).toBeEnabled();
  const out = await save(page);
  const task = getDocument({ data: new Uint8Array(out.data) });
  const pdf = await task.promise;
  expect(pdf.numPages).toBe(9);
  const annots = await (await pdf.getPage(1)).getAnnotations();
  expect(annots.some((a) => a.fieldName === "Full name" && a.fieldValue === "Taylor Brooks")).toBe(true);
  expect(annots.some((a) => a.url === "https://example.org/filing-instructions")).toBe(true);
  await task.destroy();
});

test("mixed batches keep file settings separate and show the selected format when collapsed", async ({ page }) => {
  await button(page, "Try a batch").click();
  await expect(page.getByText("4 of 4 ready")).toBeVisible();
  const groups = page.locator(".controls > details > summary");
  await expect(groups).toHaveText([/Images/, /PDFs/, /Audio/, /Video/]);
  const images = groups.first();
  await images.click();
  await button(page, "WebP").click();
  await images.click();
  await expect(images).toContainText("WebP");
  await expect(page.getByRole("group", { name: "Output format" })).toBeHidden();
  await groups.last().click();
  await expect(page.getByRole("group", { name: "Video format" })).toBeVisible();
  await button(page, "Reset settings").click();
  await expect(images).toContainText("Auto");
});

test("double-clicking single and multi-file tab titles renames files", async ({ page }) => {
  await page.getByText("fjord-export.png").click();
  await expect(button(page, "Download original")).toBeEnabled();
  const singleTitle = page.locator(".file-nav strong");
  await expect(singleTitle).toHaveText("fjord-export.png");
  await singleTitle.dblclick();
  const input = page.getByLabel("Tab filename", { exact: true });
  await expect(input).toHaveValue("fjord-export");
  await input.fill("discarded");
  await input.press("Escape");
  await expect(singleTitle).toHaveText("fjord-export.png");
  await singleTitle.dblclick();
  await input.fill("cover");
  await input.press("Enter");
  await expect(singleTitle).toHaveText("cover.png");
  expect((await save(page, "Download original")).name).toBe("cover.png");

  const second = await sharp({
    create: { width: 64, height: 64, channels: 3, background: { r: 30, g: 120, b: 200 } },
  })
    .png()
    .toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "badge.png", mimeType: "image/png", buffer: second });
  const badgeTab = page.locator(".file-tab .tab-open", { hasText: "badge.png" });
  await expect(badgeTab).toBeVisible();
  await badgeTab.dblclick();
  await expect(input).toHaveValue("badge");
  await input.fill("emblem");
  await input.press("Enter");
  await expect(page.locator(".file-tab .tab-open", { hasText: "emblem.png" })).toBeVisible();
  expect((await save(page, "Download original")).name).toBe("emblem.png");
});
