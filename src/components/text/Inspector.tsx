import { useRef } from "react";
import * as Menu from "@radix-ui/react-dropdown-menu";
import {
  AlignLeft,
  ArrowRightToLine,
  Check,
  Clipboard,
  ClipboardCopy,
  CodeXml,
  Copy,
  Download,
  Eraser,
  FilePlus2,
  FileText,
  FolderOpen,
  Info,
  LoaderCircle,
  Printer,
  Quote,
  RotateCcw,
  Space,
  Trash2,
} from "lucide-react";
import type { Node } from "@tiptap/pm/model";
import { bytes } from "../../lib/format";
import { binary, defaults, filename, formats, type Draft, type TextSettings } from "../../lib/text";
import type { Cleanup } from "../../lib/text-edits";
import type { TextDrafts } from "../../state/useTextDrafts";
import { Filename } from "../Instrument";
import { Dropdown } from "./Toolbar";
import type { usePaperTone } from "./useWordView";
import { margins, bodySizes, paper } from "../../lib/text-layout";
import type { Output } from "./useOutput";

export type CopyMode = "output" | "plain" | "formatted" | "md" | "html" | "original" | "source";
interface Props {
  text: TextDrafts;
  doc: Node;
  output: Output;
  paperTone: ReturnType<typeof usePaperTone>;
  onSave: () => void;
  onCopy: (mode: CopyMode) => void;
  onCleanup: (action: Cleanup) => void;
}

const cleanup = [
  ["strip", "Strip formatting", Eraser, "Remove styles and convert lists to text"],
  ["unwrap", "Unwrap lines", ArrowRightToLine, "Join single line breaks and keep paragraphs"],
  ["spaces", "Collapse spaces", Space, "Replace repeated spaces, tabs and nonbreaking spaces with a space"],
  ["quotes", "Normalize quotes", Quote, "Convert curly quotation marks to straight quotes"],
] as const;

function note(draft: Draft, doc: Node) {
  const format = draft.settings.format;
  if (format === "txt") return "Plain text omits styles and link targets. List markers stay.";
  if (format === "md") {
    let extra = false;
    doc.descendants((node) => {
      if (node.marks.some((m) => ["underline", "highlight"].includes(m.type.name))) extra = true;
    });
    return extra
      ? "Sizes and alignment are omitted. Underlines and highlights depend on the reader."
      : "Markdown omits font sizes and alignment.";
  }
  if (format === "pdf" && /[^\s\u0020-\u052f\u2000-\u206f\u20ac]/u.test(doc.textContent))
    return "Some characters may be missing from the PDF font. Check the file before sharing.";
  if (format === "docx") return "Page breaks may vary in Word. List markers are fixed.";
  if (binary(format)) return "Lists and checkboxes export as static markers.";
  return draft.settings.standalone
    ? "Complete HTML page with embedded styles."
    : "HTML fragment without a page wrapper.";
}

function Drafts({ text }: Pick<Props, "text">) {
  return (
    <Dropdown
      label="Text editor drafts"
      className="quiet drafts"
      trigger={
        <>
          <FolderOpen /> Drafts
        </>
      }
    >
      <Menu.Item onSelect={() => text.create()}>
        <FilePlus2 />
        New document
      </Menu.Item>
      <Menu.Item onSelect={text.duplicate}>
        <Copy />
        Duplicate draft
      </Menu.Item>
      <Menu.Separator />
      <Menu.Label>In this tab</Menu.Label>
      {text.drafts.map((d, i) => (
        <Menu.Item key={d.id} onSelect={() => text.select(d)}>
          <FileText />
          <span className="truncate">{filename(d)}</span>
          {!i && <Check className="chosen" />}
        </Menu.Item>
      ))}
    </Dropdown>
  );
}

