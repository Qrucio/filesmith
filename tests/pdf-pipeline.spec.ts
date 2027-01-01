import { button } from "./controls";
import { PDFDict, PDFDocument, PDFHexString, PDFName, PDFString } from "pdf-lib";
import { unzipSync } from "fflate";
import { expect, test, type Page } from "@playwright/test";
import sharp from "sharp";
import { createQpdfImageStreams } from "@lipoe/browser-qpdf";
import { readFile } from "node:fs/promises";
import { getDocument, OPS } from "pdfjs-dist/legacy/build/pdf.mjs";
import {
  scanBatch,
  repeatedGlyphs,
  repeatedPhoto,
  largeScan,
  oversizePages,
  ownerProtectedPdf,
  interactivePdf,
  link,
  lockedPdf,
  partialRedactionPdf,
  photo,
  profiledScan,
  title,
  wrappedPhoto,
} from "./pdf-fixture";


async function open(page: Page, buffer: Buffer) {
  await page.goto("/");
  await page
    .locator('input[type="file"]')
    .setInputFiles({ name: "notes.pdf", mimeType: "application/pdf", buffer });
}

async function openExport(page: Page) {
  const drawer = page.locator(".pdf-drawer");
  if (!(await drawer.evaluate((el) => el.classList.contains("open")))) {
    await button(page, "Save options").click();
    await expect(drawer).toHaveClass(/open/);
  }
}

async function download(page: Page) {
  await openExport(page);
  const [file] = await Promise.all([page.waitForEvent("download"), button(page, "Download").click()]);
  return readFile(await file.path());
}

async function inspect(bytes: Buffer) {
  const task = getDocument({
    data: new Uint8Array(bytes),
    standardFontDataUrl: process.cwd() + "/node_modules/pdfjs-dist/standard_fonts/",
  });
  try {
    const pdf = await task.promise;
    expect(pdf.numPages).toBe(1);
    const page = await pdf.getPage(1);
    expect(page.view).toEqual([0, 0, 612, 792]);
    const ops = await page.getOperatorList();
    const paint = ops.argsArray[ops.fnArray.indexOf(OPS.paintImageXObject)];
    expect(paint).toBeDefined();
    return {
      width: paint[1],
      text: (await page.getTextContent()).items.map((item) => "str" in item && item.str),
      annotations: await page.getAnnotations(),
      fields: await pdf.getFieldObjects(),
    };
  } finally {
    await task.destroy();
  }
}

test("Automatic and Lossless preserve PDF structure and only Automatic resamples the embedded photo", async ({
  page,
}) => {
  const source = interactivePdf();
  await open(page, source);
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await expect(button(page, "Save options")).toBeVisible();
  await openExport(page);
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Compress").click();
  await expect(button(page, "Rasterize")).toBeHidden();
  await page.locator(".pdf-advanced summary").click();
  await expect(button(page, "Automatic")).toHaveAttribute("aria-pressed", "true");
  for (const mode of ["Automatic", "Lossless"]) {
    if (mode === "Lossless") await button(page, mode).click();
    const bytes = await download(page);
    expect(bytes.length).toBeLessThan(source.length);
    expect(bytes.includes(photo)).toBe(mode === "Lossless");
    const pdf = await inspect(bytes);
    // The photo spans seven inches at the default 150 DPI.
    expect(pdf.width).toBe(mode === "Automatic" ? 1050 : 3200);
    expect(pdf.text).toContain(title);
    expect(pdf.fields?.get("Observer")).toMatchObject([{ value: "Ada", editable: true }]);
    expect(pdf.annotations).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ subtype: "Link", url: link }),
        expect.objectContaining({
          subtype: "Widget",
          fieldName: "Observer",
          fieldValue: "Ada",
          hasAppearance: true,
          textContent: ["Ada"],
        }),
      ]),
    );
  }
});

test("A size limit preserves the photo when possible and never overrides Lossless", async ({ page }) => {
  await open(page, interactivePdf());
  await openExport(page);
  const limit = page.getByLabel("Size limit", { exact: true });
  await limit.fill("745 KB");
  await limit.press("Enter");
  const bytes = await download(page);
  expect(bytes.length).toBeLessThanOrEqual(745000);
  expect(bytes.includes(photo)).toBe(true);
  await page.locator(".pdf-advanced summary").click();
  await button(page, "Lossless").click();
  await page.locator("#limit").fill("500 KB");
  await page.locator("#limit").press("Enter");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(button(page, "Download")).toBeDisabled();
});

test("Rasterize flattens a PDF only when explicitly selected", async ({ page }) => {
  await open(page, interactivePdf());
  await openExport(page);
  await page.locator(".pdf-advanced summary").click();
  await button(page, "Rasterize").click();
  await expect(page.locator(".warning").filter({ hasText: /links/i }).first()).toBeVisible();
  const pdf = await inspect(await download(page));
  expect(pdf.text).toEqual([]);
  expect(pdf.annotations).toEqual([]);
  expect(pdf.fields).toBeNull();
});

