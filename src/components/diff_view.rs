//! The terminal diff view: the open file compared between any two sides
//! (editor buffer, working tree, index, any revision, another file), shown in
//! place of the document with a cursor, hunk jumps, unified or side-by-side
//! layout, word-level emphasis and syntax colors.
//!
//! [`DiffState`] holds everything and reacts to keys ([`DiffState::handle_key`]);
//! [`view`] draws only the rows on screen, so huge diffs stay fast.

use std::path::{Path, PathBuf};

use iocraft::prelude::*;
use unicode_width::UnicodeWidthChar;

use crate::components::highlight::highlight_source;
use crate::diff::{self, Choice, Comparison, DiffLine, LineKind, Side};
use crate::theme;

/// Context sizes `c` cycles through (`None` = whole file).
const CONTEXTS: [Option<usize>; 3] = [Some(3), Some(10), None];

/// One display row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    /// A hunk header.
    Hunk(usize),
    /// A unified line: hunk, line.
    Line(usize, usize),
    /// A side-by-side row: hunk, left line, right line.
    Pair(usize, Option<usize>, Option<usize>),
}

/// Which side a picker chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    From,
    To,
}

/// The side chooser: every offered side, filtered by what was typed.
pub struct Picker {
    pub which: Pick,
    pub choices: Vec<Choice>,
    pub filter: String,
    pub selected: usize,
}

impl Picker {
    fn matches(&self) -> Vec<&Choice> {
        let q = self.filter.to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        self.choices
            .iter()
            .filter(|c| {
                let hay = format!("{} {} {} {}", c.label, c.detail, c.spec, c.group).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            })
            .collect()
    }
}

/// What a key did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing more for the document to do.
    Stay,
    /// Close the view.
    Close,
    /// Open the next (`true`) or previous changed file.
    File(bool),
    /// Close the view and put the editor cursor on this 0-based line.
    Jump(usize),
}

/// The open diff view.
pub struct DiffState {
    file: PathBuf,
    buffer: Option<String>,
    pub cmp: Comparison,
    context: Option<usize>,
    pub split: bool,
    rows: Vec<Row>,
    cursor: usize,
    scroll: usize,
    hscroll: usize,
    /// Syntax colors per line of the old and new text.
    old_hl: Vec<Vec<(String, Color)>>,
    new_hl: Vec<Vec<(String, Color)>>,
    pub picker: Option<Picker>,
    /// One-shot notice for the header.
    pub notice: Option<String>,
}

impl DiffState {
    /// Opens a comparison of `file`; `buffer` is the editor text.
    pub fn new(file: &Path, buffer: Option<String>, a: Side, b: Side) -> Self {
        let mut s = DiffState {
            file: file.to_path_buf(),
            buffer,
            cmp: diff::compare(file, None, &a, &b, Some(3)),
            context: Some(3),
            split: false,
            rows: Vec::new(),
            cursor: 0,
            scroll: 0,
            hscroll: 0,
            old_hl: Vec::new(),
            new_hl: Vec::new(),
            picker: None,
            notice: None,
        };
        s.recompute(a, b);
        s
    }

    /// The file being compared.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The same view on another file: layout, context and the kind of
    /// comparison carry over. A side naming a specific file does not, so
    /// those comparisons fall back to the default.
    pub fn retarget(&self, file: &Path, buffer: Option<String>) -> Self {
        let generic = |s: &Side| !matches!(s, Side::File(_) | Side::Rev { path: Some(_), .. });
        let (a, b) = if generic(&self.cmp.a) && generic(&self.cmp.b) {
            (self.cmp.a.clone(), self.cmp.b.clone())
        } else {
            diff::default_sides(file, buffer.is_some())
        };
        let mut next = DiffState::new(file, buffer, a.clone(), b.clone());
        next.split = self.split;
        next.context = self.context;
        next.recompute(a, b);
        next
    }

    /// The comparison a fresh view starts with (see [`diff::default_sides`]).
    pub fn default_sides(file: &Path, has_buffer: bool) -> (Side, Side) {
        diff::default_sides(file, has_buffer)
    }

    #[cfg(test)]
    pub fn a(&self) -> &Side {
        &self.cmp.a
    }

    #[cfg(test)]
    pub fn b(&self) -> &Side {
        &self.cmp.b
    }

