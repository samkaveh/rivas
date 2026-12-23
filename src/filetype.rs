//! What kind of file a path is, shared by the terminal viewer and the browser
//! server: Markdown is rendered as a document, source and other text files are
//! shown syntax-highlighted, images are displayed, and anything else is binary.

use std::path::Path;

/// How rivas presents a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    /// Rendered as a Markdown document.
    Markdown,
    /// Shown as (syntax-highlighted) text.
    Text,
    /// Displayed as a picture.
    Image,
    /// Not viewable as text: PDFs, archives, media, executables…
    Binary,
}

const MARKDOWN_EXTS: &[&str] = &["md", "markdown", "mdx", "mdown", "mkd"];
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif"];
const BINARY_EXTS: &[&str] = &[
    "pdf", "zip", "gz", "tgz", "xz", "bz2", "zst", "7z", "rar", "tar", "jar", "war", "exe", "dll",
    "so", "dylib", "a", "o", "obj", "lib", "bin", "class", "pyc", "pyo", "wasm", "rlib", "rmeta",
    "mp3", "mp4", "m4a", "mov", "avi", "mkv", "webm", "wav", "flac", "ogg", "ttf", "otf", "woff",
    "woff2", "eot", "psd", "sqlite", "db", "dmg", "iso", "doc", "docx", "xls", "xlsx", "ppt",
    "pptx", "odt", "ods", "key", "pages", "numbers", "heic", "tif", "tiff",
];

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Classifies `path` by its name alone (no disk access).
pub fn kind_of(path: &Path) -> FileKind {
    let ext = extension(path);
    if MARKDOWN_EXTS.contains(&ext.as_str()) {
        FileKind::Markdown
    } else if IMAGE_EXTS.contains(&ext.as_str()) {
        FileKind::Image
    } else if BINARY_EXTS.iter().any(|b| b.eq_ignore_ascii_case(&ext)) {
        FileKind::Binary
    } else {
        FileKind::Text
    }
}

/// Whether `path` is a Markdown document.
pub fn is_markdown(path: &Path) -> bool {
    kind_of(path) == FileKind::Markdown
}

/// Whether the terminal viewer shows `path` as a picture. These files have no
/// text to edit, so they open read-only. SVG is left out because it is text
/// and opens as editable source; AVIF because it cannot be decoded.
pub fn is_picture(path: &Path) -> bool {
    kind_of(path) == FileKind::Image && !matches!(extension(path).as_str(), "svg" | "avif")
}

/// The editor text for `path`: its content, or nothing for a picture.
/// Fails on other files that are not text.
pub fn read_editable(path: &Path) -> std::io::Result<String> {
    if is_picture(path) {
        // Still report a missing or unreadable file.
        std::fs::File::open(path)?;
        return Ok(String::new());
    }
    std::fs::read_to_string(path)
}

/// Whether `bytes` look like text: valid UTF-8 without NUL bytes in the first
/// few kilobytes (the same heuristic git and most editors use).
pub fn looks_like_text(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(8192)];
    !head.contains(&0) && std::str::from_utf8(bytes).is_ok()
}

/// Well-known extensionless or dotfile names and the language they hold.
fn language_for_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Makefile" | "makefile" | "GNUmakefile" => "makefile",
        "Dockerfile" | "Containerfile" => "dockerfile",
        "CMakeLists.txt" => "cmake",
        "Cargo.lock" | "Pipfile" | "poetry.lock" => "toml",
        "Gemfile" | "Rakefile" | "Podfile" | "Vagrantfile" => "ruby",
        ".bashrc" | ".bash_profile" | ".profile" | ".zshrc" | ".zprofile" | ".envrc" => "bash",
        ".gitignore" | ".gitattributes" | ".dockerignore" | ".editorconfig" => "ini",
        _ => return None,
    })
}

