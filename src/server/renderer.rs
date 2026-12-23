use pulldown_cmark::{CowStr, Event, Options, Parser, Tag};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TreeNode {
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub children: Vec<TreeNode>,
}

/// Builds a tree of directories and files under `dir`, relative to `root`.
pub fn build_tree(dir: &Path, root: &Path) -> Option<TreeNode> {
    let rel = dir.strip_prefix(root).unwrap_or(dir);
    let rel_str = rel.to_string_lossy().to_string();
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| dir.display().to_string());

    if dir.is_dir() {
        let mut children = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut list: Vec<(bool, String, PathBuf)> = entries
                .filter_map(|e| e.ok())
                .filter_map(|e| {
                    let fname = e.file_name().to_string_lossy().to_string();
                    if fname.starts_with('.') || is_ignored_name(&fname) {
                        return None;
                    }
                    let ft = e.file_type().ok()?;
                    let is_dir = ft.is_dir() || (ft.is_symlink() && e.path().is_dir());
                    Some((is_dir, fname, e.path()))
                })
                .collect();

            // Directories first, then alphabetically
            list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));

            for (is_dir, _fname, path) in list {
                if is_dir {
                    if let Some(child_node) = build_tree(&path, root) {
                        children.push(child_node);
                    }
                } else {
                    let child_rel = path.strip_prefix(root).unwrap_or(&path);
                    children.push(TreeNode {
                        name: path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                        rel_path: child_rel.to_string_lossy().to_string(),
                        is_dir: false,
                        children: Vec::new(),
                    });
                }
            }
        }
        Some(TreeNode {
            name,
            rel_path: rel_str,
            is_dir: true,
            children,
        })
    } else {
        Some(TreeNode {
            name,
            rel_path: rel_str,
            is_dir: false,
            children: Vec::new(),
        })
    }
}

fn is_ignored_name(name: &str) -> bool {
    matches!(
        name,
        "target"
            | "node_modules"
            | ".git"
            | "dist"
            | "build"
            | "__pycache__"
            | ".DS_Store"
            | "venv"
            | ".venv"
    )
}

/// Whether a file name is a Markdown document the viewer renders.
pub fn is_markdown_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown") || lower.ends_with(".mdx")
}

/// Recursively renders the tree into HTML for the sidebar.
pub fn render_sidebar_html(node: &TreeNode, current_active: &str, is_root: bool) -> String {
    let mut html = String::new();
    if is_root {
        for child in &node.children {
            html.push_str(&render_sidebar_html(child, current_active, false));
        }
        return html;
    }

    use crate::server::html::icon;
    if node.is_dir {
        let is_open = !current_active.is_empty()
            && (current_active == node.rel_path || current_active.starts_with(&format!("{}/", node.rel_path)));
        let open_attr = if is_open { " open" } else { "" };
        html.push_str(&format!(
            r#"<details class="tree-folder"{open_attr}>
<summary class="tree-row tree-folder-title">{}{}<span class="name">{}</span></summary>
<div class="tree-children">
"#,
            icon("chevron"),
            icon("folder"),
            escape_html(&node.name)
        ));
        for child in &node.children {
            html.push_str(&render_sidebar_html(child, current_active, false));
        }
        html.push_str("</div></details>\n");
    } else {
        use crate::filetype::FileKind;
        let kind = crate::filetype::kind_of(Path::new(&node.name));
        let viewable = kind != FileKind::Binary;
        let is_active = node.rel_path == current_active;
        let mut cls = String::from("tree-row tree-file");
        if is_active {
            cls.push_str(" active");
        }
        if kind == FileKind::Binary {
            cls.push_str(" muted");
        }
        let link = if viewable {
            format!("/view/{}", url_encode_path(&node.rel_path))
        } else {
            format!("/raw/{}", url_encode_path(&node.rel_path))
        };
        let target = if viewable { "" } else { r#" target="_blank" rel="noopener""# };
        html.push_str(&format!(
            r#"<a href="{link}" class="{cls}" data-path="{}" title="{}"{target}>{}<span class="name">{}</span></a>
"#,
            escape_html(&node.rel_path),
            escape_html(&node.rel_path),
            file_icon(kind),
            escape_html(&node.name)
        ));
    }
    html
}

/// Sidebar/dashboard icon for a kind of file.
pub fn file_icon(kind: crate::filetype::FileKind) -> &'static str {
    use crate::filetype::FileKind;
    use crate::server::html::icon;
    match kind {
        FileKind::Markdown => icon("file"),
        FileKind::Text => icon("code"),
        FileKind::Image => icon("image"),
        FileKind::Binary => icon("binary"),
    }
}