    /// Opens the side picker (used by "pick a side" menu entries).
    pub fn open_picker(&mut self, which: Pick, filter: &str) {
        let choices = diff::choices(&self.file, self.buffer.is_some());
        self.picker = Some(Picker {
            which,
            choices,
            filter: filter.to_string(),
            selected: 0,
        });
    }

    fn recompute(&mut self, a: Side, b: Side) {
        self.cmp = diff::compare(&self.file, self.buffer.as_deref(), &a, &b, self.context);
        let token = crate::filetype::syntect_token(&self.file);
        let hl = |c: &Result<diff::Content, String>| match c {
            Ok(diff::Content::Text(t)) => highlight_source(t, &token, theme::fg()),
            _ => Vec::new(),
        };
        self.old_hl = hl(&self.cmp.old);
        self.new_hl = hl(&self.cmp.new);
        self.rebuild_rows();
    }

    fn rebuild_rows(&mut self) {
        // Keep the cursor near the same line across relayouts.
        let anchor = self
            .rows
            .get(self.cursor)
            .and_then(|r| self.row_line(*r))
            .and_then(|l| l.new_no.or(l.old_no));
        self.rows.clear();
        if let Some(d) = &self.cmp.diff {
            for (hi, h) in d.hunks.iter().enumerate() {
                self.rows.push(Row::Hunk(hi));
                if self.split {
                    for (l, r) in diff::split_rows(&h.lines) {
                        self.rows.push(Row::Pair(hi, l, r));
                    }
                } else {
                    for li in 0..h.lines.len() {
                        self.rows.push(Row::Line(hi, li));
                    }
                }
            }
        }
        self.cursor = anchor
            .and_then(|n| {
                self.rows.iter().position(|r| {
                    self.row_line(*r)
                        .is_some_and(|l| l.new_no.or(l.old_no) == Some(n))
                })
            })
            .unwrap_or_else(|| self.cursor.min(self.rows.len().saturating_sub(1)));
    }

    fn line(&self, hunk: usize, line: usize) -> Option<&DiffLine> {
        self.cmp.diff.as_ref()?.hunks.get(hunk)?.lines.get(line)
    }

    /// The line a row shows (the right-hand one, for side-by-side rows).
    fn row_line(&self, row: Row) -> Option<&DiffLine> {
        match row {
            Row::Hunk(_) => None,
            Row::Line(h, l) => self.line(h, l),
            Row::Pair(h, l, r) => r.or(l).and_then(|i| self.line(h, i)),
        }
    }

    /// Rows available for diff lines in a pane `height` tall.
    fn body_height(height: u32) -> usize {
        // Header (2) + key hints (1).
        height.saturating_sub(3).max(1) as usize
    }

