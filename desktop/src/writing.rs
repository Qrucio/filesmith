use crate::engine::Result;
use crate::syntax::Lang;
use pulldown_cmark::{Options, Parser, html};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use zip::ZipArchive;

const MAX_TEXT_BYTES: u64 = 256 * 1024 * 1024;
pub const LARGE_TEXT_THRESHOLD: u64 = 1024 * 1024;
const MAX_DOCX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_XML_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    Plain,
    Code(Lang),
    Markdown,
    Html,
    Docx,
}

impl TextFormat {
    pub fn from_path(path: &Path) -> Self {
        let ext = crate::engine::extension(path);
        match ext.as_str() {
            "md" | "markdown" | "mdown" | "mkd" => Self::Markdown,
            "html" | "htm" => Self::Html,
            "docx" => Self::Docx,
            "txt" => Self::Plain,
            _ => Lang::from_path(path).map_or(Self::Plain, Self::Code),
        }
    }

    pub fn from_ext(ext: &str) -> Self {
        match ext {
            "md" | "markdown" | "mdown" | "mkd" => Self::Markdown,
            "html" | "htm" => Self::Html,
            "docx" => Self::Docx,
            "txt" => Self::Plain,
            _ => Lang::from_ext(ext).map_or(Self::Plain, Self::Code),
        }
    }

    pub fn lang(self) -> Option<Lang> {
        match self {
            Self::Code(lang) => Some(lang),
            _ => None,
        }
    }

    pub fn is_rich(self) -> bool {
        matches!(self, Self::Html | Self::Docx)
    }

    pub fn supports_underline(self) -> bool {
        matches!(self, Self::Html | Self::Docx)
    }
}

#[derive(Clone, Debug)]
pub struct LoadedText {
    pub format: TextFormat,
    /// Raw normalized text for `Plain`/`Code`/`Markdown`, safe HTML for rich formats.
    pub content: String,
    pub crlf: bool,
    pub html_shell: Option<(String, String)>,
}

pub fn read_text(path: &Path, ext: &str) -> Result<LoadedText> {
    let meta = fs::metadata(path)?;
    let format = match ext {
        "md" | "markdown" | "mdown" | "mkd" | "html" | "htm" | "docx" | "txt" => {
            TextFormat::from_ext(ext)
        }
        _ => TextFormat::from_path(path),
    };
    match format {
        TextFormat::Docx => {
            if meta.len() > MAX_DOCX_BYTES {
                return Err("DOCX files must be 20 MiB or smaller".into());
            }
            let bytes = fs::read(path)?;
            Ok(LoadedText {
                format: TextFormat::Docx,
                content: read_docx(&bytes)?,
                crlf: false,
                html_shell: None,
            })
        }
        TextFormat::Markdown => {
            if meta.len() > MAX_TEXT_BYTES {
                return Err("Text files must be 256 MiB or smaller".into());
            }
            let bytes = fs::read(path)?;
            let raw = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned());
            let crlf = raw.contains("\r\n");
            Ok(LoadedText {
                format: TextFormat::Markdown,
                content: raw.replace("\r\n", "\n"),
                crlf,
                html_shell: None,
            })
        }
        TextFormat::Html => {
            if meta.len() > MAX_TEXT_BYTES {
                return Err("HTML files must be 256 MiB or smaller".into());
            }
            let bytes = fs::read(path)?;
            let raw = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned());
            let crlf = raw.contains("\r\n");
            let (content, html_shell) = split_html_body(&raw);
            Ok(LoadedText {
                format: TextFormat::Html,
                content,
                crlf,
                html_shell,
            })
        }
        TextFormat::Plain | TextFormat::Code(_) => {
            if meta.len() > MAX_TEXT_BYTES {
                return Err("Text files must be 256 MiB or smaller".into());
            }
            let bytes = fs::read(path)?;
            let raw = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned());
            let crlf = raw.contains("\r\n");
            let content = raw.replace("\r\n", "\n").replace('\r', "\n");
            Ok(LoadedText {
                format,
                content,
                crlf,
                html_shell: None,
            })
        }
    }
}

