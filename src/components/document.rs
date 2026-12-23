use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iocraft::prelude::*;

use crate::components::blocks_renderer::BlocksRenderer;
use crate::components::editor::{Buffer, EditorState, Mode, handle_key};
use crate::components::diff_view::{self, DiffState, Outcome as DiffOutcome, Pick};
use crate::components::grep_view::{self, GrepState, Outcome as GrepOutcome};
use crate::components::help::HelpOverlay;
use crate::components::image::Image;
use crate::components::leader::DiffPreset;
use crate::diff::Side;
use crate::components::leader::{self, LeaderAction, LeaderMenu, Step};
use crate::components::file_tree::{FileNode, FileTreePanel, tree_rows};
use crate::components::scroll::{
    ScrollDelta, ScrollIntent, Viewport, intent_from_key, scroll_delta,
};
use crate::document::model::Block;
use crate::document::parser::{parse_markdown, update_markdown};
use crate::document::source::{CHUNK_LINES, with_highlighter};
use crate::search::{Hit, Replaced, Replacement, replace_in_file};
use crate::theme;

/// Properties for the [`Document`] component.
#[derive(Default, Props)]
pub struct DocumentProps {
    /// The Markdown source text to render.
    pub content: Arc<String>,
    /// File path for resolving relative image/link URLs.
    pub file_path: PathBuf,
    /// Base directory for the workspace / file tree.
    pub base_dir: Option<PathBuf>,
    /// Whether to open the file tree sidebar initially.
    pub initial_show_tree: Option<bool>,
    /// Height of the visible viewport in lines (for scrolling).
    pub viewport_height: Option<u32>,
    /// Width of the visible viewport in columns (for line wrapping).
    pub viewport_width: Option<u32>,
    /// Reference to the cursor byte offset for editor cursor rendering.
    pub cursor_offset: Option<Ref<usize>>,
    /// Callback fired when the buffer content changes (for auto-save, etc.).
    pub on_change: Handler<Arc<String>>,
    /// Callback fired when the user requests quit (`:q`, `ZZ`, Ctrl-C).
    pub on_quit: Handler<()>,
    /// Callback fired when a file is selected in the sidebar file tree.
    pub on_open_file: Option<Handler<PathBuf>>,
    /// Callback for leader actions the app handles (find file, next theme).
    pub on_app_action: Option<Handler<LeaderAction>>,
    /// Transient app-level notice for the status line: `(ok, text)`.
    pub notice: Option<(bool, String)>,
    /// Number of images/diagrams/formulas still rendering in the background.
    pub pending_graphics: usize,
}

/// Width of the file tree side panel, when open.
const TREE_WIDTH: u32 = 32;
/// Maximum width of the text column. Long lines are hard to track: the
/// column is capped and centered on wide terminals (code, tables and
/// diagrams use the same column so everything shares one left edge).
const MAX_COLUMN: u32 = 96;
/// Minimum blank columns on each side of the text column (the left side also
/// hosts the edit marker).
const MIN_SIDE: u32 = 3;

