//! Searching the contents of every text file in a folder, shared by the
//! terminal's search view and the browser's search dialog.
//!
//! Files are visited the way ripgrep does: hidden files and everything
//! `.gitignore` excludes are skipped, as are binaries. Results come in path
//! order no matter which thread found them first.
//!
//! Replacing works on the lines a search listed: [`replace_in_file`] changes
//! a file only while each of them still reads the way it did then.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use regex::{Captures, Regex, RegexBuilder};

use crate::filetype::{FileKind, kind_of, looks_like_text};

/// Files larger than this are skipped: they are data, not documents.
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024;
/// Files searched between two progress reports.
const BATCH: usize = 256;
/// Longest excerpt of a line, in characters.
const EXCERPT_CHARS: usize = 240;
/// Characters kept before the first match when the line start is cut off.
const EXCERPT_LEAD: usize = 40;

/// One matching line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// Full path of the file.
    pub path: PathBuf,
    /// Path relative to the searched folder, with `/` separators.
    pub rel: String,
    /// 0-based line number.
    pub line: usize,
    /// 0-based column of the first match, in characters.
    pub col: usize,
    /// The text of the first match.
    pub matched: String,
    /// The line for display: without indentation, and cut around the match
    /// when it is long.
    pub excerpt: String,
    /// Byte ranges of the matches within `excerpt`.
    pub ranges: Vec<(usize, usize)>,
    /// [`fingerprint`] of the whole line, to notice when it has changed.
    pub check: u64,
    /// What each match on the line would become, when replacing. The first
    /// ones belong to `ranges`; matches cut off the excerpt follow.
    pub replacements: Vec<String>,
}

impl Hit {
    /// The excerpt in pieces: `(is_match, text)`.
    pub fn segments(&self) -> Vec<(bool, &str)> {
        let mut out = Vec::new();
        let mut at = 0;
        for &(a, b) in &self.ranges {
            if a > at {
                out.push((false, &self.excerpt[at..a]));
            }
            out.push((true, &self.excerpt[a..b]));
            at = b;
        }
        if at < self.excerpt.len() {
            out.push((false, &self.excerpt[at..]));
        }
        out
    }
}

/// What a search found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Results {
    /// Matching lines, in path order.
    pub hits: Vec<Hit>,
    /// Whether the search stopped at the limit, so there may be more.
    pub truncated: bool,
}

impl Results {
    /// Number of files with a match.
    pub fn file_count(&self) -> usize {
        self.hits.chunk_by(|a, b| a.path == b.path).count()
    }

    /// `"12 matches in 3 files"`, counting matching lines.
    pub fn summary(&self) -> String {
        let (n, files) = (self.hits.len(), self.file_count());
        format!(
            "{n}{} {} in {files} {}",
            if self.truncated { "+" } else { "" },
            if n == 1 { "match" } else { "matches" },
            if files == 1 { "file" } else { "files" },
        )
    }
}

/// Where and how to search.
pub struct Scope<'a> {
    /// The folder to search.
    pub root: &'a Path,
    /// Include hidden (dot) files.
    pub hidden: bool,
    /// Stop after this many matching lines.
    pub limit: usize,
    /// A file whose text in the editor replaces what is on disk, so unsaved
    /// edits are found and line numbers fit.
    pub open: Option<(PathBuf, String)>,
    /// Also work out what matches would be replaced with.
    pub replace: Option<&'a Replacement>,
}

/// What to replace matches with.
#[derive(Clone, Debug)]
pub struct Replacement {
    pattern: Regex,
    text: String,
    regex: bool,
}

impl Replacement {
    /// Replaces matches of `query` with `text`. With `regex`, `$1` or
    /// `${name}` in it stand for the pattern's groups.
    pub fn new(query: &str, regex: bool, text: &str) -> Result<Self, String> {
        Ok(Replacement { pattern: compile(query, regex)?, text: text.to_string(), regex })
    }

    fn expand(&self, captures: &Captures) -> String {
        if !self.regex {
            return self.text.clone();
        }
        let mut out = String::new();
        captures.expand(&self.text, &mut out);
        out
    }

