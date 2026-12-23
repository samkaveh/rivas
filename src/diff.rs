//! Comparing two versions of a file.
//!
//! Each side of a comparison is a [`Side`]: the unsaved editor buffer, the
//! file on disk (working tree), the staged copy (git index), the file at any
//! git revision (commit, branch, tag, `HEAD~2`, …), the same or another path
//! at a revision (`main:docs/old.md`), or any other file. Any two sides can be
//! compared, in either order. The TUI and the browser share this module: it
//! loads both sides, diffs them line by line with word-level emphasis, and
//! lists the sides worth offering in a picker.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use similar::{Algorithm, ChangeTag, DiffOp, TextDiff};

/// One side of a comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Side {
    /// The text in the editor, including unsaved edits (TUI only).
    Buffer,
    /// The file as saved on disk.
    Worktree,
    /// The staged copy in the git index.
    Index,
    /// The file at a git revision; `path` (relative to the file's folder)
    /// names another file at that revision.
    Rev { rev: String, path: Option<String> },
    /// Another file on disk (relative paths are against the file's folder).
    File(PathBuf),
}

impl Side {
    /// Parses a side written the way the UI and URLs spell them:
    /// `buffer`, `worktree`, `index`, `file:<path>`, `<rev>` or `<rev>:<path>`.
    pub fn parse(spec: &str) -> Option<Side> {
        let s = spec.trim();
        if s.is_empty() {
            return None;
        }
        Some(match s.to_ascii_lowercase().as_str() {
            "buffer" | "editor" | "unsaved" => Side::Buffer,
            "worktree" | "working" | "work" | "disk" | "saved" => Side::Worktree,
            "index" | "staged" | "cached" | "stage" => Side::Index,
            _ => {
                if let Some(p) = s.strip_prefix("file:") {
                    if p.is_empty() {
                        return None;
                    }
                    Side::File(PathBuf::from(p))
                } else if let Some((rev, path)) = s.split_once(':') {
                    if rev.is_empty() || path.is_empty() {
                        return None;
                    }
                    Side::Rev {
                        rev: rev.to_string(),
                        path: Some(path.to_string()),
                    }
                } else {
                    Side::Rev {
                        rev: s.to_string(),
                        path: None,
                    }
                }
            }
        })
    }

    /// Like [`Side::parse`], but a bare word naming an existing file next to
    /// `file` (or under the current directory) means that file, so `:diff
    /// notes.md` compares against `notes.md` rather than a revision.
    pub fn resolve(spec: &str, file: &Path) -> Option<Side> {
        let side = Side::parse(spec)?;
        if let Side::Rev { rev, path: None } = &side {
            let dir = base_dir(file);
            if dir.join(rev).is_file() || Path::new(rev).is_file() {
                return Some(Side::File(PathBuf::from(rev)));
            }
        }
        Some(side)
    }

    /// The canonical spelling, accepted back by [`Side::parse`].
    pub fn spec(&self) -> String {
        match self {
            Side::Buffer => "buffer".into(),
            Side::Worktree => "worktree".into(),
            Side::Index => "index".into(),
            Side::Rev { rev, path: None } => rev.clone(),
            Side::Rev { rev, path: Some(p) } => format!("{rev}:{p}"),
            Side::File(p) => format!("file:{}", p.display()),
        }
    }

    /// How the side is named in headers.
    pub fn label(&self) -> String {
        match self {
            Side::Buffer => "Editor (unsaved)".into(),
            Side::Worktree => "Working tree".into(),
            Side::Index => "Staged (index)".into(),
            Side::Rev { rev, path: None } => rev.clone(),
            Side::Rev { rev, path: Some(p) } => format!("{p} @ {rev}"),
            Side::File(p) => p.display().to_string(),
        }
    }

    /// Checks a side that arrived from outside (a URL): no git option
    /// injection, and no path that climbs out of the file's folder tree.
    pub fn is_safe(&self) -> bool {
        let clean_path = |p: &str| {
            !p.starts_with('/')
                && !p.starts_with('\\')
                && !p.contains(':')
                && !Path::new(p)
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
        };
        match self {
            Side::Rev { rev, path } => {
                !rev.starts_with('-')
                    && !rev.chars().any(|c| c.is_whitespace() || c.is_control())
                    && path.as_deref().is_none_or(clean_path)
            }
            Side::File(p) => clean_path(&p.to_string_lossy()),
            _ => true,
        }
    }
}

