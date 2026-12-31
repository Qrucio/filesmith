import { button } from "./controls";
import { expect, test, type Page } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { unzipSync } from "fflate";
import sharp from "sharp";
import { bytes } from "../src/lib/format";

const photo = () => sharp("tests/fixtures/photo-1018.jpg").resize(1024);
async function save(page: Page, name = "Download") {
  const [file] = await Promise.all([page.waitForEvent("download"), button(page, name).click()]);
  return readFile(await file.path());
}
test.beforeEach(async ({ page }) => {
  await page.goto("/");
});

test("Auto shrinks photos from every supported image format at native dimensions", async ({ page }) => {
  const files = [
    { name: "camera.jpg", mimeType: "image/jpeg", buffer: await photo().jpeg({ quality: 78 }).toBuffer() },
    { name: "photo.png", mimeType: "image/png", buffer: await photo().png().toBuffer() },
    { name: "scene.webp", mimeType: "image/webp", buffer: await photo().webp({ quality: 95 }).toBuffer() },
    {
      name: "frame.avif",
      mimeType: "image/avif",
      buffer: await photo().avif({ quality: 72 }).toBuffer(),
    },
  ];
  await page.locator("input[type=file]").setInputFiles(files);
  await expect(page.getByText("4 of 4 ready")).toBeVisible();
  await button(page, "Compress").click();
  await expect(page.getByText("4 of 4 ready")).toBeVisible();
  const zip = unzipSync(await save(page, "Download ZIP (4)"));
  const outputs = [
    "camera.optimized.jpg",
    "photo.optimized.jpg",
    "scene.optimized.jpg",
    "frame.optimized.avif",
  ];
  for (const [index, name] of outputs.entries()) {
    const data = zip[name];
    expect(data, name).toBeDefined();
    expect(data.length).toBeLessThan(files[index].buffer.length);
    const meta = await sharp(data).metadata();
    expect(meta).toMatchObject({ width: 1024, height: 682, format: ["jpeg", "jpeg", "jpeg", "heif"][index] });
  }
});

test("unscaled PNG optimization preserves low-alpha and hidden channel values", async ({ page }) => {
  const raw = Buffer.alloc(200 * 200 * 4);
  for (let i = 0; i < raw.length; i += 4) raw.set([74, 131, 220, (i / 4) % 3 === 0 ? 0 : 26], i);
  const buffer = await sharp(raw, { raw: { width: 200, height: 200, channels: 4 } })
    .png({ compressionLevel: 0 })
    .toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "low.png", mimeType: "image/png", buffer });
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Compress").click();
  const out = await save(page);
  expect(out.length).toBeLessThan(buffer.length);
  expect((await sharp(out).ensureAlpha().raw().toBuffer()).equals(raw)).toBe(true);
});

test("file contents override a misleading PDF suffix and EXIF rotation is applied once", async ({ page }) => {
  const buffer = await photo().withMetadata({ orientation: 6 }).jpeg({ quality: 95 }).toBuffer();
  await page
    .locator("input[type=file]")
    .setInputFiles({ name: "scan.pdf", mimeType: "application/pdf", buffer });
  await expect(button(page, "JPEG")).toBeVisible();
  await button(page, "Compress").click();
  const out = await save(page);
  const meta = await sharp(out).metadata();
  expect(meta).toMatchObject({ width: 682, height: 1024, format: "jpeg" });
  expect(meta.orientation).toBeUndefined();
});

test("fixed dimensions and a strict ceiling apply to AVIF and WebP exports", async ({ page }) => {
  const buffer = await photo().png().toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "input.png", mimeType: "image/png", buffer });
  const field = page.getByLabel("Size limit", { exact: true });
  await field.fill("48 KB");
  await field.press("Enter");
  await page.getByLabel("Allow resizing to fit").uncheck();
  for (const name of ["WebP", "AVIF"]) {
    await button(page, name).click();
    const out = await save(page);
    expect(out.length).toBeLessThanOrEqual(48_000);
    expect(await sharp(out).metadata()).toMatchObject({
      width: 1024,
      height: 682,
      format: name === "AVIF" ? "heif" : "webp",
    });
  }
});

