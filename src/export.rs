//! Export a Markdown file as a rendered, self-contained document.
//!
//! * **HTML**: one file with the stylesheet inlined and local images embedded
//!   as data URIs, so it can be emailed, attached or opened anywhere. Math
//!   (KaTeX), diagrams (Mermaid) and code highlighting (highlight.js) render
//!   when the file is opened, from the same CDN builds the browser preview
//!   uses.
//! * **PDF**: that HTML printed by a headless Chromium-family browser
//!   (Chrome, Chromium, Edge or Brave) — the only engine around that renders
//!   KaTeX and Mermaid faithfully. `RIVAS_BROWSER` overrides the search.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use base64::Engine;

use crate::server::html::PAGE_CSS;
use crate::server::renderer::{escape_html, render_markdown_with};

/// Output format of an export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Html,
    Pdf,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Html => "html",
            Format::Pdf => "pdf",
        }
    }

    /// The format implied by an output file name, if any.
    pub fn from_path(path: &Path) -> Option<Format> {
        match path.extension()?.to_string_lossy().to_lowercase().as_str() {
            "html" | "htm" => Some(Format::Html),
            "pdf" => Some(Format::Pdf),
            _ => None,
        }
    }
}

/// Images larger than this stay linked instead of being embedded.
const MAX_INLINE_IMAGE: u64 = 20 * 1024 * 1024;

/// Title for the exported document: its first heading, else the file name.
fn document_title(markdown: &str, path: &Path) -> String {
    markdown
        .lines()
        .find_map(|l| l.trim_start().strip_prefix("# ").map(|t| t.trim().to_string()))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "Document".to_string())
        })
}

fn is_external(url: &str) -> bool {
    url.starts_with("http://")
        || url.starts_with("https://")
        || url.starts_with("data:")
        || url.starts_with("mailto:")
        || url.starts_with('#')
        || url.starts_with("//")
}

/// Embeds a local image (resolved against `dir`) as a data URI; leaves
/// remote, missing or oversized images untouched.
fn inline_image(url: &str, dir: &Path) -> String {
    if is_external(url) {
        return url.to_string();
    }
    let path = dir.join(url.split(['?', '#']).next().unwrap_or(url));
    let Ok(meta) = fs::metadata(&path) else {
        return url.to_string();
    };
    if !meta.is_file() || meta.len() > MAX_INLINE_IMAGE {
        return url.to_string();
    }
    match fs::read(&path) {
        Ok(bytes) => format!(
            "data:{};base64,{}",
            crate::filetype::mime_type(&path).split(';').next().unwrap_or("application/octet-stream"),
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
        Err(_) => url.to_string(),
    }
}

/// Embeds images written as raw HTML (`<img src="local.png">`), which the
/// Markdown pass above doesn't see.
fn inline_html_images(html: &str, dir: &Path) -> String {
    static IMG_SRC: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(<img\b[^>]*?\bsrc\s*=\s*)(["'])([^"']*)(["'])"#).expect("valid regex")
    });
    IMG_SRC
        .replace_all(html, |c: &regex::Captures| {
            let url = html_unescape(&c[3]);
            format!("{}{}{}{}", &c[1], &c[2], inline_image(&url, dir), &c[4])
        })
        .into_owned()
}

fn html_unescape(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// Points links to sibling Markdown files at their exported counterparts
/// (`other.md#x` → `other.html#x`), so a folder exported file by file keeps
/// working; everything else is kept as written.
fn export_link(url: &str, format: Format) -> String {
    if is_external(url) || url.starts_with('/') {
        return url.to_string();
    }
    let (path, anchor) = match url.split_once('#') {
        Some((p, a)) => (p, Some(a)),
        None => (url, None),
    };
    if !crate::filetype::is_markdown(Path::new(path)) {
        return url.to_string();
    }
    let stem = path.rsplit_once('.').map_or(path, |(s, _)| s);
    let mut out = format!("{stem}.{}", format.extension());
    if let Some(a) = anchor {
        out.push('#');
        out.push_str(a);
    }
    out
}

/// How an exported page presents itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Presentation {
    /// A page to read on screen: follows the reader's light/dark setting.
    #[default]
    Screen,
    /// Bound for paper or PDF: always light.
    Paper,
    /// Paper, and the page opens the print dialog once it has rendered.
    PrintDialog,
}