    fn move_cursor(&mut self, delta: isize, height: u32) {
        let max = self.rows.len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, max.max(0)) as usize;
        self.follow(height);
    }

    fn follow(&mut self, height: u32) {
        let h = Self::body_height(height);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + h {
            self.scroll = self.cursor + 1 - h;
        }
    }

    fn jump_hunk(&mut self, forward: bool, height: u32) {
        let hunks: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| matches!(r, Row::Hunk(_)))
            .map(|(i, _)| i)
            .collect();
        let target = if forward {
            hunks.iter().copied().find(|&i| i > self.cursor)
        } else {
            hunks.iter().copied().rev().find(|&i| i < self.cursor)
        };
        match target {
            Some(i) => {
                self.cursor = i;
                // Show the hunk from its header down.
                self.scroll = i;
                self.follow(height);
            }
            None => {
                self.notice = Some(if forward {
                    "Last change".into()
                } else {
                    "First change".into()
                })
            }
        }
    }

    /// Handles a key; `height` is the pane height.
    pub fn handle_key(&mut self, code: KeyCode, ctrl: bool, height: u32) -> Outcome {
        self.notice = None;
        if self.picker.is_some() {
            self.picker_key(code, ctrl);
            return Outcome::Stay;
        }
        let page = Self::body_height(height) as isize;
        match code {
            KeyCode::Esc | KeyCode::Char('q') if !ctrl => return Outcome::Close,
            KeyCode::Char('J') if !ctrl => return Outcome::File(true),
            KeyCode::Char('K') if !ctrl => return Outcome::File(false),
            KeyCode::Char('j') | KeyCode::Down if !ctrl => self.move_cursor(1, height),
            KeyCode::Char('k') | KeyCode::Up if !ctrl => self.move_cursor(-1, height),
            KeyCode::Char('d') if ctrl => self.move_cursor(page / 2, height),
            KeyCode::Char('u') if ctrl => self.move_cursor(-page / 2, height),
            KeyCode::Char('f') if ctrl => self.move_cursor(page, height),
            KeyCode::Char('b') if ctrl => self.move_cursor(-page, height),
            KeyCode::PageDown => self.move_cursor(page, height),
            KeyCode::PageUp => self.move_cursor(-page, height),
            KeyCode::Char('g') | KeyCode::Home => {
                self.cursor = 0;
                self.scroll = 0;
            }
            KeyCode::Char('G') | KeyCode::End => self.move_cursor(isize::MAX / 2, height),
            KeyCode::Char('h') | KeyCode::Left => self.hscroll = self.hscroll.saturating_sub(8),
            KeyCode::Char('l') | KeyCode::Right => self.hscroll += 8,
            KeyCode::Char('0') => self.hscroll = 0,
            KeyCode::Char(']') | KeyCode::Char('n') => self.jump_hunk(true, height),
            KeyCode::Char('[') | KeyCode::Char('N') | KeyCode::Char('p') => {
                self.jump_hunk(false, height)
            }
            KeyCode::Char('a') | KeyCode::Char('f') => self.open_picker(Pick::From, ""),
            KeyCode::Char('b') | KeyCode::Char('t') => self.open_picker(Pick::To, ""),
            KeyCode::Char('s') | KeyCode::Char('x') => {
                let (a, b) = (self.cmp.b.clone(), self.cmp.a.clone());
                self.recompute(a, b);
                self.notice = Some("Swapped sides".into());
            }
            KeyCode::Char('v') => {
                self.split = !self.split;
                self.rebuild_rows();
                self.follow(height);
            }
            KeyCode::Char('c') => {
                let i = CONTEXTS
                    .iter()
                    .position(|c| *c == self.context)
                    .unwrap_or(0);
                self.context = CONTEXTS[(i + 1) % CONTEXTS.len()];
                let (a, b) = (self.cmp.a.clone(), self.cmp.b.clone());
                self.recompute(a, b);
                self.follow(height);
                self.notice = Some(match self.context {
                    Some(n) => format!("{n} lines of context"),
                    None => "Whole file".into(),
                });
            }
            KeyCode::Char('r') => {
                let (a, b) = (self.cmp.a.clone(), self.cmp.b.clone());
                self.recompute(a, b);
                self.notice = Some("Reloaded".into());
            }
            KeyCode::Enter => return self.jump_target().map_or(Outcome::Stay, Outcome::Jump),
            _ => {}
        }
        Outcome::Stay
    }

    /// The editor line Enter goes to: the cursor's line in whichever side is
    /// this file's current text.
    fn jump_target(&mut self) -> Option<usize> {
        let current = |s: &Side| matches!(s, Side::Buffer | Side::Worktree);
        let row = *self.rows.get(self.cursor)?;
        let (old, new) = match row {
            Row::Hunk(h) => {
                let hunk = self.cmp.diff.as_ref()?.hunks.get(h)?;
                let first = hunk.lines.first()?;
                (first.old_no, first.new_no)
            }
            Row::Line(h, l) => {
                let line = self.line(h, l)?;
                (line.old_no, line.new_no)
            }
            Row::Pair(h, l, r) => (
                l.and_then(|i| self.line(h, i)).and_then(|x| x.old_no),
                r.and_then(|i| self.line(h, i)).and_then(|x| x.new_no),
            ),
        };
        let target = if current(&self.cmp.b) {
            new
        } else if current(&self.cmp.a) {
            old
        } else {
            self.notice = Some("Neither side is this file's current text".into());
            return None;
        };
        target.map(|n| n.saturating_sub(1))
    }

    fn picker_key(&mut self, code: KeyCode, ctrl: bool) {
        let Some(p) = self.picker.as_mut() else {
            return;
        };
        let n = p.matches().len();
        match code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Up => p.selected = p.selected.saturating_sub(1),
            KeyCode::Char('p') | KeyCode::Char('k') if ctrl => {
                p.selected = p.selected.saturating_sub(1)
            }
            KeyCode::Down | KeyCode::Tab => p.selected = (p.selected + 1).min(n.saturating_sub(1)),
            KeyCode::Char('n') | KeyCode::Char('j') if ctrl => {
                p.selected = (p.selected + 1).min(n.saturating_sub(1))
            }
            KeyCode::PageDown => p.selected = (p.selected + 10).min(n.saturating_sub(1)),
            KeyCode::PageUp => p.selected = p.selected.saturating_sub(10),
            KeyCode::Backspace => {
                p.filter.pop();
                p.selected = 0;
            }
            KeyCode::Char('u') if ctrl => {
                p.filter.clear();
                p.selected = 0;
            }
            KeyCode::Char(c) if !ctrl => {
                p.filter.push(c);
                p.selected = 0;
            }
            KeyCode::Enter => {
                let which = p.which;
                let typed = p.filter.trim().to_string();
                // A highlighted match wins; otherwise the typed text is the
                // side itself (`HEAD~4`, `v1.2:docs/a.md`, `../other.md`…).
                let spec = p
                    .matches()
                    .get(p.selected)
                    .map(|c| c.spec.clone())
                    .unwrap_or(typed);
                match Side::resolve(&spec, &self.file) {
                    Some(side) => {
                        self.picker = None;
                        let (a, b) = match which {
                            Pick::From => (side, self.cmp.b.clone()),
                            Pick::To => (self.cmp.a.clone(), side),
                        };
                        self.recompute(a, b);
                        self.cursor = 0;
                        self.scroll = 0;
                    }
                    None => {
                        self.notice = Some(
                            "Type a revision, `file:path`, `worktree`, `index` or `buffer`".into(),
                        )
                    }
                }
            }
            _ => {}
        }
    }

    /// Text for the status line while the view is open.
    pub fn status(&self) -> String {
        format!(
            "{} → {}  {}",
            self.cmp.a.label(),
            self.cmp.b.label(),
            self.cmp.summary()
        )
    }
}

