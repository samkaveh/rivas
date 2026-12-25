pub mod diff_page;
pub mod html;
pub mod renderer;

use anyhow::Result;
use renderer::{build_tree, render_markdown_at_line, render_markdown_to_html, render_sidebar_html};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

static RUNNING_SERVER: Mutex<Option<ServerInfo>> = Mutex::new(None);

#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub port: u16,
    pub root_dir: PathBuf,
}

pub fn open_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd").args(["/C", "start", url]).spawn();
}

/// Starts the browser server in the background (used by editor commands like `:serve` or `:browser`).
pub fn start_background_server(
    root_dir: PathBuf,
    current_file: Option<PathBuf>,
    preferred_port: u16,
) -> Result<String> {
    let mut guard = RUNNING_SERVER.lock().unwrap();
    if let Some(ref info) = *guard {
        let port = info.port;
        let url = if let Some(ref cf) = current_file {
            let cf_canon = fs::canonicalize(cf).unwrap_or_else(|_| cf.clone());
            let rel = cf_canon.strip_prefix(&info.root_dir).unwrap_or(cf);
            format!("http://localhost:{}/view/{}", port, renderer::url_encode_path(&rel.to_string_lossy()))
        } else {
            format!("http://localhost:{}", port)
        };
        open_in_browser(&url);
        return Ok(url);
    }

    let (listener, port) = bind_listener("127.0.0.1", preferred_port)?;
    let root_clone = root_dir.clone();
    let sse_clients = Arc::new(Mutex::new(Vec::<TcpStream>::new()));

    // Spawn SSE watcher
    spawn_watcher(root_dir.clone(), sse_clients.clone());

    // Spawn server thread
    let sse_subscribers = sse_clients.clone();
    let root_for_serve = root_dir.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if let Ok(stream) = stream {
                let root = root_for_serve.clone();
                let sse_subs = sse_subscribers.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(stream, &root, sse_subs);
                });
            }
        }
    });

    *guard = Some(ServerInfo {
        port,
        root_dir: root_clone.clone(),
    });

    let url = if let Some(ref cf) = current_file {
        let cf_canon = fs::canonicalize(cf).unwrap_or_else(|_| cf.clone());
        let rel = cf_canon.strip_prefix(&root_clone).unwrap_or(cf);
        format!("http://localhost:{}/view/{}", port, renderer::url_encode_path(&rel.to_string_lossy()))
    } else {
        format!("http://localhost:{}", port)
    };

    open_in_browser(&url);
    Ok(url)
}

/// Runs the standalone browser server (blocking, for CLI `--serve` or `rivas serve`).
pub fn run_server(
    root_dir: PathBuf,
    initial_file: Option<PathBuf>,
    preferred_port: u16,
    open_browser: bool,
    _theme_name: &str,
) -> Result<()> {
    let root_dir = if root_dir.is_dir() {
        fs::canonicalize(&root_dir).unwrap_or(root_dir)
    } else if let Some(parent) = root_dir.parent() {
        fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf())
    } else {
        PathBuf::from(".")
    };

    let (listener, port) = bind_listener("127.0.0.1", preferred_port)?;

    let sse_clients = Arc::new(Mutex::new(Vec::<TcpStream>::new()));
    spawn_watcher(root_dir.clone(), sse_clients.clone());

    let base_url = format!("http://localhost:{}", port);
    let target_url = if let Some(ref f) = initial_file {
        if f.is_file() {
            let f_canon = fs::canonicalize(f).unwrap_or_else(|_| f.clone());
            let rel = f_canon.strip_prefix(&root_dir).unwrap_or(f);
            format!("{}/view/{}", base_url, renderer::url_encode_path(&rel.to_string_lossy()))
        } else {
            base_url.clone()
        }
    } else {
        base_url.clone()
    };

    print!("{}", serve_banner(&root_dir.display().to_string(), &target_url));

    if open_browser {
        open_in_browser(&target_url);
    }

    for stream in listener.incoming() {
        if let Ok(stream) = stream {
            let root = root_dir.clone();
            let sse_subs = sse_clients.clone();
            std::thread::spawn(move || {
                let _ = handle_connection(stream, &root, sse_subs);
            });
        }
    }

    Ok(())
}

/// Joins a URL-supplied relative path onto the workspace root, refusing
/// anything that could escape it: absolute paths (`Path::join` with an
/// absolute path *replaces* the root), `..`, and drive prefixes. Symlinks are
/// resolved and must still point inside the root.
fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = root.to_path_buf();
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    match fs::canonicalize(&out) {
        Ok(real) => {
            let root_real = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            real.starts_with(&root_real).then_some(out)
        }
        // Not existing yet: the lexical check above is sufficient.
        Err(_) => Some(out),
    }
}

