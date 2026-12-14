import { strFromU8, unzipSync } from "fflate";
import mammoth from "mammoth";
import { defaults, type TextSettings } from "./text";
import { blockSize, bodySizes, margins, paper, points } from "./text-layout";

// Mammoth converts document content but doesn't expose section dimensions.
function readSettings(buffer: ArrayBuffer) {
  const settings: TextSettings = { ...defaults, format: "docx" };
  const xml = unzipSync(new Uint8Array(buffer), {
    filter: (entry) =>
      (entry.name === "word/document.xml" || entry.name === "word/styles.xml") &&
      entry.originalSize <= 8 * 1024 * 1024,
  });
  function element(file: string, tag: string) {
    const bytes = xml["word/" + file + ".xml"];
    if (!bytes) return;
    return new DOMParser()
      .parseFromString(strFromU8(bytes), "application/xml")
      .getElementsByTagNameNS("*", tag)[0];
  }
  function attr(el: Element | undefined, name: string) {
    return Number(el?.getAttributeNS(el.namespaceURI, name));
  }
  const section = element("document", "sectPr");
  const dimensions = section?.getElementsByTagNameNS("*", "pgSz")[0];
  if (attr(dimensions, "w") === paper.Letter.width && attr(dimensions, "h") === paper.Letter.height)
    settings.page = "Letter";
  const inset = section?.getElementsByTagNameNS("*", "pgMar")[0];
  const margin = margins.find((value) =>
    ["left", "top", "bottom", "right"].every((key) => attr(inset, key) === value * 1440),
  );
  if (margin) settings.margin = margin;
  const size = attr(element("styles", "docDefaults")?.getElementsByTagNameNS("*", "sz")[0], "val") / 2;
  if (bodySizes.some((value) => value === size)) settings.size = size;
  return settings;
}

interface WordElement {
  type: string;
  styleId?: string;
  styleName?: string;
  isBold?: boolean;
  fontSize?: number;
  children?: WordElement[];
}

export async function readWord(buffer: ArrayBuffer) {
  const settings = readSettings(buffer);
  const styleMap = ["u => u", "strike => s", "highlight => mark"];
  const mapped = new Set<number>();
  // Map the explicit size of each Word run onto an inline span before schema parsing.
  function annotate(node: WordElement, base = settings.size) {
    if (node.type === "paragraph") {
      const level = Number(/^heading\s*([1-6])$/i.exec(node.styleId ?? node.styleName ?? "")?.[1] ?? 0);
      base = blockSize(settings.size, level);
    }
    if (node.type === "run" && node.fontSize && node.fontSize !== base) {
      const size = points(node.fontSize + "pt");
      if (size) {
        if (node.styleName === "Strong") node.isBold = true;
        node.styleId = "FileSmithSize" + size * 2;
        if (!mapped.has(size)) {
          styleMap.push(`r.${node.styleId} => span[style='font-size: ${size}pt']`);
          mapped.add(size);
        }
      }
    }
    node.children?.forEach((child) => annotate(child, base));
  }
  const { value } = await mammoth.convertToHtml(
    { arrayBuffer: buffer },
    {
      externalFileAccess: false,
      includeEmbeddedStyleMap: false,
      ignoreEmptyParagraphs: false,
      styleMap,
      transformDocument: (root) => {
        annotate(root);
        return root;
      },
      convertImage: mammoth.images.imgElement(async () => ({ src: "" })),
    },
  );
  return { html: value, settings };
}
