//! The terminal's search view (`Space /`): every line in the workspace that
//! matches what is typed, grouped by file, above a preview of the selected
//! match. With `Space s r` (or Tab) the matches can be replaced as well; the
//! list then shows each change. Like the diff view it takes the place of the document while open.
//!
//! Searching happens on a background thread, restarted by every change to the
//! query; [`GrepState::poll`] picks up what it found so far.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iocraft::prelude::*;

use crate::components::diff_view::{Frag, clip, frag, row_element, tint};
use crate::components::highlight::highlight_source;
use crate::search::{self, Hit, Replacement, Results, Scope};
use crate::theme;

/// Matching lines listed at most.
const LIMIT: usize = 2000;
/// Pause after a key before searching, so fast typing starts one search.
const DEBOUNCE: Duration = Duration::from_millis(80);
/// Larger files are previewed without syntax colors.
const MAX_HIGHLIGHT: usize = 200_000;
/// Panes at least this tall have room for the preview.
const MIN_PREVIEW_HEIGHT: u32 = 16;

/// What a key did.
#[derive(Debug)]
pub enum Outcome {
    /// Nothing for the document to do.
    Stay,
    /// Close the view.
    Close,
    /// Close the view and go to this match.
    Open(Hit),
    /// Replace the matches on these lines, then call [`GrepState::replaced`].
    Replace(Replacement, Vec<Hit>),
}

/// What the background search reports.
#[derive(Default)]
struct Found {
    results: Arc<Results>,
    done: bool,
    changed: bool,
}

/// The file shown in the preview: its lines as colored spans.
struct Preview {
    path: PathBuf,
    theme: usize,
    lines: Vec<Vec<(String, Color)>>,
}

/// The search view's state. It outlives the view, so a search can be resumed.
pub struct GrepState {
    root: PathBuf,
    open: Option<(PathBuf, String)>,
    query: String,
    regex: bool,
    /// The replacement text, when replacing.
    replace: Option<String>,
    /// Whether typing goes to the replacement rather than the query.
    in_replace: bool,
    /// Lines the user took out of the replacement.
    excluded: HashSet<(PathBuf, usize)>,
    /// Waiting for `y` to replace.
    confirming: bool,
    /// Feedback for the status line until the next key: `(ok, text)`.
    notice: Option<(bool, String)>,
    error: Option<String>,
    results: Arc<Results>,
    searching: bool,
    selected: usize,
    preview: Option<Preview>,
    /// Number of the latest search; older ones stop when it changes.
    latest: Arc<AtomicU64>,
    found: Arc<Mutex<Found>>,
}

impl Drop for GrepState {
    fn drop(&mut self) {
        self.latest.fetch_add(1, Ordering::Relaxed);
    }
}

impl GrepState {
    /// An empty search of `root`. `open` is the open file and its text in the
    /// editor, searched instead of what is on disk.
    pub fn new(root: PathBuf, open: Option<(PathBuf, String)>) -> Self {
        GrepState {
            root,
            open,
            query: String::new(),
            regex: false,
            replace: None,
            in_replace: false,
            excluded: HashSet::new(),
            confirming: false,
            notice: None,
            error: None,
            results: Arc::default(),
            searching: false,
            selected: 0,
            preview: None,
            latest: Arc::default(),
            found: Arc::default(),
        }
    }

    /// The same with an empty replacement field: search and replace.
    pub fn replacing(root: PathBuf, open: Option<(PathBuf, String)>) -> Self {
        let mut state = GrepState::new(root, open);
        state.replace = Some(String::new());
        state
    }

    /// Lists what is left after a replacement. `open` is the open file's new
    /// text.
    pub fn replaced(&mut self, ok: bool, summary: String, open: Option<(PathBuf, String)>) {
        self.resume(open);
        self.notice = Some((ok, summary));
    }

    /// The matching lines that would be changed.
    fn included(&self) -> Vec<Hit> {
        let kept = |h: &&Hit| !self.excluded.contains(&(h.path.clone(), h.line));
        self.results.hits.iter().filter(kept).cloned().collect()
    }

