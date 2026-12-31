//! Alternative labels for related files whose distinguishing number or word
//! would otherwise be hidden by a middle ellipsis. Built once per set of tabs.
use super::*;
use std::path::Path;

#[derive(Default)]
pub(crate) struct Labels {
    short: HashMap<u64, String>,
    widths: HashMap<u64, f32>,
    ambiguous_stems: HashSet<String>,
    folders: HashMap<PathBuf, String>,
}

fn words(name: &str) -> Vec<&str> {
    name.split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '–' | '—' | '.'))
        .filter(|part| !part.is_empty())
        .collect()
}

impl Labels {
    pub(super) fn build(docs: &[Doc]) -> Self {
        let mut labels = Self::default();
        let mut names = HashMap::<_, Vec<_>>::new();
        let mut stems = HashSet::new();
        let mut groups = HashMap::<_, Vec<_>>::new();
        for doc in docs {
            let Some(path) = doc.path.as_deref() else {
                continue;
            };
            names.entry(path.file_name()).or_default().push(path);
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if !stems.insert(stem) {
                labels.ambiguous_stems.insert(stem.to_owned());
            }
            let tokens = words(stem);
            groups
                .entry((path.parent(), path.extension(), tokens.first().copied()))
                .or_default()
                .push((doc.id, path, stem, tokens));
        }
        // Compare equally named files by successive parent folders. Continue
        // only within collisions (two Physics courses plus one Chemistry).
        let mut pending: Vec<_> = names.into_values().filter(|v| v.len() > 1).collect();
        for level in 1.. {
            if pending.is_empty() {
                break;
            }
            let mut next = Vec::new();
            for paths in pending {
                let mut buckets = HashMap::<_, Vec<_>>::new();
                for path in paths {
                    let name = path.ancestors().nth(level).and_then(Path::file_name);
                    buckets.entry(name).or_default().push(path);
                }
                let divergent = buckets.len() > 1;
                for (name, paths) in buckets {
                    let Some(name) = name else { continue };
                    if divergent {
                        for &path in &paths {
                            let label = labels.folders.entry(path.to_path_buf()).or_default();
                            if !label.is_empty() {
                                label.insert(0, '/');
                            }
                            label.insert_str(0, &name.to_string_lossy());
                        }
                    }
                    if paths.len() > 1 {
                        next.push(paths);
                    }
                }
            }
            pending = next;
        }
        for group in groups.values() {
            let reference = &group[0].3;
            let common = |idx: usize, from_end: bool| {
                group.iter().all(|(_, _, _, parts)| {
                    let at = |n: usize| {
                        if from_end {
                            n.saturating_sub(idx + 1)
                        } else {
                            idx
                        }
                    };
                    idx < parts.len() && parts[at(parts.len())] == reference[at(reference.len())]
                })
            };
            let prefix = (0..reference.len())
                .take_while(|&i| common(i, false))
                .count();
            let suffix = (0..reference.len())
                .take_while(|&i| common(i, true))
                .count();
            for (id, path, stem, parts) in group {
                let folder = labels.folders.get(*path);
                let end = parts.len().saturating_sub(suffix);
                let shortened = prefix > 0 && prefix < end && stem.chars().count() > 12;
                let caption = if shortened {
                    let start = if folder.is_none() && end - prefix == 1 {
                        prefix - 1
                    } else {
                        prefix
                    };
                    parts[start..end].join(" ")
                } else {
                    stem.to_string()
                };
                if let Some(folder) = folder {
                    labels.short.insert(*id, format!("{caption} · {folder}"));
                } else if shortened {
                    labels.short.insert(*id, caption);
                }
            }
        }
        for (id, label) in &labels.short {
            let (width, _) = rune::text::measure(label, &[], ui::sans(13., 600.), None);
            labels.widths.insert(*id, width.ceil());
        }
        labels
    }

    pub(super) fn compact_width(&self, doc: &Doc, crowded: bool) -> Option<f32> {
        if crowded
            || doc.tab_width.get().is_some_and(|width| *width >= 240.)
            || doc
                .path
                .as_ref()
                .is_some_and(|p| self.folders.contains_key(p))
        {
            self.widths.get(&doc.id).copied()
        } else {
            None
        }
    }

    pub(super) fn caption(&self, doc: &Doc, crowded: bool, narrow: bool, name: String) -> String {
        if self.compact_width(doc, crowded).is_some() {
            return self.short[&doc.id].clone();
        }
        // A type icon already identifies the medium. Keep the extension
        // whenever two files would otherwise have the same name.
        if narrow
            && let Some(stem) = Path::new(&name).file_stem().and_then(|s| s.to_str())
            && !self.ambiguous_stems.contains(stem)
        {
            return stem.to_owned();
        }
        name
    }
}

impl State {
    pub(super) fn labels(&self) -> &Labels {
        self.tab_labels.get_or_init(|| Labels::build(&self.docs))
    }
    pub(super) fn distinguishing_folder(&self, path: &Path) -> Option<&str> {
        self.labels().folders.get(path).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_file_tabs_keep_distinguishing_extensions() {
        let mut s = State::empty();
        for name in ["talk.mp4", "talk.flac", "trailer.mp4"] {
            s.docs.push(State::make_doc(
                s.docs.len() as u64,
                Some(PathBuf::from(name)),
                String::new(),
                Kind::Video,
            ));
        }
        let captions: Vec<_> = s
            .docs
            .iter()
            .map(|d| s.labels().caption(d, true, true, d.source_name()))
            .collect();
        assert_eq!(captions, ["talk.mp4", "talk.flac", "trailer"]);
    }
    #[test]
    fn nested_duplicates_only_add_context_where_needed() {
        let mut s = State::empty();
        for folder in ["2024/Physics", "2025/Physics", "2025/Chemistry"] {
            let path = PathBuf::from(format!("/{folder}/Week-01/Notes.pdf"));
            s.docs.push(State::make_doc(
                s.docs.len() as u64,
                Some(path),
                String::new(),
                Kind::Pdf,
            ));
        }
        let short = &s.labels().short;
        assert_eq!(short[&0], "Notes · 2024/Physics");
        assert_eq!(short[&1], "Notes · 2025/Physics");
        assert_eq!(short[&2], "Notes · Chemistry");
    }
    #[test]
    fn similar_files_keep_number_and_distinct_ancestor() {
        let mut s = State::empty();
        for folder in ["Physics", "Chemistry"] {
            for number in ["01", "02"] {
                let path = PathBuf::from(format!(
                    "/{folder}/Week-01/Revision KPP {number} — Chapter notes and MCQs.pdf"
                ));
                s.docs.push(State::make_doc(
                    s.docs.len() as u64,
                    Some(path),
                    String::new(),
                    Kind::Pdf,
                ));
            }
        }
        let short = &s.labels().short;
        assert_eq!(short[&0], "01 · Physics");
        assert_eq!(short[&3], "02 · Chemistry");
    }
}
