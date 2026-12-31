import { audioOutputFormat } from "./audio-settings";
import { fitsCanvas } from "./canvas-limits";
import { identify } from "./file-type";
import { extFor, formatLabel, mimeFor } from "./format";
import { safeName } from "./export";
import { inspectImage, measure } from "./image";
import type { Doc, Format, Info, Result, Settings, Preferences } from "./types";

export function settingsFor(prefs: Preferences, info?: Info, pdf = !!info?.pages): Settings {
  const compressing = !!(prefs.compress || prefs.ceiling);
  const pdfMode = prefs.pdfMode ?? (compressing ? "smart" : "lossless");
  const format = pdf ? "jpeg" : (prefs.format ?? info?.format ?? "jpeg");
  const defaultQuality = pdf
    ? pdfMode === "smart"
      ? 0.75
      : 0.82
    : !compressing && prefs.quality === undefined
      ? format === "avif"
        ? 0.82
        : format === "webp"
          ? 0.9
          : 0.92
      : ((format === info?.format ? info.quality : undefined) ??
        (format === "avif" ? 0.55 : format === "webp" ? 0.8 : 0.82));
  return {
    format,
    // PDF size targets use automatic quality independently of the hidden slider.
    quality: pdf
      ? prefs.ceiling
        ? defaultQuality
        : (prefs.pdfQuality ?? defaultQuality)
      : (prefs.quality ?? defaultQuality),
    ceiling: prefs.ceiling ?? null,
    maxEdge: prefs.maxEdge ?? null,
    pdfMode,
    dpi: prefs.dpi ?? 150,
    reencode: prefs.reencode ?? false,
    keepDimensions: prefs.keepDimensions ?? false,
  };
}

export function outputFormat(doc: Doc) {
  if (doc.kind === "video")
    return (
      doc.result?.video?.format ??
      (doc.result?.original ? doc.info?.video?.format : doc.preferences.video?.format) ??
      doc.info?.video?.format ??
      "mp4"
    );
  if (doc.kind === "pdf") return "pdf";
  if (doc.kind === "audio") return doc.result?.audio?.format ?? audioOutputFormat(doc.preferences, doc.info?.audio?.format);
  return doc.result?.original && doc.info?.sourceFormat
    ? doc.info.sourceFormat
    : (doc.result?.imageFormat ?? settingsFor(doc.preferences, doc.info).format);
}

export function changedFormat(doc: Doc) {
  return doc.kind !== "pdf" &&
    outputFormat(doc) !== (doc.info?.video?.format ?? doc.info?.audio?.format ?? doc.info?.sourceFormat);
}

export function autoFormatChange(doc: Doc) {
  if (
    doc.kind === "image" &&
    !doc.preferences.format &&
    doc.info?.sourceFormat &&
    doc.result &&
    !doc.result.original &&
    !doc.result.blockedReason &&
    outputFormat(doc) !== doc.info.sourceFormat
  ) {
    return doc.info.sourceFormat;
  }
  if (
    doc.kind === "video" &&
    !doc.preferences.video?.format &&
    !doc.preferences.video?.codec &&
    doc.info?.video &&
    doc.info.video.format !== "webm" &&
    doc.info.video.encoders.includes("avc") &&
    doc.result &&
    !doc.result.original &&
    !doc.result.blockedReason &&
    doc.result.video?.format === "webm"
  ) {
    return "mp4" as const;
  }
  return undefined;
}

export function outputName(doc: Doc) {
  const stem = doc.file.name.replace(/\.[^.]+$/, "") || "file";
  const suffix = doc.pdfEdits?.some((e) => e.type === "redact")
    ? ".redacted"
    : doc.timeline?.past.length || doc.pdfEdits?.length
      ? ".edited"
      : ".optimized";
  const conversion =
    doc.kind === "video"
      ? outputFormat(doc) !== doc.info?.video?.format
      : doc.kind === "audio"
        ? outputFormat(doc) !== doc.info?.audio?.format
        : doc.kind === "image" && doc.preferences.format && doc.preferences.format !== doc.info?.sourceFormat;
  return safeName(
    doc.stem?.trim() || (doc.result?.original || conversion ? stem : stem + suffix),
    extFor(outputFormat(doc)),
  );
}

export function sourceLabel(doc: Doc) {
  const format =
    doc.kind === "pdf"
      ? "pdf"
      : (doc.info?.video?.format ??
        doc.info?.audio?.format ??
        doc.info?.sourceFormat ??
        doc.file.name.split(".").pop());
  return formatLabel(format || "image");
}

export async function inspect(
  file: File,
  signal: AbortSignal,
  prefs?: Preferences,
  progress?: (label: string) => void,
): Promise<{ file: File; kind: Doc["kind"]; info: Info; finishPdf?: () => Promise<Result> }> {
  if (!file.size) throw new Error("This file is empty. Choose a different file.");
  const format = await identify(file, signal);
  if (typeof format === "object") {
    if (format.audio === "m4a" || format.audio === "webm") {
      const { inspectVideo } = await import("./video");
      const video = await inspectVideo(file, signal);
      if (video) return video;
    }
    const { inspectAudio } = await import("./audio");
    return inspectAudio(file, format.audio, signal);
  }
  const type = format === "pdf" ? "application/pdf" : mimeFor(format);
  if (file.type !== type) file = new File([file], file.name, { type, lastModified: file.lastModified });
  if (format === "pdf") {
    const { inspectPdf, prepareAutomatic } = await import("./pdf");
    signal.throwIfAborted();
    if (prefs && progress && file.size >= 4 * 1024 * 1024 && file.size <= 32 * 1024 * 1024) {
      const settings = settingsFor(prefs, undefined, true);
      if (settings.pdfMode === "smart" && !settings.ceiling) {
        return { file, kind: "pdf" as const, ...await prepareAutomatic(file, settings, signal, progress) };
      }
    }
    return { file, kind: "pdf" as const, info: await inspectPdf(file, signal) };
  }
  return { file, kind: "image" as const, info: await inspectImage(file, format, signal) };
}

