import { button } from "./controls";
import { unzipSync } from "fflate";
import { expect, test, type Page } from "@playwright/test";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  copyFileSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  truncateSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const run = (args: string[]) =>
  execFileSync("ffmpeg", ["-v", "error", "-threads", "2", ...args], { maxBuffer: 32 * 1024 ** 2 });
function fixture(path: string) {
  run([
    "-y",
    "-f",
    "lavfi",
    "-i",
    "testsrc2=size=320x240:rate=24:duration=6",
    "-f",
    "lavfi",
    "-i",
    "aevalsrc=0.4*sin(2*PI*if(lt(t\\,3)\\,440\\,880)*t):s=48000:d=6",
    "-vf",
    "drawbox=x=80:y=60:w=160:h=120:color=red:t=fill:enable='lt(t,3)',drawbox=x=80:y=60:w=160:h=120:color=blue:t=fill:enable='gte(t,3)'",
    "-threads",
    "2",
    "-c:v",
    "libx264",
    "-crf",
    "4",
    "-g",
    "6",
    "-pix_fmt",
    "yuv420p",
    "-c:a",
    "aac",
    path,
  ]);
}
async function save(page: Page, name = "Download") {
  await expect(button(page, name)).toBeEnabled({ timeout: 20000 });
  const [download] = await Promise.all([page.waitForEvent("download"), button(page, name).click()]);
  const path = await download.path();
  const probe = JSON.parse(
    execFileSync("ffprobe", ["-v", "error", "-of", "json", "-show_format", "-show_streams", path], {
      encoding: "utf8",
    }),
  );
  run(["-xerror", "-i", path, "-f", "null", "-"]);
  return {
    path,
    name: download.suggestedFilename(),
    video: probe.streams.find((s: { codec_type: string }) => s.codec_type === "video"),
    audio: probe.streams.find((s: { codec_type: string }) => s.codec_type === "audio"),
    duration: Number(probe.format.duration),
    size: Number(probe.format.size),
  };
}
let sharedDir = "";
let sharedSource = "";
const customSourceTests = new Set([
  "1080p streaming compression decodes a real multi-chunk payload",
  "smart automatic compression drops compact 1080p to 720p MP4 and warns at unrealistic limits",
]);
test.beforeAll(() => {
  sharedDir = mkdtempSync(join(tmpdir(), "filesmith-video-"));
  sharedSource = join(sharedDir, "source.mp4");
  fixture(sharedSource);
});
test.afterAll(() => {
  if (sharedDir) rmSync(sharedDir, { recursive: true, force: true });
});
test.beforeEach(async ({ page }, testInfo) => {
  await page.goto("/");
  if (customSourceTests.has(testInfo.title)) return;
  const path = testInfo.outputPath("source.mp4");
  copyFileSync(sharedSource, path);
  await page.locator("input[type=file]").setInputFiles(path);
  await expect(button(page, "Download original")).toBeEnabled();
});
test("MP4 original, compression and WebM", async ({ page }, testInfo) => {
  const original = await save(page, "Download original");
  expect(readFileSync(original.path).equals(readFileSync(testInfo.outputPath("source.mp4")))).toBe(true);
  await button(page, "Compress").click();
  await expect(page.locator(".result.busy")).toHaveCount(0);
  if (await button(page, "Download original").count()) {
    const kept = await save(page, "Download original");
    expect(readFileSync(kept.path).equals(readFileSync(original.path))).toBe(true);
  } else {
    const mp4 = await save(page);
    expect(mp4.size).toBeLessThan(original.size);
    expect(mp4.video.codec_name).toBe("h264");
    expect(mp4.audio.codec_name).toBe("aac");
    expect(mp4.duration).toBeCloseTo(6, 1);
  }
  await button(page, "WebM").click();
  const web = await save(page);
  expect(web.video.codec_name).toBe("vp9");
  expect(web.audio.codec_name).toBe("opus");
  expect(web.duration).toBeCloseTo(6, 1);
  expect(Math.abs(sample(web.path, 4).hz - 880)).toBeLessThan(12);
  await button(page, "Close file").click();
  await page.locator("input[type=file]").setInputFiles(web.path);
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "MP4").click();
  const converted = await save(page);
  expect(converted.name).toMatch(/\.mp4$/);
  expect(converted.video.codec_name).toBe("h264");
  expect(converted.audio.codec_name).toBe("aac");
  expect(Math.abs(sample(converted.path, 1).hz - 440)).toBeLessThan(12);
  expect(converted.duration).toBeCloseTo(6, 1);
});

