//! Browser views of [`crate::diff`]: a file compared between any two sides
//! (`/diff/<file>?a=…&b=…`), and the list of files git reports as changed
//! (`/changes`).

use std::path::{Path, PathBuf};

use crate::diff::{self, Choice, Comparison, DiffLine, LineKind, Side};
use crate::server::html::icon;
use crate::server::renderer::{escape_html, url_encode_path};

/// Query value of `key`, URL-decoded.
fn param(query: &str, key: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| super::url_decode(v))
        .filter(|v| !v.is_empty())
}

/// Encodes a query value.
pub fn encode_query(v: &str) -> String {
    let mut out = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// URL of the diff page for `rel` between two sides.
pub fn diff_url(rel: &str, a: &str, b: &str) -> String {
    format!(
        "/diff/{}?a={}&b={}",
        url_encode_path(rel),
        encode_query(a),
        encode_query(b)
    )
}

/// A side from the URL. `file:` paths are relative to the workspace root and
/// must stay inside it; revision paths must not climb out of the file's
/// folder; nothing may look like a git option.
fn side_from_url(spec: &str, root: &Path) -> Option<Side> {
    if spec.starts_with("__") {
        return None;
    }
    match Side::parse(spec)? {
        Side::Buffer => None,
        Side::File(p) => {
            let rel = p.to_string_lossy().to_string();
            let side = Side::File(p);
            side.is_safe().then_some(())?;
            super::safe_join(root, &rel).map(Side::File)
        }
        side => side.is_safe().then_some(side),
    }
}

/// How a side is spelled in a URL: `file:` paths relative to the root.
fn side_to_url(side: &Side, root: &Path) -> String {
    match side {
        Side::File(p) => {
            let rel = p.strip_prefix(root).unwrap_or(p);
            format!("file:{}", rel.to_string_lossy().replace('\\', "/"))
        }
        other => other.spec(),
    }
}

/// Label for a side as shown in the page (workspace-relative for files).
fn side_label(side: &Side, root: &Path) -> String {
    match side {
        Side::File(p) => p.strip_prefix(root).unwrap_or(p).display().to_string(),
        other => other.label(),
    }
}

/// The rendered comparison: page body, unified patch (for the Source view
/// and copying), and the page title.
pub struct DiffPage {
    pub content_html: String,
    pub patch: String,
    pub title: String,
}

/// Renders `/diff/<rel>` for `file_path`.
pub fn render(root: &Path, file_path: &Path, rel: &str, query: &str) -> DiffPage {
    let (def_a, def_b) = diff::default_sides(file_path, false);
    let a = param(query, "a")
        .and_then(|s| side_from_url(&s, root))
        .unwrap_or(def_a);
    let b = param(query, "b")
        .and_then(|s| side_from_url(&s, root))
        .unwrap_or(def_b);
    let split = param(query, "view").is_some_and(|v| v == "split");
    let ctx_param = param(query, "ctx");
    let context = match ctx_param.as_deref() {
        Some("all") => None,
        Some(n) => Some(n.parse::<usize>().unwrap_or(3).min(10_000)),
        None => Some(3),
    };
    let ctx_value = ctx_param.unwrap_or_else(|| "3".into());

    let cmp = diff::compare(file_path, None, &a, &b, context);
    let name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| rel.to_string());

    // Choices: `file:` specs from `diff::choices` are relative to the file's
    // folder; the page spells them from the workspace root.
    let rel_dir = Path::new(rel)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let choices: Vec<Choice> = diff::choices(file_path, false)
        .into_iter()
        .map(|mut c| {
            if let Some(f) = c.spec.strip_prefix("file:") {
                c.spec = if rel_dir.is_empty() {
                    format!("file:{f}")
                } else {
                    format!("file:{rel_dir}/{f}")
                };
            }
            c
        })
        .collect();
    let a_url = side_to_url(&a, root);
    let b_url = side_to_url(&b, root);
    let a_label = side_label(&a, root);
    let b_label = side_label(&b, root);

    let mut html = String::new();
    html.push_str(&format!(
        r#"<div class="diff-view" data-view="{view}">
<form class="diff-bar" id="diff-form" action="/diff/{action}" method="get">
  <label class="diff-pick"><span class="diff-tag old">From</span><select name="a" data-diff-side aria-label="Compare from">{opts_a}</select></label>
  <button type="button" class="btn icon-only" data-action="diff-swap" title="Swap sides (s)" aria-label="Swap sides">{swap}</button>
  <label class="diff-pick"><span class="diff-tag new">To</span><select name="b" data-diff-side aria-label="Compare to">{opts_b}</select></label>
  <span class="diff-bar-gap"></span>
  <div class="seg" role="radiogroup" aria-label="Layout">
    <label><input type="radio" name="view" value="unified"{uni}><span>Unified</span></label>
    <label><input type="radio" name="view" value="split"{spl}><span>Split</span></label>
  </div>
  <select name="ctx" class="diff-ctx" aria-label="Context lines">{ctx_opts}</select>
  <noscript><button class="btn outline">Compare</button></noscript>
</form>
"#,
        view = if split { "split" } else { "unified" },
        action = url_encode_path(rel),
        opts_a = options_html(&choices, &a_url, &a_label),
        opts_b = options_html(&choices, &b_url, &b_label),
        swap = icon("swap"),
        uni = if split { "" } else { " checked" },
        spl = if split { " checked" } else { "" },
        ctx_opts = [("3", "3 lines of context"), ("10", "10 lines"), ("30", "30 lines"), ("all", "Whole file")]
            .iter()
            .chain(
                // Keep a hand-typed value selectable.
                (!["3", "10", "30", "all"].contains(&ctx_value.as_str()))
                    .then_some(&(ctx_value.as_str(), "custom"))
                    .into_iter(),
            )
            .map(|(v, l)| {
                let label = if *l == "custom" { format!("{v} lines") } else { l.to_string() };
                format!(
                    r#"<option value="{}"{}>{}</option>"#,
                    escape_html(v),
                    if *v == ctx_value { " selected" } else { "" },
                    escape_html(&label)
                )
            })
            .collect::<String>(),
    ));

    let view_link = format!("/view/{}", url_encode_path(rel));
    html.push_str(&format!(
        r#"<div class="diff-summary"><span class="diff-files"><b>{}</b><span class="arrow">{}</span><b>{}</b></span><span class="diff-stat">{}</span><a href="{view_link}">Open file</a></div>
"#,
        escape_html(&a_label),
        "→",
        escape_html(&b_label),
        stat_html(&cmp),
    ));

    match (&cmp.diff, cmp.problem()) {
        (_, Some(problem)) => html.push_str(&format!(
            r#"<div class="diff-empty error">{}<p>{}</p></div>"#,
            icon("info"),
            escape_html(&problem)
        )),
        (Some(d), None) if d.is_empty() => html.push_str(&format!(
            r#"<div class="diff-empty">{}<p>{}</p></div>"#,
            icon("check"),
            escape_html(&match (&cmp.old, &cmp.new) {
                (Ok(diff::Content::Missing), Ok(diff::Content::Missing)) =>
                    format!("{name} doesn't exist on either side."),
                _ => format!("{a_label} and {b_label} are identical."),
            })
        )),
        (Some(d), None) => {
            html.push_str(&format!(
                r#"<div class="diff-file"><table class="diff-table {}"><colgroup>{}</colgroup>"#,
                if split { "split" } else { "unified" },
                if split {
                    r#"<col class="ln"><col class="code"><col class="ln"><col class="code">"#
                } else {
                    r#"<col class="ln"><col class="ln"><col class="code">"#
                }
            ));
            for h in &d.hunks {
                html.push_str(&format!(
                    r#"<tbody class="diff-hunk"><tr class="hunk-head"><td colspan="{}">{}</td></tr>"#,
                    if split { 4 } else { 3 },
                    escape_html(&h.header())
                ));
                if split {
                    for (l, r) in diff::split_rows(&h.lines) {
                        html.push_str("<tr>");
                        html.push_str(&split_cell(l.map(|i| &h.lines[i]), true));
                        html.push_str(&split_cell(r.map(|i| &h.lines[i]), false));
                        html.push_str("</tr>");
                    }
                } else {
                    for line in &h.lines {
                        let (cls, sign) = kind_class(line.kind);
                        html.push_str(&format!(
                            r#"<tr class="{cls}"><td class="ln">{}</td><td class="ln">{}</td><td class="code"><span class="sign">{sign}</span>{}</td></tr>"#,
                            line.old_no.map(|n| n.to_string()).unwrap_or_default(),
                            line.new_no.map(|n| n.to_string()).unwrap_or_default(),
                            segments_html(line),
                        ));
                    }
                }
                html.push_str("</tbody>");
            }
            html.push_str("</table></div>");
        }
        (None, None) => {}
    }
    html.push_str("</div>");

    DiffPage {
        content_html: html,
        patch: cmp.patch(&name),
        title: format!("{name} · {a_label} → {b_label}"),
    }
}