test("16-bit PNG stays lossless and keeps the original channel depth", async ({ page }) => {
  const samples16 = Uint16Array.from({ length: 420 * 280 * 3 }, (_, i) => (i * 59) % 65536);
  const source = await sharp(samples16, { raw: { width: 420, height: 280, channels: 3 } })
    .toColourspace("rgb16")
    .png({ compressionLevel: 0 })
    .toBuffer();
  await page
    .locator("input[type=file]")
    .setInputFiles({ name: "deep.png", mimeType: "image/png", buffer: source });
  const bytes = await save(page);
  const output = sharp(bytes);
  expect(await output.metadata()).toMatchObject({ format: "png", depth: "ushort" });
  const samples = (data: Buffer) => sharp(data).toColourspace("rgb16").raw({ depth: "ushort" }).toBuffer();
  expect((await samples(bytes)).equals(await samples(source))).toBe(true);
  await page.getByLabel("Always re-encode", { exact: true }).check();
  expect((await samples(await save(page))).equals(await samples(source))).toBe(true);
  await page.locator("#edge").fill("210");
  await page.locator("#edge").press("Enter");
  await expect(page.locator(".result")).toContainText("8-bit PNG");
  expect(await sharp(await save(page)).metadata()).toMatchObject({ depth: "uchar", width: 210, height: 140 });
});

test("an oversized WebP panorama keeps both ends and reports the encoded dimensions", async ({ page }) => {
  const width = 18000,
    height = 64;
  const raw = Buffer.alloc(width * height * 3);
  for (let y = 0; y < height; y++) {
    const offset = y * width * 3;
    raw.fill(255, offset + (width - 500) * 3, offset + width * 3);
  }
  const buffer = await sharp(raw, { raw: { width, height, channels: 3 } })
    .png()
    .toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "panorama.png", mimeType: "image/png", buffer });
  await button(page, "WebP").click();
  await expect(page.locator(".result")).toContainText("16383 × 58 px");
  const out = await save(page);
  const { data, info } = await sharp(out).raw().toBuffer({ resolveWithObject: true });
  expect(info).toMatchObject({ width: 16383, height: 58 });
  expect(data[0]).toBeLessThan(10);
  expect(data.at(-1)).toBeGreaterThan(245);
  await page.locator("#limit").fill("500 KB");
  await page.locator("#limit").press("Enter");
  await page.getByLabel("Allow resizing to fit").uncheck();
  await expect(page.getByRole("alert")).toContainText("16,383 px");
  await expect(button(page, "Download")).toBeDisabled();
});

test("all 16 still image conversions preserve framing and handle transparency explicitly", async ({ page }) => {
  test.slow();
  const width = 192,
    height = 128;
  const pixels = await photo().resize(width, height).ensureAlpha().raw().toBuffer();
  // One transparent corner and an opaque opposite corner catch lost alpha
  // and a white JPEG matte accidentally applied to the other formats.
  for (let y = 0; y < 48; y++) {
    for (let x = 0; x < 48; x++) pixels[(y * width + x) * 4 + 3] = 0;
  }
  const formats = { jpeg: "JPEG", png: "PNG", webp: "WebP", avif: "AVIF" };
  for (const input of ["jpeg", "png", "webp", "avif"] as const) {
    const buffer = await sharp(pixels, { raw: { width, height, channels: 4 } })
      .toFormat(input)
      .toBuffer();
    await page
      .locator("input[type=file]")
      .setInputFiles({ name: `test.${input}`, mimeType: `image/${input}`, buffer });
    await page.getByLabel("Always re-encode", { exact: true }).check();
    for (const [output, label] of Object.entries(formats)) {
      await button(page, label).click();
      const image = sharp(await save(page));
      const description = `${input} to ${output}`;
      expect(await image.metadata(), description).toMatchObject({
        width,
        height,
        format: output === "avif" ? "heif" : output,
      });
      const rgba = await image.ensureAlpha().raw().toBuffer();
      expect(rgba.at(-1), description).toBe(255);
      if (input !== "jpeg") {
        if (output === "jpeg") expect(Math.min(...rgba.subarray(0, 3)), description).toBeGreaterThan(245);
        else expect(rgba[3], description).toBe(0);
      }
    }
    await button(page, "Close file").click();
  }
});

test("a JPEG target keeps MozJPEG and satisfies the measured byte limit", async ({ page }) => {
  const buffer = await photo().jpeg({ quality: 98 }).toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "large.jpg", mimeType: "image/jpeg", buffer });
  await button(page, "JPEG").click();
  await page.locator("#limit").fill("85 KB");
  await page.locator("#limit").press("Enter");
  const out = await save(page);
  expect(out.length).toBeLessThanOrEqual(85000);
  expect(out.length).toBeGreaterThan(75000);
  expect(await sharp(out).metadata()).toMatchObject({
    format: "jpeg",
    isProgressive: true,
    width: 1024,
    height: 682,
  });
});