    /// `"5 matches in 2 files"` for the lines that would be changed.
    fn included_text(&self) -> String {
        let hits = self.included();
        let files = hits.chunk_by(|a, b| a.path == b.path).count();
        search::count_text(hits.iter().map(|h| h.replacements.len()).sum(), files)
    }

    /// Asks before replacing, or says why that is not possible yet.
    fn ask(&mut self) {
        let problem = if self.searching {
            "Still searching"
        } else if self.results.truncated {
            "Too many matches to replace at once: narrow the search"
        } else if self.included().is_empty() {
            "Nothing to replace"
        } else {
            self.confirming = true;
            return;
        };
        self.notice = Some((false, problem.into()));
    }

    /// Shows the view again: same query and selection, fresh results.
    pub fn resume(&mut self, open: Option<(PathBuf, String)>) {
        self.open = open;
        self.preview = None;
        self.confirming = false;
        self.notice = None;
        self.search(Duration::ZERO);
    }

    /// Restarts the search. The old results stay until new ones arrive.
    fn search(&mut self, delay: Duration) {
        let id = self.latest.fetch_add(1, Ordering::Relaxed) + 1;
        // From here on the previous search no longer reports.
        *self.found.lock().unwrap() = Found::default();
        self.error = None;
        self.searching = false;
        if self.query.is_empty() {
            self.results = Arc::default();
            return;
        }
        let pattern = match search::compile(&self.query, self.regex) {
            Ok(pattern) => pattern,
            Err(e) => {
                self.error = Some(e);
                self.results = Arc::default();
                return;
            }
        };
        self.searching = true;
        let replace = self.replacement();
        let (root, open) = (self.root.clone(), self.open.clone());
        let (latest, found) = (self.latest.clone(), self.found.clone());
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let hidden = crate::components::file_tree::show_hidden();
            let scope = Scope { root: &root, hidden, limit: LIMIT, open, replace: replace.as_ref() };
            let cancelled = || latest.load(Ordering::Relaxed) != id;
            let report = |results: &Results, done: bool| {
                let results = Arc::new(results.clone());
                let mut found = found.lock().unwrap();
                // Checked under the lock: a newer search has cleared it.
                if !cancelled() {
                    *found = Found { results, done, changed: true };
                }
            };
            if let Some(results) = search::run(&scope, &pattern, cancelled, |r| report(r, false)) {
                report(&results, true);
            }
        });
    }

    /// Takes over what the search found since the last call. Returns whether
    /// the view changed.
    pub fn poll(&mut self) -> bool {
        {
            let mut found = self.found.lock().unwrap();
            if !std::mem::take(&mut found.changed) {
                return false;
            }
            self.results = found.results.clone();
            self.searching = !found.done;
        }
        if !self.searching {
            self.selected = self.selected.min(self.results.hits.len().saturating_sub(1));
        }
        self.load_preview();
        true
    }

    fn replacement(&self) -> Option<Replacement> {
        Replacement::new(&self.query, self.regex, self.replace.as_ref()?).ok()
    }

    fn hit(&self) -> Option<&Hit> {
        self.results.hits.get(self.selected)
    }

    /// Reads the selected file for the preview unless it is already shown.
    fn load_preview(&mut self) {
        let Some(path) = self.hit().map(|h| h.path.clone()) else {
            return;
        };
        let theme = theme::index();
        if self.preview.as_ref().is_some_and(|p| p.path == path && p.theme == theme) {
            return;
        }
        let text = match &self.open {
            Some((open, text)) if *open == path => text.clone(),
            _ => std::fs::read_to_string(&path).unwrap_or_default(),
        };
        let lines = if text.len() <= MAX_HIGHLIGHT {
            let token = if crate::filetype::is_markdown(&path) {
                crate::components::highlight::MARKDOWN.to_string()
            } else {
                crate::filetype::syntect_token(&path)
            };
            highlight_source(&text, &token, theme::fg())
        } else {
            text.lines().map(|l| vec![(l.to_string(), theme::fg())]).collect()
        };
        self.preview = Some(Preview { path, theme, lines });
    }

    /// Handles a key while the view is open in a pane `height` rows tall.
    pub fn handle_key(&mut self, code: KeyCode, ctrl: bool, height: u32) -> Outcome {
        let last = self.results.hits.len().saturating_sub(1);
        let half = (Layout::new(height, self.replace.is_some()).list / 2).max(1);
        self.notice = None;
        if std::mem::take(&mut self.confirming) {
            if let (KeyCode::Char('y' | 'Y'), false, Some(with)) = (code, ctrl, self.replacement()) {
                return Outcome::Replace(with, self.included());
            }
            self.notice = Some((true, "Nothing was replaced".into()));
            return Outcome::Stay;
        }
        match code {
            // Tab moves between the fields, adding the second one first.
            KeyCode::Tab | KeyCode::BackTab => {
                if self.replace.is_none() {
                    self.replace = Some(String::new());
                    self.search(Duration::ZERO);
                }
                self.in_replace = !self.in_replace;
            }
            KeyCode::Char('s') if ctrl && self.replace.is_some() => self.ask(),
            KeyCode::Char('x') if ctrl && self.replace.is_some() => {
                if let Some(line) = self.hit().map(|h| (h.path.clone(), h.line)) {
                    if !self.excluded.remove(&line) {
                        self.excluded.insert(line);
                    }
                    self.selected = (self.selected + 1).min(last);
                }
            }
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Char('c') if ctrl => return Outcome::Close,
            KeyCode::Enter => {
                if let Some(hit) = self.hit() {
                    return Outcome::Open(hit.clone());
                }
            }
            KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(half),
            KeyCode::PageDown => self.selected = (self.selected + half).min(last),
            KeyCode::Char('k') if ctrl => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char('j' | 'n') if ctrl => self.selected = (self.selected + 1).min(last),
            KeyCode::Char('u') if ctrl => self.selected = self.selected.saturating_sub(half),
            KeyCode::Char('d') if ctrl => self.selected = (self.selected + half).min(last),
            KeyCode::Char('r') if ctrl => {
                self.regex = !self.regex;
                self.selected = 0;
                self.excluded.clear();
                self.search(Duration::ZERO);
            }
            KeyCode::Char('w') if ctrl => self.edit(|q| {
                let end = q.trim_end();
                q.truncate(end.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8()));
            }),
            // Many terminals send Backspace as Ctrl-h.
            KeyCode::Char('h') if ctrl => self.edit(|q| _ = q.pop()),
            KeyCode::Backspace => self.edit(|q| _ = q.pop()),
            KeyCode::Char(c) if !ctrl => self.edit(|q| q.push(c)),
            _ => {}
        }
        self.load_preview();
        Outcome::Stay
    }

    /// Changes the field being typed in, searching again if that made a
    /// difference.
    fn edit(&mut self, change: impl FnOnce(&mut String)) {
        if let (true, Some(text)) = (self.in_replace, self.replace.as_mut()) {
            let before = text.clone();
            change(text);
            if *text != before {
                self.search(DEBOUNCE);
            }
            return;
        }
        let before = self.query.clone();
        change(&mut self.query);
        if self.query != before {
            self.selected = 0;
            self.excluded.clear();
            self.search(DEBOUNCE);
        }
    }

    /// Text for the status line while the view is open.
    pub fn status(&self) -> String {
        if self.confirming {
            return format!("Replace {}? y / n", self.included_text());
        }
        if let Some((_, text)) = &self.notice {
            return text.clone();
        }
        if let Some(e) = &self.error {
            return format!("Invalid regex: {e}");
        }
        if self.query.is_empty() {
            return "Search file contents".into();
        }
        match (self.searching, self.results.hits.is_empty()) {
            (true, true) => "Searching…".into(),
            (true, false) => format!("{}…", self.results.summary()),
            (false, true) => "No matches".into(),
            (false, false) if !self.excluded.is_empty() && self.replace.is_some() => {
                format!("{} · {} selected", self.results.summary(), self.included().len())
            }
            (false, false) => self.results.summary(),
        }
    }

    /// The status line's color: a question or a problem stands out.
    pub fn status_color(&self) -> Color {
        match &self.notice {
            _ if self.confirming => theme::yellow(),
            Some((true, _)) => theme::green(),
            Some((false, _)) => theme::red(),
            None => theme::muted(),
        }
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────

/// Rows of the list and of the preview (0 when there is no room for one).
struct Layout {
    list: usize,
    preview: usize,
}

impl Layout {
    fn new(height: u32, replacing: bool) -> Self {
        // Query, replacement, rule and key hints.
        let body = height.saturating_sub(3 + u32::from(replacing)) as usize;
        if height < MIN_PREVIEW_HEIGHT {
            return Layout { list: body, preview: 0 };
        }
        // The preview's title takes a row as well.
        let preview = body / 2 - 1;
        Layout { list: body - preview - 1, preview }
    }
}

/// A row of the list: a file name (above the hit at this index) or a hit.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    File(usize),
    Hit(usize),
}

