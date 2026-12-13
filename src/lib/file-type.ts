import type { AudioSource, Format } from "./types";

const animated = "Animated images aren’t supported. Choose a still frame to convert.";
const invalid = "Unrecognized file. Choose a supported image, PDF, audio or video file.";

/** Don't trust a file extension or browser MIME for original-file passthrough. */
export async function identify(
  file: File,
  signal: AbortSignal,
): Promise<Format | "pdf" | { audio: AudioSource }> {
  const head = new Uint8Array(await file.slice(0, 4096).arrayBuffer());
  signal.throwIfAborted();
  const tag = (start: number, length = 4) => String.fromCharCode(...head.subarray(start, start + length));
  if (tag(0, 3) === "\xff\xd8\xff") return "jpeg";
  if (tag(0) === "RIFF" && tag(8) === "WEBP") {
    if (tag(12) === "VP8X" && head[20] & 2) throw new Error(animated);
    return "webp";
  }
  if (tag(0) === "RIFF" && tag(8) === "WAVE") return { audio: "wav" };
  if (tag(0) === "fLaC") return { audio: "flac" };
  if (tag(0) === "OggS") return { audio: "ogg" };
  if (tag(0) === "\x1a\x45\xdf\xa3") return { audio: "webm" };
  if (tag(0, 3) === "ID3" || (head[0] === 255 && (head[1] & 0xe0) === 0xe0))
    return { audio: head[0] === 255 && (head[1] & 6) === 0 ? "aac" : "mp3" };
  if (tag(4) === "ftyp") {
    const view = new DataView(head.buffer);
    const size = view.getUint32(0);
    const start = size === 1 ? 16 : 8;
    if (head.length < start + 8) throw new Error(invalid);
    const end = size === 1 ? Number(view.getBigUint64(8)) : size || file.size;
    if (end > file.size || end < start + 8 || end % 4 !== 0) throw new Error(invalid);
    // A compatible AVIF or sequence brand can appear beyond the first
    // read. Scan the declared box in aligned blocks, never the media payload.
    let avif = false;
    for (let offset = 0; offset < end;) {
      const block =
        offset === 0
          ? head
          : new Uint8Array(await file.slice(offset, Math.min(end, offset + 65536)).arrayBuffer());
      signal.throwIfAborted();
      const bytes = new DataView(block.buffer);
      for (let i = offset ? 0 : start; i < Math.min(block.length, end - offset); i += 4) {
        if (offset + i === start + 4) continue; // minor version
        const brand = bytes.getUint32(i);
        if (brand === 0x61766973) throw new Error(animated); // avis
        if (brand === 0x61766966) avif = true; // avif
      }
      offset += block.length;
    }
    if (avif) return "avif";
    if (/^(M4A |M4V |avc1|isom|iso[2-9]|mp4[12]|dash|qt  )$/.test(tag(start))) return { audio: "m4a" };
  }
  if (tag(0, 8) === "\x89PNG\r\n\x1a\n") {
    // An APNG animation control chunk must precede IDAT. Skip metadata by
    // length, so a large ICC profile cannot hide the animation flag.
    let offset = 8;
    while (offset + 8 <= file.size) {
      signal.throwIfAborted();
      const chunk =
        offset + 8 <= head.length
          ? head.subarray(offset, offset + 8)
          : new Uint8Array(await file.slice(offset, offset + 8).arrayBuffer());
      const type = String.fromCharCode(...chunk.subarray(4));
      if (type === "acTL") throw new Error(animated);
      if (type === "IDAT") return "png";
      offset += 12 + new DataView(chunk.buffer, chunk.byteOffset).getUint32(0);
    }
  }
  if (tag(0, 1024).includes("%PDF-")) return "pdf";
  throw new Error(invalid);
}
