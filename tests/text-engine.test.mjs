import test from "node:test";
import assert from "node:assert/strict";
import { getSchema } from "@tiptap/core";
import {
  documentExtensions,
  markdown,
  parseMarkdown,
  parsePaste,
  serialize,
} from "../src/lib/text-engine.ts";
import { cleaned } from "../src/lib/text-edits.ts";
import { defaults, looksLikeMarkdown, plainText, textDocument } from "../src/lib/text.ts";

const schema = getSchema(documentExtensions);
const doc = (source) => schema.nodeFromJSON(parseMarkdown(source));

test("Markdown preserves pasted line boundaries without multiplying blank lines", () => {
  for (const raw of ["One\n\nTwo", "One\nTwo", "\nOne\n\n\nTwo\n", "\n\n"]) {
    const node = schema.nodeFromJSON(textDocument(raw));
    assert.equal(markdown(node.toJSON()), raw);
    assert.equal(
      serialize(node, { settings: { ...defaults, endings: "CRLF" } }),
      raw.replaceAll("\n", "\r\n"),
    );
  }
});

test("Markdown keeps structural paragraph separators, hard breaks and fenced code intact", () => {
  const raw = "# Title\n\nFirst  \nline.\n\n**Second** paragraph.\n\n```\nA\n\n\n\nB\n```";
  assert.equal(markdown(parseMarkdown(raw)), raw);
});

test("headless Markdown conversion shares headings, marks, links and task state with the editor", () => {
  const source = "# Plan\n\nA ***new*** [guide](./guide.md)\n\n- [x] Start\n- [ ] Finish";
  const node = doc(source);
  assert.equal(markdown(node.toJSON()), source);
  assert.equal(plainText(node), "Plan\nA new guide\n[x] Start\n[ ] Finish");
  assert.equal(markdown(parseMarkdown("[text](javascript:alert(1))")), "text");
  assert.deepEqual(doc(markdown(node.toJSON())).toJSON(), node.toJSON());
});

test("ordinary text stays literal, including whitespace, HTML-looking text and the trailing line", () => {
  const raw = "  <b>literal</b>\r\n\r\n\t🌤️  世界\r\n";
  const parsed = parsePaste(raw);
  const node = schema.nodeFromJSON(parsed.body);
  assert.equal(parsed.format, "txt");
  assert.equal(serialize(node, { settings: { ...defaults, format: "txt", endings: "CRLF" } }), raw);
  assert.equal(looksLikeMarkdown("1. a single example"), false);
  assert.equal(looksLikeMarkdown("1. first\n2. second"), true);
  assert.equal(looksLikeMarkdown("[ ".repeat(50000)), false);
});

test("unsupported content falls back to literal text but code examples still parse", () => {
  const raw = "# Data\n\n|a|b|\n|---|---|\n|1|2|";
  const parsed = parsePaste(raw);
  assert.equal(parsed.format, "txt");
  assert.deepEqual(parsed.body, textDocument(raw));
  assert.throws(() => parseMarkdown("![file][id]\n\n[id]: image.jpg"));
  const code = "```md\n![file](image.jpg)\n```";
  assert.equal(markdown(parseMarkdown(code)), code);
});

test("strip then unwrap retains genuine paragraphs and list boundaries", () => {
  const original = doc("# Title\n\n**First**\nline  \ncontinued\n\nNext\n\n- One\n- Two");
  const unwrapped = cleaned(original, "unwrap");
  assert.equal(plainText(unwrapped), "Title\nFirst line continued\nNext\n- One\n- Two");
  assert.match(markdown(unwrapped.toJSON()), /\*\*First\*\* line continued/);
  const stripped = cleaned(cleaned(original, "strip"), "unwrap");
  assert.equal(plainText(stripped), plainText(unwrapped));
  assert.ok(stripped.content.content.every((node) => node.type.name === "paragraph"));
  assert.equal(cleaned(stripped, "unwrap").eq(stripped), true);
});

test("quote and spacing cleanup preserve code, adjacent marks and the original document", () => {
  const source = "“This”   **is**   ‘it’\n\n`“Keep”  this`\n\n```\n  “and”  this\n```";
  const original = doc(source);
  const clean = cleaned(cleaned(original, "quotes"), "spaces");
  assert.equal(plainText(clean), "\"This\" is 'it'\n“Keep”  this\n  “and”  this");
  assert.equal(markdown(original.toJSON()), source);
  assert.match(markdown(clean.toJSON()), /\*\*is\*\*/);
});
