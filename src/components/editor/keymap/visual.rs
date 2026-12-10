use iocraft::prelude::*;

use super::super::{EditorState, Mode};

/// Handles key presses in Visual mode.
///
/// Motions extend the visual selection. `d`/`x` deletes the selection,
/// `y` yanks it, `c` changes it (deletes and enters Insert mode).
/// `Esc` or `v` returns to Normal mode.
///
/// Always returns `false` (visual mode never triggers a quit).
pub fn handle_visual(s: &mut EditorState, code: KeyCode) -> bool {
    // The second key of a text object (`vaf`, `vis`…).
    if let Some(object @ ('i' | 'a')) = s.pending {
        s.pending = None;
        if let KeyCode::Char(c) = code {
            s.apply_text_object(object == 'a', c);
        }
        return false;
    }
    match code {
        KeyCode::Char(c @ ('i' | 'a')) if s.outline().is_some() => {
            s.pending = Some(c);
        }
        // Up / down step over closed folds.
        KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up
            if !s.structure.folds.is_empty() =>
        {
            let down = matches!(code, KeyCode::Char('j') | KeyCode::Down);
            s.row = if down { s.row_below(s.row) } else { s.row_above(s.row) };
            s.col = s.buf.clamp_col(s.row, s.col_want, false);
            s.needs_rerender = true;
        }
        KeyCode::Esc | KeyCode::Char('v') => {
            s.mode = Mode::Normal;
        }
        KeyCode::Char('d') | KeyCode::Char('x') => {
            let d = s.visual_start;
            s.execute_operator('d', d, super::super::mode::MotionType::Inclusive, '"');
            s.mode = Mode::Normal;
        }
        KeyCode::Char('y') => {
            let d = s.visual_start;
            s.execute_operator('y', d, super::super::mode::MotionType::Inclusive, '"');
            s.mode = Mode::Normal;
        }
        KeyCode::Char('c') => {
            let d = s.visual_start;
            s.execute_operator('c', d, super::super::mode::MotionType::Inclusive, '"');
        }
        key => {
            if let Some(dest) = motion_from_key(s, key) {
                s.row = dest.0;
                s.col = dest.1;
                s.col_want = s.col;
                s.needs_rerender = true;
            }
        }
    }
    false
}

pub fn motion_from_key(s: &EditorState, key: KeyCode) -> Option<(usize, usize)> {
    match key {
        KeyCode::Char(c) => s.apply_motion(c, None),
        KeyCode::Left => s.apply_motion('h', None),
        KeyCode::Right => s.apply_motion('l', None),
        KeyCode::Up => s.apply_motion('k', None),
        KeyCode::Down => s.apply_motion('j', None),
        _ => None,
    }
}
