use crate::components::blocks_renderer::BlocksRenderer;
use crate::components::inline_renderer::render_inlines;
use crate::components::reveal::{Reveal, item_parts};
use crate::components::scroll::Viewport;
use crate::document::model::{Block, ListItem};
use crate::theme;
use iocraft::prelude::*;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

/// Properties for the [`ListBlock`] component.
#[derive(Default, Props)]
pub struct ListBlockProps {
    /// `true` for ordered lists (numbered), `false` for bullet lists.
    pub ordered: bool,
    /// Starting number for ordered lists (defaults to 1).
    pub start: Option<u64>,
    /// The list items to render.
    pub items: Vec<ListItem>,
    /// File path for link resolution in nested content.
    pub file_path: PathBuf,
    /// Optional viewport dimensions for responsive rendering.
    pub viewport: Option<Viewport>,
    /// Cursor / selection when it touches this list: the items it lands on
    /// show their source.
    pub reveal: Option<Reveal>,
    /// Nesting depth (0 = top-level list); picks the bullet glyph.
    pub depth: u32,
}

/// Bullet glyph for a nesting depth: • → ◦ → ▪, then repeating.
fn bullet(depth: u32) -> &'static str {
    match depth % 3 {
        0 => "•",
        1 => "◦",
        _ => "▪",
    }
}

/// Marker column of a list: its widest marker and one space.
pub fn marker_width(ordered: bool, start: Option<u64>, items: usize) -> u32 {
    if ordered {
        let last = start.unwrap_or(1) + items.saturating_sub(1) as u64;
        format!("{last}.").width() as u32 + 1
    } else {
        2
    }
}

/// Renders a bullet, ordered or task list.
///
/// Items stack tightly (no blank rows between them) next to a fixed marker
/// column that never shrinks, so wrapped item text always hangs under its
/// first word. Ordered numbers are right-aligned to the widest number, nested
/// lists step through bullet shapes, and completed tasks are dimmed.
///
/// While editing, only the item under the cursor turns into Markdown source;
/// its nested list stays rendered unless the cursor moves into it.
#[component]
pub fn ListBlock(props: &ListBlockProps) -> impl Into<AnyElement<'static>> {
    let start = props.start.unwrap_or(1);
    let marker_w = marker_width(props.ordered, props.start, props.items.len());
    let viewport = props.viewport.as_ref().map(|v| v.inset(marker_w));

    element! {
        View(flex_direction: FlexDirection::Column) {
            #(props.items.iter().enumerate().map(|(n, item)| {
                let (marker, marker_color) = match item.checked {
                    Some(true) => ("☑".to_string(), theme::green()),
                    Some(false) => ("☐".to_string(), theme::muted()),
                    None if props.ordered => {
                        let label = format!("{}.", start + n as u64);
                        let pad = (marker_w as usize - 1).saturating_sub(label.width());
                        (format!("{}{}", " ".repeat(pad), label), theme::blue())
                    }
                    None => (bullet(props.depth).to_string(), theme::blue()),
                };
                let text_color = if item.checked == Some(true) { theme::muted() } else { theme::fg() };
                // Where this item's source ends: at the next item, or where
                // the list itself ends.
                let next = props.items.get(n + 1).map(|next| next.span.0);
                let parts = props.reveal.as_ref().map(|r| item_parts(r, item, n == 0, next));
                let own_blocks = parts.as_ref().map_or(item.content.len(), |p| p.nested_from);
                let (head, nested) = item.content.split_at(own_blocks);
                let source = props
                    .reveal
                    .as_ref()
                    .zip(parts.as_ref())
                    .and_then(|(r, p)| r.source(p.own.0, p.own.1));
                let nested_reveals: Option<Vec<Reveal>> =
                    parts.map(|p| p.nested.into_iter().map(|r| r.indented(marker_w)).collect());
                let nested = render_item_blocks(
                    nested,
                    text_color,
                    props.depth,
                    &props.file_path,
                    &viewport,
                    nested_reveals.as_ref(),
                );

                if let Some(source) = source {
                    return element! {
                        View(flex_direction: FlexDirection::Column) {
                            #(Some(source))
                            View(flex_direction: FlexDirection::Column, padding_left: marker_w) {
                                #(nested)
                            }
                        }
                    }
                    .into_any();
                }

                let head = render_item_blocks(
                    head,
                    text_color,
                    props.depth,
                    &props.file_path,
                    &viewport,
                    None,
                );
                element! {
                    View(flex_direction: FlexDirection::Row) {
                        View(width: marker_w, flex_shrink: 0.0) {
                            Text(content: marker, color: marker_color)
                        }
                        View(flex_grow: 1.0, flex_shrink: 1.0, flex_direction: FlexDirection::Column) {
                            #(head)
                            #(nested)
                        }
                    }
                }
                .into_any()
            }))
        }
    }
    .into_any()
}

/// Renders the blocks inside one list item, stacked with no gaps.
///
/// Paragraphs are laid out inline (no block wrapper, so they hug the marker),
/// nested lists recurse with `depth + 1`, and anything else (code, quotes,
/// tables…) goes through a tight [`BlocksRenderer`].
fn render_item_blocks(
    blocks: &[Block],
    color: Color,
    depth: u32,
    file_path: &PathBuf,
    viewport: &Option<Viewport>,
    reveals: Option<&Vec<Reveal>>,
) -> Vec<AnyElement<'static>> {
    blocks
        .iter()
        .enumerate()
        .map(|(i, block)| match block {
            Block::Paragraph { content, .. } => {
                let inlines = render_inlines(
                    content,
                    color,
                    false,
                    Some(file_path),
                    viewport.as_ref().and_then(|v| v.height),
                    viewport.as_ref().and_then(|v| v.width),
                );
                element! {
                    View(flex_direction: FlexDirection::Row, flex_wrap: FlexWrap::Wrap) {
                        #(inlines)
                    }
                }
                .into_any()
            }
            Block::List { ordered, start, items, .. } => element! {
                ListBlock(
                    ordered: *ordered,
                    start: *start,
                    items: items.clone(),
                    file_path: file_path.clone(),
                    viewport: viewport.clone(),
                    depth: depth + 1,
                    reveal: reveals.and_then(|r| r.get(i).cloned()),
                )
            }
            .into_any(),
            other => element! {
                BlocksRenderer(
                    blocks: std::sync::Arc::new(vec![other.clone()]),
                    file_path: file_path.clone(),
                    viewport: viewport.clone(),
                    tight: true,
                )
            }
            .into_any(),
        })
        .collect()
}
