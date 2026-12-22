use crate::theme;
use iocraft::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether the explorer lists dotfiles and dot-folders.
static SHOW_HIDDEN: AtomicBool = AtomicBool::new(false);

/// Whether hidden (dot) entries are listed.
pub fn show_hidden() -> bool {
    SHOW_HIDDEN.load(Ordering::Relaxed)
}

/// Flips whether hidden (dot) entries are listed; returns the new setting.
pub fn toggle_hidden() -> bool {
    !SHOW_HIDDEN.fetch_xor(true, Ordering::Relaxed)
}

/// A node in the sidebar file tree: a file or directory on disk.
#[derive(Clone, Debug)]
pub struct FileNode {
    /// Display name (file/folder name only).
    pub name: String,
    /// Full path of this entry.
    pub path: PathBuf,
    pub is_dir: bool,
    /// Directories only: whether the folder is expanded in the tree.
    pub expanded: bool,
    /// Directories only: lazily-loaded children (empty until expanded once,
    /// or genuinely empty folders).
    pub children: Vec<FileNode>,
}

impl FileNode {
    /// Builds the root node for `dir`, listing one level of entries.
    pub fn from_dir(dir: &Path) -> Option<FileNode> {
        let canonical_dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        Some(FileNode {
            name: canonical_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| canonical_dir.display().to_string()),
            path: canonical_dir.clone(),
            is_dir: true,
            expanded: true,
            children: read_dir_sorted(&canonical_dir)?,
        })
    }

    /// Loads (or refreshes) this directory's children, keeping existing
    /// expansion state of previously-known subdirectories.
    pub fn reload_children(&mut self) {
        if !self.is_dir {
            return;
        }
        let mut fresh = read_dir_sorted(&self.path).unwrap_or_default();
        // Preserve expansion flags of known children.
        for child in &mut fresh {
            if let Some(old) = self.children.iter().find(|c| c.path == child.path) {
                child.expanded = old.expanded;
                child.children = old.children.clone();
            }
        }
        self.children = fresh;
        self.expanded = true;
    }

    /// Re-reads this directory and every expanded folder below it, keeping
    /// which folders are open. Collapsed folders drop their cached children
    /// so they are listed afresh when next opened.
    pub fn refresh(&mut self) {
        if !self.is_dir {
            return;
        }
        let expanded = self.expanded;
        self.reload_children();
        self.expanded = expanded;
        for child in &mut self.children {
            if child.is_dir {
                if child.expanded {
                    child.refresh();
                } else {
                    child.children.clear();
                }
            }
        }
    }

    /// Depth-first listing of currently *visible* nodes (expanded dirs walk
    /// into their children, collapsed dirs stay as single rows).
    pub fn visible_nodes<'a>(node: &'a FileNode, out: &mut Vec<&'a FileNode>) {
        out.push(node);
        if node.is_dir && node.expanded {
            for child in &node.children {
                Self::visible_nodes(child, out);
            }
        }
    }

    /// Toggles expansion of the directory at `target` (matching by path),
    /// lazily loading children the first time it is expanded.
    ///
    /// Returns `true` if some directory's expansion changed.
    pub fn toggle(node: &mut FileNode, target: &Path) -> bool {
        if node.path == target && node.is_dir {
            if !node.expanded && node.children.is_empty() {
                node.reload_children();
            } else {
                node.expanded = !node.expanded;
            }
            return true;
        }
        if node.is_dir && target.starts_with(&node.path) {
            for child in &mut node.children {
                if FileNode::toggle(child, target) {
                    return true;
                }
            }
        }
        false
    }
}

/// The rows the tree panel shows, shared by rendering and key handling so
/// selection indices always refer to the same list.
///
/// With an empty `query` this is the expanded tree. With a query it is a flat
/// list of files anywhere under the root whose path contains the query
/// (case-insensitive) — including files inside collapsed folders — with
/// Markdown files first and shorter paths before longer ones.
pub fn tree_rows(root: &FileNode, query: &str) -> Vec<FileNode> {
    if query.is_empty() {
        let mut refs = Vec::new();
        FileNode::visible_nodes(root, &mut refs);
        return refs.into_iter().cloned().collect();
    }
    let q = query.to_lowercase();
    let mut hits: Vec<FileNode> = Vec::new();
    collect_matches(&root.path, &root.path, &q, 0, &mut hits);
    hits.sort_by_key(|n| (!is_markdown(&n.name), n.name.len(), n.name.to_lowercase()));
    hits.truncate(200);
    hits
}

