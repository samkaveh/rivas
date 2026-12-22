//! Editing by code structure: folds, function / class motions and text
//! objects, all driven by the tree-sitter [`Outline`].

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::syntax::{self, Outline, ScopeKind};

use super::mode::MotionType;
use super::{EditorState, Mode};

/// Closed folds and the cached outline of the buffer.
#[derive(Default)]
pub struct Structure {
    /// Closed folds as `(header line, last line)`.
    pub folds: BTreeSet<(usize, usize)>,
    /// Outline of the given buffer text and file name.
    cache: Mutex<Option<(Arc<String>, String, Arc<Outline>)>>,
}

impl EditorState {
    /// The outline of the buffer, for languages tree-sitter handles here.
    pub fn outline(&self) -> Option<Arc<Outline>> {
        let path = Path::new(&self.filename);
        if !syntax::is_supported(path) {
            return None;
        }
        let text = self.text();
        let mut cache = self.structure.cache.lock().ok()?;
        match cache.as_ref() {
            Some((t, name, outline)) if Arc::ptr_eq(t, &text) && *name == self.filename => Some(outline.clone()),
            cached => {
                let outline = Arc::new(match cached {
                    Some((old, name, outline)) if *name == self.filename => outline.update(old, &text, path)?,
                    _ => Outline::parse(&text, path)?,
                });
                *cache = Some((text, self.filename.clone(), outline.clone()));
                Some(outline)
            }
        }
    }

    /// The closed fold hiding `row`, if any (the outermost one).
    fn fold_hiding(&self, row: usize) -> Option<(usize, usize)> {
        self.structure
            .folds
            .iter()
            .find(|&&(start, end)| start < row && row <= end)
            .copied()
    }

    /// The next visible line below `row`.
    pub(crate) fn row_below(&self, row: usize) -> usize {
        let mut next = row + 1;
        while let Some((_, end)) = self.fold_hiding(next) {
            next = end + 1;
        }
        if next < self.buf.line_count() { next } else { row }
    }

    /// The next visible line above `row`.
    pub(crate) fn row_above(&self, row: usize) -> usize {
        let above = row.saturating_sub(1);
        self.fold_hiding(above).map_or(above, |(start, _)| start)
    }

    /// Keeps folds consistent after a key press: moves them along with
    /// inserted or deleted lines, drops those whose scope is gone, and makes
    /// sure the cursor is not left on a hidden line. `before` is the cursor
    /// row and line count prior to the key; `paging` keeps folds shut and
    /// moves the cursor to the header instead of opening them.
    pub(crate) fn settle_folds(&mut self, before: (usize, usize), paging: bool) {
        if self.structure.folds.is_empty() {
            return;
        }
        let (row_before, lines_before) = before;
        let delta = self.buf.line_count() as isize - lines_before as isize;
        if delta != 0 {
            let edit = row_before.min(self.row);
            let shift = |r: usize| (r as isize + delta).max(0) as usize;
            self.structure.folds = self
                .structure
                .folds
                .iter()
                .map(|&(a, b)| if a > edit { (shift(a), shift(b)) } else { (a, b) })
                .collect();
        }
        let Some(outline) = self.outline() else {
            self.structure.folds.clear();
            return;
        };
        self.structure
            .folds
            .retain(|&(a, b)| outline.scopes.iter().any(|s| s.start == a && s.end == b));

        while let Some(fold) = self.fold_hiding(self.row) {
            if paging {
                self.row = fold.0;
                self.clamp();
            } else {
                self.structure.folds.remove(&fold);
            }
        }
    }

    /// `za` / `zo` / `zc` / `zM` / `zR`.
    pub(crate) fn fold_command(&mut self, key: char) {
        let Some(outline) = self.outline() else {
            self.message = "Folding works in Rust, Python, JavaScript and TypeScript".into();
            return;
        };
        let row = self.row;
        let here = self.structure.folds.iter().rev().find(|f| f.0 == row).copied();
        match (key, here) {
            ('a' | 'o', Some(fold)) => {
                self.structure.folds.remove(&fold);
            }
            ('a' | 'c', _) => {
                let open = |s: &syntax::Scope| !self.structure.folds.contains(&(s.start, s.end));
                if let Some(s) = outline.find(row, open) {
                    self.structure.folds.insert((s.start, s.end));
                    self.row = s.start;
                    self.col = self.buf.first_non_blank(self.row);
                }
            }
            ('M', _) => {
                self.structure.folds = outline.scopes.iter().map(|s| (s.start, s.end)).collect();
                // Land on the header of the outermost fold around the cursor.
                while let Some((start, _)) = self.fold_hiding(self.row) {
                    self.row = start;
                }
                self.clamp();
            }
            ('R', _) => self.structure.folds.clear(),
            _ => {}
        }
        self.needs_rerender = true;
    }

    /// `]f` `[f` `]c` `[c`: jump to the next or previous function or class.
    pub(crate) fn structure_motion(&mut self, forward: bool, object: char) {
        let kind = match object {
            'f' => ScopeKind::Function,
            'c' => ScopeKind::Class,
            _ => return,
        };
        let Some(outline) = self.outline() else {
            return;
        };
        let mut row = self.row;
        for _ in 0..self.count() {
            let next = if forward {
                outline.next_start(row, kind)
            } else {
                outline.prev_start(row, kind)
            };
            match next {
                Some(r) => row = r,
                None => break,
            }
        }
        self.row = row;
        self.col = self.buf.first_non_blank(row);
        self.col_want = self.col;
        self.needs_rerender = true;
    }