test("P3 PNG retains its profile until converted and odd AVIF dimensions survive", async ({ page }) => {
  const buffer = await photo().resize(801, 601).withIccProfile("p3").png({ compressionLevel: 0 }).toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "color.png", mimeType: "image/png", buffer });
  await button(page, "PNG").click();
  expect((await save(page, "Download original")).equals(buffer)).toBe(true);
  await button(page, "Compress").click();
  const png = await save(page);
  expect((await sharp(png).metadata()).icc).toEqual((await sharp(buffer).metadata()).icc);
  await button(page, "AVIF").click();
  await expect(page.locator(".result")).toContainText("AVIF · 801 × 601 px");
  const out = await save(page);
  expect(await sharp(out).metadata()).toMatchObject({
    format: "heif",
    width: 801,
    height: 601,
    hasProfile: false,
  });
});

test("48 MP rotated JPEG is scaled within the canvas budget and dimension locks are respected", async ({
  page,
}) => {
  test.slow();
  const buffer = await photo()
    .resize(8064, 6048)
    .withMetadata({ orientation: 6 })
    .jpeg({ quality: 93 })
    .toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "camera.jpg", mimeType: "image/jpeg", buffer });
  await button(page, "Compress").click();
  await expect(page.getByLabel("Allow resizing to fit")).toBeVisible({ timeout: 45000 });
  await expect(page.locator(".result")).toContainText("JPEG · ");
  const downloaded = await save(page);
  const meta = await sharp(downloaded).metadata();
  expect(meta.width * meta.height).toBeLessThanOrEqual(16777216);
  expect(meta.width * meta.height).toBeGreaterThan(16760000);
  expect(meta.width / meta.height).toBeCloseTo(0.75, 3);
  const thumbnail = (data: Buffer) => sharp(data).autoOrient().resize(48, 64).raw().toBuffer();
  const reference = await thumbnail(buffer);
  const actual = await thumbnail(downloaded);
  const difference =
    reference.reduce((sum, value, i) => sum + Math.abs(value - actual[i]), 0) / reference.length;
  expect(difference).toBeLessThan(8);
  await expect(page.getByLabel("Allow resizing to fit")).toBeVisible();
  await page.locator("#limit").fill("500 KB");
  await page.locator("#limit").press("Enter");
  await page.getByLabel("Allow resizing to fit").uncheck();
  await expect(page.getByRole("alert")).toContainText("canvas limit");
  await expect(button(page, "Download")).toBeDisabled();
});

test("Auto keeps lossless artwork when it fits and respects explicit WebP", async ({ page }) => {
  const width = 1230,
    height = 850;
  const raw = Buffer.alloc(width * height * 3);
  const colors = [
    [250, 240, 247],
    [4, 95, 128],
    [124, 10, 48],
    [4, 10, 10],
  ];
  for (let i = 0; i < width * height; i++) {
    const x = i % width,
      y = Math.floor(i / width);
    raw.set(colors[(((Math.floor(x / 4) * Math.floor(y / 3)) % 5) + Math.floor(x / 29 + y / 17)) % 4], i * 3);
  }
  const buffer = await sharp(raw, { raw: { width, height, channels: 3 } })
    .png({ compressionLevel: 0 })
    .toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "art.png", mimeType: "image/png", buffer });
  await button(page, "Compress").click();
  const [download] = await Promise.all([page.waitForEvent("download"), button(page, "Download").click()]);
  expect(download.suggestedFilename()).toBe("art.optimized.png");
  const bytes = await readFile(await download.path());
  expect(bytes.length).toBeLessThan(10000);
  expect((await sharp(bytes).raw().toBuffer()).equals(raw)).toBe(true);
  await expect(page.locator(".result")).toContainText("Lossless");
  await expect(page.getByText("Auto · PNG")).toBeVisible();
  await page.locator("#limit").fill("10 KB");
  await page.locator("#limit").press("Enter");
  await page.getByLabel("Allow resizing to fit").uncheck();
  expect(
    (
      await sharp(await save(page))
        .raw()
        .toBuffer()
    ).equals(raw),
  ).toBe(true);
  await page.locator("#limit").fill("");
  await page.locator("#limit").press("Enter");
  await button(page, "WebP").click();
  const webp = await save(page);
  expect((await sharp(webp).metadata()).format).toBe("webp");
  expect((await sharp(webp).raw().toBuffer()).equals(raw)).toBe(true);
  await button(page, "Auto").click();
  expect((await sharp(await save(page)).metadata()).format).toBe("png");
  await button(page, "JPEG").click();
  expect((await sharp(await save(page)).metadata()).chromaSubsampling).toBe("4:4:4");
});