fn collect_matches(root: &Path, dir: &Path, q: &str, depth: usize, out: &mut Vec<FileNode>) {
    if depth > 12 || out.len() >= 2000 {
        return;
    }
    let Some(children) = read_dir_sorted(dir) else {
        return;
    };
    for child in children {
        if child.is_dir {
            collect_matches(root, &child.path, q, depth + 1, out);
        } else {
            let rel = child
                .path
                .strip_prefix(root)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| child.name.clone());
            if rel.to_lowercase().contains(q) {
                out.push(FileNode { name: rel, ..child });
            }
        }
    }
}

/// Lists `dir` sorted directories-first then alphabetically, skipping hidden
/// entries (unless [`show_hidden`]) and common build/VCS noise.
fn read_dir_sorted(dir: &Path) -> Option<Vec<FileNode>> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut nodes: Vec<(bool, String, PathBuf)> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            // `.git` and `.DS_Store` are never useful to browse.
            if name.starts_with('.') && (!show_hidden() || matches!(name.as_str(), ".git" | ".DS_Store")) {
                return None;
            }
            let ft = e.file_type().ok()?;
            let is_dir = ft.is_dir() || ft.is_symlink() && e.path().is_dir();
            if !is_dir && is_noise(&name) {
                return None;
            }
            if is_dir && is_noise_dir(&name) {
                return None;
            }
            Some((is_dir, name, e.path()))
        })
        .collect();
    nodes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    Some(
        nodes
            .into_iter()
            .map(|(is_dir, name, path)| FileNode {
                name,
                path,
                is_dir,
                expanded: false,
                children: Vec::new(),
            })
            .collect(),
    )
}

fn is_noise(name: &str) -> bool {
    matches!(
        name,
        "node_modules" | "target" | "dist" | "build" | "__pycache__" | ".DS_Store"
    )
}

fn is_noise_dir(name: &str) -> bool {
    matches!(name, "node_modules" | "target" | "build")
}

/// What git says about one entry of the tree, for the markers shown while
/// the diff view is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Modified,
    Added,
    Untracked,
    Deleted,
    Renamed,
    /// A folder with changes somewhere inside.
    Folder,
}

impl Mark {
    fn glyph(self) -> &'static str {
        match self {
            Mark::Modified => "M",
            Mark::Added => "A",
            Mark::Untracked => "U",
            Mark::Deleted => "D",
            Mark::Renamed => "R",
            Mark::Folder => "•",
        }
    }

    fn color(self) -> Color {
        match self {
            Mark::Modified | Mark::Folder => theme::yellow(),
            Mark::Added | Mark::Untracked => theme::green(),
            Mark::Deleted => theme::red(),
            Mark::Renamed => theme::cyan(),
        }
    }
}

/// Git change markers for everything under `root`, keyed by absolute path:
/// changed files get their status, and every folder between them and `root`
/// gets [`Mark::Folder`]. Empty outside a repository.
pub fn change_marks(root: &Path) -> HashMap<PathBuf, Mark> {
    let mut marks = HashMap::new();
    let Ok(changes) = crate::diff::changes(root) else {
        return marks;
    };
    for change in changes {
        // The working-tree letter wins: it is what the file looks like now.
        let letter = if change.unstaged != ' ' { change.unstaged } else { change.staged };
        let mark = match letter {
            '?' => Mark::Untracked,
            'A' => Mark::Added,
            'D' => Mark::Deleted,
            'R' | 'C' => Mark::Renamed,
            _ => Mark::Modified,
        };
        let path = root.join(&change.rel);
        let mut dir = path.parent();
        while let Some(d) = dir {
            if !d.starts_with(root) || d == root {
                break;
            }
            marks.insert(d.to_path_buf(), Mark::Folder);
            dir = d.parent();
        }
        marks.insert(path, mark);
    }
    marks
}

