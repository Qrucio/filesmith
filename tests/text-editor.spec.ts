import { expect, test, type Page } from "@playwright/test";
import { readFile } from "node:fs/promises";
import { unzipSync, strFromU8 } from "fflate";
import { getDocument } from "pdfjs-dist/legacy/build/pdf.mjs";

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const body = (page: Page) => page.getByRole("textbox", { name: "Document body" });
const source = (page: Page) => page.getByLabel("Raw source");

async function paste(page: Page, value: string, html?: string) {
  return page.evaluate(
    ({ text, html }) => {
      const data = new DataTransfer();
      data.setData("text/plain", text);
      if (html) data.setData("text/html", html);
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "clipboardData", { value: data });
      return !document.activeElement!.dispatchEvent(event);
    },
    { text: value, html },
  );
}

async function save(page: Page) {
  await expect(button(page, "Download")).toBeEnabled();
  const [file] = await Promise.all([page.waitForEvent("download"), button(page, "Download").click()]);
  const data = await readFile(await file.path());
  await expect(page.locator(".sizes strong")).toHaveAttribute(
    "title",
    data.length.toLocaleString("en-US") + " bytes",
  );
  return { name: file.suggestedFilename(), data };
}

test.beforeEach(async ({ page }) => {
  await page.goto("/");
  await expect(button(page, "Text editor")).toBeVisible();
});

test("literal paste, insertion at cursor, rename, save settings, exact line endings", async ({ page }) => {
  const value = "  <strong>Notes</strong>\n\nHello, 世界 🌍";
  expect(await paste(page, value)).toBe(true);
  await expect(body(page)).toBeFocused();
  await expect(body(page).locator("strong")).toHaveCount(0);
  await expect(body(page).locator("p")).toHaveCount(3);
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Home");
  await page.waitForFunction(() => {
    const selection = window.getSelection();
    return selection?.anchorOffset === 0 && selection.anchorNode?.textContent?.startsWith("Hello");
  });
  expect(await paste(page, "one\n\ntwo ")).toBe(true);
  await button(page, "Rename Untitled.txt").click();
  await expect(button(page, "Confirm filename")).toHaveCount(0);
  const title = page.getByLabel("Output filename");
  await title.fill("First note");
  await expect(page.locator(".file-nav strong")).toHaveText("First note.txt");
  expect(await paste(page, "in a field")).toBe(false);
  await title.press("Enter");
  await button(page, "CRLF").click();
  await expect(page.getByText("Saved in this tab")).toBeVisible();
  await page.reload();
  await expect(page.locator(".file-nav strong")).toHaveText("First note.txt");
  await expect(button(page, "CRLF")).toHaveAttribute("aria-pressed", "true");
  const out = await save(page);
  // Playwright's WebKit build replaces spaces in suggested download names with
  // underscores on Linux CI; the tab above tracks the real name.
  expect(out.name).toMatch(/^First[ _]note\.txt$/);
  expect(out.data.toString()).toBe(value.replace("Hello", "one\n\ntwo Hello").replaceAll("\n", "\r\n"));
});

test("Markdown auto-detection has a reversible plain escape hatch and read-only source", async ({ page }) => {
  const raw = "# Title\n\nA **bold** idea\n\n- [x] Check";
  await paste(page, raw);
  await expect(body(page).locator("h1")).toHaveText("Title");
  await expect(button(page, "MD")).toHaveAttribute("aria-pressed", "true");
  await button(page, "Source").click();
  await expect(source(page)).toHaveValue(raw);
  await expect(button(page, "Undo")).toBeDisabled();
  await button(page, "Use plain text").click();
  await expect(source(page)).toHaveValue(raw);
  await expect(body(page).locator("h1")).toHaveCount(0);
  await button(page, "Source").click();
  await button(page, "Undo").click();
  await expect(body(page).locator("strong")).toHaveText("bold");
  await button(page, "HTML").click();
  await button(page, "Standalone HTML").click();
  await page.reload();
  await expect(button(page, "HTML")).toHaveAttribute("aria-pressed", "true");
  await expect(body(page).locator("h1")).toHaveText("Title");
  const html = (await save(page)).data.toString();
  expect(html).toContain("<strong>bold</strong>");
  expect(html).not.toContain("<html>");
  await button(page, "Standalone HTML").click();
  expect((await save(page)).data.toString()).toContain("<!doctype html>");
});