function imageCompressionRequested(prefs: Preferences) {
  return !!(prefs.compress || prefs.ceiling || prefs.quality !== undefined || prefs.reencode);
}

// The suggested Auto format can differ from the actual input format.
export function unchangedImage(file: File, info: Info, prefs: Preferences): Result | undefined {
  const { width, height, sourceFormat } = info;
  if (
    imageCompressionRequested(prefs) ||
    (prefs.format && prefs.format !== sourceFormat) ||
    (prefs.maxEdge && prefs.maxEdge < Math.max(width, height))
  )
    return undefined;
  return { blob: file, width, height, original: true };
}

export async function convert(
  doc: Doc,
  info: Info,
  signal: AbortSignal,
  progress: (label: string) => void,
): Promise<Result> {
  const { file, kind, preferences: prefs } = doc;
  if (info.video) {
    const { convertVideo } = await import("./video");
    return convertVideo(doc, info.video, signal, progress);
  }
  if (info.audio) {
    const { convertAudio } = await import("./audio");
    return convertAudio(doc, info.audio, signal, progress);
  }
  const { width, height } = info;
  const settings = settingsFor(prefs, info);
  const { ceiling, maxEdge } = settings;
  const original = { blob: file, width, height, original: true };
  const imageCompression = imageCompressionRequested(prefs);
  if (kind === "image") {
    const unchanged = unchangedImage(file, info, prefs);
    if (unchanged) return unchanged;
  }
  if (kind === "pdf" && info.pdfRestriction) throw new Error(info.pdfRestriction);
  const pdfCompression = !!(prefs.compress || ceiling || prefs.pdfMode);
  if (kind === "pdf" && !pdfCompression && !doc.pdfEdits?.length) {
    return original;
  }
  // Auto may return any input byte-for-byte, including WebP. Only a
  // requested conversion, resize or re-encode requires new image data.
  const canKeep =
    kind === "pdf"
      ? !doc.pdfEdits?.length && settings.pdfMode !== "raster"
      : !settings.reencode &&
        (!prefs.format ||
          (prefs.format === info.sourceFormat &&
            (ceiling !== null || prefs.quality === undefined || settings.format === "png"))) &&
        (!maxEdge || maxEdge >= Math.max(width, height));
  if (canKeep && ceiling && file.size <= ceiling) return original;

  let result: Result;
  if (kind === "pdf") {
    const { measurePdf } = await import("./pdf");
    signal.throwIfAborted();
    if (doc.pdfEdits?.length) {
      const { applyPdfEdits } = await import("./pdf-edits");
      // The edited document is the only permissible fallback, even if the
      // original meets the target or a smaller rewrite isn't possible.
      const edited = await applyPdfEdits(file, doc.pdfEdits, signal, progress);
      const pdf = await measurePdf(edited, info.pages!, settings, signal, progress);
      return { ...pdf, width, height, original: false };
    }
    const pdf = await measurePdf(file, info.pages!, settings, signal, progress);
    return { ...pdf, width, height };
  } else {
    // Keep JPEG coefficients intact if removing optional headers suffices.
    const trimmed = info.jpegTrim;
    if (
      canKeep &&
      trimmed &&
      (ceiling || prefs.quality === undefined) &&
      trimmed.size <= (ceiling ?? file.size * 0.9)
    ) {
      return { blob: trimmed, width, height, originalSamples: true, lossless: true };
    }
    // Preserve high-depth/profiled PNGs and the tiled path for oversized artwork.
    // JPEG cannot represent transparency, even when the source is AVIF.
    const compareFormats =
      ceiling &&
      !prefs.format &&
      file.size > ceiling &&
      !(info.sourceFormat === "png" && (info.hasProfile || (info.bitDepth ?? 8) > 8)) &&
      !(settings.format === "png" && !fitsCanvas(width, height));
    const alternatives: Format[] =
      info.hasAlpha || settings.format === "png" ? ["webp", "avif"] : ["jpeg", "webp", "avif"];
    result = await measure(
      file,
      {
        ...settings,
        sourceFormat: info.sourceFormat,
        autoFormats: compareFormats ? [...new Set([settings.format, ...alternatives])] : undefined,
        graphic: info.graphic,
        tryLosslessWebP:
          settings.format === "webp" &&
          ((!ceiling && (settings.quality === 1 || !imageCompression)) ||
            (info.graphic && (prefs.quality === undefined || !!ceiling))),
        nativePng: prefs.format === "png" && info.sourceFormat !== "png" && !imageCompression,
        indexedPng: !prefs.format && settings.format === "png" && !fitsCanvas(width, height),
        sourceSize: { w: width, h: height },
        automatic:
          imageCompression &&
          prefs.quality === undefined &&
          !ceiling &&
          (!prefs.format || prefs.format === info.sourceFormat),
      },
      signal,
      progress,
    );
    if (result.blob.type !== mimeFor(result.imageFormat ?? settings.format))
      throw new Error("This browser couldn't encode that format. Try another one.");
  }
  if (canKeep && result.blob.size >= file.size && (!ceiling || file.size <= ceiling)) return original;
  if (result.blockedReason || (ceiling && result.blob.size > ceiling)) {
    const best = canKeep && file.size < result.blob.size ? original : result;
    return {
      ...best,
      blockedReason: result.blockedReason || "This file exceeds the limit. Try a larger size.",
    };
  }
  return result;
}