test("PDF signature markers and password protection prevent rewriting", async ({ page }) => {
  for (const marker of ["flagged", "unflagged"] as const) {
    await open(page, interactivePdf(marker));
    await expect(page.getByRole("alert")).toContainText(/sign/i);
    await openExport(page);
    await expect(page.getByRole("alert")).toContainText(/sign/i);
    await expect(button(page, "Download")).toBeDisabled();
  }
  await open(page, ownerProtectedPdf());
  await expect(page.getByRole("alert")).toContainText(/encrypted/i);
  await openExport(page);
  await expect(page.getByRole("alert")).toContainText(/encrypted/i);
  await expect(button(page, "Download")).toBeDisabled();
  await open(page, lockedPdf());
  await expect(page.getByRole("alert")).toContainText(/password/i);
  await openExport(page);
  await expect(page.getByRole("alert")).toContainText(/password/i);
  await expect(button(page, "Download")).toBeDisabled();
});

test("Automatic preserves single-channel grayscale scans after rapid mode changes", async ({ page }) => {
  const gray = await sharp(photo).toColourspace("b-w").jpeg({ quality: 90 }).toBuffer();
  await open(page, interactivePdf(undefined, gray));
  await openExport(page);
  await page.locator(".pdf-advanced summary").click();
  await button(page, "Rasterize").click();
  await button(page, "Lossless").click();
  await button(page, "Automatic").click();
  const data = await download(page);
  expect(data.length).toBeLessThan(gray.length);
  const qpdf = await createQpdfImageStreams();
  const pdf = qpdf.loadPdf(data);
  if (!pdf.ok) throw new Error(pdf.error);
  try {
    const images = pdf.value.getImages();
    if (!images.ok) throw new Error(images.error);
    expect(images.value).toHaveLength(1);
    const [image] = images.value;
    expect(image.colorSpace).toBe("/DeviceGray");
    const stream = pdf.value.readImage(image.objId, image.generation);
    if (!stream.ok) throw new Error(stream.error);
    expect(await sharp(stream.value.data).metadata()).toMatchObject({ channels: 1, width: 1050 });
  } finally {
    pdf.value.close();
  }
});

test("a mixed ZIP honors per-PDF settings, even after changes to the batch", async ({ page }) => {
  await page.goto("/");
  const pdf = { name: "notes.pdf", mimeType: "application/pdf", buffer: interactivePdf() };
  await page
    .locator("input[type=file]")
    .setInputFiles([
      pdf,
      { ...pdf, name: "copy.pdf" },
      { name: "source.jpg", mimeType: "image/jpeg", buffer: photo },
    ]);
  await page.locator(".file-info").first().click();
  await openExport(page);
  await page.locator(".pdf-advanced summary").click();
  await button(page, "Lossless").click();
  await expect(page.locator("#dpi")).toHaveCount(0);
  await button(page, "Batch, 3 files").click();
  await button(page, "Compress").click();
  await page.locator(".pdf-advanced summary").click();
  await page.locator("#dpi").selectOption("96");
  await expect(page.getByText("3 of 3 ready")).toBeVisible();
  const [file] = await Promise.all([page.waitForEvent("download"), button(page, "Download ZIP (3)").click()]);
  const entries = unzipSync(await readFile(await file.path()));
  expect(Object.keys(entries)).toHaveLength(3);
  expect(Buffer.from(entries["notes.optimized.pdf"]).includes(photo)).toBe(true);
  const copy = await inspect(Buffer.from(entries["copy.optimized.pdf"]));
  expect(copy.width).toBe(672);
  expect(copy.text).toContain(title);
});

test("Automatic compresses a 72 DPI scan while preserving its indirect ICC profile and native dimensions", async ({
  page,
}) => {
  const jpeg = await sharp(photo)
    .resize(1200, 800)
    .withMetadata({ orientation: 1 })
    .jpeg({ quality: 98 })
    .toBuffer();
  const { icc } = await sharp(jpeg).metadata();
  if (!icc) throw new Error("Missing test color profile");
  const source = profiledScan(jpeg, icc);
  await open(page, source);
  await openExport(page);
  await button(page, "Compress").click();
  const data = await download(page);
  expect(data.length).toBeLessThan(source.length * 0.65);
  const qpdf = await createQpdfImageStreams();
  const pdf = qpdf.loadPdf(data);
  if (!pdf.ok) throw new Error(pdf.error);
  try {
    const images = pdf.value.getImages();
    if (!images.ok) throw new Error(images.error);
    const [image] = images.value;
    const space = image.colorSpaceInfo;
    if (space?.family !== "ICCBased" || !space.iccProfile) throw new Error("Lost ICC profile");
    const profile = pdf.value.readImage(space.iccProfile.objId, space.iccProfile.generation);
    if (!profile.ok) throw new Error(profile.error);
    expect(Buffer.from(profile.value.data).equals(icc)).toBe(true);
    const stream = pdf.value.readImage(image.objId, image.generation);
    if (!stream.ok) throw new Error(stream.error);
    expect(await sharp(stream.value.data).metadata()).toMatchObject({ width: 1200, height: 800, channels: 3 });
  } finally {
    pdf.value.close();
  }
});