/// Display name of the workspace (its folder name).
fn workspace_name(root: &Path) -> String {
    root.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "workspace".to_string())
}

/// Whether an HTTP `Host` header names this machine's loopback interface.
fn is_loopback_host(host: &str) -> bool {
    let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
    matches!(name, "localhost" | "127.0.0.1" | "[::1]")
}

/// The box `rivas serve` prints. It is as wide as its longest line, so the
/// right border always lines up and the URL is never cut off.
fn serve_banner(workspace: &str, url: &str) -> String {
    use unicode_width::UnicodeWidthStr;
    let rows = [
        ("1;32", "Workspace", workspace),
        ("1;36", "Local URL", url),
        ("1;33", "Live Sync", "enabled (hot reload on save)"),
    ];
    let title = "R I V A S   S E R V E";
    let hint = "Press Ctrl+C to stop the server";
    // Label, " : " and value, with two spaces of padding on both sides.
    let row_width = |value: &str| 2 + 9 + 3 + value.width() + 2;
    let inner = rows.iter().map(|r| row_width(r.2)).max().unwrap_or(0).max(60);

    let rule = |l: &str, r: &str| format!("\x1b[1;34m{l}{}{r}\x1b[0m\n", "═".repeat(inner));
    let line = |styled: String, width: usize| {
        let pad = " ".repeat(inner - width);
        format!("\x1b[1;34m║\x1b[0m{styled}{pad}\x1b[1;34m║\x1b[0m\n")
    };
    let left = (inner - title.len()) / 2;
    let mut out = rule("╔", "╗");
    out += &line(format!("{}\x1b[1;37m{title}\x1b[0m", " ".repeat(left)), left + title.len());
    out += &rule("╠", "╣");
    for (color, label, value) in rows {
        out += &line(format!("  \x1b[{color}m{label}\x1b[0m : {value}  "), row_width(value));
    }
    out += &line(String::new(), 0);
    out += &line(format!("  \x1b[90m{hint}\x1b[0m"), 2 + hint.len());
    out + &rule("╚", "╝")
}

fn bind_listener(host: &str, start_port: u16) -> Result<(TcpListener, u16)> {
    for port in start_port..start_port + 20 {
        if let Ok(listener) = TcpListener::bind(format!("{}:{}", host, port)) {
            return Ok((listener, port));
        }
    }
    let listener = TcpListener::bind(format!("{}:{}", host, start_port))?;
    Ok((listener, start_port))
}

fn spawn_watcher(root_dir: PathBuf, subscribers: Arc<Mutex<Vec<TcpStream>>>) {
    std::thread::spawn(move || {
        let mut file_times = HashMap::<PathBuf, SystemTime>::new();
        // Initial scan
        collect_mtimes(&root_dir, &mut file_times);

        loop {
            std::thread::sleep(Duration::from_millis(500));
            let mut fresh_times = HashMap::new();
            collect_mtimes(&root_dir, &mut fresh_times);

            let mut has_changes = false;
            for (path, mtime) in &fresh_times {
                if let Some(old_mtime) = file_times.get(path) {
                    if mtime > old_mtime {
                        has_changes = true;
                        break;
                    }
                } else {
                    has_changes = true;
                    break;
                }
            }

            if has_changes {
                file_times = fresh_times;
                // Broadcast reload message
                let mut subs = subscribers.lock().unwrap();
                let mut retain = Vec::new();
                for mut stream in subs.drain(..) {
                    if stream.write_all(b"data: reload\n\n").is_ok() && stream.flush().is_ok() {
                        retain.push(stream);
                    }
                }
                *subs = retain;
            }
        }
    });
}

