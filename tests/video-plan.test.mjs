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