/// Renders a source or plain-text file as a highlightable code view.
pub fn render_code_to_html(text: &str, rel_path: &str) -> String {
    let lang = crate::filetype::hljs_language(Path::new(rel_path));
    let lines = text.lines().count().max(1);
    format!(
        r#"<div class="file-view" data-lines="{lines}"><pre><code class="language-{}">{}</code></pre></div>"#,
        escape_html(&lang),
        escape_html(text)
    )
}

/// Renders markdown source into HTML with pulldown-cmark, rewriting relative image
/// URLs to `/raw/...` and relative `.md` links to `/view/...`, and handling math tags.
pub fn render_markdown_to_html(markdown: &str, current_file_rel: &str) -> String {
    render_markdown_at_line(markdown, current_file_rel, None)
}

/// [`render_markdown_to_html`] with an empty `#line-target` element where the
/// 0-based source `line` ended up, so the page can scroll there. Its
/// `data-line` is the line it actually marks: a code block is marked as a
/// whole, at its first line.
pub fn render_markdown_at_line(markdown: &str, current_file_rel: &str, line: Option<usize>) -> String {
    let cur_parent = Path::new(current_file_rel)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    render_markdown_with(
        markdown,
        line,
        |url| rewrite_image_url(url, cur_parent),
        |url| rewrite_link_url(url, cur_parent),
    )
}

/// The place in `events` where a marker for the 0-based source `line` can go
/// without breaking the HTML around it, and the line that place is on.
fn line_target(markdown: &str, events: &[(Event, std::ops::Range<usize>)], line: usize) -> Option<(usize, usize)> {
    use pulldown_cmark::TagEnd;
    // The first piece of the line, so that all of its text follows the marker.
    let mut best: Option<(usize, usize)> = None;
    let (mut row, mut counted) = (0, 0);
    // Text in code blocks and in image descriptions cannot hold elements.
    let mut verbatim = 0usize;
    for (i, (event, range)) in events.iter().enumerate() {
        let fits = match event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::Image { .. }) => {
                verbatim += 1;
                verbatim == 1
            }
            Event::End(TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::Image) => {
                verbatim = verbatim.saturating_sub(1);
                false
            }
            Event::Text(_) | Event::Code(_) | Event::InlineMath(_) | Event::DisplayMath(_) | Event::Rule => verbatim == 0,
            _ => false,
        };
        if range.start > counted {
            row += markdown[counted..range.start].matches('\n').count();
            counted = range.start;
        }
        if row > line {
            break;
        }
        if fits && best.is_none_or(|(_, at)| row > at) {
            best = Some((i, row));
        }
    }
    best
}

/// Renders markdown to HTML, passing every image and link destination through
/// the given rewriters (the server points them at its routes; an export
/// inlines images instead).
pub fn render_markdown_with(
    markdown: &str,
    line: Option<usize>,
    image_url: impl Fn(&str) -> String,
    link_url: impl Fn(&str) -> String,
) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_HEADING_ATTRIBUTES
        | Options::ENABLE_GFM;

    let parser = Parser::new_ext(markdown, options);
    let events: Vec<_> = parser.into_offset_iter().collect();
    let target = line.and_then(|line| line_target(markdown, &events, line));

    let mut transformed_events = Vec::new();

    for (i, (event, _)) in events.into_iter().enumerate() {
        if let Some((_, line)) = target.filter(|(at, _)| *at == i) {
            let marker = format!(r#"<span id="line-target" data-line="{line}"></span>"#);
            transformed_events.push(Event::InlineHtml(marker.into()));
        }
        match event {
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let rewritten = image_url(&dest_url);
                transformed_events.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url: CowStr::Boxed(rewritten.into_boxed_str()),
                    title,
                    id,
                }));
            }
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let rewritten = link_url(&dest_url);
                transformed_events.push(Event::Start(Tag::Link {
                    link_type,
                    dest_url: CowStr::Boxed(rewritten.into_boxed_str()),
                    title,
                    id,
                }));
            }
            Event::InlineMath(m) => {
                let html = format!(r#"<span class="math math-inline">\({}\)</span>"#, escape_html(&m));
                transformed_events.push(Event::Html(CowStr::Boxed(html.into_boxed_str())));
            }
            Event::DisplayMath(m) => {
                let html = format!(r#"<div class="math math-display">\[{}\]</div>"#, escape_html(&m));
                transformed_events.push(Event::Html(CowStr::Boxed(html.into_boxed_str())));
            }
            other => transformed_events.push(other),
        }
    }

    let mut html_output = String::new();
    pulldown_cmark::html::push_html(&mut html_output, transformed_events.into_iter());
    html_output
}

fn rewrite_image_url(url: &str, cur_parent: &Path) -> String {
    if url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("data:")
        || url.starts_with('/')
    {
        return url.to_string();
    }
    let resolved = normalize_path(&cur_parent.join(url));
    format!("/raw/{}", url_encode_path(&resolved.to_string_lossy()))
}