/// Language name for the browser highlighter (highlight.js) — a name or alias
/// it understands, or `"plaintext"`.
pub fn hljs_language(path: &Path) -> String {
    if let Some(lang) = language_for_name(&file_name(path)) {
        return lang.to_string();
    }
    let ext = extension(path);
    let lang = match ext.as_str() {
        "" | "txt" | "text" | "log" => "plaintext",
        "h" => "c",
        "hh" | "hpp" | "hxx" | "cc" | "cxx" | "ino" => "cpp",
        "mjs" | "cjs" => "javascript",
        "mts" | "cts" => "typescript",
        "htm" | "xhtml" | "svg" | "plist" | "csproj" | "vue" | "svelte" => "xml",
        "zsh" | "fish" | "ksh" => "bash",
        "yml" => "yaml",
        "jsonc" | "json5" | "ipynb" | "webmanifest" => "json",
        "cfg" | "conf" | "properties" | "env" => "ini",
        "kt" | "kts" => "kotlin",
        "pl" | "pm" => "perl",
        "patch" => "diff",
        "tex" | "sty" | "cls" => "latex",
        other => other,
    };
    lang.to_string()
}

/// Syntax token for the terminal highlighter (syntect), which knows a
/// different set of names than highlight.js.
pub fn syntect_token(path: &Path) -> String {
    if let Some(lang) = language_for_name(&file_name(path)) {
        return match lang {
            "dockerfile" | "cmake" | "toml" | "ini" => "sh".to_string(),
            "bash" => "sh".to_string(),
            "makefile" => "Makefile".to_string(),
            other => other.to_string(),
        };
    }
    match extension(path).as_str() {
        "" | "txt" | "text" | "log" => "txt".to_string(),
        // Not bundled with syntect's defaults: borrow the closest grammar.
        "ts" | "tsx" | "mts" | "cts" | "mjs" | "cjs" | "jsx" | "vue" | "svelte" => "js".to_string(),
        "toml" | "ini" | "cfg" | "conf" | "env" | "properties" => "sh".to_string(),
        "jsonc" | "json5" | "ipynb" => "json".to_string(),
        "zsh" | "fish" | "ksh" => "sh".to_string(),
        "kt" | "kts" | "swift" => "java".to_string(),
        "svg" | "plist" | "csproj" => "xml".to_string(),
        other => other.to_string(),
    }
}

/// HTTP content type for serving `path`. Text files the browser should
/// display rather than download are served as `text/plain`.
pub fn mime_type(path: &Path) -> &'static str {
    match extension(path).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json",
        "html" | "htm" => "text/html; charset=utf-8",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ if kind_of(path) == FileKind::Text => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_by_extension() {
        assert_eq!(kind_of(Path::new("a/README.md")), FileKind::Markdown);
        assert_eq!(kind_of(Path::new("notes.MDX")), FileKind::Markdown);
        assert_eq!(kind_of(Path::new("src/main.rs")), FileKind::Text);
        assert_eq!(kind_of(Path::new("Makefile")), FileKind::Text);
        assert_eq!(kind_of(Path::new("notes.txt")), FileKind::Text);
        assert_eq!(kind_of(Path::new("logo.PNG")), FileKind::Image);
        assert_eq!(kind_of(Path::new("paper.pdf")), FileKind::Binary);
    }

    #[test]
    fn pictures_are_raster_images() {
        for name in ["a.png", "a.JPG", "a.jpeg", "a.gif", "a.webp", "a.bmp", "a.ico"] {
            assert!(is_picture(Path::new(name)), "{name}");
        }
        for name in ["a.svg", "a.avif", "a.md", "a.rs", "a.pdf"] {
            assert!(!is_picture(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn text_sniffing() {
        assert!(looks_like_text(b"fn main() {}\n"));
        assert!(!looks_like_text(b"\x89PNG\r\n\x1a\n\0\0"));
        assert!(!looks_like_text(&[0xff, 0xfe, 0x41]));
    }

    #[test]
    fn languages() {
        assert_eq!(hljs_language(Path::new("x.rs")), "rs");
        assert_eq!(hljs_language(Path::new("x.hpp")), "cpp");
        assert_eq!(hljs_language(Path::new("Dockerfile")), "dockerfile");
        assert_eq!(hljs_language(Path::new("LICENSE")), "plaintext");
        assert_eq!(syntect_token(Path::new("x.py")), "py");
        assert_eq!(syntect_token(Path::new("x.tsx")), "js");
    }

    #[test]
    fn syntect_knows_mapped_tokens() {
        use crate::components::highlight::SS;
        for name in ["a.rs", "a.py", "a.ts", "a.toml", "a.json", "Makefile", "a.go", "a.c", "a.sh", "a.yaml", "a.swift"] {
            let token = syntect_token(Path::new(name));
            assert!(SS.find_syntax_by_token(&token).is_some(), "{name} → {token} unknown to syntect");
        }
    }
}
