import type { Format, ImageColor } from "./types";

interface Metadata extends ImageColor {
  jpegSize?: { w: number; h: number };
  pngColorType?: number;
  preservePng?: boolean;
}

const tag = (data: DataView, offset: number, length = 4) =>
  String.fromCharCode(...new Uint8Array(data.buffer, data.byteOffset + offset, length));

const xmpHeaders = ["http://ns.adobe.com/xap/1.0/\0", "http://ns.adobe.com/xmp/extension/\0"];

function swapsAxes(exif: DataView) {
  if (exif.byteLength < 14 || tag(exif, 0, 6) !== "Exif\0\0") return false;
  const le = tag(exif, 6, 2) === "II";
  const dir = 6 + exif.getUint32(10, le);
  if (dir + 2 > exif.byteLength) return false;
  const count = exif.getUint16(dir, le);
  for (let i = 0, pos = dir + 2; i < count && pos + 12 <= exif.byteLength; i++, pos += 12) {
    if (exif.getUint16(pos, le) !== 0x112) continue;
    const orientation = exif.getUint16(pos + 8, le);
    return orientation >= 5 && orientation <= 8;
  }
  return false;
}

// Walk container headers, skipping compressed image data. These are hints for
// reporting color conversions and requesting scaled JPEG decodes. The browser
// still decodes every input, even when the original fits the requested limit.
export async function imageMetadata(file: Blob, format: Format): Promise<Metadata> {
  let start = 0;
  let buffer = new ArrayBuffer(0);
  const read = async (offset: number, size: number) => {
    if (offset < start || offset + size > start + buffer.byteLength) {
      start = offset;
      buffer = await file.slice(start, start + Math.max(size, 16384)).arrayBuffer();
    }
    return new DataView(buffer, offset - start, size);
  };
  const info: Metadata = {};
  if (format === "jpeg") {
    let rotated = false;
    let keepFrom = 0;
    const parts: Blob[] = [];
    let safe = true;
    for (let pos = 2; pos + 4 <= file.size;) {
      const header = await read(pos, 4);
      if (header.getUint8(0) !== 255) break;
      const marker = header.getUint8(1);
      if (marker === 255) {
        pos++;
        continue;
      }
      const size = header.getUint16(2) - 2;
      pos += 4;
      if (size < 0 || pos + size > file.size || marker === 0xd9) break;
      if (marker === 0xda) {
        if (safe && parts.length && info.jpegSize)
          info.jpegTrim = new Blob([...parts, file.slice(keepFrom)], { type: "image/jpeg" });
        break;
      }
      // Only comments and XMP can be omitted. Keep EXIF orientation, ICC
      // and Adobe transforms. Offset-based multi-picture files must stay intact.
      if (marker === 0xe2 && size >= 4 && tag(await read(pos, 4), 0) === "MPF\0") safe = false;
      const app1 = marker === 0xe1 ? await read(pos, size) : undefined;
      if (
        marker === 0xfe ||
        (app1 && xmpHeaders.some((h) => size >= h.length && tag(app1, 0, h.length) === h))
      ) {
        if (parts.length >= 128) safe = false;
        if (safe) {
          parts.push(file.slice(keepFrom, pos - 4));
          keepFrom = pos + size;
        }
      }
      if (app1 && swapsAxes(app1)) rotated = true;
      if (marker === 0xe2 && size >= 12 && tag(await read(pos, 12), 0, 12) === "ICC_PROFILE\0")
        info.hasProfile = true;
      if ([0xc0, 0xc1, 0xc2].includes(marker) && size >= 6) {
        const sof = await read(pos, 6);
        const w = sof.getUint16(3),
          h = sof.getUint16(1);
        if (w && h) info.jpegSize = { w, h };
      }
      pos += size;
    }
    if (rotated && info.jpegSize) info.jpegSize = { w: info.jpegSize.h, h: info.jpegSize.w };
  } else if (format === "png") {
    if (file.size >= 26) {
      const ihdr = await read(24, 2);
      info.bitDepth = ihdr.getUint8(0);
      info.pngColorType = ihdr.getUint8(1);
    }
    for (let pos = 8; pos + 12 <= file.size;) {
      const header = await read(pos, 8);
      const type = tag(header, 4);
      if (type === "IDAT") break;
      if (type === "iCCP") info.hasProfile = true;
      if (["eXIf", "gAMA", "cHRM", "cICP", "sBIT"].includes(type)) info.preservePng = true;
      pos += 12 + header.getUint32(0);
    }
  } else if (format === "webp") {
    for (let pos = 12; pos + 8 <= file.size;) {
      const header = await read(pos, 8);
      const size = header.getUint32(4, true);
      if (tag(header, 0) === "ICCP") info.hasProfile = true;
      pos += size + 8 + (size % 2);
    }
  } else {
    // Follow the AVIF property tree. Do not search for magic strings in
    // compressed samples, which could falsely identify an embedded profile.
    const boxes = async (pos: number, end: number, depth: number): Promise<void> => {
      while (pos + 8 <= end) {
        const header = await read(pos, 8);
        const type = tag(header, 4);
        let size = header.getUint32(0) || end - pos;
        let body = pos + 8;
        if (size === 1 && body + 8 <= end) {
          size = Number((await read(body, 8)).getBigUint64(0));
          body += 8;
        }
        const next = pos + size;
        if (next < body || next > end) break;
        if (type === ["meta", "iprp", "ipco"][depth])
          await boxes(body + (depth === 0 ? 4 : 0), next, depth + 1);
        if (depth === 3 && type === "colr" && next - body >= 4) {
          const color = await read(body, Math.min(6, next - body));
          const brand = tag(color, 0);
          if (
            brand === "prof" ||
            brand === "rICC" ||
            (brand === "nclx" && color.byteLength >= 6 && color.getUint16(4) > 2)
          )
            info.hasProfile = true;
        }
        if (depth === 3 && type === "pixi" && next - body >= 6) {
          info.bitDepth = Math.max(info.bitDepth ?? 0, (await read(body, 6)).getUint8(5));
        }
        pos = next;
      }
    };
    await boxes(0, file.size, 0);
  }
  return info;
}
