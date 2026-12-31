// Offline color field. Regenerate with node scripts/brand.mjs. No shader,
// animation clock or live blur is needed by either client.
import sharp from "sharp";
import { copyFile } from "node:fs/promises";

const { sin, cos, min, max, hypot } = Math;
const ramp = [
  [0, 0x07080f], [.15, 0x080910], [.24, 0x101328], [.32, 0x142b76],
  [.395, 0x1f4bff], [.44, 0x6489ff], [.477, 0xe2ebff], [.5, 0xfff0dc],
  [.55, 0xff8f2b], [.65, 0xe8382c], [.76, 0x691f22], [.85, 0x1e111a],
  [.93, 0x07080f], [1, 0x07080f],
];
const colors = ramp.map(([, c]) => [c >> 16, c >> 8 & 255, c & 255]);
const black = colors[0];
const clamp = x => min(1, max(0, x));
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t);

function reflection(x, y, phase) {
  let u = x * 1.19 - .12, v = y * 1.92 - .33;
  u += .13 * sin(5*v + 1.8*u + phase) + .08 * sin(6*u + 7*v + 1.5*phase);
  v += .19 * sin(7*u + 1.7*v + phase*.2) + .09 * cos(6*v + 5*u + phase);
  let t = .44*u + 1.66*v + .37*sin(6*v - 1.3*u) + .2*sin(6*u + 4*v + phase) + .07*cos(10*v + u*5) + .07;
  t -= Math.floor(t);
  let k = 0;
  while (ramp[k+1][0] < t) k++;
  const hue = mix(colors[k], colors[k+1], (t - ramp[k][0]) / (ramp[k+1][0] - ramp[k][0]));
  return mix(black, hue, clamp(.85 + .29*cos(v*6 - u*3 + 1) + .23*sin(7*u + v*3)));
}

function render(width, height, pixel) {
  const data = Buffer.alloc(width * height * 3);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const rgb = pixel(x / width, y / height);
      for (let k = 0; k < 3; k++) data[(y * width + x) * 3 + k] = Math.round(rgb[k]);
    }
  }
  return sharp(data, {raw:{width, height, channels:3}});
}

// The soft highlights need only a few hundred samples. Downsample after
// blurring so that the texture stays smooth and cheap to upload on launch.
const surface = await render(1024, 1184, (x, y) => reflection(x, y, 5.32))
  .blur(4.8).png().toBuffer();
await sharp(surface).resize(512).webp({ quality: 97 }).toFile("public/liquid.webp");

// Studio-lit obsidian vinyl pressing for untagged audio files. Anodized dark
// micro-grooves catch a subtle diagonal specular sheen around a liquid-metal
// center label and recessed machined spindle hole.
await render(880, 880, (x, y) => {
  const u = x - .5, v = y - .5, r = hypot(u, v);
  const angle = Math.atan2(v, u);
  // Rich dark brushed sleeve canvas with subtle vignette behind the disc.
  const sleeve = () => {
    const shade = clamp(1 - r * 1.15);
    const glow = clamp(1 - hypot(x - .36, y - .30) * 1.3);
    const base = mix([9, 10, 16], [24, 26, 38], glow * 0.65 + shade * 0.25);
    return base;
  };
  const discR = .435;
  const labelR = .168;
  // Soft drop shadow cast by the vinyl onto the sleeve.
  if (r > discR) {
    const sd = (r - discR) / .065;
    const shadow = sd < 1 ? (1 - sd) ** 2 * 0.58 * clamp(0.65 + (u * .4 + v * .8)) : 0;
    return mix(sleeve(), [2, 3, 6], shadow);
  }
  // Tiny recessed dark spindle hole with subtle brushed lip.
  if (r < .014) return [6, 7, 11];
  if (r < .019) {
    const bevel = clamp(0.55 + 0.45 * ((-u - v) / r));
    return mix([40, 42, 54], [220, 212, 200], bevel * 0.6);
  }
  // Jewel-like liquid-metal center label with thin machined ring.
  if (r < labelR - .004) {
    const art = reflection(x * 2.15 - .45, y * 2.15 - .45, 5.18);
    const dome = clamp(0.82 + 0.22 * (-(u * .6 + v * .8) / labelR));
    const lip = clamp((r - (labelR - .016)) / .012);
    return mix(art.map(c => c * dome), [12, 13, 20], lip * 0.45);
  }
  if (r < labelR + .004) {
    const rim = clamp(0.45 + 0.55 * ((-u * .7 - v * .7) / r));
    return mix([20, 22, 32], [175, 165, 155], rim * 0.48);
  }
  // Deep anodized obsidian vinyl body with ultra-fine concentric micro-grooves
  // and realistic opposed anisotropic light lobes.
  const grooveFine = 0.5 + 0.5 * sin(r * 1680);
  const grooveBand = 0.5 + 0.5 * sin(r * 210 + 0.4);
  const leadIn = r > discR - .018 || (r > labelR + .008 && r < labelR + .046);
  const gStrength = leadIn ? 0.015 : (0.045 + 0.03 * grooveBand);
  const baseVinyl = mix([11, 12, 18], [24, 26, 36], grooveFine * gStrength + (leadIn ? 0.08 : 0));

  // Two opposing anisotropic studio reflections (cool indigo-silver + warm cream-amber).
  const lobeA = Math.pow(max(0, cos(angle + 0.72)), 8) + Math.pow(max(0, cos(angle - Math.PI + 0.72)), 8);
  const lobeB = Math.pow(max(0, cos(angle + 0.48)), 22) + Math.pow(max(0, cos(angle - Math.PI + 0.48)), 22);
  const specWarm = mix([255, 212, 175], [255, 143, 43], clamp((r - labelR) / (discR - labelR)));
  const specCool = mix([120, 145, 255], [218, 226, 255], 0.55);
  const sheenMix = mix(baseVinyl, specCool, lobeA * (0.14 + 0.1 * grooveFine));
  let out = mix(sheenMix, specWarm, lobeB * (0.13 + 0.12 * grooveFine));
  // Subtle outer bevel highlight on the disc rim.
  const edgeT = clamp((r - (discR - .007)) / .007);
  if (edgeT > 0) {
    const rim = clamp(0.5 + 0.5 * ((-u - v) / r));
    out = mix(out, mix([35, 38, 52], [200, 198, 210], rim * 0.45), edgeT * 0.65);
  }
  return out;
}).blur(.65).webp({ quality: 94 }).toFile("desktop/art/record.webp");
await sharp("desktop/art/record.webp").resize(128).png().toFile("desktop/art/audio.png");
await copyFile("public/favicon.svg", "desktop/art/app-icon.svg");
await sharp("public/favicon.svg", {density:288}).resize(256).png().toFile("desktop/art/app-icon.png");
