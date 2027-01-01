import type { JSONContent } from "@tiptap/core";
import type { Node } from "@tiptap/pm/model";
import { safeName } from "./export.ts";

export const formats = ["md", "txt", "docx", "pdf", "html"] as const;
export type TextFormat = (typeof formats)[number];
export interface TextSettings {
  format: TextFormat;
  endings: "LF" | "CRLF";
  standalone: boolean;
  page: "A4" | "Letter";
  size: number;
  margin: number;
}
export const defaults: TextSettings = {
  format: "md",
  endings: "LF",
  standalone: true,
  page: "A4",
  size: 11,
  margin: 0.75,
};

export interface Draft {
  id: string;
  title: string;
  body: JSONContent;
  settings: TextSettings;
  original?: string;
  detected?: boolean;
  note?: string;
}

export function filename(draft: Draft) {
  return safeName(draft.title.trim() || "Untitled", draft.settings.format);
}

export function makeDraft(fields: Partial<Draft> = {}): Draft {
  return {
    id: crypto.getRandomValues(new Uint32Array(4)).join("-"),
    title: "",
    body: textDocument(""),
    settings: defaults,
    ...fields,
  };
}

// Track single newlines from plain text separately from real paragraph boundaries.
export function textDocument(body: string): JSONContent {
  return {
    type: "doc",
    content: body.split(/\r\n?|\n/).map((line, i, lines) => ({
      type: "paragraph",
      attrs: { continuation: !!(line.trim() && lines[i - 1]?.trim()) },
      content: line ? [{ type: "text", text: line }] : [],
    })),
  };
}

export function isTextFile(file: File) {
  return (
    /\.(txt|md|markdown|mdown|mkd|docx|html?)$/i.test(file.name) ||
    [
      "text/plain",
      "text/markdown",
      "text/html",
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ].includes(file.type)
  );
}

export function looksLikeMarkdown(text: string) {
  return (
    /^(?: {0,3}(?:#{1,6}[ \t]+\S|(?:```|~~~)|>\s+\S|[-*+] \[[ xX]\] ))/m.test(text) ||
    /^ {0,3}(?:[-+*]|\d+[.)])[ \t][^\n]*\n {0,3}(?:[-+*]|\d+[.)])[ \t]+/m.test(text) ||
    /(?:\*[^*\s][^*\n]*\*|\*\*[^*\n]+\*\*|__[^_\n]+__|\[[^[\]\n]+\]\([^)\n]+\)|~~[^~\n]+~~|(?:^|\s)`[^`\n]+`)/.test(
      text,
    )
  );
}

export function plainText(node: Node): string {
  if (node.isText) return node.text!;
  if (node.isTextblock) return node.textBetween(0, node.content.size, "", "\n");
  if (node.type.name === "horizontalRule") return "---";
  const lines: string[] = [];
  node.forEach((child, _, index) => {
    const content = plainText(child);
    if (child.type.name === "taskItem" || child.type.name === "listItem") {
      const prefix =
        child.type.name === "taskItem"
          ? child.attrs.checked
            ? "[x] "
            : "[ ] "
          : node.type.name === "orderedList"
            ? node.attrs.start + index + ". "
            : "- ";
      lines.push(prefix + content.replaceAll("\n", "\n  "));
    } else {
      lines.push(content);
    }
  });
  return lines.join("\n");
}

export function withEndings(value: string, settings: TextSettings) {
  return value.replace(/\r\n?|\n/g, settings.endings === "LF" ? "\n" : "\r\n");
}

export function binary(format: TextFormat) {
  return format === "pdf" || format === "docx";
}