test("cleanups isolate undo and preserve real paragraph boundaries", async ({ page }) => {
  const raw = "This   is   “wrapped”\non two   lines.\n\nAnother    paragraph.";
  await paste(page, raw);
  await button(page, "Source").click();
  await button(page, "Unwrap lines").click();
  await button(page, "Collapse spaces").click();
  await button(page, "Normalize quotes").click();
  await expect(source(page)).toHaveValue('This is "wrapped" on two lines.\n\nAnother paragraph.');
  for (let i = 0; i < 3; i++) await button(page, "Undo").click();
  await expect(source(page)).toHaveValue(raw);
  await button(page, "Redo").click();
  await expect(source(page)).toHaveValue(raw.replace("”\n", "” "));
});

test("schema filters clipboard noise, strip is reversible, and rich drafts survive TXT output", async ({
  page,
}) => {
  const external: string[] = [];
  page.on("request", (r) => {
    if (r.url().includes("example.net")) external.push(r.url());
  });
  await paste(
    page,
    "Notes\nHello  there\nEnd",
    '<h2>Notes</h2><p style="color:red"><strong>Hello</strong>  there</p><script>alert(0)</script><img src="https://example.net/no"><p><a href="javascript:alert(1)">End</a></p>',
  );
  await expect(body(page).locator("strong")).toHaveText("Hello");
  await button(page, "Source").click();
  await expect(source(page)).toHaveValue(/<h2>Notes<\/h2>/);
  expect(await source(page).inputValue()).not.toMatch(/script|example.net|color:red|javascript/i);
  expect(external).toEqual([]);
  await button(page, "Unwrap lines").click();
  await expect(body(page).locator("p")).toHaveCount(2);
  await button(page, "Strip formatting").click();
  await expect(body(page).locator("strong")).toHaveCount(0);
  await button(page, "Undo").click();
  await button(page, "TXT").click();
  await expect(button(page, "Bold")).toHaveAttribute("data-lossy", "true");
  await expect(source(page)).toHaveValue("Notes\nHello  there\nEnd");
  await page.reload();
  await expect(body(page).locator("strong")).toHaveText("Hello");
  await expect(button(page, "TXT")).toHaveAttribute("aria-pressed", "true");
});

test("paste inherits stored marks, handles inline Markdown and reverts only the pasted range", async ({
  page,
}) => {
  await button(page, "Text editor").click();
  await expect(body(page)).toBeFocused();
  await button(page, "Bold").click();
  await paste(page, "Start ");
  await expect(body(page).locator("strong")).toHaveText("Start");
  await paste(page, "middle", "<i>middle</i>");
  await expect(body(page).locator("strong em")).toHaveText("middle");
  await paste(page, "**more**");
  await button(page, "Use plain text").click();
  await expect(body(page)).toHaveText("Start middle**more**");
  await button(page, "Undo").click();
  await expect(body(page)).toHaveText("Start middlemore");
});

test("links, slash menu, focus and native keyboard shortcuts", async ({ page }) => {
  await button(page, "Text editor").click();
  await expect(body(page)).toBeFocused();
  await page.keyboard.type("Meeting notes");
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+k");
  await page.getByLabel("Link address").fill("example.com");
  await button(page, "Apply").click();
  await expect(body(page).locator("a")).toHaveAttribute("href", "https://example.com");
  await expect(body(page)).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.type("/check");
  await expect(page.getByRole("option", { name: "Checklist" })).toBeVisible();
  await page.keyboard.press("Enter");
  await page.keyboard.type("Read draft");
  await page.getByRole("checkbox").check();
  await expect(page.getByText("4 words")).toBeVisible();
  await button(page, "TXT").click();
  expect((await save(page)).data.toString()).toBe("Meeting notes\n[x] Read draft");
  await button(page, "Focus mode").click();
  await expect(button(page, "Copy")).toBeHidden();
  await page.keyboard.press("Escape");
  await expect(button(page, "Copy")).toBeVisible();
});

