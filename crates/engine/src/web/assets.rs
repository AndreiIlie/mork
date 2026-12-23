//! Static web asset serving confined beneath `web_assets` with SPA `index.html` fallback (fac-671).

use std::fs::File;
use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;

/// Normalizes a URL path into a safe relative path beneath `web_assets`; rejects traversal or bad bytes.
pub fn safe_rel_path(url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode_str(url_path).decode_utf8().ok()?;
    let trimmed = decoded.strip_prefix('/')?;
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if trimmed.is_empty() {
        return Some(PathBuf::from("index.html"));
    }
    let mut rel = PathBuf::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." || seg.contains('\0') || seg.contains('\\') {
            return None;
        }
        rel.push(seg);
    }
    Some(rel)
}

/// Content-Type for a served static file, by lowercase file extension.
pub fn content_type(path: &Path) -> &'static str {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Opens a regular static file beneath `root` without following symlinks, falling back to `index.html`
/// for a path naming no existing file that is extensionless or a card or project page, dotted names included.
pub fn open_asset(root: &Path, url_path: &str) -> Option<(File, &'static str)> {
    let rel = safe_rel_path(url_path)?;
    if let Some(file) = open_regular(root, &rel) {
        return Some((file, content_type(&rel)));
    }
    // Dots in a card id or project name are part of the route even when they look like file extensions.
    let route = rel.extension().is_none()
        || matches!(rel.parent().and_then(Path::to_str), Some("cards" | "projects" | "settings/projects"));
    if rel != Path::new("index.html") && route {
        let index = Path::new("index.html");
        return open_regular(root, index).map(|file| (file, content_type(index)));
    }
    None
}

fn open_regular(root: &Path, rel: &Path) -> Option<File> {
    let file = mork_sys::open_beneath_no_symlinks(root, rel).ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}
