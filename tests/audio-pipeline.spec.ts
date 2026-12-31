import { button, field } from "./controls";
import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { unzipSync } from "fflate";
import sharp from "sharp";

// Each second has a distinct pitch so a misplaced cut cannot pass on duration alone.
function recording(rate = 44_100, tones = [220, 440, 880]) {
  const pcm = Buffer.alloc(rate * tones.length * 2);
  for (let i = 0; i < pcm.length / 2; i++) {
    const frequency = tones[Math.floor(i / rate)];
    pcm.writeInt16LE(Math.round(20000 * Math.sin((2 * Math.PI * frequency * i) / rate)), 2 * i);
  }
  const header = Buffer.alloc(44);
  header.write("RIFF");
  header.writeUInt32LE(36 + pcm.length, 4);
  header.write("WAVEfmt ", 8);
  header.writeUInt32LE(16, 16);
  header.writeUInt16LE(1, 20);
  header.writeUInt16LE(1, 22);
  header.writeUInt32LE(rate, 24);
  header.writeUInt32LE(rate * 2, 28);
  header.writeUInt16LE(2, 32);
  header.writeUInt16LE(16, 34);
  header.write("data", 36);
  header.writeUInt32LE(pcm.length, 40);
  return { name: "tones.wav", mimeType: "audio/wav", buffer: Buffer.concat([header, pcm]) };
}

function wavChunks(data: Buffer) {
  expect(data.toString("ascii", 0, 4)).toBe("RIFF");
  expect(data.toString("ascii", 8, 12)).toBe("WAVE");
  const chunks = new Map<string, Buffer>();
  for (let i = 12; i + 8 <= data.length;) {
    const size = data.readUInt32LE(i + 4);
    expect(i + 8 + size).toBeLessThanOrEqual(data.length);
    chunks.set(data.toString("ascii", i, i + 4), data.subarray(i + 8, i + 8 + size));
    i += 8 + size + (size % 2);
  }
  return { fmt: chunks.get("fmt ")!, pcm: chunks.get("data")! };
}

function checkWav(data: Buffer, expected: number[]) {
  const { fmt, pcm } = wavChunks(data);
  const rate = fmt.readUInt32LE(4);
  const stride = fmt.readUInt16LE(12);
  expect(fmt.readUInt16LE(14)).toBe(16);
  expect(pcm.length / stride / rate).toBeCloseTo(expected.length, 3);
  expected.forEach((frequency, second) => {
    let cycles = 0;
    // Count rising zero crossings over the middle half of each second.
    for (let i = (second + 0.25) * rate; i < (second + 0.75) * rate; i++) {
      if (pcm.readInt16LE((i - 1) * stride) <= 0 && pcm.readInt16LE(i * stride) > 0) cycles++;
    }
    expect(Math.abs(2 * cycles - frequency)).toBeLessThanOrEqual(2);
  });
}

function checkMp3(data: Buffer) {
  let offset = 0;
  if (data.toString("ascii", 0, 3) === "ID3") {
    offset = 10 + data.subarray(6, 10).reduce((size, byte) => (size << 7) | byte, 0);
  }
  expect(data.readUInt16BE(offset) & 0xffe6).toBe(0xffe2); // MPEG sync + Layer III
  expect(data.length - offset).toBeGreaterThan(1000);
}

async function save(page: Page, label = "Download") {
  await expect(button(page, label)).toBeEnabled();
  const [download] = await Promise.all([page.waitForEvent("download"), button(page, label).click()]);
  return { name: download.suggestedFilename(), data: await readFile(await download.path()) };
}
async function selectMiddle(page: Page) {
  await field(page, "Selection start", "1.000");
  await field(page, "Selection end", "2.000");
}

test.beforeEach(async ({ page }) => {
  await page.goto("/");
});