test("local DOCX and PDF exports contain styled text, page settings and correct bytes", async ({ page }) => {
  await paste(page, "# Shared plan\n\nA **simple** proposal.");
  await button(page, "DOCX").click();
  await button(page, "Letter").click();
  await button(page, "14 pt").click();
  const word = await save(page);
  expect(word.name).toBe("Untitled.docx");
  const xml = strFromU8(unzipSync(word.data)["word/document.xml"]);
  expect(xml).toContain("Shared plan");
  expect(xml).toContain("Heading1");
  expect(xml).toContain('w:val="28"');
  await button(page, "PDF").click();
  const pdf = await save(page);
  const task = getDocument({ data: new Uint8Array(pdf.data) });
  const loaded = await task.promise;
  const first = await loaded.getPage(1);
  expect(first.view.slice(2)).toEqual([612, 792]);
  const contents = await first.getTextContent();
  expect(contents.items.map((i) => ("str" in i ? i.str : "")).join("")).toContain("Shared plan");
  await task.destroy();
  await page.locator("input[type=file]").setInputFiles({
    name: "proposal.docx",
    mimeType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    buffer: word.data,
  });
  await expect(page.locator(".file-nav strong")).toHaveText("proposal.docx");
  await expect(body(page).locator("h1")).toHaveText("Shared plan");
  await expect(body(page).locator("p strong")).toHaveText("simple");
});

test("mixed imports keep Markdown and workbench edits separate", async ({ page }) => {
  const note = "# Plan\n\n- item\n";
  await page.locator("input[type=file]").setInputFiles([
    { name: "Plan.md", mimeType: "text/markdown", buffer: Buffer.from(note) },
    { name: "photo.jpg", mimeType: "image/jpeg", buffer: await readFile("tests/fixtures/photo-1018.jpg") },
  ]);
  await expect(body(page).locator("h1")).toHaveText("Plan");
  await button(page, "Close file").click();
  await button(page, "WebP").click();
  const input = page.getByLabel("Size limit", { exact: true });
  await input.focus();
  expect(await paste(page, "32")).toBe(false);
  await input.blur();
  await paste(page, "another document");
  await expect(body(page)).toHaveText("another document");
  await button(page, "Text editor drafts").click();
  await page.getByRole("menuitem", { name: "Plan.md" }).click();
  await expect(page.locator(".file-nav strong")).toHaveText("Plan.md");
  await button(page, "Close file").click();
  await expect(button(page, "WebP")).toHaveAttribute("aria-pressed", "true");
});

test("mobile toolbar, style menu, new draft and delete confirmation", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await button(page, "Text editor").click();
  await expect(body(page)).toBeFocused();
  await button(page, "Text style").click();
  await page.getByRole("menuitem", { name: "Heading 2" }).click();
  await expect(body(page)).toBeFocused();
  await page.keyboard.type("Trip notes");
  await expect(body(page).locator("h2")).toHaveText("Trip notes");
  await button(page, "More formatting").click();
  await expect(button(page, "Checklist")).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
  await button(page, "Text editor drafts").click();
  await page.getByRole("menuitem", { name: "New document" }).click();
  await expect(body(page)).toBeEmpty();
  await button(page, "Delete draft").click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete draft" }).click();
  await expect(body(page).locator("h2")).toHaveText("Trip notes");
});