// ── Drawing ──────────────────────────────────────────────────────────────────

/// A run of text with its colors.
pub(crate) struct Frag {
    pub text: String,
    pub fg: Color,
    pub bg: Option<Color>,
    pub bold: bool,
}

pub(crate) fn frag(text: impl Into<String>, fg: Color) -> Frag {
    Frag {
        text: text.into(),
        fg,
        bg: None,
        bold: false,
    }
}

pub(crate) fn tint(c: Color, amount: f32) -> Color {
    theme::blend(theme::bg(), c, amount)
}

/// Background of a whole line, and of its changed words.
fn kind_bgs(kind: LineKind) -> (Option<Color>, Option<Color>) {
    match kind {
        LineKind::Context => (None, None),
        LineKind::Removed => (
            Some(tint(theme::red(), 0.14)),
            Some(tint(theme::red(), 0.38)),
        ),
        LineKind::Added => (
            Some(tint(theme::green(), 0.12)),
            Some(tint(theme::green(), 0.34)),
        ),
    }
}

/// The code of `line` as colored runs: syntax colors from `hl` (when it
/// matches the line) with changed words on a stronger background.
fn code_frags(line: &DiffLine, hl: Option<&Vec<(String, Color)>>) -> Vec<Frag> {
    let text = line.text();
    let (_, emph_bg) = kind_bgs(line.kind);
    let partial = line.segments.iter().any(|(e, _)| *e) && line.segments.iter().any(|(e, _)| !*e);
    // Byte ranges of the changed words.
    let mut emph: Vec<(usize, usize)> = Vec::new();
    if partial && line.kind != LineKind::Context {
        let mut at = 0;
        for (e, s) in &line.segments {
            if *e {
                emph.push((at, at + s.len()));
            }
            at += s.len();
        }
    }
    let spans: Vec<(String, Color)> = match hl {
        Some(spans) if spans.iter().map(|(t, _)| t.len()).sum::<usize>() == text.len() => {
            spans.clone()
        }
        _ => vec![(text.clone(), theme::fg())],
    };
    let mut out = Vec::new();
    let mut at = 0;
    for (s, color) in spans {
        let mut start = 0;
        // Split each syntax span where emphasis starts or stops.
        let mut cuts: Vec<usize> = emph
            .iter()
            .flat_map(|(a, b)| [*a, *b])
            .filter(|&c| c > at && c < at + s.len())
            .map(|c| c - at)
            .filter(|&c| s.is_char_boundary(c))
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        cuts.push(s.len());
        for cut in cuts {
            if cut <= start {
                continue;
            }
            let piece = &s[start..cut];
            let mid = at + start;
            let is_emph = emph.iter().any(|(a, b)| mid >= *a && mid < *b);
            out.push(Frag {
                text: piece.to_string(),
                fg: color,
                bg: if is_emph { emph_bg } else { None },
                bold: false,
            });
            start = cut;
        }
        at += s.len();
    }
    out
}