test("Auto shrinks WAV to MP3, enforces actual byte limits and keeps in-budget audio intact", async ({
  page,
}) => {
  const file = recording();
  await page.locator("input[type=file]").setInputFiles(file);
  expect((await save(page, "Download original")).data.equals(file.buffer)).toBe(true);
  await expect(button(page, "Preview original")).toBeDisabled();
  await button(page, "Compress").click();
  const auto = await save(page);
  expect(auto.name).toMatch(/\.mp3$/);
  expect(auto.data.length).toBeLessThan(file.buffer.length);
  checkMp3(auto.data);
  await expect(button(page, "Preview original")).toBeEnabled();
  await button(page, "Preview original").click();
  await expect(button(page, "Preview original")).toHaveAttribute("aria-pressed", "true");
  await button(page, "Preview original").click();
  await expect(button(page, "Preview original")).toHaveAttribute("aria-pressed", "false");
  await field(page, "Size limit", "30 KB");
  const limited = await save(page);
  expect(limited.data.length).toBeLessThanOrEqual(30_000);
  checkMp3(limited.data);
  await field(page, "Size limit", "100 B");
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.locator(".result .sizes span")).toContainText("265 KB");
  await expect(page.locator(".result .sizes strong")).toHaveText(/^1[12](?:\.\d+)? KB$/);
  await expect(button(page, "Download")).toBeDisabled();
  await button(page, "WAV").click();
  await expect(page.getByRole("alert")).toContainText("Uncompressed WAV");
  await expect(page.locator(".result .sizes span")).toContainText("265 KB");
  await expect(page.locator(".result .sizes strong")).toContainText("265 KB");
  await button(page, "Auto").click();
  await field(page, "Size limit", "500 KB");
  expect((await save(page, "Download original")).data.equals(file.buffer)).toBe(true);
});

test("a generous size limit on edited audio never inflates the bitrate above automatic", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  await field(page, "Selection start", "2.000");
  await button(page, "Trim start").click();
  await button(page, "Compress").click();
  const auto = await save(page);
  await field(page, "Size limit", "200 KB");
  const limited = await save(page);
  expect(limited.data.length).toBeLessThanOrEqual(auto.data.length);
});

test("switching audio formats writes FLAC, AAC in M4A and MP3 with matching extensions", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  await button(page, "FLAC").click();
  const flac = await save(page);
  expect(flac.name).toMatch(/\.flac$/);
  expect(flac.data.toString("ascii", 0, 4)).toBe("fLaC");
  expect(flac.data.length).toBeGreaterThan(1000);
  await button(page, "M4A").click();
  const aac = await save(page);
  expect(aac.name).toMatch(/\.m4a$/);
  expect(aac.data.toString("ascii", 4, 8)).toBe("ftyp");
  for (const atom of ["moov", "mp4a", "mdat"]) expect(aac.data.includes(atom)).toBe(true);
  await button(page, "MP3").click();
  const mp3 = await save(page);
  expect(mp3.name).toMatch(/\.mp3$/);
  checkMp3(mp3.data);
});

test("playback and reversible edits export the selected tones in order", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  await button(page, "Play").click();
  await button(page, "Pause").click();
  await expect(button(page, "Play")).toBeVisible();
  await button(page, "WAV").click();
  await selectMiddle(page);
  await button(page, "Trim").click();
  const trimmed = await save(page);
  expect(trimmed.name).toMatch(/\.wav$/);
  checkWav(trimmed.data, [440]);
  await button(page, "Undo").click();
  await selectMiddle(page);
  await button(page, "Cut").click();
  await button(page, "Undo").click();
  await button(page, "Redo").click();
  checkWav((await save(page)).data, [220, 880]);
});

test("splitting and moving a clip changes the exported order without dropping audio", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  await button(page, "WAV").click();
  await field(page, "Selection start", "1.000");
  await page.getByLabel("Sample rate").selectOption("44100");
  await button(page, "Split").click();
  expect((await save(page, "Download original")).data.equals(recording().buffer)).toBe(true);
  await button(page, "Move clip left").click();
  checkWav((await save(page)).data, [440, 880, 220]);
});

