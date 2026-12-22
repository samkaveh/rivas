![rivas logo](./Rivas_logo.png)

# Rivas

Rivas is a terminal Markdown viewer focused on rendering rich Markdown content
directly in Kitty-compatible terminals. It parses Markdown, renders terminal
text with iocraft, and displays image-backed content through the Kitty graphics
protocol.

## Features

- Headings, paragraphs, block quotes, thematic breaks, and wrapped text.
- Inline emphasis, strong text, strikethrough, inline code, links, and inline math.
- Ordered, unordered, nested, and task lists.
- Footnotes with numeric or named labels.
- Tables with Markdown alignment markers.
- Six built-in color themes, switchable at runtime with `Ctrl+T`.
- Folder browsing: open entire folders (`rivas .` or `rivas folder/`) with a file explorer that works as its own pane (`\` or `Space e`, `Ctrl-h`/`Ctrl-l` to switch focus).
- Browser preview server with live reload: browse and view rendered Markdown in your web browser with KaTeX math, Mermaid diagrams, and instant hot-reload on save (`rivas serve` or `:serve`).
- Local raster images (Kitty graphics or text fallback).
- Mermaid diagrams rendered to PNG (Kitty graphics or text fallback).
- LaTeX-style math with two rendering modes:
  - **Unicode** (default): renders formulas as Unicode glyphs, works in any terminal.
  - **Image**: rasterizes via the Kitty graphics protocol for pixel-perfect layout.
- Vim-style editing in place: only what is under the cursor (a paragraph, list item, table row or quoted block) switches to its highlighted Markdown source, everything else stays rendered.
- Structure-aware editing for Rust, Python, JavaScript and TypeScript: a marker follows the current function, loop or `if` branch, with folding, function / class motions and text objects.
- A LazyVim-style `Space` menu that lists every action, so nothing has to be memorized.
- Vim-style keyboard navigation in the rendered viewer.
- Any text file, not just Markdown: source code, configs and plain text open syntax-highlighted (and editable) in the terminal and the browser.
- Image files (PNG, JPEG, GIF, WebP, BMP, ICO) open directly: `rivas photo.jpg`, or pick one in the explorer.
- Export Markdown as a self-contained HTML page or a PDF (`rivas export notes.md`, `:export pdf`, or the browser's Export menu).
- Diffs between any two versions of a file, in the terminal and the browser: unsaved edits, working tree, staged, any commit/branch/tag, or another file (see [Comparing versions](#-comparing-versions-diff)).

![demo of rivas features](./rivas_demo_short.gif)

## Requirements

Rivas works best with a Kitty-compatible terminal for image and diagram
rendering. Supported terminals:

- Kitty
- WezTerm
- Ghostty
- Rex

On other terminals, Rivas runs with text fallbacks: images show their alt
text (`▣ alt`), Mermaid diagrams show their source as a code block, and math
uses Unicode glyphs.

## 🚀 Installation and Usage

### 🪟 Windows

1. Download `rivas-x86_64-pc-windows-msvc.zip` from the assets of the [latest release](https://github.com/samkaveh/rivas/releases/latest).
2. Extract the `.exe` file to a folder of your choice.
3. (Optional) Add the folder to your **System PATH** to run `rivas` from any terminal.

Note: Only works with nightly WezTerm on windows (since other versions do not have full kitty support).

### 🍎 macOS

**Via Binary:**

1. Download from the assets of the [latest release](https://github.com/samkaveh/rivas/releases/latest):
   `rivas-aarch64-apple-darwin.tar.gz` for Apple Silicon (M1 and later) or
   `rivas-x86_64-apple-darwin.tar.gz` for Intel Macs.
2. Extract it: `tar -xzf rivas-*-apple-darwin.tar.gz`.
3. Move it to your bin folder: `sudo mv rivas /usr/local/bin/`.
4. **Note:** If macOS blocks the app, go to *System Settings > Privacy & Security* and click "Allow Anyway."

### 🐧 Linux

```bash
# Download the binary
curl -LO https://github.com/samkaveh/rivas/releases/latest/download/rivas-x86_64-unknown-linux-gnu.tar.gz

# Extract and install
tar -xzf rivas-x86_64-unknown-linux-gnu.tar.gz
sudo install -m 755 rivas /usr/local/bin/rivas
```

Then simply run:

```sh
rivas examples/all-rendering-cases.md
```

## Editing

Rivas edits in place with Neovim-style modes and keys. Move the cursor onto
any block and it switches to its syntax-highlighted Markdown source, right
where the rendered block was; a colored marker in the left margin shows where
you are and your mode (blue Normal, green Insert, purple Visual). Press `i` to
type, `Esc` to return to Normal mode, and `:w` to save.

In lists, tables, block quotes and footnotes only the part under the cursor
switches: one list item, one table row, or one quoted block.

### Code structure (Rust, Python, JavaScript, TypeScript)

In Rust (`.rs`), Python (`.py`, `.pyi`), JavaScript (`.js`, `.jsx`, `.mjs`,
`.cjs`) and TypeScript (`.ts`, `.tsx`, `.mts`, `.cts`) files the marker runs
beside the innermost function, class, loop or branch around the cursor, using
[tree-sitter](https://tree-sitter.github.io/).

| Keys | Action |
|---|---|
| `za` | Fold or unfold the scope under the cursor |
| `zc` / `zo` | Close / open a fold |
| `zM` / `zR` | Close / open all folds |
| `]f` / `[f` | Next / previous function |
| `]c` / `[c` | Next / previous class, struct, `impl` or interface |
| `if` / `af` | Text object: function body / whole function |
| `ic` / `ac` | Text object: class body / whole class |
| `is` / `as` | Text object: current scope's body / whole scope |

Text objects work with `d`, `c`, `y` and in Visual mode (`dif`, `yac`, `vis`).
In these files `[` and `]` are motions; resize graphics from the `Space u` menu.

### The Space menu

Press `Space` in Normal mode to open a menu of everything you can do next,
in the style of LazyVim's which-key. Keys either run an action or open a
group; `Backspace` goes back a level and `Esc` closes the menu.

| Keys | Action |
|---|---|
| `Space Space` | Find file |
| `Space e` | Explorer: show, focus or hide |
| `Space /` | Search the document |
| `Space w` | Save |
| `Space f …` | File: `f` find, `e` explorer, `w` save, `b` open in browser, `x h` / `x p` export HTML / PDF |
| `Space d …` | Diff: `d` HEAD → editor, `u` unsaved edits, `w` not staged, `s` staged, `h` HEAD → working tree, `r` a revision…, `f` another file… |
| `Space u …` | UI: `t` next theme, `m` math mode, `h` show / hide hidden files, `+` / `-` graphics size |
| `Space q …` | Quit: `q` quit, `w` save and quit, `!` quit without saving |
| `Space ?` | Full keyboard reference (also `F1` or `:help`) |

### Explorer

`\` or `Space e` opens the file explorer and moves the keyboard into it.
The explorer and the document are separate panes, like editor windows: only
the focused one receives keys, and the status line shows `EXPLORER` while the
explorer has focus.

- `Ctrl-h` / `Ctrl-l` move focus to the explorer / document; `Tab` switches.
- In the explorer: `j`/`k` move, `l` or `Enter` opens (focus returns to the
  document), `h` collapses or jumps to the parent, `/` filters the whole
  workspace, `.` shows or hides hidden (dot) files, `Esc` goes back to the
  document, `q` closes the explorer.
- While the diff view is open, the explorer marks files git reports as
  changed (`M` modified, `A` added, `U` untracked, `D` deleted, `R` renamed)
  and puts a `•` on folders with changes inside.
- Pressing `\` again from the document refocuses the explorer; from the
  explorer it hides it.

## CLI Options

```sh
rivas [OPTIONS] [PATH]
rivas serve [OPTIONS] [PATH]
rivas export [--format html|pdf] [-o OUTPUT] FILE.md
```

| Option | Description |
|---|---|
| `--serve` | Start browser server with live reload and rich web rendering. |
| `--port <PORT>` | Port for the browser server (default: 3000). |
| `--no-open` | Do not automatically open the browser when serving. |
| `--math <MODE>` | Math rendering mode: `unicode` (default) or `image`. Unicode works everywhere; image requires Kitty graphics. |
| `--force-kitty` | Force Kitty graphics protocol even if the terminal is not auto-detected. Use if your terminal supports Kitty but isn't recognized. |
| `-t, --theme <THEME>` | Color theme: `tokyo-night` (default), `dracula`, `nord`, `gruvbox-dark`, `catppuccin-mocha`, or `solarized-light`. Can also be switched at runtime with `Ctrl+T`. |
| `--cell-width <PX>` | Override the pixel width of a terminal cell. Graphics are shown at their natural size mapped onto this cell, so this grows/shrinks images, diagrams, and formulas. Use to correct a terminal whose `TIOCGWINSZ` pixel size is wrong (e.g., a secondary display). If only one axis is given, the other defaults to its standard value (16). |
| `--cell-height <PX>` | Override the pixel height of a terminal cell (see `--cell-width`). If only one axis is given, the other defaults to 8. |
| `--format <FORMAT>` | Export format: `html` or `pdf`. Defaults to the `-o` file's extension, else `html`. |
| `-o, --output <FILE>` | Where to write an export (default: next to the source file). |
| `--debug` | Outline every block and graphic with its size, for debugging layout. |

### 📂 Opening Folders and File Tree

You can open entire folders directly without specifying a starting file:

```sh
rivas .
rivas docs/
rivas /path/to/notes
```

Running `rivas` with no arguments in a terminal will automatically open the current directory.

- Rivas opens with the explorer visible on the left and focused.
- If a `README.md` or `index.md` exists in the folder, it is displayed immediately.
- Use `↑`/`↓` (or `j`/`k`) to navigate files and `Enter` to open a file or toggle a folder; opening a file moves focus to the document.
- `Ctrl-h` / `Ctrl-l` (or `Tab`) move between the explorer and the document; see [Explorer](#explorer).
- Press `/` in the explorer to search every file in the workspace by path, including inside collapsed folders.

### 🌐 Serving in the Browser

Leverage your web browser's native rendering capabilities (crisp typography, KaTeX LaTeX math, interactive Mermaid.js diagrams, syntax highlighted code, and live hot-reload on save):

**From the CLI:**
```sh
# Serve the current directory and open the browser:
rivas serve

# Or serve a specific folder or file:
rivas serve docs/
rivas docs/ --serve
rivas serve README.md --port 8080
```

**From inside the TUI editor:**
Press `:` in Normal mode and type `:serve` or `:browser`. Rivas will start the background server and open your current document in the browser immediately.

**Browser Features:**
- **Sidebar File Explorer**: Collapsible folder tree with instant filtering (`/` or `Ctrl/⌘+K`); `\` shows or hides it.
- **Live Reload (SSE)**: Automatically reloads whenever any Markdown file is edited and saved. Scroll position is preserved across reloads.
- **Rich Rendering**: KaTeX math ($...$ and $$...$$), Mermaid diagrams, GitHub-flavored tables, task lists, and relative image resolution.
- **Light & Dark**: Follows your system setting; toggle with `t` or the header button.
- **Editor with Live Preview**: Press `e` for a side-by-side editor whose preview updates as you type; save with `Ctrl/⌘+S`.
- **Reading Aids**: An "On this page" outline, linkable headings, copy buttons on code blocks, and GitHub alerts (`> [!NOTE]`).
- **Source & Copy**: View the Markdown source (`r`) or copy it (`c`). Press `?` for all shortcuts.
- **Diff & Changes**: Compare the file's versions (`d`, or the Diff button) and list every file git reports as changed (`g`, or *Changes* under the file list).

### 🔀 Comparing versions (diff)

Any version of a file can be compared with any other, in either direction.
A side is one of:

| Side | Meaning |
|---|---|
| `buffer` | The text in the editor, including unsaved edits (terminal only) |
| `worktree` | The file as saved on disk |
| `index` | The staged copy (git index) |
| `HEAD`, `HEAD~3`, `main`, `v1.2`, `a1b2c3d`, `stash@{0}` | The file at any git revision |
| `main:docs/old.md` | Another path at a revision (relative to the file's folder) |
| `file:other.md` (or just `other.md`) | Another file on disk |

**In the terminal**, press `Space d` for the common comparisons or type
`:diff` (HEAD → editor), `:diff HEAD~3` (HEAD~3 → editor) or
`:diff main index`. The diff replaces the document until you close it:

| Key | Action |
|---|---|
| `j` `k`, `Ctrl-d` `Ctrl-u`, `g` `G` | Move |
| `]` `[` (or `n` `N`) | Next / previous change |
| `a` / `b` | Pick the old / new side from commits, branches, tags, the stash and other files — or type any revision or path |
| `s` | Swap sides |
| `J` / `K` | Next / previous changed file |
| `Space e` or `\` | Explorer: open another file and see its diff |
| `v` | Unified ⇄ side by side |
| `c` | Context: 3 lines → 10 → whole file |
| `h` `l` | Scroll long lines sideways |
| `Enter` | Close and jump to that line in the editor |
| `q` / `Esc` | Close |

**In the browser**, press `d` (or the *Diff* button) on any text file. Pick
*From* and *To* in the bar — this file's versions, commits that touched it,
branches, tags, other files, or *Revision…* / *Another file…* to type one —
then choose *Unified* or *Split* and how much context to show. Picking
another file in the sidebar shows its diff. `s` swaps,
`v` switches layout, `]` / `[` jump between changes, and `r` / `c` show or
copy the unified patch. Each comparison has its own URL
(`/diff/notes.md?a=HEAD~2&b=worktree&view=split`). `g` opens **Changes**:
every changed file, grouped as staged, not staged and untracked, each linking
to its diff.

### 📤 Exporting Markdown

Turn a Markdown file into a rendered document you can share:

```sh
rivas export notes.md                 # → notes.html
rivas export notes.md --format pdf    # → notes.pdf
rivas export notes.md -o ~/Desktop/report.pdf
```

- **HTML** is a single self-contained file: styles are inlined and local
  images embedded, so it can be mailed or attached as is. Math, Mermaid
  diagrams and code highlighting render when it is opened (from the same CDN
  builds the browser preview uses, so they need a network connection).
  Links to other `.md` files point at their exported `.html` siblings.
- **PDF** is that page printed by a headless Chromium-family browser (Chrome,
  Chromium, Edge or Brave), always in the light theme. Set `RIVAS_BROWSER` to
  a browser binary if yours isn't found.

In the terminal use `:export`, `:export pdf`, or `Space f x`. In the browser,
the **Export** menu (or `x`) downloads HTML or PDF, or opens a print view;
without a headless browser installed, PDF falls back to the print dialog.

### 🗂 Viewing Other Files

Rivas opens any text file, not only Markdown. Source code, configs and plain
text are shown syntax-highlighted (by extension, plus names like `Makefile`
and `Dockerfile`) and can be edited in place just like Markdown. In the
browser, the file list shows every file: text files open in a code view with
line numbers, images are displayed, and binaries can be opened raw.

Images (PNG, JPEG, GIF, WebP, BMP and ICO) also open in the terminal, from the
command line, the explorer or `Ctrl+P`. They are scaled down to fit the pane,
`[` / `]` shrink and grow them, and they are read-only. This needs a
Kitty-compatible terminal. SVG files open as editable source.

### Themes

Rivas ships with six built-in color themes:

| Theme | Style |
|---|---|
| `tokyo-night` | Dark (default) |
| `dracula` | Dark |
| `nord` | Dark |
| `gruvbox-dark` | Dark |
| `catppuccin-mocha` | Dark |
| `solarized-light` | Light |

Select one at startup:

```sh
rivas --theme dracula document.md
```

Or cycle through all themes at runtime with `Ctrl+T` (or `Space u t`); the new theme's name is
shown briefly in the status line. Syntax highlighting, math images, and Mermaid
diagrams all follow the active theme.

### Math Modes

**Unicode mode** (`--math unicode`, the default) converts LaTeX formulas to
Unicode glyphs. This works in any terminal and is fast.

**Image mode** (`--math image`) rasterizes formulas via the Kitty graphics
protocol for pixel-perfect rendering. Requires a Kitty-compatible terminal
(Kitty, WezTerm, Ghostty, or Rex). If the terminal is not recognized, Rivas
automatically falls back to Unicode mode with a warning.

You can also switch math modes at runtime by pressing `:` in Normal mode and
typing `math unicode`, `math image`, or just `math` to toggle.

### Force Kitty Graphics

If your terminal supports the Kitty graphics protocol but is not auto-detected,
use `--force-kitty` to enable it:

```sh
rivas --force-kitty --math image document.md
```

This overrides the terminal detection and attempts Kitty graphics for images,
diagrams, and image-mode math. If the terminal doesn't actually support the
protocol, images and diagrams will simply not render.

### Adjusting Graphic Sizes

Images and diagrams render at their **natural size** (their own pixels mapped
onto the terminal cell), shrinking if they would overflow the screen. If the
automatic cell-size detection is wrong for your display, you can resize
graphics two ways:

- **At runtime** — in Normal/Visual mode press `[` to shrink or `]` to enlarge
  every image, diagram, and formula (or `Space u -` / `Space u +`), and see the
  result immediately.

- **From the CLI** — pin the cell size explicitly with `--cell-width` /
  `--cell-height` (see the table above). This also changes the rasterization
  resolution, so use it when you want sizing to be fixed ahead of time.

## Supported Markdown Notes

Math can be written inline with dollar delimiters:

```md
The quadratic formula is $x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$.
```

Display math can use `$$` blocks or fenced `math` blocks:

````md
$$
\int_0^\infty e^{-x} \, dx = 1
$$

```math
\Delta(Rivas) = \delta(rivas) \times \frac{2}{2}
```
````

Press `:math` in Normal mode to toggle between Unicode and Image rendering
at runtime, or use `:math unicode` / `:math image` to switch directly.

Mermaid diagrams use fenced `mermaid` blocks:

````md
```mermaid
flowchart LR
  A --> B --> C
```
````

Local images are resolved relative to the Markdown file:

```md
![Seedling](./seedling.png)
```

Footnotes work with numeric or named labels:

```md
Rivas supports footnotes[^1] and named ones[^note].

[^1]: A numeric footnote body.
[^note]: A named footnote body.
```

Numeric references render as superscript markers; definitions render inline at
their source position with their label.

## Development

Run the test suite:

```sh
cargo test
```

The math tests compile LaTeX-like input through TyLax and Typst, rasterize the
resulting SVG to PNG, and verify that rendered output is not an all-white page.