    /// Byte range and new text of every match on `line`, leaving out empty
    /// matches just like the search does.
    fn on_line(&self, line: &str) -> Vec<(std::ops::Range<usize>, String)> {
        self.pattern
            .captures_iter(line)
            .filter(|c| !c[0].is_empty())
            .map(|c| (c.get(0).map_or(0..0, |m| m.range()), self.expand(&c)))
            .collect()
    }
}

/// Identifies the text of a line.
fn fingerprint(line: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    line.hash(&mut hasher);
    hasher.finish()
}

/// `text` with the matches on the given lines (number and
/// [check](Hit::check)) replaced, and how many there were. Line endings stay.
/// `None` if any of the lines has changed.
pub fn replace_lines(text: &str, lines: &[(usize, u64)], with: &Replacement) -> Option<(String, usize)> {
    let wanted: std::collections::BTreeMap<usize, u64> = lines.iter().copied().collect();
    let mut out = String::with_capacity(text.len());
    let (mut count, mut seen) = (0, 0);
    for (i, whole) in text.split_inclusive('\n').enumerate() {
        let Some(check) = wanted.get(&i) else {
            out.push_str(whole);
            continue;
        };
        let line = whole.lines().next().unwrap_or_default();
        if fingerprint(line) != *check {
            return None;
        }
        seen += 1;
        let mut at = 0;
        for (range, new) in with.on_line(line) {
            out.push_str(&line[at..range.start]);
            out.push_str(&new);
            at = range.end;
            count += 1;
        }
        out.push_str(&whole[at..]);
    }
    (seen == wanted.len()).then_some((out, count))
}

/// [`replace_lines`] on the file at `path`. Returns the number of matches
/// replaced, or why the file was left alone.
pub fn replace_in_file(path: &Path, lines: &[(usize, u64)], with: &Replacement) -> Result<usize, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let (new, count) = replace_lines(&text, lines, with).ok_or(CHANGED)?;
    if new != text {
        std::fs::write(path, new).map_err(|e| e.to_string())?;
    }
    Ok(count)
}

/// Why a file is skipped when a listed line no longer reads the same.
pub const CHANGED: &str = "changed since the search";

/// The outcome of replacing in several files.
#[derive(Debug, Default)]
pub struct Replaced {
    matches: usize,
    files: usize,
    /// Files left alone, with the reason.
    skipped: Vec<String>,
}

impl Replaced {
    /// Notes the outcome for the file shown as `rel`.
    pub fn add(&mut self, rel: &str, outcome: Result<usize, String>) {
        match outcome {
            Ok(n) => {
                self.matches += n;
                self.files += 1;
            }
            Err(why) => self.skipped.push(format!("{rel} ({why})")),
        }
    }

    /// Whether some file was left alone.
    pub fn incomplete(&self) -> bool {
        !self.skipped.is_empty()
    }

    /// `"Replaced 5 matches in 2 files"`, and what was skipped.
    pub fn summary(&self) -> String {
        let mut out = format!("Replaced {}", count_text(self.matches, self.files));
        if self.incomplete() {
            out += &format!(" · skipped {}", self.skipped.join(", "));
        }
        out
    }
}

/// `"1 match in 1 file"`.
pub fn count_text(matches: usize, files: usize) -> String {
    format!(
        "{matches} {} in {files} {}",
        if matches == 1 { "match" } else { "matches" },
        if files == 1 { "file" } else { "files" },
    )
}

/// Compiles what the user typed. Plain text unless `regex` is set. Lowercase
/// queries match any case; an uppercase letter makes them case-sensitive.
pub fn compile(query: &str, regex: bool) -> Result<Regex, String> {
    let pattern = if regex { query.to_string() } else { regex::escape(query) };
    RegexBuilder::new(&pattern)
        .case_insensitive(!has_uppercase(query, regex))
        .build()
        .map_err(|e| {
            // The last line says what is wrong; the others draw the position.
            let text = e.to_string();
            let last = text.lines().last().unwrap_or_default();
            last.trim_start_matches("error: ").to_string()
        })
}

/// Whether `query` has an uppercase letter to match. In a regex, the letter
/// after a backslash (`\S`, `\W`) is a class, not text.
fn has_uppercase(query: &str, regex: bool) -> bool {
    let mut chars = query.chars();
    while let Some(c) = chars.next() {
        if regex && c == '\\' {
            chars.next();
        } else if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// Folders nobody means to search, even outside a git repository.
fn is_noise_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "node_modules" | "target" | "build" | "dist" | "__pycache__" | "venv" | ".venv"
    )
}