/// Clips runs to the columns `[skip, skip + width)`, expanding tabs.
pub(crate) fn clip(frags: Vec<Frag>, skip: usize, width: usize) -> Vec<Frag> {
    let mut out = Vec::new();
    let mut col = 0usize;
    let end = skip + width;
    for f in frags {
        let mut kept = String::new();
        for ch in f.text.chars() {
            let (s, w) = if ch == '\t' {
                ("    ".to_string(), 4)
            } else {
                (ch.to_string(), ch.width().unwrap_or(0))
            };
            if col >= skip && col + w <= end {
                kept.push_str(&s);
            }
            col += w;
            if col >= end {
                break;
            }
        }
        if !kept.is_empty() {
            out.push(Frag { text: kept, ..f });
        }
        if col >= end {
            break;
        }
    }
    out
}

fn line_no(n: Option<usize>, w: usize) -> String {
    match n {
        Some(n) => format!("{n:>w$} "),
        None => " ".repeat(w + 1),
    }
}

pub(crate) fn row_element(frags: Vec<Frag>, width: u32, bg: Option<Color>) -> AnyElement<'static> {
    element! {
        View(height: 1, width, flex_direction: FlexDirection::Row, overflow: Overflow::Hidden, background_color: bg.unwrap_or(theme::bg())) {
            #(frags.into_iter().filter(|f| !f.text.is_empty()).map(|f| {
                let weight = if f.bold { Weight::Bold } else { Weight::Normal };
                match f.bg {
                    Some(bg) => element! {
                        View(background_color: bg, flex_shrink: 0.0) {
                            Text(content: f.text, color: f.fg, weight, wrap: TextWrap::NoWrap)
                        }
                    }.into_any(),
                    None => element! {
                        View(flex_shrink: 0.0) {
                            Text(content: f.text, color: f.fg, weight, wrap: TextWrap::NoWrap)
                        }
                    }.into_any(),
                }
            }))
        }
    }
    .into_any()
}

impl DiffState {
    /// Frags for one side of a row: gutter + sign + code, clipped to `width`.
    fn side_frags(
        &self,
        line: Option<&DiffLine>,
        old_side: bool,
        unified: bool,
        num_w: usize,
        width: usize,
    ) -> (Vec<Frag>, Option<Color>) {
        let gutter_fg = theme::comment();
        let Some(line) = line else {
            let bg = Some(tint(theme::fg(), 0.04));
            return (vec![frag(" ".repeat(width), gutter_fg)], bg);
        };
        let (bg, _) = kind_bgs(line.kind);
        let mut out = Vec::new();
        if unified {
            out.push(frag(line_no(line.old_no, num_w), gutter_fg));
            out.push(frag(line_no(line.new_no, num_w), gutter_fg));
        } else {
            out.push(frag(
                line_no(if old_side { line.old_no } else { line.new_no }, num_w),
                gutter_fg,
            ));
        }
        let (sign, sign_fg) = match line.kind {
            LineKind::Context => (" ", gutter_fg),
            LineKind::Removed => ("-", theme::red()),
            LineKind::Added => ("+", theme::green()),
        };
        out.push(Frag {
            text: format!("{sign} "),
            fg: sign_fg,
            bg: None,
            bold: true,
        });
        let gutter: usize = out.iter().map(|f| f.text.chars().count()).sum();
        let hl = match line.kind {
            LineKind::Removed => line.old_no.and_then(|n| self.old_hl.get(n - 1)),
            _ => line.new_no.and_then(|n| self.new_hl.get(n - 1)),
        };
        let code = clip(
            code_frags(line, hl),
            self.hscroll,
            width.saturating_sub(gutter),
        );
        out.extend(code);
        (out, bg)
    }
}