/// What one side of a comparison holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// Text to diff.
    Text(String),
    /// The file doesn't exist on this side (not yet created, not tracked at
    /// that revision, deleted…): diffed as empty.
    Missing,
    /// Not text; carries the size in bytes.
    Binary(usize),
}

impl Content {
    fn from_bytes(bytes: Vec<u8>) -> Content {
        if crate::filetype::looks_like_text(&bytes) {
            Content::Text(
                String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()),
            )
        } else {
            Content::Binary(bytes.len())
        }
    }

    /// The text to diff (empty when missing).
    pub fn text(&self) -> Option<&str> {
        match self {
            Content::Text(t) => Some(t),
            Content::Missing => Some(""),
            Content::Binary(_) => None,
        }
    }
}

/// Folder that relative paths and git commands are resolved against.
fn base_dir(file: &Path) -> PathBuf {
    match file.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

fn file_name(file: &Path) -> String {
    file.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Loads one side of a comparison of `file`. `buffer` is the editor text.
pub fn load(side: &Side, file: &Path, buffer: Option<&str>) -> Result<Content, String> {
    let dir = base_dir(file);
    match side {
        Side::Buffer => buffer
            .map(|b| Content::Text(b.to_string()))
            .ok_or_else(|| "No editor buffer here".to_string()),
        Side::Worktree => read_disk(file),
        Side::File(p) => read_disk(&if p.is_absolute() {
            p.clone()
        } else {
            dir.join(p)
        }),
        Side::Index => git_blob(&dir, None, &format!("./{}", file_name(file))),
        Side::Rev { rev, path } => {
            let rel = match path {
                Some(p) if p.starts_with("./") || p.starts_with("../") => p.clone(),
                Some(p) => format!("./{p}"),
                None => format!("./{}", file_name(file)),
            };
            git_blob(&dir, Some(rev), &rel)
        }
    }
}

fn read_disk(path: &Path) -> Result<Content, String> {
    if path.is_dir() {
        return Err(format!("{} is a folder", path.display()));
    }
    match std::fs::read(path) {
        Ok(bytes) => Ok(Content::from_bytes(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Content::Missing),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Runs git in `dir` with a quiet, script-friendly setup.
fn git(dir: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        })
        .args([
            "--no-pager",
            "-c",
            "core.quotepath=off",
            "-c",
            "color.ui=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Can't run git: {e}"))
}

fn git_lines(dir: &Path, args: &[&str]) -> Vec<String> {
    match git(dir, args) {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether `dir` is inside a git work tree.
pub fn in_repo(dir: &Path) -> bool {
    git(dir, &["rev-parse", "--is-inside-work-tree"])
        .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"true"))
}

/// Reads `<rev>:<path>` (or `:<path>`, the index) from git.
fn git_blob(dir: &Path, rev: Option<&str>, path: &str) -> Result<Content, String> {
    if !in_repo(dir) {
        return Err("Not inside a git repository".into());
    }
    if let Some(rev) = rev {
        if rev.starts_with('-') {
            return Err(format!("Invalid revision '{rev}'"));
        }
    }
    let object = match rev {
        Some(r) => format!("{r}:{path}"),
        None => format!(":{path}"),
    };
    let exists = git(dir, &["cat-file", "-e", &object])?.status.success();
    if !exists {
        if let Some(r) = rev {
            let valid = git(
                dir,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{r}^{{commit}}"),
                ],
            )?
            .status
            .success();
            if !valid {
                return Err(format!("Unknown revision '{r}'"));
            }
        }
        return Ok(Content::Missing);
    }
    // `--filters` applies the same conversions as a checkout (line endings,
    // smudge filters), so a CRLF working copy doesn't differ on every line.
    let out = git(dir, &["cat-file", "--filters", &object])?;
    let out = if out.status.success() {
        out
    } else {
        git(dir, &["cat-file", "-p", &object])?
    };
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(Content::from_bytes(out.stdout))
}

// ── Choices for a picker ──────────────────────────────────────────────────────

/// A side offered in a picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Spelling for [`Side::parse`].
    pub spec: String,
    /// Main text.
    pub label: String,
    /// Secondary text (commit subject, age…).
    pub detail: String,
    /// Group heading.
    pub group: &'static str,
}

fn choice(
    spec: impl Into<String>,
    label: impl Into<String>,
    detail: impl Into<String>,
    group: &'static str,
) -> Choice {
    Choice {
        spec: spec.into(),
        label: label.into(),
        detail: detail.into(),
        group,
    }
}

/// Everything `file` can be compared with: its own versions first, then git
/// history (commits touching it, branches, tags) and the other files in its
/// folder. `with_buffer` adds the unsaved editor text.
pub fn choices(file: &Path, with_buffer: bool) -> Vec<Choice> {
    let dir = base_dir(file);
    let name = file_name(file);
    let mut out = Vec::new();
    const THIS: &str = "This file";
    if with_buffer {
        out.push(choice(
            "buffer",
            "Editor",
            "unsaved text in the editor",
            THIS,
        ));
    }
    out.push(choice("worktree", "Working tree", "saved on disk", THIS));
    let repo = in_repo(&dir);
    if repo {
        out.push(choice("index", "Staged", "git index", THIS));
        out.push(choice("HEAD", "HEAD", "last commit", THIS));
        out.push(choice("HEAD~1", "HEAD~1", "commit before last", THIS));

        let rel = format!("./{name}");
        for line in git_lines(
            &dir,
            &["log", "-n", "40", "--format=%h%x09%s%x09%cr", "--", &rel],
        ) {
            let mut parts = line.splitn(3, '\t');
            let hash = parts.next().unwrap_or_default();
            let subject = parts.next().unwrap_or_default();
            let when = parts.next().unwrap_or_default();
            out.push(choice(
                hash,
                hash,
                format!("{subject} · {when}"),
                "Commits touching this file",
            ));
        }
        let refs = |pattern: &str, sort: &str, count: &str| {
            git_lines(
                &dir,
                &[
                    "for-each-ref",
                    sort,
                    count,
                    "--format=%(refname:short)\t%(committerdate:relative)",
                    pattern,
                ],
            )
        };
        for line in refs("refs/heads", "--sort=-committerdate", "--count=40") {
            let (r, when) = line.split_once('\t').unwrap_or((&line, ""));
            out.push(choice(r, r, when, "Branches"));
        }
        for line in refs("refs/remotes", "--sort=-committerdate", "--count=30") {
            let (r, when) = line.split_once('\t').unwrap_or((&line, ""));
            // `origin/HEAD` shortens to plain `origin`; skip the alias.
            if !r.contains('/') {
                continue;
            }
            out.push(choice(r, r, when, "Remote branches"));
        }
        for line in refs("refs/tags", "--sort=-creatordate", "--count=30") {
            let (r, when) = line.split_once('\t').unwrap_or((&line, ""));
            out.push(choice(r, r, when, "Tags"));
        }
        if let Ok(out_stash) = git(&dir, &["rev-parse", "--verify", "--quiet", "refs/stash"]) {
            if out_stash.status.success() {
                out.push(choice("stash@{0}", "stash@{0}", "latest stash", "Stash"));
            }
        }
    }
    // Other files beside this one.
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let mut files: Vec<String> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| *n != name && !n.starts_with('.'))
            .filter(|n| crate::filetype::kind_of(Path::new(n)) != crate::filetype::FileKind::Image)
            .collect();
        files.sort();
        for f in files.into_iter().take(200) {
            out.push(choice(format!("file:{f}"), f, "", "Other files"));
        }
    }
    out
}