/// Renders `markdown` (whose images resolve against `dir`) into a complete,
/// standalone HTML document.
pub fn render_standalone(markdown: &str, source: &Path, dir: &Path, link_format: Format, presentation: Presentation) -> String {
    let body = render_markdown_with(
        markdown,
        None,
        |url| inline_image(url, dir),
        |url| export_link(url, link_format),
    );
    let body = inline_html_images(&body, dir);
    let title = escape_html(&document_title(markdown, source));
    let follow_system = if presentation == Presentation::Screen { "true" } else { "false" };
    let print_flag = if presentation == Presentation::PrintDialog { "true" } else { "false" };
    format!(
        r##"<!DOCTYPE html>
<html lang="en" data-theme="light">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="rivas">
<title>{title}</title>
<script>
  // Follow the reader's light/dark preference on screen; paper is always light.
  if ({follow_system} && matchMedia('(prefers-color-scheme: dark)').matches) document.documentElement.dataset.theme = 'dark';
  addEventListener('beforeprint', () => {{ document.documentElement.dataset.theme = 'light'; }});
</script>
<link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/katex@0.16.11/dist/katex.min.css">
<script defer src="https://cdn.jsdelivr.net/npm/katex@0.16.11/dist/katex.min.js"></script>
<script defer src="https://cdn.jsdelivr.net/npm/katex@0.16.11/dist/contrib/auto-render.min.js"></script>
<script defer src="https://cdn.jsdelivr.net/npm/mermaid@10.9.1/dist/mermaid.min.js"></script>
<script defer src="https://cdn.jsdelivr.net/gh/highlightjs/cdn-release@11.9.0/build/highlight.min.js"></script>
<style>{PAGE_CSS}</style>
<style>{EXPORT_CSS}</style>
</head>
<body>
<main class="export">
<article class="markdown-body" id="markdown-body">
{body}
</article>
</main>
<script>{EXPORT_JS}</script>
<script>window.addEventListener('load', () => rivasExport.render({print_flag}));</script>
</body>
</html>
"##
    )
}