test("JPEG comments can meet a limit without a lossy generation or losing orientation", async ({ page }) => {
  const jpeg = await photo().withMetadata({ orientation: 6 }).jpeg({ quality: 91 }).toBuffer();
  const comment = Buffer.alloc(54002, 65);
  comment.set([255, 254, 210, 240]);
  const buffer = Buffer.concat([jpeg.subarray(0, 2), comment, jpeg.subarray(2)]);
  await page.locator("input[type=file]").setInputFiles({ name: "tagged.jpg", mimeType: "image/jpeg", buffer });
  await page.locator("#limit").fill(jpeg.length + " B");
  await page.locator("#limit").press("Enter");
  expect((await save(page)).equals(jpeg)).toBe(true);
  await expect(page.locator(".result")).toContainText("Lossless");
  await page.getByLabel("Always re-encode", { exact: true }).check();
  const meta = await sharp(await save(page)).metadata();
  expect(meta.orientation).toBeUndefined();
  expect(meta).toMatchObject({ width: 682, height: 1024 });
});

test("Auto keeps full resolution and alpha across strips of oversized 16-bit P3 PNGs", async ({ page }) => {
  test.slow();
  const width = 4101,
    height = 4096;
  const row = Buffer.alloc(width * 4);
  for (let x = 0; x < width; x++) row.set([x % 256, Math.floor(x / 17), 160, x === 0 ? 200 : 255], x * 4);
  const buffer = await sharp(row, { raw: { width, height: 1, channels: 4 } })
    .resize(width, height, { fit: "fill", kernel: "nearest" })
    .toColourspace("rgb16")
    .withIccProfile("p3")
    .png({ adaptiveFiltering: true, compressionLevel: 1 })
    .toBuffer();
  await page
    .locator("input[type=file]")
    .setInputFiles({ name: "wallpaper.png", mimeType: "image/png", buffer });
  await button(page, "PNG").click();
  expect((await save(page, "Download original")).equals(buffer)).toBe(true);
  await button(page, "Auto").click();
  await button(page, "Compress").click();
  await expect(page.locator(".result")).toContainText("PNG · 4101 × 4096 px", { timeout: 50000 });
  await expect(page.locator(".result")).not.toContainText("Resized");
  const out = await save(page);
  expect(out.length).toBeLessThan(buffer.length);
  expect(await sharp(out).metadata()).toMatchObject({
    format: "png",
    width,
    height,
    depth: "uchar",
    hasAlpha: true,
    isPalette: true,
  });
  await expect(page.locator(".result")).toContainText("Indexed");
  await expect(page.locator(".result")).not.toContainText("Lossless");
  const edge = await sharp(out).extract({ left: 0, top: 0, width: 2, height }).raw().toBuffer();
  for (let y = 0; y < height; y++) {
    if (Math.abs(edge[8 * y + 3] - 200) > 1 || edge[8 * y + 7] !== 255)
      throw new Error("Broken transparency at row " + y);
  }
  await button(page, "WebP").click();
  expect(await sharp(await save(page)).metadata()).toMatchObject({
    format: "webp",
    width,
    height,
    hasAlpha: true,
  });
});

test("Auto keeps an in-budget transparent WebP and explicit PNG still converts it", async ({ page }) => {
  const buffer = await sharp({
    create: { width: 420, height: 320, channels: 4, background: { r: 100, g: 18, b: 210, alpha: 0.5 } },
  })
    .webp()
    .toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "logo.webp", mimeType: "image/webp", buffer });
  await page.locator("#limit").fill("500 KB");
  await page.locator("#limit").press("Enter");
  await expect(page.locator(".result")).toContainText("Already within the limit.");
  expect((await save(page, "Download original")).equals(buffer)).toBe(true);
  await button(page, "PNG").click();
  expect(await sharp(await save(page)).metadata()).toMatchObject({ format: "png", hasAlpha: true });
  await button(page, "WebP").click();
  expect((await save(page, "Download original")).equals(buffer)).toBe(true);
});

