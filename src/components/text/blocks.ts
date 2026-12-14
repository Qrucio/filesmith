import { Extension, ReactRenderer, type ChainedCommands, type Editor } from "@tiptap/react";
import { Suggestion, type SuggestionProps } from "@tiptap/suggestion";
import {
  CodeXml,
  Heading1,
  Heading2,
  Heading3,
  List,
  ListChecks,
  ListOrdered,
  Minus,
  Pilcrow,
  Quote,
  type LucideIcon,
} from "lucide-react";
import { Commands, type Options } from "./Commands";

export interface Block {
  name: string;
  icon: LucideIcon;
  run: (chain: ChainedCommands) => ChainedCommands;
  active?: (editor: Editor) => boolean;
}

export const blocks: Block[] = [
  { name: "Normal text", icon: Pilcrow, run: (c) => c.clearNodes() },
  ...([1, 2, 3] as const).map((level) => ({
    name: "Heading " + level,
    icon: [Heading1, Heading2, Heading3][level - 1],
    run: (c: ChainedCommands) => c.setHeading({ level }),
    active: (e: Editor) => e.isActive("heading", { level }),
  })),
  {
    name: "Bullet list",
    icon: List,
    run: (c) => c.toggleBulletList(),
    active: (e) => e.isActive("bulletList"),
  },
  {
    name: "Numbered list",
    icon: ListOrdered,
    run: (c) => c.toggleOrderedList(),
    active: (e) => e.isActive("orderedList"),
  },
  {
    name: "Checklist",
    icon: ListChecks,
    run: (c) => c.toggleTaskList(),
    active: (e) => e.isActive("taskList"),
  },
  { name: "Quote", icon: Quote, run: (c) => c.toggleBlockquote(), active: (e) => e.isActive("blockquote") },
  {
    name: "Code block",
    icon: CodeXml,
    run: (c) => c.toggleCodeBlock(),
    active: (e) => e.isActive("codeBlock"),
  },
  { name: "Divider", icon: Minus, run: (c) => c.setHorizontalRule() },
];

export const SlashCommands = Extension.create({
  name: "slashCommands",
  priority: 1100,
  addProseMirrorPlugins() {
    return [
      Suggestion<Block, Block>({
        editor: this.editor,
        char: "/",
        startOfLine: true,
        allow: ({ editor }) => !editor.isActive("codeBlock"),
        items: ({ query }) => blocks.filter((item) => item.name.toLowerCase().includes(query.toLowerCase())),
        command: ({ editor, range, props }) => props.run(editor.chain().focus().deleteRange(range)).run(),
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