/// The files to search under `scope.root`, in path order.
fn files(scope: &Scope) -> impl Iterator<Item = PathBuf> + use<> {
    ignore::WalkBuilder::new(scope.root)
        .hidden(!scope.hidden)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|e| {
            // The searched folder itself may have any name.
            e.depth() == 0
                || !(e.file_type().is_some_and(|t| t.is_dir()) && is_noise_dir(&e.file_name().to_string_lossy()))
        })
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
        .filter(|p| matches!(kind_of(p), FileKind::Markdown | FileKind::Text))
}

/// Searches `scope` for `pattern`. `progress` gets the results so far after
/// every batch of files that added some. Returns `None` once `cancelled`
/// says so.
pub fn run(
    scope: &Scope,
    pattern: &Regex,
    cancelled: impl Fn() -> bool + Sync,
    mut progress: impl FnMut(&Results),
) -> Option<Results> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let mut results = Results::default();
    let mut files = files(scope);
    loop {
        if cancelled() {
            return None;
        }
        let batch: Vec<PathBuf> = files.by_ref().take(BATCH).collect();
        if batch.is_empty() {
            return Some(results);
        }
        let next = AtomicUsize::new(0);
        let mut found: Vec<(usize, Vec<Hit>)> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..threads.min(batch.len()))
                .map(|_| {
                    s.spawn(|| {
                        let mut mine = Vec::new();
                        loop {
                            let at = next.fetch_add(1, Ordering::Relaxed);
                            let Some(path) = batch.get(at).filter(|_| !cancelled()) else {
                                return mine;
                            };
                            let hits = search_file(scope, path, pattern);
                            if !hits.is_empty() {
                                mine.push((at, hits));
                            }
                        }
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
        });
        if cancelled() {
            return None;
        }
        if found.is_empty() {
            continue;
        }
        found.sort_by_key(|(at, _)| *at);
        results.hits.extend(found.into_iter().flat_map(|(_, hits)| hits));
        if results.hits.len() > scope.limit {
            results.hits.truncate(scope.limit);
            results.truncated = true;
            return Some(results);
        }
        progress(&results);
    }
}

/// The matching lines of one file, at most one more than the limit.
fn search_file(scope: &Scope, path: &Path, pattern: &Regex) -> Vec<Hit> {
    let on_disk;
    let text = match &scope.open {
        Some((open, text)) if open == path => text.as_str(),
        _ => {
            if std::fs::metadata(path).map_or(true, |m| m.len() > MAX_FILE_SIZE) {
                return Vec::new();
            }
            let Ok(bytes) = std::fs::read(path) else {
                return Vec::new();
            };
            if !looks_like_text(&bytes) {
                return Vec::new();
            }
            on_disk = String::from_utf8(bytes).unwrap_or_default();
            &on_disk
        }
    };
    let rel = path.strip_prefix(scope.root).unwrap_or(path);
    let rel = rel.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    text.lines()
        .enumerate()
        .filter_map(|(line, text)| {
            // `x*` matches nothing everywhere; only real text counts.
            let matches: Vec<(usize, usize)> = pattern
                .find_iter(text)
                .map(|m| (m.start(), m.end()))
                .filter(|(a, b)| b > a)
                .collect();
            let &(a, b) = matches.first()?;
            let (excerpt, ranges) = excerpt(text, &matches);
            Some(Hit {
                path: path.to_path_buf(),
                rel: rel.clone(),
                line,
                col: text[..a].chars().count(),
                matched: text[a..b].to_string(),
                excerpt,
                ranges,
                check: fingerprint(text),
                replacements: scope
                    .replace
                    .map(|r| r.on_line(text).into_iter().map(|(_, new)| new).collect())
                    .unwrap_or_default(),
            })
        })
        .take(scope.limit + 1)
        .collect()
}