    /// The lines of a text object around the cursor: `object` is `f`
    /// (function), `c` (class) or `s` (innermost scope), and `around`
    /// selects the whole thing rather than its body.
    fn text_object(&self, around: bool, object: char) -> Option<(usize, usize)> {
        let outline = self.outline()?;
        let scope = outline.find(self.row, |s| match object {
            'f' => s.kind == ScopeKind::Function,
            'c' => s.kind == ScopeKind::Class,
            's' => true,
            _ => false,
        })?;
        if around {
            Some((scope.start, scope.end))
        } else {
            scope.inner
        }
    }

    /// Applies the pending operator (`dif`, `yac`, `cis`…), or in Visual mode
    /// selects the text object.
    pub(crate) fn apply_text_object(&mut self, around: bool, object: char) {
        let operator = self.operator.take();
        let Some((first, last)) = self.text_object(around, object) else {
            self.message = "No such object here".into();
            return;
        };
        let last = last.min(self.buf.line_count() - 1);
        self.needs_rerender = true;
        if self.mode == Mode::Visual {
            self.visual_start = (first, 0);
            self.row = last;
            self.col = self.buf.char_count(last).saturating_sub(1);
            return;
        }
        let Some(op) = operator else {
            return;
        };
        let indent: String = self
            .buf
            .line(first)
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        let back = (self.row, self.col);
        self.row = first;
        self.col = 0;
        self.execute_operator(op, (last, 0), MotionType::Line, '"');
        match op {
            // Keep typing at the body's indentation.
            'c' => {
                self.col = indent.chars().count();
                self.buf.lines[self.row] = indent;
            }
            'y' => (self.row, self.col) = back,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::handle_key;
    use super::*;
    use iocraft::prelude::KeyCode;

    const CODE: &str = "\
fn a() {
    if x {
        one();
    } else {
        two();
    }
}

fn b() {
    three();
}";

    fn editor(row: usize) -> EditorState {
        let mut s = EditorState::new("t.rs".into(), CODE);
        s.row = row;
        s
    }

    fn press(s: &mut EditorState, keys: &str) {
        for c in keys.chars() {
            handle_key(s, KeyCode::Char(c), false);
        }
    }

    #[test]
    fn za_folds_the_branch_under_the_cursor_and_j_skips_it() {
        let mut s = editor(2);
        press(&mut s, "za");
        assert_eq!(s.structure.folds.iter().copied().collect::<Vec<_>>(), [(1, 2)]);
        assert_eq!(s.row, 1);
        press(&mut s, "j");
        assert_eq!(s.row, 3);
        press(&mut s, "k");
        assert_eq!(s.row, 1);
        press(&mut s, "za");
        assert!(s.structure.folds.is_empty());
    }

    #[test]
    fn close_all_then_open_all() {
        let mut s = editor(4);
        press(&mut s, "zM");
        assert_eq!(s.row, 0);
        press(&mut s, "j");
        assert_eq!(s.row, 7);
        press(&mut s, "j");
        assert_eq!(s.row, 8);
        press(&mut s, "zR");
        assert!(s.structure.folds.is_empty());
    }

    #[test]
    fn jumping_into_a_fold_opens_it() {
        let mut s = editor(8);
        press(&mut s, "za");
        press(&mut s, "gg");
        press(&mut s, "G");
        assert_eq!(s.row, 10);
        assert!(s.structure.folds.is_empty());
    }

    #[test]
    fn folds_follow_lines_inserted_above() {
        let mut s = editor(8);
        press(&mut s, "za");
        press(&mut s, "ggO");
        handle_key(&mut s, KeyCode::Esc, false);
        assert_eq!(s.structure.folds.iter().copied().collect::<Vec<_>>(), [(9, 11)]);
    }

    #[test]
    fn function_motions() {
        let mut s = editor(0);
        press(&mut s, "]f");
        assert_eq!(s.row, 8);
        press(&mut s, "[f");
        assert_eq!(s.row, 0);
    }

    #[test]
    fn dif_deletes_the_function_body() {
        let mut s = editor(9);
        press(&mut s, "dif");
        assert!(s.buf.to_text().ends_with("fn b() {\n}"), "{}", s.buf.to_text());
    }

    #[test]
    fn daf_deletes_the_whole_function() {
        let mut s = editor(2);
        press(&mut s, "daf");
        assert!(s.buf.to_text().starts_with("\nfn b()"), "{}", s.buf.to_text());
    }

    #[test]
    fn cis_replaces_one_branch_keeping_indentation() {
        let mut s = editor(4);
        press(&mut s, "cis");
        assert_eq!(s.mode, Mode::Insert);
        press(&mut s, "new();");
        assert!(
            s.buf.to_text().contains("} else {\n        new();\n    }"),
            "{}",
            s.buf.to_text()
        );
    }

    #[test]
    fn yaf_copies_without_moving() {
        let mut s = editor(9);
        press(&mut s, "yaf");
        assert_eq!(s.row, 9);
        assert_eq!(s.buf.to_text(), CODE);
    }

    #[test]
    fn vaf_selects_the_function() {
        let mut s = editor(9);
        press(&mut s, "vaf");
        assert_eq!((s.visual_start.0, s.row), (8, 10));
    }

    #[test]
    fn i_still_inserts_without_a_pending_operator() {
        let mut s = editor(0);
        press(&mut s, "i");
        assert_eq!(s.mode, Mode::Insert);
    }
}