fn collect_mtimes(dir: &Path, out: &mut HashMap<PathBuf, SystemTime>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let fname = entry.file_name().to_string_lossy().to_string();
            if fname.starts_with('.') || fname == "target" || fname == "node_modules" {
                continue;
            }
            if path.is_dir() {
                collect_mtimes(&path, out);
            } else if matches!(
                crate::filetype::kind_of(&path),
                crate::filetype::FileKind::Markdown | crate::filetype::FileKind::Text
            ) {
                if let Ok(meta) = entry.metadata() {
                    if let Ok(mtime) = meta.modified() {
                        out.insert(path, mtime);
                    }
                }
            }
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    root_dir: &Path,
    sse_subscribers: Arc<Mutex<Vec<TcpStream>>>,
) -> Result<()> {
    let mut reader = BufReader::new(&mut stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }

    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0];
    let full_path = parts[1];

    // ── Live-preview endpoint ──────────────────────────────────────────────
    // POST /api/render/<rel-path> — renders the request body as Markdown
    // (relative links resolved against <rel-path>) without touching disk.
    if method == "POST" {
        let mut headers = HashMap::<String, String>::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
            if let Some((k, v)) = line.trim().split_once(':') {
                headers.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
        // POST /api/replace — writes to disk, so it is guarded like saving.
        if full_path == "/api/replace" {
            let len = headers.get("content-length").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            if !(may_write(&headers, "x-rivas-replace") && len <= 32 * 1024 * 1024) {
                return write_response(&mut stream, "403 Forbidden", "", b"Forbidden");
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body)?;
            return match serde_json::from_slice::<ReplaceRequest>(&body) {
                Ok(request) => {
                    // The file watcher tells open pages to reload.
                    let json = replace_json(root_dir, &request).to_string();
                    write_response(&mut stream, "200 OK", "Content-Type: application/json\r\n", json.as_bytes())
                }
                Err(_) => write_response(&mut stream, "400 Bad Request", "", b"Bad Request"),
            };
        }
        let rel = full_path
            .split('?')
            .next()
            .map(url_decode)
            .and_then(|p| p.strip_prefix("/api/render/").map(str::to_string));
        let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let allowed = headers.contains_key("x-rivas-render")
            && headers.get("host").is_some_and(|h| is_loopback_host(h));
        match rel {
            Some(rel) if allowed && len <= 32 * 1024 * 1024 => {
                let mut body = vec![0u8; len];
                reader.read_exact(&mut body)?;
                let text = String::from_utf8_lossy(&body);
                let html = if renderer::is_markdown_name(&rel) {
                    render_markdown_to_html(&text, &rel)
                } else {
                    renderer::render_code_to_html(&text, &rel)
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\r\n",
                    html.len()
                );
                stream.write_all(header.as_bytes())?;
                stream.write_all(html.as_bytes())?;
            }
            _ => {
                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
            }
        }
        return Ok(());
    }

    // ── Save endpoint ──────────────────────────────────────────────────────
    // PUT /api/save/<rel-path> — writes the request body back to an existing
    // Markdown file in the workspace and broadcasts a reload to SSE clients.
    //
    // This endpoint writes to disk, so it only accepts same-origin requests
    // from the rivas page itself: no CORS headers are ever sent (a
    // cross-origin preflight fails), the request must carry the custom
    // `X-Rivas-Save` header (which forces a preflight for any cross-origin
    // caller), any `Origin` must be this server, and the `Host` must be a
    // loopback name (defeats DNS rebinding).
    if method == "PUT" {
        let mut headers = HashMap::<String, String>::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
            if let Some((k, v)) = line.trim().split_once(':') {
                headers.insert(k.trim().to_lowercase(), v.trim().to_string());
            }
        }
        let rel = full_path
            .split('?')
            .next()
            .map(url_decode)
            .and_then(|p| p.strip_prefix("/api/save/").map(str::to_string));
        let target = rel.as_deref().and_then(|r| safe_join(root_dir, r));
        let writable = target.as_deref().is_some_and(is_writable_text);
        if rel.is_none() {
            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found");
            return Ok(());
        }
        if !(may_write(&headers, "x-rivas-save") && writable) {
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
            return Ok(());
        }
        let content_length: usize = headers
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        // Markdown documents are small; refuse absurd bodies outright.
        if content_length > 32 * 1024 * 1024 {
            let _ = stream.write_all(b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\n\r\n");
            return Ok(());
        }
        let mut body = vec![0u8; content_length];
        reader.read_exact(&mut body)?;
        fs::write(target.as_ref().unwrap(), &body)?;
        {
            let mut subs = sse_subscribers.lock().unwrap();
            let mut retain = Vec::new();
            for mut s in subs.drain(..) {
                if s.write_all(b"data: reload\n\n").is_ok() && s.flush().is_ok() {
                    retain.push(s);
                }
            }
            *subs = retain;
        }
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok")?;
        return Ok(());
    }

    if method != "GET" && method != "HEAD" {
        let response = "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
        return Ok(());
    }

    // Strip query string
    let path = full_path.split('?').next().unwrap_or(full_path);
    let query = full_path.split_once('?').map_or("", |(_, q)| q);
    let decoded_path = url_decode(path);

    // Security check: reject parent path traversal
    if decoded_path.contains("..") {
        let resp = "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden";
        let _ = stream.write_all(resp.as_bytes());
        return Ok(());
    }

    // Routing
    if decoded_path == "/api/events" {
        // SSE connection
        let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
        stream.write_all(header.as_bytes())?;
        stream.write_all(b": connected\n\n")?;
        stream.flush()?;
        let stream_clone = stream.try_clone()?;
        sse_subscribers.lock().unwrap().push(stream_clone);
        return Ok(());
    }

    if decoded_path == "/api/tree" {
        let tree = build_tree(root_dir, root_dir);
        let json = serde_json::to_string(&tree)?;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            json.len(),
            json
        );
        stream.write_all(resp.as_bytes())?;
        return Ok(());
    }

    // GET /api/search?q=<text>[&regex=1] — lines matching the text in any
    // file of the workspace. With `&replace=<text>` also what they become.
    if decoded_path == "/api/search" {
        let q = query_param(query, "q").map(url_decode).unwrap_or_default();
        let regex = query_param(query, "regex").is_some_and(|v| v == "1");
        let replace = query_param(query, "replace").map(url_decode);
        let json = search_json(root_dir, &q, regex, replace.as_deref()).to_string();
        return write_response(&mut stream, "200 OK", "Content-Type: application/json\r\n", json.as_bytes());
    }

    if decoded_path == "/" {
        // Check if there is a README or default markdown file to display
        if let Some(first_file) = find_default_markdown(root_dir) {
            let rel = first_file.strip_prefix(root_dir).unwrap_or(&first_file);
            let redirect = format!(
                "HTTP/1.1 302 Found\r\nLocation: /view/{}\r\nContent-Length: 0\r\n\r\n",
                renderer::url_encode_path(&rel.to_string_lossy())
            );
            stream.write_all(redirect.as_bytes())?;
            return Ok(());
        }

        // Otherwise show directory dashboard
        return serve_directory_dashboard(&mut stream, root_dir, "");
    }

    if let Some(rel) = decoded_path.strip_prefix("/view/") {
        let Some(file_path) = safe_join(root_dir, rel) else {
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
            return Ok(());
        };
        if file_path.is_dir() {
            if let Some(readme) = find_default_markdown(&file_path) {
                let rrel = readme.strip_prefix(root_dir).unwrap_or(&readme);
                let redirect = format!(
                    "HTTP/1.1 302 Found\r\nLocation: /view/{}\r\nContent-Length: 0\r\n\r\n",
                    renderer::url_encode_path(&rrel.to_string_lossy())
                );
                stream.write_all(redirect.as_bytes())?;
                return Ok(());
            }
            return serve_directory_dashboard(&mut stream, root_dir, rel);
        }

        if file_path.is_file() {
            // `?line=N` (1-based) marks where that source line is.
            let line = query_param(query, "line").and_then(|n| n.parse::<usize>().ok());
            return serve_file_page(&mut stream, root_dir, &file_path, rel, line.map(|n| n.saturating_sub(1)));
        }

        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found";
        let _ = stream.write_all(resp.as_bytes());
        return Ok(());
    }

    // GET /diff/<rel>?a=<side>&b=<side>[&view=split][&ctx=N|all] — the file
    // compared between any two sides (working tree, index, revisions, files).
    if let Some(rel) = decoded_path.strip_prefix("/diff/") {
        let Some(file_path) = diff_page::target(root_dir, rel) else {
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
            return Ok(());
        };
        return serve_diff_page(&mut stream, root_dir, &file_path, rel, query);
    }

    // GET /changes — files git reports as changed, linking to their diffs.
    if decoded_path == "/changes" {
        return serve_changes_page(&mut stream, root_dir);
    }

    // GET /export/<rel>?format=html|pdf[&print=1] — the Markdown file as a
    // standalone rendered document (a download, or with `print=1` a page
    // that opens the print dialog).
    if let Some(rel) = decoded_path.strip_prefix("/export/") {
        let Some(file_path) = safe_join(root_dir, rel) else {
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
            return Ok(());
        };
        return serve_export(&mut stream, &file_path, query);
    }

    if let Some(rel) = decoded_path.strip_prefix("/raw/") {
        return match safe_join(root_dir, rel) {
            Some(file_path) => serve_static_file(&mut stream, &file_path),
            None => {
                let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\n\r\nForbidden");
                Ok(())
            }
        };
    }

    // Fallback: check if path directly exists under root
    if let Some(direct_path) = safe_join(root_dir, decoded_path.trim_start_matches('/')) {
        if direct_path.is_file() {
            return serve_static_file(&mut stream, &direct_path);
        }
    }

    let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found";
    let _ = stream.write_all(resp.as_bytes());
    Ok(())
}

