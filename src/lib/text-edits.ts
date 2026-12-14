import type { Editor } from "@tiptap/core";
import { Fragment, Slice, type Mark, type Node } from "@tiptap/pm/model";
import { closeHistory } from "@tiptap/pm/history";
import { Selection, type EditorState, type Transaction } from "@tiptap/pm/state";
import { plainText, textDocument } from "./text.ts";
import { parsePaste } from "./text-engine.ts";

export type Cleanup = "strip" | "unwrap" | "spaces" | "quotes";

export function cleaned(doc: Node, action: Cleanup): Node {
  const schema = doc.type.schema;
  if (action === "strip") {
    // Preserve the distinction between pasted line wraps and authored paragraphs.
    const paragraphs: Node[] = [];
    doc.forEach((block) => {
      const lines = plainText(block).split("\n");
      lines.forEach((line, i) => {
        const continuation =
          i === 0 ? !!block.attrs.continuation : block.isTextblock && !!lines[i - 1].trim() && !!line.trim();
        paragraphs.push(schema.nodes.paragraph.create({ continuation }, line ? schema.text(line) : null));
      });
    });
    return doc.copy(Fragment.from(paragraphs));
  }
  function visit(node: Node): Node {
    if (node.type.spec.code || node.marks.some((m) => m.type.spec.code)) return node;
    if (node.isText) {
      let value = node.text!;
      if (action === "quotes") value = value.replace(/[“”„‟]/g, '"').replace(/[‘’‚‛]/g, "'");
      if (action === "spaces") value = value.replace(/[\t \u00a0]+/g, " ");
      return schema.text(value, node.marks);
    }
    if (node.isLeaf) return node;
    const children: Node[] = [];
    node.forEach((original, _, i) => {
      let child = visit(original);
      const prev = children.at(-1);
      if (
        action === "spaces" &&
        prev?.text?.endsWith(" ") &&
        child.text?.startsWith(" ") &&
        !child.marks.some((m) => m.type.spec.code)
      ) {
        if (child.text.length === 1) return;
        child = child.cut(1);
      }
      if (action === "unwrap" && prev) {
        if (
          child.type.name === "hardBreak" &&
          node.maybeChild(i - 1)?.isText &&
          node.maybeChild(i + 1)?.isText
        ) {
          if (/\s$/.test(prev.textContent) || /^\s/.test(node.child(i + 1).textContent)) return;
          child = schema.text(
            " ",
            prev.marks.filter((mark) => mark.isInSet(node.child(i + 1).marks)),
          );
        }
        if (
          child.attrs.continuation &&
          prev.type.name === "paragraph" &&
          prev.textContent.trim() &&
          child.textContent.trim()
        ) {
          const gap =
            /\s$/.test(prev.textContent) || /^\s/.test(child.textContent)
              ? Fragment.empty
              : Fragment.from(schema.text(" "));
          children[children.length - 1] = prev.copy(prev.content.append(gap).append(child.content));
          return;
        }
      }
      // Markdown soft breaks may sit in their own text node between different marks.
      if (
        action === "unwrap" &&
        child.isText &&
        child.text!.includes("\n") &&
        !child.marks.some((m) => m.type.spec.code)
      ) {
        const before = node.maybeChild(i - 1)?.text?.at(-1);
        const after = node.maybeChild(i + 1)?.text?.[0];
        const value = child.text!.replace(/\n/g, (_, index, text) => {
          const left = text[index - 1] ?? before;
          const right = text[index + 1] ?? after;
          if (!left || !right || left === "\n" || right === "\n") return "\n";
          return /\s/.test(left + right) ? "" : " ";
        });
        if (!value) return;
        child = schema.text(value, child.marks);
      }
      children.push(child);
    });
    return node.copy(Fragment.from(children));
  }
  return visit(doc);
}

// Isolate each transform from both the preceding and the next typing group.
function commit(editor: Editor, tr: Transaction) {
  editor.view.dispatch(closeHistory(tr).setMeta("preventAutolink", true));
  editor.view.dispatch(closeHistory(editor.state.tr));
}

export function replaceDocument(editor: Editor, doc: Node, at = editor.state.selection.from) {
  const { state } = editor;
  if (doc.eq(state.doc)) return false;
  const tr = state.tr.replaceWith(0, state.doc.content.size, doc.content);
  tr.setSelection(Selection.near(tr.doc.resolve(Math.min(at, tr.doc.content.size))));
  commit(editor, tr);
  return true;
}

function inherit(node: Node, marks: readonly Mark[]): Node {
  if (node.type.spec.code || !marks.length) return node;
  if (node.isText) {
    let next = node.marks;
    for (const mark of marks) if (!mark.type.isInSet(next)) next = mark.addToSet(next);
    return node.mark(next);
  }
  return node.copy(Fragment.from(node.content.content.map((child) => inherit(child, marks))));
}

function insertion(state: EditorState, input: Node) {
  const { selection, schema, tr } = state;
  const { $from, $to } = selection;
  const marks =
    state.storedMarks ?? (selection.empty ? $from.marks() : ($from.marksAcross($to) ?? $from.marks()));
  const doc = inherit(input, marks);
  // Keep block semantics at the start of a document. Inline pastes adopt the surrounding paragraph.
  const paragraph = schema.nodes.paragraph;
  const single = doc.childCount === 1 && doc.firstChild?.type === paragraph;
  if (single && $from.parent.isTextblock && $to.parent.isTextblock && !doc.firstChild?.attrs.textAlign) {
    tr.replaceSelection(new Slice(doc.firstChild!.content, 0, 0));
  } else if (
    $from.sameParent($to) &&
    $from.parent.type === paragraph &&
    $from.parentOffset === 0 &&
    $to.parentOffset === $from.parent.content.size
  ) {
    tr.replaceWith($from.before(), $to.after(), doc.content);
    tr.setSelection(Selection.near(tr.doc.resolve($from.before() + doc.content.size), -1));
  } else {
    // Merge the outer paragraphs with the text on either side of the caret.
    const start = $from.parent.isTextblock && doc.firstChild?.type === paragraph ? 1 : 0;
    const end = $to.parent.isTextblock && doc.lastChild?.type === paragraph ? 1 : 0;
    tr.replaceSelection(new Slice(doc.content, start, end));
  }
  return tr.scrollIntoView();
}

export interface RevertPaste {
  doc: Node;
  at: number;
}

export function pasteInto(editor: Editor, value: string, html: string, literal: boolean) {
  const { state } = editor;
  if (state.selection.$from.parent.type.spec.code) {
    commit(editor, state.tr.insertText(value.replace(/\r\n?/g, "\n")).scrollIntoView());
    return;
  }
  const parsed = literal ? { body: textDocument(value) } : parsePaste(value, html);
  const tr = insertion(state, state.schema.nodeFromJSON(parsed.body));
  commit(editor, tr);
  if ("detected" in parsed && parsed.detected) {
    const plain = insertion(state, state.schema.nodeFromJSON(textDocument(value)));
    return { doc: plain.doc, at: plain.selection.from };
  }
}

export function selectionText(state: EditorState) {
  const {
    doc,
    selection: { from, to },
  } = state;
  if (from <= Selection.atStart(doc).from && to >= Selection.atEnd(doc).to) return plainText(doc);
  return doc.textBetween(from, to, "\n", "\n");
}
