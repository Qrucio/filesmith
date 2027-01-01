import { Extension, getSchema, getHTMLFromFragment, type JSONContent } from "@tiptap/core";
import { MarkdownManager } from "@tiptap/markdown";
import { DOMParser, type Node } from "@tiptap/pm/model";
import StarterKit from "@tiptap/starter-kit";
import { TaskList, TaskItem } from "@tiptap/extension-list";
import Highlight from "@tiptap/extension-highlight";
import TextAlign from "@tiptap/extension-text-align";
import { TextStyle, FontSize } from "@tiptap/extension-text-style";
import { points } from "./text-layout.ts";
import DOMPurify from "dompurify";
import {
  defaults,
  looksLikeMarkdown,
  makeDraft,
  plainText,
  textDocument,
  withEndings,
  type Draft,
  type TextFormat,
} from "./text.ts";

const continuation = Extension.create({
  name: "continuation",
  addGlobalAttributes: () => [
    {
      types: ["paragraph"],
      attributes: { continuation: { default: false, rendered: false, keepOnSplit: false } },
    },
  ],
});

// Same schema for the React editor, importers and headless Markdown conversions.
export const documentExtensions = [
  StarterKit.configure({
    link: { openOnClick: false, defaultProtocol: "https", linkOnPaste: false },
    trailingNode: false,
  }),
  TaskList,
  TaskItem.configure({ nested: true }),
  Highlight,
  TextStyle,
  FontSize,
  TextAlign.configure({ types: ["paragraph", "heading"] }),
  continuation,
];
const schema = getSchema(documentExtensions);
const manager = new MarkdownManager({ extensions: documentExtensions });

function emptyParagraph(block: JSONContent) {
  return block.type === "paragraph" && !block.content?.length;
}

export function markdown(doc: JSONContent) {
  // Tiptap normally inserts two newlines between every pair of blocks. An
  // explicit empty paragraph already supplies the blank line between them.
  const blocks = doc.content ?? [];
  const parts: string[] = [];
  for (const [index, block] of blocks.entries()) {
    const previous = blocks[index - 1];
    const empty = emptyParagraph(block);
    if (previous) {
      const wrapped = previous.type === "paragraph" && block.attrs?.continuation;
      parts.push(empty || emptyParagraph(previous) || wrapped ? "\n" : "\n\n");
    }
    if (!empty) parts.push(manager.renderNodes(block, doc, "", index));
  }
  return parts.join("");
}