test("audio edits survive tab changes and mixed batch ZIP export", async ({ page }) => {
  const photo = await sharp("public/samples/photo-1018.jpg").resize(200).jpeg().toBuffer();
  await page
    .locator("input[type=file]")
    .setInputFiles([recording(), { name: "photo.jpg", mimeType: "image/jpeg", buffer: photo }]);
  await page.getByText("Audio", { exact: true }).click();
  await page.getByRole("group", { name: "Audio format" }).getByRole("button", { name: "WAV" }).click();
  await button(page, "tones.wav").click();
  await selectMiddle(page);
  await button(page, "Cut").click();
  await button(page, "photo.jpg").click();
  await button(page, "tones.wav").click();
  await expect(button(page, "Undo")).toBeEnabled();
  await button(page, "Batch, 2 files").click();
  await expect(page.getByText("2 of 2 ready")).toBeVisible();
  const entries = unzipSync((await save(page, "Download ZIP (2)")).data);
  const names = Object.keys(entries);
  expect(names).toHaveLength(2);
  checkWav(Buffer.from(entries[names.find((name) => name.endsWith(".wav"))!]), [220, 880]);
  expect((await sharp(entries[names.find((name) => name.endsWith(".jpg"))!]).metadata()).width).toBe(200);
});

test("waveform selection, duplicate, sample rate, fades and mono are part of the export", async ({ page }) => {
  await page.getByText("afterglow.flac").click();
  await button(page, "WAV").click();
  const wave = page.locator(".wave");
  await expect(wave).toBeVisible();
  await wave.hover({ trial: true });
  const rect = (await wave.boundingBox())!;
  await page.mouse.move(rect.x + rect.width * 0.25, rect.y + 30);
  await page.mouse.down();
  await page.mouse.move(rect.x + rect.width * 0.5, rect.y + 30, { steps: 6 });
  await page.mouse.up();
  await expect(page.locator(".wave-range")).toHaveCount(0);
  await expect(button(page, "Cut")).toBeDisabled();
  await expect(button(page, "Trim")).toBeDisabled();
  await expect(button(page, "Trim start")).toBeEnabled();
  await expect(button(page, "Trim end")).toBeEnabled();
  expect(Number(await wave.getAttribute("aria-valuenow"))).toBeGreaterThan(5);
  await page.keyboard.down("Shift");
  await page.mouse.move(rect.x + rect.width * 0.25, rect.y + 30);
  await page.mouse.down();
  await page.mouse.move(rect.x + rect.width * 0.5, rect.y + 30, { steps: 6 });
  await page.mouse.up();
  await page.keyboard.up("Shift");
  await expect(page.locator(".wave-range")).toBeVisible();
  await button(page, "Duplicate selection").click();
  await expect(button(page, "Clip 3")).toBeVisible();
  await button(page, "Zoom in").click();
  await expect(button(page, "Fit track")).toHaveText("2×");
  await page.getByText("Audio settings", { exact: true }).click();
  await page.getByLabel("Mix down to mono").check();
  await page.getByLabel("Sample rate").selectOption("32000");
  await page.locator("#fadeIn").fill("1");
  const { data } = await save(page);
  const { fmt, pcm } = wavChunks(data);
  expect(fmt.readUInt16LE(2)).toBe(1);
  expect(fmt.readUInt32LE(4)).toBe(32000);
  expect(pcm.length / 64000).toBeCloseTo(15, 1);
  const peak = (start: number) =>
    Math.max(...Array.from({ length: 160 }, (_, i) => Math.abs(pcm.readInt16LE((start + i) * 2))));
  expect(peak(0)).toBeLessThan(200);
  expect(peak(32000)).toBeGreaterThan(1000);
});

test("trim start/end at playhead, delete split clip, and In/Out markers", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  await button(page, "WAV").click();
  await field(page, "Selection start", "1.000");
  await button(page, "Trim start").click();
  checkWav((await save(page)).data, [440, 880]);
  await button(page, "Undo").click();
  await field(page, "Selection start", "2.000");
  await button(page, "Trim end").click();
  checkWav((await save(page)).data, [220, 440]);
  await button(page, "Undo").click();
  await field(page, "Selection start", "1.000");
  await button(page, "Split").click();
  await field(page, "Selection start", "2.000");
  await button(page, "Split").click();
  await button(page, "Clip 2").click();
  await button(page, "Cut").click();
  checkWav((await save(page)).data, [220, 880]);
  await button(page, "Undo").click();
  const wave = page.locator(".wave");
  await wave.focus();
  await wave.press("Shift+ArrowRight");
  await button(page, "In").click();
  await wave.press("Shift+ArrowRight");
  await button(page, "Out").click();
  await button(page, "Trim").click();
  checkWav((await save(page)).data, [440]);
});