/// Top-level document component combining the editor, block renderer, and status bar.
///
/// Manages the editor state, handles keyboard input, scroll navigation, and
/// renders the parsed Markdown with an optional cursor overlay in edit mode.
#[component]
pub fn Document(props: &DocumentProps, mut hooks: Hooks) -> impl Into<AnyElement<'static>> {
    let content_prop = props.content.clone();

    let editor_state = hooks.use_ref(|| {
        Some(EditorState::new(
            props.file_path.to_string_lossy().to_string(),
            &content_prop,
        ))
    });

    // Use the editor_state for rendering status and passing to blocks_renderer
    let state_guard = editor_state.read();
    let current_mode = state_guard
        .as_ref()
        .map(|s| s.mode.clone())
        .unwrap_or(Mode::Normal);
    let current_msg = state_guard
        .as_ref()
        .map(|s| s.message.clone())
        .unwrap_or_default();
    let current_cmd = state_guard
        .as_ref()
        .map(|s| s.cmd_buf.clone())
        .unwrap_or_default();
    let cursor_row_col = state_guard.as_ref().and_then(|s| Some((s.row, s.col)));
    let is_modified = state_guard.as_ref().map(|s| s.modified).unwrap_or(false);
    let line_count = state_guard.as_ref().map(|s| s.buf.line_count()).unwrap_or(1);
    drop(state_guard);

    // To trigger re-renders on edit
    let tick = hooks.use_state(|| 0u64);

    // Counts the versions of the content prop, so that noticing a new one does
    // not take hashing the whole text on every frame.
    let mut seen_content = hooks.use_ref(|| (0u64, content_prop.clone()));
    if !Arc::ptr_eq(&seen_content.read().1, &content_prop) {
        let rev = seen_content.read().0 + 1;
        seen_content.set((rev, content_prop.clone()));
    }
    let content_rev = seen_content.read().0;

    // Keep editor state in sync with content prop if it changes externally
    hooks.use_effect(
        {
            let mut editor_state = editor_state.clone();
            let content = content_prop.clone();
            let path_str = props.file_path.to_string_lossy().to_string();
            move || {
                if let Some(s) = editor_state.write().as_mut() {
                    if s.filename != path_str {
                        // The previous file was saved when this one opened.
                        s.modified = false;
                    }
                    s.filename = path_str.clone();
                    if !s.buf.matches(&content) {
                        s.buf = Buffer::new(&content);
                        s.structure = Default::default();
                    }
                }
            }
        },
        (content_rev, props.file_path.clone()),
    );

    // Pictures replace the text column; their buffer is empty and read-only.
    let is_picture = crate::filetype::is_picture(&props.file_path);
    let picture_size = hooks.use_memo(
        || is_picture.then(|| image::image_dimensions(&props.file_path).ok()).flatten(),
        props.file_path.clone(),
    );

    let scroll_handle = hooks.use_ref_default::<ScrollViewHandle>();
    let current_content = editor_state.read().as_ref().map(|s| s.text()).unwrap_or_default();
    // The parsed Markdown and the text it came from.
    let mut parsed = hooks.use_ref(|| None::<(Arc<String>, Arc<Vec<Block>>)>);
    // Source files are highlighted as far down as they are shown; the rest
    // follows in short slices while nothing else is going on.
    hooks.use_future(async {
        loop {
            let busy = with_highlighter(|h| h.is_pending());
            smol::Timer::after(Duration::from_millis(if busy { 8 } else { 100 })).await;
            if busy {
                with_highlighter(|h| h.advance(usize::MAX, Some(Duration::from_millis(4))));
            }
        }
    });
    let source_token = (props.file_path.is_file() && !crate::filetype::is_markdown(&props.file_path))
        .then(|| crate::filetype::syntect_token(&props.file_path));
    let blocks = if let Some(token) = &source_token {
        let shown = {
            let guard = editor_state.read();
            let (row, folded) = guard.as_ref().map_or((0, 0), |s| {
                (s.row, s.structure.folds.iter().map(|(a, b)| b - a).sum::<usize>())
            });
            let top = scroll_handle.read().scroll_offset().max(0) as usize;
            // The renderer keeps two more screens below the visible one.
            let bottom = top + 3 * props.viewport_height.unwrap_or(24) as usize + folded;
            bottom.max(row) + 2 * CHUNK_LINES
        };
        with_highlighter(|h| {
            h.set_text(&current_content, token);
            h.advance(shown, None);
            h.blocks()
        })
    } else {
        let cached = parsed
            .read()
            .as_ref()
            .filter(|(text, _)| Arc::ptr_eq(text, &current_content))
            .map(|(_, blocks)| blocks.clone());
        cached.unwrap_or_else(|| {
            let blocks = match parsed.write().take() {
                Some((old, mut blocks)) => {
                    update_markdown(Arc::make_mut(&mut blocks), &old, &current_content);
                    blocks
                }
                None => Arc::new(parse_markdown(&current_content).blocks),
            };
            parsed.set(Some((current_content.clone(), blocks.clone())));
            blocks
        })
    };

    let vh = props.viewport_height;
    let vw = props.viewport_width;
    let mut pending_g = hooks.use_state(|| false);
    // `stick_to_bottom` is set when the user presses `G`/`End`. Because the
    // document's *measured* content height can still grow after that press
    // (async Kitty image/graphic loads increase `ScrollView`'s measured
    // height), a single `scroll_to_bottom()` can land short of the true end.
    // We re-pin to the bottom on every frame until the viewport is actually at
    // the measured bottom, then clear the intent.
    let mut stick_to_bottom = hooks.use_state(|| false);
    let on_change = props.on_change.clone();
    let on_quit = props.on_quit.clone();

    // ── File tree sidebar state ────────────────────────────────────────────
    let show_tree = hooks.use_state(|| props.initial_show_tree.unwrap_or(false));
    let base_workspace = props
        .base_dir
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let tree_root = hooks.use_ref(|| {
        if props.initial_show_tree.unwrap_or(false) {
            FileNode::from_dir(&base_workspace)
        } else {
            None
        }
    });
    // Start the selection on the open file when the tree opens at launch.
    let mut tree_selected = hooks.use_state(|| {
        let file = std::fs::canonicalize(&props.file_path).unwrap_or_else(|_| props.file_path.clone());
        tree_root
            .read()
            .as_ref()
            .and_then(|root| tree_rows(root, "").iter().position(|n| n.path == file))
            .unwrap_or(0)
    });
    // Keyboard reference overlay (F1 / `:help`).
    let show_help = hooks.use_state(|| false);
    // The diff view, shown in place of the document while open.
    let diff = hooks.use_ref(|| None::<DiffState>);
    // The last workspace search, and whether its view is open. It covers the
    // document (or the diff view) while it is.
    let grep = hooks.use_ref(|| None::<GrepState>);
    let grep_open = hooks.use_state(|| false);
    // The match to put the cursor on once its file is shown.
    let grep_target = hooks.use_ref(|| None::<Hit>);
    hooks.use_future({
        let mut grep = grep.clone();
        let mut tick = tick.clone();
        async move {
            loop {
                smol::Timer::after(Duration::from_millis(40)).await;
                if grep_open.get() && grep.write().as_mut().is_some_and(|g| g.poll()) {
                    tick.set(tick.get().wrapping_add(1));
                }
            }
        }
    });
    // Where the document was scrolled when one of these views replaced it.
    let diff_return_scroll = hooks.use_ref(|| None::<i32>);
    // Opening another file while comparing keeps the diff view, on that file.
    let retargeted = diff
        .read()
        .as_ref()
        .filter(|d| d.file() != props.file_path && props.file_path.is_file())
        .map(|d| d.retarget(&props.file_path, Some(props.content.to_string())));
    if is_picture && diff.read().is_some() {
        // There are no lines to compare: show the picture instead.
        let mut diff = diff.clone();
        *diff.write() = None;
        let mut back = diff_return_scroll.clone();
        back.set(None);
    } else if let Some(next) = retargeted {
        let mut diff = diff.clone();
        *diff.write() = Some(next);
        // The remembered scroll offset belonged to the previous file.
        let mut back = diff_return_scroll.clone();
        back.set(None);
    }
    let covered = diff.read().is_some() || grep_open.get();
    if covered {
        // The document's scroll view unmounts while it is covered: drop
        // the handle's link to it (its state dies with it), remembering the
        // offset to restore when the document comes back.
        if diff_return_scroll.get().is_none() && scroll_handle.read().content_height() > 0 {
            let mut back = diff_return_scroll.clone();
            back.set(Some(scroll_handle.read().scroll_offset()));
        }
        let mut handle = scroll_handle.clone();
        *handle.write() = ScrollViewHandle::default();
    }
    if is_picture {
        // Pictures have no scroll view either: drop the link to the old one.
        let mut handle = scroll_handle.clone();
        *handle.write() = ScrollViewHandle::default();
    }
    hooks.use_effect(
        {
            let mut back = diff_return_scroll.clone();
            let mut handle = scroll_handle.clone();
            let mut tick = tick.clone();
            move || {
                if covered {
                    return;
                }
                if let Some(off) = back.get() {
                    // Wait for the remounted view to measure its content.
                    if handle.read().content_height() as i32 > off {
                        handle.write().scroll_to(off);
                        back.set(None);
                        tick.set(tick.get().wrapping_add(1));
                    }
                }
            }
        },
        (covered, scroll_handle.read().content_height()),
    );
    // Go to the chosen match once its file is loaded and laid out. Moving the
    // cursor scrolls the document to it.
    hooks.use_effect(
        {
            let mut target = grep_target.clone();
            let mut editor_state = editor_state.clone();
            let mut tick = tick.clone();
            let cursor_offset = props.cursor_offset.clone();
            let file = props.file_path.clone();
            let laid_out = !covered && scroll_handle.read().content_height() > 0;
            let scrolled_back = diff_return_scroll.get().is_none();
            move || {
                if !laid_out || !scrolled_back || target.read().is_none() {
                    return;
                }
                let file = std::fs::canonicalize(&file).unwrap_or(file);
                if target.read().as_ref().is_none_or(|t| t.path != file) {
                    return;
                }
                if let (Some(hit), Some(s)) = (target.write().take(), editor_state.write().as_mut()) {
                    s.go_to_match(hit.line, hit.col, hit.matched);
                    if let Some(mut offset) = cursor_offset {
                        offset.set(s.absolute_byte_offset());
                    }
                }
                tick.set(tick.get().wrapping_add(1));
            }
        },
        (
            covered,
            tick.get(),
            content_rev,
            props.file_path.clone(),
            scroll_handle.read().content_height(),
        ),
    );
    // Whether the explorer (rather than the document) receives keys.
    let tree_focus = hooks.use_state(|| props.initial_show_tree.unwrap_or(false));
    // Keys typed after Space while the leader menu is open.
    let leader = hooks.use_state(|| None::<Vec<char>>);
    // Search filter string typed with `/` while tree is open.
    let tree_search = hooks.use_state(|| String::new());
    // Whether the tree is in search-input mode (after pressing `/`).
    let tree_searching = hooks.use_state(|| false);
    let on_open_file = props.on_open_file.clone();

    // Flattened visible rows for rendering + selection math (recomputed each
    // frame; cheap relative to parsing/rendering).
    // Workspace search results are cached per query: walking the disk on
    // every repaint would make typing in the filter sluggish.
    let search_cache = hooks.use_ref(|| (String::new(), Vec::<FileNode>::new()));
    // Git change markers for the explorer while the diff view is open,
    // re-read at most every couple of seconds (`git status` per repaint
    // would be wasteful).
    let marks_cache = hooks.use_ref(|| (None::<std::time::Instant>, std::collections::HashMap::new()));
    let tree_marks = if show_tree.get() && diff.read().is_some() {
        let stale = marks_cache.read().0.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(2));
        if stale {
            let root = tree_root.read().as_ref().map(|r| r.path.clone());
            let marks = root.map(|r| crate::components::file_tree::change_marks(&r)).unwrap_or_default();
            let mut cache = marks_cache.clone();
            cache.set((Some(std::time::Instant::now()), marks));
        }
        marks_cache.read().1.clone()
    } else {
        if marks_cache.read().0.is_some() {
            let mut cache = marks_cache.clone();
            cache.set((None, Default::default()));
        }
        Default::default()
    };
    let search_query = tree_search.read().clone();
    let visible_tree: Vec<FileNode> = if show_tree.get() {
        let guard = tree_root.read();
        match guard.as_ref() {
            Some(root) => cached_tree_rows(root, &search_query, search_cache.clone()),
            None => Vec::new(),
        }
    } else {
        Vec::new()
    };
    // Clamp selection into range after collapses/expansions.
    {
        let max = visible_tree.len().saturating_sub(1);
        if tree_selected.get() > max {
            tree_selected.set(max);
        }
    }

    // Re-pin to the bottom while `stick_to_bottom` is set. Runs every render so
    // that once the (async, image-loaded) measured content height grows, the
    // viewport catches up to the true end instead of stopping short. When the
    // viewport is already at the measured bottom the intent is cleared.
    hooks.use_effect(
        {
            let mut scroll_handle = scroll_handle.clone();
            let mut stick_to_bottom = stick_to_bottom.clone();
            move || {
                if !stick_to_bottom.get() {
                    return;
                }
                // Use the measured content height. With virtualization disabled,
                // `ScrollView` always measures the full document, so this is the
                // true total and `scroll_to_bottom` lands exactly at the end even
                // as async graphic loads grow the content.
                let content_h = scroll_handle.read().content_height() as i32;
                let vph = scroll_handle.read().viewport_height() as i32;
                let off = scroll_handle.read().scroll_offset();
                let target = (content_h - vph).max(0);
                let at_bottom = off >= target;
                if at_bottom {
                    stick_to_bottom.set(false);
                } else {
                    scroll_handle.write().scroll_to_bottom();
                }
            }
        },
        (scroll_handle.read().scroll_offset(),),
    );

    hooks.use_terminal_events({
        let mut scroll_handle = scroll_handle;
        let cursor_offset = props.cursor_offset.clone();
        let mut editor_state = editor_state.clone();
        let mut tick = tick.clone();
        let on_change = on_change.clone();
        let on_quit = on_quit.clone();
        let mut show_tree = show_tree.clone();
        let mut tree_root = tree_root.clone();
        let mut tree_selected = tree_selected.clone();
        let mut tree_search = tree_search.clone();
        let mut tree_searching = tree_searching.clone();
        let mut show_help = show_help.clone();
        let mut diff = diff.clone();
        let mut diff_return_scroll = diff_return_scroll.clone();
        let mut grep = grep.clone();
        let mut grep_open = grep_open.clone();
        let mut grep_target = grep_target.clone();
        let diff_file = props.file_path.clone();
        let mut tree_focus = tree_focus.clone();
        let mut leader = leader.clone();
        let on_app_action = props.on_app_action.clone();
        // Tree paths are canonical; match the open file the same way.
        let current_file = std::fs::canonicalize(&props.file_path).unwrap_or_else(|_| props.file_path.clone());
        let mut search_cache = search_cache.clone();
        let on_open_file = on_open_file.clone();
        // Tree root = the workspace or directory rivas was launched from.
        let tree_base_dir = props
            .base_dir
            .clone()
            .or_else(|| std::env::current_dir().ok());
        move |event| {
            let TerminalEvent::Key(KeyEvent {
                code,
                modifiers,
                kind,
                ..
            }) = event
            else {
                return;
            };

            if kind == KeyEventKind::Release {
                return;
            }

            let ctrl = modifiers.contains(KeyModifiers::CONTROL);
            // While the command line, a search or Insert mode is active the
            // document takes every key, even if the explorer had focus when
            // `:` was pressed.
            let editor_typing = editor_state
                .read()
                .as_ref()
                .is_some_and(|s| matches!(s.mode, Mode::Insert | Mode::Command | Mode::Search { .. }));

            // ── Help overlay ───────────────────────────────────────────────
            // While open it swallows every key; Esc / q / F1 / Enter close it.
            if show_help.get() {
                if matches!(code, KeyCode::Esc | KeyCode::F(1) | KeyCode::Enter | KeyCode::Char('q') | KeyCode::Char('?')) {
                    show_help.set(false);
                    tick.set(tick.get().wrapping_add(1));
                }
                return;
            }
            if code == KeyCode::F(1) {
                show_help.set(true);
                tick.set(tick.get().wrapping_add(1));
                return;
            }

            // ── Workspace search ───────────────────────────────────────────
            // While open it takes every key.
            if grep_open.get() {
                let pane_h = vh.unwrap_or(24).saturating_sub(1);
                let outcome = grep.write().as_mut().map(|g| g.handle_key(code, ctrl, pane_h));
                match outcome {
                    Some(GrepOutcome::Stay) => {}
                    Some(GrepOutcome::Open(hit)) => {
                        grep_open.set(false);
                        *diff.write() = None;
                        if hit.path != current_file {
                            // The remembered offset belongs to this file.
                            diff_return_scroll.set(None);
                            if let Some(handler) = &on_open_file {
                                handler(hit.path.clone());
                            }
                        }
                        grep_target.set(Some(hit));
                    }
                    Some(GrepOutcome::Replace(with, hits)) => {
                        let mut done = Replaced::default();
                        let mut open = None;
                        if let Some(s) = editor_state.write().as_mut() {
                            done = replace_hits(&hits, &with, &current_file, s);
                            open = current_file.is_file().then(|| (current_file.clone(), s.buf.to_text()));
                            on_change(s.text());
                            if let Some(mut offset) = cursor_offset.clone() {
                                offset.set(s.absolute_byte_offset());
                            }
                        }
                        if let Some(g) = grep.write().as_mut() {
                            g.replaced(!done.incomplete(), done.summary(), open);
                        }
                    }
                    _ => grep_open.set(false),
                }
                tick.set(tick.get().wrapping_add(1));
                return;
            }

            // ── Diff view ──────────────────────────────────────────────────
            // While open it owns the keyboard, except for the leader menu and
            // the explorer, so other files can be picked without leaving it.
            let picking = diff.read().as_ref().is_some_and(|d| d.picker.is_some());
            let for_app = !picking
                && (editor_typing
                    || (show_tree.get() && tree_focus.get())
                    || matches!(code, KeyCode::Char(' ') | KeyCode::Char('\\'))
                    || (show_tree.get()
                        && (code == KeyCode::Tab || (ctrl && code == KeyCode::Char('h')))));
            if diff.read().is_some() && leader.read().is_none() && !for_app {
                let pane_h = vh.unwrap_or(24).saturating_sub(1);
                let outcome = diff.write().as_mut().map(|d| d.handle_key(code, ctrl, pane_h));
                match outcome {
                    Some(DiffOutcome::Close) => *diff.write() = None,
                    Some(DiffOutcome::File(forward)) => {
                        let dir = tree_base_dir.clone().unwrap_or_else(|| PathBuf::from("."));
                        match crate::diff::adjacent_change(&dir, &diff_file, forward) {
                            Ok(path) => {
                                if let Some(handler) = &on_open_file {
                                    handler(path);
                                }
                            }
                            Err(e) => {
                                if let Some(d) = diff.write().as_mut() {
                                    d.notice = Some(e);
                                }
                            }
                        }
                    }
                    Some(DiffOutcome::Jump(line)) => {
                        *diff.write() = None;
                        // The cursor decides where the document scrolls.
                        diff_return_scroll.set(None);
                        if let Some(s) = editor_state.write().as_mut() {
                            s.row = line.min(s.buf.line_count().saturating_sub(1));
                            s.col = s.buf.first_non_blank(s.row);
                            s.col_want = s.col;
                            s.needs_rerender = true;
                        }
                        tree_focus.set(false);
                    }
                    _ => {}
                }
                tick.set(tick.get().wrapping_add(1));
                return;
            }

            // An action chosen from the leader menu or a direct shortcut; run
            // by the single dispatcher below.
            let mut action: Option<LeaderAction> = None;

            // ── Leader menu (Space) ────────────────────────────────────────
            let leader_path = leader.read().clone();
            if let Some(mut path) = leader_path {
                match code {
                    KeyCode::Backspace if !path.is_empty() => {
                        path.pop();
                        leader.set(Some(path));
                    }
                    KeyCode::Char(c) if !ctrl => match leader::step(&path, c) {
                        Step::Descend => {
                            path.push(c);
                            leader.set(Some(path));
                        }
                        Step::Run(a) => {
                            leader.set(None);
                            action = Some(a);
                        }
                        Step::Unbound => leader.set(None),
                    },
                    _ => leader.set(None),
                }
                tick.set(tick.get().wrapping_add(1));
                if action.is_none() {
                    return;
                }
            }

            let editor_idle = editor_state.read().as_ref().map_or(true, |s| {
                s.mode == Mode::Normal
                    && s.operator.is_none()
                    && s.pending.is_none()
                    && s.count_buf.is_empty()
            }) && !pending_g.get();
            let tree_open = show_tree.get();
            let tree_has_focus = tree_open && tree_focus.get() && !editor_typing;

            if action.is_none() && !ctrl && !tree_searching.get() && !editor_typing {
                if code == KeyCode::Char(' ') && (editor_idle || tree_has_focus) {
                    leader.set(Some(Vec::new()));
                    tick.set(tick.get().wrapping_add(1));
                    return;
                }
                // `\` shows the explorer, focuses it, or hides it.
                if code == KeyCode::Char('\\') && (editor_idle || tree_has_focus) {
                    action = Some(LeaderAction::Explorer);
                }
            }

            // ── Pane focus: explorer ⇄ document ────────────────────────────
            // Ctrl-h / Ctrl-l move left / right like window navigation in
            // Vim; Tab flips between the two. Many terminals send Ctrl-h as
            // Backspace, so Backspace in an idle document also moves left.
            if action.is_none() && tree_open && !tree_searching.get() && !editor_typing {
                let to_tree = !tree_has_focus
                    && ((ctrl && code == KeyCode::Char('h'))
                        || (editor_idle && matches!(code, KeyCode::Tab | KeyCode::Backspace)));
                let to_doc = tree_has_focus
                    && ((ctrl && code == KeyCode::Char('l')) || code == KeyCode::Tab);
                if to_tree || to_doc {
                    tree_focus.set(to_tree);
                    tick.set(tick.get().wrapping_add(1));
                    return;
                }
            }

            // ── Action dispatcher ──────────────────────────────────────────
            if let Some(action) = action {
                let editor_cmd = |cmd: &str, editor_state: &mut Ref<Option<EditorState>>| -> bool {
                    let mut quit = false;
                    if let Some(s) = editor_state.write().as_mut() {
                        s.cmd_buf = cmd.to_string();
                        quit = s.execute_command();
                        s.needs_rerender = false;
                    }
                    quit
                };
                let mut quit = false;
                match action {
                    LeaderAction::Explorer => {
                        if !show_tree.get() {
                            if tree_root.read().is_none() {
                                let dir = tree_base_dir
                                    .clone()
                                    .unwrap_or_else(|| std::path::PathBuf::from("."));
                                *tree_root.write() = FileNode::from_dir(&dir);
                            }
                            // Start on the open file when it's visible.
                            let rows = tree_root
                                .read()
                                .as_ref()
                                .map(|root| tree_rows(root, ""))
                                .unwrap_or_default();
                            let here = rows.iter().position(|n| n.path == current_file).unwrap_or(0);
                            tree_selected.set(here);
                            show_tree.set(true);
                            tree_focus.set(true);
                        } else if tree_focus.get() {
                            show_tree.set(false);
                            tree_focus.set(false);
                            tree_search.set(String::new());
                            tree_searching.set(false);
                        } else {
                            tree_focus.set(true);
                        }
                    }
                    LeaderAction::ToggleHidden => {
                        toggle_hidden_files(&mut tree_root, &mut tree_selected, &tree_search, &mut search_cache);
                        let shown = crate::components::file_tree::show_hidden();
                        if let Some(s) = editor_state.write().as_mut() {
                            s.message = if shown { "Showing hidden files" } else { "Hiding hidden files" }.into();
                        }
                    }
                    LeaderAction::FindFile | LeaderAction::NextTheme => {
                        if let Some(handler) = &on_app_action {
                            handler(action);
                        }
                    }
                    LeaderAction::Grep | LeaderAction::Replace | LeaderAction::GrepResume => {
                        let dir = tree_base_dir.clone().unwrap_or_else(|| PathBuf::from("."));
                        let text = editor_state.read().as_ref().map(|s| s.buf.to_text()).unwrap_or_default();
                        let (root, open) = grep_view::scope_of(&dir, &diff_file, text);
                        let mut last = grep.write();
                        match last.as_mut() {
                            Some(g) if action == LeaderAction::GrepResume => g.resume(open),
                            _ if action == LeaderAction::Replace => *last = Some(GrepState::replacing(root, open)),
                            _ => *last = Some(GrepState::new(root, open)),
                        }
                        grep_target.set(None);
                        grep_open.set(true);
                        tree_focus.set(false);
                    }
                    LeaderAction::Search => {
                        tree_focus.set(false);
                        if let Some(s) = editor_state.write().as_mut() {
                            s.mode = Mode::Normal;
                            handle_key(s, KeyCode::Char('/'), false);
                        }
                    }
                    LeaderAction::Save => quit = editor_cmd("w", &mut editor_state),
                    LeaderAction::Quit => quit = editor_cmd("q", &mut editor_state),
                    LeaderAction::SaveQuit => quit = editor_cmd("wq", &mut editor_state),
                    LeaderAction::ForceQuit => quit = editor_cmd("q!", &mut editor_state),
                    LeaderAction::ToggleMath => quit = editor_cmd("math", &mut editor_state),
                    LeaderAction::Serve => quit = editor_cmd("serve", &mut editor_state),
                    LeaderAction::ExportHtml => quit = editor_cmd("export html", &mut editor_state),
                    LeaderAction::ExportPdf => quit = editor_cmd("export pdf", &mut editor_state),
                    LeaderAction::GrowGraphics => adjust_graphics(0.25),
                    LeaderAction::ShrinkGraphics => adjust_graphics(-0.25),
                    LeaderAction::Keymaps => show_help.set(true),
                    LeaderAction::Diff(preset) => {
                        let buffer = editor_state.read().as_ref().map(|s| s.buf.to_text());
                        open_diff(&mut diff, &diff_file, buffer, preset, &mut editor_state);
                        tree_focus.set(false);
                    }
                }
                tick.set(tick.get().wrapping_add(1));
                if quit {
                    on_quit(());
                }
                return;
            }

            // ── File tree (when it has focus) ──────────────────────────────
            // The explorer owns the keyboard while focused; only the command
            // line (`:`) and Ctrl shortcuts reach the document.
            if tree_has_focus && !(code == KeyCode::Char(':') && !tree_searching.get()) && !(ctrl && !tree_searching.get()) {
                // ── Search mode: type characters to filter ─────────────────
                if tree_searching.get() {
                    match code {
                        KeyCode::Esc => {
                            tree_searching.set(false);
                            tree_search.set(String::new());
                        }
                        KeyCode::Enter => tree_searching.set(false),
                        KeyCode::Backspace => {
                            let mut s = tree_search.read().clone();
                            s.pop();
                            tree_search.set(s);
                            tree_selected.set(0);
                        }
                        KeyCode::Char(c) => {
                            let mut s = tree_search.read().clone();
                            s.push(c);
                            tree_search.set(s);
                            tree_selected.set(0);
                        }
                        _ => {}
                    }
                    tick.set(tick.get().wrapping_add(1));
                    return;
                }

                // Freshly recompute the visible rows so selection/expansion
                // always operate on the current tree, not a stale snapshot.
                let search_q = tree_search.read().clone();
                let visible: Vec<(PathBuf, bool, bool)> = {
                    // (path, is_dir, expanded)
                    let guard = tree_root.read();
                    match guard.as_ref() {
                        Some(root) => cached_tree_rows(root, &search_q, search_cache.clone())
                            .into_iter()
                            .map(|n| (n.path, n.is_dir, n.expanded))
                            .collect(),
                        None => Vec::new(),
                    }
                };
                let max = visible.len().saturating_sub(1);
                let mut toggle_selected = || {
                    if let Some((target, _, _)) = visible.get(tree_selected.get()) {
                        let target = target.clone();
                        if let Some(root) = tree_root.write().as_mut() {
                            FileNode::toggle(root, &target);
                        }
                    }
                };
                let page = (vh.unwrap_or(24) as usize / 2).max(1);
                let mut open = |path: &PathBuf| {
                    if let Some(handler) = &on_open_file {
                        handler(path.clone());
                    }
                    // Like opening a file from an explorer in an editor: the
                    // document takes focus; the explorer stays open.
                    tree_focus.set(false);
                };
                match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        tree_selected.set(tree_selected.get().saturating_sub(1).min(max));
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        tree_selected.set((tree_selected.get() + 1).min(max));
                    }
                    KeyCode::Char('g') | KeyCode::Home => tree_selected.set(0),
                    KeyCode::Char('G') | KeyCode::End => tree_selected.set(max),
                    KeyCode::PageDown => tree_selected.set((tree_selected.get() + page).min(max)),
                    KeyCode::PageUp => tree_selected.set(tree_selected.get().saturating_sub(page)),
                    // Enter: toggle dirs, open files.
                    KeyCode::Enter => {
                        if let Some(node) = visible.get(tree_selected.get()).cloned() {
                            if node.1 {
                                toggle_selected();
                            } else {
                                open(&node.0);
                            }
                        }
                    }
                    // Right / l: expand a folder, or open a file.
                    KeyCode::Right | KeyCode::Char('l') => {
                        let collapsed_dir = visible
                            .get(tree_selected.get())
                            .map_or(false, |(_, is_dir, expanded)| *is_dir && !*expanded);
                        if collapsed_dir {
                            toggle_selected();
                        } else if let Some((path, false, _)) = visible.get(tree_selected.get()) {
                            open(path);
                        }
                    }
                    // Left / h: collapse expanded dir, or jump to parent.
                    KeyCode::Left | KeyCode::Char('h') => {
                        let expanded_dir = visible
                            .get(tree_selected.get())
                            .map_or(false, |(_, is_dir, expanded)| *is_dir && *expanded);
                        if expanded_dir {
                            toggle_selected();
                        } else if let Some((path, _, _)) = visible.get(tree_selected.get()) {
                            if let Some(parent) = path.parent() {
                                if let Some(i) = visible.iter().position(|n| n.0 == *parent) {
                                    tree_selected.set(i);
                                }
                            }
                        }
                    }
                    KeyCode::Char('/') => {
                        tree_searching.set(true);
                        tree_search.set(String::new());
                        tree_selected.set(0);
                    }
                    // Esc clears the filter, then hands focus back.
                    KeyCode::Esc => {
                        if !tree_search.read().is_empty() {
                            tree_search.set(String::new());
                            tree_selected.set(0);
                        } else {
                            tree_focus.set(false);
                        }
                    }
                    // `.` shows or hides dotfiles, like many file managers.
                    KeyCode::Char('.') => {
                        toggle_hidden_files(&mut tree_root, &mut tree_selected, &tree_search, &mut search_cache);
                    }
                    KeyCode::Char('q') => {
                        show_tree.set(false);
                        tree_focus.set(false);
                        tree_search.set(String::new());
                    }
                    _ => {}
                }
                tick.set(tick.get().wrapping_add(1));
                return;
            }

            // Handle editing
            let mut quit = false;
            let mut changed = false;
            let mut rerender = false;
            if let Some(s) = editor_state.write().as_mut() {
                let before = s.text();
                s.view_height = vh.unwrap_or(20) as usize;
                s.view_width = vw.unwrap_or(80) as usize;

                if handle_key(s, code, ctrl) {
                    quit = true;
                }
                let after = s.text();
                if !Arc::ptr_eq(&before, &after) {
                    changed = true;
                    on_change(after);
                }
                if s.needs_rerender {
                    rerender = true;
                    s.needs_rerender = false;
                }
                if s.help_requested {
                    s.help_requested = false;
                    show_help.set(true);
                    rerender = true;
                }
                if let Some(sides) = s.diff_requested.take() {
                    let buffer = Some(s.buf.to_text());
                    let file = diff_file.clone();
                    match command_sides(&file, &sides) {
                        Ok(pair) => {
                            *diff.write() = Some(DiffState::new(&file, buffer, pair.0, pair.1));
                        }
                        Err(e) => s.message = e,
                    }
                    rerender = true;
                }

                // Update global cursor offset
                if let Some(mut off_ref) = cursor_offset.clone() {
                    off_ref.set(s.absolute_byte_offset());
                }
            }

            if quit {
                on_quit(());
                return;
            }

            if changed || rerender {
                tick.set(tick.get().wrapping_add(1));
            }

            // Scroll and Navigation logic (Normal and Visual modes only)
            let current_mode = editor_state
                .read()
                .as_ref()
                .map(|s| s.mode.clone())
                .unwrap_or(Mode::Normal);
            let is_editing_mode = matches!(
                current_mode,
                Mode::Insert | Mode::Command | Mode::Search { .. }
            );
            let (intent, new_pending_g) =
                intent_from_key(code, ctrl, pending_g.get(), is_editing_mode);
            pending_g.set(new_pending_g);

            // Live graphics size adjustment (Normal/Visual modes): resize every
            // image / diagram / formula up or down and see the result at once.
            // In files with a code outline `[` / `]` are motions instead.
            let has_outline = editor_state
                .read()
                .as_ref()
                .is_some_and(|s| crate::syntax::is_supported(std::path::Path::new(&s.filename)));
            if !is_editing_mode && !has_outline {
                let delta = match code {
                    KeyCode::Char('[') => Some(-0.25),
                    KeyCode::Char(']') => Some(0.25),
                    _ => None,
                };
                if let Some(delta) = delta {
                    adjust_graphics(delta);
                    tick.set(tick.get().wrapping_add(1));
                }
            }

            let old_scroll = scroll_handle.read().scroll_offset();

            if let ScrollIntent::None = intent { /* no-op */
            } else {
                let viewport_height = scroll_handle.read().viewport_height() as i32;
                let delta = scroll_delta(intent, viewport_height);
                match delta {
                    ScrollDelta::Absolute(offset) => {
                        scroll_handle.write().scroll_to(offset);
                    }
                    ScrollDelta::Relative(d) => {
                        scroll_handle.write().scroll_by(d);
                    }
                    ScrollDelta::ToEnd => {
                        scroll_handle.write().scroll_to_bottom();
                        stick_to_bottom.set(true);
                    }
                    ScrollDelta::None => {}
                }
            }

            let new_scroll = scroll_handle.read().scroll_offset();
            if old_scroll != new_scroll {
            }
        }
    });

    // When a different file is opened (file_path changes), reset scroll to
    // the top — otherwise the new document opens at the old scroll offset,
    // which looks like "nothing happened". Keyed on file_path only, so
    // ordinary edit echoes of `content` never trigger it.
    hooks.use_effect(
        {
            let mut scroll_handle = scroll_handle.clone();
            move || {
                scroll_handle.write().scroll_to(0);
            }
        },
        props.file_path.clone(),
    );

    let file_path = props.file_path.clone();
    // When the sidebar is open the content viewport narrows by its width so
    // text wrapping and graphics sizing adapt to the remaining columns.
    let tree_open = show_tree.get();
    let pane_w = vw
        .unwrap_or(100)
        .saturating_sub(if tree_open { TREE_WIDTH } else { 0 });
    // Text column: capped and centered; the scrollbar takes the last column.
    let usable = pane_w.saturating_sub(1);
    // Pictures are not prose: they may use the whole pane.
    let max_column = if is_picture { u32::MAX } else { MAX_COLUMN };
    let col_w = usable.saturating_sub(2 * MIN_SIDE).min(max_column).max(16);
    let side = usable.saturating_sub(col_w);
    let pad_left = side / 2;
    let pad_right = side - pad_left;
    // Downstream components derive their usable width as
    // `viewport.width - CONTENT_H_INSET`; hand them exactly the column.
    let column_vw = Some(col_w + theme::CONTENT_H_INSET);
    let content_vh = vh.map(|h| h.saturating_sub(1));
    // Current file for highlighting in the tree.
    let current_file_for_tree = if tree_open {
        std::fs::canonicalize(&props.file_path).unwrap_or_else(|_| props.file_path.clone())
    } else {
        props.file_path.clone()
    };
    let tree_search_text = tree_search.read().clone();
    let tree_is_searching = tree_searching.get();

    // ── Status line ──────────────────────────────────────────────────────
    let display_name = display_path(&props.file_path, props.base_dir.as_deref());
    let (row, col) = cursor_row_col.unwrap_or((0, 0));
    let percent = if line_count <= 1 { 100 } else { (row * 100) / (line_count - 1) };
    let position = if is_picture {
        picture_size.map(|(w, h)| format!("{w}×{h}")).unwrap_or_default()
    } else {
        format!("{}:{}  {percent}%", row + 1, col + 1)
    };
    let message: Option<(Color, String)> = if current_mode == Mode::Command {
        None
    } else if let Some((ok, text)) = props.notice.clone() {
        Some((if ok { theme::green() } else { theme::red() }, text))
    } else if !current_msg.is_empty() {
        let is_err = current_msg.starts_with("E") && current_msg.contains(':');
        Some((if is_err { theme::red() } else { theme::muted() }, current_msg.clone()))
    } else {
        None
    };
    let pending = props.pending_graphics;
    let explorer_focused = tree_open && tree_focus.get();
    let (mode_label, mode_color) = if explorer_focused && current_mode == Mode::Normal {
        ("EXPLORER", theme::cyan())
    } else if is_picture && current_mode == Mode::Normal {
        ("IMAGE", current_mode.color())
    } else {
        (current_mode.label(), current_mode.color())
    };
    let leader_path = leader.read().clone();
    // The search and diff views replace the document pane while open.
    let grep_pane = grep.read().as_ref().filter(|_| grep_open.get()).map(|g| {
        (grep_view::view(g, pane_w, content_vh.unwrap_or(24)), (g.status_color(), g.status()))
    });
    let (grep_pane, grep_status) = grep_pane.unzip();
    let diff_pane = {
        let guard = diff.read();
        guard.as_ref().map(|d| diff_view::view(d, pane_w, content_vh.unwrap_or(24)))
    };
    let diff_status = diff.read().as_ref().map(|d| d.status());
    let (mode_label, mode_color) = if diff_status.is_some() { ("DIFF", theme::magenta()) } else { (mode_label, mode_color) };
    let (mode_label, mode_color) = if grep_open.get() { ("SEARCH", theme::yellow()) } else { (mode_label, mode_color) };
    let message = grep_status.or(diff_status.clone().map(|text| (theme::muted(), text))).or(message);
    let command_line = match current_mode {
        Mode::Command => Some(format!(":{}", current_cmd)),
        Mode::Search { .. } => Some(current_cmd.clone()),
        _ => None,
    };

    // These views replace the document while open; the document (and its
    // terminal graphics) unmounts meanwhile so no image shows through.
    let main_pane = match grep_pane.or(diff_pane) {
        Some(pane) => pane,
        None if is_picture => {
            // Absolute, so it is not resolved against the file's own folder.
            let url = std::fs::canonicalize(&file_path).unwrap_or_else(|_| file_path.clone());
            let name = url.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            element! {
                // Keyed by file, so each picture gets its own terminal graphic.
                View(
                    key: url.clone(),
                    flex_grow: 1.0,
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    padding_top: 1,
                    overflow: Overflow::Hidden,
                ) {
                    Image(
                        url: url.to_string_lossy().to_string(),
                        file_path: file_path,
                        alt: Some(format!("{name} (this terminal cannot display images)")),
                        viewport: Some(Viewport::new(content_vh, column_vw, Some(0))),
                    )
                }
            }
            .into_any()
        }
        None => element! {
            View(flex_grow: 1.0) {
                ScrollView(
                    handle: Some(scroll_handle),
                    keyboard_scroll: Some(false),
                    scrollbar_thumb_color: Some(theme::dark_grey()),
                    scrollbar_track_color: Some(theme::bg()),
                ) {
                    #(Some(page(pad_left, col_w, pad_right, element! {
                    BlocksRenderer(
                        blocks,
                        content: current_content,
                        file_path: file_path,
                        viewport: Some(Viewport::new(content_vh, column_vw, Some(scroll_handle.read().scroll_offset()))),
                        cursor_offset: props.cursor_offset.clone(),
                        editor_state: Some(editor_state.clone()),
                        scroll_handle: Some(scroll_handle.clone()),
                    )
                    }.into_any())))
                }
            }
        }
        .into_any(),
    };

    element! {
    View(width: vw.unwrap_or(100), height: vh.unwrap_or(100), flex_direction: FlexDirection::Column, background_color: theme::bg()) {
        View(flex_grow: 1.0, flex_direction: FlexDirection::Row) {
            #(tree_open.then(|| {
                element! {
                    FileTreePanel(
                        visible: visible_tree,
                        selected: tree_selected.get(),
                        width: TREE_WIDTH,
                        current_file: Some(current_file_for_tree.clone()),
                        search_query: tree_search_text.clone(),
                        is_searching: tree_is_searching,
                        focused: explorer_focused,
                        height: content_vh.unwrap_or(24),
                        marks: tree_marks,
                    )
                }
                .into_any()
            }))
            #(Some(main_pane))
        }
        // Single status line: mode · file · message ……… progress · position · help
        View(width: 100pct, height: 1, background_color: theme::status_bg(), flex_direction: FlexDirection::Row) {
            View(background_color: mode_color, padding_left: 1, padding_right: 1) {
                Text(content: mode_label, color: theme::dark_bg(), weight: Weight::Bold)
            }
            #(if let Some(cmd) = command_line {
                // Command / search entry owns the line, with a visible caret.
                Some(element! {
                    View(flex_grow: 1.0, padding_left: 1, flex_direction: FlexDirection::Row) {
                        Text(content: cmd, color: theme::fg(), wrap: TextWrap::NoWrap)
                        View(background_color: theme::fg(), width: 1) {
                            Text(content: " ")
                        }
                    }
                }.into_any())
            } else {
                Some(element! {
                    View(flex_grow: 1.0, flex_direction: FlexDirection::Row, overflow: Overflow::Hidden) {
                        View(padding_left: 1, flex_shrink: 0.0) {
                            Text(content: display_name.clone(), color: theme::fg(), wrap: TextWrap::NoWrap)
                        }
                        #(is_modified.then(|| element! {
                            View(padding_left: 1, flex_shrink: 0.0) {
                                Text(content: "●", color: theme::orange())
                            }
                        }.into_any()))
                        #(message.clone().map(|(color, text)| element! {
                            View(padding_left: 2, flex_shrink: 1.0, overflow: Overflow::Hidden) {
                                Text(content: text, color: color, wrap: TextWrap::NoWrap)
                            }
                        }.into_any()))
                    }
                }.into_any())
            })
            #((pending > 0).then(|| element! {
                View(padding_right: 2, flex_shrink: 0.0) {
                    Text(content: format!("◌ rendering {pending}"), color: theme::blue())
                }
            }.into_any()))
            View(padding_right: 2, flex_shrink: 0.0) {
                Text(content: position, color: theme::muted(), wrap: TextWrap::NoWrap)
            }
            View(padding_right: 1, flex_shrink: 0.0, flex_direction: FlexDirection::Row) {
                Text(content: "Space", color: theme::fg(), weight: Weight::Bold)
                Text(content: " menu", color: theme::comment())
            }
        }
        // Which-key style menu, docked just above the status line.
        #(leader_path.map(|path| {
            let w = vw.unwrap_or(100);
            let h = leader::menu_height(&path, w);
            element! {
                View(position: Position::Absolute, left: 0, top: vh.unwrap_or(30).saturating_sub(1 + h) as i32, width: w, height: h) {
                    LeaderMenu(path: path, width: w)
                }
            }.into_any()
        }))
        #(show_help.get().then(|| element! {
            HelpOverlay(width: vw.unwrap_or(100), height: vh.unwrap_or(30))
        }.into_any()))
    }
    }
}