test("Markdown source and download keep one visible blank line between paragraphs", async ({ page }) => {
  const raw = "First paragraph.\n\nSecond paragraph.";
  await paste(page, raw);
  await expect(body(page).locator("p")).toHaveCount(3);
  await button(page, "MD").click();
  await button(page, "Source").click();
  await expect(source(page)).toHaveValue(raw);
  await body(page).focus();
  await page.keyboard.press("Control+End");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await page.keyboard.type("Third paragraph.");
  const expected = raw + "\n\nThird paragraph.";
  await expect(source(page)).toHaveValue(expected);
  expect((await save(page)).data.toString()).toBe(expected);
  await button(page, "CRLF").click();
  expect((await save(page)).data.toString()).toBe(expected.replaceAll("\n", "\r\n"));
});

test("system clipboard native selection, formatted roundtrip, plain text and raw output", async ({
  page,
  context,
  browserName,
}) => {
  test.skip(browserName !== "chromium");
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const raw = "## Ready to **write**\n\nNext  line.";
  const read = () => page.evaluate(() => navigator.clipboard.readText());
  await page.evaluate((raw) => navigator.clipboard.writeText(raw), raw);
  await page.keyboard.press("Control+v");
  await expect(body(page)).toBeFocused();
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+c");
  expect(await read()).toBe("Ready to write\nNext  line.");
  const html = await page.evaluate(async () =>
    (await (await navigator.clipboard.read())[0].getType("text/html")).text(),
  );
  expect(html).toContain("<strong>write</strong>");
  await page.keyboard.press("Control+v");
  await expect(body(page).locator("h2 strong")).toHaveText("write");
  await button(page, "Copy").click();
  await expect.poll(read).toBe(raw);
  await button(page, "Copy options").click();
  await page.getByRole("menuitem", { name: "Copy without formatting" }).click();
  await expect.poll(read).toBe("Ready to write\nNext  line.");
  await button(page, "HTML").click();
  await button(page, "Copy").click();
  await expect.poll(read).toContain("<!doctype html>");
  await button(page, "Copy options").click();
  await page.getByRole("menuitem", { name: "Copy original text" }).click();
  await expect.poll(read).toBe(raw);
  await button(page, "Close file").click();
  const paragraphs = "First paragraph.\n\nSecond paragraph.";
  await paste(page, paragraphs);
  await button(page, "MD").click();
  await button(page, "Copy").click();
  await expect.poll(read).toBe(paragraphs);
});

test("a pasted file opens the workbench and keeps the current text draft", async ({ page }) => {
  await page.route("**/__fixtures__/photo-1018.jpg", async (route) => {
    await route.fulfill({ contentType: "image/jpeg", body: await readFile("tests/fixtures/photo-1018.jpg") });
  });
  await paste(page, "Spring travel notes");
  await expect(body(page)).toBeFocused();
  await page.evaluate(async () => {
    const data = new DataTransfer();
    const blob = await (await fetch("/__fixtures__/photo-1018.jpg")).blob();
    data.items.add(new File([blob], "photo.jpg", { type: "image/jpeg" }));
    data.setData("text/plain", "photo fallback");
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: data });
    document.activeElement!.dispatchEvent(event);
  });
  await expect(button(page, "Download original")).toBeEnabled();
  await button(page, "Text editor").click();
  await expect(body(page)).toHaveText("Spring travel notes");
});

test("HTML paragraphs and manual breaks stay distinct through cleanup and export", async ({ page }) => {
  const html = "<p>One<br>two</p><p>Three</p>";
  await paste(page, "One\ntwo\nThree", html);
  await expect(body(page).locator("p")).toHaveCount(2);
  await button(page, "Strip formatting").click();
  await button(page, "Unwrap lines").click();
  await button(page, "TXT").click();
  expect((await save(page)).data.toString()).toBe("One two\nThree");
  await button(page, "HTML").click();
  const output = await save(page);
  await page
    .locator("input[type=file]")
    .setInputFiles({ name: "Copy.html", mimeType: "text/html", buffer: output.data });
  await expect(page.locator(".file-nav strong")).toHaveText("Copy.html");
  await expect(body(page).locator("p")).toHaveText(["One two", "Three"]);
});

