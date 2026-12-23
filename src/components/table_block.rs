use crate::components::inline_renderer::render_inlines;
use crate::components::reveal::{Reveal, SourceLines};
use crate::components::scroll::Viewport;
use crate::document::model::{Alignment, Inline, TableCell, inlines_to_text};
use crate::output::capabilities::has_kitty;
use crate::output::graphics_manager::IMAGE_HEIGHT_CACHE;
use crate::theme;
use iocraft::prelude::*;
use std::path::PathBuf;
use std::sync::Arc;
use unicode_width::UnicodeWidthStr;

/// Room for the cells of a table: the text column without the table's border,
/// and one column short of it (see `page` in `document.rs`).
fn max_cells_width(viewport_width: Option<u32>) -> u32 {
    let column = viewport_width.unwrap_or(100).saturating_sub(theme::CONTENT_H_INSET);
    column.saturating_sub(3).max(20)
}

/// The viewport width to hand to pictures inside a table of `ncols` columns, so
/// that they scale to their column instead of the page.
pub fn image_viewport_width(viewport_width: Option<u32>, ncols: usize) -> u32 {
    let column = (max_cells_width(viewport_width) / ncols.max(1) as u32).max(4);
    // One cell of padding on each side, and the column pictures leave free.
    column - 2 + 1 + theme::CONTENT_H_INSET
}

/// `(alt, url)` of all pictures in a cell.
pub fn cell_images(content: &[Inline]) -> Vec<(&String, &String)> {
    let mut images = Vec::new();
    for inline in content {
        match inline {
            Inline::Image { alt, url } => images.push((alt, url)),
            Inline::Bold(c) | Inline::Italic(c) | Inline::Strikethrough(c) | Inline::Underline(c)
            | Inline::Link { text: c, .. } => images.extend(cell_images(c)),
            _ => {}
        }
    }
    images
}

/// Properties for the [`TableBlock`] component.
#[derive(Default, Props)]
pub struct TableBlockProps {
    /// Column header cells.
    pub headers: Vec<TableCell>,
    /// Per-column alignment (left, center, right, none).
    pub alignments: Vec<Alignment>,
    /// Table body rows, each containing cells.
    pub rows: Vec<Vec<TableCell>>,
    /// File path for link resolution in cell content.
    pub file_path: PathBuf,
    /// Optional viewport dimensions for responsive rendering.
    pub viewport: Option<Viewport>,
    /// Cursor / selection when it touches this table: the rows it lands on
    /// show their source.
    pub reveal: Option<Reveal>,
}

