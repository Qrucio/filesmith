const encoder = new TextEncoder();
const reserved = /^(?:con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[0-9¹²³]) *(?:\.|$)/i;

function fileName(base: string, extension: string, suffix: string) {
  let stem =
    base
      .normalize("NFC")
      .replace(/[<>:"/\\|?*\p{Cc}\p{Bidi_Control}]/gu, "_")
      .replace(/^[.\s]+/u, "") || "file";
  if (reserved.test(stem)) stem = "_" + stem;
  const ext = extension.replace(/[^a-z0-9]/gi, "").slice(0, 16);
  const ending = suffix + (ext ? "." + ext : "");
  // Keep the extension and duplicate counter intact on filesystems with a
  // 255-byte component limit. encodeInto stops at a complete code point.
  const { read } = encoder.encodeInto(stem, new Uint8Array(255 - ending.length));
  return stem.slice(0, read).replace(/[.\s]+$/u, "") + ending;
}

export function safeName(base: string, extension: string): string {
  return fileName(base, extension, "");
}

export function download(blob: Blob, name: string): void {
  const link = document.createElement("a");
  const url = URL.createObjectURL(blob);
  link.href = url;
  link.download = name;
  link.hidden = true;
  document.body.append(link);
  try {
    link.click();
  } finally {
    link.remove();
    // Revoking immediately races the browser's asynchronous download.
    window.setTimeout(() => URL.revokeObjectURL(url), 30_000);
  }
}

async function asPng(blob: Blob) {
  if (blob.type === "image/png") return blob;
  const bitmap = await createImageBitmap(blob);
  try {
    const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Unable to prepare the clipboard image.");
    context.drawImage(bitmap, 0, 0);
    return canvas.convertToBlob({ type: "image/png" });
  } finally {
    bitmap.close();
  }
}

async function writeClipboardPng(makePng: () => Blob | Promise<Blob>): Promise<void> {
  if (typeof ClipboardItem === "undefined" || !navigator.clipboard?.write) {
    throw new Error("Clipboard unavailable. Download the image instead.");
  }
  // Start the clipboard write during the click, even if conversion or rendering takes time.
  await navigator.clipboard.write([new ClipboardItem({ "image/png": makePng() })]);
}

export async function copyImage(blob: Blob): Promise<void> {
  return writeClipboardPng(() => asPng(blob));
}

export async function copyPng(makePng: () => Promise<Blob>): Promise<void> {
  return writeClipboardPng(makePng);
}

function uniqueNames() {
  const counts = new Map<string, number>();
  return (name: string) => {
    const dot = name.lastIndexOf(".");
    const base = dot > 0 ? name.slice(0, dot) : name;
    const ext = dot > 0 ? name.slice(dot + 1) : "";
    let result = safeName(base, ext);
    const key = result.toLowerCase();
    let count = counts.get(key) ?? 1;
    while (counts.has(result.toLowerCase())) {
      result = fileName(base, ext, ` (${++count})`);
    }
    counts.set(result.toLowerCase(), 1);
    counts.set(key, count);
    return result;
  };
}

export async function zipFiles(
  files: { blob: Blob; name: string }[],
  signal: AbortSignal,
  onProgress: (count: number) => void,
): Promise<Blob> {
  signal.throwIfAborted();
  if (!files.length) throw new Error("No files are ready to download.");
  if (files.length > 65_535) throw new Error("Split the batch into fewer than 65,536 files per ZIP.");

  // Check the standard ZIP limit before reading any data. Each stored entry
  // has a local header, data descriptor and directory record, plus two names.
  const uniqueName = uniqueNames();
  let size = 22;
  const entries = files.map(({ blob, name }) => {
    const filename = uniqueName(name);
    size += blob.size + 30 + 16 + 46 + 2 * encoder.encode(filename).length;
    return { blob, filename };
  });
  if (size >= 2 ** 32) throw new Error("This ZIP would exceed 4 GiB. Download smaller batches.");

  // The files are already compressed. Read a bounded slice for the CRC,
  // then reuse its immutable Blob in the archive instead of retaining its bytes.
  const { Zip, ZipPassThrough } = await import("fflate");
  const parts: BlobPart[] = [];
  let current: { bytes: Uint8Array; slice: Blob } | undefined;
  const archive = new Zip((error, data) => {
    if (error) throw error;
    parts.push(data === current?.bytes ? current.slice : data);
  });
  const chunkSize = 1024 * 1024;
  let done = 0;
  for (const { blob, filename } of entries) {
    signal.throwIfAborted();
    const entry = new ZipPassThrough(filename);
    archive.add(entry);
    let offset = 0;
    do {
      const slice = blob.slice(offset, offset + chunkSize);
      const bytes = new Uint8Array(await slice.arrayBuffer());
      signal.throwIfAborted();
      offset += slice.size;
      current = { bytes, slice };
      entry.push(bytes, offset === blob.size);
      current = undefined;
    } while (offset < blob.size);
    onProgress(++done);
  }
  signal.throwIfAborted();
  archive.end();
  return new Blob(parts, { type: "application/zip" });
}