test("PDF placement overrides EXIF rotation inside a wrapped JPEG with an identity decode array", async ({
  page,
}) => {
  const jpeg = await sharp(photo)
    .resize(1200, 800)
    .withMetadata({ orientation: 6 })
    .jpeg({ quality: 95 })
    .toBuffer();
  const source = wrappedPhoto(jpeg);
  await open(page, source);
  await openExport(page);
  await button(page, "Compress").click();
  const out = await download(page);
  expect(out.length).toBeLessThan(source.length * 0.7);
  const task = getDocument({ data: new Uint8Array(out), stopAtErrors: true });
  try {
    const pdf = await task.promise;
    const ops = await (await pdf.getPage(1)).getOperatorList();
    expect(ops.argsArray[ops.fnArray.indexOf(OPS.paintImageXObject)].slice(1, 3)).toEqual([750, 500]);
  } finally {
    await task.destroy();
  }
});

test("Rasterize uses the highest safe resolution across all pages, including rotated A3", async ({ page }) => {
  await open(page, oversizePages(true));
  await openExport(page);
  await page.locator(".pdf-advanced summary").click();
  await button(page, "Rasterize").click();
  await page.locator("#dpi").selectOption("300");
  const bytes = await download(page);
  await expect(page.locator(".result")).toContainText("294 DPI");
  const task = getDocument({ data: new Uint8Array(bytes), stopAtErrors: true });
  try {
    const pdf = await task.promise;
    expect(pdf.numPages).toBe(2);
    const large = await pdf.getPage(2);
    expect(large.view).toEqual([0, 0, 1190.55, 841.89]);
    const ops = await large.getOperatorList();
    expect(ops.argsArray[ops.fnArray.indexOf(OPS.paintImageXObject)].slice(1, 3)).toEqual([4861, 3438]);
  } finally {
    await task.destroy();
  }
});

test("an unreachable automatic limit explains why without suggesting rasterization", async ({ page }) => {
  await open(page, oversizePages());
  await openExport(page);
  const limit = page.locator("#limit");
  await limit.fill("100 B");
  await limit.press("Enter");
  await expect(page.getByRole("alert")).toContainText(/no photos.*raise the limit/i);
  await expect(page.locator(".result .sizes span")).toBeVisible();
  await expect(page.locator(".result .sizes strong")).toBeVisible();
  await expect(button(page, "Rasterize")).toBeHidden();
  await expect(button(page, "Download")).toBeDisabled();
});

test("Automatic compresses oversized 20 and 25 MP Adobe scans with bounded canvas dimensions", async ({
  page,
}) => {
  test.slow();
  for (const width of [5000, 6250]) {
    const jpeg = await sharp(photo).resize(width, 4000).jpeg({ quality: 95 }).toBuffer();
    const source = largeScan(jpeg, width, 4000);
    await open(page, source);
    await openExport(page);
    await button(page, "Compress").click();
    await expect(page.locator(".result")).toContainText("1 image optimized", { timeout: 35000 });
    const bytes = await download(page);
    expect(bytes.length).toBeLessThan(source.length);
    const qpdf = await createQpdfImageStreams();
    const doc = qpdf.loadPdf(bytes);
    if (!doc.ok) throw new Error(doc.error);
    try {
      const images = doc.value.getImages();
      if (!images.ok) throw new Error(images.error);
      const image = images.value[0];
      expect(image.width * image.height).toBeLessThanOrEqual(16777216);
      expect(image.width * image.height).toBeGreaterThan(16760000);
      expect(image.width / image.height).toBeCloseTo(width / 4000, 3);
    } finally {
      doc.value.close();
    }
  }
});

test("Automatic shares duplicate Type 3 glyphs and rejects larger raster output", async ({ page }) => {
  const source = repeatedGlyphs();
  await open(page, source);
  await openExport(page);
  await button(page, "Compress").click();
  await expect(page.getByRole("group", { name: "PDF compression" })).toBeHidden();
  await expect(page.locator(".result")).toContainText("Lossless compression");
  const automatic = await download(page);
  expect(automatic.length).toBeLessThan(source.length * 0.72);
  await page.locator(".pdf-advanced summary").click();
  await expect(page.locator("#pdf-quality")).toHaveCount(0);
  await button(page, "Rasterize").click();
  await expect(page.locator(".result")).toContainText("Rasterizing would increase");
  const fallback = await download(page);
  for (const file of [automatic, fallback]) {
    expect(file.length).toBeLessThan(source.length * 0.72);
    const task = getDocument({ data: new Uint8Array(file), stopAtErrors: true });
    try {
      const doc = await task.promise;
      const first = await doc.getPage(1);
      expect((await first.getTextContent()).items.map((item) => ("str" in item ? item.str : "")).join("")).toBe(
        "ABBA",
      );
      expect((await first.getAnnotations())[0].url).toBe(link);
      expect((await first.getOperatorList()).fnArray).not.toContain(OPS.paintImageXObject);
    } finally {
      await task.destroy();
    }
  }
});

