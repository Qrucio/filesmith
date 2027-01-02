//! Lazy VS Code-style project file tree for code files.
use super::*;
use crate::syntax::Lang;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub const SIDEBAR_W: f32 = 248.;
const HEADER_H: f32 = 44.;
const ROW_H: f32 = 28.;
const PAD_LEFT: f32 = 12.;
const INDENT: f32 = 16.;
const MAX_INDENT_LEVELS: usize = 8;
const MAX_DIR_ENTRIES: usize = 500;
const TRUNCATED_LABEL: &str = "… more files";
const EMPTY_LABEL: &str = "Empty folder";
const UNREADABLE_LABEL: &str = "Can’t read folder";
const COMPACT_BREAKPOINT: f32 = 840.;

const PROJECT_MARKERS: &[&str] = &[
    ".git",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "pom.xml",
    "Makefile",
    "tsconfig.json",
    "deno.json",
    ".hg",
];

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".turbo",
    "__pycache__",
    ".venv",
    "venv",
    ".cache",
    ".idea",
    ".vscode",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NodeKind {
    Dir,
    File,
    Truncated,
    Empty,
    Unreadable,
}

#[derive(Clone, Debug)]
struct Node {
    path: PathBuf,
    name: String,
    kind: NodeKind,
    depth: usize,
}

#[derive(Clone, Debug)]
struct DirListing {
    entries: Vec<(PathBuf, String, bool)>,
    truncated: bool,
    unreadable: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Explorer {
    pub root: PathBuf,
    pub root_name: String,
    expanded: HashSet<PathBuf>,
    cache: HashMap<PathBuf, DirListing>,
    rows: Vec<Node>,
}

fn find_project_root(file: &Path) -> Option<PathBuf> {
    let parent = file.parent()?;
    // First look up to 6 levels for a clear project root marker.
    for ancestor in parent.ancestors().take(6) {
        if PROJECT_MARKERS.iter().any(|m| ancestor.join(m).exists()) {
            return Some(ancestor.to_path_buf());
        }
    }
    // Otherwise open the immediate folder only if it has at least 2 code files.
    let mut code_count = 0usize;
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten().take(400) {
            let p = entry.path();
            if p.is_file() && Lang::from_path(&p).is_some() {
                code_count += 1;
                if code_count >= 2 {
                    return Some(parent.to_path_buf());
                }
            }
        }
    }
    None
}

fn read_dir_sorted(dir: &Path) -> DirListing {
    let Ok(iter) = fs::read_dir(dir) else {
        return DirListing {
            entries: Vec::new(),
            truncated: false,
            unreadable: true,
        };
    };
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in iter.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir();
        if is_dir && IGNORED_DIRS.contains(&name.as_str()) {
            continue;
        }
        if entries.len() >= MAX_DIR_ENTRIES {
            truncated = true;
            break;
        }
        entries.push((entry.path(), name, is_dir));
    }
    entries.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });
    DirListing {
        entries,
        truncated,
        unreadable: false,
    }
}

fn row_key(doc_id: u64, node: &Node) -> String {
    let tag = match node.kind {
        NodeKind::Dir => 'd',
        NodeKind::File => 'f',
        NodeKind::Truncated => 't',
        NodeKind::Empty => 'e',
        NodeKind::Unreadable => 'u',
    };
    format!("ex-{doc_id}-{tag}-{}", node.path.display())
}

fn visual_indent(depth: usize, sidebar_w: f32) -> usize {
    let max_levels = ((sidebar_w - 116.) / INDENT).floor().max(0.) as usize;
    depth.min(max_levels.min(MAX_INDENT_LEVELS))
}

fn add_indent_guides(mut item: El, levels: usize, line: Color) -> El {
    for level in 0..levels {
        item = item.child(
            el().absolute(PAD_LEFT + level as f32 * INDENT + 6., 0.)
                .size(1., ROW_H)
                .fill(line),
        );
    }
    item
}

fn file_icon<'a>(icons: &'a Icons, path: &Path) -> &'a Pixels {
    // Check Lang first so code extensions like .ts aren't claimed as MPEG-TS video.
    if Lang::from_path(path).is_some() {
        &icons.code
    } else {
        match Kind::of(path) {
            Ok(Kind::Image) => &icons.image,
            Ok(Kind::Audio) => &icons.audio_lines,
            Ok(Kind::Video) => &icons.film,
            Ok(Kind::Archive) => &icons.archive,
            _ => &icons.file_text,
        }
    }
}

