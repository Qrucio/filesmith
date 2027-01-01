import { useEffect, useRef, useState, type ReactNode } from "react";
import * as Menu from "@radix-ui/react-dropdown-menu";
import { useEditorState, type Editor } from "@tiptap/react";
import {
  Ellipsis,
  AlignCenter,
  AlignJustify,
  AlignLeft,
  AlignRight,
  Bold,
  Check,
  ChevronDown,
  Code,
  Highlighter,
  Italic,
  Link2,
  List,
  ListChecks,
  ListOrdered,
  Redo2,
  Strikethrough,
  Underline,
  Undo2,
  Unlink,
  X,
} from "lucide-react";
import type { TextSettings } from "../../lib/text";
import { useSheetDrag } from "../../lib/sheetDrag";
import type { Mark, Node } from "@tiptap/pm/model";
import { points, blockSize, pointSizes } from "../../lib/text-layout";
import { blocks } from "./blocks";

export function Dropdown({
  label,
  trigger,
  children,
  className,
  hint,
}: {
  label: string;
  trigger: ReactNode;
  children: ReactNode;
  className?: string;
  hint?: string;
}) {
  return (
    <Menu.Root modal={false}>
      <Menu.Trigger
        aria-label={label}
        className={className}
        title={hint ?? label}
        data-lossy={hint ? true : undefined}
      >
        {trigger}
        <ChevronDown size={14} />
      </Menu.Trigger>
      <Menu.Portal>
        <Menu.Content
          className="writing-menu"
          align="start"
          sideOffset={6}
          collisionPadding={10}
          onCloseAutoFocus={(event) => {
            if (document.activeElement?.closest("[contenteditable], dialog")) event.preventDefault();
          }}
        >
          {children}
        </Menu.Content>
      </Menu.Portal>
    </Menu.Root>
  );
}

export function LinkDialog({ editor, close }: { editor: Editor; close: () => void }) {
  const ref = useRef<HTMLDialogElement>(null);
  const sheetDrag = useSheetDrag(ref);
  const [error, setError] = useState(false);
  const href = editor.getAttributes("link").href;
  useEffect(() => {
    ref.current?.showModal();
    ref.current?.querySelector("input")?.select();
  }, []);
  return (
    <dialog
      ref={ref}
      className="writing-dialog"
      aria-labelledby="link-heading"
      onClose={() => {
        close();
        editor.commands.focus();
      }}
      {...sheetDrag}
      onClick={(e) => {
        if (e.target === e.currentTarget) ref.current?.close();
      }}
    >
      <div className="sheet-handle" aria-hidden="true" />
      <form
        onSubmit={(event) => {
          event.preventDefault();
          const value = String(new FormData(event.currentTarget).get("url")).trim();
          const url = /^[\w+.-]+:/.test(value) ? value : "https://" + value;
          if (!/^(https?:\/\/|mailto:)/i.test(url) || !URL.canParse(url) || !value) {
            setError(true);
            return;
          }
          const chain = editor.chain().extendMarkRange("link");
          if (!href && editor.state.selection.empty) {
            chain.insertContent({
              type: "text",
              text: value,
              marks: [{ type: "link", attrs: { href: url } }],
            });
          } else {
            chain.setLink({ href: url }).setTextSelection(editor.state.selection.to);
          }
          chain.run();
          ref.current?.close();
        }}
      >
        <div className="line">
          <h2 id="link-heading">{href ? "Edit link" : "Insert link"}</h2>
          <button type="button" className="icon" aria-label="Close" onClick={() => ref.current?.close()}>
            <X />
          </button>
        </div>
        <input
          name="url"
          aria-label="Link address"
          placeholder="https://example.com"
          defaultValue={href}
          required
        />
        {error && <p role="alert">Enter a web address or mailto link.</p>}
        <div className="line">
          {href && (
            <button
              type="button"
              className="quiet"
              onClick={() => {
                editor.chain().extendMarkRange("link").unsetLink().run();
                ref.current?.close();
              }}
            >
              <Unlink /> Remove link
            </button>
          )}
          <button className="primary">Apply</button>
        </div>
      </form>
    </dialog>
  );
}

function selectionSize(editor: Editor, base: number) {
  const { doc, selection, storedMarks } = editor.state;
  const { from, to, $from } = selection;
  function size(marks: readonly Mark[], parent: Node) {
    const mark = marks.find((m) => m.type.name === "textStyle");
    return points(mark?.attrs.fontSize) ?? blockSize(base, parent.attrs.level);
  }
  if (selection.empty) return size(storedMarks ?? $from.marks(), $from.parent);
  let first: number | undefined;
  let mixed = false;
  doc.nodesBetween(from, to, (node, _pos, parent) => {
    if (mixed) return false;
    if (node.isText && parent) {
      const current = size(node.marks, parent);
      first ??= current;
      if (first !== current) mixed = true;
    }
  });
  return mixed ? null : (first ?? blockSize(base, $from.parent.attrs.level));
}