// ── Diffing ──────────────────────────────────────────────────────────────────

/// Whether a diff line is shared, only on the old side, or only on the new.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Removed,
    Added,
}

/// One line of a diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    /// 1-based line number on the old side.
    pub old_no: Option<usize>,
    /// 1-based line number on the new side.
    pub new_no: Option<usize>,
    /// The text, split into runs; `true` runs are the words that changed.
    pub segments: Vec<(bool, String)>,
}

impl DiffLine {
    /// The line's text without its line ending.
    pub fn text(&self) -> String {
        self.segments.iter().map(|(_, s)| s.as_str()).collect()
    }
}

/// A block of changes with the context around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: usize,
    pub old_len: usize,
    pub new_start: usize,
    pub new_len: usize,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    /// The unified-diff header, e.g. `@@ -3,7 +3,8 @@`.
    pub fn header(&self) -> String {
        // An empty range starts *before* its first line, as in `diff -u`.
        let start = |s: usize, len: usize| if len == 0 { s } else { s + 1 };
        format!(
            "@@ -{},{} +{},{} @@",
            start(self.old_start, self.old_len),
            self.old_len,
            start(self.new_start, self.new_len),
            self.new_len
        )
    }
}

/// The differences between two texts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub hunks: Vec<Hunk>,
    pub added: usize,
    pub removed: usize,
}