async function seek(page: Page, seconds: number) {
  const input = page.getByLabel("Playhead time");
  await input.fill(String(seconds));
  await input.press("Enter");
}
function sample(path: string, time: number) {
  const rgb = run([
    "-ss",
    String(time),
    "-i",
    path,
    "-frames:v",
    "1",
    "-vf",
    "crop=8:8,scale=1:1",
    "-pix_fmt",
    "rgb24",
    "-f",
    "rawvideo",
    "-",
  ]);
  const audio = run([
    "-ss",
    String(time),
    "-i",
    path,
    "-t",
    "0.25",
    "-vn",
    "-ar",
    "48000",
    "-ac",
    "1",
    "-f",
    "f32le",
    "-",
  ]);
  const pcm = new Float32Array(audio.buffer, audio.byteOffset, audio.length / 4);
  let crossings = 0,
    energy = 0;
  for (let i = 1; i < pcm.length; i++) {
    if (pcm[i - 1] < 0 && pcm[i] >= 0) crossings++;
    energy += pcm[i] ** 2;
  }
  return { red: rgb[0], blue: rgb[2], hz: crossings * 4, rms: Math.sqrt(energy / pcm.length) };
}

test("clip order, crop, resize, frame rate and volume survive export", async ({ page }) => {
  await seek(page, 3);
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Split").click();
  await button(page, "Move clip left").click();
  await page.getByLabel("Aspect ratio", { exact: true }).selectOption("1:1");
  await page.getByLabel("Resolution").selectOption("144");
  await page.getByText("Video settings", { exact: true }).click();
  await page.getByLabel("Frame rate").selectOption("12");
  await page.getByText("Audio track", { exact: true }).click();
  await page.getByLabel("Volume").fill("50");
  const out = await save(page);
  expect(out.video).toMatchObject({ width: 144, height: 144, codec_name: "h264" });
  expect(Number(out.video.nb_frames)).toBeGreaterThanOrEqual(71);
  expect(Number(out.video.nb_frames)).toBeLessThanOrEqual(73);
  expect(out.duration).toBeCloseTo(6, 1);
  const first = sample(out.path, 1),
    second = sample(out.path, 4);
  expect(first.blue).toBeGreaterThan(200);
  expect(second.red).toBeGreaterThan(200);
  expect(Math.abs(first.hz - 880)).toBeLessThan(12);
  expect(Math.abs(second.hz - 440)).toBeLessThan(12);
  expect(first.rms).toBeGreaterThan(0.1);
  expect(first.rms).toBeLessThan(0.18);
  await expect(button(page, "Preview original")).toHaveAttribute("aria-pressed", "false");
  const video = page.locator("video");
  await expect(video).toHaveJSProperty("videoWidth", 144);
  await button(page, "Preview original").click();
  await expect(video).toHaveJSProperty("videoWidth", 320);
  await button(page, "Preview original").click();
  await expect(video).toHaveJSProperty("videoWidth", 144);
});

test("trim, remove clip, undo, redo and remove sound", async ({ page }) => {
  await seek(page, 1);
  await button(page, "Trim start").click();
  await seek(page, 4);
  await button(page, "Trim end").click();
  await seek(page, 2);
  await button(page, "Split").click();
  await button(page, "Remove clip").click();
  await button(page, "Undo").click();
  await button(page, "Redo").click();
  await page.getByText("Audio track", { exact: true }).click();
  await page.getByLabel("Remove audio").check();
  const out = await save(page);
  expect(out.duration).toBeCloseTo(2, 1);
  expect(out.audio).toBeUndefined();
  expect(out.name).toBe("source.edited.mp4");
});

test("size limit checks real bytes and recovers after an impossible edit", async ({ page }) => {
  await page.getByLabel("Size limit", { exact: true }).fill("100 B");
  await page.getByLabel("Size limit", { exact: true }).press("Enter");
  await expect(page.getByRole("alert")).toContainText("too small");
  await expect(button(page, "Download")).toBeDisabled();
  await page.getByLabel("Resolution").selectOption("144");
  await page.getByText("Video settings", { exact: true }).click();
  await page.getByLabel("Frame rate").selectOption("12");
  await button(page, "Adjust by percentage").click();
  await page.getByLabel("Target size").fill("85");
  const out = await save(page);
  expect(out.video.height).toBe(144);
  expect(out.size).toBeLessThanOrEqual(statSync(test.info().outputPath("source.mp4")).size * 0.85);
});

