//! The built web UI, for everything not under `/api` (apps/server/src/http/routes.ts `StaticUi`, over effect's
//! `HttpStaticServer` with `spa: true`): files never leave the UI folder; a path with no extension that isn't a file
//! is `index.html` for a browser that accepts HTML (the single-page fallback); `/assets/*` is immutable and everything
//! else `no-cache`; the build's `.br`/`.gz` beside a file go to a browser that accepts them, with the file's own type.
//! Each file has the same `ETag` (`"<size hex>-<mtime ms hex>"`), `Last-Modified`, conditional answers (304) and byte
//! ranges as the TS server gives.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Response, StatusCode, header};

/// The types of the files the build compresses (`compressibleTypes` in routes.ts).
fn compressible_type(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "svg" => "image/svg+xml; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "ttf" => "font/ttf",
        "wasm" => "application/wasm",
        _ => return None,
    })
}

/// effect's `defaultMimeTypes`.
fn mime_type(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        "csv" => "text/csv; charset=utf-8",
        "md" => "text/markdown; charset=utf-8",
        "yaml" | "yml" => "text/yaml; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml; charset=utf-8",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "wasm" => "application/wasm",
        "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

/// Whether `Accept-Encoding` takes `name`: listed, or covered by `*`, with a q-value above 0 (`acceptsEncoding`).
pub fn accepts_encoding(accept: Option<&str>, name: &str) -> bool {
    let Some(accept) = accept else { return false };
    let mut wildcard = None;
    for part in accept.to_ascii_lowercase().split(',') {
        let mut pieces = part.split(';').map(str::trim);
        let coding = pieces.next().unwrap_or("");
        let q = pieces.find_map(|p| p.strip_prefix("q="));
        let accepted = q.is_none_or(|q| q.parse::<f64>().is_ok_and(|v| v > 0.0));
        if coding == name {
            return accepted;
        }
        if coding == "*" {
            wildcard = Some(accepted);
        }
    }
    wildcard == Some(true)
}

fn text(status: StatusCode, body: String) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::from(body))
        .expect("a plain answer")
}

fn route_not_found(method: &Method, url: &str) -> Response<Body> {
    text(
        StatusCode::NOT_FOUND,
        format!("RouteNotFound ({method} {url})"),
    )
}