impl FileDiff {
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty()
    }
}

/// Word-level emphasis is skipped for inputs this large.
const INLINE_LIMIT: usize = 4 * 1024 * 1024;

/// Diffs `old` against `new`, keeping `context` unchanged lines around each
/// change (`None` keeps the whole file in one hunk).
pub fn diff_text(old: &str, new: &str, context: Option<usize>) -> FileDiff {
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Patience)
        .timeout(Duration::from_secs(2))
        .diff_lines(old, new);
    let n = context.unwrap_or(usize::MAX / 4);
    let inline = old.len() + new.len() <= INLINE_LIMIT;
    let mut out = FileDiff::default();
    for group in diff.grouped_ops(n) {
        if group.iter().all(|op| matches!(op, DiffOp::Equal { .. })) {
            continue;
        }
        let (first, last) = (&group[0], &group[group.len() - 1]);
        let mut hunk = Hunk {
            old_start: first.old_range().start,
            old_len: last.old_range().end - first.old_range().start,
            new_start: first.new_range().start,
            new_len: last.new_range().end - first.new_range().start,
            lines: Vec::new(),
        };
        for op in &group {
            let mut push = |tag: ChangeTag,
                            oi: Option<usize>,
                            ni: Option<usize>,
                            segments: Vec<(bool, String)>| {
                let kind = match tag {
                    ChangeTag::Equal => LineKind::Context,
                    ChangeTag::Delete => LineKind::Removed,
                    ChangeTag::Insert => LineKind::Added,
                };
                match kind {
                    LineKind::Added => out.added += 1,
                    LineKind::Removed => out.removed += 1,
                    LineKind::Context => {}
                }
                hunk.lines.push(DiffLine {
                    kind,
                    old_no: oi.map(|i| i + 1),
                    new_no: ni.map(|i| i + 1),
                    segments: strip_eol(segments),
                });
            };
            if inline {
                for ch in diff.iter_inline_changes(op) {
                    let segs = ch
                        .iter_strings_lossy()
                        .map(|(e, s)| (e, s.into_owned()))
                        .collect();
                    push(ch.tag(), ch.old_index(), ch.new_index(), segs);
                }
            } else {
                for ch in diff.iter_changes(op) {
                    push(
                        ch.tag(),
                        ch.old_index(),
                        ch.new_index(),
                        vec![(false, ch.to_string_lossy().into_owned())],
                    );
                }
            }
        }
        out.hunks.push(hunk);
    }
    out
}

/// Removes the line ending from the end of a line's runs and drops empty runs.
fn strip_eol(mut segs: Vec<(bool, String)>) -> Vec<(bool, String)> {
    while let Some((_, last)) = segs.last_mut() {
        let trimmed = last.trim_end_matches(['\n', '\r']).len();
        let all_eol = trimmed == 0;
        last.truncate(trimmed);
        if all_eol {
            segs.pop();
        } else {
            break;
        }
    }
    segs.retain(|(_, s)| !s.is_empty());
    // A line that only changed in emphasis-free whitespace keeps its text.
    segs
}

/// Pairs up a hunk's lines for a side-by-side view: indices into
/// `lines` for the left (old) and right (new) column. Removed lines sit next
/// to the added lines that replaced them.
pub fn split_rows(lines: &[DiffLine]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind == LineKind::Context {
            rows.push((Some(i), Some(i)));
            i += 1;
            continue;
        }
        let del_start = i;
        while i < lines.len() && lines[i].kind == LineKind::Removed {
            i += 1;
        }
        let add_start = i;
        while i < lines.len() && lines[i].kind == LineKind::Added {
            i += 1;
        }
        let (dels, adds) = (add_start - del_start, i - add_start);
        for k in 0..dels.max(adds) {
            rows.push((
                (k < dels).then_some(del_start + k),
                (k < adds).then_some(add_start + k),
            ));
        }
    }
    rows
}