test("download shortcut waits for the current Word document after an edit", async ({ page }) => {
  await paste(page, "# First revision");
  await expect(body(page)).toBeFocused();
  await button(page, "DOCX").click();
  await expect(button(page, "Download")).toBeEnabled();
  await body(page).focus();
  await page.keyboard.press("Control+End");
  await page.keyboard.type(" updated");
  const [file] = await Promise.all([page.waitForEvent("download"), page.keyboard.press("Control+s")]);
  const data = await readFile(await file.path());
  expect(strFromU8(unzipSync(data)["word/document.xml"])).toContain("First revision updated");
  await expect(page.locator(".sizes strong")).toHaveAttribute(
    "title",
    data.length.toLocaleString("en-US") + " bytes",
  );
});

test("pasted table headers remain separate from the first data row", async ({ page }) => {
  const raw = "Number\tItem\n1\tBook";
  await paste(
    page,
    raw,
    "<table><thead><tr><th>Number</th><th>Item</th></tr></thead><tbody><tr><td>1</td><td>Book</td></tr></tbody></table>",
  );
  await button(page, "TXT").click();
  expect((await save(page)).data.toString()).toBe(raw);
});

test("text zoom handles browser shortcuts without editing the draft or scaling the workbench", async ({
  page,
}) => {
  const raw = "First line\n\nSecond line";
  await paste(page, raw);
  await expect(body(page)).toBeFocused();
  const zoom = button(page, "Reset zoom");
  const chrome = () =>
    page
      .locator("header, .writing-tools, .document-inspector")
      .evaluateAll((nodes) =>
        nodes.map((node) => [node.clientWidth, node.clientHeight, getComputedStyle(node).fontSize]),
      );
  const before = await chrome();
  const shortcut = (key: string) =>
    page.evaluate(
      (key) =>
        !document.activeElement!.dispatchEvent(
          new KeyboardEvent("keydown", {
            key,
            ctrlKey: true,
            bubbles: true,
            cancelable: true,
          }),
        ),
      key,
    );
  await expect(zoom).toHaveText("100%");
  await button(page, "Zoom in").click();
  await expect(body(page)).toBeFocused();
  await expect(zoom).toHaveText("110%");
  await page.keyboard.press("Control+=");
  await expect(zoom).toHaveText("125%");
  expect(await shortcut("+")).toBe(true);
  await expect(zoom).toHaveText("150%");
  await expect(body(page)).toHaveCSS("font-size", "25.5px");
  expect(await chrome()).toEqual(before);
  await button(page, "Source").click();
  await expect(source(page)).toHaveCSS("font-size", "19.5px");
  await source(page).focus();
  expect(await shortcut("-")).toBe(true);
  await expect(zoom).toHaveText("125%");
  expect(await shortcut("0")).toBe(true);
  await expect(zoom).toHaveText("100%");
  await button(page, "Zoom out").click();
  await expect(zoom).toHaveText("90%");
  await expect(button(page, "Undo")).toBeDisabled();
  expect((await save(page)).data.toString()).toBe(raw);
  await zoom.click();
  await expect(zoom).toHaveText("100%");
  await button(page, "Close file").click();
  await expect(button(page, "Text editor")).toBeVisible();
  expect(await shortcut("+")).toBe(false);
});

test("zoom widens the reading column up to its cap or the available pane width", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 900 });
  await paste(page, "A paragraph with enough text to wrap onto multiple lines. ".repeat(8));
  await expect(body(page)).toBeFocused();
  const column = page.locator(".writing-content");
  const pane = page.locator(".writing-scroll");
  await expect(column).toHaveCSS("width", "740px");
  await page.keyboard.press("Control+=");
  await expect(column).toHaveCSS("width", "814px");
  await button(page, "Zoom in").click();
  await expect(column).toHaveCSS("width", "925px");
  await button(page, "Zoom in").click();
  await expect(column).toHaveCSS("width", "1100px");
  await button(page, "Zoom in").click();
  await expect(column).toHaveCSS("width", "1100px");
  await button(page, "Source").click();
  await expect(source(page)).toBeVisible();
  expect(await pane.evaluate((el) => el.scrollWidth)).toBe(await pane.evaluate((el) => el.clientWidth));
  await button(page, "Source").click();
  await button(page, "Reset zoom").click();
  await expect(column).toHaveCSS("width", "740px");
});