/// Overrides that turn the app stylesheet into a plain document page, plus
/// print rules for paper.
const EXPORT_CSS: &str = r#"
html, body { height: auto; }
body { display: block; overflow: visible; }
.export { max-width: var(--content-w); margin: 0 auto; padding: 56px 28px 96px; }
.markdown-body pre { padding: 14px 16px; border-radius: var(--radius); background: var(--bg-elev); border: 1px solid var(--border); overflow-x: auto; font: 13.5px/1.65 var(--font-mono); }
.markdown-body .alert-title svg { display: none; }
@page { margin: 18mm 16mm; }
@media print {
  body { font-size: 11pt; background: #fff; }
  .export { max-width: none; padding: 0; }
  .markdown-body pre, .markdown-body .codeblock { white-space: pre-wrap; word-break: break-word; overflow: visible; }
  .markdown-body pre, .markdown-body blockquote, .markdown-body table, .markdown-body img,
  .markdown-body .mermaid, .markdown-body .math-display { break-inside: avoid; }
  .markdown-body :is(h1, h2, h3, h4) { break-after: avoid; }
  .markdown-body a { color: inherit; }
  .markdown-body tbody tr:hover { background: none; }
}
"#;

/// The rendering passes of the preview page that make sense in a static
/// document: math, diagrams, highlighting and alert titles.
const EXPORT_JS: &str = r#"
window.rivasExport = {
  async render(print) {
    const root = document.getElementById('markdown-body');
    const ALERTS = { note: 'Note', tip: 'Tip', important: 'Important', warning: 'Warning', caution: 'Caution' };
    root.querySelectorAll('blockquote[class*="markdown-alert-"]').forEach((q) => {
      const kind = (q.className.match(/markdown-alert-(\w+)/) || [])[1];
      const p = document.createElement('p');
      p.className = 'alert-title';
      p.textContent = ALERTS[kind] || kind;
      q.prepend(p);
    });
    if (window.renderMathInElement) {
      try {
        renderMathInElement(root, {
          delimiters: [
            { left: '$$', right: '$$', display: true },
            { left: '\\[', right: '\\]', display: true },
            { left: '$', right: '$', display: false },
            { left: '\\(', right: '\\)', display: false },
          ],
          throwOnError: false,
        });
      } catch (e) { console.error(e); }
    }
    const diagrams = Array.from(root.querySelectorAll('pre > code.language-mermaid'));
    if (diagrams.length && window.mermaid) {
      const dark = document.documentElement.dataset.theme === 'dark';
      // SVG text labels: HTML labels (foreignObject) vanish when printed.
      mermaid.initialize({ startOnLoad: false, theme: dark ? 'dark' : 'default', securityLevel: 'strict', flowchart: { htmlLabels: false } });
      const nodes = diagrams.map((code) => {
        const div = document.createElement('div');
        div.className = 'mermaid';
        div.textContent = code.textContent;
        code.parentElement.replaceWith(div);
        return div;
      });
      try { await mermaid.run({ nodes }); } catch (e) { console.error(e); }
    }
    if (window.hljs) {
      root.querySelectorAll('pre > code').forEach((code) => {
        const lang = (code.className.match(/language-([\w+#-]+)/) || [])[1];
        try { if (lang && hljs.getLanguage(lang)) hljs.highlightElement(code); } catch { /* plain */ }
      });
    }
    document.body.dataset.rendered = 'true';
    if (print) setTimeout(() => window.print(), 50);
  },
};
"#;

/// Reads `source` and writes it to `output` in `format`. Returns the path written.
pub fn export_file(source: &Path, format: Format, output: Option<&Path>) -> Result<PathBuf> {
    if !crate::filetype::is_markdown(source) {
        bail!("only Markdown files can be exported ({} is not one)", source.display());
    }
    let markdown = fs::read_to_string(source)
        .with_context(|| format!("reading {}", source.display()))?;
    let output = output
        .map(Path::to_path_buf)
        .unwrap_or_else(|| source.with_extension(format.extension()));
    let dir = source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let presentation = match format {
        Format::Html => Presentation::Screen,
        Format::Pdf => Presentation::Paper,
    };
    let html = render_standalone(&markdown, source, dir, format, presentation);
    match format {
        Format::Html => {
            fs::write(&output, html).with_context(|| format!("writing {}", output.display()))?;
        }
        Format::Pdf => html_to_pdf(&html, &output)?,
    }
    Ok(output)
}

/// Candidate Chromium-family browser executables, most likely first.
fn browser_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(custom) = std::env::var_os("RIVAS_BROWSER") {
        out.push(PathBuf::from(custom));
    }
    #[cfg(target_os = "macos")]
    for app in [
        "Google Chrome",
        "Chromium",
        "Microsoft Edge",
        "Brave Browser",
        "Google Chrome Canary",
    ] {
        out.push(PathBuf::from(format!("/Applications/{app}.app/Contents/MacOS/{app}")));
        if let Some(home) = std::env::var_os("HOME") {
            out.push(PathBuf::from(home).join(format!("Applications/{app}.app/Contents/MacOS/{app}")));
        }
    }
    #[cfg(target_os = "windows")]
    for base in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
        if let Some(dir) = std::env::var_os(base) {
            let dir = PathBuf::from(dir);
            out.push(dir.join(r"Google\Chrome\Application\chrome.exe"));
            out.push(dir.join(r"Microsoft\Edge\Application\msedge.exe"));
            out.push(dir.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
            out.push(dir.join(r"Chromium\Application\chrome.exe"));
        }
    }
    let names = [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "microsoft-edge",
        "microsoft-edge-stable",
        "brave-browser",
        "chrome",
    ];
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for name in names {
                out.push(dir.join(name));
                #[cfg(target_os = "windows")]
                out.push(dir.join(format!("{name}.exe")));
            }
        }
    }
    out
}

/// The first installed Chromium-family browser, if any.
pub fn find_browser() -> Option<PathBuf> {
    browser_candidates().into_iter().find(|p| p.is_file())
}

/// Prints `html` to `output` with a headless browser.
pub fn html_to_pdf(html: &str, output: &Path) -> Result<()> {
    let browser = find_browser().context(
        "PDF export needs Chrome, Chromium, Edge or Brave installed (or RIVAS_BROWSER set to one). \
         Export HTML instead and print it from any browser.",
    )?;
    let work = std::env::temp_dir().join(format!("rivas-export-{}-{}", std::process::id(), unique()));
    fs::create_dir_all(&work)?;
    let page = work.join("document.html");
    fs::write(&page, html)?;
    let pdf = work.join("document.pdf");

    let status = Command::new(&browser)
        .arg("--headless")
        .arg("--disable-gpu")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg(format!("--user-data-dir={}", work.join("profile").display()))
        .arg("--no-pdf-header-footer")
        .arg("--print-to-pdf-no-header")
        // Lets KaTeX, Mermaid and highlight.js load and run before printing.
        .arg("--virtual-time-budget=15000")
        .arg(format!("--print-to-pdf={}", pdf.display()))
        .arg(file_url(&page))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .with_context(|| format!("running {}", browser.display()))?;

    let result = if status.success() && pdf.is_file() {
        fs::copy(&pdf, output)
            .map(|_| ())
            .with_context(|| format!("writing {}", output.display()))
    } else {
        Err(anyhow::anyhow!("{} could not print the document ({status})", browser.display()))
    };
    let _ = fs::remove_dir_all(&work);
    result
}

fn unique() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

fn file_url(path: &Path) -> String {
    let abs = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("//?/").unwrap_or(&s).to_string();
    let encoded = crate::server::renderer::url_encode_path(&s);
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        // Windows drive path: keep the colon after the drive letter.
        format!("file:///{}", encoded.replacen("%3A", ":", 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_prefers_first_heading() {
        assert_eq!(document_title("intro\n# Hello *world*\n## x", Path::new("a.md")), "Hello *world*");
        assert_eq!(document_title("no heading", Path::new("dir/notes.md")), "notes");
    }

    #[test]
    fn links_to_markdown_follow_the_export() {
        assert_eq!(export_link("other.md#part", Format::Html), "other.html#part");
        assert_eq!(export_link("docs/a.markdown", Format::Pdf), "docs/a.pdf");
        assert_eq!(export_link("https://x.dev/a.md", Format::Html), "https://x.dev/a.md");
        assert_eq!(export_link("src/main.rs", Format::Html), "src/main.rs");
        assert_eq!(export_link("#top", Format::Html), "#top");
    }

    #[test]
    fn standalone_html_embeds_local_images() {
        let dir = std::env::temp_dir().join(format!("rivas_export_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("dot.png"), b"\x89PNG fake").unwrap();
        let md = "# Report\n\n![dot](dot.png) ![remote](https://x.dev/a.png)\n\n$x^2$\n\n<img src=\"dot.png\" alt=\"raw\">\n";
        let html = render_standalone(md, &dir.join("r.md"), &dir, Format::Html, Presentation::Screen);
        assert!(html.contains("<title>Report</title>"));
        assert_eq!(html.matches(r#"src="data:image/png;base64,"#).count(), 2, "markdown and raw HTML images");
        assert!(html.contains(r#"src="https://x.dev/a.png""#));
        assert!(html.contains("math-inline"));
        assert!(!html.contains("/raw/"), "export must not point at server routes");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_non_markdown() {
        assert!(export_file(Path::new("src/main.rs"), Format::Html, None).is_err());
    }

    #[test]
    fn format_from_output_name() {
        assert_eq!(Format::from_path(Path::new("out.PDF")), Some(Format::Pdf));
        assert_eq!(Format::from_path(Path::new("out.htm")), Some(Format::Html));
        assert_eq!(Format::from_path(Path::new("out")), None);
    }
}
