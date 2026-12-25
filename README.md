![Rivas logo](./Rivas_logo.png)

# Rivas

Read and edit Markdown in your terminal, with real images, diagrams and math.

![A Markdown file rendered in the terminal, with a table, a diagram and a formula](./screenshots/terminal.png)

- **Rendered in place**: tables, task lists, footnotes, Mermaid diagrams, LaTeX math and images.
- **Vim-style editing**: only the block under the cursor turns into source.
- **More than Markdown**: source code with highlighting and folding, plus image files.
- **Browser preview** with live reload, **HTML and PDF export**, and **diffs** against any git revision.
- Six themes, a file explorer, and a `Space` menu that lists every action.

## Quick start

```sh
rivas notes.md           # view and edit a file
rivas .                  # browse a folder
rivas serve              # preview in the browser
rivas export notes.md    # write notes.html
```

| Key | Action |
|---|---|
| `Space` | Menu of all actions |
| `i` / `Esc` | Start / stop typing |
| `\` | File explorer |
| `Ctrl+P` | Find a file |
| `Space /` | Search in all files |
| `Space s r` | Replace in all files |
| `Ctrl+T` | Next theme |
| `:w` / `:q` | Save / quit |
| `F1` | All keys |

**[Read the full guide →](./USAGE.md)**

## In the terminal

| Press `Space` for every action | Fold and navigate code |
|---|---|
| ![The Space menu below a document](./screenshots/menu.png) | ![A Rust file with a folded function](./screenshots/code.png) |

![A side by side diff of two versions of a file](./screenshots/diff.png)

## In the browser

`rivas serve` opens the same files in your browser and reloads when you save.

| Read | Edit with live preview |
|---|---|
| ![The browser preview](./screenshots/browser.png) | ![The browser editor beside its preview](./screenshots/browser-editor.png) |

## Install

Images need a terminal with Kitty graphics: Kitty, WezTerm, Ghostty or Rex.
Other terminals show text instead.

<details>
<summary>Windows, macOS and Linux downloads</summary>

### Windows

1. Download `rivas-x86_64-pc-windows-msvc.zip` from the assets of the [latest release](https://github.com/samkaveh/rivas/releases/latest).
2. Extract the `.exe` file to a folder of your choice.
3. (Optional) Add the folder to your **System PATH** to run `rivas` from any terminal.

Note: Only works with nightly WezTerm on windows (since other versions do not have full kitty support).

### macOS

**Via Binary:**

1. Download from the assets of the [latest release](https://github.com/samkaveh/rivas/releases/latest):
   `rivas-aarch64-apple-darwin.tar.gz` for Apple Silicon (M1 and later) or
   `rivas-x86_64-apple-darwin.tar.gz` for Intel Macs.
2. Extract it: `tar -xzf rivas-*-apple-darwin.tar.gz`.
3. Move it to your bin folder: `sudo mv rivas /usr/local/bin/`.
4. **Note:** If macOS blocks the app, go to *System Settings > Privacy & Security* and click "Allow Anyway."

### Linux

```bash
# Download the binary
curl -LO https://github.com/samkaveh/rivas/releases/latest/download/rivas-x86_64-unknown-linux-gnu.tar.gz

# Extract and install
tar -xzf rivas-x86_64-unknown-linux-gnu.tar.gz
sudo install -m 755 rivas /usr/local/bin/rivas
```

</details>

Or build it from a checkout with `cargo install --path .`. Run the tests with `cargo test`.