fn rows(hits: &[Hit]) -> Vec<Row> {
    let mut out = Vec::with_capacity(hits.len() * 2);
    for (i, hit) in hits.iter().enumerate() {
        if i == 0 || hits[i - 1].path != hit.path {
            out.push(Row::File(i));
        }
        out.push(Row::Hit(i));
    }
    out
}

/// First row to show so that row `at` of `total` is near the middle.
fn window(at: usize, total: usize, height: usize) -> usize {
    at.saturating_sub(height / 2).min(total.saturating_sub(height))
}

/// Puts a background behind the bytes in `ranges` of a line made of `spans`.
fn mark(spans: &[(String, Color)], ranges: &[(usize, usize)], bg: Color) -> Vec<Frag> {
    let mut out: Vec<Frag> = Vec::new();
    let mut at = 0;
    for (text, fg) in spans {
        let mut marked = None;
        for (i, ch) in text.char_indices() {
            let here = ranges.iter().any(|(a, b)| (*a..*b).contains(&(at + i)));
            if marked != Some(here) {
                marked = Some(here);
                out.push(Frag { text: String::new(), fg: *fg, bg: here.then_some(bg), bold: here });
            }
            if let Some(last) = out.last_mut() {
                last.text.push(ch);
            }
        }
        at += text.len();
    }
    out
}