/// Properties for the [`FileTreePanel`] component.
#[derive(Default, Props)]
pub struct FileTreePanelProps {
    /// Flattened list of currently visible nodes (rendered top to bottom).
    pub visible: Vec<FileNode>,
    /// Index of the highlighted row within `visible`.
    pub selected: usize,
    /// Panel width in columns.
    pub width: u32,
    /// Path of the currently open file (highlighted differently from cursor).
    pub current_file: Option<std::path::PathBuf>,
    /// Current search filter string.
    pub search_query: String,
    /// Whether the tree is in search-input mode.
    pub is_searching: bool,
    /// Panel height in rows (used to keep the selection scrolled into view).
    pub height: u32,
    /// Whether the explorer has keyboard focus (vs. the document).
    pub focused: bool,
    /// Git change markers by path (filled while the diff view is open).
    pub marks: HashMap<PathBuf, Mark>,
}

/// Collapsible left-side file explorer: folder tree with ▸/▾ indicators and a
/// highlighted selected row.
#[component]
pub fn FileTreePanel(props: &FileTreePanelProps) -> impl Into<AnyElement<'static>> {
    use unicode_width::UnicodeWidthStr;

    // Rows available for the list: total minus header (2) and footer (2).
    let list_rows = props.height.saturating_sub(4).max(1) as usize;
    let total = props.visible.len();
    // Keep the selection inside the window, scrolling as little as needed and
    // keeping a few rows of context below it.
    let first = if total <= list_rows {
        0
    } else {
        let margin = 3.min(list_rows / 3);
        let ideal_bottom = (props.selected + margin + 1).min(total);
        ideal_bottom.saturating_sub(list_rows).min(props.selected.saturating_sub(margin))
    };
    let last = (first + list_rows).min(total);
    // Inner width: panel minus right divider and left padding.
    let inner = props.width.saturating_sub(2) as usize;

    let root_name = props.visible.first().map(|n| n.name.clone()).unwrap_or_default();
    let footer: Vec<(String, String)> = if !props.focused {
        vec![("^h".into(), "focus explorer".into())]
    } else if props.is_searching {
        vec![("esc".into(), "cancel".into()), ("↵".into(), "done".into())]
    } else if !props.search_query.is_empty() {
        vec![("esc".into(), "clear".into()), ("↵".into(), "open".into()), ("\\".into(), "hide".into())]
    } else {
        vec![("↵".into(), "open".into()), ("/".into(), "filter".into()), (".".into(), "hidden".into())]
    };
    let hidden_shown = show_hidden();

    element! {
        View(
            width: props.width,
            height: 100pct,
            flex_direction: FlexDirection::Column,
            border_style: BorderStyle::Single,
            border_edges: Edges::Right,
            border_color: theme::border(),
            background_color: theme::dark_bg(),
        ) {
            // Header: workspace name, or the live filter while searching.
            View(height: 2, padding_left: 2, flex_direction: FlexDirection::Column) {
                #(if props.is_searching || !props.search_query.is_empty() {
                    element! {
                        View(flex_direction: FlexDirection::Row) {
                            Text(content: "/ ", color: theme::yellow(), weight: Weight::Bold)
                            Text(content: props.search_query.clone(), color: theme::fg())
                            #(props.is_searching.then(|| element! {
                                View(background_color: theme::yellow(), width: 1) { Text(content: " ") }
                            }.into_any()))
                        }
                    }.into_any()
                } else {
                    element! {
                        View(flex_direction: FlexDirection::Row, overflow: Overflow::Hidden) {
                            Text(
                                content: root_name.to_uppercase(),
                                color: if props.focused { theme::blue() } else { theme::muted() },
                                weight: Weight::Bold,
                                wrap: TextWrap::NoWrap,
                            )
                            #(hidden_shown.then(|| element! {
                                Text(content: " · hidden shown", color: theme::comment(), wrap: TextWrap::NoWrap)
                            }.into_any()))
                        }
                    }.into_any()
                })
            }
            View(flex_grow: 1.0, flex_direction: FlexDirection::Column) {
                #(props.visible.iter().enumerate().skip(first).take(last - first).map(|(i, node)| {
                    let selected = i == props.selected;
                    let is_current = props.current_file.as_ref()
                        .map_or(false, |cf| *cf == node.path);
                    let depth = if props.search_query.is_empty() { depth_of(&props.visible, i) } else { 0 };
                    let indent = "  ".repeat(depth);
                    let icon = if node.is_dir {
                        if node.expanded { "▾ " } else { "▸ " }
                    } else if props.search_query.is_empty() {
                        "  "
                    } else {
                        ""
                    };
                    // Everything rivas can open reads at full strength;
                    // other binaries are dimmed.
                    let name = Path::new(&node.name);
                    let opens = !node.is_dir && (crate::filetype::is_picture(name) || matches!(
                        crate::filetype::kind_of(name),
                        crate::filetype::FileKind::Markdown | crate::filetype::FileKind::Text
                    ));
                    let mark = props.marks.get(&node.path).copied();
                    let color = if is_current {
                        theme::blue()
                    } else if let Some(m) = mark.filter(|m| *m != Mark::Folder) {
                        m.color()
                    } else if node.is_dir || opens {
                        theme::fg()
                    } else {
                        theme::comment()
                    };
                    // Truncate long names with an ellipsis instead of wrapping.
                    let budget = inner.saturating_sub(indent.len() + 2 + 1 + if mark.is_some() { 2 } else { 0 });
                    let name = if node.name.width() > budget && budget > 1 {
                        let mut out = String::new();
                        for ch in node.name.chars() {
                            if out.width() + 2 > budget { break; }
                            out.push(ch);
                        }
                        out.push('…');
                        out
                    } else {
                        node.name.clone()
                    };
                    element! {
                        // The selection bar is bright only while the
                        // explorer has focus, so it's clear where keys go.
                        View(height: 1, flex_direction: FlexDirection::Row, background_color: (selected && props.focused).then(theme::surface)) {
                            Text(content: if selected { "▌" } else { " " }, color: if props.focused { theme::blue() } else { theme::dark_grey() })
                            Text(content: format!(" {indent}"))
                            Text(content: icon, color: theme::muted())
                            Text(
                                content: name,
                                color: color,
                                weight: if node.is_dir || is_current { Weight::Bold } else { Weight::Normal },
                                wrap: TextWrap::NoWrap,
                            )
                            #(mark.map(|m| element! {
                                View(flex_grow: 1.0, justify_content: JustifyContent::End, padding_right: 1) {
                                    Text(content: m.glyph(), color: m.color(), weight: Weight::Bold)
                                }
                            }.into_any()))
                        }
                    }.into_any()
                }))
                #((total == 0 && !props.search_query.is_empty()).then(|| element! {
                    View(padding_left: 2) {
                        Text(content: "No matching files", color: theme::comment(), italic: true)
                    }
                }.into_any()))
            }
            // Footer: the three keys that matter here.
            View(height: 2, padding_left: 2, padding_top: 1, flex_direction: FlexDirection::Row) {
                #(footer.into_iter().map(|(key, label)| element! {
                    View(flex_direction: FlexDirection::Row, margin_right: 2) {
                        Text(content: key, color: theme::fg(), weight: Weight::Bold)
                        Text(content: format!(" {label}"), color: theme::comment())
                    }
                }.into_any()))
            }
        }
    }
    .into_any()
}