pub fn serialize_for_save(
    format: TextFormat,
    plain: &str,
    html: &str,
    crlf: bool,
    html_shell: Option<&(String, String)>,
) -> String {
    let body = match format {
        TextFormat::Plain | TextFormat::Code(_) => plain.to_owned(),
        TextFormat::Markdown => plain.to_owned(),
        TextFormat::Html | TextFormat::Docx => {
            if let Some((prefix, suffix)) = html_shell {
                format!("{prefix}{html}{suffix}")
            } else {
                html.to_owned()
            }
        }
    };
    if crlf {
        body.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        body
    }
}

pub fn save_atomic(path: &Path, content: &str) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    #[cfg(unix)]
    if let Ok(meta) = fs::metadata(path) {
        let _ = tmp.as_file().set_permissions(meta.permissions());
    }
    tmp.write_all(content.as_bytes())?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn markdown(md: &str) -> Parser<'_> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_TASKLISTS);
    Parser::new_ext(md, opts)
}

pub fn markdown_to_html(md: &str) -> String {
    let parser = markdown(md);
    let mut out = String::new();
    html::push_html(&mut out, parser);
    if out.trim().is_empty() {
        "<p></p>".into()
    } else {
        out
    }
}

pub fn split_html_body(raw: &str) -> (String, Option<(String, String)>) {
    let lower = raw.to_ascii_lowercase();
    let mut body = raw;
    let mut shell = None;
    if let Some(start) = lower.find("<body")
        && let Some(gt) = lower[start..].find('>')
    {
        let after = start + gt + 1;
        let end = lower[after..]
            .find("</body>")
            .map(|i| after + i)
            .unwrap_or(raw.len());
        body = &raw[after..end];
        shell = Some((raw[..after].to_owned(), raw[end..].to_owned()));
    }
    let mut cleaned = strip_tag_block(body, "script");
    cleaned = strip_tag_block(&cleaned, "style");
    cleaned = strip_tag_block(&cleaned, "head");
    if cleaned.trim().is_empty() {
        ("<p></p>".into(), shell)
    } else {
        (cleaned, shell)
    }
}

fn strip_tag_block(input: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    // ASCII case folding preserves byte offsets, so each pass can borrow
    // suffixes of the same buffer even on pages with thousands of scripts.
    let folded = input.to_ascii_lowercase();
    while !rest.is_empty() {
        let lower = &folded[input.len() - rest.len()..];
        let Some(pos) = lower.find(&open) else {
            out.push_str(rest);
            break;
        };
        let next = lower.as_bytes().get(pos + open.len()).copied();
        let is_boundary = matches!(
            next,
            Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/') | None
        );
        if !is_boundary {
            out.push_str(&rest[..pos + open.len()]);
            rest = &rest[pos + open.len()..];
            continue;
        }
        out.push_str(&rest[..pos]);
        let after_open = &lower[pos + open.len()..];
        if let Some(end_rel) = after_open.find(&close) {
            rest = &rest[pos + open.len() + end_rel + close.len()..];
        } else if let Some(gt_rel) = after_open.find('>') {
            rest = &rest[pos + open.len() + gt_rel + 1..];
        } else {
            break;
        }
    }
    out
}