/// A line of the list with every match struck out in red, followed by its
/// replacement in green.
fn changed(hit: &Hit) -> Vec<Frag> {
    let (old_bg, new_bg) = (tint(theme::red(), 0.38), tint(theme::green(), 0.34));
    let mut new = hit.replacements.iter();
    let mut out = Vec::new();
    for (found, text) in hit.segments() {
        out.push(Frag { bg: found.then_some(old_bg), ..frag(text, theme::fg()) });
        if let Some(new) = found.then(|| new.next()).flatten() {
            out.push(Frag { bg: Some(new_bg), ..frag(new.clone(), theme::fg()) });
        }
    }
    out
}

/// One text field: its label, its text and the caret while it has focus.
fn field(label: &str, text: &str, focused: bool, room: usize) -> AnyElement<'static> {
    // Keep the end of a long text, where the caret is, in view.
    let hidden = text.chars().count().saturating_sub(room);
    let text: String = text.chars().skip(hidden).collect();
    element! {
        View(flex_direction: FlexDirection::Row, flex_shrink: 0.0) {
            Text(content: label, color: if focused { theme::blue() } else { theme::comment() }, weight: Weight::Bold, wrap: TextWrap::NoWrap)
            Text(content: text, color: theme::fg(), wrap: TextWrap::NoWrap)
            #(focused.then(|| element! {
                View(background_color: theme::fg(), width: 1) { Text(content: " ") }
            }.into_any()))
        }
    }
    .into_any()
}

