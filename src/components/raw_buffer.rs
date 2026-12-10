use iocraft::prelude::*;

use crate::components::blocks_renderer::with_edit_marker;
use crate::theme;

/// How the editing cursor is drawn inside a raw (source) block.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorStyle {
    /// Normal / Visual mode: the character under the cursor is inverted.
    #[default]
    Block,
    /// Insert mode: the character under the cursor sits on an accent-colored
    /// cell, so the insertion point is unmistakable without shifting text.
    Insert,
    /// A pending operator (`d`, `c`, `y`…): an underscore placeholder.
    Operator,
}

/// Raw buffer + cursor info used to render a block's source while editing.
#[derive(Clone, Default)]
pub struct RawState {
    /// The raw source text of the block (`span.0..span.1`).
    pub text: String,
    /// Zero-indexed line within the block the cursor is on (`None` when the
    /// cursor is outside this block, e.g. a block that is only selected).
    pub cursor_line: Option<usize>,
    /// Byte offset of the cursor within that line.
    pub cursor_col: usize,
    /// How to draw the cursor.
    pub cursor_style: CursorStyle,
    /// Visual-mode selection as an inclusive byte range relative to `text`.
    pub selection: Option<(usize, usize)>,
    /// Optional per-line syntax-highlighted spans (byte-aligned with `text`).
    pub highlight: Option<Vec<Vec<(String, Color)>>>,
}

/// Per-line decoration for source files with a code outline: the marker
/// beside the current scope, and closed folds. Line numbers are file-wide.
#[derive(Clone)]
pub struct LineDecor {
    /// File line number of the block's first line.
    pub first_row: usize,
    /// Lines the marker runs beside (inclusive), and its color.
    pub marked: Option<((usize, usize), Color)>,
    /// Closed folds as `(header line, last line)`.
    pub folds: std::sync::Arc<Vec<(usize, usize)>>,
}

impl LineDecor {
    /// Whether line `idx` of the block is inside a closed fold.
    pub fn is_hidden(&self, idx: usize) -> bool {
        let row = self.first_row + idx;
        self.folds.iter().any(|&(a, b)| a < row && row <= b)
    }

    /// Adds the fold summary and scope marker to line `idx` of the block;
    /// `None` when a closed fold hides it.
    pub fn line(&self, idx: usize, mut contents: Vec<MixedTextContent>) -> Option<AnyElement<'static>> {
        if self.is_hidden(idx) {
            return None;
        }
        let row = self.first_row + idx;
        // Several folds can start on one line; the longest one wins.
        if let Some(end) = self.folds.iter().filter(|f| f.0 == row).map(|f| f.1).max() {
            let hidden = end - row;
            let noun = if hidden == 1 { "line" } else { "lines" };
            contents.push(MixedTextContent::new(format!("  ⋯ {hidden} {noun}")).color(theme::comment()));
        }
        let text = element!(MixedText(contents: contents, wrap: TextWrap::Wrap)).into_any();
        Some(match self.marked {
            Some(((a, b), color)) if a <= row && row <= b => with_edit_marker(text, color),
            _ => text,
        })
    }
}

/// Props for the [`RawBuffer`] component.
#[derive(Default, Props)]
pub struct RawBufferProps {
    /// Raw buffer + cursor state. When `None`, renders nothing.
    pub raw: Option<RawState>,
    /// Foreground color for the raw text (used when highlighting is absent).
    pub color: Option<Color>,
    /// Scope marker and folds, for source files.
    pub decor: Option<LineDecor>,
}

/// Per-character styling class used to group a line into styled runs.
#[derive(Clone, Copy, PartialEq)]
enum Cell {
    Plain(Color),
    Selected,
    Cursor(Color),
}

/// Lines longer than this (in bytes) are shown as a window of about this many
/// bytes. A minified bundle or a base64 data URI can be megabytes on one line;
/// laying all of it out (tens of thousands of wrapped rows) on every frame made
/// scrolling crawl. The text itself is untouched and stays editable.
pub const LONG_LINE: usize = 1500;

/// The byte range of `line` to display: `None` for the whole (short) line,
/// else a [`LONG_LINE`]-sized window at the start, or around `focus` (the
/// cursor) when it is on the line. Both ends fall on char boundaries.
pub fn display_window(line: &str, focus: Option<usize>) -> Option<(usize, usize)> {
    if line.len() <= LONG_LINE {
        return None;
    }
    let mut a = focus.map_or(0, |f| f.min(line.len()).saturating_sub(LONG_LINE / 2));
    a = a.min(line.len() - LONG_LINE);
    while !line.is_char_boundary(a) {
        a -= 1;
    }
    let mut b = (a + LONG_LINE).min(line.len());
    while !line.is_char_boundary(b) {
        b += 1;
    }
    Some((a, b))
}