/// Replaces the matches on the lines `hits` lists. The file open in the editor
/// is changed there, where it can be undone, and saved unless it has other
/// unsaved edits.
fn replace_hits(hits: &[Hit], with: &Replacement, open: &std::path::Path, editor: &mut EditorState) -> Replaced {
    let mut done = Replaced::default();
    for hits in hits.chunk_by(|a, b| a.path == b.path) {
        let path = &hits[0].path;
        let lines: Vec<_> = hits.iter().map(|h| (h.line, h.check)).collect();
        let outcome = if path == open {
            let saved = std::fs::read_to_string(path).is_ok_and(|disk| editor.buf.matches(&disk));
            editor.replace_lines(&lines, with).and_then(|count| {
                if saved {
                    std::fs::write(path, editor.buf.to_text()).map_err(|e| e.to_string())?;
                    editor.modified = false;
                }
                Ok(count)
            })
        } else {
            replace_in_file(path, &lines, with)
        };
        done.add(&hits[0].rel, outcome);
    }
    done
}

/// Opens the diff view on one of the `Space d` comparisons.
fn open_diff(
    diff: &mut Ref<Option<DiffState>>,
    file: &std::path::Path,
    buffer: Option<String>,
    preset: DiffPreset,
    editor_state: &mut Ref<Option<EditorState>>,
) {
    if file.is_dir() || file.as_os_str().is_empty() {
        if let Some(s) = editor_state.write().as_mut() {
            s.message = "E: Open a file to compare its versions".into();
        }
        return;
    }
    if crate::filetype::is_picture(file) {
        if let Some(s) = editor_state.write().as_mut() {
            s.message = "E: Images cannot be compared".into();
        }
        return;
    }
    let head = || Side::Rev { rev: "HEAD".into(), path: None };
    let (a, b) = match preset {
        DiffPreset::Default | DiffPreset::PickFrom | DiffPreset::OtherFile => DiffState::default_sides(file, buffer.is_some()),
        DiffPreset::Unsaved => (Side::Worktree, Side::Buffer),
        DiffPreset::Unstaged => (Side::Index, Side::Worktree),
        DiffPreset::Staged => (head(), Side::Index),
        DiffPreset::SinceCommit => (head(), Side::Worktree),
    };
    let mut state = DiffState::new(file, buffer, a, b);
    match preset {
        DiffPreset::PickFrom => state.open_picker(Pick::From, ""),
        DiffPreset::OtherFile => state.open_picker(Pick::From, "file:"),
        _ => {}
    }
    *diff.write() = Some(state);
}