function sanitizeMarks(node: JSONContent) {
  if (node.marks)
    node.marks = node.marks.filter(
      (mark) =>
        mark.type !== "link" || /^(https?:\/\/|mailto:|tel:|#|\.{0,2}\/(?!\/))/i.test(mark.attrs?.href ?? ""),
    );
  if (node.marks)
    node.marks = node.marks.filter((mark) => {
      if (mark.type !== "textStyle") return true;
      const size = points(mark.attrs?.fontSize);
      if (!size) return false;
      mark.attrs = { fontSize: size + "pt" };
      return true;
    });
  node.content?.forEach(sanitizeMarks);
}

function validated(json: JSONContent): JSONContent {
  sanitizeMarks(json);
  const doc = schema.nodeFromJSON(json);
  doc.check();
  return doc.toJSON();
}

export function parseMarkdown(source: string) {
  if (!source.trim()) return textDocument(source);
  // Check actual tokens so examples inside code fences stay intact.
  if (source.includes("|") || source.includes("![") || /<(?:img|table)\b/i.test(source)) {
    manager.instance.walkTokens(manager.instance.lexer(source), (token) => {
      if (
        token.type === "image" ||
        token.type === "table" ||
        (token.type === "html" && /<(?:img|table)\b/i.test(token.raw))
      ) {
        throw new Error("Table or image syntax kept as text.");
      }
    });
  }
  return validated(manager.parse(source));
}

export function parseHTML(html: string) {
  const fragment = DOMPurify.sanitize(html, {
    RETURN_DOM_FRAGMENT: true,
    ALLOWED_TAGS: [
      "section",
      "article",
      "div",
      "p",
      "br",
      "span",
      "a",
      "b",
      "strong",
      "em",
      "i",
      "u",
      "s",
      "strike",
      "del",
      "code",
      "pre",
      "mark",
      "blockquote",
      "hr",
      "ul",
      "ol",
      "li",
      "label",
      "h1",
      "h2",
      "h3",
      "h4",
      "h5",
      "h6",
      "table",
      "tr",
      "td",
      "th",
      "tbody",
      "thead",
    ],
    ALLOWED_ATTR: ["style", "href", "start", "data-type", "data-checked"],
    ALLOW_DATA_ATTR: false,
  });
  if (!fragment) throw new Error("Couldn’t read this HTML.");
  // Read only typographic CSS via the schema. No original HTML is mounted or exported.
  for (const cell of fragment.querySelectorAll("td:not(:last-child),th:not(:last-child)")) cell.append("\t");
  for (const table of fragment.querySelectorAll("table")) {
    // The header and body have separate last-child rows, but share one sequence.
    for (const row of Array.from(table.rows).slice(0, -1)) row.append(document.createElement("br"));
  }
  const parsed = DOMParser.fromSchema(schema).parse(fragment, { preserveWhitespace: true });
  return validated(parsed.toJSON());
}

export interface Parsed {
  body: JSONContent;
  format: TextFormat;
  detected?: boolean;
  note?: string;
}

export function parsePaste(value: string, html = ""): Parsed {
  const rich =
    /<(?:strong|b|i|em|u|s|strike|del|a|h[1-6]|ul|ol|blockquote|pre|mark|code|table|hr)\b|font-size:\s*[\d.]+(?:pt|px)|font-weight:\s*(?:bold|[6-9]00)|font-style:\s*italic|text-decoration(?:-line)?:\s*(?:underline|line-through)|text-align:\s*(?:center|right|justify)|data-pm-slice=/i.test(
      html,
    );
  const structured = /<(?:p|br)\b/i.test(html) && !looksLikeMarkdown(value);
  if (html && (rich || structured || !value)) {
    const body = parseHTML(html);
    if (!value || schema.nodeFromJSON(body).textContent.trim()) return { body, format: "html" };
  }
  if (looksLikeMarkdown(value)) {
    try {
      return { body: parseMarkdown(value), format: "md", detected: true };
    } catch {
      return {
        body: textDocument(value),
        format: "txt",
        note: "Some Markdown is unsupported. Kept the original text.",
      };
    }
  }
  return { body: textDocument(value), format: "txt" };
}

export function pastedDraft(raw: string, html: string) {
  const { format, ...parsed } = parsePaste(raw, html);
  return makeDraft({
    ...parsed,
    original: raw || undefined,
    settings: { ...defaults, format, endings: raw.includes("\r\n") ? "CRLF" : "LF" },
  });
}

export async function readDraft(file: File): Promise<Draft> {
  const title = file.name.replace(/\.(txt|md|markdown|mdown|mkd|docx|html?)$/i, "");
  const format =
    /\.docx$/i.test(file.name) || file.type.endsWith("wordprocessingml.document")
      ? "docx"
      : /\.html?$/i.test(file.name) || file.type === "text/html"
        ? "html"
        : /\.(md|markdown|mdown|mkd)$/i.test(file.name) || file.type === "text/markdown"
          ? "md"
          : "txt";
  if (format === "docx") {
    if (file.size > 20 * 1024 * 1024) throw new Error("Choose a DOCX under 20 MB.");
    const { readWord } = await import("./word-import.ts");
    try {
      const { html, settings } = await readWord(await file.arrayBuffer());
      return makeDraft({
        title,
        body: parseHTML(html),
        settings,
        note: "Imported text and basic styles. Images and complex layouts are omitted.",
      });
    } catch {
      throw new Error("Couldn’t read this DOCX. Choose an unlocked Word document.");
    }
  }
  if (file.size > 2 * 1024 * 1024) throw new Error("Choose a text file under 2 MB.");
  const original = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
  if (original.includes("\0")) throw new Error("Choose a UTF-8 text file.");
  const settings = { ...defaults, format, endings: original.includes("\r\n") ? "CRLF" : "LF" } as const;
  try {
    const body =
      format === "html"
        ? parseHTML(original)
        : format === "md" && original.trim()
          ? parseMarkdown(original)
          : textDocument(original);
    return makeDraft({ title, body, settings, original });
  } catch {
    return makeDraft({
      title,
      body: textDocument(original),
      original,
      settings: { ...settings, format: "txt" },
      note: "Couldn’t parse the whole file. Kept the original text.",
    });
  }
}

export function htmlFragment(doc: Node) {
  return getHTMLFromFragment(doc.content, doc.type.schema);
}

export function serialize(doc: Node, draft: Draft) {
  const { settings, title } = draft;
  if (settings.format === "txt") return withEndings(plainText(doc), settings);
  if (settings.format === "md") return withEndings(markdown(doc.toJSON()), settings);
  const html = htmlFragment(doc);
  if (settings.format !== "html" || !settings.standalone) return html;
  const escaped = (title.trim() || "Untitled")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
  return `<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escaped}</title>
<style>
body{max-width:72ch;margin:3em auto;padding:0 1em;font:17px/1.6 system-ui;overflow-wrap:anywhere}
pre,p{white-space:pre-wrap}blockquote{border-left:3px solid #aaa;padding-left:1em}
ul[data-type=taskList]{list-style:none}li[data-checked]>div,li[data-checked]>div>p{display:inline}
</style>
</head>
<body>
${html}
</body>
</html>`;
}
