use crate::components::blocks_renderer::BlocksRenderer;
use crate::components::reveal::Reveal;
use crate::components::scroll::Viewport;
use crate::document::model::Block;
use crate::theme;
use iocraft::prelude::*;
use std::path::PathBuf;

/// Properties for the [`FootnoteBlock`] component.
#[derive(Default, Props)]
pub struct FootnoteBlockProps {
    /// The footnote's label, e.g. `"1"` for `[^1]`.
    pub label: String,
    /// Child blocks making up the footnote body.
    pub children: Vec<Block>,
    /// File path for link resolution in nested content.
    pub file_path: Option<PathBuf>,
    /// Optional viewport dimensions for responsive rendering.
    pub viewport: Option<Viewport>,
    /// Cursor / selection when it touches this footnote: the block it lands
    /// on shows its source.
    pub reveal: Option<Reveal>,
}

/// Marker column sized to the label ("[^" + label + "] " + one cell gap), so
/// longer names like `note` never overflow and wrap their closing bracket.
pub fn label_width(label: &str) -> u32 {
    (label.chars().count() + 5).max(6) as u32
}

/// Renders a footnote definition (`[^label]: ...`) with a dim marker and its
/// body indented underneath.
#[component]
pub fn FootnoteBlock(props: &FootnoteBlockProps) -> impl Into<AnyElement<'static>> {
    let file_path = props.file_path.clone().unwrap_or_default();
    let marker_width = label_width(&props.label);
    let viewport = props.viewport.as_ref().map(|v| v.inset(marker_width));

    let regions = props
        .reveal
        .as_ref()
        .map(|r| r.child_regions(&props.children))
        .unwrap_or_default();
    // The first block shares its line with the label, so its source replaces
    // both; the rest of the body stays indented beneath.
    let first = regions.first().and_then(|r| r.source(r.start, r.end));
    if let Some(source) = first {
        let rest_reveal = props.reveal.as_ref().zip(regions.get(1)).map(|(r, next)| {
            r.narrowed(next.start, r.end).indented(marker_width)
        });
        return element! {
            View(flex_direction: FlexDirection::Column) {
                #(Some(source))
                View(flex_direction: FlexDirection::Column, padding_left: marker_width) {
                    BlocksRenderer(
                        blocks: std::sync::Arc::new(props.children.get(1..).unwrap_or_default().to_vec()),
                        file_path: file_path,
                        viewport: viewport.clone(),
                        reveal: rest_reveal,
                    )
                }
            }
        }
        .into_any();
    }

    element! {
        View(flex_direction: FlexDirection::Row) {
            View(width: marker_width, flex_shrink: 0.0) {
                Text(content: format!("[^{}] ", props.label), color: theme::comment())
            }
            View(flex_grow: 1.0, flex_shrink: 1.0, flex_direction: FlexDirection::Column) {
                BlocksRenderer(
                    blocks: std::sync::Arc::new(props.children.clone()),
                    file_path: file_path,
                    viewport: viewport.clone(),
                    reveal: props.reveal.clone().map(|r| r.indented(marker_width)),
                )
            }
        }
    }
    .into_any()
}