/// Draws the search view into a `width` × `height` pane.
pub fn view(state: &GrepState, width: u32, height: u32) -> AnyElement<'static> {
    let w = width as usize;
    let replacing = state.replace.is_some();
    let layout = Layout::new(height, replacing);
    let hits = &state.results.hits;
    let match_bg = tint(theme::yellow(), 0.35);
    let rule = |title: &str| {
        let used = title.chars().count();
        row_element(
            vec![frag(title, theme::muted()), frag("─".repeat(w.saturating_sub(used)), theme::border())],
            width,
            None,
        )
    };

    // ── Results ────────────────────────────────────────────────────────────
    let rows = rows(hits);
    let at = rows.iter().position(|r| *r == Row::Hit(state.selected)).unwrap_or(0);
    let num_w = hits.iter().map(|h| h.line + 1).max().unwrap_or(1).to_string().len();
    let list = rows.iter().skip(window(at, rows.len(), layout.list)).take(layout.list).map(|row| match *row {
        Row::File(i) => {
            let (dir, name) = hits[i].rel.rsplit_once('/').map_or(("", hits[i].rel.as_str()), |(_, n)| {
                hits[i].rel.split_at(hits[i].rel.len() - n.len())
            });
            let name = Frag { bold: true, ..frag(name, theme::blue()) };
            row_element(clip(vec![frag(" ", theme::bg()), frag(dir, theme::muted()), name], 0, w), width, None)
        }
        Row::Hit(i) => {
            let selected = i == state.selected;
            let spans = [(hits[i].excerpt.clone(), theme::fg())];
            let mut frags = vec![
                frag(if selected { "▌" } else { " " }, theme::blue()),
                frag(format!("  {:>num_w$}  ", hits[i].line + 1), theme::comment()),
            ];
            if !replacing {
                frags.extend(mark(&spans, &hits[i].ranges, match_bg));
            } else if state.excluded.contains(&(hits[i].path.clone(), hits[i].line)) {
                frags[1].text = format!("✗ {:>num_w$}  ", hits[i].line + 1);
                frags.push(frag(hits[i].excerpt.clone(), theme::comment()));
            } else {
                frags.extend(changed(&hits[i]));
            }
            row_element(clip(frags, 0, w), width, selected.then(theme::surface))
        }
    });
    let list: Vec<_> = list.collect();
    let hint = hits.is_empty().then(|| {
        let text = if state.query.is_empty() {
            "Type to search the contents of every file in this folder.".to_string()
        } else {
            state.status()
        };
        let color = if state.error.is_some() { theme::red() } else { theme::comment() };
        row_element(clip(vec![frag(format!("  {text}"), color)], 0, w), width, None)
    });

    // ── Preview of the selected match ──────────────────────────────────────
    let mut preview = Vec::new();
    if let (Some(hit), true) = (state.hit(), layout.preview > 0) {
        preview.push(rule(&format!(" {}:{} ", hit.rel, hit.line + 1)));
        let lines = state.preview.as_ref().filter(|p| p.path == hit.path).map_or(&[][..], |p| &p.lines);
        let num_w = lines.len().to_string().len();
        let first = window(hit.line, lines.len(), layout.preview);
        for (i, spans) in lines.iter().enumerate().skip(first).take(layout.preview) {
            let here = i == hit.line;
            let mut code = Vec::new();
            let mut skip = 0;
            if here {
                let text: String = spans.iter().map(|(t, _)| t.as_str()).collect();
                let pattern = search::compile(&state.query, state.regex).ok();
                let ranges: Vec<_> =
                    pattern.iter().flat_map(|p| p.find_iter(&text)).map(|m| (m.start(), m.end())).collect();
                code.extend(mark(spans, &ranges, match_bg));
                // Scroll long lines sideways to the match.
                let room = w.saturating_sub(num_w + 3);
                if hit.col + hit.matched.chars().count() > room {
                    skip = hit.col.saturating_sub(room / 3);
                }
            } else {
                code.extend(spans.iter().map(|(t, c)| frag(t.clone(), *c)));
            }
            let mut frags = vec![frag(
                format!(" {:>num_w$}  ", i + 1),
                if here { theme::yellow() } else { theme::comment() },
            )];
            frags.extend(clip(code, skip, w.saturating_sub(num_w + 3)));
            preview.push(row_element(frags, width, here.then(theme::surface)));
        }
    }

    let regex_hint = ("^r", if state.regex { "plain text" } else { "regex" });
    let replace_hints =
        [("^s", "replace all"), ("^x", "leave out"), ("tab", "field"), ("⏎", "open"), regex_hint, ("esc", "close")];
    let search_hints = [
        ("⏎", "open"),
        ("↑ ↓", "choose"),
        ("^d ^u", "scroll"),
        regex_hint,
        ("tab", "replace"),
        ("esc", "close"),
    ];
    let hints: &[(&str, &str)] = if replacing { &replace_hints } else { &search_hints };
    let count = if hits.is_empty() { String::new() } else { format!("{}/{}", state.selected + 1, hits.len()) };
    let room = w.saturating_sub(28).max(8);
    let label = if replacing { "find › " } else { "› " };

    element! {
        View(width, height, flex_direction: FlexDirection::Column, background_color: theme::bg()) {
            View(height: 1, width, flex_direction: FlexDirection::Row, padding_left: 1, padding_right: 1, background_color: theme::status_bg(), overflow: Overflow::Hidden) {
                #(Some(field(label, &state.query, !state.in_replace, room)))
                View(flex_grow: 1.0) {}
                #(state.regex.then(|| element! {
                    View(padding_right: 2) { Text(content: "regex", color: theme::magenta(), weight: Weight::Bold) }
                }.into_any()))
                Text(content: count, color: theme::comment(), wrap: TextWrap::NoWrap)
            }
            #(state.replace.as_ref().map(|text| element! {
                View(height: 1, width, padding_left: 1, background_color: theme::status_bg(), overflow: Overflow::Hidden) {
                    #(Some(field("with › ", text, state.in_replace, room)))
                }
            }.into_any()))
            #(Some(rule("")))
            View(height: layout.list as u32, flex_direction: FlexDirection::Column, overflow: Overflow::Hidden) {
                #(list)
                #(hint)
            }
            View(flex_grow: 1.0, flex_direction: FlexDirection::Column, overflow: Overflow::Hidden) {
                #(preview)
            }
            View(height: 1, width, flex_direction: FlexDirection::Row, overflow: Overflow::Hidden, padding_left: 1) {
                #(hints.iter().map(|(k, d)| element! {
                    View(flex_shrink: 0.0, padding_right: 2, flex_direction: FlexDirection::Row) {
                        Text(content: *k, color: theme::yellow(), weight: Weight::Bold)
                        Text(content: format!(" {d}"), color: theme::comment())
                    }
                }.into_any()))
            }
        }
    }
    .into_any()
}

