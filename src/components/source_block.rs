use std::sync::Arc;

use iocraft::prelude::*;

use crate::components::raw_buffer::{RawBuffer, RawState};
use crate::theme;

/// Properties for the [`SourceBlock`] component.
#[derive(Default, Props)]
pub struct SourceBlockProps {
    /// Highlighted lines of this chunk (see [`crate::document::source`]).
    pub lines: Arc<Vec<Vec<(String, Color)>>>,
    /// Raw buffer + cursor when the chunk is being edited.
    pub raw: Option<RawState>,
}

/// One chunk of a source or plain-text file. The rendered and the editable
/// views draw the same highlighted lines in the same place, so moving the
/// cursor into a chunk only adds the cursor; nothing shifts.
#[component]
pub fn SourceBlock(props: &SourceBlockProps, _hooks: Hooks) -> impl Into<AnyElement<'static>> {
    if let Some(mut raw) = props.raw.clone() {
        // Raw lines pair 1:1 with the highlighted ones; a line the cursor
        // adds past the end (after the final newline) falls back to plain.
        raw.highlight = Some(props.lines.as_ref().clone());
        return element! {
            View(flex_direction: FlexDirection::Column) {
                RawBuffer(raw: raw, color: theme::fg())
            }
        };
    }

    element! {
        View(flex_direction: FlexDirection::Column) {
            #(props.lines.iter().map(|spans| {
                let mut contents: Vec<MixedTextContent> = spans
                    .iter()
                    .filter(|(text, _)| !text.is_empty())
                    .map(|(text, color)| MixedTextContent::new(text.clone()).color(*color))
                    .collect();
                if contents.is_empty() {
                    contents.push(MixedTextContent::new(" "));
                }
                element! { MixedText(contents: contents, wrap: TextWrap::Wrap) }.into_any()
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::model::Block;
    use crate::document::source::parse_source;

    fn first_chunk(text: &str) -> Arc<Vec<Vec<(String, Color)>>> {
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
