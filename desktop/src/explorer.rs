//! Lazy VS Code-style project file tree for code files.
use super::*;
use crate::syntax::Lang;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub const SIDEBAR_W: f32 = 248.;
const ROW_H: f32 = 28.;
const MAX_DIR_ENTRIES: usize = 500;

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

#[derive(Clone, Debug)]
struct Node {
    path: PathBuf,
    name: String,
    is_dir: bool,
    depth: usize,
    truncated: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Explorer {
    pub root: PathBuf,
    pub root_name: String,
    expanded: HashSet<PathBuf>,
    cache: HashMap<PathBuf, Vec<(PathBuf, String, bool)>>,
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

fn read_dir_sorted(dir: &Path) -> (Vec<(PathBuf, String, bool)>, bool) {
    let Ok(iter) = fs::read_dir(dir) else {
        return (Vec::new(), false);
    };
    let mut items = Vec::new();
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
        if items.len() >= MAX_DIR_ENTRIES {
            truncated = true;
            break;
        }
        items.push((entry.path(), name, is_dir));
    }
    items.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()))
    });
    (items, truncated)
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
            let (mut items, truncated) = read_dir_sorted(dir);
            if truncated {
                items.push((dir.join(".__truncated__"), "… more files".into(), false));
            }
            self.cache.insert(dir.to_path_buf(), items);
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
        let Some(entries) = self.cache.get(dir) else {
            return;
        };
        for (path, name, is_dir) in entries {
            let truncated = !is_dir && name == "… more files";
            out.push(Node {
                path: path.clone(),
                name: name.clone(),
                is_dir: *is_dir,
                depth,
                truncated,
            });
            if *is_dir && self.expanded.contains(path) {
                self.push_children(path, depth + 1, out);
            }
        }
    }
}

pub(crate) fn toggle(s: &mut State, width: f32, _tx: &mut Tx) {
    if let Some(d) = s.doc_mut()
        && d.explorer.is_some()
    {
        let current = d.explorer_visible(width);
        d.explorer_open = Some(!current);
    }
}

pub(crate) fn sidebar(s: &State, d: &Doc, t: &Theme, width: f32, height: f32) -> El {
    let Some(ex) = d.explorer.as_ref() else {
        return el();
    };
    let active_path = d.path.as_deref().map(Path::to_path_buf);
    let doc_id = d.id;
    let count = ex.rows.len();
    let light = t.light;
    let viewport = (height - 44.).max(80.);
    let list = col()
        .key(format!("explorer-list-{doc_id}"))
        .size(SIDEBAR_W, viewport)
        .on_mount(move |s: &mut State, tx| {
            // Reveal deep files on entry without fighting manual scrolling.
            if let Some(doc) = s.doc().filter(|doc| doc.id == doc_id)
                && let Some(ex) = doc.explorer.as_ref()
                && let Some(path) = doc.path.as_ref()
                && let Some(i) = ex.rows.iter().position(|n| &n.path == path)
            {
                let bottom = (i + 1) as f32 * ROW_H;
                if bottom > viewport {
                    tx.scroll_to_instant(
                        format!("explorer-list-{doc_id}"),
                        0.,
                        bottom - (viewport + ROW_H) * 0.5,
                    );
                }
            }
            tx.live_only();
        })
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key(format!("explorer-rows-{doc_id}"))
                .w_full()
                .growth(rune::GrowthSpec::default())
                .virtual_rows(
                    count,
                    ROW_H,
                    move |_: &State, i| format!("ex-{doc_id}-{i}").into(),
                    move |s: &State, i| {
                        let theme = Theme::new(light, SIDEBAR_W);
                        let Some(ex) = s.doc().and_then(|d| d.explorer.as_ref()) else {
                            return el();
                        };
                        let Some(node) = ex.rows.get(i) else {
                            return el();
                        };
                        if node.truncated {
                            return row()
                                .w_full()
                                .h(ROW_H)
                                .pl(12. + node.depth as f32 * 14.)
                                .center_y()
                                .child(theme.label(&node.name, 12., 400., theme.soft));
                        }
                        let selected = active_path.as_deref() == Some(node.path.as_path());
                        let is_dir = node.is_dir;
                        let expanded = is_dir && ex.expanded.contains(&node.path);
                        let path = node.path.clone();
                        let icon = if is_dir {
                            &s.icons.chevron_right
                        } else if Lang::from_path(&node.path).is_some() {
                            &s.icons.code
                        } else {
                            &s.icons.file_text
                        };
                        let mut item = row()
                            .role("button")
                            .focusable(true)
                            .no_focus_ring()
                            .label(node.name.clone())
                            .help(node.path.to_string_lossy().as_ref())
                            .help_delay(0.7)
                            .w_full()
                            .h(ROW_H)
                            .pl(12. + node.depth as f32 * 16.)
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
                            });
                        if is_dir {
                            item = item
                                .child(
                                    theme
                                        .icon(
                                            icon,
                                            13.,
                                            if expanded { theme.muted } else { theme.soft },
                                        )
                                        .rotate(if expanded {
                                            std::f32::consts::FRAC_PI_2
                                        } else {
                                            0.
                                        }),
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
                                .on_press(move |s: &mut State, _tx: &mut Tx| {
                                    if let Some(d) = s.docs.iter_mut().find(|d| d.id == doc_id)
                                        && let Some(ex) = d.explorer.as_mut()
                                    {
                                        ex.toggle_dir(&path);
                                    }
                                });
                        } else {
                            item = item
                                .child(theme.icon(
                                    icon,
                                    13.,
                                    if selected { theme.accent } else { theme.soft },
                                ))
                                .child(
                                    theme
                                        .label(
                                            node.name.clone(),
                                            13.,
                                            if selected { 500. } else { 400. },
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
                                    if width < 840.
                                        && let Some(nd) = s.doc_mut()
                                    {
                                        // The overlay covers the editor on compact windows.
                                        nd.explorer_open = Some(false);
                                    }
                                    s.reveal(tx);
                                });
                        }
                        item
                    },
                ),
        );

    col()
        .key("file-explorer")
        .label("Files")
        .size(SIDEBAR_W, height)
        .fill(t.stage)
        .border_sides([0., 1., 0., 0.], t.line)
        .child(
            row()
                .w_full()
                .h(44.)
                .pl(12.)
                .pr(6.)
                .center_y()
                .gap(6.)
                .border_sides([0., 0., 1., 0.], t.line)
                .child(t.icon(&s.icons.folder, 14., t.soft))
                .child(
                    t.label(&ex.root_name, 13., 600., t.ink)
                        .grow(1.)
                        .truncate_middle(),
                )
                .child(
                    t.icon_btn(
                        "explorer-close",
                        "Hide files (Ctrl+Shift+E)",
                        &s.icons.sidebar,
                        false,
                    )
                    .size(26., 26.)
                    .no_focus_ring()
                    .on_press(move |s: &mut State, tx: &mut Tx| toggle(s, width, tx)),
                ),
        )
        .child(list)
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
}
