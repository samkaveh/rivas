//! Source and plain-text files as documents.
//!
//! A non-Markdown file becomes a list of [`Block::Source`] chunks of a few
//! dozen lines each. Every chunk is a block like any other, so the viewer,
//! the virtual scroller and the in-place editor work unchanged: only the
//! visible chunks render, and the chunk under the cursor shows its editable
//! source (which looks identical, since source *is* the rendering).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::components::highlight::{LineHighlighter, LineState, highlight_theme};
use crate::document::model::{Block, SourceLine};
use crate::theme;

/// Lines per block. Small enough that virtual scrolling skips most of a long
/// file, large enough that a screenful is only a handful of blocks.
pub const CHUNK_LINES: usize = 24;

/// Highlighter state at the start of line `line`.
#[derive(Clone)]
struct Checkpoint {
    line: usize,
    state: LineState,
}

/// Lines after an edit that are still right if the highlighter reaches one of
/// `checkpoints` in the same state as before the edit.
struct Tail {
    checkpoints: VecDeque<Checkpoint>,
    end: Checkpoint,
}

/// A source file as [`Block::Source`] chunks, highlighted from the top as far
/// as asked for. An edit only re-highlights from just above the change to where
/// the highlighter is back in the state it had before (usually a few lines).
#[derive(Default)]
pub struct SourceHighlighter {
    text: Arc<String>,
    token: String,
    theme: usize,
    /// Byte range of every line, without its newline.
    ranges: Vec<(usize, usize)>,
    /// Spans of every line. From `done` on the text is right but the colors
    /// are provisional.
    lines: Vec<SourceLine>,
    /// How far the highlighting is final; `None` before the first text.
    done: Option<Checkpoint>,
    /// States every [`CHUNK_LINES`] or so, up to `done`.
    checkpoints: Vec<Checkpoint>,
    tail: Option<Tail>,
    blocks: Option<Arc<Vec<Block>>>,
}

/// Runs `f` on the highlighter of the file on screen. It is per thread because
/// syntect's parser state cannot move between threads; the UI only has one.
pub fn with_highlighter<R>(f: impl FnOnce(&mut SourceHighlighter) -> R) -> R {
    thread_local!(static CURRENT: RefCell<SourceHighlighter> = RefCell::default());
    CURRENT.with_borrow_mut(f)
}

/// Byte ranges of the lines of `text`, without their newlines. A trailing
/// newline does not start another line.
fn line_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut start = 0;
    text.split_inclusive('\n')
        .map(|line| {
            let range = (start, start + line.strip_suffix('\n').unwrap_or(line).len());
            start += line.len();
            range
        })
        .collect()
}

/// Length of the common prefix and (not overlapping) suffix of two texts.
pub fn common_ends(a: &[u8], b: &[u8]) -> (usize, usize) {
    // Whole blocks first: comparing slices is much faster than bytes.
    const N: usize = 256;
    let blocks = a.chunks_exact(N).zip(b.chunks_exact(N)).take_while(|(x, y)| x == y).count() * N;
    let prefix = blocks + a[blocks..].iter().zip(&b[blocks..]).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[prefix..], &b[prefix..]);
    let blocks = a.rchunks_exact(N).zip(b.rchunks_exact(N)).take_while(|(x, y)| x == y).count() * N;
    let (a, b) = (&a[..a.len() - blocks], &b[..b.len() - blocks]);
    let suffix = blocks + a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    (prefix, suffix)
}

impl SourceHighlighter {
    /// Switches to `text`, highlighted with the syntect grammar named by
    /// `token` (see [`crate::filetype::syntect_token`]) in the current theme.
    pub fn set_text(&mut self, text: &Arc<String>, token: &str) {
        let same_look = self.done.is_some() && self.token == token && self.theme == theme::index();
        if same_look && Arc::ptr_eq(&self.text, text) {
            return;
        }
        let ranges = line_ranges(text);
        let plain = |&(a, b): &(usize, usize)| Arc::new(vec![(text[a..b].to_string(), theme::fg())]);
        self.blocks = None;
        self.tail = None;
        if let Some(done) = self.done.take().filter(|_| same_look) {
            let (prefix, suffix) = common_ends(self.text.as_bytes(), text.as_bytes());
            // Whole lines (with their newline) before and after the change.
            let before = ranges.partition_point(|r| r.1 < prefix);
            let after = |ranges: &[(usize, usize)], len: usize| {
                ranges.len() - ranges.partition_point(|r| r.0 <= len - suffix)
            };
            let after = after(&ranges, text.len()).min(after(&self.ranges, self.text.len()));
            let old_tail = self.lines.len() - after;
            let new_tail = ranges.len() - after;
            let moved = |c: &Checkpoint| Checkpoint {
                line: c.line - old_tail + new_tail,
                state: c.state.clone(),
            };
            if done.line > old_tail {
                self.tail = Some(Tail {
                    checkpoints: self.checkpoints.iter().filter(|c| c.line >= old_tail).map(moved).collect(),
                    end: moved(&done),
                });
            }
            let tail = self.lines.split_off(old_tail);
            self.lines.truncate(before);
            self.lines.extend(ranges[before..new_tail].iter().map(plain));
            self.lines.extend(tail);
            self.checkpoints.retain(|c| c.line <= before);
            self.done = self.checkpoints.last().cloned();
        } else {
            let theme = highlight_theme();
            let start = Checkpoint { line: 0, state: LineHighlighter::new(token, &theme).start() };
            self.lines = ranges.iter().map(plain).collect();
            self.checkpoints = vec![start.clone()];
            self.done = Some(start);
        }
        self.text = text.clone();
        self.token = token.to_string();
        self.theme = theme::index();
        self.ranges = ranges;
    }

