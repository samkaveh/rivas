/// Line-wrapping aware rendering of Markdown blocks with cursor overlay for the editor.
pub mod blocks_renderer;
/// Syntax-highlighted fenced code block rendering.
pub mod code_block;
/// Comparing the open file between any two versions (TUI diff view).
pub mod diff_view;
/// Top-level editor view combining cursor info and the block renderer.
pub mod document;
/// Vim-style modal editor with Normal, Insert, Visual, Command, and Search modes.
pub mod editor;
/// Collapsible left-side file explorer panel.
pub mod file_tree;
/// Footnote definition rendering with dim label marker.
pub mod footnote_block;
/// Searching the contents of all files in the workspace.
pub mod grep_view;
/// ATX heading rendering (h1–h6) with optional icons.
pub mod heading;
/// Keyboard shortcut reference overlay (F1 / `:help`).
pub mod help;
/// Shared syntect syntax highlighting for raw buffer views.
pub mod highlight;
/// Which-key style `Space` leader menu.
pub mod leader;
/// Raw HTML passthrough block rendering.
pub mod html_block;
/// Inline image rendering with Kitty/iterm2 protocol support.
pub mod image;
/// Inline Markdown rendering (bold, italic, code, links, etc.).
pub mod inline_renderer;
/// Shared Kitty-graphics hook used by image/math/mermaid components.
pub mod kitty_graphic;
/// Bullet and numbered list rendering.
pub mod list_block;
/// LaTeX math block rendering (Unicode or image mode).
pub mod math_block;
/// Mermaid diagram block rendering.
pub mod mermaid_block;
/// Paragraph text rendering with inline Markdown.
pub mod paragraph;
/// Blockquote rendering with left-border styling.
pub mod quote_block;
/// Normal-mode raw buffer view with cursor, rendered inside block components.
pub mod raw_buffer;
/// Shows the source of just the part of a block under the cursor.
pub mod reveal;
/// Scroll viewport management and scroll-into-view behavior.
pub mod scroll;
/// Highlighted chunk of a source or plain-text file.
pub mod source_block;
/// Markdown table rendering with alignment support.
pub mod table_block;
/// Horizontal rule (`---`, `***`, `___`) rendering.
pub mod thematic_break;