const compactWebP = async () => ({
  name: "ridge.webp",
  mimeType: "image/webp",
  buffer: await sharp("tests/fixtures/photo-1018.jpg").resize(1200).webp({ quality: 40 }).toBuffer(),
});

test("Auto rejects a bigger WebP conversion and keeps PNG one click away", async ({ page }) => {
  const file = await compactWebP();
  await page.locator("input[type=file]").setInputFiles(file);
  const result = page.locator(".result");
  await expect(result).toContainText("Original kept");
  await expect(result).not.toContainText("larger");
  await expect(result.locator(".size-meter")).toHaveCount(0);
  await expect(button(page, "Rename ridge.webp")).toBeVisible();
  expect((await save(page, "Download original")).equals(file.buffer)).toBe(true);
  await button(page, "PNG").click();
  const [download] = await Promise.all([page.waitForEvent("download"), button(page, "Download").click()]);
  expect(download.suggestedFilename()).toBe("ridge.png");
  const png = await readFile(await download.path());
  expect(png.length).toBeGreaterThan(file.buffer.length);
  expect(await sharp(png).metadata()).toMatchObject({ format: "png", width: 1200, height: 800 });
  await expect(result).toContainText("WebP → PNG");
  await expect(result.locator(".sizes")).toHaveText(bytes(png.length));
  await expect(result).not.toContainText("larger");
  await expect(result.locator(".sizes strong")).toHaveAttribute(
    "title",
    png.length.toLocaleString() + " bytes",
  );
  await button(page, "Auto").click();
  expect((await save(page, "Download original")).equals(file.buffer)).toBe(true);
  await page.locator("#edge").fill("300");
  await page.locator("#edge").press("Enter");
  expect((await sharp(await save(page)).metadata()).width).toBe(300);
});

test("batch Auto keeps compact WebPs byte-for-byte and reports deliberate conversions separately", async ({
  page,
}) => {
  const file = await compactWebP();
  await page.locator("input[type=file]").setInputFiles([file, { ...file, name: "copy.webp" }]);
  await expect(page.getByText("2 of 2 ready")).toBeVisible();
  await expect(page.locator(".result")).toContainText("2 unchanged");
  const sizes = page.locator(".file-row .row-size");
  await expect(sizes).toHaveText([bytes(file.buffer.length), bytes(file.buffer.length)]);
  const original = unzipSync(await save(page, "Download ZIP (2)"));
  for (const name of ["ridge.webp", "copy.webp"])
    expect(Buffer.from(original[name]).equals(file.buffer)).toBe(true);
  await button(page, "PNG").click();
  await expect(page.getByText("2 of 2 ready")).toBeVisible();
  await expect(page.getByText("Converted", { exact: true })).toHaveCount(2);
  await expect(page.locator(".batch")).not.toContainText("larger");
  const converted = unzipSync(await save(page, "Download ZIP (2)"));
  expect(converted["ridge.png"].length).toBeGreaterThan(file.buffer.length);
  await expect(sizes).toHaveText([bytes(converted["ridge.png"].length), bytes(converted["copy.png"].length)]);
  for (const name of ["ridge.png", "copy.png"])
    expect((await sharp(converted[name]).metadata()).format).toBe("png");
});

test("selecting the source format keeps the original bytes until an edit is requested", async ({ page }) => {
  const formats = { png: "PNG", jpeg: "JPEG", webp: "WebP", avif: "AVIF" };
  for (const format of ["png", "jpeg", "webp", "avif"] as const) {
    const label = formats[format];
    const image = photo().resize(320);
    const encoded = format === "png" ? image.png({ compressionLevel: 0 }) : image.toFormat(format);
    const buffer = await encoded.toBuffer();
    await page
      .locator("input[type=file]")
      .setInputFiles({ name: `photo.${format}`, mimeType: `image/${format}`, buffer });
    await expect(button(page, "Download original")).toBeEnabled();
    await button(page, label).click();
    await expect(button(page, "Compress")).toHaveAttribute("aria-pressed", "false");
    await expect(page.getByRole("slider", { name: "Quality" })).toHaveCount(0);
    expect((await save(page, "Download original")).equals(buffer)).toBe(true);
    await button(page, "Close file").click();
  }
});