test("duplicated photos are stored once with enough pixels for the largest use", async ({ page }) => {
  await open(page, repeatedPhoto());
  await openExport(page);
  await button(page, "Compress").click();
  const bytes = await download(page);
  await expect(page.locator(".result")).toContainText("1 image optimized");
  const task = getDocument({ data: new Uint8Array(bytes) });
  try {
    const pdf = await task.promise;
    expect(pdf.numPages).toBe(2);
    for (const i of [1, 2]) {
      const ops = await (await pdf.getPage(i)).getOperatorList();
      expect(ops.argsArray[ops.fnArray.indexOf(OPS.paintImageXObject)][1]).toBe(1050);
    }
  } finally {
    await task.destroy();
  }
});

test("fill and add text inline with repositioning, then verify output by default", async ({ page }) => {
  await open(page, interactivePdf());
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await expect(button(page, "Save options")).not.toHaveClass(/has-changes/);
  await openExport(page);
  await page.locator("#limit").fill("2 MB");
  await page.locator("#limit").press("Enter");
  await expect(button(page, "Download original")).toBeEnabled();
  await expect(button(page, "Show original")).toBeDisabled();
  await button(page, "Close save options").click();
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await button(page, "Fill forms").click();
  await page.getByLabel("Observer", { exact: true }).fill("Grace");
  await expect(button(page, "Save options")).toHaveClass(/has-changes/);
  await button(page, "Add text").click();
  await button(page, "Add text to page 1").press("Enter");
  // Typing happens inline without opening a modal dialog.
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const inlineInput = page.locator(".pdf-inline-textarea");
  await expect(inlineInput).toBeFocused();
  await inlineInput.fill("Reviewed");
  const moveHandle = button(page, "Move text box");
  const handleBox = (await moveHandle.boundingBox())!;
  const beforePos = (await inlineInput.boundingBox())!;
  await page.mouse.move(handleBox.x + handleBox.width / 2, handleBox.y + handleBox.height / 2);
  await page.mouse.down();
  await page.mouse.move(handleBox.x + 120, handleBox.y + 140, { steps: 5 });
  await page.mouse.up();
  const afterHandlePos = (await inlineInput.boundingBox())!;
  expect(afterHandlePos.x).toBeGreaterThan(beforePos.x + 80);
  expect(afterHandlePos.y).toBeGreaterThan(beforePos.y + 80);
  await button(page, "Done editing text").click();
  const placed = page.getByRole("button", { name: "Edit or move Reviewed" });
  const placedBefore = (await placed.boundingBox())!;
  await page.mouse.move(placedBefore.x + placedBefore.width / 2, placedBefore.y + placedBefore.height / 2);
  await page.mouse.down();
  await page.mouse.move(placedBefore.x + placedBefore.width / 2 + 60, placedBefore.y + placedBefore.height / 2 + 50, {
    steps: 5,
  });
  await page.mouse.up();
  const placedAfter = (await placed.boundingBox())!;
  expect(placedAfter.x).toBeGreaterThan(placedBefore.x + 30);
  expect(placedAfter.y).toBeGreaterThan(placedBefore.y + 30);
  // Read mode shows the output PDF by default without an extra Output toggle.
  await button(page, "Read").click();
  await expect(page.locator(".pdf-copy").filter({ hasText: "Reviewed" })).toBeVisible();
  await expect(button(page, "Show original")).toBeEnabled();
  await button(page, "Show original").click();
  await expect(page.locator(".pdf-copy").filter({ hasText: "Reviewed" })).toHaveCount(0);
  await button(page, "Show original").click();
  await expect(page.locator(".pdf-copy").filter({ hasText: "Reviewed" })).toBeVisible();
  const pdf = await inspect(await download(page));
  expect(pdf.fields?.get("Observer")).toMatchObject([{ value: "Grace" }]);
  expect(pdf.text).toContain("Reviewed");
  expect(pdf.text).toContain(title);
  expect(pdf.annotations).toEqual(expect.arrayContaining([expect.objectContaining({ url: link })]));
});

test("edit a PDF text run and undo or redo the replacement", async ({ page }) => {
  await open(page, interactivePdf());
  await button(page, "Edit text").click();
  await button(page, "Edit " + title).click();
  await page.getByLabel("Text", { exact: true }).fill("Revised notes");
  await button(page, "Apply").click();
  await expect(button(page, "Save options")).toHaveClass(/has-changes/);
  await button(page, "Undo").click();
  await expect(button(page, "Edit " + title)).toBeVisible();
  await button(page, "Redo").click();
  const result = await inspect(await download(page));
  expect(result.text).toContain("Revised notes");
  expect(result.text).not.toContain(title);
  expect(result.fields?.get("Observer")).toMatchObject([{ value: "Ada" }]);
});