/// Whether a request may write to disk: it carries the custom header `marker`
/// (which other sites cannot send without a preflight this server refuses),
/// comes from this server's own pages, and names a loopback host.
fn may_write(headers: &HashMap<String, String>, marker: &str) -> bool {
    let Some(host) = headers.get("host").filter(|h| is_loopback_host(h)) else {
        return false;
    };
    headers.contains_key(marker) && headers.get("origin").is_none_or(|o| *o == format!("http://{host}"))
}

/// Only files rivas shows as text can be written: Markdown, or source/plain
/// text that really is text on disk (never images or binaries).
fn is_writable_text(path: &Path) -> bool {
    use crate::filetype::FileKind;
    path.is_file()
        && match crate::filetype::kind_of(path) {
            FileKind::Markdown => true,
            FileKind::Text => fs::read(path).is_ok_and(|b| crate::filetype::looks_like_text(&b)),
            _ => false,
        }
}

/// Body of `/api/replace`: the search, the new text, and the lines to change
/// as `[path, 1-based line, check]` from the search's answer.
#[derive(serde::Deserialize)]
struct ReplaceRequest {
    q: String,
    regex: bool,
    replace: String,
    lines: Vec<(String, usize, String)>,
}

/// Replaces and answers `{ summary, complete }`, or `{ error }`.
fn replace_json(root: &Path, request: &ReplaceRequest) -> serde_json::Value {
    use serde_json::json;
    let with = match crate::search::Replacement::new(&request.q, request.regex, &request.replace) {
        Ok(with) if !request.q.is_empty() => with,
        Ok(_) => return json!({ "error": "nothing to search for" }),
        Err(e) => return json!({ "error": e }),
    };
    let mut done = crate::search::Replaced::default();
    for lines in request.lines.chunk_by(|a, b| a.0 == b.0) {
        let rel = &lines[0].0;
        let listed: Option<Vec<_>> =
            lines.iter().map(|(_, n, check)| Some((n.checked_sub(1)?, check.parse().ok()?))).collect();
        let path = safe_join(root, rel).filter(|p| is_writable_text(p));
        done.add(rel, match (path, listed) {
            (Some(path), Some(listed)) => crate::search::replace_in_file(&path, &listed, &with),
            _ => Err("cannot be written".into()),
        });
    }
    json!({ "summary": done.summary(), "complete": !done.incomplete() })
}