/// Draws the diff view (and its picker) into a `width` × `height` pane.
pub fn view(state: &DiffState, width: u32, height: u32) -> AnyElement<'static> {
    let w = width as usize;
    let body_h = DiffState::body_height(height);
    let name = state
        .file
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    // ── Header ─────────────────────────────────────────────────────────────
    let header = element! {
        View(height: 1, width, flex_direction: FlexDirection::Row, background_color: theme::status_bg(), overflow: Overflow::Hidden) {
            View(background_color: theme::magenta(), padding_left: 1, padding_right: 1, flex_shrink: 0.0) {
                Text(content: "DIFF", color: theme::dark_bg(), weight: Weight::Bold)
            }
            View(padding_left: 1, flex_shrink: 0.0) {
                Text(content: name.clone(), color: theme::fg(), weight: Weight::Bold, wrap: TextWrap::NoWrap)
            }
            View(padding_left: 2, flex_shrink: 0.0) {
                Text(content: format!("− {}", state.cmp.a.label()), color: theme::red(), wrap: TextWrap::NoWrap)
            }
            View(padding_left: 1, flex_shrink: 0.0) {
                Text(content: "→", color: theme::comment())
            }
            View(padding_left: 1, flex_shrink: 1.0, overflow: Overflow::Hidden) {
                Text(content: format!("+ {}", state.cmp.b.label()), color: theme::green(), wrap: TextWrap::NoWrap)
            }
        }
    }
    .into_any();
    let layout = format!(
        "{} · {}",
        if state.split {
            "side by side"
        } else {
            "unified"
        },
        match state.context {
            Some(n) => format!("{n} lines of context"),
            None => "whole file".into(),
        }
    );
    let sub = element! {
        View(height: 1, width, flex_direction: FlexDirection::Row, padding_left: 1, overflow: Overflow::Hidden) {
            Text(content: state.cmp.summary(), color: theme::muted(), wrap: TextWrap::NoWrap)
            View(padding_left: 2, flex_shrink: 0.0) {
                Text(content: layout, color: theme::comment(), wrap: TextWrap::NoWrap)
            }
            #(state.notice.clone().map(|n| element! {
                View(padding_left: 2, flex_shrink: 0.0) {
                    Text(content: n, color: theme::yellow(), wrap: TextWrap::NoWrap)
                }
            }.into_any()))
        }
    }
    .into_any();

    // ── Body ───────────────────────────────────────────────────────────────
    let max_no = state
        .cmp
        .diff
        .as_ref()
        .and_then(|d| d.hunks.last())
        .map(|h| (h.old_start + h.old_len).max(h.new_start + h.new_len))
        .unwrap_or(1);
    let num_w = max_no.to_string().len().max(3);
    let mut body: Vec<AnyElement<'static>> = Vec::new();
    if let Some(problem) = state.cmp.problem() {
        body.push(row_element(
            vec![frag(format!("  {problem}"), theme::red())],
            width,
            None,
        ));
    } else if state.rows.is_empty() {
        let msg = match (&state.cmp.old, &state.cmp.new) {
            (Ok(diff::Content::Missing), Ok(diff::Content::Missing)) => {
                format!("  {name} doesn't exist on either side.")
            }
            _ => format!(
                "  ✓ {} and {} are identical.",
                state.cmp.a.label(),
                state.cmp.b.label()
            ),
        };
        body.push(row_element(vec![frag(msg, theme::green())], width, None));
    }
    for (i, row) in state
        .rows
        .iter()
        .enumerate()
        .skip(state.scroll)
        .take(body_h)
    {
        let selected = i == state.cursor;
        let d = state.cmp.diff.as_ref();
        let el = match *row {
            Row::Hunk(h) => {
                let header = d
                    .and_then(|d| d.hunks.get(h))
                    .map(|h| h.header())
                    .unwrap_or_default();
                let bg = tint(theme::blue(), if selected { 0.28 } else { 0.12 });
                row_element(
                    vec![Frag {
                        text: format!(" {header}"),
                        fg: theme::blue(),
                        bg: None,
                        bold: selected,
                    }],
                    width,
                    Some(bg),
                )
            }
            Row::Line(h, l) => {
                let line = state.line(h, l);
                let (mut frags, bg) =
                    state.side_frags(line, false, true, num_w, w.saturating_sub(1));
                frags.insert(0, cursor_mark(selected));
                row_element(frags, width, bg.or(selected.then(theme::surface)))
            }
            Row::Pair(h, l, r) => {
                let half = (w.saturating_sub(2)) / 2;
                let (lf, lbg) =
                    state.side_frags(l.and_then(|i| state.line(h, i)), true, false, num_w, half);
                let (rf, rbg) = state.side_frags(
                    r.and_then(|i| state.line(h, i)),
                    false,
                    false,
                    num_w,
                    w.saturating_sub(2 + half),
                );
                let sel_bg = selected.then(theme::surface);
                element! {
                    View(height: 1, width, flex_direction: FlexDirection::Row, overflow: Overflow::Hidden) {
                        #(Some(row_element(vec![cursor_mark(selected)], 1, sel_bg)))
                        #(Some(row_element(lf, half as u32, lbg.or(sel_bg))))
                        #(Some(row_element(vec![frag("│", theme::border())], 1, None)))
                        #(Some(row_element(rf, (w.saturating_sub(2 + half)) as u32, rbg.or(sel_bg))))
                    }
                }
                .into_any()
            }
        };
        body.push(el);
    }

    // ── Key hints ──────────────────────────────────────────────────────────
    let hints: &[(&str, &str)] = &[
        ("J/K", "file"),
        ("a", "from"),
        ("b", "to"),
        ("s", "swap"),
        ("v", "split"),
        ("c", "context"),
        ("] [", "hunk"),
        ("h l", "scroll"),
        ("⏎", "go to line"),
        ("q", "close"),
    ];
    let hint_bar = element! {
        View(height: 1, width, flex_direction: FlexDirection::Row, overflow: Overflow::Hidden, padding_left: 1) {
            #(hints.iter().map(|(k, d)| element! {
                View(flex_shrink: 0.0, padding_right: 2, flex_direction: FlexDirection::Row) {
                    Text(content: *k, color: theme::yellow(), weight: Weight::Bold)
                    Text(content: format!(" {d}"), color: theme::comment())
                }
            }.into_any()))
        }
    }
    .into_any();

    let picker = state.picker.as_ref().map(|p| picker_view(p, width, height));

    element! {
        View(width, height, flex_direction: FlexDirection::Column, background_color: theme::bg()) {
            #(Some(header))
            #(Some(sub))
            View(flex_grow: 1.0, flex_direction: FlexDirection::Column, overflow: Overflow::Hidden) {
                #(body)
            }
            #(Some(hint_bar))
            #(picker)
        }
    }
    .into_any()
}