/// Whether a file is a Markdown document (ranked first in search results).
fn is_markdown(name: &str) -> bool {
    crate::filetype::is_markdown(Path::new(name))
}

/// Depth of a visible row = number of ancestor directories above it.
fn depth_of(visible: &[FileNode], idx: usize) -> usize {
    // Depth from path nesting relative to the root entry.
    let root_components = visible[0].path.components().count();
    visible[idx]
        .path
        .components()
        .count()
        .saturating_sub(root_components)
        .saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_changed_files_and_their_folders() {
        let dir = std::env::temp_dir().join(format!("rivas_marks_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docs/deep")).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join("kept.md"), "a\n").unwrap();
        std::fs::write(dir.join("docs/deep/note.md"), "a\n").unwrap();
        git(&["add", "."]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        std::fs::write(dir.join("docs/deep/note.md"), "b\n").unwrap();
        std::fs::write(dir.join("new.md"), "n\n").unwrap();

        let root = std::fs::canonicalize(&dir).unwrap();
        let marks = change_marks(&root);
        assert_eq!(marks.get(&root.join("docs/deep/note.md")), Some(&Mark::Modified));
        assert_eq!(marks.get(&root.join("new.md")), Some(&Mark::Untracked));
        assert_eq!(marks.get(&root.join("docs")), Some(&Mark::Folder));
        assert_eq!(marks.get(&root.join("docs/deep")), Some(&Mark::Folder));
        assert_eq!(marks.get(&root.join("kept.md")), None);
        assert_eq!(marks.get(&root), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