/// A whole comparison: both sides loaded and diffed.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub a: Side,
    pub b: Side,
    pub old: Result<Content, String>,
    pub new: Result<Content, String>,
    /// The diff, when both sides are text.
    pub diff: Option<FileDiff>,
}

impl Comparison {
    /// Why there is no diff to show, if there isn't one.
    pub fn problem(&self) -> Option<String> {
        for (side, content) in [(&self.a, &self.old), (&self.b, &self.new)] {
            match content {
                Err(e) => return Some(format!("{}: {e}", side.label())),
                Ok(Content::Binary(n)) => {
                    return Some(format!(
                        "{} is a binary file ({n} bytes); it can't be compared as text",
                        side.label()
                    ));
                }
                _ => {}
            }
        }
        None
    }

    /// One-line summary such as `+3 −1 in 2 hunks` or `No differences`.
    pub fn summary(&self) -> String {
        match (&self.diff, &self.old, &self.new) {
            (Some(_), Ok(Content::Missing), Ok(Content::Missing)) => "Missing on both sides".into(),
            (Some(d), _, _) if d.is_empty() => "No differences".into(),
            (Some(d), _, _) => {
                let n = d.hunks.len();
                let mut s = format!(
                    "+{} −{} in {n} {}",
                    d.added,
                    d.removed,
                    if n == 1 { "hunk" } else { "hunks" }
                );
                if matches!(self.old, Ok(Content::Missing)) {
                    s.push_str(&format!(" · missing in {}", self.a.label()));
                } else if matches!(self.new, Ok(Content::Missing)) {
                    s.push_str(&format!(" · missing in {}", self.b.label()));
                }
                s
            }
            _ => self.problem().unwrap_or_default(),
        }
    }

    /// The comparison as a unified patch.
    pub fn patch(&self, name: &str) -> String {
        let Some(diff) = &self.diff else {
            return self.problem().unwrap_or_default();
        };
        let mut out = format!(
            "--- {name} ({})\n+++ {name} ({})\n",
            self.a.label(),
            self.b.label()
        );
        for h in &diff.hunks {
            out.push_str(&h.header());
            out.push('\n');
            for l in &h.lines {
                out.push(match l.kind {
                    LineKind::Context => ' ',
                    LineKind::Removed => '-',
                    LineKind::Added => '+',
                });
                out.push_str(&l.text());
                out.push('\n');
            }
        }
        out
    }
}

/// Loads sides `a` (old) and `b` (new) of `file` and diffs them.
pub fn compare(
    file: &Path,
    buffer: Option<&str>,
    a: &Side,
    b: &Side,
    context: Option<usize>,
) -> Comparison {
    let old = load(a, file, buffer);
    let new = load(b, file, buffer);
    let diff = match (&old, &new) {
        (Ok(o), Ok(n)) => match (o.text(), n.text()) {
            (Some(o), Some(n)) => Some(diff_text(o, n, context)),
            _ => None,
        },
        _ => None,
    };
    Comparison {
        a: a.clone(),
        b: b.clone(),
        old,
        new,
        diff,
    }
}

/// The comparison a diff view opens with: the last commit against the
/// current text, or, outside git (or for a file git doesn't track), the
/// saved file against the editor.
pub fn default_sides(file: &Path, has_buffer: bool) -> (Side, Side) {
    let current = if has_buffer {
        Side::Buffer
    } else {
        Side::Worktree
    };
    let dir = base_dir(file);
    let tracked = in_repo(&dir)
        && git(
            &dir,
            &[
                "ls-files",
                "--error-unmatch",
                "--",
                &format!("./{}", file_name(file)),
            ],
        )
        .is_ok_and(|o| o.status.success());
    if tracked {
        (
            Side::Rev {
                rev: "HEAD".into(),
                path: None,
            },
            current,
        )
    } else if has_buffer {
        (Side::Worktree, Side::Buffer)
    } else {
        (Side::Index, Side::Worktree)
    }
}