fn kind_class(kind: LineKind) -> (&'static str, &'static str) {
    match kind {
        LineKind::Context => ("ctx", " "),
        LineKind::Removed => ("del", "−"),
        LineKind::Added => ("add", "+"),
    }
}

fn segments_html(line: &DiffLine) -> String {
    // Emphasis only helps when part of the line changed.
    let partial = line.segments.iter().any(|(e, _)| *e) && line.segments.iter().any(|(e, _)| !*e);
    let mut out = String::new();
    for (emph, text) in &line.segments {
        if *emph && partial && line.kind != LineKind::Context {
            out.push_str(&format!("<mark>{}</mark>", escape_html(text)));
        } else {
            out.push_str(&escape_html(text));
        }
    }
    out
}

fn split_cell(line: Option<&DiffLine>, left: bool) -> String {
    match line {
        None => r#"<td class="ln empty"></td><td class="code empty"></td>"#.to_string(),
        Some(l) => {
            let (cls, _) = kind_class(l.kind);
            let no = if left { l.old_no } else { l.new_no };
            format!(
                r#"<td class="ln {cls}">{}</td><td class="code {cls}">{}</td>"#,
                no.map(|n| n.to_string()).unwrap_or_default(),
                segments_html(l)
            )
        }
    }
}

fn stat_html(cmp: &Comparison) -> String {
    match &cmp.diff {
        Some(d) if !d.is_empty() => {
            let n = d.hunks.len();
            format!(
                r#"<span class="add">+{}</span><span class="del">−{}</span><span>{n} {}</span>"#,
                d.added,
                d.removed,
                if n == 1 { "hunk" } else { "hunks" }
            )
        }
        _ => String::new(),
    }
}

