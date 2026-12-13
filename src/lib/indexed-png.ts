// Keep alpha values exact. An RGB entry is only compared to other entries
// with the same opacity, including when the palette is reduced.
type PixelBuffer = Pick<ImageData, "width" | "height" | "data">;
type Color = { rgb: number; count: number };

function group(colors: Color[], alpha: number) {
  let total = 0;
  const sum = [0, 0, 0],
    square = [0, 0, 0];
  for (const { rgb, count } of colors) {
    total += count;
    for (let c = 0; c < 3; c++) {
      const n = (rgb >>> (8 * c)) & 255;
      sum[c] += n * count;
      square[c] += n * n * count;
    }
  }
  const mean = sum.map((n) => n / total);
  const variance = square.map((n, c) => n - sum[c] * mean[c]);
  const score = colors.length === 1 ? 0 : Math.max(...variance);
  const shift = 8 * variance.indexOf(score);
  return { colors, alpha, score, shift, mean };
}

// Split the group with the largest remaining channel error at its
// weighted mean. Repeated colors in the background then cost few entries.
function paletteFor(data: Uint8ClampedArray, limit: number) {
  const histogram = new Map<number, Map<number, number>>();
  const step = Math.ceil(data.length / (4 * 400000));
  // Keep every distinct color for exact palettes, including isolated pixels.
  // Sample common opaque colors on larger pictures but retain rare alpha levels.
  let sample = 0,
    distinct = 0;
  for (let i = 0; i < data.length; i += 4) {
    const a = data[i + 3];
    let counts = histogram.get(a);
    if (!counts) {
      if (histogram.size >= 32) return;
      counts = new Map();
      histogram.set(a, counts);
    } else if (a === 255 && distinct > 256 && ++sample % step) continue;
    const rgb = data[i] * 65536 + data[i + 1] * 256 + data[i + 2];
    const count = counts.get(rgb) ?? 0;
    if (!count && ++distinct > 100000) return;
    counts.set(rgb, count + 1);
  }
  const groups = Array.from(histogram, ([alpha, map]) =>
    group(
      Array.from(map, ([rgb, count]) => ({ rgb, count })),
      alpha,
    ),
  );
  while (groups.length < limit) {
    let best = 0;
    for (let j = 1; j < groups.length; j++) if (groups[j].score > groups[best].score) best = j;
    const { colors, alpha, score, mean, shift } = groups[best];
    if (!score) break;
    const left: Color[] = [],
      right: Color[] = [];
    for (const color of colors) {
      const v = (color.rgb >>> shift) & 255;
      (v < mean[shift / 8] ? left : right).push(color);
    }
    groups[best] = group(left, alpha);
    groups.push(group(right, alpha));
  }
  return groups.map(({ mean, alpha }) => [
    Math.round(mean[2]),
    Math.round(mean[1]),
    Math.round(mean[0]),
    alpha,
  ]);
}

const crc = new Uint32Array(256);
for (let i = 0; i < 256; i++) {
  let value = i;
  for (let bit = 0; bit < 8; bit++) value = (value >>> 1) ^ (value & 1 ? 0xedb88320 : 0);
  crc[i] = value;
}

function chunk(type: string, data = new Uint8Array()) {
  const out = new Uint8Array(data.length + 12);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  out.set(new TextEncoder().encode(type), 4);
  out.set(data, 8);
  let check = 0xffffffff;
  for (let i = 4; i < out.length - 4; i++) check = (check >>> 8) ^ crc[(check ^ out[i]) & 255];
  view.setUint32(out.length - 4, ~check);
  return out;
}

