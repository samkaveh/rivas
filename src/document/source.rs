//! Source and plain-text files as documents.
//!
//! A non-Markdown file becomes a list of [`Block::Source`] chunks of a few
//! dozen lines each. Every chunk is a block like any other, so the viewer,
//! the virtual scroller and the in-place editor work unchanged: only the
//! visible chunks render, and the chunk under the cursor shows its editable
//! source (which looks identical, since source *is* the rendering).

use std::sync::Arc;

use crate::components::highlight::highlight_source;
use crate::document::model::{Block, Document};
use crate::theme;

/// Lines per block. Small enough that virtual scrolling skips most of a long
/// file, large enough that a screenful is only a handful of blocks.
pub const CHUNK_LINES: usize = 24;

/// Builds a document for a source/text file, highlighting the whole file with
/// the syntect grammar named by `token` (see [`crate::filetype::syntect_token`]).
pub fn parse_source(text: &str, token: &str) -> Document {
    if text.is_empty() {
        return Document { blocks: Vec::new() };
    }
    let highlighted = highlight_source(text, token, theme::fg());

    // Byte range of every line, without its newline. A trailing newline does
    // not start another line.
    let mut ranges = Vec::new();
    let mut start = 0usize;
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            ranges.push((start, i));
            start = i + 1;
        }
    }
    if start < text.len() {
        ranges.push((start, text.len()));
    }

    let blocks = ranges
        .chunks(CHUNK_LINES)
        .enumerate()
        .map(|(n, chunk)| {
            let first = n * CHUNK_LINES;
            let lines = (first..first + chunk.len())
                .map(|i| {
                    highlighted.get(i).cloned().unwrap_or_else(|| {
                        let (a, b) = ranges[i];
                        vec![(text[a..b].to_string(), theme::fg())]
                    })
                })
                .collect();
            Block::Source {
                lines: Arc::new(lines),
                span: (chunk[0].0, chunk[chunk.len() - 1].1),
            }
        })
        .collect();
    Document { blocks }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(doc: &Document) -> Vec<(usize, usize)> {
        doc.blocks.iter().map(|b| b.span()).collect()
    }

    #[test]
    fn empty_file_has_no_blocks() {
        assert!(parse_source("", "rs").blocks.is_empty());
    }

    #[test]
    fn chunks_cover_every_line() {
        let text: String = (0..60).map(|i| format!("let x{i} = {i};\n")).collect();
        let doc = parse_source(&text, "rs");
        assert_eq!(doc.blocks.len(), 3);
        // Spans exclude each chunk's final newline and the next chunk starts
        // right after it, so every byte belongs to exactly one block.
        let s = spans(&doc);
        assert_eq!(s[0].0, 0);
        assert_eq!(s[1].0, s[0].1 + 1);
        assert_eq!(s[2].1, text.len() - 1);
        let lines: usize = doc
            .blocks
            .iter()
            .map(|b| match b {
                Block::Source { lines, .. } => lines.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(lines, 60);
    }

    #[test]
    fn keeps_blank_lines_and_missing_final_newline() {
        let doc = parse_source("a\n\n\nb", "txt");
        match &doc.blocks[0] {
            Block::Source { lines, span } => {
                assert_eq!(lines.len(), 4);
                assert_eq!(*span, (0, 5));
            }
            other => panic!("expected source, got {other:?}"),
        }
    }
}