/// Convert the canonical safe HTML emitted by `rune::TextEdit::to_html()` into clean Markdown.
pub fn html_to_markdown(html: &str) -> String {
    #[derive(Clone, Copy)]
    struct ListState {
        ordered: bool,
        index: usize,
    }

    let mut out = String::new();
    let mut blocks: Vec<(Option<usize>, String)> = Vec::new();
    let mut lists: Vec<ListState> = Vec::new();
    let mut next_list_group = 1usize;
    let mut active_list_group: Option<usize> = None;
    let mut quote_depth = 0usize;
    let mut in_pre = false;
    let mut pre_buf = String::new();
    let mut block_buf = String::new();
    let mut block_prefix = String::new();
    let mut in_block = false;
    let mut link_stack: Vec<String> = Vec::new();
    let mut inline_code = 0usize;
    let mut code_buf = String::new();

    let flush_block = |blocks: &mut Vec<(Option<usize>, String)>,
                       block_buf: &mut String,
                       block_prefix: &mut String,
                       in_block: &mut bool,
                       quote_depth: usize,
                       list_group: Option<usize>| {
        if !*in_block {
            return;
        }
        let body = std::mem::take(block_buf);
        let prefix = std::mem::take(block_prefix);
        *in_block = false;
        let q = "> ".repeat(quote_depth);
        let line = if body.is_empty() && prefix.is_empty() {
            q.trim_end().to_owned()
        } else {
            body.split('\n')
                .enumerate()
                .map(|(i, part)| {
                    if i == 0 {
                        format!("{q}{prefix}{part}")
                    } else if !prefix.is_empty()
                        && (prefix.starts_with('-')
                            || prefix.chars().next().is_some_and(|c| c.is_ascii_digit()))
                    {
                        format!("{q}{}{part}", " ".repeat(prefix.len()))
                    } else {
                        format!("{q}{part}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        blocks.push((list_group, line));
    };

    let push_text = |text: &str,
                     in_pre: bool,
                     pre_buf: &mut String,
                     inline_code: usize,
                     code_buf: &mut String,
                     block_buf: &mut String| {
        let decoded = decode_html_entities(text);
        if in_pre {
            pre_buf.push_str(&decoded);
        } else if inline_code > 0 {
            code_buf.push_str(&decoded);
        } else {
            block_buf.push_str(&decoded);
        }
    };

    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(gt_rel) = html[i..].find('>')
        {
            let raw_tag = html[i + 1..i + gt_rel].trim();
            i += gt_rel + 1;
            let closing = raw_tag.starts_with('/');
            let inner = raw_tag
                .strip_prefix('/')
                .unwrap_or(raw_tag)
                .trim_end_matches('/')
                .trim();
            let name_end = inner
                .find(|c: char| c.is_whitespace())
                .unwrap_or(inner.len());
            let name = inner[..name_end].to_ascii_lowercase();
            let attrs = &inner[name_end..];

            if in_pre {
                if closing && name == "pre" {
                    let fence_len = longest_backtick_run(&pre_buf).max(2) + 1;
                    let fence = "`".repeat(fence_len);
                    let q = "> ".repeat(quote_depth);
                    let body = pre_buf.trim_end_matches('\n');
                    let mut fenced = format!("{q}{fence}\n");
                    if !body.is_empty() {
                        for line in body.split('\n') {
                            fenced.push_str(&q);
                            fenced.push_str(line);
                            fenced.push('\n');
                        }
                    }
                    fenced.push_str(&q);
                    fenced.push_str(&fence);
                    blocks.push((None, fenced));
                    pre_buf.clear();
                    in_pre = false;
                } else if !closing && name == "br" {
                    pre_buf.push('\n');
                }
                continue;
            }

            match (closing, name.as_str()) {
                (false, "pre") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    pre_buf.clear();
                    in_pre = true;
                }
                (false, "p") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    in_block = true;
                }
                (true, "p") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                }
                (false, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    let level = name.as_bytes()[1].saturating_sub(b'0') as usize;
                    block_prefix = format!("{} ", "#".repeat(level.clamp(1, 6)));
                    in_block = true;
                }
                (true, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                }
                (false, "blockquote") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    quote_depth += 1;
                }
                (true, "blockquote") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    quote_depth = quote_depth.saturating_sub(1);
                }
                (false, "ul") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    if lists.is_empty() {
                        active_list_group = Some(next_list_group);
                        next_list_group += 1;
                    }
                    lists.push(ListState {
                        ordered: false,
                        index: 0,
                    });
                }
                (false, "ol") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    if lists.is_empty() {
                        active_list_group = Some(next_list_group);
                        next_list_group += 1;
                    }
                    lists.push(ListState {
                        ordered: true,
                        index: 0,
                    });
                }
                (true, "ul" | "ol") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    lists.pop();
                    if lists.is_empty() {
                        active_list_group = None;
                    }
                }
                (false, "li") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    let indent = "  ".repeat(lists.len().saturating_sub(1));
                    let marker = if let Some(top) = lists.last_mut() {
                        if top.ordered {
                            top.index += 1;
                            format!("{}. ", top.index)
                        } else {
                            "- ".into()
                        }
                    } else {
                        "- ".into()
                    };
                    block_prefix = format!("{indent}{marker}");
                    in_block = true;
                }
                (true, "li") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                }
                (false, "hr") => {
                    flush_block(
                        &mut blocks,
                        &mut block_buf,
                        &mut block_prefix,
                        &mut in_block,
                        quote_depth,
                        active_list_group,
                    );
                    let q = "> ".repeat(quote_depth);
                    blocks.push((None, format!("{q}---")));
                }
                (false, "br") => {
                    if in_block {
                        block_buf.push('\n');
                    }
                }
                (_, "strong" | "b") if inline_code == 0 => {
                    if !in_block {
                        in_block = true;
                    }
                    block_buf.push_str("**");
                }
                (_, "em" | "i") if inline_code == 0 => {
                    if !in_block {
                        in_block = true;
                    }
                    block_buf.push('*');
                }
                (_, "s" | "del" | "strike") if inline_code == 0 => {
                    if !in_block {
                        in_block = true;
                    }
                    block_buf.push_str("~~");
                }
                (false, "code") => {
                    if !in_block {
                        in_block = true;
                    }
                    if inline_code == 0 {
                        code_buf.clear();
                    }
                    inline_code += 1;
                }
                (true, "code") => {
                    if inline_code > 0 {
                        inline_code -= 1;
                        if inline_code == 0 {
                            let ticks = "`".repeat(longest_backtick_run(&code_buf) + 1);
                            let pad = if code_buf.starts_with('`') || code_buf.ends_with('`') {
                                " "
                            } else {
                                ""
                            };
                            block_buf.push_str(&ticks);
                            block_buf.push_str(pad);
                            block_buf.push_str(&code_buf);
                            block_buf.push_str(pad);
                            block_buf.push_str(&ticks);
                            code_buf.clear();
                        }
                    }
                }
                (false, "a") if inline_code == 0 => {
                    if !in_block {
                        in_block = true;
                    }
                    let href = html_attr(attrs, "href").unwrap_or_default();
                    block_buf.push('[');
                    link_stack.push(href);
                }
                (true, "a") if inline_code == 0 => {
                    if let Some(href) = link_stack.pop() {
                        block_buf.push_str("](");
                        block_buf.push_str(&href);
                        block_buf.push(')');
                    }
                }
                _ => {}
            }
            continue;
        }
        let next = html[i..].find('<').map_or(html.len(), |p| i + p);
        let chunk = &html[i..next];
        if !in_pre && !in_block && !chunk.trim().is_empty() {
            in_block = true;
        }
        if in_pre || in_block {
            push_text(
                chunk,
                in_pre,
                &mut pre_buf,
                inline_code,
                &mut code_buf,
                &mut block_buf,
            );
        }
        i = next;
    }
    flush_block(
        &mut blocks,
        &mut block_buf,
        &mut block_prefix,
        &mut in_block,
        quote_depth,
        active_list_group,
    );

    for (idx, (group, block)) in blocks.iter().enumerate() {
        if idx > 0 {
            let same_list = group.is_some() && *group == blocks[idx - 1].0;
            out.push_str(if same_list { "\n" } else { "\n\n" });
        }
        out.push_str(block);
    }
    out
}