async function indexedPng({ width, height, data }: PixelBuffer, limit: number) {
  const palette = paletteFor(data, limit);
  if (!palette) return;
  const rows = new Uint8Array((width + 1) * height);
  const keys = new Uint32Array(1 << 18),
    matches = new Uint16Array(keys.length);
  let error = 0;
  let position = 0;
  for (let i = 0; i < data.length; i += 4) {
    const r = data[i],
      g = data[i + 1],
      b = data[i + 2],
      a = data[i + 3];
    const key = (r * 16777216 + g * 65536 + b * 256 + a) >>> 0;
    const slot = Math.imul(key, 0x9e3779b1) >>> 14;
    let index = matches[slot] - 1;
    if (index < 0 || keys[slot] !== key) {
      let best = Infinity;
      for (let j = 0; j < palette.length; j++) {
        const color = palette[j];
        if (color[3] !== a) continue;
        const d = (r - color[0]) ** 2 + (g - color[1]) ** 2 + (b - color[2]) ** 2;
        if (d < best) {
          index = j;
          best = d;
          if (!d) break;
        }
      }
      keys[slot] = key;
      matches[slot] = index + 1;
    }
    if (position % (width + 1) === 0) position++;
    rows[position++] = index;
    const color = palette[index];
    const distance = (r - color[0]) ** 2 + (g - color[1]) ** 2 + (b - color[2]) ** 2;
    if (distance > 100 ** 2) return;
    error += distance;
  }
  // Decline palettes below ~36 dB PSNR. A photograph or a complex alpha
  // mask gets a truecolor PNG rather than arbitrary color quantization.
  if (error > 16 * width * height * 3) return;
  const blob = await png(width, height, new Blob([rows]).stream(), palette);
  return { blob, colors: palette.length };
}

// The first byte of each indexed row selects PNG filter 0. For truecolor,
// use the Sub filter and feed bounded strips directly to the compressor.
function rgbaRows({ data, width, height }: PixelBuffer) {
  const stride = width * 4;
  let y = 0;
  return new ReadableStream<Uint8Array<ArrayBuffer>>({
    pull(controller) {
      const rows = Math.min(32, height - y);
      const block = new Uint8Array(rows * (stride + 1));
      let out = 0;
      for (let j = 0; j < rows; j++, y++) {
        block[out++] = 1;
        const start = y * stride;
        for (let i = 0; i < stride; i++) block[out++] = data[start + i] - (i < 4 ? 0 : data[start + i - 4]);
      }
      controller.enqueue(block);
      if (y === height) controller.close();
    },
  });
}

async function png(
  width: number,
  height: number,
  rows: ReadableStream<Uint8Array<ArrayBuffer>>,
  palette?: number[][],
) {
  const header = new Uint8Array(13);
  const view = new DataView(header.buffer);
  view.setUint32(0, width);
  view.setUint32(4, height);
  header[8] = 8;
  header[9] = palette ? 3 : 6;
  const parts: BlobPart[] = [new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10]), chunk("IHDR", header)];
  if (palette) {
    parts.push(chunk("PLTE", new Uint8Array(palette.flatMap((c) => c.slice(0, 3)))));
    if (palette.some((c) => c[3] !== 255)) parts.push(chunk("tRNS", new Uint8Array(palette.map((c) => c[3]))));
  }
  const reader = rows.pipeThrough(new CompressionStream("deflate")).getReader();
  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    if (value.length) parts.push(chunk("IDAT", value));
  }
  parts.push(chunk("IEND"));
  return new Blob(parts, { type: "image/png" });
}

export async function encodeLargePng(input: PixelBuffer, ceiling?: number | null) {
  let best = await indexedPng(input, 256);
  // A size limit can trade palette entries for resolution. Keep exactly
  // the same alpha values and enforce the same error bound at every step.
  if (best && ceiling) {
    for (const limit of [144, 80]) {
      if (best.blob.size <= ceiling || best.colors <= limit) break;
      const next = await indexedPng(input, limit);
      if (!next) break;
      if (next.blob.size < best.blob.size) best = next;
    }
  }
  return best ?? { blob: await png(input.width, input.height, rgbaRows(input)), colors: undefined };
}
