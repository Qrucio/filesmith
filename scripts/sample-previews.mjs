import { execFileSync } from "node:child_process";
import sharp from "sharp";

for (const [name, input] of Object.entries({
  fjord: "fjord-export.png", ridge: execFileSync("ffmpeg", [
    "-loglevel", "error", "-i", "public/samples/ridge-clip.mp4", "-frames:v", "1",
    "-vf", "scale=320:-1", "-f", "image2pipe", "-vcodec", "png", "-",
  ]), scan: "scan-pack.png",
})) {
  await sharp(typeof input === "string" ? "public/samples/" + input : input).resize({ width: 320 }).webp({ quality: 85 }).toFile("public/samples/" + name + ".webp");
}