// ── Working-tree status ──────────────────────────────────────────────────────

/// A file git reports as changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// Path relative to the folder the status was taken in.
    pub rel: String,
    /// Index status letter (`M`, `A`, `D`, `R`, `?`, ` `…).
    pub staged: char,
    /// Working-tree status letter.
    pub unstaged: char,
}

/// Files changed under `dir` (`git status`), relative to `dir`.
pub fn changes(dir: &Path) -> Result<Vec<Change>, String> {
    if !in_repo(dir) {
        return Err("Not inside a git repository".into());
    }
    let top = git_lines(dir, &["rev-parse", "--show-toplevel"])
        .into_iter()
        .next()
        .unwrap_or_default();
    let top = std::fs::canonicalize(&top).unwrap_or_else(|_| PathBuf::from(&top));
    let here = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let out = git(
        dir,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--",
            ".",
        ],
    )?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let raw = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut fields = raw.split('\0');
    let mut list = Vec::new();
    while let Some(entry) = fields.next() {
        if entry.len() < 4 {
            continue;
        }
        let mut chars = entry.chars();
        let staged = chars.next().unwrap_or(' ');
        let unstaged = chars.next().unwrap_or(' ');
        let path = &entry[3..];
        // Renames and copies carry the original path as the next field.
        if matches!(staged, 'R' | 'C') {
            fields.next();
        }
        let abs = top.join(path);
        let Ok(rel) = abs.strip_prefix(&here) else {
            continue;
        };
        list.push(Change {
            rel: rel.to_string_lossy().replace('\\', "/"),
            staged,
            unstaged,
        });
    }
    list.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(list)
}