fn longest_backtick_run(s: &str) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for b in s.bytes() {
        if b == b'`' {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

fn html_attr(attrs: &str, target: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let needle = format!("{target}=");
    let pos = lower.find(&needle)?;
    let rest = attrs[pos + needle.len()..].trim_start();
    let (quote, after) = match rest.as_bytes().first().copied() {
        Some(q @ (b'"' | b'\'')) => (Some(q as char), &rest[1..]),
        _ => (None, rest),
    };
    let end = match quote {
        Some(q) => after.find(q)?,
        None => after
            .find(|c: char| c.is_whitespace())
            .unwrap_or(after.len()),
    };
    Some(decode_html_entities(&after[..end]))
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            out.push_str(after);
            return out;
        };
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X")) =>
            {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            }
            _ if let Some(dec) = entity.strip_prefix('#') => {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn read_zip_string(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Option<String>> {
    let Ok(mut file) = archive.by_name(name) else {
        return Ok(None);
    };
    if file.size() > MAX_XML_BYTES {
        return Err(format!("{name} is too large").into());
    }
    let mut buf = Vec::new();
    file.by_ref()
        .take(MAX_XML_BYTES + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_XML_BYTES {
        return Err(format!("{name} exceeds size limit").into());
    }
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

fn local_name(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| b == b':') {
        Some(idx) => &name[idx + 1..],
        None => name,
    }
}

fn attr_value(e: &BytesStart<'_>, target: &[u8]) -> Option<String> {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == target {
            if let Ok(v) = attr.unescape_value() {
                return Some(v.into_owned());
            }
        }
    }
    None
}

#[derive(Clone, Default)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListKind {
    None,
    Bullet,
    Numbered,
}

fn is_xml_off(val: Option<String>) -> bool {
    val.is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "off"))
}