test("batch dimensions only resize images that exceed the limit", async ({ page }) => {
  const small = await photo().resize(200).png({ compressionLevel: 0 }).toBuffer();
  const large = await photo().resize(600).png().toBuffer();
  await page.locator("input[type=file]").setInputFiles([
    { name: "small.png", mimeType: "image/png", buffer: small },
    { name: "large.png", mimeType: "image/png", buffer: large },
  ]);
  await button(page, "PNG").click();
  await page.locator("#edge").fill("300");
  await page.locator("#edge").press("Enter");
  const zip = unzipSync(await save(page, "Download ZIP (2)"));
  expect(Buffer.from(zip["small.png"]).equals(small)).toBe(true);
  expect((await sharp(zip["large.optimized.png"]).metadata()).width).toBe(300);
});

test("black previews have clean edges in Compare and Difference", async ({ page }) => {
  await page.setViewportSize({ width: 1733, height: 900 });
  const buffer = await sharp({ create: { width: 1225, height: 335, channels: 3, background: "black" } })
    .png({ compressionLevel: 0 }).toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "black.png", mimeType: "image/png", buffer });
  await page.getByLabel("Always re-encode").check();
  await expect(button(page, "Compare")).toBeEnabled();
  await page.locator(".frame img").evaluateAll((images) =>
    Promise.all(images.map((img) => (img as HTMLImageElement).decode())),
  );
  for (const mode of ["Compare", "Difference"]) {
    await button(page, mode).click();
    const frame = page.locator(".frame");
    const { data, info } = await sharp(await frame.screenshot())
      .removeAlpha()
      .raw()
      .toBuffer({ resolveWithObject: true });
    let brightest = 0;
    for (let y = 0; y < info.height; y++) {
      for (let x = 0; x < info.width; x++) {
        if (mode === "Compare" && Math.abs(x - info.width / 2) < 8) continue;
        if (x < 3 || y < 3 || x >= info.width - 3 || y >= info.height - 3) {
          const offset = (y * info.width + x) * info.channels;
          for (let c = 0; c < info.channels; c++) brightest = Math.max(brightest, data[offset + c]);
        }
      }
    }
    // A fractional screenshot boundary can include the dark stage (RGB 16).
    expect.soft(brightest, mode).toBeLessThan(32);
  }
});

test("returning to PNG clears the hidden JPEG quality setting", async ({ page }) => {
  const buffer = await photo().png({ compressionLevel: 0 }).toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "photo.png", mimeType: "image/png", buffer });
  await button(page, "JPEG").click();
  await page.getByRole("slider", { name: "Quality" }).fill("70");
  await expect(button(page, "Compress")).toContainText("Custom");
  await button(page, "PNG").click();
  await expect(button(page, "Compress")).toHaveAttribute("aria-pressed", "false");
  expect((await save(page, "Download original")).equals(buffer)).toBe(true);
});

test("plain WebP to PNG preserves transparency without loading the PNG optimizer", async ({ page }) => {
  const width = 2048, height = 1024;
  const buffer = await sharp({
    create: { width, height, channels: 4, background: { r: 20, g: 80, b: 160, alpha: 0.5 } },
  }).webp({ lossless: true }).toBuffer();
  const requests: string[] = [];
  await page.route(/oxipng.*\.wasm/, (route) => {
    requests.push(route.request().url());
    return route.abort();
  });
  await page.locator("input[type=file]").setInputFiles({ name: "art.webp", mimeType: "image/webp", buffer });
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "PNG").click();
  await expect(button(page, "Download")).toBeEnabled();
  const png = sharp(await save(page));
  expect(await png.metadata()).toMatchObject({ width, height, format: "png", hasAlpha: true });
  const pixel = await png.extract({ left: 0, top: 0, width: 1, height: 1 }).raw().toBuffer();
  expect(pixel[3]).toBe(128);
  expect(requests).toEqual([]);
});

