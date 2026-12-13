import type { ImageInfo, PdfDocument } from "@lipoe/browser-qpdf";

// PDF color spaces may be indirect. Keep the original profile attached and
// encode the underlying channel values, without converting them to sRGB.
function supportedColor(doc: PdfDocument, image: ImageInfo, profiles: Map<number, string>) {
  const info = image.colorSpaceInfo;
  if (info?.family !== "ICCBased") {
    return (
      info?.family === "DeviceRGB" ||
      info?.family === "DeviceGray" ||
      image.colorSpace === "/DeviceRGB" ||
      image.colorSpace === "/DeviceGray"
    );
  }
  const ref = info.iccProfile;
  if (!ref || (info.components !== 1 && info.components !== 3)) return false;
  if (!profiles.has(ref.objId)) {
    const stream = doc.readImage(ref.objId, ref.generation);
    const profile = stream.ok && stream.value.encoding.kind === "samples" ? stream.value.data : undefined;
    // Validate the actual ICC header as well as the PDF's declared /N.
    const valid =
      profile && profile.length >= 128 && String.fromCharCode(...profile.subarray(36, 40)) === "acsp";
    profiles.set(ref.objId, valid ? String.fromCharCode(...profile.subarray(16, 20)) : "");
  }
  return profiles.get(ref.objId) === (info.components === 1 ? "GRAY" : "RGB ");
}

export const MAX_SAMPLES = 24_000_000;

function eligible(image: ImageInfo) {
  const { width, height, masks, encoding } = image;
  return (
    image.streamLength >= 8192 &&
    width >= 64 &&
    height >= 64 &&
    width * height <= (encoding?.kind === "jpeg" ? 64_000_000 : MAX_SAMPLES) &&
    Math.max(width, height) <= 16_384 &&
    image.bitsPerComponent === 8 &&
    (encoding?.kind === "jpeg" || encoding?.kind === "samples") &&
    (!image.decode ||
      (image.decode.length === 2 * (image.colorSpaceInfo?.components ?? 0) &&
        image.decode.every((value, i) => value === i % 2))) &&
    !masks.isStencilMask &&
    !masks.softMask &&
    !masks.mask &&
    !masks.softMaskInData &&
    !masks.softMaskOf.length &&
    !masks.maskOf.length
  );
}

export interface Candidate {
  image: ImageInfo;
  nativeDpi: number;
}

// A shared image is replaced once. Its largest use anywhere in the document,
// including in nested forms, sets the minimum safe pixel dimensions.
export function planImages(doc: PdfDocument, pages: number): Candidate[] {
  const images = doc.getImages({ recursive: true });
  if (!images.ok) return [];
  const profiles = new Map<number, string>();
  const candidates = new Map<number, Candidate>();
  for (const image of images.value) {
    if (eligible(image) && supportedColor(doc, image, profiles)) {
      candidates.set(image.objId, { image, nativeDpi: Infinity });
    }
  }
  if (!candidates.size) return [];
  for (let page = 0; page < pages; page++) {
    const info = doc.getPageInfo(page);
    const paints = doc.getImagePaints(page);
    if (!info.ok || !info.value.userUnit || !paints.ok) {
      // Unknown placements can invalidate the scale of a shared image.
      // Exclude only objects reachable from that page.
      for (const [id, { image }] of candidates) {
        if (!image.pages?.length || image.pages.includes(page)) candidates.delete(id);
      }
      continue;
    }
    for (const {
      ref,
      matrix: [a, b, c, d],
    } of paints.value) {
      const entry = candidates.get(ref.objId);
      if (!entry || entry.image.generation !== ref.generation) continue;
      const width = Math.hypot(a, b) * info.value.userUnit;
      const height = Math.hypot(c, d) * info.value.userUnit;
      entry.nativeDpi = Math.min(
        entry.nativeDpi,
        (entry.image.width * 72) / width,
        (entry.image.height * 72) / height,
      );
    }
  }
  return [...candidates.values()].filter(({ nativeDpi }) => Number.isFinite(nativeDpi) && nativeDpi > 0);
}

// Screenshots, line art and flat graphics often fare badly as JPEG. Look
// for a broad range of colors before converting a losslessly stored image.
export function photographic(rgb: Uint8Array, gray = false) {
  const colors = new Set<number>();
  const channels = gray ? 1 : 3;
  const stride = channels * Math.max(1, Math.floor(rgb.length / (4096 * channels)));
  let repeats = 0;
  let samples = 0;
  const threshold = gray ? 63 : 256;
  for (let i = 0; i < rgb.length; i += stride) {
    if (colors.size <= threshold)
      colors.add(gray ? rgb[i] : ((rgb[i] >> 3) << 10) | ((rgb[i + 1] >> 3) << 5) | (rgb[i + 2] >> 3));
    // Antialiased labels can have thousands of colors. Flat backgrounds
    // are a second signal to avoid JPEG halos around those labels.
    if (rgb[i] === rgb[i + channels] && (gray || (rgb[i + 1] === rgb[i + 4] && rgb[i + 2] === rgb[i + 5])))
      repeats++;
    samples++;
  }
  return colors.size > threshold && repeats < samples * 0.65;
}

// PDF placement and color space take precedence over JPEG EXIF/ICC hints.
// Strip those markers from a temporary decoder input only. Keep a valid
// Adobe transform for the native decoder. Reject unknown application markers.
export function jpegForDecode(bytes: Uint8Array, image: ImageInfo) {
  if (bytes[0] !== 0xff || bytes[1] !== 0xd8) return;
  const parts: BlobPart[] = [];
  const data = bytes as Uint8Array<ArrayBuffer>;
  let start = 0;
  let frame = false;
  for (let i = 2; i + 4 < bytes.length && bytes[i] === 0xff;) {
    const marker = bytes[i + 1];
    if (marker === 0xda) {
      if (!frame) return;
      parts.push(data.subarray(start));
      return new Blob(parts, { type: "image/jpeg" });
    }
    const length = bytes[i + 2] * 256 + bytes[i + 3];
    if (length < 2 || i + 2 + length > bytes.length) return;
    if (marker === 0xe1 || marker === 0xe2 || marker === 0xed) {
      parts.push(data.subarray(start, i));
      start = i + length + 2;
    } else if (marker === 0xee) {
      const components = image.colorSpaceInfo?.components;
      if (
        length !== 14 ||
        String.fromCharCode(...bytes.subarray(i + 4, i + 9)) !== "Adobe" ||
        (components !== 1 && components !== 3) ||
        bytes[i + 15] > (components === 3 ? 1 : 0)
      )
        return;
    } else if (marker >= 0xe1 && marker <= 0xef) return;
    if (marker === 0xc0 || marker === 0xc2) {
      if (length < 8) return;
      frame =
        bytes[i + 4] === 8 &&
        bytes[i + 5] * 256 + bytes[i + 6] === image.height &&
        bytes[i + 7] * 256 + bytes[i + 8] === image.width &&
        bytes[i + 9] === image.colorSpaceInfo?.components;
    }
    i += length + 2;
  }
}
