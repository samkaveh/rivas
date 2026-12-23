use crate::components::blocks_renderer::BlocksRenderer;
use crate::components::reveal::Reveal;
use crate::components::scroll::Viewport;
use crate::document::model::Block;
use crate::theme;
use iocraft::prelude::*;
use std::path::PathBuf;

/// Properties for the [`QuoteBlock`] component.
#[derive(Default, Props)]
pub struct QuoteBlockProps {
    /// Child blocks inside the blockquote.
    pub children: Vec<Block>,
    /// Optional file path for link resolution in nested content.
    pub file_path: Option<PathBuf>,
    /// Optional viewport dimensions for responsive rendering.
    pub viewport: Option<Viewport>,
    /// Cursor / selection when it touches this quote: the quoted block it
    /// lands on shows its source.
    pub reveal: Option<Reveal>,
}

/// A left-edge-only border drawn with `▎`, used for block quotes so the bar
/// spans the full height of the quote (however many lines it wraps to).
pub fn quote_bar() -> BorderStyle {
    BorderStyle::Custom(BorderCharacters {
        top_left: ' ',
        top_right: ' ',
        bottom_left: ' ',
        bottom_right: ' ',
        left: '▎',
        right: ' ',
        top: ' ',
        bottom: ' ',
    })
}

/// Columns taken by the bar and its padding.
pub const QUOTE_INDENT: u32 = 3;

/// Renders a blockquote: a full-height accent bar and the quoted blocks set
/// in a softer color, with no background box (quotes recede; code advances).
#[component]
pub fn QuoteBlock(props: &QuoteBlockProps) -> impl Into<AnyElement<'static>> {
    let file_path = props.file_path.clone().unwrap_or_default();
    let reveal = props.reveal.clone().map(|r| r.indented(QUOTE_INDENT));
    element! {
        View(
            flex_direction: FlexDirection::Column,
            border_style: quote_bar(),
            border_edges: Edges::Left,
            border_color: theme::dark_grey(),
            padding_left: 2,
        ) {
            BlocksRenderer(
                blocks: std::sync::Arc::new(props.children.clone()),
                file_path: file_path,
                viewport: props.viewport.as_ref().map(|v| v.inset(QUOTE_INDENT)),
                muted: true,
                reveal,
            )
        }
    }
}