async function redactFirstPage(page: Page, bottom: number) {
  await button(page, "Redact").click();
  const mask = page.getByLabel("Redact page 1", { exact: true });
  await expect(mask).toBeVisible();
  const box = (await mask.boundingBox())!;
  await page.mouse.move(box.x + box.width * 0.04, box.y + box.height * 0.05);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.75, box.y + box.height * bottom, { steps: 5 });
  await page.mouse.up();
}

async function expectRedactedPixels(bytes: Uint8Array) {
  const { data, info: { width, height } } = await sharp(bytes).greyscale().raw().toBuffer({ resolveWithObject: true });
  const pixel = (y: number) => data[Math.floor(height * y) * width + Math.floor(width * 0.2)];
  expect(pixel(0.1)).toBeLessThan(15);
  expect(pixel(0.02)).toBeGreaterThan(235);
}

test("redaction permanently masks pixels and discards the source, fields and links", async ({ page }) => {
  await open(page, interactivePdf());
  await expect(page.locator('[data-page="1"] canvas')).toBeAttached();
  await expect(page.locator('[data-page="1"] .pdf-page-preview')).toHaveCount(0);
  await redactFirstPage(page, 0.15);
  await expect(page.locator(".pdf-blackout")).toHaveCount(1);
  await expect(page.locator(".pdf-page-preview")).toHaveCount(0);
  // Returning to Read mode shows the flattened redacted output by default with no selectable text.
  await button(page, "Read").click();
  await expect(page.locator(".pdf-blackout")).toHaveCount(0);
  await expect(page.locator(".pdf-copy")).toHaveCount(0);
  await expect(button(page, "Save options")).toHaveClass(/has-changes/);
  await openExport(page);
  await page.locator("#limit").fill("3 MB");
  await page.locator("#limit").press("Enter");
  const data = await download(page);
  const pdf = await inspect(data);
  expect(pdf.fields).toBeNull();
  expect(pdf.annotations).toEqual([]);
  expect(pdf.text).toEqual([]);
  expect(data.includes(photo)).toBe(false);
  const instance = await createQpdfImageStreams();
  const result = instance.loadPdf(data);
  if (!result.ok) throw new Error(result.error);
  try {
    const images = result.value.getImages();
    if (!images.ok) throw new Error(images.error);
    expect(images.value).toHaveLength(1);
    const image = images.value[0];
    const read = result.value.readImage(image.objId, image.generation);
    if (!read.ok) throw new Error(read.error);
    await expectRedactedPixels(read.value.data);
  } finally {
    result.value.close();
  }
});

test("redacting one page leaves other pages, their text, links and forms intact", async ({ page }) => {
  await open(page, partialRedactionPdf());
  const scroll = page.getByLabel("PDF pages");
  await button(page, "Fill forms").click();
  await scroll.evaluate((el) => (el.scrollTop = el.scrollHeight));
  await page.getByLabel("Reviewer", { exact: true }).fill("Grace");
  await scroll.evaluate((el) => (el.scrollTop = 0));
  await redactFirstPage(page, 0.16);
  await button(page, "Read").click();
  await expect(page.locator('[data-page="1"] .pdf-copy')).toHaveCount(0);
  await page.getByLabel("PDF pages").evaluate((el) => (el.scrollTop = el.scrollHeight));
  await expect(page.locator('[data-page="2"] .pdf-copy').filter({ hasText: "Public summary" })).toBeVisible();

  const data = await download(page);
  expect(data.includes(photo)).toBe(false);
  expect(data.includes(Buffer.from("CONFIDENTIAL"))).toBe(false);
  expect(data.includes(Buffer.from("TOP-SECRET-KEY"))).toBe(false);
  expect(data.includes(Buffer.from("https://example.org/secret"))).toBe(false);
  const saved = await PDFDocument.load(data);
  const labels = saved.context.enumerateIndirectObjects().flatMap(([, object]) => {
    if (!(object instanceof PDFDict)) return [];
    const alt = object.lookupMaybe(PDFName.of("Alt"), PDFString, PDFHexString);
    return alt ? [alt.decodeText()] : [];
  });
  expect(labels).toEqual(["Public link label"]);

  const task = getDocument({
    data: new Uint8Array(data),
    standardFontDataUrl: process.cwd() + "/node_modules/pdfjs-dist/standard_fonts/",
  });
  try {
    const pdf = await task.promise;
    expect(pdf.numPages).toBe(2);
    const p1 = await pdf.getPage(1);
    const p2 = await pdf.getPage(2);
    expect((await p1.getTextContent()).items).toEqual([]);
    expect(await p1.getAnnotations()).toEqual([]);
    expect((await p1.getOperatorList()).fnArray).toContain(OPS.paintImageXObject);

    const p2Text = (await p2.getTextContent()).items.map((item) => ("str" in item ? item.str : ""));
    expect(p2Text).toContain("Public summary");
    expect((await p2.getOperatorList()).fnArray).not.toContain(OPS.paintImageXObject);
    expect(await p2.getAnnotations()).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ subtype: "Link", url: "https://example.org/public" }),
        expect.objectContaining({ subtype: "Widget", fieldName: "Reviewer", fieldValue: "Grace" }),
      ]),
    );
    const fields = await pdf.getFieldObjects();
    expect(fields?.has("SecretKey")).toBe(false);
    expect(fields?.get("Reviewer")).toMatchObject([{ value: "Grace", editable: true }]);
  } finally {
    await task.destroy();
  }
});

