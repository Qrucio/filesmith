import assert from "node:assert/strict";
import { test } from "node:test";
import { identify } from "../src/lib/file-type.ts";

const detect = (bytes) =>
  identify(new File([bytes], "wrong.pdf", { type: "application/pdf" }), new AbortController().signal);

test("document routing uses the header even for mislabeled files", async () => {
  assert.equal(await detect(Buffer.from([255, 216, 255, 224])), "jpeg");
  assert.equal(await detect(" \n%PDF-1.7"), "pdf");
  assert.equal(await detect("RIFF....WEBPVP8 "), "webp");
  await assert.rejects(detect("unrecognized input"), /Unrecognized/);
});

test("animation guards reject APNG after long metadata, WebP animations and AVIF sequences", async () => {
  const header = Buffer.from("89504e470d0a1a0a", "hex");
  const chunk = Buffer.alloc(5000);
  chunk.writeUInt32BE(chunk.length - 12, 0);
  chunk.write("iCCP", 4);
  await assert.rejects(detect(Buffer.concat([header, chunk, Buffer.from("....acTL")])), /Animated/);
  await assert.rejects(detect("RIFF....WEBPVP8X....\u0002"), /Animated/);
  await assert.rejects(detect("\0\0\0\u0014ftypavif....avis"), /Animated/);
  assert.equal(await detect("\0\0\0\u0014ftypmif1....avif"), "avif");
});

test("AVIF brands span full, extended and end-of-file boxes without masking late animation brands", async () => {
  for (const size of [0, 1, 70000]) {
    const ftyp = Buffer.alloc(70000);
    ftyp.writeUInt32BE(size);
    ftyp.write("ftyp", 4);
    if (size === 1) ftyp.writeBigUInt64BE(70000n, 8);
    ftyp.write("mif1", size === 1 ? 16 : 8);
    await assert.rejects(detect(ftyp), /Unrecognized/);
    ftyp.write("avif", 69992);
    assert.equal(await detect(ftyp), "avif");
    ftyp.write("avis", 69996);
    await assert.rejects(detect(ftyp), /Animated/);
  }
});

test("audio routing uses container and frame signatures, including RIFF WAV beside WebP",async()=>{
  for(const [data, audio] of [
    ["RIFF....WAVE","wav"],["ID3","mp3"],["OggS","ogg"],["fLaC","flac"],
    [Buffer.from([255,251]),"mp3"],[Buffer.from([255,241]),"aac"],
    [Buffer.from("1a45dfa3","hex"),"webm"],["\0\0\0\x10ftypM4A ....","m4a"],
  ]) assert.deepEqual(await detect(data),{audio});
});
