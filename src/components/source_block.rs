use std::sync::Arc;

use iocraft::prelude::*;

use crate::components::raw_buffer::{
    LineDecor, RawBuffer, RawState, clip_markers, clip_spans, display_window,
};
use crate::document::model::SourceLine;
use crate::theme;

/// Properties for the [`SourceBlock`] component.
#[derive(Default, Props)]
pub struct SourceBlockProps {
    /// Highlighted lines of this chunk (see [`crate::document::source`]).
    pub lines: Arc<Vec<SourceLine>>,
    /// Raw buffer + cursor when the chunk is being edited.
    pub raw: Option<RawState>,
    /// Scope marker and folds, for languages with a code outline.
    pub decor: Option<LineDecor>,
}

/// One chunk of a source or plain-text file. The rendered and the editable
/// views draw the same highlighted lines in the same place, so moving the
/// cursor into a chunk only adds the cursor; nothing shifts.
#[component]
pub fn SourceBlock(props: &SourceBlockProps, _hooks: Hooks) -> impl Into<AnyElement<'static>> {
    if let Some(mut raw) = props.raw.clone() {
        // Raw lines pair 1:1 with the highlighted ones; a line the cursor
        // adds past the end (after the final newline) falls back to plain.
        raw.highlight = Some(props.lines.iter().map(|l| l.to_vec()).collect());
        return element! {
            View(flex_direction: FlexDirection::Column) {
                RawBuffer(raw: raw, color: theme::fg(), decor: props.decor.clone())
            }
        };
    }

    element! {
        View(flex_direction: FlexDirection::Column) {
            #(props.lines.iter().enumerate().filter_map(|(idx, spans)| {
                // Very long lines (minified code, data URIs) show only their
                // start; see `display_window`.
                let line: String = spans.iter().map(|(t, _)| t.as_str()).collect();
                let window = display_window(&line, None);
                let shown = match window {
                    Some((a, b)) => clip_spans(spans, a, b),
                    None => spans.to_vec(),
                };
                let mut contents: Vec<MixedTextContent> = shown
                    .iter()
                    .filter(|(text, _)| !text.is_empty())
                    .map(|(text, color)| MixedTextContent::new(text.clone()).color(*color))
                    .collect();
                if let Some((a, b)) = window {
                    if let (_, Some(more)) = clip_markers(line.len(), a, b) {
                        contents.push(MixedTextContent::new(more).color(theme::comment()));
                    }
                }
                if contents.is_empty() {
                    contents.push(MixedTextContent::new(" "));
                }
                match &props.decor {
                    Some(decor) => decor.line(idx, contents),
                    None => Some(element!(MixedText(contents: contents, wrap: TextWrap::Wrap)).into_any()),
                }
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::model::Block;
    use crate::document::source::parse_source;

    fn first_chunk(text: &str) -> Arc<Vec<SourceLine>> {
        match &parse_source(text, "rs").blocks[0] {
            Block::Source { lines, .. } => lines.clone(),
            other => panic!("expected source, got {other:?}"),
        }
    }

    fn trimmed(out: String) -> Vec<String> {
        out.lines().map(|l| l.trim_end().to_string()).collect()
    }

    #[test]
    fn renders_every_line_including_blank_ones() {
        let text = "fn main() {\n\n    let x = 1;\n}\n";
        let out = element!(SourceBlock(lines: first_chunk(text))).to_string();
        assert_eq!(trimmed(out), vec!["fn main() {", "", "    let x = 1;", "}"]);
    }

    #[test]
    fn estimated_height_is_the_drawn_height() {
        // Off-screen chunks are replaced by spacers of the estimated height.
        let long = "a word-wrapped 日本語 line with averyveryverylongwordinthemiddle of it ".repeat(4);
        let text = format!("short\n\n{long}\n    {long}{long}\n{}\nend\n", "x".repeat(4000));
        let doc = parse_source(&text, "txt");
        for width in [20u32, 37, 80] {
            let vw = width + theme::CONTENT_H_INSET;
            let estimated = crate::components::scroll::estimate_block_height(&doc.blocks[0], &text, Some(vw));
            let drawn = element!(SourceBlock(lines: first_chunk(&text))).measure(Some(width as usize)).1;
            assert_eq!(estimated as usize, drawn, "width {width}");
        }
    }

    #[test]
    fn marks_the_scope_and_hides_folded_lines() {
        let text = "fn a() {\n    if x {\n        y();\n    }\n}";
        let decor = LineDecor {
            first_row: 0,
            marked: Some(((1, 3), theme::blue())),
            folds: Arc::new(vec![(1, 3)]),
        };
        let out = element! {
            View(width: 40, padding_left: 2, flex_direction: FlexDirection::Column) {
                SourceBlock(lines: first_chunk(text), decor: Some(decor))
            }
        }
        .to_string();
        assert_eq!(trimmed(out), vec!["  fn a() {", "▎     if x {  ⋯ 2 lines", "  }"]);
    }

    #[test]
    fn editing_view_matches_rendered_view() {
        let text = "fn main() {\n\n    let x = 1;\n}";
        let lines = first_chunk(text);
        let rendered = element!(SourceBlock(lines: lines.clone())).to_string();
        let raw = RawState { text: text.to_string(), cursor_line: Some(2), cursor_col: 4, ..Default::default() };
        let editing = element!(SourceBlock(lines: lines, raw: Some(raw))).to_string();
        // Only the cursor's styling differs; the characters and rows don't.
        assert_eq!(trimmed(rendered), trimmed(editing));
    }
}