/// Matching lines sent to the browser at most.
const SEARCH_LIMIT: usize = 500;
/// The same when replacing, which needs all of them.
const REPLACE_LIMIT: usize = 2000;

/// The answer of `/api/search`: `{ summary, hits: [{ path, line, match,
/// segments: [[is_match, text]], check, new: [text] }], truncated }`, or
/// `{ error }` for a broken regex. `new` has what each match on the line
/// becomes when `replace` is given; `check` is a string because JavaScript
/// numbers cannot hold it.
fn search_json(root: &Path, query: &str, regex: bool, replace: Option<&str>) -> serde_json::Value {
    use serde_json::json;
    if query.is_empty() {
        return json!({ "summary": "", "hits": [] });
    }
    let pattern = match crate::search::compile(query, regex) {
        Ok(pattern) => pattern,
        Err(e) => return json!({ "error": e }),
    };
    let limit = if replace.is_some() { REPLACE_LIMIT } else { SEARCH_LIMIT };
    let replace = replace.and_then(|text| crate::search::Replacement::new(query, regex, text).ok());
    let scope = crate::search::Scope { root, hidden: false, limit, open: None, replace: replace.as_ref() };
    let results = crate::search::run(&scope, &pattern, || false, |_| {}).unwrap_or_default();
    let hits: Vec<_> = results
        .hits
        .iter()
        .map(|h| json!({ "path": h.rel, "line": h.line + 1, "match": h.matched, "segments": h.segments(), "check": h.check.to_string(), "new": h.replacements }))
        .collect();
    json!({ "summary": results.summary(), "hits": hits, "truncated": results.truncated })
}

/// Value of `key` in a URL query string (`a=1&b=2`).
fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('=').or(Some((kv, ""))))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v)
}

fn write_response(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) -> Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    Ok(())
}