test("zoom keeps the caret visible in focus mode and fits the mobile footer", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await paste(page, "A long line of text for the viewport.\n".repeat(80) + "Last line");
  await expect(body(page)).toBeFocused();
  await button(page, "Focus mode").click();
  await expect(body(page)).toBeFocused();
  await page.keyboard.press("Control+End");
  await expect(body(page).locator("p").last()).toBeInViewport();
  await page.keyboard.press("Control+Shift+=");
  await expect(button(page, "Reset zoom")).toHaveText("110%");
  await button(page, "Zoom in").click();
  await expect(body(page).locator("p").last()).toBeInViewport();
  await expect(button(page, "Zoom out")).toBeInViewport({ ratio: 1 });
  await expect(button(page, "Exit focus mode")).toBeInViewport({ ratio: 1 });
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
});

test("Print and the keyboard shortcut print only the rendered editor, including in focus mode", async ({
  page,
}) => {
  await page.evaluate(() => {
    let calls = 0;
    window.print = () => {
      document.body.dataset.printCalls = String(++calls);
    };
  });
  await paste(page, "# Field report\n\nA **formatted** paragraph.");
  await expect(body(page)).toBeFocused();
  await button(page, "Print").click();
  await expect(page.locator("body")).toHaveAttribute("data-print-calls", "1");
  await button(page, "Source").click();
  await button(page, "Zoom in").click();
  await page.emulateMedia({ media: "print" });
  await expect(body(page).locator("strong")).toHaveText("formatted");
  await expect(body(page)).toHaveCSS("color", "rgb(25, 25, 25)");
  await expect(
    page
      .locator("header, .document-inspector, .writing-status, .source-pane, .text-utilities, .parse-note")
      .filter({ visible: true }),
  ).toHaveCount(0);
  await expect(page.locator(".writing-scroll")).toHaveCSS("overflow", "visible");
  await page.emulateMedia({ media: "screen" });
  await expect(source(page)).toHaveValue("# Field report\n\nA **formatted** paragraph.");
  await expect(button(page, "Reset zoom")).toHaveText("110%");
  await expect(button(page, "Undo")).toBeDisabled();
  await button(page, "Focus mode").click();
  await expect(body(page)).toBeFocused();
  await page.keyboard.press("Control+p");
  await expect(page.locator("body")).toHaveAttribute("data-print-calls", "2");
  await page.keyboard.press("Escape");
  await button(page, "Close file").click();
  await page.emulateMedia({ media: "print" });
  await expect(button(page, "Text editor")).toBeVisible();
});

test("browser print paginates the whole document with the chosen paper and text sizes", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "Playwright's PDF printer requires Chromium");
  const paragraphs = Array.from({ length: 120 }, (_, i) => "Printed paragraph " + (i + 1));
  await paste(page, ["# Field report", ...paragraphs, "Last page"].join("\n\n"));
  await expect(body(page)).toBeFocused();
  await button(page, "DOCX").click();
  await button(page, "Letter").click();
  await button(page, "14 pt").click();
  await button(page, "Zoom in").click();
  await button(page, "Source").click();
  await button(page, "Focus mode").click();
  await expect(body(page)).toBeFocused();
  await page.keyboard.press("Control+End");
  await page.evaluate(() => document.fonts.ready.then(() => {}));
  const data = await page.pdf({ preferCSSPageSize: true, printBackground: true });
  const task = getDocument({ data: new Uint8Array(data) });
  const pdf = await task.promise;
  try {
    expect(pdf.numPages).toBeGreaterThan(1);
    const lines: string[] = [];
    for (let i = 1; i <= pdf.numPages; i++) {
      const sheet = await pdf.getPage(i);
      expect(sheet.view.slice(2)).toEqual([612, 792]);
      const { items } = await sheet.getTextContent();
      const content = items.flatMap((item) => ("str" in item && item.str.trim() ? [item] : []));
      expect(content.length).toBeGreaterThan(0);
      for (const item of content) {
        if (item.str.startsWith("Printed paragraph")) expect(item.height).toBeCloseTo(14, 1);
        lines.push(item.str);
      }
    }
    expect(lines).toEqual(["Field report", ...paragraphs, "Last page"]);
  } finally {
    await task.destroy();
  }
});