/// The part of the highlighted `spans` (one line) that covers bytes `a..b`.
pub fn clip_spans(spans: &[(String, Color)], a: usize, b: usize) -> Vec<(String, Color)> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    for (text, color) in spans {
        let (start, end) = (pos, pos + text.len());
        pos = end;
        if end <= a || start >= b {
            continue;
        }
        let from = a.max(start) - start;
        let to = b.min(end) - start;
        if text.is_char_boundary(from) && text.is_char_boundary(to) {
            out.push((text[from..to].to_string(), *color));
        }
    }
    out
}

/// Dim markers shown before / after a clipped long line.
pub fn clip_markers(len: usize, a: usize, b: usize) -> (Option<String>, Option<String>) {
    let human = |n: usize| {
        if n >= 1024 * 1024 {
            format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
        } else if n >= 1024 {
            format!("{:.1} KB", n as f64 / 1024.0)
        } else {
            format!("{n} bytes")
        }
    };
    (
        (a > 0).then(|| format!("… {} before · ", human(a))),
        (b < len).then(|| format!(" … {} more on this line", human(len - b))),
    )
}

/// Builds the styled segments of one logical source line.
///
/// `line_start` is the byte offset of the line within the block text, so the
/// (block-relative) selection range can be intersected with it. The cursor
/// (if on this line) is a style-only change: it never inserts or removes
/// characters, so the wrapped width of the line never depends on where the
/// cursor sits — the text does not jitter while you type or move.
fn build_line_contents(
    spans: &[(String, Color)],
    line_start: usize,
    cursor_col: Option<usize>,
    style: CursorStyle,
    selection: Option<(usize, usize)>,
    fg: Color,
) -> Vec<MixedTextContent> {
    let cursor_color = |token: Color| match style {
        CursorStyle::Insert => theme::green(),
        _ => token,
    };

    let mut runs: Vec<(Cell, String)> = Vec::new();
    let mut push = |cell: Cell, s: &str| match runs.last_mut() {
        Some((c, text)) if *c == cell && !matches!(cell, Cell::Cursor(_)) => text.push_str(s),
        _ => runs.push((cell, s.to_string())),
    };

    let mut pos = 0usize; // byte offset within the line
    let mut cursor_drawn = false;
    for (text, color) in spans {
        for ch in text.chars() {
            let abs = line_start + pos;
            let mut buf = [0u8; 4];
            let s: &str = ch.encode_utf8(&mut buf);
            if Some(pos) == cursor_col && !cursor_drawn {
                cursor_drawn = true;
                let glyph = if style == CursorStyle::Operator { "_" } else { s };
                push(Cell::Cursor(cursor_color(*color)), glyph);
            } else if selection.is_some_and(|(a, b)| abs >= a && abs <= b) {
                push(Cell::Selected, s);
            } else {
                push(Cell::Plain(*color), s);
            }
            pos += ch.len_utf8();
        }
    }
    // Cursor past the end of the line (or on an empty line): draw a trailing
    // cell so the position is always visible.
    if let Some(col) = cursor_col {
        if !cursor_drawn && col >= pos {
            push(Cell::Cursor(cursor_color(fg)), " ");
        }
    }

    runs.into_iter()
        .map(|(cell, text)| match cell {
            Cell::Plain(c) => MixedTextContent::new(text).color(c),
            Cell::Selected => MixedTextContent::new(text).color(theme::magenta()).invert(),
            Cell::Cursor(c) => MixedTextContent::new(text)
                .color(c)
                .weight(Weight::Bold)
                .invert(),
        })
        .collect()
}