fn is_mono_font(font: &str) -> bool {
    let lf = font.to_ascii_lowercase();
    [
        "mono",
        "courier",
        "consolas",
        "jetbrains",
        "fira",
        "menlo",
        "source code",
        "plex mono",
        "cascadia",
        "hack",
        "sf mono",
    ]
    .iter()
    .any(|needle| lf.contains(needle))
}

fn parse_docx_xml(
    xml: &str,
    rels: &HashMap<String, String>,
    numbering_map: &HashMap<String, bool>,
) -> Result<String> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut out = String::new();
    let mut in_p = false;
    let mut in_ppr = false;
    let mut in_r = false;
    let mut in_rpr = false;
    let mut in_t = false;
    let mut in_link = false;
    let mut link_url: Option<String> = None;
    let mut p_heading: Option<u8> = None;
    let mut p_quote = false;
    let mut p_list = ListKind::None;
    let mut p_body = String::new();
    let mut run_style = RunStyle::default();
    let mut run_text = String::new();
    let mut open_list = ListKind::None;
    let mut tbl_depth = 0usize;
    let mut in_tr = false;
    let mut in_tc = false;
    let mut row_cells: Vec<String> = Vec::new();
    let mut cell_buf = String::new();

    let flush_run = |run_text: &mut String, style: &RunStyle, dst: &mut String| {
        if run_text.is_empty() {
            return;
        }
        if style.code {
            dst.push_str("<code>");
        }
        if style.bold {
            dst.push_str("<strong>");
        }
        if style.italic {
            dst.push_str("<em>");
        }
        if style.underline {
            dst.push_str("<u>");
        }
        if style.strike {
            dst.push_str("<s>");
        }
        push_escaped_html(run_text, dst);
        if style.strike {
            dst.push_str("</s>");
        }
        if style.underline {
            dst.push_str("</u>");
        }
        if style.italic {
            dst.push_str("</em>");
        }
        if style.bold {
            dst.push_str("</strong>");
        }
        if style.code {
            dst.push_str("</code>");
        }
        run_text.clear();
    };

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                b"tbl" => tbl_depth += 1,
                b"tr" if tbl_depth == 1 => {
                    match open_list {
                        ListKind::Bullet => out.push_str("</ul>"),
                        ListKind::Numbered => out.push_str("</ol>"),
                        ListKind::None => {}
                    }
                    open_list = ListKind::None;
                    row_cells.clear();
                    in_tr = true;
                }
                b"tc" if in_tr && tbl_depth == 1 => {
                    cell_buf.clear();
                    in_tc = true;
                }
                b"p" => {
                    in_p = true;
                    p_heading = None;
                    p_quote = false;
                    p_list = ListKind::None;
                    p_body.clear();
                }
                b"pPr" if in_p => in_ppr = true,
                b"hyperlink" if in_p => {
                    in_link = true;
                    link_url = attr_value(&e, b"id").and_then(|id| rels.get(&id).cloned());
                    if let Some(url) = &link_url {
                        p_body.push_str("<a href=\"");
                        push_escaped_attr(url, &mut p_body);
                        p_body.push_str("\">");
                    }
                }
                b"r" if in_p => {
                    in_r = true;
                    run_style = RunStyle::default();
                    run_text.clear();
                }
                b"rPr" if in_r => in_rpr = true,
                b"t" if in_r => in_t = true,
                _ => {}
            },
            Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                b"pStyle" if in_ppr => {
                    if let Some(val) = attr_value(&e, b"val") {
                        let lower = val.to_ascii_lowercase();
                        if lower == "title" {
                            p_heading = Some(1);
                        } else if lower == "subtitle" {
                            p_heading = Some(2);
                        } else if let Some(rest) = lower.strip_prefix("heading") {
                            if let Ok(n) = rest.trim().parse::<u8>() {
                                p_heading = Some(n.clamp(1, 6));
                            }
                        } else if lower.contains("quote") {
                            p_quote = true;
                        }
                    }
                }
                b"numId" if in_ppr => {
                    if let Some(val) = attr_value(&e, b"val") {
                        if val != "0" {
                            p_list = if numbering_map.get(&val).copied().unwrap_or(false) {
                                ListKind::Numbered
                            } else {
                                ListKind::Bullet
                            };
                        }
                    }
                }
                b"b" if in_rpr => run_style.bold = !is_xml_off(attr_value(&e, b"val")),
                b"i" if in_rpr => run_style.italic = !is_xml_off(attr_value(&e, b"val")),
                b"u" if in_rpr => {
                    let off = attr_value(&e, b"val").is_some_and(|v| v.eq_ignore_ascii_case("none"));
                    run_style.underline = !off;
                }
                b"strike" | b"dstrike" if in_rpr => {
                    run_style.strike = !is_xml_off(attr_value(&e, b"val"));
                }
                b"rFonts" if in_rpr => {
                    if let Some(font) = attr_value(&e, b"ascii")
                        && is_mono_font(&font)
                    {
                        run_style.code = true;
                    }
                }
                b"br" if in_r => {
                    flush_run(&mut run_text, &run_style, &mut p_body);
                    p_body.push_str("<br>");
                }
                b"tab" if in_r => run_text.push('\t'),
                b"pBdr" if in_ppr => {}
                _ => {}
            },
            Ok(Event::Text(e)) if in_t => {
                if let Ok(t) = e.xml_content() {
                    run_text.push_str(&t);
                }
            }
            Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                b"t" => in_t = false,
                b"rPr" => in_rpr = false,
                b"r" => {
                    flush_run(&mut run_text, &run_style, &mut p_body);
                    in_r = false;
                }
                b"hyperlink" if in_link => {
                    if link_url.take().is_some() {
                        p_body.push_str("</a>");
                    }
                    in_link = false;
                }
                b"pPr" => in_ppr = false,
                b"p" if in_p => {
                    in_p = false;
                    if in_tc {
                        if !p_body.is_empty() {
                            if !cell_buf.is_empty() {
                                cell_buf.push(' ');
                            }
                            cell_buf.push_str(&p_body);
                        }
                        continue;
                    }
                    if p_list != open_list {
                        match open_list {
                            ListKind::Bullet => out.push_str("</ul>"),
                            ListKind::Numbered => out.push_str("</ol>"),
                            ListKind::None => {}
                        }
                        match p_list {
                            ListKind::Bullet => out.push_str("<ul>"),
                            ListKind::Numbered => out.push_str("<ol>"),
                            ListKind::None => {}
                        }
                        open_list = p_list;
                    }
                    match p_list {
                        ListKind::Bullet | ListKind::Numbered => {
                            out.push_str("<li>");
                            out.push_str(&p_body);
                            out.push_str("</li>");
                        }
                        ListKind::None => {
                            if let Some(level) = p_heading {
                                out.push_str(&format!("<h{level}>{p_body}</h{level}>"));
                            } else if p_quote {
                                out.push_str("<blockquote><p>");
                                out.push_str(&p_body);
                                out.push_str("</p></blockquote>");
                            } else {
                                out.push_str("<p>");
                                out.push_str(&p_body);
                                out.push_str("</p>");
                            }
                        }
                    }
                }
                b"tc" if in_tc && tbl_depth == 1 => {
                    row_cells.push(std::mem::take(&mut cell_buf));
                    in_tc = false;
                }
                b"tr" if in_tr && tbl_depth == 1 => {
                    if row_cells.iter().any(|c| !c.is_empty()) {
                        out.push_str("<p>");
                        out.push_str(&row_cells.join("  |  "));
                        out.push_str("</p>");
                    }
                    row_cells.clear();
                    in_tr = false;
                }
                b"tbl" => tbl_depth = tbl_depth.saturating_sub(1),
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(err) => return Err(format!("Could not parse DOCX: {err}").into()),
            _ => {}
        }
        buf.clear();
    }
    match open_list {
        ListKind::Bullet => out.push_str("</ul>"),
        ListKind::Numbered => out.push_str("</ol>"),
        ListKind::None => {}
    }
    if out.is_empty() {
        Ok("<p></p>".into())
    } else {
        Ok(out)
    }
}

