import sharp from "sharp";

for (const [name, input] of Object.entries({
  fjord: "public/samples/fjord-export.png",
  ridge: "public/samples/ridge-camera.jpg",
  scan: "scripts/scan-pack.png",
})) {
  await sharp(input).resize({ width: 320 }).webp({ quality: 85 }).toFile("public/samples/" + name + ".webp");
}