/// Renders a Markdown table with alignment support and styled borders.
///
/// Calculates column widths from content, renders headers with bold styling,
/// and applies alignment to each cell. While editing, only the row under the
/// cursor turns into its Markdown source, inside the table.
#[component]
pub fn TableBlock(props: &TableBlockProps) -> impl Into<AnyElement<'static>> {
    let ncols = props.headers.len();
    if ncols == 0 {
        return element! {
            View() {
                Text(content: "Empty table".to_string(), color: theme::comment())
            }
        }
        .into_any();
    }

    let max_table_width = max_cells_width(props.viewport.as_ref().and_then(|v| v.width));
    // Column widths use terminal display width (CJK/emoji count as 2 cells),
    // not char counts, otherwise borders misalign on wide glyphs. Each column
    // is sized dynamically to fit its widest cell (plus padding and one cell
    // of render slack) so content never wraps mid-word.
    let max_col_width = (max_table_width / ncols as u32).max(4);
    let image_vw = image_viewport_width(props.viewport.as_ref().and_then(|v| v.width), ncols);
    let cell_text = |cell: &TableCell| inlines_to_text(&cell.content);
    // Pictures share the row with the other columns: a column is as wide as its
    // widest picture (its full share until the picture has loaded).
    let image_width = |cell: &TableCell| {
        cell_images(&cell.content)
            .iter()
            .map(|(alt, url)| {
                if !has_kitty() {
                    UnicodeWidthStr::width(alt.as_str()) as u32 + 2 // the "▣ " label
                } else {
                    let size = IMAGE_HEIGHT_CACHE.get(&format!("{image_vw}:{url}"));
                    size.map_or(max_col_width, |(cols, _)| cols)
                }
            })
            .max()
            .unwrap_or(0)
    };
    let mut col_natural: Vec<u32> = props
        .headers
        .iter()
        .map(|cell| (UnicodeWidthStr::width(cell_text(cell).as_str()) as u32).max(image_width(cell)))
        .collect();
    let mut col_word: Vec<u32> = props
        .headers
        .iter()
        .map(|cell| {
            cell_text(cell)
                .split_whitespace()
                .map(|w| UnicodeWidthStr::width(w) as u32)
                .max()
                .unwrap_or(0)
        })
        .collect();
    for row in &props.rows {
        for (i, cell) in row.iter().enumerate().take(ncols) {
            let text = cell_text(cell);
            col_natural[i] = col_natural[i]
                .max(UnicodeWidthStr::width(text.as_str()) as u32)
                .max(image_width(cell));
            col_word[i] = col_word[i].max(
                text.split_whitespace()
                    .map(|w| UnicodeWidthStr::width(w) as u32)
                    .max()
                    .unwrap_or(0),
            );
        }
    }

    // Fit-to-content width; the extra cell avoids off-by-one wraps from
    // padding/border measurement inside the layout engine.
    const CELL_PAD: u32 = 2;
    let mut col_widths: Vec<u32> = col_natural.iter().map(|w| w + CELL_PAD + 1).collect();

    // When the natural sizes overflow the viewport, clamp columns — but never
    // below their longest word (+padding), so words stay unbroken.
    for i in 0..ncols {
        let word_floor = (col_word[i] + CELL_PAD).min(max_col_width);
        col_widths[i] = col_widths[i].clamp(word_floor.max(4), max_col_width);
    }
    let table_width = col_widths.iter().sum::<u32>() + 2; // + outer border

    // One source line per row: header, delimiter, then the body. Whatever
    // follows in the region is the blank gap after the table.
    let mut lines = Vec::new();
    if let Some(r) = &props.reveal {
        let mut at = r.start;
        while lines.len() < props.rows.len() + 2 && at < r.end {
            let next = r.content[at..r.end].find('\n').map_or(r.end, |i| at + i + 1);
            lines.push((at, next));
            at = next;
        }
    }
    let sources: Vec<_> = lines
        .iter()
        .map(|&(a, b)| props.reveal.as_ref().and_then(|r| r.raw_state(a, b)))
        .collect();
    let after = props
        .reveal
        .as_ref()
        .zip(lines.last())
        .filter(|(r, last)| last.1 < r.end || r.content[..last.1].ends_with('\n'))
        .and_then(|(r, last)| r.source(last.1, r.end));
    // Widen the box if a source row needs it, so it doesn't wrap.
    let source_width = sources
        .iter()
        .flatten()
        .map(|(raw, _, _)| UnicodeWidthStr::width(raw.text.as_str()) as u32 + 3)
        .max()
        .unwrap_or(0);
    let table_width = table_width.max(source_width.min(max_table_width + 2));
    // The source view of line `n`, with the edit marker in the document
    // gutter (left of the table border).
    let source_row = |n: usize| -> Option<AnyElement<'static>> {
        let (raw, marker, has_cursor) = sources.get(n)?.clone()?;
        let reveal = props.reveal.as_ref()?;
        let gutter = -(reveal.indent as i32) - 3;
        let view: Arc<dyn Fn() -> AnyElement<'static> + Send + Sync> = Arc::new(move || {
            element! {
                View(flex_direction: FlexDirection::Column) {
                    View(position: Position::Absolute, left: gutter, top: 0) {
                        Text(content: "▎", color: marker)
                    }
                    SourceLines(raw: Some(raw.clone()))
                }
            }
            .into_any()
        });
        Some(if has_cursor {
            reveal.follow_cursor(view, Some(0), lines[n].0)
        } else {
            view()
        })
    };
    let header_source = source_row(0);
    let delimiter_source = source_row(1);

    let header = header_source.unwrap_or_else(|| element! {
        View(flex_direction: FlexDirection::Row, background_color: theme::surface()) {
            #(props.headers.iter().enumerate().map(|(i, cell)| {
                let alignment = props.alignments.get(i).cloned().unwrap_or(Alignment::None);
                let justify = match alignment {
                    Alignment::Left | Alignment::None => JustifyContent::Start,
                    Alignment::Center => JustifyContent::Center,
                    Alignment::Right => JustifyContent::End,
                };
                element! {
                    View(width: col_widths[i], justify_content: justify, padding_left: 1, padding_right: 1) {
                        View(flex_direction: FlexDirection::Row, flex_wrap: FlexWrap::Wrap) {
                            #(render_inlines(&cell.content, theme::fg(), true, Some(&props.file_path), props.viewport.as_ref().and_then(|v| v.height), Some(image_vw)))
                        }
                    }
                }.into_any()
            }))
        }
    }.into_any());
    // The rule under the header, or the delimiter line's source in its place.
    let rule = delimiter_source.unwrap_or_else(|| element! {
        View(height: 1, border_style: BorderStyle::Single, border_edges: Edges::Bottom, border_color: theme::border())
    }.into_any());

    let table = element! {
        View(
            flex_direction: FlexDirection::Column,
            border_style: BorderStyle::Round,
            border_color: theme::border(),
            width: table_width,
        ) {
            #(Some(header))
            #(Some(rule))
            // Data Rows
            #(props.rows.iter().enumerate().map(|(row_idx, row)| {
                if let Some(source) = source_row(row_idx + 2) {
                    return source;
                }
                element! {
                    View(
                        flex_direction: FlexDirection::Row,
                        background_color: if row_idx % 2 == 1 { Some(theme::dark_bg()) } else { None }
                    ) {
                        #((0..ncols).map(|col_idx| {
                            let cell = row.get(col_idx).cloned().unwrap_or(TableCell { content: Vec::new() });
                            let alignment = props.alignments.get(col_idx).cloned().unwrap_or(Alignment::None);
                            let justify = match alignment {
                                Alignment::Left | Alignment::None => JustifyContent::Start,
                                Alignment::Center => JustifyContent::Center,
                                Alignment::Right => JustifyContent::End,
                            };
                            element! {
                                View(width: col_widths[col_idx], justify_content: justify, padding_left: 1, padding_right: 1) {
                                    View(flex_direction: FlexDirection::Row, flex_wrap: FlexWrap::Wrap) {
                                        #(render_inlines(&cell.content, theme::fg(), false, Some(&props.file_path), props.viewport.as_ref().and_then(|v| v.height), Some(image_vw)))
                                    }
                                }
                            }.into_any()
                        }))
                    }
                }.into_any()
            }))
        }
    }
    .into_any();

    match after {
        Some(after) => element! {
            View(flex_direction: FlexDirection::Column) {
                #(Some(table))
                #(Some(after))
            }
        }
        .into_any(),
        None => table,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_fit_their_column() {
        for vw in [40u32, 76, 100, 200] {
            for ncols in 1..8usize {
                let picture = image_viewport_width(Some(vw), ncols) - theme::CONTENT_H_INSET - 1;
                let cells = max_cells_width(Some(vw)).max(4 * ncols as u32);
                assert!((picture + 2) * ncols as u32 <= cells);
            }
        }
    }

    #[test]
    fn finds_pictures_inside_links_and_emphasis() {
        let image = |url: &str| Inline::Image { alt: String::new(), url: url.into() };
        let cell = [image("a.png"), Inline::Bold(vec![Inline::Italic(vec![image("b.png")])])];
        let urls: Vec<_> = cell_images(&cell).into_iter().map(|(_, url)| url.as_str()).collect();
        assert_eq!(urls, ["a.png", "b.png"]);
    }
}