pub fn read_docx(bytes: &[u8]) -> Result<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let xml = read_zip_string(&mut archive, "word/document.xml")?
        .ok_or("Missing word/document.xml in DOCX")?;

    let mut rels = HashMap::new();
    if let Some(rel_xml) = read_zip_string(&mut archive, "word/_rels/document.xml.rels")? {
        let mut r = Reader::from_str(&rel_xml);
        let mut buf = Vec::new();
        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Empty(e) | Event::Start(e))
                    if local_name(e.name().as_ref()) == b"Relationship" =>
                {
                    if let (Some(id), Some(target)) =
                        (attr_value(&e, b"Id"), attr_value(&e, b"Target"))
                    {
                        if target.starts_with("http://")
                            || target.starts_with("https://")
                            || target.starts_with("mailto:")
                        {
                            rels.insert(id, target);
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
    }

    let mut numbering_map = HashMap::<String, bool>::new();
    if let Some(num_xml) = read_zip_string(&mut archive, "word/numbering.xml")? {
        let mut abstract_ordered = HashMap::<String, bool>::new();
        let mut num_to_abstract = HashMap::<String, String>::new();
        let mut r = Reader::from_str(&num_xml);
        let mut buf = Vec::new();
        let mut cur_abstract: Option<String> = None;
        let mut cur_num: Option<String> = None;
        let mut in_lvl0 = false;
        loop {
            match r.read_event_into(&mut buf) {
                Ok(Event::Start(e)) => match local_name(e.name().as_ref()) {
                    b"abstractNum" => cur_abstract = attr_value(&e, b"abstractNumId"),
                    b"lvl" => in_lvl0 = attr_value(&e, b"ilvl").as_deref() == Some("0"),
                    b"num" => cur_num = attr_value(&e, b"numId"),
                    _ => {}
                },
                Ok(Event::Empty(e)) => match local_name(e.name().as_ref()) {
                    b"numFmt" if in_lvl0 => {
                        if let (Some(id), Some(val)) = (&cur_abstract, attr_value(&e, b"val")) {
                            let ordered = !matches!(val.as_str(), "bullet" | "none");
                            abstract_ordered.insert(id.clone(), ordered);
                        }
                    }
                    b"abstractNumId" => {
                        if let (Some(nid), Some(aid)) = (&cur_num, attr_value(&e, b"val")) {
                            num_to_abstract.insert(nid.clone(), aid);
                        }
                    }
                    _ => {}
                },
                Ok(Event::End(e)) => match local_name(e.name().as_ref()) {
                    b"abstractNum" => cur_abstract = None,
                    b"lvl" => in_lvl0 = false,
                    b"num" => cur_num = None,
                    _ => {}
                },
                Ok(Event::Eof) => break,
                Err(_) => break,
                _ => {}
            }
            buf.clear();
        }
        for (nid, aid) in num_to_abstract {
            if let Some(&ordered) = abstract_ordered.get(&aid) {
                numbering_map.insert(nid, ordered);
            }
        }
    }

    parse_docx_xml(&xml, &rels, &numbering_map)
}

fn push_escaped_html(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn push_escaped_attr(s: &str, out: &mut String) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_case_script_blocks_keep_surrounding_unicode() {
        let text =
            "<BODY>東京<SCRIPT>skip</SCRIPT>音<style>hide</style><scripture>ok</scripture></BODY>";
        assert_eq!(split_html_body(text).0, "東京音<scripture>ok</scripture>");
        let many = "a<script>1</script>".repeat(10000);
        assert_eq!(strip_tag_block(&many, "script"), "a".repeat(10000));
    }

    #[test]
    fn plain_text_preserves_whitespace_entities_and_crlf() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        let raw = "  alpha\t<beta> & gamma\r\n\r\nsecond line";
        fs::write(&path, raw).unwrap();
        let loaded = read_text(&path, "txt").unwrap();
        assert_eq!(loaded.format, TextFormat::Plain);
        assert!(loaded.crlf);
        assert_eq!(loaded.content, "  alpha\t<beta> & gamma\n\nsecond line");
        let saved = serialize_for_save(loaded.format, &loaded.content, "", loaded.crlf, None);
        assert_eq!(saved, raw);
        save_atomic(&path, &saved).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
    }

    #[test]
    fn html_shell_is_preserved_across_load_and_save() {
        let raw = "<!doctype html><html><head><style>body{color:red}</style></head><body class=\"doc\"><p>Hello</p></body></html>";
        let (body, shell) = split_html_body(raw);
        assert_eq!(body, "<p>Hello</p>");
        let saved = serialize_for_save(
            TextFormat::Html,
            "",
            "<p>Updated</p>",
            false,
            shell.as_ref(),
        );
        assert_eq!(
            saved,
            "<!doctype html><html><head><style>body{color:red}</style></head><body class=\"doc\"><p>Updated</p></body></html>"
        );
    }

    #[test]
    fn html_to_markdown_handles_headings_lists_quotes_code_and_entities() {
        let html = concat!(
            "<h1>Title</h1>",
            "<p>A <strong>bold</strong>, <em>italic</em>, <s>old</s>, ",
            "<code>`x` &amp; y</code> and <a href=\"https://example.test\">link</a>.</p>",
            "<ul><li>one<ul><li>nested</li></ul></li><li>two</li></ul>",
            "<ol><li>first</li><li>second</li></ol>",
            "<blockquote><p>wise<br>words</p></blockquote>",
            "<pre><code>```md\nlet a = &lt;1&gt;;\n```</code></pre>",
            "<hr>",
        );
        let expected = concat!(
            "# Title\n\n",
            "A **bold**, *italic*, ~~old~~, `` `x` & y `` and [link](https://example.test).\n\n",
            "- one\n",
            "  - nested\n",
            "- two\n\n",
            "1. first\n",
            "2. second\n\n",
            "> wise\n> words\n\n",
            "````\n```md\nlet a = <1>;\n```\n````\n\n",
            "---",
        );
        assert_eq!(html_to_markdown(html), expected);
    }

    #[test]
    fn docx_tables_off_flags_and_mono_fonts() {
        let xml = concat!(
            "<w:document><w:body>",
            "<w:p><w:r><w:rPr><w:b w:val=\"off\"/><w:i w:val=\"off\"/><w:strike w:val=\"off\"/>",
            "<w:rFonts w:ascii=\"JetBrains Mono\"/></w:rPr><w:t>code</w:t></w:r></w:p>",
            "<w:tbl>",
            "<w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>",
            "<w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc></w:tr>",
            "<w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>",
            "</w:tbl>",
            "</w:body></w:document>",
        );
        let html = parse_docx_xml(xml, &HashMap::new(), &HashMap::new()).unwrap();
        assert_eq!(html, "<p><code>code</code></p><p>A  |  B C</p>");
        for font in [
            "Courier New",
            "Consolas",
            "Fira Code",
            "Menlo",
            "Source Code Pro",
            "IBM Plex Mono",
            "Cascadia Code",
            "Hack",
            "SF Mono",
        ] {
            assert!(is_mono_font(font), "{font}");
        }
        assert!(!is_mono_font("Calibri"));
    }
}