/// A path under `root` for the URL's path, or none if it would leave it.
fn resolve(root: &Path, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path)?;
    if decoded.contains('\0') {
        return None;
    }
    let mut out = root.to_path_buf();
    for c in Path::new(decoded.trim_start_matches('/')).components() {
        match c {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            Component::ParentDir => {
                if out == root || !out.pop() {
                    return None;
                }
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    out.starts_with(root).then_some(out)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The UI's answer to a GET of `url` (a path and query).
pub async fn serve(root: &Path, method: &Method, url: &str, headers: &HeaderMap) -> Response<Body> {
    if !root.join("index.html").is_file() {
        return text(StatusCode::NOT_FOUND, "no UI here: run pnpm build".into());
    }
    let (pathname, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    let extension = pathname
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    let compressed_type = extension
        .as_deref()
        .filter(|_| pathname.contains('.'))
        .and_then(compressible_type);
    let accept_encoding = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok());
    let mut response = None;
    if let Some(kind) = compressed_type {
        for (name, suffix) in [("br", ".br"), ("gzip", ".gz")] {
            if !accepts_encoding(accept_encoding, name) {
                continue;
            }
            let variant = format!("{pathname}{suffix}");
            match serve_static(
                root,
                method,
                &variant,
                &format!("{variant}{query}"),
                headers,
            )
            .await
            {
                Ok(mut r) => {
                    if r.status() == StatusCode::OK || r.status() == StatusCode::PARTIAL_CONTENT {
                        r.headers_mut()
                            .insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
                        r.headers_mut()
                            .insert(header::CONTENT_ENCODING, HeaderValue::from_static(name));
                    }
                    response = Some(Ok(r));
                    break;
                }
                Err(_) => continue,
            }
        }
    }
    let response = match response {
        Some(r) => r,
        None => serve_static(root, method, pathname, url, headers).await,
    };
    match response {
        Ok(mut r) => {
            if compressed_type.is_some() {
                r.headers_mut()
                    .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            }
            let immutable = url.starts_with("/assets/") && !url.ends_with(".html");
            r.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(if immutable {
                    "public, max-age=31536000, immutable"
                } else {
                    "no-cache"
                }),
            );
            r
        }
        Err(not_found) => *not_found,
    }
}

/// effect's `HttpStaticServer` for one path: `Err` with the 404 when there is no such file.
async fn serve_static(
    root: &Path,
    method: &Method,
    pathname: &str,
    url: &str,
    headers: &HeaderMap,
) -> Result<Response<Body>, Box<Response<Body>>> {
    let Some(path) = resolve(root, pathname) else {
        return Err(Box::new(route_not_found(method, url)));
    };
    match tokio::fs::metadata(&path).await {
        Ok(info) if info.is_file() => Ok(serve_file(&path, headers).await),
        Ok(info) if info.is_dir() => {
            if !pathname.ends_with('/') {
                let location = format!(
                    "/{}/{}",
                    pathname.trim_start_matches('/'),
                    &url[pathname.len()..]
                );
                let location = location.replace('\\', "%5C");
                return Ok(Response::builder()
                    .status(StatusCode::MOVED_PERMANENTLY)
                    .header(header::LOCATION, location)
                    .body(Body::empty())
                    .expect("a redirect"));
            }
            let index = path.join("index.html");
            if index.is_file() {
                Ok(serve_file(&index, headers).await)
            } else {
                Err(Box::new(route_not_found(method, url)))
            }
        }
        Ok(_) => Err(Box::new(route_not_found(method, url))),
        Err(_) => {
            let accepts_html = headers
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|a| a.to_ascii_lowercase().contains("text/html"));
            if path.extension().is_none() && accepts_html {
                Ok(serve_file(&root.join("index.html"), headers).await)
            } else {
                Err(Box::new(route_not_found(method, url)))
            }
        }
    }
}

fn strip_weak(tag: &str) -> &str {
    let t = tag.trim();
    if t.len() >= 2 && t[..2].eq_ignore_ascii_case("w/") {
        &t[2..]
    } else {
        t
    }
}

async fn serve_file(path: &Path, headers: &HeaderMap) -> Response<Body> {
    let Ok(bytes) = tokio::fs::read(path).await else {
        return text(
            StatusCode::INTERNAL_SERVER_ERROR,
            "can't read the file".into(),
        );
    };
    let size = bytes.len() as u64;
    let mtime = tokio::fs::metadata(path)
        .await
        .ok()
        .and_then(|m| m.modified().ok());
    let mtime_ms = mtime
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis());
    let etag = format!(
        "\"{size:x}-{}\"",
        mtime_ms
            .map(|m| format!("{m:x}"))
            .unwrap_or_else(|| "0".into())
    );
    let last_modified = mtime.map(httpdate::fmt_http_date);
    let header_str = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok());

    // Conditional requests (RFC 9110 13.2.2): If-None-Match, else If-Modified-Since.
    let not_modified = match header_str(header::IF_NONE_MATCH) {
        Some(inm) => {
            inm.trim() == "*" || inm.split(',').any(|t| strip_weak(t) == strip_weak(&etag))
        }
        None => match (header_str(header::IF_MODIFIED_SINCE), mtime) {
            (Some(since), Some(mtime)) => httpdate::parse_http_date(since).is_ok_and(|since| {
                mtime
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
                    <= since
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
            }),
            _ => false,
        },
    };
    let mut builder = Response::builder().header(header::ETAG, &etag);
    if let Some(lm) = &last_modified {
        builder = builder.header(header::LAST_MODIFIED, lm);
    }
    if not_modified {
        return builder
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())
            .expect("a 304");
    }
    builder = builder
        .header(header::CONTENT_TYPE, mime_type(path))
        .header(header::ACCEPT_RANGES, "bytes");
    if let Some((start, end)) = header_str(header::RANGE).and_then(|r| range(r, size)) {
        if start > end || start >= size {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .expect("a 416");
        }
        let part = bytes[start as usize..=end as usize].to_vec();
        return builder
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"))
            .header(header::CONTENT_LENGTH, part.len())
            .body(Body::from(part))
            .expect("a 206");
    }
    builder
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, size)
        .body(Body::from(bytes))
        .expect("a file")
}

/// One `bytes=a-b`, `a-` or `-n` range, clamped to the file; anything else is the whole file.
fn range(value: &str, size: u64) -> Option<(u64, u64)> {
    let spec = value.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    match (digits(a), digits(b)) {
        (true, true) => Some((a.parse().ok()?, b.parse::<u64>().ok()?.min(size - 1))),
        (true, false) if b.is_empty() => Some((a.parse().ok()?, size - 1)),
        (false, true) if a.is_empty() => {
            let n: u64 = b.parse().ok()?;
            (n > 0).then(|| (size.saturating_sub(n), size - 1))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_never_leave_the_folder() {
        let root = Path::new("/srv/ui");
        assert_eq!(
            resolve(root, "/assets/a.js"),
            Some(PathBuf::from("/srv/ui/assets/a.js"))
        );
        assert_eq!(
            resolve(root, "//index.html"),
            Some(PathBuf::from("/srv/ui/index.html"))
        );
        assert_eq!(resolve(root, "/a/../b"), Some(PathBuf::from("/srv/ui/b")));
        assert_eq!(resolve(root, "/../../etc/passwd"), None);
        assert_eq!(resolve(root, "/%2e%2e/etc/passwd"), None);
        assert_eq!(resolve(root, "/a%00b"), None);
    }

    #[test]
    fn encodings_and_ranges() {
        assert!(accepts_encoding(Some("gzip, deflate, br, zstd"), "br"));
        assert!(!accepts_encoding(Some("gzip;q=0, br"), "gzip"));
        assert!(accepts_encoding(Some("*"), "gzip"));
        assert!(!accepts_encoding(None, "br"));
        assert_eq!(range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(range("bytes=90-", 100), Some((90, 99)));
        assert_eq!(range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(range("bytes=0-1,4-5", 100), None);
    }
}
