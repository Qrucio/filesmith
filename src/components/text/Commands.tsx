import { useLayoutEffect, useRef } from "react";
import type { Block } from "./blocks";

export type Options = { items: Block[]; selected: number; choose: (item: Block) => void };

export function Commands({ items, selected, choose }: Options) {
  const menu = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    menu.current?.children[selected]?.scrollIntoView({ block: "nearest" });
  }, [selected]);
  if (!items.length) return null;
  return (
    <div ref={menu} className="writing-menu commands" role="listbox" aria-label="Insert block">
      {items.map((item, index) => (
        <button
          key={item.name}
          role="option"
          aria-selected={selected === index}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => choose(item)}
        >
          <item.icon />
          <span>{item.name}</span>
          {item.hint && <span className="command-hint">{item.hint}</span>}
        </button>
      ))}
    </div>
  );
}
