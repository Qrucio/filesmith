import { inflateBounded, objectCount } from "./pdf-streams.ts";
import { indexedImage, ordinaryImage } from "./pdf-palette.ts";
import { zlibSync } from "fflate";
import {
  type PDFContext,
  PDFArray,
  PDFDict,
  PDFName,
  PDFParser,
  PDFRawStream,
  PDFRef,
  PDFStreamWriter,
  type PDFObject,
} from "pdf-lib";

// Work on QPDF's single-revision rewrite, never arbitrary incremental input.
// Share only byte-identical immutable resources. Each font keeps its widths,
// resource dictionary, encoding, glyph names and Unicode mapping.
const name = PDFName.of;
const fontStreams = ["FontFile", "FontFile2", "FontFile3", "CIDSet", "ToUnicode", "CIDToGIDMap"].map(name);

function fingerprint(bytes: Uint8Array) {
  let hash = 2166136261;
  // Most photos have unique lengths. Sample large streams for the lookup
  // only, then compare every byte of any match before sharing resources.
  const stride = Math.max(1, Math.floor(bytes.length / 1024));
  for (let i = 0; i < bytes.length; i += stride) hash = Math.imul(hash ^ bytes[i], 16777619);
  return hash;
}

// Recompress page instructions only, without parsing or rewriting text
// operators. Bound both inflated bytes and CPU work for long documents.
async function repackContents(context: PDFContext, pageDicts: PDFDict[]) {
  if (typeof DecompressionStream === "undefined") return;
  const seen = new Set<PDFRef>();
  let remaining = 16 * 1024 * 1024;
  for (const page of pageDicts) {
    const contents = page.get(name("Contents"));
    const resolved = context.lookup(contents);
    const refs = resolved instanceof PDFArray ? resolved.asArray() : [contents];
    for (const ref of refs) {
      if (!(ref instanceof PDFRef) || seen.has(ref)) continue;
      if (seen.size >= 128 || remaining <= 0) return;
      seen.add(ref);
      const stream = context.lookup(ref);
      // The upper two bits of the zlib FLG byte indicate compression effort.
      if (
        !(stream instanceof PDFRawStream) ||
        stream.dict.get(name("Filter")) !== name("FlateDecode") ||
        stream.dict.has(name("F")) ||
        stream.contents[1] >> 6 >= 2 ||
        stream.contents.length < 1024 ||
        stream.contents.length > 1024 * 1024
      )
        continue;
      const data = await inflateBounded(stream.contents, Math.min(remaining, 4 * 1024 * 1024));
      if (!data) return;
      remaining -= data.length;
      const compressed = zlibSync(data, { level: 9 });
      if (compressed.length < stream.contents.length)
        context.assign(ref, PDFRawStream.of(stream.dict, compressed));
    }
  }
}

function bytesEqual(a: Uint8Array, b: Uint8Array) {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

export async function compactStructure(bytes: Uint8Array, pages: number) {
  const count = await objectCount(bytes);
  if (!count) return;
  const context = await PDFParser.forBytesWithOptions(bytes, Infinity, true).parseDocument();
  const { Root, Encrypt } = context.trailerInfo;
  const catalog = context.lookup(Root, PDFDict);
  // Preserve version-sensitive workflows (e.g. PDF/A-1 and PDF/X).
  if (Encrypt || catalog.has(name("OutputIntents")) || catalog.has(name("Perms"))) return;
  const objects = context.enumerateIndirectObjects();
  if (objects.length !== count) return;
  const dictionaries: PDFDict[] = [];
  const uses = new Map<PDFRef, number>();
  const profiles = new Set<PDFArray>();
  const masks = new Set<PDFObject>();
  const visit = (obj: PDFObject) => {
    if (obj instanceof PDFRef) uses.set(obj, (uses.get(obj) ?? 0) + 1);
    else if (obj instanceof PDFRawStream) visit(obj.dict);
    else if (obj instanceof PDFDict) {
      dictionaries.push(obj);
      for (const key of ["Mask", "SMask"]) {
        const mask = obj.get(name(key));
        if (mask) masks.add(mask);
      }
      for (const child of obj.values()) visit(child);
    } else if (obj instanceof PDFArray) {
      if (obj.get(0) === name("ICCBased")) profiles.add(obj);
      for (let i = 0; i < obj.size(); i++) visit(obj.get(i));
    }
  };
  for (const [, object] of objects) visit(object);
  for (const value of Object.values(context.trailerInfo)) if (value) visit(value);
  const pageDicts = dictionaries.filter((d) => d.get(name("Type")) === name("Page"));
  if (pageDicts.length !== pages) return;
  await repackContents(context, pageDicts);

  const seen = new Map<string, PDFRef>();
  const fingerprints = new Map<PDFRef, string>();
  const share = (ref: PDFObject | undefined, replace: (existing: PDFRef) => void) => {
    if (!(ref instanceof PDFRef)) return;
    const stream = context.lookup(ref);
    if (!(stream instanceof PDFRawStream) || stream.dict.has(name("F"))) return;
    const data = stream.contents;
    let id = fingerprints.get(ref);
    if (!id) {
      id = data.length + ":" + fingerprint(data) + ":" + stream.dict.toString();
      fingerprints.set(ref, id);
    }
    const existing = seen.get(id);
    if (!existing) {
      seen.set(id, ref);
      return;
    }
    if (existing === ref) return;
    // A hash only selects candidates. Verify every byte before aliasing.
    const other = context.lookup(existing) as PDFRawStream;
    if (!bytesEqual(data, other.contents)) return;
    replace(existing);
    const left = (uses.get(ref) ?? 1) - 1;
    uses.set(ref, left);
    if (!left) context.delete(ref);
  };
  for (const profile of profiles) share(profile.get(1), (ref) => profile.set(1, ref));
  const imageRefs = new Set<PDFRef>();
  for (const dict of dictionaries) {
    const group = context.lookup(dict.get(name("XObject")));
    if (!(group instanceof PDFDict)) continue;
    for (const [key, ref] of group.entries()) {
      if (!(ref instanceof PDFRef) || masks.has(ref)) continue;
      const stream = context.lookup(ref);
      if (!(stream instanceof PDFRawStream) || !ordinaryImage(stream)) continue;
      share(ref, (existing) => group.set(key, existing));
      imageRefs.add(ref);
    }
  }
  const budget = { remaining: 32 * 1024 * 1024 };
  for (const ref of imageRefs) {
    const stream = context.lookup(ref);
    if (!(stream instanceof PDFRawStream)) continue;
    const indexed = await indexedImage(context, stream, budget);
    if (indexed) context.assign(ref, indexed);
  }
  for (const dict of dictionaries) {
    const type = dict.get(name("Type"));
    if (type !== name("Font") && type !== name("FontDescriptor")) continue;
    for (const key of fontStreams) share(dict.get(key), (ref) => dict.set(key, ref));
    if (dict.get(name("Subtype")) === name("Type3")) {
      const glyphs = context.lookup(dict.get(name("CharProcs")));
      if (glyphs instanceof PDFDict)
        for (const key of glyphs.keys()) share(glyphs.get(key), (ref) => glyphs.set(key, ref));
    }
  }
  const result = await PDFStreamWriter.forContext(context, Infinity, true, 100).serializeToBuffer();
  return result.length < bytes.length ? result : undefined;
}