/// Renders raw source lines with syntax highlighting, the editing cursor and
/// any visual selection.
///
/// Each logical line is a single [`MixedText`], so wrapping is measured over
/// the full line. Normal, Insert and Visual mode all render through this one
/// component, so switching modes changes only the cursor color — never the
/// block's layout or highlighting.
#[component]
pub fn RawBuffer(props: &RawBufferProps, _hooks: Hooks) -> impl Into<AnyElement<'static>> {
    let fg = props.color.unwrap_or(theme::fg());

    let lines = props.raw.clone().map(|raw| {
        let highlight = raw.highlight.clone();
        let mut line_start = 0usize;
        raw.text
            .split('\n')
            .enumerate()
            .filter_map(|(idx, line)| {
                let mut spans: Vec<(String, Color)> = highlight
                    .as_ref()
                    .and_then(|h| h.get(idx).cloned())
                    .unwrap_or_else(|| vec![(line.to_string(), fg)]);
                // Highlighters may drop or alter text (e.g. trailing
                // whitespace); fall back to the plain line so cursor and
                // selection offsets always line up with the real bytes.
                if spans.iter().map(|(t, _)| t.len()).sum::<usize>() != line.len() {
                    spans = vec![(line.to_string(), fg)];
                }
                let cursor_col = (Some(idx) == raw.cursor_line).then_some(raw.cursor_col);
                // Very long lines: draw only a window (around the cursor
                // when it is on the line).
                let window = display_window(line, cursor_col);
                let (shown, start, col) = match window {
                    Some((a, b)) => (clip_spans(&spans, a, b), line_start + a, cursor_col.map(|c| c.saturating_sub(a))),
                    None => (spans, line_start, cursor_col),
                };
                let mut contents = build_line_contents(
                    &shown,
                    start,
                    col,
                    raw.cursor_style,
                    raw.selection,
                    fg,
                );
                if let Some((a, b)) = window {
                    let (before, after) = clip_markers(line.len(), a, b);
                    if let Some(m) = before {
                        contents.insert(0, MixedTextContent::new(m).color(theme::comment()));
                    }
                    if let Some(m) = after {
                        contents.push(MixedTextContent::new(m).color(theme::comment()));
                    }
                }
                line_start += line.len() + 1;
                match &props.decor {
                    Some(decor) => decor.line(idx, contents),
                    None => Some(element!(MixedText(contents: contents, wrap: TextWrap::Wrap)).into_any()),
                }
            })
            .collect::<Vec<_>>()
    });

    element! {
        View(flex_direction: FlexDirection::Column) {
            #(lines.into_iter().flatten())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(parts: &[MixedTextContent]) -> Vec<String> {
        parts.iter().map(|p| p.text.clone()).collect()
    }

    #[test]
    fn long_lines_show_a_window() {
        let line = "x".repeat(LONG_LINE * 4);
        assert_eq!(display_window("short", None), None);
        assert_eq!(display_window(&line, None), Some((0, LONG_LINE)));
        // Centered on the cursor, clamped at the end.
        assert_eq!(display_window(&line, Some(LONG_LINE * 2)), Some((LONG_LINE * 2 - LONG_LINE / 2, LONG_LINE * 2 + LONG_LINE / 2)));
        assert_eq!(display_window(&line, Some(line.len())), Some((line.len() - LONG_LINE, line.len())));
        // Never splits a multibyte char.
        let wide = "é".repeat(LONG_LINE);
        let (a, b) = display_window(&wide, Some(LONG_LINE + 1)).unwrap();
        assert!(wide.is_char_boundary(a) && wide.is_char_boundary(b));
    }

    #[test]
    fn clipping_keeps_colors_and_bytes() {
        let spans = vec![("abc".to_string(), theme::fg()), ("defg".to_string(), theme::red())];
        let clipped = clip_spans(&spans, 2, 5);
        assert_eq!(clipped.iter().map(|(t, _)| t.as_str()).collect::<String>(), "cde");
        assert_eq!(clipped[1].1, theme::red());
    }

    #[test]
    fn cursor_splits_line_without_changing_text() {
        let spans = vec![("hello".to_string(), theme::fg())];
        let parts = build_line_contents(&spans, 0, Some(2), CursorStyle::Block, None, theme::fg());
        assert_eq!(texts(&parts), vec!["he", "l", "lo"]);
        assert!(parts[1].invert);
    }

    #[test]
    fn cursor_past_end_appends_cell() {
        let spans = vec![("hi".to_string(), theme::fg())];
        let parts = build_line_contents(&spans, 0, Some(2), CursorStyle::Insert, None, theme::fg());
        assert_eq!(texts(&parts), vec!["hi", " "]);
    }

    #[test]
    fn selection_is_inclusive_and_offset_by_line_start() {
        let spans = vec![("abcdef".to_string(), theme::fg())];
        // Line starts at byte 10 of the block; select bytes 11..=12 → "bc".
        let parts = build_line_contents(&spans, 10, None, CursorStyle::Block, Some((11, 12)), theme::fg());
        assert_eq!(texts(&parts), vec!["a", "bc", "def"]);
        assert!(parts[1].invert);
    }

    #[test]
    fn operator_cursor_draws_underscore() {
        let spans = vec![("ab".to_string(), theme::fg())];
        let parts = build_line_contents(&spans, 0, Some(0), CursorStyle::Operator, None, theme::fg());
        assert_eq!(texts(&parts), vec!["_", "b"]);
    }
}
