import sharp from "sharp";

for (const [name, input] of Object.entries({
  fjord: "fjord-export.png", ridge: "ridge-camera.jpg", scan: "scan-pack.png",
})) {
  await sharp("public/samples/" + input).resize({ width: 320 }).webp({ quality: 85 }).toFile("public/samples/" + name + ".webp");
}