fn serve_export(stream: &mut TcpStream, file_path: &Path, query: &str) -> Result<()> {
    use crate::export::{Format, Presentation, html_to_pdf, render_standalone};
    if !file_path.is_file() || !crate::filetype::is_markdown(file_path) {
        return write_response(stream, "404 Not Found", "Content-Type: text/plain\r\n", b"Only Markdown files can be exported");
    }
    let format = match query_param(query, "format") {
        Some("pdf") => Format::Pdf,
        _ => Format::Html,
    };
    let print = query_param(query, "print").is_some_and(|v| v == "1");
    let markdown = fs::read_to_string(file_path)?;
    let dir = file_path.parent().unwrap_or_else(|| Path::new("."));
    let presentation = match (format, print) {
        (_, true) => Presentation::PrintDialog,
        (Format::Pdf, _) => Presentation::Paper,
        (Format::Html, _) => Presentation::Screen,
    };
    let html = render_standalone(&markdown, file_path, dir, format, presentation);
    let stem = file_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "document".to_string());
    // Keep the download name header-safe.
    let safe: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_. ".contains(c) { c } else { '_' })
        .collect();

    match format {
        Format::Html if print => write_response(stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", html.as_bytes()),
        Format::Html => write_response(
            stream,
            "200 OK",
            &format!("Content-Type: text/html; charset=utf-8\r\nContent-Disposition: attachment; filename=\"{safe}.html\"\r\n"),
            html.as_bytes(),
        ),
        Format::Pdf => {
            if crate::export::find_browser().is_none() {
                return write_response(stream, "501 Not Implemented", "Content-Type: text/plain\r\n", b"No Chromium-family browser found for PDF export");
            }
            let out = std::env::temp_dir().join(format!("rivas-{}-{safe}.pdf", std::process::id()));
            let result = html_to_pdf(&html, &out).and_then(|_| Ok(fs::read(&out)?));
            let _ = fs::remove_file(&out);
            match result {
                Ok(pdf) => write_response(
                    stream,
                    "200 OK",
                    &format!("Content-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"{safe}.pdf\"\r\n"),
                    &pdf,
                ),
                Err(e) => write_response(stream, "500 Internal Server Error", "Content-Type: text/plain\r\n", e.to_string().as_bytes()),
            }
        }
    }
}

/// Serves `/view/<file>`: Markdown rendered, source and text files
/// highlighted, images displayed, and anything else offered as a download.
fn serve_file_page(
    stream: &mut TcpStream,
    root_dir: &Path,
    file_path: &Path,
    rel_path: &str,
    line: Option<usize>,
) -> Result<()> {
    use crate::filetype::FileKind;
    let raw_url = format!("/raw/{}", renderer::url_encode_path(rel_path));
    let name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "File".to_string());

    let (format, content_html, source) = match crate::filetype::kind_of(file_path) {
        FileKind::Markdown => {
            let markdown = fs::read_to_string(file_path)?;
            ("markdown", render_markdown_at_line(&markdown, rel_path, line), markdown)
        }
        FileKind::Image => (
            "image",
            format!(
                r#"<figure class="file-image"><img src="{raw_url}" alt="{}"><figcaption>{}</figcaption></figure>"#,
                renderer::escape_html(&name),
                renderer::escape_html(&name)
            ),
            String::new(),
        ),
        kind => {
            let bytes = fs::read(file_path)?;
            if kind == FileKind::Text && crate::filetype::looks_like_text(&bytes) {
                let text = String::from_utf8(bytes).unwrap_or_default();
                ("code", renderer::render_code_to_html(&text, rel_path), text)
            } else {
                let size = bytes.len();
                (
                    "binary",
                    format!(
                        r#"<div class="file-binary">{}<h1>{}</h1><p>This is a binary file ({}), so it can't be shown as text.</p><p><a class="btn outline" href="{raw_url}" target="_blank" rel="noopener">Open raw file</a></p></div>"#,
                        html::icon("binary"),
                        renderer::escape_html(&name),
                        human_size(size)
                    ),
                    String::new(),
                )
            }
        }
    };

    let tree = build_tree(root_dir, root_dir);
    let sidebar_html = tree
        .as_ref()
        .map(|t| render_sidebar_html(t, rel_path, true))
        .unwrap_or_default();

    let page_html = html::build_page_html(
        &name,
        &workspace_name(root_dir),
        rel_path,
        &sidebar_html,
        &content_html,
        &source,
        false,
        format,
    );
    write_response(stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", page_html.as_bytes())
}

fn serve_diff_page(stream: &mut TcpStream, root_dir: &Path, file_path: &Path, rel: &str, query: &str) -> Result<()> {
    let page = diff_page::render(root_dir, file_path, rel, query);
    let sidebar_html = build_tree(root_dir, root_dir)
        .as_ref()
        .map(|t| render_sidebar_html(t, rel, true))
        .unwrap_or_default();
    let page_html = html::build_page_html(
        &page.title,
        &workspace_name(root_dir),
        rel,
        &sidebar_html,
        &page.content_html,
        &page.patch,
        false,
        "diff",
    );
    write_response(stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", page_html.as_bytes())
}

fn serve_changes_page(stream: &mut TcpStream, root_dir: &Path) -> Result<()> {
    let content_html = diff_page::render_changes(root_dir);
    let sidebar_html = build_tree(root_dir, root_dir)
        .as_ref()
        .map(|t| render_sidebar_html(t, "", true))
        .unwrap_or_default();
    let page_html = html::build_page_html(
        "Changes",
        &workspace_name(root_dir),
        "",
        &sidebar_html,
        &content_html,
        "",
        true,
        "changes",
    );
    write_response(stream, "200 OK", "Content-Type: text/html; charset=utf-8\r\n", page_html.as_bytes())
}

fn human_size(bytes: usize) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{bytes} bytes")
    }
}