test("Word sheet dimensions, margins, page theme and zoom follow the draft without changing Markdown", async ({
  page,
}) => {
  const raw = "# Travel notes\n\nA short paragraph.";
  await page.setViewportSize({ width: 1500, height: 900 });
  await paste(page, raw);
  await button(page, "DOCX").click();
  const paper = page.locator(".paper-sheet").first();
  const size = page.getByRole("textbox", { name: "Font size", exact: true });
  await expect(size).toHaveValue("21");
  await expect(paper).toHaveCSS("background-color", "rgb(255, 255, 255)");
  await expect(body(page)).toHaveCSS("color", "rgb(28, 28, 30)");
  const a4 = await paper.boundingBox();
  expect(a4!.width).toBeCloseTo(794, 0);
  expect(a4!.height).toBeCloseTo(1123, 0);
  await button(page, "Letter").click();
  await button(page, "14 pt").click();
  await button(page, "1″").click();
  await expect(size).toHaveValue("27");
  await expect(page.locator(".page-stack")).toHaveCSS("padding-left", "96px");
  await expect(paper).toHaveCSS("width", "816px");
  await expect(paper).toHaveCSS("height", "1056px");
  const lightData = (await save(page)).data;
  await button(page, "Dark").click();
  await expect(paper).toHaveCSS("background-color", "rgb(36, 37, 40)");
  await button(page, "Zoom in").click();
  expect((await paper.boundingBox())!.width).toBeCloseTo(816 * 1.1, 0);
  expect((await save(page)).data.equals(lightData)).toBe(true);
  await page.reload();
  await expect(paper).toHaveCSS("background-color", "rgb(36, 37, 40)");
  await expect(button(page, "1″")).toHaveAttribute("aria-pressed", "true");
  await button(page, "MD").click();
  await expect(size).toHaveCount(0);
  await expect(paper).toHaveCount(0);
  await button(page, "Source").click();
  await expect(source(page)).toHaveValue(raw);
  await expect(button(page, "Undo")).toBeDisabled();
  await page
    .locator("input[type=file]")
    .setInputFiles({
      name: "Travel.docx",
      mimeType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      buffer: lightData,
    });
  await expect(page.locator(".file-nav strong")).toHaveText("Travel.docx");
  for (const name of ["14 pt", "Letter", "1″"])
    await expect(button(page, name)).toHaveAttribute("aria-pressed", "true");
});