/// `line` without its indentation, cut to [`EXCERPT_CHARS`] around the first
/// match, with the matches' byte ranges moved along.
fn excerpt(line: &str, matches: &[(usize, usize)]) -> (String, Vec<(usize, usize)>) {
    let first = matches[0].0;
    let mut start = (line.len() - line.trim_start().len()).min(first);
    let before = line[start..first].chars().count();
    // Keep the start of the line while the match is well inside the excerpt.
    if before > EXCERPT_CHARS / 3 {
        start = line[..first].char_indices().rev().nth(EXCERPT_LEAD - 1).map_or(start, |(i, _)| i);
    }
    let end = line[start..].char_indices().nth(EXCERPT_CHARS).map_or(line.len(), |(i, _)| start + i);
    let end = start + line[start..end].trim_end().len().max(matches[0].1.min(end) - start);

    let prefix = if before > EXCERPT_CHARS / 3 { "…" } else { "" };
    let suffix = if line[end..].trim().is_empty() { "" } else { "…" };
    let ranges = matches
        .iter()
        .filter(|(a, _)| *a < end)
        .map(|(a, b)| (a - start + prefix.len(), b.min(&end) - start + prefix.len()))
        .collect();
    (format!("{prefix}{}{suffix}", &line[start..end]), ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with the given files, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("rivas_search_{name}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for (rel, text) in files {
                let path = dir.join(rel);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Folder(dir)
        }

        fn scope(&self) -> Scope<'_> {
            Scope { root: &self.0, hidden: false, limit: 100, open: None, replace: None }
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn find(scope: &Scope, query: &str, regex: bool) -> Results {
        run(scope, &compile(query, regex).unwrap(), || false, |_| {}).unwrap()
    }

    fn places(r: &Results) -> Vec<(&str, usize, usize)> {
        r.hits.iter().map(|h| (h.rel.as_str(), h.line, h.col)).collect()
    }

    #[test]
    fn finds_lines_in_path_order() {
        let dir = Folder::new("order", &[("b.md", "x\n  a Needle, needle\n"), ("a/deep.rs", "needle"), ("c.txt", "none")]);
        let r = find(&dir.scope(), "needle", false);
        assert_eq!(places(&r), [("a/deep.rs", 0, 0), ("b.md", 1, 4)]);
        assert_eq!(r.hits[1].matched, "Needle");
        assert_eq!(r.hits[1].excerpt, "a Needle, needle");
        assert_eq!(r.hits[1].segments(), [(false, "a "), (true, "Needle"), (false, ", "), (true, "needle")]);
        assert_eq!(r.summary(), "2 matches in 2 files");
    }

    #[test]
    fn uppercase_makes_the_search_case_sensitive() {
        let dir = Folder::new("case", &[("a.md", "Rust\nrust\n")]);
        assert_eq!(find(&dir.scope(), "rust", false).hits.len(), 2);
        assert_eq!(find(&dir.scope(), "Rust", false).hits.len(), 1);
        // `\S` is a character class, not an uppercase letter.
        assert_eq!(find(&dir.scope(), r"rus\S", true).hits.len(), 2);
    }

    #[test]
    fn plain_text_unless_regex() {
        let dir = Folder::new("regex", &[("a.md", "f(x)\nfoo\n")]);
        assert_eq!(places(&find(&dir.scope(), "f(", false)), [("a.md", 0, 0)]);
        assert_eq!(places(&find(&dir.scope(), "^fo+$", true)), [("a.md", 1, 0)]);
        assert!(find(&dir.scope(), "z*", true).hits.is_empty(), "empty matches do not count");
        assert!(compile("f(", true).unwrap_err().contains("unclosed group"));
    }

    #[test]
    fn skips_hidden_ignored_and_binary_files() {
        let dir = Folder::new(
            "skip",
            &[
                (".git/HEAD", "needle"),
                (".gitignore", "secret.md\n"),
                (".hidden.md", "needle"),
                ("node_modules/x.js", "needle"),
                ("secret.md", "needle"),
                ("data", "needle\0"),
                ("photo.png", "needle"),
                ("seen.md", "needle"),
            ],
        );
        assert_eq!(places(&find(&dir.scope(), "needle", false)), [("seen.md", 0, 0)]);
        let all = Scope { hidden: true, ..dir.scope() };
        assert_eq!(places(&find(&all, "needle", false)), [(".hidden.md", 0, 0), ("seen.md", 0, 0)]);
    }

    #[test]
    fn searches_unsaved_text_of_the_open_file() {
        let dir = Folder::new("open", &[("a.md", "old\n")]);
        let scope = Scope { open: Some((dir.0.join("a.md"), "\nnew".into())), ..dir.scope() };
        assert!(find(&scope, "old", false).hits.is_empty());
        assert_eq!(places(&find(&scope, "new", false)), [("a.md", 1, 0)]);
    }

    #[test]
    fn stops_at_the_limit_and_when_cancelled() {
        let dir = Folder::new("limit", &[("a.md", "x\nx\nx\n"), ("b.md", "x\n")]);
        let r = find(&Scope { limit: 2, ..dir.scope() }, "x", false);
        assert_eq!((r.hits.len(), r.truncated), (2, true));
        assert_eq!(r.summary(), "2+ matches in 1 file");
        let r = find(&Scope { limit: 4, ..dir.scope() }, "x", false);
        assert_eq!((r.hits.len(), r.truncated), (4, false));
        assert_eq!(run(&dir.scope(), &compile("x", false).unwrap(), || true, |_| {}), None);
    }

    fn lines(r: &Results) -> Vec<(usize, u64)> {
        r.hits.iter().map(|h| (h.line, h.check)).collect()
    }

    #[test]
    fn replaces_only_the_listed_lines_and_keeps_line_endings() {
        let dir = Folder::new("replace", &[("a.md", "cat Cat\r\ncat\nend cat")]);
        let with = Replacement::new("cat", false, "$1 dog").unwrap();
        let r = find(&Scope { replace: Some(&with), ..dir.scope() }, "cat", false);
        assert_eq!(r.hits[0].replacements, ["$1 dog", "$1 dog"], "plain text is not a template");
        let mut listed = lines(&r);
        listed.remove(1);
        assert_eq!(replace_in_file(&dir.0.join("a.md"), &listed, &with), Ok(3));
        assert_eq!(std::fs::read_to_string(dir.0.join("a.md")).unwrap(), "$1 dog $1 dog\r\ncat\nend $1 dog");
    }

    #[test]
    fn replaces_with_regex_groups() {
        let text = "a=1 b=2\n";
        let check = [(0, fingerprint("a=1 b=2"))];
        let with = Replacement::new(r"(\w)=(\d)", true, "${2}_$1").unwrap();
        assert_eq!(replace_lines(text, &check, &with), Some(("1_a 2_b\n".into(), 2)));
        // Empty matches are not listed, so they are not replaced either.
        let with = Replacement::new("b*", true, "-").unwrap();
        assert_eq!(replace_lines(text, &check, &with), Some(("a=1 -=2\n".into(), 1)));
    }

    #[test]
    fn leaves_files_alone_that_changed_since_the_search() {
        let dir = Folder::new("stale", &[("a.md", "cat\ncat\n")]);
        let path = dir.0.join("a.md");
        let with = Replacement::new("cat", false, "dog").unwrap();
        let listed = lines(&find(&dir.scope(), "cat", false));
        for changed in ["cat\nmy cat\n", "cat\n", ""] {
            std::fs::write(&path, changed).unwrap();
            assert_eq!(replace_in_file(&path, &listed, &with), Err(CHANGED.into()));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
        }
        let mut all = Replaced::default();
        all.add("b.md", Ok(1));
        all.add("a.md", Err(CHANGED.into()));
        assert_eq!(all.summary(), "Replaced 1 match in 1 file · skipped a.md (changed since the search)");
    }

    #[test]
    fn long_lines_are_cut_around_the_match() {
        let line = format!("{}needle{}", "é".repeat(500), " tail".repeat(200));
        let dir = Folder::new("long", &[("a.md", &line)]);
        let r = find(&dir.scope(), "needle", false);
        let hit = &r.hits[0];
        assert_eq!(hit.col, 500);
        assert!(hit.excerpt.starts_with("…é") && hit.excerpt.ends_with('…'));
        assert!(hit.excerpt.chars().count() <= EXCERPT_CHARS + 2);
        assert_eq!(hit.segments()[1], (true, "needle"));

        // A match longer than the excerpt, and one that is only spaces.
        let dir = Folder::new("wide", &[("a.md", &"é".repeat(900)), ("b.md", "a    ")]);
        let r = find(&dir.scope(), "é+", true);
        assert_eq!(r.hits[0].segments().len(), 2);
        assert_eq!(find(&dir.scope(), "    ", false).hits[0].segments(), [(false, "a"), (true, "    ")]);
    }
}