/// `<option>`s for a side picker, grouped, with `current` selected (added
/// at the top when it isn't one of the listed choices).
fn options_html(choices: &[Choice], current: &str, current_label: &str) -> String {
    let mut out = String::new();
    if !choices.iter().any(|c| c.spec == current) {
        out.push_str(&format!(
            r#"<option value="{}" selected>{}</option>"#,
            escape_html(current),
            escape_html(current_label)
        ));
    }
    let mut group: Option<&str> = None;
    for c in choices {
        if group != Some(c.group) {
            if group.is_some() {
                out.push_str("</optgroup>");
            }
            out.push_str(&format!(r#"<optgroup label="{}">"#, escape_html(c.group)));
            group = Some(c.group);
        }
        let text = if c.detail.is_empty() {
            c.label.clone()
        } else {
            format!("{} — {}", c.label, truncate(&c.detail, 60))
        };
        out.push_str(&format!(
            r#"<option value="{}"{}>{}</option>"#,
            escape_html(&c.spec),
            if c.spec == current { " selected" } else { "" },
            escape_html(&text)
        ));
    }
    if group.is_some() {
        out.push_str("</optgroup>");
    }
    out.push_str(r#"<optgroup label="Other"><option value="__file">Another file…</option><option value="__rev">Revision…</option></optgroup>"#);
    out
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    }
}

/// Renders `/changes`: every file git reports as changed under the
/// workspace, with links to its staged and unstaged differences.
pub fn render_changes(root: &Path) -> String {
    let list = match diff::changes(root) {
        Ok(list) => list,
        Err(e) => {
            return format!(
                r#"<div class="dir-head"><h1>Changes</h1><p>{}</p></div>"#,
                escape_html(&e)
            );
        }
    };
    let mut html = String::from(
        r#"<div class="dir-head"><h1>Changes</h1><p>Files git reports as changed. Pick a comparison to see its diff.</p></div>"#,
    );
    if list.is_empty() {
        html.push_str(&format!(
            r#"<div class="diff-empty">{}<p>Working tree clean — nothing to compare.</p></div>"#,
            icon("check")
        ));
        return html;
    }
    let status_name = |c: char| match c {
        'M' => "modified",
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        'T' => "type changed",
        'U' => "conflict",
        '?' => "untracked",
        _ => "",
    };
    let section = |title: &str, hint: &str, rows: Vec<(String, char, String)>| -> String {
        if rows.is_empty() {
            return String::new();
        }
        let mut s = format!(
            r#"<section class="changes-group"><h2>{} <span class="count">{}</span></h2><p class="hint">{}</p><ul class="changes-list">"#,
            escape_html(title),
            rows.len(),
            escape_html(hint)
        );
        for (rel, status, link) in rows {
            s.push_str(&format!(
                r#"<li><a href="{}"><span class="badge s-{}" title="{}">{}</span><span class="path">{}</span></a></li>"#,
                escape_html(&link),
                status.to_ascii_lowercase().to_string().replace('?', "u"),
                status_name(status),
                status,
                escape_html(&rel)
            ));
        }
        s.push_str("</ul></section>");
        s
    };
    let staged: Vec<_> = list
        .iter()
        .filter(|c| !matches!(c.staged, ' ' | '?' | '!'))
        .map(|c| (c.rel.clone(), c.staged, diff_url(&c.rel, "HEAD", "index")))
        .collect();
    let unstaged: Vec<_> = list
        .iter()
        .filter(|c| !matches!(c.unstaged, ' ' | '?' | '!'))
        .map(|c| {
            (
                c.rel.clone(),
                c.unstaged,
                diff_url(&c.rel, "index", "worktree"),
            )
        })
        .collect();
    let untracked: Vec<_> = list
        .iter()
        .filter(|c| c.staged == '?')
        .map(|c| (c.rel.clone(), '?', diff_url(&c.rel, "index", "worktree")))
        .collect();
    let all: Vec<_> = list
        .iter()
        .filter(|c| c.staged != '?')
        .map(|c| {
            let s = if c.unstaged != ' ' {
                c.unstaged
            } else {
                c.staged
            };
            (c.rel.clone(), s, diff_url(&c.rel, "HEAD", "worktree"))
        })
        .collect();
    html.push_str(&section("Staged", "HEAD → index", staged));
    html.push_str(&section("Not staged", "index → working tree", unstaged));
    html.push_str(&section(
        "All changes since the last commit",
        "HEAD → working tree",
        all,
    ));
    html.push_str(&section(
        "Untracked",
        "new files git doesn't track yet",
        untracked,
    ));
    html
}

/// The workspace file a `/diff/` URL names, even when it no longer exists
/// on disk (a deleted file can still be compared with its history).
pub fn target(root: &Path, rel: &str) -> Option<PathBuf> {
    let p = super::safe_join(root, rel)?;
    (!p.is_dir()).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_sides_are_checked() {
        let root = std::env::temp_dir();
        assert_eq!(side_from_url("buffer", &root), None);
        assert_eq!(side_from_url("__file", &root), None);
        assert_eq!(side_from_url("--exec=x", &root), None);
        assert_eq!(side_from_url("file:../etc/passwd", &root), None);
        assert_eq!(
            side_from_url("HEAD", &root),
            Some(Side::Rev {
                rev: "HEAD".into(),
                path: None
            })
        );
        assert_eq!(
            side_from_url("file:a/b.md", &root),
            Some(Side::File(root.join("a/b.md")))
        );
        assert_eq!(
            side_to_url(&Side::File(root.join("a/b.md")), &root),
            "file:a/b.md"
        );
    }

    #[test]
    fn query_encoding_round_trips() {
        let url = diff_url("docs/a b.md", "HEAD~1", "file:x&y.md");
        assert_eq!(url, "/diff/docs/a%20b.md?a=HEAD~1&b=file%3Ax%26y.md");
        let q = url.split_once('?').unwrap().1;
        assert_eq!(param(q, "b").as_deref(), Some("file:x&y.md"));
    }

    #[test]
    fn renders_word_emphasis_and_split_rows() {
        let dir = std::env::temp_dir().join(format!("rivas_diffpage_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "one\nthe quick fox\nthree\n").unwrap();
        std::fs::write(dir.join("b.md"), "one\nthe slow fox\nthree\n").unwrap();
        let page = render(
            &dir,
            &dir.join("a.md"),
            "a.md",
            "a=worktree&b=file:b.md&view=split",
        );
        assert!(page.content_html.contains(r#"class="diff-table split""#));
        assert!(page.content_html.contains("<mark>"));
        assert!(page.patch.contains("+the slow fox"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