fn rewrite_link_url(url: &str, cur_parent: &Path) -> String {
    if url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("data:")
        || url.starts_with('#')
        || url.starts_with('/')
    {
        return url.to_string();
    }

    // Split anchor if any (e.g. "other.md#section")
    let (path_part, anchor_part) = match url.split_once('#') {
        Some((p, a)) => (p, Some(a)),
        None => (url, None),
    };

    if path_part.ends_with(".md") || path_part.ends_with(".markdown") {
        let resolved = normalize_path(&cur_parent.join(path_part));
        let base = format!("/view/{}", url_encode_path(&resolved.to_string_lossy()));
        if let Some(anchor) = anchor_part {
            format!("{base}#{anchor}")
        } else {
            base
        }
    } else {
        url.to_string()
    }
}

/// Normalizes relative paths by resolving `.` and `..` without touching filesystem.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(c) => out.push(c),
            Component::RootDir => out.push("/"),
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    out
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn url_encode_path(path: &str) -> String {
    let mut out = String::new();
    for seg in path.split('/') {
        if !out.is_empty() {
            out.push('/');
        }
        for byte in seg.bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(byte as char);
                }
                _ => {
                    out.push_str(&format!("%{:02X}", byte));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_markdown_basic() {
        let md = "# Hello World\n\nThis is **bold** and *italic*.";
        let html = render_markdown_to_html(md, "README.md");
        assert!(html.contains("<h1>Hello World</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<em>italic</em>"));
    }

    #[test]
    fn marks_the_place_of_a_source_line() {
        let md = "# Title\n\none\ntwo ![a\nb](x.png)\n\n| h |\n|---|\n| cell |\n\n```rs\nlet a;\nlet b;\n```\n\n- item **b** `c`\n";
        let at = |line| render_markdown_at_line(md, "a.md", Some(line));
        let mark = |line| format!(r#"<span id="line-target" data-line="{line}"></span>"#);
        for (line, expected) in [
            (0, format!("<h1>{}Title", mark(0))),
            (3, format!("one\n{}two <img", mark(3))),
            (4, format!("one\n{}two <img", mark(3))),
            (8, format!("<td>{}cell", mark(8))),
            (12, format!("{}\n<pre>", mark(10))),
            (15, format!("<li>{}item", mark(15))),
            (99, format!("<li>{}item", mark(15))),
        ] {
            assert!(at(line).contains(&expected), "line {line}: {}", at(line));
            // Apart from the marker (on its own line before a block) nothing changes.
            let marked = expected.split('"').nth(3).unwrap().parse().unwrap();
            let unmarked = at(line).replace(&mark(marked), "").replace("\n\n<pre>", "\n<pre>");
            assert_eq!(unmarked, render_markdown_to_html(md, "a.md"));
        }
        assert!(!render_markdown_at_line("", "a.md", Some(0)).contains("line-target"));
    }

    #[test]
    fn test_rewrite_relative_image() {
        let md = "![Diagram](./images/diag.png)";
        let html = render_markdown_to_html(md, "docs/guide.md");
        assert!(html.contains(r#"src="/raw/docs/images/diag.png""#));
    }

    #[test]
    fn test_rewrite_markdown_link() {
        let md = "[Next Chapter](./chapter2.md#summary)";
        let html = render_markdown_to_html(md, "docs/chapter1.md");
        assert!(html.contains(r#"href="/view/docs/chapter2.md#summary""#));
    }

    #[test]
    fn test_external_link_not_rewritten() {
        let md = "[Google](https://google.com)";
        let html = render_markdown_to_html(md, "notes.md");
        assert!(html.contains(r#"href="https://google.com""#));
    }

    #[test]
    fn test_math_rendering() {
        let md = "Inline math: $E=mc^2$\n\nDisplay math:\n\n$$x = \\frac{1}{2}$$";
        let html = render_markdown_to_html(md, "math.md");
        assert!(html.contains(r#"class="math math-inline""#));
        assert!(html.contains(r#"class="math math-display""#));
    }

    #[test]
    fn test_mermaid_code_block() {
        let md = "```mermaid\ngraph TD;\nA-->B;\n```";
        let html = render_markdown_to_html(md, "diag.md");
        assert!(html.contains("language-mermaid"));
    }

    #[test]
    fn test_normalize_path() {
        assert_eq!(
            normalize_path(Path::new("docs/../images/logo.png")),
            PathBuf::from("images/logo.png")
        );
        assert_eq!(
            normalize_path(Path::new("./foo/./bar/baz.md")),
            PathBuf::from("foo/bar/baz.md")
        );
    }
}