test("large input takes the streaming path and superseded jobs cannot win", async ({ page }, testInfo) => {
  const path = testInfo.outputPath("source.mp4");
  await button(page, "Close file").click();
  // A zero-length ISO free box extends to EOF. A sparse file exercises
  // the large-file path without committing a huge test asset.
  appendFileSync(path, Buffer.from([0, 0, 0, 0, 102, 114, 101, 101]));
  truncateSync(path, 35 * 1024 ** 2);
  await page.locator("input[type=file]").setInputFiles(path);
  await expect(button(page, "Download original")).toBeEnabled();
  await expect(page.locator(".filmstrip img").first()).toBeVisible();
  // Keep the first job pending even on machines that finish between UI actions.
  await page.evaluate(() => {
    const NativeWorker = Worker;
    window.Worker = class extends NativeWorker {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        window.Worker = NativeWorker;
        this.addEventListener("message", (event) => {
          if (event.data.progress) document.body.dataset.firstJob = "encoding";
          else event.stopImmediatePropagation();
        }, true);
      }
      override terminate() {
        document.body.dataset.firstJob = "terminated";
        super.terminate();
      }
    };
  });
  await button(page, "Compress").click();
  await expect(page.locator("body")).toHaveAttribute("data-first-job", "encoding");
  await page.getByLabel("Resolution").selectOption("144");
  await expect(page.locator("body")).toHaveAttribute("data-first-job", "terminated");
  const out = await save(page);
  expect(out.video.height).toBe(144);
  expect(out.audio.codec_name).toBe("aac");
  expect(out.duration).toBeCloseTo(6, 1);
  expect(out.size).toBeLessThan(35 * 1024 ** 2);
});

test("removing audio alone preserves the video stream without generation loss", async ({
  page,
}, testInfo) => {
  await page.getByText("Audio track", { exact: true }).click();
  await page.getByLabel("Remove audio").check();
  const out = await save(page);
  expect(out.audio).toBeUndefined();
  const hash = (path: string) => run(["-i", path, "-an", "-c:v", "copy", "-f", "hash", "-"]);
  expect(hash(out.path).equals(hash(testInfo.outputPath("source.mp4")))).toBe(true);
});

test("responsive filmstrip scrubs without edits and keeps Space and loop working", async ({ page }) => {
  await expect(page.locator(".filmstrip img").first()).toBeVisible();
  for (const width of [1280, 800, 375]) {
    await page.setViewportSize({ width, height: 800 });
    const editor = page.locator(".video-editor");
    expect(await editor.evaluate((el) => el.scrollWidth - el.clientWidth)).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
  }
  const track = page.getByRole("slider", { name: "Video timeline" });
  await track.click({ position: { x: 110, y: 32 } });
  await expect(button(page, "Split")).toBeEnabled();
  await expect(button(page, "Undo")).toBeDisabled();
  await page.keyboard.press("Space");
  await expect(button(page, "Pause")).toBeVisible();
  await button(page, "Loop").click();
  await expect(button(page, "Loop")).toHaveAttribute("aria-pressed", "true");
  await track.click({ position: { x: 180, y: 32 } });
  const video = page.locator(".video-monitor video");
  await video.evaluate((el: HTMLVideoElement) => { el.currentTime = el.duration - 0.3; });
  await expect.poll(() => video.evaluate((el: HTMLVideoElement) => !el.paused && el.currentTime < 2)).toBe(true);
  await expect(button(page, "Pause")).toBeVisible();
  await page.keyboard.press("Space");
  await expect(button(page, "Play")).toBeVisible();
});

test("1080p streaming compression decodes a real multi-chunk payload", async ({ page }, testInfo) => {
  test.setTimeout(90000);
  const path = testInfo.outputPath("fullhd.mp4");
  run([
    "-y",
    "-f",
    "lavfi",
    "-i",
    "testsrc2=size=1920x1080:rate=24:duration=3,noise=alls=24:allf=t",
    "-c:v",
    "libx264",
    "-threads",
    "2",
    "-preset",
    "ultrafast",
    "-crf",
    "10",
    "-pix_fmt",
    "yuv420p",
    "-an",
    path,
  ]);
  expect(statSync(path).size).toBeGreaterThan(32 * 1024 ** 2);
  await page.locator("input[type=file]").setInputFiles(path);
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Compress").click();
  await expect(button(page, "Download")).toBeEnabled({ timeout: 65000 });
  const out = await save(page);
  expect(out.size).toBeLessThan(statSync(path).size);
  expect(out.video).toMatchObject({ width: 1920, height: 1080, nb_frames: "72" });
  expect(out.duration).toBeCloseTo(3, 1);
  expect(out.audio).toBeUndefined();
});