test("Auto compares formats and Keep JPEG preserves the same byte limit", async ({ page }) => {
  const buffer = await photo().jpeg({ quality: 98 }).toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "photo.jpg", mimeType: "image/jpeg", buffer });
  await expect(button(page, "Download original")).toBeEnabled();
  const limit = page.getByLabel("Size limit", { exact: true });
  await limit.fill("85 KB");
  await limit.press("Enter");
  const automatic = await save(page);
  expect(automatic.length).toBeLessThanOrEqual(85000);
  const meta = await sharp(automatic).metadata();
  expect(["heif", "webp"]).toContain(meta.format);
  const label = meta.format === "heif" ? "AVIF" : "WebP";
  await expect(page.locator(".format-change")).toContainText("Auto changed JPEG → " + label);
  await expect(page.locator(".filename")).toContainText("." + label.toLowerCase());
  await button(page, "Keep JPEG").click();
  await expect(button(page, "JPEG")).toHaveAttribute("aria-pressed", "true");
  await expect(limit).toHaveValue("85");
  await expect(page.locator(".format-change")).toHaveCount(0);
  const kept = await save(page);
  expect(kept.length).toBeLessThanOrEqual(85000);
  expect((await sharp(kept).metadata()).format).toBe("jpeg");
  await button(page, "WebP").click();
  const webp = await save(page);
  expect(webp.length).toBeLessThanOrEqual(85000);
  expect((await sharp(webp).metadata()).format).toBe("webp");
  await expect(limit).toHaveValue("85");
});

test("Auto warns when the size limit sacrifices detail", async ({ page }) => {
  const buffer = await photo().jpeg({ quality: 98 }).toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "photo.jpg", mimeType: "image/jpeg", buffer });
  await page.locator("#limit").fill("3 KB");
  await page.locator("#limit").press("Enter");
  expect((await save(page)).length).toBeLessThanOrEqual(3000);
  await expect(page.locator(".result")).toContainText("fine detail");
});

test("a batch keeps the limit and other files' automatic choices when one JPEG is pinned", async ({ page }) => {
  const buffer = await photo().resize(1800).jpeg({ quality: 98 }).toBuffer();
  const files = ["one.jpg", "two.jpg"].map(name => ({ name, mimeType: "image/jpeg", buffer }));
  await page.locator("input[type=file]").setInputFiles(files);
  await expect(button(page, "Download ZIP (2)")).toBeEnabled();
  await page.locator("#limit").fill("180 KB");
  await page.locator("#limit").press("Enter");
  await expect(button(page, "Keep JPEG")).toHaveCount(2, { timeout: 30000 });
  await button(page, "Keep JPEG").first().click();
  await expect(button(page, "Keep JPEG")).toHaveCount(1);
  const entries = unzipSync(await save(page, "Download ZIP (2)"));
  const names = Object.keys(entries).sort();
  expect(names[0]).toBe("one.optimized.jpg");
  expect(names[1]).toMatch(/^two\.optimized\.(avif|webp)$/);
  for (const data of Object.values(entries)) expect(data.length).toBeLessThanOrEqual(180000);
  await expect(page.locator("#limit")).toHaveValue("180");
});

test("Auto preserves transparency when enforcing a limit", async ({ page }) => {
  const buffer = await photo().resize(720).ensureAlpha(0.5).png().toBuffer();
  await page.locator("input[type=file]").setInputFiles({ name: "overlay.png", mimeType: "image/png", buffer });
  await page.locator("#limit").fill("40 KB");
  await page.locator("#limit").press("Enter");
  const out = await save(page);
  expect(out.length).toBeLessThanOrEqual(40000);
  const meta = await sharp(out).metadata();
  expect(meta.format).not.toBe("jpeg");
  expect(meta.hasAlpha).toBe(true);
  const alpha = await sharp(out).extractChannel("alpha").raw().toBuffer();
  expect(alpha[0]).toBeGreaterThan(120);
  expect(alpha[0]).toBeLessThan(134);
});

test("pinching back to fit resets the expanded preview and its controls", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles("public/samples/photo-1018.jpg");
  await button(page, "Expand preview").click();
  const stage = page.locator(".lightbox-stage");
  await button(page, "Zoom in").click();
  await expect(page.locator(".lightbox-zoom-pill")).toHaveText("150%");
  await stage.evaluate((el) => {
    const touch = (type: string, pointerId: number, clientX: number) =>
      el.dispatchEvent(new PointerEvent(type, { bubbles: true, pointerType: "touch", pointerId, clientX }));
    touch("pointerdown", 2, 100);
    touch("pointerdown", 3, 250);
    touch("pointermove", 3, 201);
    touch("pointerup", 3, 201);
    touch("pointerup", 2, 100);
  });
  await expect(page.locator(".lightbox-zoom-pill")).toHaveText("100%");
  await expect(button(page, "Reset zoom")).toBeDisabled();
  await expect(page.locator(".lightbox-frame")).toHaveCSS("transform", "none");
});