/// The sides `:diff [old] [new]` asks for: no argument opens the default
/// comparison, one compares it with the editor text.
fn command_sides(file: &std::path::Path, sides: &(Option<String>, Option<String>)) -> Result<(Side, Side), String> {
    if file.is_dir() || file.as_os_str().is_empty() {
        return Err("E: Open a file to compare its versions".into());
    }
    if crate::filetype::is_picture(file) {
        return Err("E: Images cannot be compared".into());
    }
    let parse = |spec: &str| Side::resolve(spec, file).ok_or_else(|| format!("E: Not a version to compare: {spec}"));
    match sides {
        (None, _) => Ok(DiffState::default_sides(file, true)),
        (Some(a), None) => Ok((parse(a)?, Side::Buffer)),
        (Some(a), Some(b)) => Ok((parse(a)?, parse(b)?)),
    }
}

/// Grows (`delta > 0`) or shrinks every image, diagram and formula.
fn adjust_graphics(delta: f32) {
    let next = crate::output::capabilities::graphics_scale() + delta;
    if crate::output::capabilities::set_graphics_scale(next) {
        crate::output::graphics_manager::refresh_graphics();
    }
}

/// Shows or hides dotfiles in the explorer, re-reading the tree and keeping
/// the selection on the same entry when it is still listed.
fn toggle_hidden_files(
    tree_root: &mut Ref<Option<FileNode>>,
    tree_selected: &mut State<usize>,
    tree_search: &State<String>,
    search_cache: &mut Ref<(String, Vec<FileNode>)>,
) {
    let query = tree_search.read().clone();
    let before = tree_root
        .read()
        .as_ref()
        .and_then(|root| cached_tree_rows(root, &query, search_cache.clone()).get(tree_selected.get()).map(|n| n.path.clone()));
    crate::components::file_tree::toggle_hidden();
    // Filter results were listed under the old setting.
    search_cache.set((String::new(), Vec::new()));
    if let Some(root) = tree_root.write().as_mut() {
        root.refresh();
    }
    let rows = tree_root
        .read()
        .as_ref()
        .map(|root| cached_tree_rows(root, &query, search_cache.clone()))
        .unwrap_or_default();
    let at = before.and_then(|p| rows.iter().position(|n| n.path == p)).unwrap_or(0);
    tree_selected.set(at);
}