impl Explorer {
    pub(crate) fn for_code_file(file: &Path) -> Option<Self> {
        let root = find_project_root(file)?;
        Self::from_root(root, Some(file))
    }

    pub(crate) fn from_root(root: PathBuf, reveal: Option<&Path>) -> Option<Self> {
        if !root.is_dir() {
            return None;
        }
        let root_name = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| root.to_string_lossy().into_owned());
        let mut ex = Self {
            root: root.clone(),
            root_name,
            expanded: HashSet::new(),
            cache: HashMap::new(),
            rows: Vec::new(),
        };
        ex.expand_dir(&root);
        if let Some(file) = reveal
            && let Some(parent) = file.parent()
            && parent.starts_with(&root)
        {
            for ancestor in parent.ancestors() {
                if ancestor.starts_with(&root) {
                    ex.expand_dir(ancestor);
                }
                if ancestor == root {
                    break;
                }
            }
        }
        ex.rebuild_rows();
        Some(ex)
    }

    fn expand_dir(&mut self, dir: &Path) {
        self.expanded.insert(dir.to_path_buf());
        if !self.cache.contains_key(dir) {
            self.cache.insert(dir.to_path_buf(), read_dir_sorted(dir));
        }
    }

    fn toggle_dir(&mut self, dir: &Path) {
        if self.expanded.contains(dir) {
            self.expanded.remove(dir);
        } else {
            self.expand_dir(dir);
        }
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        let mut rows = Vec::new();
        self.push_children(&self.root, 0, &mut rows);
        self.rows = rows;
    }

    fn push_children(&self, dir: &Path, depth: usize, out: &mut Vec<Node>) {
        let Some(listing) = self.cache.get(dir) else {
            return;
        };
        for (path, name, is_dir) in &listing.entries {
            out.push(Node {
                path: path.clone(),
                name: name.clone(),
                kind: if *is_dir {
                    NodeKind::Dir
                } else {
                    NodeKind::File
                },
                depth,
            });
            if *is_dir && self.expanded.contains(path) {
                if let Some(child) = self.cache.get(path) {
                    if child.unreadable {
                        out.push(Node {
                            path: path.clone(),
                            name: UNREADABLE_LABEL.into(),
                            kind: NodeKind::Unreadable,
                            depth: depth + 1,
                        });
                    } else if child.entries.is_empty() && !child.truncated {
                        out.push(Node {
                            path: path.clone(),
                            name: EMPTY_LABEL.into(),
                            kind: NodeKind::Empty,
                            depth: depth + 1,
                        });
                    } else {
                        self.push_children(path, depth + 1, out);
                    }
                }
            }
        }
        if listing.truncated {
            out.push(Node {
                path: dir.to_path_buf(),
                name: TRUNCATED_LABEL.into(),
                kind: NodeKind::Truncated,
                depth,
            });
        }
    }
}

pub(crate) fn toggle(s: &mut State, width: f32, tx: &mut Tx) {
    if let Some(d) = s.doc_mut()
        && d.explorer.is_some()
    {
        let current = d.explorer_visible(width);
        d.explorer_open = Some(!current);
        if width < COMPACT_BREAKPOINT {
            tx.animated();
        }
    }
}