fn serve_directory_dashboard(
    stream: &mut TcpStream,
    root_dir: &Path,
    rel_dir: &str,
) -> Result<()> {
    let target_dir = safe_join(root_dir, rel_dir).unwrap_or_else(|| root_dir.to_path_buf());
    let tree = build_tree(root_dir, root_dir);
    let sidebar_html = tree
        .as_ref()
        .map(|t| render_sidebar_html(t, rel_dir, true))
        .unwrap_or_default();

    let mut cards_html = String::new();
    if let Ok(entries) = fs::read_dir(&target_dir) {
        let mut list: Vec<(bool, String, PathBuf)> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with('.') || name == "target" || name == "node_modules" {
                    return None;
                }
                let ft = e.file_type().ok()?;
                let is_dir = ft.is_dir() || (ft.is_symlink() && e.path().is_dir());
                Some((is_dir, name, e.path()))
            })
            .collect();
        list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

        for (is_dir, name, path) in list {
            let item_rel = path.strip_prefix(root_dir).unwrap_or(&path);
            let item_rel_str = item_rel.to_string_lossy();
            let kind = crate::filetype::kind_of(&path);
            let icon = if is_dir {
                html::icon("folder")
            } else {
                renderer::file_icon(kind)
            };
            let link = if is_dir || kind != crate::filetype::FileKind::Binary {
                format!("/view/{}", renderer::url_encode_path(&item_rel_str))
            } else {
                format!("/raw/{}", renderer::url_encode_path(&item_rel_str))
            };
            let detail = if is_dir { "Folder".to_string() } else { item_rel_str.to_string() };
            cards_html.push_str(&format!(
                r#"<a href="{link}" class="dir-card{}"><span class="ico">{icon}</span><span class="meta"><span class="name">{}</span><span class="path">{}</span></span></a>
"#,
                if is_dir { " is-dir" } else { "" },
                renderer::escape_html(&name),
                renderer::escape_html(&detail)
            ));
        }
    }

    let folder_name = if rel_dir.is_empty() {
        root_dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Workspace".to_string())
    } else {
        rel_dir.to_string()
    };

    let content_html = format!(
        r#"<div class="dir-head"><h1>{}</h1><p>No README here — pick a file to open.</p></div>
<div class="dir-grid">
{}
</div>"#,
        renderer::escape_html(&folder_name),
        cards_html
    );

    let page_html = html::build_page_html(
        &folder_name,
        &workspace_name(root_dir),
        rel_dir,
        &sidebar_html,
        &content_html,
        "",
        true,
        "dir",
    );

    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-cache\r\n\r\n",
        page_html.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(page_html.as_bytes())?;
    Ok(())
}

fn serve_static_file(stream: &mut TcpStream, path: &Path) -> Result<()> {
    if !path.is_file() {
        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nNot Found";
        let _ = stream.write_all(resp.as_bytes());
        return Ok(());
    }

    let content_type = mime_for_path(path);
    let mut file = fs::File::open(path)?;
    let file_len = file.metadata()?.len();

    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: public, max-age=3600\r\n\r\n",
        content_type, file_len
    );
    stream.write_all(header.as_bytes())?;

    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n])?;
    }
    Ok(())
}

fn mime_for_path(path: &Path) -> &'static str {
    crate::filetype::mime_type(path)
}

