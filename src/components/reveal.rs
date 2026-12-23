//! Partial source reveal: instead of turning a whole block into Markdown
//! source, only the part under the cursor switches — a list item, a table
//! row, or one block inside a quote or footnote.
//!
//! Containers receive a [`Reveal`] and either hand a narrowed one to a child
//! container, or call [`Reveal::source`] for a leaf's byte range.

use std::sync::Arc;

use iocraft::prelude::*;

use crate::components::blocks_renderer::{ScrollIntoViewContainer, locate_cursor, with_edit_marker};
use crate::components::highlight::{MARKDOWN, UseHighlight};
use crate::components::raw_buffer::{CursorStyle, RawBuffer, RawState};
use crate::document::model::{Block, ListItem};
use crate::theme;

/// The editor's cursor and selection, handed down into a block so it can show
/// source for just the parts they touch. All offsets are document bytes.
#[derive(Clone)]
pub struct Reveal {
    /// The whole document text.
    pub content: Arc<String>,
    /// Start of the region being rendered (the start of a line).
    pub start: usize,
    /// End of that region, including any blank lines after it that belong to
    /// it.
    pub end: usize,
    /// Columns the region is indented from the top-level block, undone by
    /// revealed source so it keeps the columns it has in the file.
    pub indent: u32,
    /// Cursor offset, when the cursor is in the top-level block.
    pub cursor: Option<usize>,
    /// How to draw the cursor.
    pub cursor_style: CursorStyle,
    /// Visual-mode selection, both ends inclusive.
    pub selection: Option<(usize, usize)>,
    /// Color of the edit marker next to the part holding the cursor.
    pub marker: Color,
    /// `true` on the frame the cursor moved, to scroll it into view.
    pub cursor_moved: bool,
    /// Handle for that scrolling.
    pub scroll_handle: Option<Ref<ScrollViewHandle>>,
}

/// Byte offset of the start of the line containing `off`.
pub fn line_start(text: &str, off: usize) -> usize {
    text[..off.min(text.len())].rfind('\n').map_or(0, |i| i + 1)
}

/// Whether a line only separates blocks: blank, or just quote markers.
fn is_separator(line: &str) -> bool {
    line.chars().all(|c| c.is_whitespace() || c == '>')
}

impl Reveal {
    /// The same state for the sub-region `start..end`.
    pub fn narrowed(&self, start: usize, end: usize) -> Reveal {
        Reveal { start, end: end.max(start), ..self.clone() }
    }

    /// The same state for content drawn `columns` further right.
    pub fn indented(mut self, columns: u32) -> Reveal {
        self.indent += columns;
        self
    }

    /// The cursor's offset, if it is within `start..end`.
    pub fn cursor_in(&self, start: usize, end: usize) -> Option<usize> {
        let len = self.content.len();
        self.cursor
            .filter(|&c| c >= start && (c < end || (c == end && end == len)))
    }

    /// The part of the selection within `start..end`.
    fn selection_in(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        self.selection.filter(|&(a, b)| a < end && b >= start)
    }

    /// One region per child block, covering this whole region: each child
    /// owns the lines from its first to the next child's first.
    pub fn child_regions(&self, blocks: &[Block]) -> Vec<Reveal> {
        let starts: Vec<usize> = blocks
            .iter()
            .enumerate()
            .map(|(i, b)| if i == 0 { self.start } else { line_start(&self.content, b.span().0) })
            .collect();
        (0..blocks.len())
            .map(|i| self.narrowed(starts[i], starts.get(i + 1).copied().unwrap_or(self.end)))
            .collect()
    }