fn cursor_mark(selected: bool) -> Frag {
    if selected {
        Frag {
            text: "▌".into(),
            fg: theme::magenta(),
            bg: None,
            bold: false,
        }
    } else {
        frag(" ", theme::bg())
    }
}

/// The side chooser, centered over the diff.
fn picker_view(p: &Picker, width: u32, height: u32) -> AnyElement<'static> {
    let panel_w = width.saturating_sub(6).clamp(20, 90);
    let panel_h = height.saturating_sub(4).clamp(6, 24);
    let list_h = panel_h.saturating_sub(5) as usize;
    let matches = p.matches();
    let start = p.selected.saturating_sub(list_h.saturating_sub(1));
    let inner = panel_w.saturating_sub(4) as usize;
    let title = match p.which {
        Pick::From => "Compare from (old side)",
        Pick::To => "Compare to (new side)",
    };
    let rows: Vec<AnyElement<'static>> = matches
        .iter()
        .enumerate()
        .skip(start)
        .take(list_h)
        .map(|(i, c)| {
            let sel = i == p.selected;
            let label_w = 22.min(inner);
            let label: String = c.label.chars().take(label_w).collect();
            let label = format!("{label:<label_w$}");
            let group_w = 9usize;
            let detail_w = inner.saturating_sub(label_w + group_w + 2);
            let detail: String = c.detail.chars().take(detail_w).collect();
            let detail = format!(" {detail:<detail_w$}");
            let group = match c.group {
                "Commits touching this file" => "commit",
                "Branches" => "branch",
                "Remote branches" => "remote",
                "Tags" => "tag",
                "Other files" => "file",
                "Stash" => "stash",
                _ => "",
            };
            row_element(
                vec![
                    Frag {
                        text: label,
                        fg: theme::fg(),
                        bg: None,
                        bold: sel,
                    },
                    frag(detail, theme::muted()),
                    frag(format!(" {group:>group_w$}"), theme::comment()),
                ],
                inner as u32,
                Some(if sel {
                    tint(theme::blue(), 0.25)
                } else {
                    theme::status_bg()
                }),
            )
        })
        .collect();
    let empty_hint = matches.is_empty().then(|| {
        element! {
            View(height: 1) {
                Text(content: "No match — Enter uses what you typed (a revision, rev:path, or a file path)", color: theme::comment(), wrap: TextWrap::NoWrap)
            }
        }
        .into_any()
    });
    element! {
        View(position: Position::Absolute, width, height, justify_content: JustifyContent::Center, align_items: AlignItems::Center) {
            View(
                width: panel_w,
                height: panel_h,
                flex_direction: FlexDirection::Column,
                background_color: theme::status_bg(),
                border_style: BorderStyle::Round,
                border_color: theme::magenta(),
                padding_left: 1,
                padding_right: 1,
                overflow: Overflow::Hidden,
            ) {
                View(height: 1, flex_direction: FlexDirection::Row) {
                    Text(content: title, color: theme::magenta(), weight: Weight::Bold, wrap: TextWrap::NoWrap)
                    View(flex_grow: 1.0) {}
                    Text(content: format!("{} of {}", matches.len(), p.choices.len()), color: theme::comment())
                }
                View(height: 1, flex_direction: FlexDirection::Row) {
                    Text(content: "› ", color: theme::blue(), weight: Weight::Bold)
                    Text(content: p.filter.clone(), color: theme::fg(), wrap: TextWrap::NoWrap)
                    View(background_color: theme::fg(), width: 1) { Text(content: " ") }
                }
                View(height: 1) {
                    Text(content: "─".repeat(inner), color: theme::border(), wrap: TextWrap::NoWrap)
                }
                View(flex_grow: 1.0, flex_direction: FlexDirection::Column) {
                    #(rows)
                    #(empty_hint)
                }
                View(height: 1) {
                    Text(content: "type to filter · ↑↓ choose · Enter pick · Esc cancel", color: theme::comment(), wrap: TextWrap::NoWrap)
                }
            }
        }
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with(old: &str, new: &str) -> (DiffState, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rivas_dv_{}_{}",
            std::process::id(),
            old.len() + new.len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.md");
        std::fs::write(&f, old).unwrap();
        (
            DiffState::new(&f, Some(new.to_string()), Side::Worktree, Side::Buffer),
            dir,
        )
    }

    #[test]
    fn keys_move_swap_and_relayout() {
        let (mut s, dir) = state_with("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(s.cmp.summary(), "+2 −1 in 1 hunk");
        assert_eq!(s.rows.len(), 1 + 5);
        s.handle_key(KeyCode::Char('j'), false, 20);
        s.handle_key(KeyCode::Char('j'), false, 20);
        // Cursor on the removed `b`: Enter goes to the buffer's line... `b`
        // has no buffer line, so the hunk's next added line is used instead.
        s.handle_key(KeyCode::Char('v'), false, 20);
        assert!(s.split);
        // Side by side pairs b/B: header + a, b|B, c, d.
        assert_eq!(s.rows.len(), 1 + 4);
        s.handle_key(KeyCode::Char('s'), false, 20);
        assert_eq!(s.a(), &Side::Buffer);
        assert_eq!(s.handle_key(KeyCode::Char('q'), false, 20), Outcome::Close);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_jumps_to_the_current_text() {
        let (mut s, dir) = state_with("a\nb\nc\n", "a\nb\nX\nc\n");
        // header, a, b, +X, c
        for _ in 0..3 {
            s.handle_key(KeyCode::Down, false, 20);
        }
        assert_eq!(s.handle_key(KeyCode::Enter, false, 20), Outcome::Jump(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn picker_filters_and_accepts_typed_specs() {
        let (mut s, dir) = state_with("one\n", "two\n");
        std::fs::write(dir.join("other.md"), "one\nthree\n").unwrap();
        s.handle_key(KeyCode::Char('b'), false, 20);
        assert!(s.picker.is_some());
        for c in "other".chars() {
            s.handle_key(KeyCode::Char(c), false, 20);
        }
        s.handle_key(KeyCode::Enter, false, 20);
        assert!(s.picker.is_none());
        assert_eq!(s.b(), &Side::File("other.md".into()));
        assert_eq!(s.cmp.summary(), "+1 −0 in 1 hunk");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn emphasis_splits_syntax_spans() {
        let d = diff::diff_text("let quick = 1;\n", "let slow = 1;\n", Some(3));
        let added = d.hunks[0]
            .lines
            .iter()
            .find(|l| l.kind == LineKind::Added)
            .unwrap();
        let frags = code_frags(added, None);
        let text: String = frags.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(text, "let slow = 1;");
        assert!(
            frags
                .iter()
                .any(|f| f.bg.is_some() && f.text.contains("slow"))
        );
        assert!(frags.iter().any(|f| f.bg.is_none()));
    }

    #[test]
    fn clipping_scrolls_and_expands_tabs() {
        let out = clip(vec![frag("\tabcdef", theme::fg())], 2, 5);
        let text: String = out.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(text, "abc");
    }
}