pub fn find_default_markdown(dir: &Path) -> Option<PathBuf> {
    let candidates = [
        "README.md",
        "readme.md",
        "Readme.md",
        "INDEX.md",
        "index.md",
        "Index.md",
    ];
    for name in &candidates {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    // Search top-level .md files
    if let Ok(entries) = fs::read_dir(dir) {
        let mut md_files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().map_or(false, |ext| ext == "md" || ext == "markdown")
            })
            .collect();
        md_files.sort();
        if let Some(first) = md_files.into_iter().next() {
            return Some(first);
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let mut result = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(
                std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""),
                16,
            ) {
                result.push(val);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            result.push(b' ');
        } else {
            result.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&result).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_banner_lines_are_equally_wide() {
        use unicode_width::UnicodeWidthStr;
        let long = format!("/home/日本語/{}", "folder/".repeat(20));
        for path in ["/tmp", long.as_str()] {
            let banner = serve_banner(path, "http://localhost:3000/view/README.md");
            let widths: Vec<usize> = banner
                .lines()
                .map(|l| l.split('\x1b').map(|p| p.split_once('m').map_or(p, |(_, t)| t).width()).sum())
                .collect();
            assert!(widths.iter().all(|w| *w == widths[0]), "{widths:?}");
            assert!(banner.contains(path));
        }
    }

    #[test]
    fn search_answers_with_segments_or_an_error() {
        let dir = std::env::temp_dir().join(format!("rivas_api_search_{}", std::process::id()));
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(dir.join("docs/a.md"), "one\n  <b> Two\n").unwrap();
        let found = search_json(&dir, "two", false, Some("2"));
        let check = found["hits"][0]["check"].as_str().unwrap().to_string();
        assert_eq!(
            found,
            serde_json::json!({
                "summary": "1 match in 1 file",
                "hits": [{
                    "path": "docs/a.md", "line": 2, "match": "Two", "segments": [[false, "<b> "], [true, "Two"]],
                    "check": check, "new": ["2"],
                }],
                "truncated": false,
            })
        );
        assert_eq!(search_json(&dir, "", false, None)["hits"], serde_json::json!([]));
        assert!(search_json(&dir, "(", true, None)["error"].is_string());

        // Replacing accepts only listed lines of files inside the folder.
        let replace = |path: &str, line| {
            let lines = vec![(path.to_string(), line, check.clone())];
            replace_json(&dir, &ReplaceRequest { q: "two".into(), regex: false, replace: "2".into(), lines })
        };
        for (path, line) in [("../a.md", 2), ("docs/none.md", 2), ("docs/a.md", 0), ("docs/a.md", 1)] {
            assert_eq!(replace(path, line)["complete"], false, "{path}:{line}");
        }
        assert_eq!(fs::read_to_string(dir.join("docs/a.md")).unwrap(), "one\n  <b> Two\n");
        assert_eq!(replace("docs/a.md", 2)["summary"], "Replaced 1 match in 1 file");
        assert_eq!(fs::read_to_string(dir.join("docs/a.md")).unwrap(), "one\n  <b> 2\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_url_decode() {
        assert_eq!(url_decode("hello%20world"), "hello world");
        assert_eq!(url_decode("path/to/my%2Dfile.md"), "path/to/my-file.md");
        assert_eq!(url_decode("docs/chapter+1.md"), "docs/chapter 1.md");
    }

    #[test]
    fn test_mime_for_path() {
        assert_eq!(mime_for_path(Path::new("image.png")), "image/png");
        assert_eq!(mime_for_path(Path::new("photo.jpg")), "image/jpeg");
        assert_eq!(mime_for_path(Path::new("doc.svg")), "image/svg+xml");
        assert_eq!(mime_for_path(Path::new("style.css")), "text/css; charset=utf-8");
        assert_eq!(mime_for_path(Path::new("app.js")), "application/javascript; charset=utf-8");
        assert_eq!(mime_for_path(Path::new("readme.md")), "text/markdown; charset=utf-8");
    }

    #[test]
    fn test_find_default_markdown() {
        let temp_dir = std::env::temp_dir().join(format!("rivas_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&temp_dir);
        let readme = temp_dir.join("README.md");
        let _ = fs::write(&readme, "# Hello");

        let found = find_default_markdown(&temp_dir);
        assert_eq!(found, Some(readme));

        let _ = fs::remove_dir_all(&temp_dir);
    }
}


#[cfg(test)]
mod security_tests {
    use super::*;

    #[test]
    fn safe_join_rejects_escapes() {
        let root = std::env::temp_dir();
        assert!(safe_join(&root, "/etc/passwd").is_none(), "absolute path must not replace root");
        assert!(safe_join(&root, "../etc/passwd").is_none());
        assert!(safe_join(&root, "a/../../b").is_none());
        assert_eq!(safe_join(&root, "docs/a.md"), Some(root.join("docs/a.md")));
        assert_eq!(safe_join(&root, "./a.md"), Some(root.join("a.md")));
    }

    #[test]
    fn only_own_pages_may_write() {
        let ok = |pairs: &[(&str, &str)]| {
            may_write(&pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), "x-mark")
        };
        assert!(ok(&[("host", "localhost:3000"), ("x-mark", "1"), ("origin", "http://localhost:3000")]));
        assert!(ok(&[("host", "localhost:3000"), ("x-mark", "1")]));
        assert!(!ok(&[("host", "localhost:3000")]));
        assert!(!ok(&[("x-mark", "1")]));
        assert!(!ok(&[("host", "evil.example"), ("x-mark", "1"), ("origin", "http://evil.example")]));
        assert!(!ok(&[("host", "localhost:3000"), ("x-mark", "1"), ("origin", "http://evil.example")]));
    }

    #[test]
    fn loopback_hosts() {
        assert!(is_loopback_host("localhost:3000"));
        assert!(is_loopback_host("127.0.0.1:8080"));
        assert!(is_loopback_host("[::1]:3000"));
        assert!(!is_loopback_host("evil.example:3000"));
        assert!(!is_loopback_host("localhost.evil.example"));
    }
}