export function Inspector({ paperTone, text, doc, output, onSave, onCopy, onCleanup }: Props) {
  const draft = text.drafts[0];
  const { id, settings } = draft;
  const { format } = settings;
  const name = filename(draft);
  const confirm = useRef<HTMLDialogElement>(null);
  const change = (patch: Partial<TextSettings>) => text.update(id, { settings: { ...settings, ...patch } });
  const ready = !!output.blob && !output.error;
  return (
    <aside className="inspector document-inspector">
      <div className="inspector-body">
        <div className="controls">
          <div className="line controls-heading">
            <h2>Output settings</h2>
            <div className="line">
              <Drafts text={text} />
              <button
                className="icon"
                aria-label="Reset settings"
                title="Reset settings"
                disabled={Object.entries(defaults).every(
                  ([key, value]) => settings[key as keyof TextSettings] === value,
                )}
                onClick={() => change(defaults)}
              >
                <RotateCcw size={15} />
              </button>
            </div>
          </div>
          <div className="control">
            <div className="line">Format</div>
            <div className="options formats" role="group" aria-label="Output format">
              {formats.map((f) => (
                <button key={f} aria-pressed={format === f} onClick={() => change({ format: f })}>
                  {f.toUpperCase()}
                </button>
              ))}
            </div>
          </div>
          {format === "html" ? (
            <button
              className="line compress-toggle"
              aria-pressed={settings.standalone}
              onClick={() => change({ standalone: !settings.standalone })}
            >
              Standalone HTML <span className="switch-track" />
            </button>
          ) : binary(format) ? (
            <>
              <div className="line">
                Page size
                <div className="options" role="group" aria-label="Page size">
                  {(["A4", "Letter"] as const).map((page) => (
                    <button
                      key={page}
                      title={paper[page].label}
                      aria-pressed={settings.page === page}
                      onClick={() => change({ page })}
                    >
                      {page}
                    </button>
                  ))}
                </div>
              </div>
              <div className="line">
                {format === "docx" ? "Base size" : "Text size"}
                <div className="options" role="group" aria-label="Text size">
                  {bodySizes.map((size) => (
                    <button key={size} aria-pressed={size === settings.size} onClick={() => change({ size })}>
                      {size} pt
                    </button>
                  ))}
                </div>
              </div>
              {format === "docx" && (
                <>
                  <div className="line">
                    Margins
                    <div className="options" role="group" aria-label="Page margins">
                      {margins.map((margin) => (
                        <button
                          key={margin}
                          aria-pressed={settings.margin === margin}
                          onClick={() => change({ margin })}
                        >
                          {margin}″
                        </button>
                      ))}
                    </div>
                  </div>
                  <div className="line">
                    Page preview
                    <div className="options" role="group" aria-label="Page preview">
                      {(["white", "dark"] as const).map((value) => (
                        <button
                          key={value}
                          title="Preview only"
                          aria-pressed={paperTone.tone === value}
                          onClick={() => paperTone.change(value)}
                        >
                          <span className={"paper-swatch " + value} />
                          {value === "white" ? "White" : "Dark"}
                        </button>
                      ))}
                    </div>
                  </div>
                </>
              )}
            </>
          ) : (
            <div className="line">
              Line endings
              <div className="options" role="group" aria-label="Line endings">
                {(["LF", "CRLF"] as const).map((endings) => (
                  <button
                    key={endings}
                    title={endings === "LF" ? "Unix and macOS" : "Windows"}
                    aria-pressed={endings === settings.endings}
                    onClick={() => change({ endings })}
                  >
                    {endings}
                  </button>
                ))}
              </div>
            </div>
          )}
          <section className="detail text-cleanup">
            <h2>Clean up</h2>
            {cleanup.map(([action, label, Icon, help]) => (
              <button
                key={action}
                title={help}
                disabled={
                  doc.childCount === 1 &&
                  doc.firstChild?.type.name === "paragraph" &&
                  !doc.firstChild.content.size
                }
                onClick={() => onCleanup(action)}
              >
                <Icon />
                {label}
              </button>
            ))}
          </section>
        </div>
      </div>
      <div className="result">
        <div className="line">
          <div className="sizes">
            {ready ? (
              <strong title={output.blob!.size.toLocaleString() + " bytes"}>
                {bytes(output.blob!.size)}
              </strong>
            ) : output.error ? (
              <span className="bad">Export unavailable</span>
            ) : (
              <>
                <LoaderCircle className="spin" />
                Updating…
              </>
            )}
          </div>
          <span className="result-state">Output size</span>
        </div>
        {output.error ? (
          <p className="bad" role="alert">
            {output.error}
          </p>
        ) : (
          <p className="output-note">
            <Info size={14} />
            {note(draft, doc)}
          </p>
        )}
      </div>
      <div className="actions">
        <div className="line output-name">
          <Filename name={name} onRename={(title) => text.update(id, { title })} />
          <button
            className="quiet print-document"
            title={`Print document · ${settings.page}, ${settings.size} pt`}
            onClick={() => window.print()}
          >
            <Printer />
            Print
          </button>
          <button
            className="icon"
            title="Delete draft"
            aria-label="Delete draft"
            onClick={() => confirm.current?.showModal()}
          >
            <Trash2 />
          </button>
        </div>
        <div className="action-row">
          <button className="primary" onClick={onSave} disabled={!ready}>
            <Download />
            Download
          </button>
          <div className="copy-options">
            <button
              className="secondary"
              disabled={!ready}
              title={
                binary(format)
                  ? "Copy formatted text and file data where supported"
                  : "Copy " + format.toUpperCase() + " source"
              }
              onClick={() => onCopy("output")}
            >
              <Copy />
              Copy
            </button>
            <Dropdown label="Copy options" className="secondary" trigger={null}>
              <Menu.Item onSelect={() => onCopy("formatted")}>
                <ClipboardCopy />
                Copy formatted text
              </Menu.Item>
              <Menu.Item onSelect={() => onCopy("plain")}>
                <AlignLeft />
                Copy without formatting
              </Menu.Item>
              {!binary(format) && (
                <Menu.Item onSelect={() => onCopy("source")}>
                  <CodeXml />
                  Copy raw source
                </Menu.Item>
              )}
              <Menu.Item onSelect={() => onCopy("md")}>
                <FileText />
                Copy Markdown
              </Menu.Item>
              <Menu.Item onSelect={() => onCopy("html")}>
                <CodeXml />
                Copy HTML
              </Menu.Item>
              {draft.original !== undefined && (
                <Menu.Item onSelect={() => onCopy("original")}>
                  <Clipboard />
                  Copy original text
                </Menu.Item>
              )}
            </Dropdown>
          </div>
        </div>
      </div>
      <dialog ref={confirm} className="writing-dialog" aria-labelledby="delete-title">
        <h2 id="delete-title">Delete this draft?</h2>
        <p>“{name}” will be removed from this tab. This can’t be undone.</p>
        <div className="line">
          <button className="secondary" onClick={() => confirm.current?.close()}>
            Cancel
          </button>
          <button className="primary" onClick={text.discard}>
            Delete draft
          </button>
        </div>
      </dialog>
    </aside>
  );
}
