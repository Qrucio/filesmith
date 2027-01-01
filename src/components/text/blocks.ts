import { Extension, ReactRenderer, type ChainedCommands, type Editor } from "@tiptap/react";
import { Suggestion, type SuggestionProps } from "@tiptap/suggestion";
import {
  CodeXml,
  Heading1,
  Heading2,
  Heading3,
  Link2,
  List,
  ListChecks,
  ListOrdered,
  Minus,
  Pilcrow,
  Quote,
  type LucideIcon,
} from "lucide-react";
import { Commands, type Options } from "./Commands";

export interface SlashOptions {
  onLink?: () => void;
}

export interface Block {
  name: string;
  icon: LucideIcon;
  keywords: string[];
  hint?: string;
  run: (chain: ChainedCommands) => ChainedCommands;
  onSelect?: (options: SlashOptions) => void;
  active?: (editor: Editor) => boolean;
}

export const blocks: Block[] = [
  {
    name: "Normal text",
    icon: Pilcrow,
    keywords: ["text", "paragraph", "plain", "p", "normal"],
    run: (c) => c.clearNodes(),
  },
  ...([1, 2, 3] as const).map((level) => ({
    name: "Heading " + level,
    icon: [Heading1, Heading2, Heading3][level - 1],
    keywords: ["h" + level, "heading", "header", ...(level === 1 ? ["title"] : level === 2 ? ["subtitle"] : [])],
    hint: "#".repeat(level),
    run: (c: ChainedCommands) => c.setHeading({ level }),
    active: (e: Editor) => e.isActive("heading", { level }),
  })),
  {
    name: "Bullet list",
    icon: List,
    keywords: ["bullet", "list", "ul", "dash"],
    hint: "-",
    run: (c) => c.toggleBulletList(),
    active: (e) => e.isActive("bulletList"),
  },
  {
    name: "Numbered list",
    icon: ListOrdered,
    keywords: ["numbered", "ordered", "list", "ol", "number"],
    hint: "1.",
    run: (c) => c.toggleOrderedList(),
    active: (e) => e.isActive("orderedList"),
  },
  {
    name: "Checklist",
    icon: ListChecks,
    keywords: ["task", "todo", "checkbox", "check", "list"],
    hint: "[]",
    run: (c) => c.toggleTaskList(),
    active: (e) => e.isActive("taskList"),
  },
  {
    name: "Quote",
    icon: Quote,
    keywords: ["quote", "blockquote", "callout"],
    hint: ">",
    run: (c) => c.toggleBlockquote(),
    active: (e) => e.isActive("blockquote"),
  },
  {
    name: "Code block",
    icon: CodeXml,
    keywords: ["code", "codeblock", "fence", "snippet", "pre"],
    hint: "```",
    run: (c) => c.toggleCodeBlock(),
    active: (e) => e.isActive("codeBlock"),
  },
  {
    name: "Divider",
    icon: Minus,
    keywords: ["divider", "hr", "rule", "line", "separator"],
    hint: "---",
    run: (c) => c.setHorizontalRule(),
  },
  {
    name: "Link",
    icon: Link2,
    keywords: ["link", "url", "href"],
    hint: "[]()",
    run: (c) => c,
    onSelect: (options) => options.onLink?.(),
    active: (e) => e.isActive("link"),
  },
];

function filterBlocks(query: string): Block[] {
  const q = query.trim().toLowerCase();
  if (!q) return blocks;
  const prefix: Block[] = [];
  const sub: Block[] = [];
  for (const item of blocks) {
    const name = item.name.toLowerCase();
    if (name.startsWith(q) || item.keywords.some((kw) => kw.startsWith(q))) prefix.push(item);
    else if (name.includes(q) || item.keywords.some((kw) => kw.includes(q))) sub.push(item);
  }
  return [...prefix, ...sub];
}

export const SlashCommands = Extension.create<SlashOptions>({
  name: "slashCommands",
  priority: 1100,
  addOptions: () => ({}),
  addProseMirrorPlugins() {
    const slashOptions = this.options;
    return [
      Suggestion<Block, Block>({
        editor: this.editor,
        char: "/",
        startOfLine: true,
        allow: ({ editor }) => !editor.isActive("codeBlock"),
        items: ({ query }) => filterBlocks(query),
        command: ({ editor, range, props }) => {
          props.run(editor.chain().focus().deleteRange(range)).run();
          props.onSelect?.(slashOptions);
        },
        render: () => {
          let popup: ReactRenderer<unknown, Options>;
          let unmount: () => void;
          let options: Options;
          const update = ({ items, command }: SuggestionProps<Block, Block>) => {
            options = { items, selected: 0, choose: command };
            popup.updateProps(options);
          };
          return {
            onStart(props) {
              popup = new ReactRenderer(Commands, {
                editor: props.editor,
                props: { items: [], selected: 0, choose: props.command },
              });
              update(props);
              unmount = props.mount(popup.element);
            },
            onUpdate: update,
            onKeyDown({ event }) {
              const { items, selected, choose } = options;
              if (!items.length || event.isComposing) return false;
              if (event.key === "Enter") {
                choose(items[selected]);
                return true;
              }
              if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return false;
              const step = event.key === "ArrowDown" ? 1 : -1;
              options.selected = (selected + step + items.length) % items.length;
              popup.updateProps({ selected: options.selected });
              return true;
            },
            onExit() {
              unmount();
              popup.destroy();
            },
          };
        },
      }),
    ];
  },
});