function FontSizeControl({ editor, base }: { editor: Editor; base: number }) {
  const cancel = useRef(false);
  const size = selectionSize(editor, base);
  const [value, setValue] = useState<string>();
  const disabled = editor.isActive("codeBlock") || editor.isActive("code");
  function apply(next: number | null) {
    const chain = editor.chain().focus();
    if (next === null) chain.unsetFontSize().run();
    else chain.setFontSize(next + "pt").run();
  }
  return (
    <div className="font-size-control">
      <input
        aria-label="Font size"
        title="Font size in points"
        disabled={disabled}
        inputMode="decimal"
        autoComplete="off"
        placeholder="Mixed"
        value={value ?? (size === null ? "" : String(size))}
        onChange={(event) => setValue(event.target.value)}
        onFocus={(event) => event.currentTarget.select()}
        onBlur={() => {
          setValue(undefined);
          if (cancel.current) {
            cancel.current = false;
            return;
          }
          const next = points(value?.trim().replace(/pt$/i, "") + "pt");
          if (next && next !== size) apply(next);
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            cancel.current = true;
            event.currentTarget.blur();
            editor.commands.focus();
          }
          if (event.key === "Enter") {
            event.preventDefault();
            event.currentTarget.blur();
            editor.commands.focus();
          }
        }}
      />
      <Dropdown label="Font size options" trigger={null} className="size-options">
        <Menu.Item disabled={disabled} onSelect={() => apply(null)}>
          Automatic
        </Menu.Item>
        <Menu.Separator />
        {pointSizes.map((n) => (
          <Menu.Item disabled={disabled} key={n} onSelect={() => apply(n)}>
            {n} pt{size === n && <Check className="chosen" />}
          </Menu.Item>
        ))}
      </Dropdown>
    </div>
  );
}

const alignments = [
  ["left", AlignLeft],
  ["center", AlignCenter],
  ["right", AlignRight],
  ["justify", AlignJustify],
] as const;

const modifier = /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl+";

export function Toolbar({
  editor,
  settings,
  onLink,
}: {
  editor: Editor;
  settings: TextSettings;
  onLink: () => void;
}) {
  const { format } = settings;
  const sized = format !== "md" && format !== "txt";
  const [expanded, setExpanded] = useState(false);
  useEditorState({ editor, selector: ({ transactionNumber }) => transactionNumber });
  const block = blocks.find((b) => b.active?.(editor)) ?? blocks[0];
  const [alignment, Alignment] =
    alignments.find(([textAlign]) => editor.isActive({ textAlign })) ?? alignments[0];
  const chain = () => editor.chain().focus();
  function tool(
    label: string,
    icon: ReactNode,
    action: () => void,
    mark?: string,
    shortcut?: string,
    disabled = false,
  ) {
    const loss =
      format === "txt" && mark && !["bulletList", "orderedList", "taskList"].includes(mark)
        ? "Omitted in TXT"
        : format === "md" && (mark === "highlight" || mark === "underline")
          ? "Requires a compatible Markdown reader"
          : "";
    return (
      <button
        data-lossy={loss ? true : undefined}
        aria-label={label}
        title={[shortcut ? label + " (" + modifier + shortcut + ")" : label, loss]
          .filter(Boolean)
          .join(" · ")}
        disabled={disabled}
        aria-pressed={mark ? editor.isActive(mark) : undefined}
        onMouseDown={(e) => e.preventDefault()}
        onClick={action}
      >
        {icon}
      </button>
    );
  }
  return (
    <div
      className={sized ? "writing-tools sized" : "writing-tools"}
      role="group"
      aria-label="Text formatting"
    >
      {tool("Undo", <Undo2 />, () => chain().undo().run(), undefined, "Z", !editor.can().undo())}
      {tool("Redo", <Redo2 />, () => chain().redo().run(), undefined, "Shift+Z", !editor.can().redo())}
      <span className="divider" />
      {sized && <FontSizeControl editor={editor} base={settings.size} />}
      <Dropdown
        label="Text style"
        hint={format === "txt" ? "Text style · TXT keeps only list markers" : undefined}
        trigger={
          <>
            <block.icon />
            <span>{block.name}</span>
          </>
        }
        className="text-style"
      >
        {blocks.map((item) => (
          <Menu.Item key={item.name} onSelect={() => item.run(chain()).run()}>
            <item.icon /> {item.name}
            {item === block && <Check className="chosen" />}
          </Menu.Item>
        ))}
      </Dropdown>
      <span className="divider" />
      {tool("Bold", <Bold />, () => chain().toggleBold().run(), "bold", "B")}
      {tool("Italic", <Italic />, () => chain().toggleItalic().run(), "italic", "I")}
      {tool("Underline", <Underline />, () => chain().toggleUnderline().run(), "underline", "U")}
      <button
        className="more-tools"
        aria-label="More formatting"
        title="More formatting"
        aria-expanded={expanded}
        aria-controls="extra-tools"
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => setExpanded(!expanded)}
      >
        <Ellipsis />
      </button>
      <div id="extra-tools" className={expanded ? "extra-tools expanded" : "extra-tools"}>
        {tool("Strikethrough", <Strikethrough />, () => chain().toggleStrike().run(), "strike")}
        {tool("Highlight", <Highlighter />, () => chain().toggleHighlight().run(), "highlight")}
        {tool("Inline code", <Code />, () => chain().toggleCode().run(), "code", "E")}
        {tool("Link", <Link2 />, onLink, "link", "K")}
        <span className="divider" />
        <Dropdown
          label="Text alignment"
          hint={
            format === "md" || format === "txt"
              ? "Alignment is omitted in " + format.toUpperCase()
              : undefined
          }
          trigger={<Alignment />}
        >
          {alignments.map(([name, Icon]) => (
            <Menu.Item key={name} onSelect={() => chain().setTextAlign(name).run()}>
              <Icon /> {name === "justify" ? "Justify" : "Align " + name}
              {name === alignment && <Check className="chosen" />}
            </Menu.Item>
          ))}
        </Dropdown>
        {tool("Bullet list", <List />, () => chain().toggleBulletList().run(), "bulletList")}
        {tool("Numbered list", <ListOrdered />, () => chain().toggleOrderedList().run(), "orderedList")}
        {tool("Checklist", <ListChecks />, () => chain().toggleTaskList().run(), "taskList")}
      </div>
    </div>
  );
}