test("scroll through a document, jump by number, zoom and limit the mounted canvases", async ({ page }) => {
  await open(page, await readFile("public/samples/scan-pack.pdf"));
  await expect(page.locator(".pdf-footer")).toHaveCount(0);
  const scroll = page.getByLabel("PDF pages");
  const first = page.locator('[data-page="1"] canvas');
  await expect(first).toBeVisible();
  const painted = await first.elementHandle();
  await scroll.evaluate((el) => (el.scrollTop = el.scrollHeight));
  await expect(page.getByLabel("Go to page")).toHaveValue("9");
  await expect(page.locator(".pdf-page-total")).toHaveText("/ 9");
  await expect(page.locator('[data-page="9"] canvas')).toBeVisible();
  expect(await page.locator(".pdf-page canvas").count()).toBeLessThan(6);
  await expect(first).toHaveCount(0);
  await scroll.evaluate((el) => (el.scrollTop = 0));
  await expect(first).toBeVisible();
  expect(await painted!.evaluate((canvas) => canvas.isConnected)).toBe(true);
  await page.getByLabel("Go to page").click();
  await page.getByLabel("Go to page").fill("4");
  await page.getByLabel("Go to page").press("Enter");
  await expect(page.getByLabel("Go to page")).toHaveValue("4");
  await button(page, "Zoom in").click();
  await expect(button(page, "Fit width")).toHaveText("125%");
  await expect(page.locator('[data-page="4"] canvas')).toBeVisible();
});

test("Lossless is explicit and Show original toggles between output and original", async ({ page }) => {
  await open(page, interactivePdf());
  await expect(button(page, "Show original")).toBeDisabled();
  await openExport(page);
  await page.locator(".pdf-advanced summary").click();
  await button(page, "Lossless").click();
  const compress = button(page, "Compress");
  await expect(compress).toHaveAttribute("aria-pressed", "true");
  await expect(compress).toContainText("Lossless");
  await expect(button(page, "Read")).toHaveAttribute("aria-pressed", "true");
  await expect(page.locator(".pdf-page canvas").first()).toBeVisible();
  await expect(button(page, "Show original")).toBeEnabled();
  await button(page, "Show original").click();
  await expect(button(page, "Show original")).toHaveAttribute("aria-pressed", "true");
  await button(page, "Show original").click();
  await expect(button(page, "Show original")).toHaveAttribute("aria-pressed", "false");
  await compress.click();
  await expect(button(page, "Download original")).toBeEnabled();
  await expect(button(page, "Lossless")).toHaveAttribute("aria-pressed", "false");
  await expect(button(page, "Show original")).toBeDisabled();
});