/// The changed file after (or before) `current` among those under `dir`,
/// wrapping around. Deleted files are skipped (there is nothing to open), and
/// so are pictures (there are no lines to compare).
pub fn adjacent_change(dir: &Path, current: &Path, forward: bool) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let current = std::fs::canonicalize(current).unwrap_or_else(|_| current.to_path_buf());
    let files: Vec<PathBuf> = changes(&root)?
        .into_iter()
        .map(|c| root.join(c.rel))
        .filter(|p| p.is_file() && !crate::filetype::is_picture(p))
        .collect();
    // `changes` is sorted by path, so an unchanged `current` still has a
    // well-defined neighbour on each side.
    let rel = |p: &Path| p.strip_prefix(&root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let here = rel(&current);
    let found = if forward {
        files.iter().find(|p| rel(p) > here).or_else(|| files.first())
    } else {
        files.iter().rev().find(|p| rel(p) < here).or_else(|| files.last())
    };
    found
        .filter(|p| **p != current)
        .cloned()
        .ok_or_else(|| "No other changed files".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_through_changed_files_and_wraps() {
        let dir = std::env::temp_dir().join(format!("rivas_adjacent_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(git(&dir, &["init", "-q"]).unwrap().status.success());
        for name in ["a.md", "b.md", "c.md"] {
            std::fs::write(dir.join(name), "x\n").unwrap();
        }
        let root = std::fs::canonicalize(&dir).unwrap();
        let next = |from: &str, forward| adjacent_change(&dir, &dir.join(from), forward).unwrap();
        assert_eq!(next("a.md", true), root.join("b.md"));
        assert_eq!(next("c.md", true), root.join("a.md"));
        assert_eq!(next("a.md", false), root.join("c.md"));
        std::fs::remove_file(dir.join("b.md")).unwrap();
        std::fs::remove_file(dir.join("c.md")).unwrap();
        assert!(adjacent_change(&dir, &dir.join("a.md"), true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_and_spells_sides() {
        assert_eq!(Side::parse("buffer"), Some(Side::Buffer));
        assert_eq!(Side::parse("Staged"), Some(Side::Index));
        assert_eq!(Side::parse("disk"), Some(Side::Worktree));
        assert_eq!(
            Side::parse("HEAD~2"),
            Some(Side::Rev {
                rev: "HEAD~2".into(),
                path: None
            })
        );
        assert_eq!(
            Side::parse("main:docs/a.md"),
            Some(Side::Rev {
                rev: "main".into(),
                path: Some("docs/a.md".into())
            })
        );
        assert_eq!(
            Side::parse("file:../x.md"),
            Some(Side::File("../x.md".into()))
        );
        assert_eq!(Side::parse(""), None);
        assert_eq!(Side::parse(":x"), None);
        for spec in [
            "buffer",
            "worktree",
            "index",
            "HEAD",
            "v1.0:a/b.md",
            "file:notes.md",
        ] {
            assert_eq!(Side::parse(spec).unwrap().spec(), spec);
        }
    }

    #[test]
    fn rejects_unsafe_sides_from_urls() {
        assert!(!Side::parse("--output=x").unwrap().is_safe());
        assert!(!Side::parse("file:../secret").unwrap().is_safe());
        assert!(!Side::parse("file:/etc/passwd").unwrap().is_safe());
        assert!(!Side::parse("HEAD:../x").unwrap().is_safe());
        assert!(Side::parse("HEAD:docs/x.md").unwrap().is_safe());
        assert!(Side::parse("file:sub/x.md").unwrap().is_safe());
    }

    #[test]
    fn diffs_with_context_and_word_emphasis() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nb\nc\nD!\ne\nf\ng\nh\ni\n";
        let d = diff_text(old, new, Some(1));
        assert_eq!((d.added, d.removed), (2, 1));
        assert_eq!(d.hunks.len(), 2);
        let h = &d.hunks[0];
        assert_eq!(h.header(), "@@ -3,3 +3,3 @@");
        let kinds: Vec<_> = h.lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [
                LineKind::Context,
                LineKind::Removed,
                LineKind::Added,
                LineKind::Context
            ]
        );
        assert_eq!(h.lines[1].text(), "d");
        assert_eq!(h.lines[2].text(), "D!");
        assert_eq!(h.lines[2].old_no, None);
        assert_eq!(h.lines[2].new_no, Some(4));
        assert!(h.lines[2].segments.iter().any(|(e, _)| *e));
        assert_eq!(d.hunks[1].lines.last().unwrap().text(), "i");
    }

    #[test]
    fn whole_file_context_is_one_hunk() {
        let d = diff_text("a\nb\nc\nd\ne\nf\ng\n", "a\nX\nc\nd\ne\nf\nY\n", None);
        assert_eq!(d.hunks.len(), 1);
        assert_eq!(d.hunks[0].lines.len(), 9);
        assert!(diff_text("same\n", "same\n", None).is_empty());
    }

    #[test]
    fn missing_side_is_all_added() {
        let d = diff_text("", "x\ny\n", Some(3));
        assert_eq!(d.hunks[0].header(), "@@ -0,0 +1,2 @@");
        assert_eq!(d.added, 2);
    }

    #[test]
    fn split_rows_pair_replacements() {
        let d = diff_text("a\nb\nc\nz\n", "a\nB\nC\nD\nz\n", Some(3));
        let rows = split_rows(&d.hunks[0].lines);
        let lines = &d.hunks[0].lines;
        let show = |i: Option<usize>| i.map(|i| lines[i].text()).unwrap_or_default();
        let pairs: Vec<_> = rows.iter().map(|(l, r)| (show(*l), show(*r))).collect();
        assert_eq!(
            pairs,
            [("a", "a"), ("b", "B"), ("c", "C"), ("", "D"), ("z", "z")]
                .map(|(a, b)| (a.to_string(), b.to_string()))
        );
    }

    #[test]
    fn loads_files_and_reports_missing() {
        let dir = std::env::temp_dir().join(format!("rivas_diff_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.md");
        std::fs::write(&a, "one\n").unwrap();
        std::fs::write(dir.join("b.md"), "two\n").unwrap();
        let c = compare(
            &a,
            Some("one\nmore\n"),
            &Side::Worktree,
            &Side::Buffer,
            Some(3),
        );
        assert_eq!(c.summary(), "+1 −0 in 1 hunk");
        let c = compare(
            &a,
            None,
            &Side::Worktree,
            &Side::resolve("b.md", &a).unwrap(),
            Some(3),
        );
        assert_eq!(c.diff.unwrap().added, 1);
        let c = compare(
            &a,
            None,
            &Side::File("nope.md".into()),
            &Side::Worktree,
            Some(3),
        );
        assert!(c.summary().contains("missing in nope.md"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
