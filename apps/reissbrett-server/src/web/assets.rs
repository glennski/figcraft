//! The web client: the files of `--web-dir`, served to signed-in people only.

use std::path::{Path, PathBuf};

use reissbrett_collab_net::hub::HttpResponse;

use super::theme::PRODUCT_NAME;
use super::util::{page, percent_decode, percent_encode};
use super::{Ctx, Req};
use crate::disk;

/// Largest file served. A file is read whole into memory (the client's wasm is about 20 MiB),
/// which is fine for what a web client is; streaming is for when something bigger needs serving.
const MAX_FILE: u64 = 128 << 20;

/// What the client needs: it loads its wasm and glue from this origin, its loader is an inline
/// script, it draws on a canvas and keeps fonts and images in blobs, and it talks to this server
/// over WebSocket.
const CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; \
                   img-src 'self' data: blob:; font-src 'self' data: blob:; connect-src 'self' ws: wss: data: blob:; worker-src 'self' blob:; \
                   object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

pub fn handle(cx: &Ctx, req: &Req) -> Option<HttpResponse> {
    if !req.is_get() {
        return Some(HttpResponse::text(405, "use GET\n"));
    }
    if req.who.is_none() {
        let target = if req.http.query.is_empty() { req.http.path.clone() } else { format!("{}?{}", req.http.path, req.http.query) };
        return Some(HttpResponse::redirect(&format!("/login?next={}", percent_encode(&target))));
    }
    let Some(root) = &cx.web_dir else {
        return Some(if req.http.path == "/" {
            page(
                200,
                &format!("{PRODUCT_NAME} server"),
                "<p>You are signed in. This server has no web client (<code>web_dir</code> isn't set).</p><p><a href=\"/login\">Your account</a></p>",
            )
        } else {
            HttpResponse::text(404, "not found\n")
        });
    };
    let Some(file) = resolve(root, &req.http.path) else { return Some(HttpResponse::text(404, "not found\n")) };
    let bytes = match disk::read_capped(&file, MAX_FILE) {
        Ok(b) => b,
        Err(e) => {
            log::warn!("web: can't serve {}: {e}", file.display());
            return Some(HttpResponse::text(404, "not found\n"));
        }
    };
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Hashed files never change under their name; the rest (the index) is checked every time.
    // `private`: what a shared cache holds for one person isn't for the next.
    let cache = if hashed(&name) { "private, max-age=31536000, immutable" } else { "no-cache" };
    Some(HttpResponse::new(200, content_type(&name), bytes).with("Cache-Control", cache).with("Content-Security-Policy", CSP))
}

/// The file a URL path names inside `root`, when it names one that is really inside it: `..`,
/// dot-files, backslashes, drive letters and the like are refused outright, and the resolved
/// path (symlinks followed) must still be under the root.
fn resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path, false);
    if !decoded.starts_with('/') {
        return None;
    }
    let mut path = root.to_path_buf();
    for seg in decoded.split('/').skip(1).filter(|s| !s.is_empty()) {
        if seg.starts_with('.') || seg.contains(['\\', ':', '\0']) || seg.chars().any(char::is_control) {
            return None;
        }
        path.push(seg);
    }
    let root = root.canonicalize().ok()?;
    let mut real = path.canonicalize().ok()?;
    if real.is_dir() {
        real = real.join("index.html").canonicalize().ok()?;
    }
    (real.starts_with(&root) && real.is_file()).then_some(real)
}

/// A name with a content hash in it (`reissbrett-web-1a2b3c4d5e6f7a8b_bg.wasm`).
fn hashed(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    stem.rsplit_once('-').is_some_and(|(_, h)| h.len() >= 8 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json" | "map") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