/// [`tree_rows`] with the workspace-search result memoized per query.
fn cached_tree_rows(
    root: &FileNode,
    query: &str,
    mut cache: Ref<(String, Vec<FileNode>)>,
) -> Vec<FileNode> {
    if query.is_empty() {
        return tree_rows(root, "");
    }
    if cache.read().0 == query {
        return cache.read().1.clone();
    }
    let rows = tree_rows(root, query);
    cache.set((query.to_string(), rows.clone()));
    rows
}

/// The file name shown in the status line: relative to the workspace (or the
/// current directory), falling back to a `~`-shortened absolute path.
fn display_path(file: &std::path::Path, base: Option<&std::path::Path>) -> String {
    let full = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let candidates = base
        .filter(|b| !b.as_os_str().is_empty())
        .map(|b| b.to_path_buf())
        .into_iter()
        .chain(std::env::current_dir().ok());
    for dir in candidates {
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        if let Ok(rel) = full.strip_prefix(&dir) {
            if !rel.as_os_str().is_empty() {
                return rel.display().to_string();
            }
        }
    }
    let text = full.display().to_string();
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && text.starts_with(&home) => format!("~{}", &text[home.len()..]),
        _ => text,
    }
}

/// The scrolled page: `content` in its text column between the side margins.
///
/// The widths are fixed, not flexible: the layout engine also measures flexible
/// boxes at their narrowest, and if a picture or table makes that as wide as the
/// real width, it reuses that height, with text wrapped at every word. The page
/// would then scroll far past its end.
fn page(
    pad_left: u32,
    col_w: u32,
    pad_right: u32,
    content: AnyElement<'static>,
) -> AnyElement<'static> {
    element! {
        View(
            width: pad_left + col_w + pad_right,
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            padding_left: pad_left,
            padding_right: pad_right,
            padding_top: 1,
            padding_bottom: 2,
        ) {
            View(width: col_w, flex_shrink: 0.0, flex_direction: FlexDirection::Column) {
                #(Some(content))
            }
        }
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Height the page gets inside a scroll pane, with a picture `width` wide.
    fn page_height(width: u32) -> usize {
        let lines = (0..10).map(|_| {
            let words = (0..4).map(|_| element!(Text(content: "word ")));
            element! {
                View(flex_direction: FlexDirection::Row, flex_wrap: FlexWrap::Wrap) { #(words) }
            }
        });
        let content = element! {
            View(flex_direction: FlexDirection::Column) {
                #(lines)
                View(flex_direction: FlexDirection::Column) {
                    View(width, height: 20)
                }
            }
        }
        .into_any();
        let pane = element! {
            View(width: 118, height: 200) {
                View(overflow: Overflow::Hidden, flex_grow: 1.0, height: 100pct) {
                    View(position: Position::Absolute, top: 0, width: 100pct) {
                        View(width: 100pct, border_style: BorderStyle::Single) {
                            #(Some(page(11, 94, 11, content)))
                        }
                    }
                }
            }
        }
        .to_string();
        pane.lines().position(|l| l.contains('└')).unwrap() - 1
    }

    #[test]
    fn replacing_goes_through_the_editor_for_the_open_file() {
        let dir = std::env::temp_dir().join(format!("rivas_replace_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.md"), dir.join("b.md"));
        let with = Replacement::new("cat", false, "dog").unwrap();
        let read = |p| std::fs::read_to_string(p).unwrap();
        for unsaved in [false, true] {
            std::fs::write(&a, "cat\n").unwrap();
            std::fs::write(&b, "cat\n").unwrap();
            let mut s = EditorState::new(a.to_string_lossy().into(), if unsaved { "new\ncat\n" } else { "cat\n" });
            let open = Some((a.clone(), s.buf.to_text()));
            let scope = crate::search::Scope { root: &dir, hidden: false, limit: 9, open, replace: None };
            let found = crate::search::run(&scope, &crate::search::compile("cat", false).unwrap(), || false, |_| {});
            let done = replace_hits(&found.unwrap().hits, &with, &a, &mut s);
            assert_eq!(done.summary(), "Replaced 2 matches in 2 files");
            assert_eq!(read(&b), "dog\n");
            // Other unsaved edits are not written behind the user's back.
            assert_eq!(read(&a), if unsaved { "cat\n" } else { "dog\n" });
            assert_eq!(s.modified, unsaved);
            assert_eq!(s.buf.to_text(), if unsaved { "new\ndog\n" } else { "dog\n" });
            s.undo();
            assert!(s.buf.to_text().ends_with("cat\n") && s.modified);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_is_as_tall_as_its_content_next_to_wide_pictures() {
        for width in [40, 90, 92, 93, 94] {
            assert_eq!(page_height(width), 1 + 10 + 20 + 2, "picture {width} wide");
        }
    }
}
