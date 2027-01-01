import type { JSONContent } from "@tiptap/core";
import type { Content, ContentText, Decoration } from "pdfmake/interfaces";
import type { Draft } from "./text";
import { blockSize, pageMargin, paper, points } from "./text-layout";

type Job = Pick<Draft, "settings" | "body" | "title">;
interface Run {
  text: string;
  size?: number;
  bold?: boolean;
  italic?: boolean;
  underline?: boolean;
  strike?: boolean;
  highlight?: boolean;
  code?: boolean;
  link?: string;
}
interface Line {
  runs: Run[];
  level: number;
  size: number;
  indent: number;
  align: "left" | "right" | "center" | "justify";
}

// A shared logical layout keeps page size, hierarchy, and list numbering consistent.
function layout({ body, settings }: Job) {
  const lines: Line[] = [];
  function visit(node: JSONContent, indent = 0, prefix = "", quote = false) {
    const children = node.content ?? [];
    if (["paragraph", "heading", "codeBlock", "horizontalRule"].includes(node.type!)) {
      const level = node.attrs?.level ?? 0;
      const size = blockSize(settings.size, level);
      const runs: Run[] = [];
      if (prefix) runs.push({ text: prefix });
      if (node.type === "horizontalRule") runs.push({ text: "——————————" });
      for (const item of children) {
        const marks = item.marks ?? [];
        const has = (type: string) => marks.some((m) => m.type === type);
        const href = marks.find((m) => m.type === "link")?.attrs?.href;
        const link = /^(https?:\/\/|mailto:|tel:)/i.test(href) ? href : undefined;
        runs.push({
          text: item.type === "hardBreak" ? "\n" : (item.text ?? ""),
          size: points(marks.find((m) => m.type === "textStyle")?.attrs?.fontSize),
          bold: !!level || has("bold"),
          italic: quote || has("italic"),
          underline: has("underline") || !!link,
          strike: has("strike"),
          highlight: has("highlight"),
          code: node.type === "codeBlock" || has("code"),
          link,
        });
      }
      lines.push({ runs, level, size, indent, align: node.attrs?.textAlign ?? "left" });
      return;
    }
    children.forEach((child, i) => {
      if (node.type === "bulletList") visit(child, indent + 1, "• ", quote);
      else if (node.type === "orderedList")
        visit(child, indent + 1, (node.attrs?.start ?? 1) + i + ". ", quote);
      else if (node.type === "taskList")
        visit(child, indent + 1, child.attrs?.checked ? "[x] " : "[ ] ", quote);
      else if (node.type === "blockquote") visit(child, indent + 1, "", true);
      else visit(child, indent, i ? "" : prefix, quote);
    });
  }
  visit(body);
  return lines;
}

async function word(job: Job, lines: Line[]) {
  const { Document, Paragraph, TextRun, Tab, Packer, ExternalHyperlink, HeadingLevel } = await import("docx");
  const headings = [
    undefined,
    HeadingLevel.HEADING_1,
    HeadingLevel.HEADING_2,
    HeadingLevel.HEADING_3,
    HeadingLevel.HEADING_4,
    HeadingLevel.HEADING_5,
    HeadingLevel.HEADING_6,
  ];
  const children = lines.map(
    (line) =>
      new Paragraph({
        heading: headings[line.level],
        alignment: line.align === "justify" ? "both" : line.align,
        indent: { left: line.indent * 320 },
        spacing: { before: line.level ? 180 : 0, after: 100, line: 300 },
        children: line.runs.flatMap((run) =>
          run.text
            .split(/(\n|\t)/)
            .filter(Boolean)
            .map((text) => {
              const item = new TextRun({
                text: text === "\n" || text === "\t" ? undefined : text,
                children: text === "\t" ? [new Tab()] : undefined,
                break: text === "\n" ? 1 : undefined,
                size: (run.size ?? line.size) * 2,
                bold: run.bold,
                italics: run.italic,
                strike: run.strike,
                underline: run.underline ? {} : undefined,
                highlight: run.highlight ? "yellow" : undefined,
                font: run.code ? "Consolas" : "Calibri",
                color: run.link ? "1557A2" : "1C1C1E",
              });
              return run.link ? new ExternalHyperlink({ link: run.link, children: [item] }) : item;
            }),
        ),
      }),
  );
  const { width, height } = paper[job.settings.page];
  const inset = pageMargin(job.settings) * 1440;
  const margin = { top: inset, bottom: inset, left: inset, right: inset };
  return Packer.toBlob(
    new Document({
      title: job.title,
      creator: "Filesmith",
      styles: { default: { document: { run: { font: "Calibri", size: job.settings.size * 2 } } } },
      sections: [{ properties: { page: { size: { width, height }, margin } }, children }],
    }),
  );
}

async function pdf(job: Job, lines: Line[]) {
  const [{ default: make }, { default: fonts }] = await Promise.all([
    import("pdfmake/build/pdfmake"),
    import("pdfmake/build/vfs_fonts"),
  ]);
  make.addVirtualFileSystem(fonts);
  make.setUrlAccessPolicy(() => false);
  const content: Content[] = lines.map((line) => ({
    text: line.runs.length
      ? line.runs.map((r): ContentText => {
          const decoration: Decoration[] = [];
          if (r.underline) decoration.push("underline");
          if (r.strike) decoration.push("lineThrough");
          return {
            text: r.text.replaceAll("\t", "    "),
            fontSize: r.size ?? line.size,
            bold: r.bold,
            italics: r.italic,
            decoration,
            link: r.link,
            color: r.link ? "#1557a2" : "#1c1c1e",
            background: r.highlight ? "#fff098" : r.code ? "#eeeff0" : undefined,
            preserveLeadingSpaces: r.code || undefined,
          };
        })
      : " ",
    alignment: line.align,
    fontSize: line.size,
    preserveLeadingSpaces: line.runs.some((r) => r.code) || undefined,
    margin: [line.indent * 16, line.level ? 9 : 0, 0, 5],
  }));
  return make
    .createPdf({
      content,
      info: { title: job.title },
      pageSize: job.settings.page === "A4" ? "A4" : "LETTER",
      pageMargins: pageMargin(job.settings) * 72,
      defaultStyle: { lineHeight: 1.3, fontSize: job.settings.size },
    })
    .getBlob();
}

self.onmessage = async ({ data }: MessageEvent<Job>) => {
  try {
    const lines = layout(data);
    const result = await (data.settings.format === "pdf" ? pdf(data, lines) : word(data, lines));
    self.postMessage({ result });
  } catch (error) {
    self.postMessage({ error: error instanceof Error ? error.message : "Couldn’t create the document." });
  }
};