test("scrubbing hides pointer focus ring and Space always toggles audio playback", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  const wave = page.locator(".wave");
  await expect(wave).toBeVisible();
  const rect = (await wave.boundingBox())!;
  await page.mouse.click(rect.x + rect.width * 0.4, rect.y + 30);
  expect(await wave.evaluate((el) => getComputedStyle(el).outlineStyle)).toBe("none");
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Download original").focus();
  let downloaded = false;
  page.once("download", () => {
    downloaded = true;
  });
  await page.keyboard.press("Space");
  await expect(button(page, "Pause")).toBeVisible();
  expect(downloaded).toBe(false);
  await page.mouse.click(rect.x + rect.width * 0.7, rect.y + 30);
  await expect(button(page, "Pause")).toBeVisible();
  await button(page, "Loop playback").click();
  await expect(button(page, "Loop playback")).toHaveAttribute("aria-pressed", "true");
  await expect(button(page, "Pause")).toBeVisible();
  await button(page, "Loop playback").click();
  await expect(button(page, "Loop playback")).toHaveAttribute("aria-pressed", "false");
  await expect(button(page, "Pause")).toBeVisible();
  await page.keyboard.press("Space");
  await expect(button(page, "Play")).toBeVisible();
});

test("hi-res >96 kHz audio decodes to a browser-safe rate and converts cleanly", async ({ page }) => {
  const hires = recording(176_400, [440]);
  await page.locator("input[type=file]").setInputFiles({ ...hires, name: "hires.wav" });
  await expect(page.locator(".audio-details")).toContainText("176.4 kHz");
  await button(page, "Compress").click();
  const mp3 = await save(page);
  expect(mp3.name).toMatch(/\.mp3$/);
  checkMp3(mp3.data);
  await expect(page.locator(".result")).toContainText("44.1 kHz");
});

test("bitrate slider and sample rate selector update encoded audio", async ({ page }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  const slider = page.getByRole("slider", { name: "Bitrate slider" });
  await expect(slider).toBeVisible();
  await expect(slider).toBeEnabled();
  await expect(page.locator("#bitrate option:checked")).toHaveText("Automatic · 96 kbps");
  await slider.fill("0");
  await expect(page.getByLabel("Bitrate (kbps)")).toHaveValue("32");
  await page.getByLabel("Sample rate (kHz)").selectOption("32000");
  const mp3 = await save(page);
  checkMp3(mp3.data);
  const probe = execFileSync(
    "ffprobe",
    ["-v", "error", "-of", "json", "-show_entries", "stream=codec_name,sample_rate,bit_rate", "pipe:0"],
    { input: mp3.data, encoding: "utf8" },
  );
  expect(JSON.parse(probe).streams).toEqual([{ codec_name: "mp3", sample_rate: "32000", bit_rate: "32000" }]);
  await expect(page.locator(".result")).toContainText("32 kbps");
  await expect(page.locator(".result")).toContainText("32 kHz");
});

test("original preview plays the unedited timeline and preserves the cut", async ({ page, browserName }) => {
  await page.locator("input[type=file]").setInputFiles(recording());
  await field(page, "Selection start", "1.000");
  await button(page, "Trim start").click();
  const preview = button(page, "Preview original");
  await expect(preview).toBeEnabled();
  const wave = page.locator(".wave");
  await expect(wave).toHaveAttribute("aria-valuemax", "2");
  await preview.click();
  await expect(wave).toHaveAttribute("aria-valuemax", "3");
  await expect(wave).toHaveAttribute("aria-valuenow", "1");
  await expect(button(page, "Split")).toBeDisabled();
  await expect(button(page, "Duplicate selection")).toBeDisabled();
  await button(page, "Play").click();
  // CI runners have no audio device, which leaves Firefox's playback clock at
  // zero. Chromium and WebKit, and Firefox with a sound card, still advance.
  if (browserName !== "firefox" || !process.env.CI) {
    await expect.poll(async () => Number(await wave.getAttribute("aria-valuenow"))).toBeGreaterThan(1);
  }
  await preview.click();
  await expect(wave).toHaveAttribute("aria-valuemax", "2");
  await expect(button(page, "Pause")).toBeVisible();
  await button(page, "Pause").click();
  checkWav((await save(page)).data, [440, 880]);
});