test("Word font sizes follow the selection and caret, survive a Markdown round trip, and export per run", async ({
  page,
}) => {
  await paste(page, "Sunset and sunrise");
  await button(page, "DOCX").click();
  const font = page.getByRole("textbox", { name: "Font size", exact: true });
  const paragraph = body(page).locator("p").first();
  await paragraph.dblclick({ position: { x: 12, y: 10 } });
  await expect.poll(() => page.evaluate(() => window.getSelection()?.toString().trim())).toBe("Sunset");
  await font.fill("24");
  await font.press("Enter");
  await expect(body(page)).toBeFocused();
  await expect(paragraph.locator("span")).toHaveCSS("font-size", "32px");
  await expect(font).toHaveValue("24");
  await page.keyboard.press("Control+a");
  await expect(font).toHaveValue("");
  await expect(font).toHaveAttribute("placeholder", "Mixed");
  await page.keyboard.press("Control+End");
  await expect(font).toHaveValue("11");
  await button(page, "Font size options").click();
  await page.getByRole("menuitem", { name: "16 pt", exact: true }).click();
  await expect(body(page)).toBeFocused();
  await page.keyboard.type(" again");
  await expect(paragraph.locator("span").last()).toHaveText("again");
  await button(page, "MD").click();
  await button(page, "Source").click();
  await expect(source(page)).toHaveValue("Sunset and sunrise again");
  await expect(paragraph.locator("span").first()).toHaveCSS("font-size", "17px");
  await button(page, "DOCX").click();
  await button(page, "Source").click();
  await expect(paragraph.locator("span").first()).toHaveCSS("font-size", "32px");
  const { data } = await save(page);
  const xml = strFromU8(unzipSync(data)["word/document.xml"]);
  expect([...xml.matchAll(/<w:sz w:val="(\d+)"/g)].map((m) => m[1])).toEqual(["48", "22", "32"]);
  await page
    .locator("input[type=file]")
    .setInputFiles({
      name: "Sizes.docx",
      mimeType: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      buffer: data,
    });
  await expect(page.locator(".file-nav strong")).toHaveText("Sizes.docx");
  await expect(paragraph.locator("span").first()).toHaveCSS("font-size", "32px");
  await expect(paragraph.locator("span").last()).toHaveAttribute("style", /16pt/);
  await button(page, "Text editor drafts").click();
  await page.getByRole("menuitem", { name: "Duplicate draft" }).click();
  await expect(page.locator(".file-nav strong")).toHaveText("Sizes copy.docx");
  await button(page, "Strip formatting").click();
  await expect(body(page).locator("span")).toHaveCount(0);
  await button(page, "Text editor drafts").click();
  await page.getByRole("menuitem", { name: "Sizes.docx", exact: true }).click();
  await expect(paragraph.locator("span").first()).toHaveCSS("font-size", "32px");
});

test("Word text reflows around page margins, including long paragraphs, without affecting undo", async ({
  page,
}) => {
  await paste(page, "Long paragraphs wrap across the paper with space between sheets. ".repeat(200));
  await button(page, "DOCX").click();
  const count = page.locator(".paper-sheet");
  await expect.poll(() => count.count()).toBeGreaterThan(1);
  await page.evaluate(() => document.fonts.ready.then(() => {}));
  await expect
    .poll(() =>
      body(page).evaluate((el) => {
        const range = document.createRange();
        range.selectNodeContents(el.querySelector("p")!);
        const gaps = Array.from(document.querySelectorAll(".page-spacer"), (e) => e.getBoundingClientRect());
        return Array.from(range.getClientRects()).filter((rect) =>
          gaps.some((gap) => rect.top > gap.top + 1 && rect.bottom < gap.bottom - 1),
        ).length;
      }),
    )
    .toBe(0);
  await expect(button(page, "Undo")).toBeDisabled();
  await body(page).focus();
  await page.keyboard.press("Control+a");
  await page.keyboard.type("Short");
  await expect(count).toHaveCount(1);
  await button(page, "Undo").click();
  await expect.poll(() => count.count()).toBeGreaterThan(1);
});

test("double-clicking the tab title renames the text draft", async ({ page }) => {
  await paste(page, "Quick note");
  const title = page.locator(".file-nav strong");
  await expect(title).toHaveText("Untitled.txt");
  await title.dblclick();
  const input = page.getByLabel("Tab filename", { exact: true });
  await expect(input).toHaveValue("Untitled");
  await input.fill("Ignored");
  await input.press("Escape");
  await expect(title).toHaveText("Untitled.txt");
  await title.dblclick();
  await input.fill("Meeting notes.txt");
  await input.press("Enter");
  await expect(title).toHaveText("Meeting notes.txt");
  await expect(button(page, "Rename Meeting notes.txt")).toBeVisible();
  const out = await save(page);
  expect(out.name).toMatch(/^Meeting[ _]notes\.txt$/);
});