    /// Whether some lines are not highlighted yet.
    pub fn is_pending(&self) -> bool {
        self.done.as_ref().is_some_and(|d| d.line < self.lines.len())
    }

    /// Highlights up to line `target`, or until `budget` runs out.
    pub fn advance(&mut self, target: usize, budget: Option<Duration>) {
        let target = target.min(self.lines.len());
        let Some(mut done) = self.done.take_if(|d| d.line < target) else {
            return;
        };
        let started = Instant::now();
        let theme = highlight_theme();
        let highlighter = LineHighlighter::new(&self.token, &theme);
        self.blocks = None;
        while done.line < target && budget.is_none_or(|b| started.elapsed() < b) {
            if let Some(tail) = &mut self.tail {
                while tail.checkpoints.front().is_some_and(|c| c.line < done.line) {
                    tail.checkpoints.pop_front();
                }
                match tail.checkpoints.front() {
                    None => self.tail = None,
                    Some(c) if c.line == done.line && c.state == done.state => {
                        let tail = self.tail.take().unwrap();
                        let last = self.checkpoints.last().map_or(0, |c| c.line);
                        self.checkpoints.extend(tail.checkpoints.into_iter().filter(|c| c.line > last));
                        done = tail.end;
                        continue;
                    }
                    Some(_) => {}
                }
            }
            if self.checkpoints.last().is_none_or(|c| done.line >= c.line + CHUNK_LINES) {
                self.checkpoints.push(done.clone());
            }
            let (a, b) = self.ranges[done.line];
            let line = &self.text[a..b];
            // Like `str::lines`: the `\r` of a `\r\n` is not part of the line.
            let line = if b < self.text.len() { line.strip_suffix('\r').unwrap_or(line) } else { line };
            self.lines[done.line] = Arc::new(highlighter.line(&mut done.state, line, theme::fg()));
            done.line += 1;
        }
        self.done = Some(done);
    }

    /// The file as blocks of [`CHUNK_LINES`] lines.
    pub fn blocks(&mut self) -> Arc<Vec<Block>> {
        let (lines, ranges) = (&self.lines, &self.ranges);
        self.blocks
            .get_or_insert_with(|| {
                let chunks = lines.chunks(CHUNK_LINES).zip(ranges.chunks(CHUNK_LINES));
                Arc::new(
                    chunks
                        .map(|(lines, ranges)| Block::Source {
                            lines: Arc::new(lines.to_vec()),
                            span: (ranges[0].0, ranges[ranges.len() - 1].1),
                        })
                        .collect(),
                )
            })
            .clone()
    }
}

/// Builds a document for a source/text file, highlighting the whole file.
#[cfg(test)]
pub fn parse_source(text: &str, token: &str) -> crate::document::model::Document {
    let mut source = SourceHighlighter::default();
    source.set_text(&Arc::new(text.to_string()), token);
    source.advance(usize::MAX, None);
    crate::document::model::Document { blocks: source.blocks().to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::model::Document;

    /// After any edit the result must equal highlighting from scratch, no
    /// matter how far the highlighting had come.
    #[test]
    fn edits_match_highlighting_from_scratch() {
        let line = |i: usize| match i % 7 {
            0 => format!("fn f{i}() {{ // é note"),
            1 => "    let s = \"a // b\";".to_string(),
            2 => "    /* open".to_string(),
            3 => "    close */ let x = 1;".to_string(),
            4 => String::new(),
            5 => "    r#\"raw".to_string(),
            _ => "\"#; }".to_string(),
        };
        let mut lines: Vec<String> = (0..300).map(line).collect();
        let mut source = SourceHighlighter::default();
        let mut seed = 7usize;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let snippets = ["/*", "*/", "\"", "x", "", "let y = 2;", "r#\"", "é"];
        for round in 0..150 {
            let at = random(lines.len());
            match random(5) {
                0 => lines.insert(at, snippets[random(8)].to_string()),
                1 if lines.len() > 50 => drop(lines.drain(at..(at + 5).min(lines.len()))),
                2 => lines.splice(at..at, (0..30).map(line)).for_each(drop),
                _ => lines[at].push_str(snippets[random(8)]),
            }
            let text = lines.join(if round % 40 == 39 { "\r\n" } else { "\n" });
            source.set_text(&Arc::new(text.clone()), "rs");
            source.advance(random(lines.len() * 2), None);
            if round % 3 != 0 {
                continue;
            }
            source.advance(usize::MAX, None);
            let fresh = crate::components::highlight::highlight_source(&text, "rs", theme::fg());
            let got: Vec<_> = source.lines.iter().map(|l| l.to_vec()).collect();
            assert!(got == fresh, "round {round}");
            assert_eq!(source.blocks().last().unwrap().span().1, text.strip_suffix('\n').unwrap_or(&text).len());
        }
    }

    #[test]
    fn typing_only_highlights_nearby_lines() {
        let text = "fn a() {\n    let x = 1;\n}\n".repeat(400);
        let mut source = SourceHighlighter::default();
        source.set_text(&Arc::new(text.clone()), "rs");
        source.advance(usize::MAX, None);
        source.set_text(&Arc::new(text.replacen("x = 1", "xy\n = 1", 1)), "rs");
        source.advance(60, None);
        assert!(!source.is_pending(), "the old lines below should have been reused");
    }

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