pub(crate) fn sidebar(s: &State, d: &Doc, t: &Theme, width: f32, height: f32) -> El {
    let Some(ex) = d.explorer.as_ref() else {
        return el();
    };
    let active_path = d.path.as_deref().map(Path::to_path_buf);
    let doc_id = d.id;
    let count = ex.rows.len();
    let root_unreadable = ex.cache.get(&ex.root).is_some_and(|l| l.unreadable);
    let light = t.light;
    let sidebar_w = SIDEBAR_W.min(width.max(1.));
    let viewport = (height - HEADER_H).max(0.);
    let body = if viewport <= 0. {
        el()
    } else if count == 0 {
        col()
            .key(format!("explorer-empty-{doc_id}"))
            .size(sidebar_w, viewport)
            .px(16.)
            .center()
            .gap(6.)
            .child(t.icon(&s.icons.folder, 20., t.soft))
            .child(t.label(
                if root_unreadable {
                    UNREADABLE_LABEL
                } else {
                    EMPTY_LABEL
                },
                13.,
                500.,
                t.muted,
            ))
            .child(
                t.label(
                    if root_unreadable {
                        "Check folder permissions."
                    } else {
                        "No visible files here."
                    },
                    12.,
                    400.,
                    t.soft,
                )
                .max_w((sidebar_w - 32.).max(60.))
                .wrap(),
            )
    } else {
        col()
            .key(format!("explorer-list-{doc_id}"))
            .size(sidebar_w, viewport)
            .on_mount(move |s: &mut State, tx| {
                // Reveal deep files on entry without fighting manual scrolling.
                if let Some(doc) = s.doc().filter(|doc| doc.id == doc_id)
                    && let Some(ex) = doc.explorer.as_ref()
                    && let Some(path) = doc.path.as_ref()
                    && let Some(i) = ex
                        .rows
                        .iter()
                        .position(|n| n.kind == NodeKind::File && &n.path == path)
                {
                    let bottom = (i + 1) as f32 * ROW_H;
                    if bottom > viewport {
                        let target = (bottom - (viewport + ROW_H) * 0.5).max(0.);
                        tx.scroll_to_instant(format!("explorer-list-{doc_id}"), 0., target);
                    }
                }
                tx.live_only();
            })
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .scroll_edge_fade(10.)
            .child(
                col()
                    .key(format!("explorer-rows-{doc_id}"))
                    .w_full()
                    .growth(rune::GrowthSpec::default())
                    .virtual_rows(
                        count,
                        ROW_H,
                        move |s: &State, i| {
                            if let Some(node) = s
                                .docs
                                .iter()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.explorer.as_ref())
                                .and_then(|ex| ex.rows.get(i))
                            {
                                row_key(doc_id, node).into()
                            } else {
                                format!("ex-{doc_id}-missing-{i}").into()
                            }
                        },
                        move |s: &State, i| {
                            let theme = Theme::new(light, sidebar_w);
                            let Some(ex) = s
                                .docs
                                .iter()
                                .find(|d| d.id == doc_id)
                                .and_then(|d| d.explorer.as_ref())
                            else {
                                return el();
                            };
                            let Some(node) = ex.rows.get(i) else {
                                return el();
                            };
                            let indent_levels = visual_indent(node.depth, sidebar_w);
                            match node.kind {
                                NodeKind::Truncated | NodeKind::Empty | NodeKind::Unreadable => {
                                    let mut placeholder = row()
                                        .w_full()
                                        .h(ROW_H)
                                        .pl(PAD_LEFT + indent_levels as f32 * INDENT + 19.)
                                        .pr(8.)
                                        .center_y();
                                    placeholder =
                                        add_indent_guides(placeholder, indent_levels, theme.line);
                                    if node.kind == NodeKind::Truncated {
                                        placeholder = placeholder
                                            .help(format!(
                                                "Showing the first {MAX_DIR_ENTRIES} items in this folder."
                                            ))
                                            .help_delay(0.5);
                                    } else if node.kind == NodeKind::Unreadable {
                                        placeholder = placeholder
                                            .help("Check permissions for this folder.")
                                            .help_delay(0.5);
                                    }
                                    return placeholder.child(
                                        theme
                                            .label(&node.name, 12., 400., theme.soft)
                                            .grow(1.)
                                            .truncate_middle(),
                                    );
                                }
                                NodeKind::Dir => {
                                    let expanded = ex.expanded.contains(&node.path);
                                    let path = node.path.clone();
                                    let state_label = if expanded { "expanded" } else { "collapsed" };
                                    let mut item = row()
                                        .role("button")
                                        .focusable(true)
                                        .label(format!("{}, {state_label}", node.name))
                                        .help(node.path.to_string_lossy().as_ref())
                                        .help_delay(0.7)
                                        .w_full()
                                        .h(ROW_H)
                                        .pl(PAD_LEFT + indent_levels as f32 * INDENT)
                                        .pr(8.)
                                        .gap(6.)
                                        .center_y()
                                        .cursor(Cursor::Pointer)
                                        .fill(Color::TRANSPARENT)
                                        .hover(theme.hover)
                                        .press(theme.active_bg);
                                    item = add_indent_guides(item, indent_levels, theme.line);
                                    item.child(
                                        theme
                                            .icon(
                                                &s.icons.chevron_right,
                                                13.,
                                                if expanded { theme.muted } else { theme.soft },
                                            )
                                            .key(format!("ex-chev-{doc_id}-{}", path.display()))
                                            .rotate(if expanded {
                                                std::f32::consts::FRAC_PI_2
                                            } else {
                                                0.
                                            })
                                            .animated_changes()
                                            .rotate_motion(ui::ease(0.14)),
                                    )
                                    .child(
                                        theme
                                            .label(
                                                node.name.clone(),
                                                13.,
                                                500.,
                                                if expanded { theme.ink } else { theme.muted },
                                            )
                                            .grow(1.)
                                            .truncate_middle(),
                                    )
                                    .on_press(move |s: &mut State, tx: &mut Tx| {
                                        if let Some(d) =
                                            s.docs.iter_mut().find(|d| d.id == doc_id)
                                            && let Some(ex) = d.explorer.as_mut()
                                        {
                                            ex.toggle_dir(&path);
                                            tx.animated();
                                        }
                                    })
                                }
                                NodeKind::File => {
                                    let selected =
                                        active_path.as_deref() == Some(node.path.as_path());
                                    let path = node.path.clone();
                                    let icon = file_icon(&s.icons, &node.path);
                                    let mut item = row()
                                        .role("button")
                                        .focusable(true)
                                        .checked(selected)
                                        .label(node.name.clone())
                                        .help(node.path.to_string_lossy().as_ref())
                                        .help_delay(0.7)
                                        .w_full()
                                        .h(ROW_H)
                                        .pl(PAD_LEFT + indent_levels as f32 * INDENT)
                                        .pr(8.)
                                        .gap(6.)
                                        .center_y()
                                        .cursor(Cursor::Pointer)
                                        .fill(if selected {
                                            theme.active_bg
                                        } else {
                                            Color::TRANSPARENT
                                        })
                                        .hover(if selected {
                                            theme.active_bg
                                        } else {
                                            theme.hover
                                        })
                                        .press(theme.active_bg);
                                    item = add_indent_guides(item, indent_levels, theme.line);
                                    if selected {
                                        item = item.child(
                                            el().absolute(0., 5.)
                                                .size(2., ROW_H - 10.)
                                                .radius(1.)
                                                .fill(theme.accent),
                                        );
                                    }
                                    item.child(theme.icon(
                                        icon,
                                        13.,
                                        if selected { theme.accent } else { theme.soft },
                                    ))
                                    .child(
                                        theme
                                            .label(
                                                node.name.clone(),
                                                13.,
                                                if selected { 600. } else { 400. },
                                                if selected { theme.ink } else { theme.muted },
                                            )
                                            .grow(1.)
                                            .truncate_middle(),
                                    )
                                    .on_press(move |s: &mut State, tx: &mut Tx| {
                                        let shared = s
                                            .docs
                                            .iter()
                                            .find(|d| d.id == doc_id)
                                            .and_then(|d| d.explorer.clone());
                                        let open = s
                                            .docs
                                            .iter()
                                            .find(|d| d.id == doc_id)
                                            .and_then(|d| d.explorer_open);
                                        s.open_external(std::slice::from_ref(&path));
                                        if let Some(nd) = s.doc_mut()
                                            && nd.explorer.is_none()
                                            && let Some(ex) = shared
                                        {
                                            nd.explorer = Some(ex);
                                            nd.explorer_open = open;
                                        }
                                        if width < COMPACT_BREAKPOINT
                                            && let Some(nd) = s.doc_mut()
                                        {
                                            // The overlay covers the editor on compact windows.
                                            nd.explorer_open = Some(false);
                                            tx.animated();
                                        }
                                        s.reveal(tx);
                                    })
                                }
                            }
                        },
                    ),
            )
    };

    col()
        .key("file-explorer")
        .label("Files")
        .size(sidebar_w, height)
        .fill(t.stage)
        .border_sides([0., 1., 0., 0.], t.line)
        .child(
            row()
                .w_full()
                .h(HEADER_H)
                .pl(PAD_LEFT)
                .pr(8.)
                .center_y()
                .gap(6.)
                .border_sides([0., 0., 1., 0.], t.line)
                .child(t.icon(&s.icons.folder, 14., t.soft))
                .child(
                    t.label(&ex.root_name, 13., 600., t.ink)
                        .grow(1.)
                        .truncate_middle()
                        .help(ex.root.to_string_lossy().as_ref())
                        .help_delay(0.7),
                )
                .child(
                    t.icon_btn(
                        "explorer-close",
                        "Hide files (Ctrl+Shift+E)",
                        &s.icons.sidebar,
                        false,
                    )
                    .size(28., 28.)
                    .radius(6.)
                    .on_press(move |s: &mut State, tx: &mut Tx| toggle(s, width, tx)),
                ),
        )
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_opens_tree_for_project_or_multi_code_directory() {
        let dir = tempfile::tempdir().unwrap();
        let alone = dir.path().join("only.py");
        fs::write(&alone, "print(1)").unwrap();
        assert!(Explorer::for_code_file(&alone).is_none());

        // Adding a second code file activates the folder tree.
        let second = dir.path().join("helper.py");
        fs::write(&second, "def f(): pass").unwrap();
        let ex = Explorer::for_code_file(&alone).unwrap();
        assert_eq!(ex.root, dir.path());
        assert_eq!(ex.rows.len(), 2);

        // Nested file inside a repo with Cargo.toml expands ancestors lazily and skips target/.
        let repo = tempfile::tempdir().unwrap();
        fs::write(repo.path().join("Cargo.toml"), "[package]").unwrap();
        fs::create_dir_all(repo.path().join("src")).unwrap();
        fs::create_dir_all(repo.path().join("target/debug")).unwrap();
        let main_rs = repo.path().join("src/main.rs");
        fs::write(&main_rs, "fn main() {}").unwrap();
        fs::write(repo.path().join("target/debug/out"), "bin").unwrap();
        let mut ex = Explorer::for_code_file(&main_rs).unwrap();
        assert_eq!(ex.root, repo.path());
        assert!(ex.rows.iter().all(|r| r.name != "target"));
        assert!(ex.rows.iter().any(|r| r.path == main_rs));
        ex.toggle_dir(&repo.path().join("src"));
        assert!(ex.rows.iter().all(|r| r.path != main_rs));
    }

    #[test]
    fn empty_folders_and_literal_sentinel_names_render_distinct_rows() {
        let repo = tempfile::tempdir().unwrap();
        let empty_root = tempfile::tempdir().unwrap();
        let ex_empty = Explorer::from_root(empty_root.path().to_path_buf(), None).unwrap();
        assert!(ex_empty.rows.is_empty());
        assert!(!ex_empty.cache.get(&ex_empty.root).unwrap().unreadable);

        let empty_sub = repo.path().join("empty");
        fs::create_dir(&empty_sub).unwrap();
        let literal = repo.path().join(TRUNCATED_LABEL);
        fs::write(&literal, "real file").unwrap();

        let mut ex = Explorer::from_root(repo.path().to_path_buf(), None).unwrap();
        let literal_node = ex.rows.iter().find(|n| n.path == literal).unwrap();
        assert_eq!(literal_node.kind, NodeKind::File);

        // Expanding an empty subfolder inserts a non-interactive placeholder row.
        ex.toggle_dir(&empty_sub);
        let placeholder = ex
            .rows
            .iter()
            .find(|n| n.path == empty_sub && n.kind == NodeKind::Empty)
            .unwrap();
        assert_eq!(placeholder.depth, 1);
        assert_ne!(
            row_key(1, ex.rows.iter().find(|n| n.path == empty_sub && n.kind == NodeKind::Dir).unwrap()),
            row_key(1, placeholder),
        );

        ex.toggle_dir(&empty_sub);
        assert!(ex.rows.iter().all(|n| n.kind != NodeKind::Empty));
    }

    #[test]
    fn missing_dir_reports_unreadable_and_indent_clamps_for_narrow_windows() {
        let missing = Path::new("/nonexistent/filesmith-explorer-test-dir");
        let listing = read_dir_sorted(missing);
        assert!(listing.unreadable);
        assert!(listing.entries.is_empty());

        assert_eq!(visual_indent(0, SIDEBAR_W), 0);
        assert_eq!(visual_indent(3, SIDEBAR_W), 3);
        assert_eq!(visual_indent(20, SIDEBAR_W), MAX_INDENT_LEVELS);
        assert_eq!(visual_indent(6, 164.), 3);
        assert_eq!(visual_indent(6, 100.), 0);
    }
}