    /// The source view of `start..end`, when the cursor or selection is there.
    pub fn source(&self, start: usize, end: usize) -> Option<AnyElement<'static>> {
        let (raw, marker, has_cursor) = self.raw_state(start, end)?;
        let cursor_row = raw.cursor_line.map(|r| r as i32);
        let view: Arc<dyn Fn() -> AnyElement<'static> + Send + Sync> = Arc::new(move || {
            with_edit_marker(element!(SourceLines(raw: Some(raw.clone()))).into_any(), marker)
        });
        let body = if has_cursor {
            self.follow_cursor(view, cursor_row, start)
        } else {
            view()
        };
        Some(
            element! {
                View(flex_direction: FlexDirection::Column, margin_left: -(self.indent as i32)) {
                    #(Some(body))
                }
            }
            .into_any(),
        )
    }

    /// Wraps `view` so the document scrolls to keep it visible.
    pub fn follow_cursor(
        &self,
        view: Arc<dyn Fn() -> AnyElement<'static> + Send + Sync>,
        cursor_row: Option<i32>,
        identity: usize,
    ) -> AnyElement<'static> {
        element! {
            ScrollIntoViewContainer(
                scroll_handle: self.scroll_handle,
                cursor_moved: self.cursor_moved,
                child: Some(view),
                cursor_row: cursor_row,
                block_identity: Some(identity as i32),
            )
        }
        .into_any()
    }

    /// The raw text, cursor and selection for `start..end`, the marker color
    /// and whether the cursor is there. `None` when neither touches it.
    pub fn raw_state(&self, start: usize, end: usize) -> Option<(RawState, Color, bool)> {
        let cursor = self.cursor_in(start, end);
        let selected = self.selection_in(start, end);
        if cursor.is_none() && selected.is_none() {
            return None;
        }

        let mut text = &self.content[start..end];
        let rel = cursor.map(|c| c - start);
        // Drop the lines separating this part from what follows, unless the
        // cursor is on one of them.
        loop {
            let body = text.strip_suffix('\n').unwrap_or(text);
            let last = line_start(body, body.len());
            if body.len() < text.len() && rel.is_none_or(|r| r < text.len()) {
                text = body;
            } else if last > 0 && is_separator(&body[last..]) && rel.is_none_or(|r| r < last) {
                text = &body[..last];
            } else {
                break;
            }
        }
        let (cursor_line, cursor_col) =
            rel.map_or((None, 0), |r| locate_cursor(text, r.min(text.len())));
        let last = (start + text.len()).saturating_sub(1);
        let raw = RawState {
            text: text.to_string(),
            cursor_line,
            cursor_col,
            cursor_style: self.cursor_style,
            selection: selected.map(|(a, b)| (a.max(start) - start, b.min(last).saturating_sub(start))),
            highlight: None,
        };
        let marker = if cursor.is_some() { self.marker } else { theme::magenta() };
        Some((raw, marker, cursor.is_some()))
    }
}

/// How one list item splits between its own source and its nested lists.
pub struct ItemParts {
    /// Byte range of the item's own lines (without the nested lists).
    pub own: (usize, usize),
    /// Index in the item's content where the trailing nested lists begin.
    pub nested_from: usize,
    /// One [`Reveal`] per trailing nested list, bounded to that list.
    pub nested: Vec<Reveal>,
}

/// Splits `item` for revealing. `next_item` is the offset of the following
/// item, if there is one.
///
/// An item's own lines run from its marker to its first trailing nested list,
/// so a parent and its children reveal independently. An item with text
/// *after* a nested list is kept whole.
pub fn item_parts(reveal: &Reveal, item: &ListItem, first: bool, next_item: Option<usize>) -> ItemParts {
    let text = reveal.content.as_str();
    let start = if first { reveal.start } else { line_start(text, item.span.0) };
    let end = next_item.map_or(reveal.end, |off| line_start(text, off));

    let nested_from = item
        .content
        .iter()
        .rposition(|b| !matches!(b, Block::List { .. }))
        .map_or(0, |i| i + 1);
    let starts: Vec<usize> = item.content[nested_from..]
        .iter()
        .map(|b| line_start(text, b.span().0))
        .collect();
    let own_end = starts.first().copied().unwrap_or(end);

    // `nested` is indexed like the slice of trailing lists.
    let nested = (0..starts.len())
        .map(|i| reveal.narrowed(starts[i], starts.get(i + 1).copied().unwrap_or(end)))
        .collect();

    ItemParts {
        own: (start, own_end.max(start)),
        nested_from,
        nested,
    }
}

#[derive(Default, Props)]
pub(crate) struct SourceLinesProps {
    pub(crate) raw: Option<RawState>,
}

