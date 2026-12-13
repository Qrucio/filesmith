import { inflateBounded } from "./pdf-streams.ts";
import { zlibSync } from "fflate";
import { PDFHexString, PDFName, PDFNumber, PDFRawStream, type PDFContext } from "pdf-lib";

const name = PDFName.of;
const restricted = [
  "Mask",
  "SMask",
  "SMaskInData",
  "ImageMask",
  "Alternates",
  "OC",
  "F",
  "StructParent",
  "Metadata",
].map(name);

export function ordinaryImage(stream: PDFRawStream) {
  const dict = stream.dict;
  return dict.get(name("Subtype")) === name("Image") && !restricted.some((key) => dict.has(key));
}

// PDF indexed images store a color table followed by MSB-first indices.
// Do not quantize: a 257th distinct color cancels this candidate entirely.
export function indexPixels(data: Uint8Array, width: number, height: number, channels: 1 | 3) {
  if (data.length !== width * height * channels) return;
  const indices = new Uint8Array(width * height);
  const colors = new Map<number, number>();
  const palette: number[] = [];
  for (let i = 0, j = 0; i < data.length; i += channels, j++) {
    const color = channels === 1 ? data[i] : data[i] * 65536 + data[i + 1] * 256 + data[i + 2];
    let index = colors.get(color);
    if (index === undefined) {
      if (colors.size === 256) return;
      index = colors.size;
      colors.set(color, index);
      for (let c = 0; c < channels; c++) palette.push(data[i + c]);
    }
    indices[j] = index;
  }
  const count = colors.size;
  const bits = count <= 2 ? 1 : count <= 4 ? 2 : count <= 16 ? 4 : 8;
  if (bits === 8) return { palette, count, bits, indices };
  const stride = Math.ceil((width * bits) / 8);
  const packed = new Uint8Array(stride * height);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      packed[y * stride + ((x * bits) >> 3)] |= indices[y * width + x] << (8 - bits - ((x * bits) % 8));
    }
  }
  return { palette, count, bits, indices: packed };
}

export async function indexedImage(context: PDFContext, stream: PDFRawStream, budget: { remaining: number }) {
  const { dict, contents } = stream;
  const space = dict.get(name("ColorSpace"));
  const channels = space === name("DeviceRGB") ? 3 : space === name("DeviceGray") ? 1 : 0;
  if (
    !channels ||
    !ordinaryImage(stream) ||
    contents.length < 512 ||
    dict.get(name("BitsPerComponent"))?.toString() !== "8" ||
    dict.get(name("Filter")) !== name("FlateDecode") ||
    ["Decode", "DecodeParms", "Interpolate", "Intent", "DL"].some((key) => dict.has(name(key)))
  )
    return;
  const width = Number(dict.get(name("Width")));
  const height = Number(dict.get(name("Height")));
  const size = width * height * channels;
  if (
    !Number.isInteger(width) ||
    !Number.isInteger(height) ||
    width < 1 ||
    height < 1 ||
    size > Math.min(budget.remaining, 16 * 1024 * 1024) ||
    typeof DecompressionStream === "undefined"
  )
    return;
  budget.remaining -= size;
  const data = await inflateBounded(contents, size);
  if (data?.length !== size) return;
  const indexed = indexPixels(data, width, height, channels);
  if (!indexed || (channels === 1 && indexed.bits === 8)) return;
  const compressed = zlibSync(indexed.indices, { level: 9 });
  if (compressed.length + 2 * indexed.palette.length + 32 >= contents.length) return;
  const next = dict.clone();
  const palette = PDFHexString.of(indexed.palette.map((c) => c.toString(16).padStart(2, "0")).join(""));
  next.set(name("ColorSpace"), context.obj([name("Indexed"), space!, indexed.count - 1, palette]));
  next.set(name("BitsPerComponent"), PDFNumber.of(indexed.bits));
  return PDFRawStream.of(next, compressed);
}
