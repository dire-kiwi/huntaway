//! The web UI's files, from the folder `pnpm build` or a release put them in, compressed beforehand when they were.

use std::path::{Component, Path, PathBuf};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};

use crate::platform::config::Config;
use crate::warn;

pub fn service(config: &Config) -> Option<Router> {
    let built = || config.source_dir.as_ref().map(|d| format!("{d}/apps/web/dist"));
    let Some(root) = config.ui_dir.clone().or_else(built).map(PathBuf::from) else {
        warn!("http", "no UI to serve: give --ui-dir");
        return None;
    };
    if !root.join("index.html").is_file() {
        warn!("http", "no built UI in {}: run pnpm build, or give --ui-dir", root.display());
        return None;
    }
    let serve = async move |State(root): State<PathBuf>, method: Method, uri: Uri, headers: HeaderMap| {
        if method != Method::GET && method != Method::HEAD {
            return StatusCode::NOT_FOUND.into_response();
        }
        file(&root, uri.path(), &headers).await
    };
    Some(Router::new().fallback(serve).with_state(root))
}

fn content_type(extension: &str) -> &'static str {
    match extension {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "ttf" => "font/ttf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

pub fn unescaped(path: &str) -> Option<String> {
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        out.push(if b == b'%' {
            let digits = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}

/// Whether an `Accept-Encoding` takes this one.
fn accepts(header: &str, name: &str) -> bool {
    let mut any = false;
    for part in header.to_ascii_lowercase().split(',') {
        let mut words = part.split(';').map(str::trim);
        let coding = words.next().unwrap_or_default().to_owned();
        let on = words.find_map(|w| w.strip_prefix("q=")?.parse::<f32>().ok()).is_none_or(|q| q > 0.0);
        if coding == name {
            return on;
        }
        if coding == "*" {
            any = on;
        }
    }
    any
}

async fn file(root: &Path, path: &str, headers: &HeaderMap) -> Response {
    let missing = || (StatusCode::NOT_FOUND, "not found").into_response();
    let Some(asked) = unescaped(path) else { return missing() };
    let asked = Path::new(asked.trim_start_matches('/'));
    if asked.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) || asked.to_string_lossy().contains('\0') {
        return missing();
    }
    let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let mut found = root.join(asked);
    if !found.is_file() {
        // The board's own addresses are all its one page.
        let page = asked.extension().is_none()
            && (text(header::ACCEPT).contains("text/html") || text(header::ACCEPT).contains("*/*") || text(header::ACCEPT).is_empty());
        if !page {
            return missing();
        }
        found = root.join("index.html");
    }
    let extension = found.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut encoding = None;
    let mut read = found.clone();
    for (name, ending) in [("br", "br"), ("gzip", "gz")] {
        let packed = found.with_extension(format!("{extension}.{ending}"));
        if accepts(text(header::ACCEPT_ENCODING), name) && packed.is_file() {
            (encoding, read) = (Some(name), packed);
            break;
        }
    }
    let (Ok(meta), Ok(bytes)) = (tokio::fs::metadata(&read).await, tokio::fs::read(&read).await) else { return missing() };
    let made = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
    let etag = format!("W/\"{:x}-{made:x}\"", meta.len());
    let immutable = path.starts_with("/assets/") && extension != "html";
    let mut response = if text(header::IF_NONE_MATCH) == etag { StatusCode::NOT_MODIFIED.into_response() } else { Body::from(bytes).into_response() };
    let mut set = |name: header::HeaderName, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            response.headers_mut().insert(name, value);
        }
    };
    set(header::CONTENT_TYPE, content_type(&extension));
    set(header::CACHE_CONTROL, if immutable { "public, max-age=31536000, immutable" } else { "no-cache" });
    set(header::VARY, "Accept-Encoding");
    set(header::ETAG, &etag);
    if let Some(encoding) = encoding {
        set(header::CONTENT_ENCODING, encoding);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_client_accepts() {
        assert!(accepts("gzip, br;q=0.5", "br") && accepts("*", "br"));
        assert!(!accepts("br;q=0, *", "br") && !accepts("gzip", "br") && !accepts("", "br"));
    }

    #[tokio::test]
    async fn the_ui_is_one_page_and_its_files() {
        let root = std::env::temp_dir().join(format!("ui-{}", crate::platform::text::uuid()));
        std::fs::create_dir_all(root.join("assets")).unwrap();
        for (name, text) in [("index.html", "page"), ("assets/a.js", "plain"), ("assets/a.js.br", "packed")] {
            std::fs::write(root.join(name), text).unwrap();
        }
        let get = async |path: &str, accept: &str| {
            let headers = HeaderMap::from_iter([(header::ACCEPT_ENCODING, HeaderValue::from_str(accept).unwrap())]);
            let response = file(&root, path, &headers).await;
            let status = response.status().as_u16();
            let encoding = response.headers().contains_key(header::CONTENT_ENCODING);
            let body = axum::body::to_bytes(response.into_body(), 1000).await.unwrap();
            (status, encoding, String::from_utf8(body.to_vec()).unwrap())
        };
        assert_eq!(get("/task/x", "br").await, (200, false, "page".into()));
        assert_eq!(get("/assets/a.js", "br").await, (200, true, "packed".into()));
        assert_eq!(get("/assets/a.js", "").await, (200, false, "plain".into()));
        for path in ["/assets/b.js", "/../secret", "/%2e%2e/secret"] {
            assert_eq!(get(path, "").await.0, 404, "{path}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