test("pages thumbnail sidebar jumps between pages and toggles cleanly", async ({ page }) => {
  await open(page, await readFile("public/samples/scan-pack.pdf"));
  const thumbs = page.getByLabel("Page thumbnails", { exact: true });
  await expect(thumbs).toBeVisible();
  await expect(button(page, "Pages")).toHaveAttribute("aria-pressed", "true");
  await expect(thumbs.locator(".pdf-thumb")).toHaveCount(9);
  // Even the last page should be ready before scrolling the rail.
  await expect(thumbs.locator(".pdf-thumb-frame img")).toHaveCount(9);
  // Page 1 renders straight to a sharp canvas without a blurry preview; page 2
  // keeps a reading preview and starts its sharp canvas before scrolling.
  await expect(page.locator('[data-page="1"] .pdf-page-preview')).toHaveCount(0);
  await expect(page.locator('[data-page="1"] canvas')).toBeAttached();
  const second = page.locator('[data-page="2"]');
  const previewImage = second.locator(".pdf-page-preview");
  await expect.poll(() => previewImage.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(440);
  await expect(second.locator("canvas")).toBeAttached();
  const last = thumbs.locator('[data-thumb="9"] img');
  await expect.poll(() => last.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBeGreaterThan(0);
  const preview = await last.getAttribute("src");
  await expect(page.locator('[data-page="9"] canvas')).toHaveCount(0);
  await expect(thumbs.getByRole("button", { name: "Page 1", exact: true })).toHaveAttribute(
    "aria-current",
    "page",
  );

  const page4Thumb = thumbs.getByRole("button", { name: "Page 4", exact: true });
  await page4Thumb.click();
  await expect(page.getByLabel("Go to page")).toHaveValue("4");
  await expect(page4Thumb).toHaveAttribute("aria-current", "page");
  await expect(page.locator('.pdf-page[data-page="4"] canvas')).toBeVisible();

  await page4Thumb.press("End");
  await expect(page.locator('[data-page="9"] .pdf-page-preview')).toHaveAttribute("src", preview!);
  await expect(page.getByLabel("Go to page")).toHaveValue("9");
  await expect(thumbs.getByRole("button", { name: "Page 9", exact: true })).toHaveAttribute(
    "aria-current",
    "page",
  );

  await button(page, "Pages").click();
  await expect(thumbs).toBeHidden();
  await expect(button(page, "Pages")).toHaveAttribute("aria-pressed", "false");

  await button(page, "Pages").click();
  await expect(thumbs).toBeVisible();
  await expect(last).toHaveAttribute("src", preview!);
});

test("fullscreen keeps unified toolbar on auto-hide trigger with editing and export intact", async ({ page }) => {
  await open(page, await readFile("public/samples/scan-pack.pdf"));
  await expect(page.locator("header")).toBeVisible();
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await expect(page.locator(".pdf-toolbar")).toBeVisible();

  await button(page, "Fullscreen").click();
  await expect(page.locator("header")).toHaveCount(0);
  await expect(page.locator(".workspace")).toHaveClass(/pdf-viewer-only/);
  await expect(page.locator(".pdf-chrome")).toBeVisible();
  await expect(page.locator(".pdf-toolbar")).toBeVisible();

  const thumbs = page.getByLabel("Page thumbnails", { exact: true });
  await expect(thumbs).toBeVisible();
  await thumbs.getByRole("button", { name: "Page 3", exact: true }).click();
  await expect(page.getByLabel("Go to page")).toHaveValue("3");

  await button(page, "Zoom in").click();
  await expect(button(page, "Fit width")).toHaveText("125%");

  // Move away from the toolbar and scroll: unified toolbar fades out.
  await page.mouse.move(640, 400);
  await page.getByLabel("PDF pages").evaluate((el) => {
    el.scrollTop += 180;
  });
  await expect(page.locator(".pdf-chrome")).toHaveClass(/hidden/);
  await expect(page.locator(".pdf-chrome")).toBeHidden();

  // Moving the cursor to the top edge slides the unified toolbar back in.
  await page.mouse.move(640, 6);
  await expect(page.locator(".pdf-chrome")).not.toHaveClass(/hidden/);
  // Scrolling while the pointer remains at the trigger must not dismiss the toolbar.
  await page.getByLabel("PDF pages").evaluate(async (el) => {
    const scrolled = new Promise<void>((resolve) => {
      el.addEventListener("scroll", () => requestAnimationFrame(() => resolve()), { once: true });
    });
    el.scrollTop += el.scrollTop > 0 ? -1 : 1;
    await scrolled;
  });
  await expect(page.locator(".pdf-toolbar")).toBeVisible();

  // Editing tools and export drawer work directly inside fullscreen.
  await button(page, "Redact").click();
  await expect(button(page, "Redact")).toHaveAttribute("aria-pressed", "true");
  await button(page, "Read").click();
  await openExport(page);
  await expect(button(page, "Download original")).toBeEnabled();
  await page.keyboard.press("Escape");
  await expect(page.locator(".pdf-drawer")).toBeHidden();
  await expect(page.locator(".workspace")).toHaveClass(/pdf-viewer-only/);

  await button(page, "Pages").click();
  await expect(thumbs).toBeHidden();

  await button(page, "Exit fullscreen").click();
  await expect(page.locator("header")).toBeVisible();
  await expect(page.locator(".pdf-toolbar")).toBeVisible();

  await button(page, "Fullscreen").click();
  await expect(page.locator("header")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(page.locator("header")).toBeVisible();

  await page.setViewportSize({ width: 320, height: 640 });
  await button(page, "Fullscreen").click();
  await button(page, "Pages").click();
  await expect(thumbs).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBeTruthy();

  // A tap must not pin the toolbar as a mouse hover would.
  await page.mouse.move(250, 410);
  const toolbar = page.locator(".pdf-chrome");
  await toolbar.dispatchEvent("pointerover", { pointerType: "touch" });
  await expect(toolbar).toBeHidden();
  await toolbar.dispatchEvent("pointerout", { pointerType: "touch" });
  await expect(toolbar).toBeHidden();
  await page.keyboard.press("Tab");
  await expect(toolbar).toBeVisible();
});

test("captures the current PDF page as a PNG snapshot and copies it to the clipboard", async ({
  page,
  context,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "Clipboard read/write permission grant is Chromium-specific");
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);

  await open(page, await readFile("public/samples/scan-pack.pdf"));
  const capture = page.locator(".pdf-toolbar-right").getByRole("button", { name: "Capture page screenshot" });
  await expect(capture).toBeEnabled();

  await page.getByLabel("Page thumbnails", { exact: true }).getByRole("button", { name: "Page 4", exact: true }).click();
  await expect(page.getByLabel("Go to page")).toHaveValue("4");
  await expect(page.locator('.pdf-page[data-page="4"] canvas')).toBeVisible();

  await capture.click();
  await expect(page.getByText("Page 4 copied to clipboard")).toBeVisible();
  await expect(capture).toHaveAttribute("data-copied", "true");

  const page4Bytes = await page.evaluate(async () => {
    const [item] = await navigator.clipboard.read();
    if (!item.types.includes("image/png")) throw new Error("Missing image/png in clipboard");
    const blob = await item.getType("image/png");
    return Array.from(new Uint8Array(await blob.arrayBuffer()));
  });
  const page4Meta = await sharp(Buffer.from(page4Bytes)).metadata();
  expect(page4Meta.format).toBe("png");
  expect(page4Meta.width).toBeGreaterThanOrEqual(1000);
  expect(page4Meta.height).toBeGreaterThan(page4Meta.width!);

  // Also works in fullscreen viewer mode and captures unbaked redaction/text edits cleanly.
  await open(page, interactivePdf());
  await redactFirstPage(page, 0.16);
  await expect(page.locator(".pdf-blackout")).toHaveCount(1);

  await capture.click();
  await expect(page.getByText("Page 1 copied to clipboard")).toBeVisible();

  await button(page, "Fullscreen").click();
  await expect(page.locator(".workspace")).toHaveClass(/pdf-viewer-only/);
  await capture.click();
  await expect(page.getByText("Page 1 copied to clipboard")).toBeVisible();

  const redactedBytes = await page.evaluate(async () => {
    const [item] = await navigator.clipboard.read();
    const blob = await item.getType("image/png");
    return Array.from(new Uint8Array(await blob.arrayBuffer()));
  });
  await expectRedactedPixels(Buffer.from(redactedBytes));
});

test("Automatic accepts a new batch scan only after inspection clears it", async ({ page }) => {
  await page.goto("/");
  const input = page.locator('input[type="file"]');
  const pdf = (name: string, buffer: Buffer) => ({ name, mimeType: "application/pdf", buffer });
  await input.setInputFiles([pdf("one.pdf", interactivePdf()), pdf("two.pdf", interactivePdf())]);
  await button(page, "Compress").click();
  await expect(page.getByText("2 of 2 ready")).toBeVisible();
  await input.setInputFiles([pdf("scan.pdf", scanBatch()), pdf("signed.pdf", scanBatch(true))]);
  await expect(page.locator(".file-info").filter({ hasText: "signed.pdf" })).toContainText(/signature/i);
  await expect(page.getByText("3 of 4 ready")).toBeVisible();
  const [zip] = await Promise.all([page.waitForEvent("download"), button(page, "Download ZIP (3)").click()]);
  const entries = unzipSync(await readFile(await zip.path()));
  expect(Object.keys(entries).some((name) => name.startsWith("signed."))).toBe(false);
  const task = getDocument({ data: entries["scan.optimized.pdf"] });
  try {
    const output = await task.promise;
    expect(output.numPages).toBe(8);
    const ops = await (await output.getPage(8)).getOperatorList();
    expect(ops.argsArray[ops.fnArray.indexOf(OPS.paintImageXObject)][1]).toBe(1500);
  } finally {
    await task.destroy();
  }
  const limit = page.locator("#limit");
  await limit.fill("100 MB");
  await limit.press("Enter");
  await expect(page.getByText("3 of 4 ready")).toBeVisible();
  await expect(page.locator(".file-info").filter({ hasText: "signed.pdf" })).toContainText(/signature/i);
});

test("editor finds across sheets and prints just the PDF", async ({ page }) => {
  const pdf = await PDFDocument.create();
  for (const text of ["Needle, needle", "Other", "NEEDLE"]) pdf.addPage([300, 400]).drawText(text, { y: 300 });
  await open(page, Buffer.from(await pdf.save()));
  await expect(page.locator('[data-page="1"] canvas').first()).toBeVisible();
  await page.keyboard.press("Control+f");
  const find = page.getByRole("searchbox", { name: "Find in document" });
  await find.fill("needle");
  await expect(page.locator(".reader-find-count")).toHaveText("1 / 3");
  await find.press("Shift+Enter");
  await expect(page.locator('[data-page="3"] .reader-find-hit.active')).toBeVisible();
  await find.press("Enter");
  await expect(page.locator('[data-page="1"] .reader-find-hit.active')).toBeVisible();
  await find.press("Escape");
  await expect(find).toBeHidden();
  await page.evaluate(() => {
    window.print = () => { document.body.dataset.printed = "true"; };
  });
  await page.keyboard.press("Control+p");
  await expect(page.locator("body")).toHaveAttribute("data-printed", "true");
  await page.emulateMedia({ media: "print" });
  await expect(page.locator(".pdf-toolbar")).toBeHidden();
  await expect(page.locator(".reader-print-page")).toHaveCount(3);
  await expect(page.locator(".reader-print-page").first()).toBeVisible();
  await page.evaluate(() => window.dispatchEvent(new Event("afterprint")));
  await expect(page.locator(".reader-print-page")).toHaveCount(0);
});
