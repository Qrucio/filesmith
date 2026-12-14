import assert from "node:assert/strict";
import { test } from "node:test";
import { geometry, videoPlan } from "../src/lib/video-plan.ts";

const info = {
  format: "mp4",
  codec: "avc",
  audio: "aac",
  duration: 20,
  fps: 30,
  width: 1920,
  height: 1080,
  encoders: ["avc", "vp9", "vp8"],
};
const plan = (preferences, clips = [{ start: 0, end: 20 }]) =>
  videoPlan(info, preferences, 10_000_000, clips);

test("split markers preserve the source, reordering same-duration clips requires export", () => {
  const clips = [
    { start: 0, end: 5 },
    { start: 5, end: 20 },
  ];
  assert.equal(plan({}, clips).edited, false);
  assert.equal(plan({}, clips.reverse()).edited, true);
  assert.equal(plan({ ceiling: 12_000_000 }).compress, false);
  assert.equal(plan({ video: { mute: true } }).copyVideo, true);
  assert.equal(plan({ video: { mute: true } }, clips).copyVideo, false);
});

test("crop offsets are in display pixels and resize never upscales", () => {
  assert.equal(plan({ video: { crop: "16:9" } }).edited, false);
  const portrait = geometry(info, { crop: "1:1", position: 100, height: 720 });
  assert.deepEqual(portrait, {
    crop: { width: 1080, height: 1080, left: 840, top: 0 },
    width: 720,
    height: 720,
  });
  assert.equal(geometry(info, { height: 2160 }).height, 1080);
  assert.equal(geometry(info, { crop: "9:16" }).width % 2, 0);
  assert.equal(plan({ video: { fps: 60 } }).fps, undefined);
});

test("duration, audio, container overhead and the input rate constrain video targets", () => {
  const limited = plan({ ceiling: 1_000_000 });
  assert.ok(((limited.bitrate + limited.audioRate) * 20) / 8 < 1_000_000);
  assert.ok(plan({ ceiling: 1_000_000 }, [{ start: 1, end: 6 }]).bitrate > limited.bitrate);
  assert.ok(plan({ video: { kbps: 12000 } }).bitrate < 4_000_000);
  assert.ok(plan({ video: { quality: "smaller" } }).bitrate < plan({ video: { quality: "higher" } }).bitrate);
  assert.equal(plan({ video: { format: "webm" } }).codec, "vp9");
  assert.equal(plan({ video: { mute: true } }).audioRate, 0);
});

test("smart automatic compression picks resolution cleanly and floors at 720p", () => {
  const uhd1440 = { ...info, width: 2560, height: 1440, duration: 20 };
  // Large 1440p file (>5 MB compressed) drops down to 1080p.
  const large1440 = videoPlan(uhd1440, { compress: true }, 75_000_000, [{ start: 0, end: 20 }]);
  assert.equal(large1440.width, 1920);
  assert.equal(large1440.height, 1080);
  assert.equal(large1440.autoResized, true);

  // Short high-bitrate 1440p clip that already shrinks well under threshold stays 1440p.
  const short1440 = videoPlan({ ...uhd1440, duration: 2 }, { compress: true }, 15_000_000, [{ start: 0, end: 2 }]);
  assert.equal(short1440.height, 1440);
  assert.equal(short1440.autoResized, false);

  // High-bitrate 1080p clip keeps 1080p without ruining resolution.
  const bloated1080 = videoPlan({ ...info, duration: 3, fps: 24 }, { compress: true }, 40_000_000, [
    { start: 0, end: 3 },
  ]);
  assert.equal(bloated1080.width, 1920);
  assert.equal(bloated1080.height, 1080);
  assert.equal(bloated1080.autoResized, false);

  // Already-compact 1080p video drops to 720p when Compress is pressed.
  const small1080 = videoPlan(info, { compress: true }, 10_000_000, [{ start: 0, end: 20 }]);
  assert.equal(small1080.width, 1280);
  assert.equal(small1080.height, 720);
  assert.equal(small1080.autoResized, true);

  // Portrait 1080p drops to 720x1280 rather than crushing short side below 720.
  const portrait1080 = { ...info, width: 1080, height: 1920 };
  const portraitSmall = videoPlan(portrait1080, { compress: true }, 10_000_000, [{ start: 0, end: 20 }]);
  assert.equal(portraitSmall.width, 720);
  assert.equal(portraitSmall.height, 1280);

  // Tight size limits stop automatically at 720p and never drop to 480p/360p on their own.
  const tight = videoPlan(uhd1440, { ceiling: 500_000 }, 50_000_000, [{ start: 0, end: 20 }]);
  assert.equal(tight.height, 720);

  // Manual resolution is always honored, and Auto prefers MP4 unless overridden.
  const manual = videoPlan(info, { compress: true, video: { height: 1080 } }, 10_000_000, [
    { start: 0, end: 20 },
  ]);
  assert.equal(manual.height, 1080);
  assert.equal(manual.autoResized, false);

  const webmSource = { ...info, format: "webm", codec: "vp9" };
  assert.equal(videoPlan(webmSource, { compress: true }, 10_000_000, [{ start: 0, end: 20 }]).format, "mp4");
  assert.equal(
    videoPlan(info, { ceiling: 500_000 }, 10_000_000, [{ start: 0, end: 20 }], { format: "webm" }).format,
    "webm",
  );
});