test("MOV converts to VP8/Opus and Matroska to H.264/AAC, audio-only WebM stays audio", async ({
  page,
}, testInfo) => {
  const source = testInfo.outputPath("source.mp4");
  for (const ext of ["mov", "mkv", "webm"]) {
    const path = testInfo.outputPath("clip." + ext);
    run(["-y", "-i", source, ...(ext === "webm" ? ["-vn", "-c:a", "libopus"] : ["-c", "copy"]), path]);
    await button(page, "Close file").click();
    await page.locator("input[type=file]").setInputFiles(path);
    await expect(button(page, "Download original")).toBeEnabled();
    if (ext === "webm") {
      await expect(page.locator(".audio-editor")).toBeVisible();
    } else {
      await expect(page.locator(".video-editor")).toBeVisible();
      await page.getByText("Video settings", { exact: true }).click();
      await page.getByLabel("Video codec").selectOption(ext === "mov" ? "vp8" : "avc");
      const out = await save(page);
      expect(out.video.codec_name).toBe(ext === "mov" ? "vp8" : "h264");
      expect(out.audio.codec_name).toBe(ext === "mov" ? "opus" : "aac");
      expect(Math.abs(sample(out.path, 4).hz - 880)).toBeLessThan(12);
    }
  }
});

test("marking a range is reversible and removes just that interval from both tracks", async ({ page }) => {
  await seek(page, 1);
  await button(page, "Mark").click();
  await seek(page, 5);
  await expect(button(page, "Download original")).toBeEnabled();
  await page.getByRole("button", { name: /^Cut / }).click();
  const out = await save(page);
  expect(out.duration).toBeCloseTo(2, 1);
  const first = sample(out.path, 0.3);
  const last = sample(out.path, 1.5);
  expect(first.red).toBeGreaterThan(200);
  expect(last.blue).toBeGreaterThan(200);
  expect(Math.abs(first.hz - 440)).toBeLessThan(12);
  expect(Math.abs(last.hz - 880)).toBeLessThan(12);
  await button(page, "Undo").click();
  await expect(button(page, "Download original")).toBeEnabled();
});

test("video-only batches have video settings and retain individual edits in ZIPs", async ({
  page,
}, testInfo) => {
  const source = testInfo.outputPath("source.mp4");
  const copy = testInfo.outputPath("copy.mp4");
  copyFileSync(source, copy);
  await seek(page, 1.5);
  await button(page, "Trim end").click();
  await page.locator("input[type=file]").setInputFiles(copy);
  await expect(page.getByText("2 of 2 ready")).toBeVisible();
  await expect(page.getByRole("group", { name: "Video format" })).toBeVisible();
  await expect(button(page, "JPEG")).toHaveCount(0);
  await button(page, "source.mp4").click();
  await expect(button(page, "Undo")).toBeEnabled();
  await button(page, "Batch, 2 files").click();
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    button(page, "Download ZIP (2)").click(),
  ]);
  const entries = unzipSync(readFileSync(await download.path()));
  expect(Buffer.from(entries["copy.mp4"]).equals(readFileSync(source))).toBe(true);
  const edited = testInfo.outputPath("check.mp4");
  writeFileSync(edited, entries["source.edited.mp4"]);
  const duration = execFileSync("ffprobe", [
    "-v",
    "error",
    "-show_entries",
    "format=duration",
    "-of",
    "csv=p=0",
    edited,
  ]);
  expect(Number(duration)).toBeCloseTo(1.5, 1);
});

test("smart automatic compression drops compact 1080p to 720p MP4 and warns at unrealistic limits", async ({
  page,
}, testInfo) => {
  test.setTimeout(60000);
  const path = testInfo.outputPath("compact1080.mp4");
  run([
    "-y",
    "-f",
    "lavfi",
    "-i",
    "testsrc2=size=1920x1080:rate=30:duration=4",
    "-c:v",
    "libx264",
    "-threads",
    "2",
    "-b:v",
    "3M",
    "-maxrate",
    "3M",
    "-bufsize",
    "6M",
    "-pix_fmt",
    "yuv420p",
    "-an",
    path,
  ]);
  await page.locator("input[type=file]").setInputFiles(path);
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Compress").click();
  const out = await save(page);
  expect(out.video).toMatchObject({ width: 1280, height: 720, codec_name: "h264" });
  expect(out.size).toBeLessThan(statSync(path).size);

  await page.getByLabel("Size limit", { exact: true }).fill("5 KB");
  await page.getByLabel("Size limit", { exact: true }).press("Enter");
  await expect(page.getByRole("alert")).toContainText("too small");
  await expect(page.getByText(/Automatic resolution stops at 720p/)).toBeVisible();
  await expect(button(page, "Download")).toBeDisabled();
});