/// The folder to search and the open file in it, for [`GrepState`]. Matches
/// carry canonical paths, so both are made canonical here.
pub fn scope_of(root: &Path, file: &Path, text: String) -> (PathBuf, Option<(PathBuf, String)>) {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let open = std::fs::canonicalize(file).ok().filter(|p| p.is_file()).map(|p| (p, text));
    (root, open)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(s: &mut GrepState) {
        for _ in 0..500 {
            s.poll();
            if !s.searching {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("search did not finish");
    }

    fn typed(s: &mut GrepState, text: &str) {
        for c in text.chars() {
            assert!(matches!(s.handle_key(KeyCode::Char(c), false, 30), Outcome::Stay));
        }
        wait(s);
    }

    #[test]
    fn typing_searches_and_enter_opens_the_match() {
        let dir = std::env::temp_dir().join(format!("rivas_grep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.md"), "# One\n\nfind me\n").unwrap();
        std::fs::write(dir.join("sub/b.rs"), "fn find() {}\n").unwrap();
        let (root, open) = scope_of(&dir, &dir.join("a.md"), "find edited\n".into());
        let mut s = GrepState::new(root.clone(), open);

        typed(&mut s, "find");
        assert_eq!(s.status(), "2 matches in 2 files");
        let screen = element!(View(width: 80, height: 24) { #(Some(view(&s, 80, 24))) }).to_string();
        for text in ["› find", "a.md", "find edited", "sub/b.rs", "fn find() {}", "a.md:1", "1/2"] {
            assert!(screen.contains(text), "{text} missing in\n{screen}");
        }

        s.handle_key(KeyCode::Down, false, 30);
        s.handle_key(KeyCode::Down, false, 30);
        match s.handle_key(KeyCode::Enter, false, 30) {
            Outcome::Open(hit) => assert_eq!((hit.path, hit.line, hit.col), (root.join("sub/b.rs"), 0, 3)),
            other => panic!("{other:?}"),
        }

        // Resuming keeps the query and the selected match.
        s.resume(None);
        wait(&mut s);
        assert_eq!((s.selected, s.status().as_str()), (1, "2 matches in 2 files"));

        typed(&mut s, "(");
        assert_eq!(s.status(), "1 match in 1 file");
        s.handle_key(KeyCode::Char('r'), true, 30);
        assert!(s.status().starts_with("Invalid regex"), "{}", s.status());
        s.handle_key(KeyCode::Char('w'), true, 30);
        assert_eq!(s.query, "");
        assert!(matches!(s.handle_key(KeyCode::Enter, false, 30), Outcome::Stay));
        assert!(matches!(s.handle_key(KeyCode::Esc, false, 30), Outcome::Close));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacing_shows_changes_and_asks_first() {
        let dir = std::env::temp_dir().join(format!("rivas_grep_replace_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "a cat, cat\nmy cat\n").unwrap();
        let (root, _) = scope_of(&dir, &dir, String::new());
        let mut s = GrepState::replacing(root, None);
        let ctrl = |s: &mut GrepState, c| s.handle_key(KeyCode::Char(c), true, 30);

        ctrl(&mut s, 's');
        assert_eq!(s.status(), "Nothing to replace");
        typed(&mut s, "cat");
        s.handle_key(KeyCode::Tab, false, 30);
        typed(&mut s, "dog");
        assert_eq!((s.query.as_str(), s.replace.as_deref()), ("cat", Some("dog")));
        let screen = element!(View(width: 80, height: 24) { #(Some(view(&s, 80, 24))) }).to_string();
        for text in ["find › cat", "with › dog", "a catdog, catdog", "replace all"] {
            assert!(screen.contains(text), "{text} missing in\n{screen}");
        }

        // Anything but `y` changes nothing.
        ctrl(&mut s, 's');
        assert_eq!(s.status(), "Replace 3 matches in 1 file? y / n");
        assert!(matches!(s.handle_key(KeyCode::Enter, false, 30), Outcome::Stay));
        assert_eq!(s.status(), "Nothing was replaced");

        ctrl(&mut s, 'x');
        ctrl(&mut s, 's');
        assert_eq!(s.status(), "Replace 1 match in 1 file? y / n");
        match s.handle_key(KeyCode::Char('y'), false, 30) {
            Outcome::Replace(_, hits) => assert_eq!(hits.iter().map(|h| h.line).collect::<Vec<_>>(), [1]),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn marks_matches_across_syntax_spans() {
        let spans = [("let ".to_string(), theme::fg()), ("name".to_string(), theme::blue())];
        let out = mark(&spans, &[(2, 6)], theme::yellow());
        let parts: Vec<_> = out.iter().map(|f| (f.text.as_str(), f.bg.is_some())).collect();
        assert_eq!(parts, [("le", false), ("t ", true), ("na", true), ("me", false)]);
    }

    #[test]
    fn layout_fills_the_pane() {
        for (height, replacing) in [(4, false), (15, true), (16, false), (16, true), (61, true)] {
            let l = Layout::new(height, replacing);
            let title = usize::from(l.preview > 0);
            assert_eq!(l.list + l.preview + title + 3 + usize::from(replacing), height as usize);
        }
        assert_eq!(window(50, 100, 10), 45);
        assert_eq!(window(2, 100, 10), 0);
        assert_eq!(window(99, 100, 10), 90);
    }
}