/// Highlighted Markdown source with the cursor.
#[component]
pub(crate) fn SourceLines(props: &SourceLinesProps, mut hooks: Hooks) -> impl Into<AnyElement<'static>> {
    let source = props.raw.as_ref().map(|r| r.text.as_str()).unwrap_or("");
    let highlighted = hooks.use_cached_highlight(source, MARKDOWN, theme::fg());
    let raw = props.raw.clone().map(|mut raw| {
        raw.highlight = Some(highlighted);
        raw
    });
    element! {
        View(background_color: theme::dark_bg()) {
            RawBuffer(raw: raw, color: theme::fg())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::blocks_renderer::BlocksRenderer;
    use crate::document::parser::parse_markdown;

    fn reveal_for(source: &str, cursor: Option<usize>, selection: Option<(usize, usize)>) -> Reveal {
        Reveal {
            content: Arc::new(source.to_string()),
            start: 0,
            end: source.len(),
            indent: 0,
            cursor,
            cursor_style: CursorStyle::Block,
            selection,
            marker: theme::green(),
            cursor_moved: false,
            scroll_handle: None,
        }
    }

    /// Renders `source` with the cursor on `at` (or a selection), as trimmed
    /// rows. The edit gutter is padded in so the marker's negative margin has
    /// somewhere to go.
    fn render(source: &str, at: Option<&str>, selection: Option<(&str, &str)>) -> Vec<String> {
        let find = |s: &str| source.find(s).unwrap();
        render_at(source, at.map(find), selection.map(|(a, b)| (find(a), find(b))))
    }

    fn render_at(source: &str, cursor: Option<usize>, selection: Option<(usize, usize)>) -> Vec<String> {
        let doc = parse_markdown(source);
        let out = element! {
            View(width: 40, padding_left: 3, flex_direction: FlexDirection::Column) {
                BlocksRenderer(
                    blocks: std::sync::Arc::new(doc.blocks),
                    reveal: Some(reveal_for(source, cursor, selection)),
                    tight: true,
                )
            }
        }
        .to_string();
        out.lines().map(|l| l.trim_end().to_string()).collect()
    }

    #[test]
    fn only_the_item_under_the_cursor_shows_source() {
        let out = render("- **one**\n- **two**\n- **three**\n", Some("two"), None);
        assert_eq!(out, ["   • one", " ▎ - **two**", "   • three"]);
    }

    #[test]
    fn parent_reveals_without_its_children() {
        let out = render("- **top**\n  - **child**\n- **next**\n", Some("top"), None);
        assert_eq!(out, [" ▎ - **top**", "     ◦ child", "   • next"]);
    }

    #[test]
    fn nested_item_keeps_its_source_indentation() {
        let out = render("- a\n  - b\n    - **c**\n- d\n", Some("c*"), None);
        assert_eq!(out, ["   • a", "     ◦ b", " ▎     - **c**", "   • d"]);
    }

    #[test]
    fn ordered_numbers_stay_put_around_the_revealed_item() {
        let out = render("1. one\n2. **two**\n3. three\n", Some("two"), None);
        assert_eq!(out, ["   1. one", " ▎ 2. **two**", "   3. three"]);
    }

    #[test]
    fn continuation_lines_belong_to_their_item() {
        let out = render("- one\n  **more**\n- two\n", Some("more"), None);
        assert_eq!(out, [" ▎ - one", " ▎   **more**", "   • two"]);
    }

    #[test]
    fn selection_reveals_every_item_it_touches() {
        let out = render("- **a**\n- **b**\n- **c**\n", Some("b"), Some(("a", "b")));
        assert_eq!(out, [" ▎ - **a**", " ▎ - **b**", "   • c"]);
    }

    #[test]
    fn cursor_after_the_last_item_goes_to_the_deepest_one() {
        let src = "- a\n  - **b**\n\n";
        let out = render_at(src, Some(src.len() - 1), None);
        assert_eq!(out[0], "   • a");
        assert_eq!(out[1], " ▎   - **b**");
    }

    const TABLE: &str = "| Name | Qty |\n|------|----:|\n| Apple | 3 |\n| **Pear** | 12 |\n";

    #[test]
    fn table_reveals_one_row() {
        let out = render(TABLE, Some("Pear"), None).join("\n");
        assert!(out.contains("▎ │| **Pear** | 12 |"), "{out}");
        assert!(out.contains("Name") && !out.contains("| Name"), "{out}");
        assert!(out.contains("Apple") && !out.contains("| Apple"), "{out}");
    }

    #[test]
    fn table_reveals_header_and_delimiter_lines() {
        let header = render(TABLE, Some("Name"), None).join("\n");
        assert!(header.contains("| Name | Qty |"), "{header}");
        assert!(!header.contains("| Apple"), "{header}");
        let delimiter = render(TABLE, Some("---"), None).join("\n");
        assert!(delimiter.contains("|------|----:|"), "{delimiter}");
        assert!(!delimiter.contains("| Name"), "{delimiter}");
    }

    #[test]
    fn quote_reveals_one_paragraph_with_its_marker() {
        let out = render("> **one**\n>\n> **two**\n>\n> **three**\n", Some("two"), None);
        let text = out.join("\n");
        assert!(text.contains("▎ > **two**"), "{text}");
        assert!(text.contains("one") && !text.contains("> **one"), "{text}");
        assert!(text.contains("three") && !text.contains("> **three"), "{text}");
    }

    #[test]
    fn list_inside_a_quote_reveals_one_item() {
        let text = render("> - **a**\n> - **b**\n", Some("b"), None).join("\n");
        assert!(text.contains("▎ > - **b**"), "{text}");
        assert!(text.contains("• a"), "{text}");
    }

    #[test]
    fn footnote_reveals_its_label_with_the_first_paragraph() {
        let src = "[^1]: **first**\n\n    **second**\n";
        let first = render(src, Some("first"), None).join("\n");
        assert!(first.contains("▎ [^1]: **first**"), "{first}");
        assert!(!first.contains("**second"), "{first}");
        let second = render(src, Some("second"), None).join("\n");
        assert!(second.contains("**second**"), "{second}");
        assert!(!second.contains("**first"), "{second}");
    }
}
