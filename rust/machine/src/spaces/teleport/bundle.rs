//! The bundle a teleport sends (teleport/bundle.ts), in the format spacesd's receiver reads (Cua's
//! `cua-teleport-bundle`, version 1): a tar archive whose first entry is `manifest.json` (`{provider_id,
//! app_display_name, scope, entries: [{rel_path, mode, byte_len, sha256}]}`, one entry for each file after it), then
//! those files. Sign-ins go in its reserved entries, which the receiver installs into the Space's browser itself:
//! `cookies.json` (decrypted, as Chrome's rows, values in base64; the receiver encrypts them again with the Space's own
//! key), `localstorage.json` (`[{origin, key, value}]`) and `tabs.json` (Firefox's `firefox/tabs.json`), none here.
//! Entry values are written as `JSON.stringify` writes them ([`huntaway_mcp::js::stringify`]). No I/O here.

use base64::Engine;
use serde_json::{Value, json};

/// Where the bundle goes in the Space: its Chromium (spacesd's `chrome` provider) or its Firefox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportApp {
    Chrome,
    Firefox,
}

impl TeleportApp {
    pub fn as_str(self) -> &'static str {
        match self {
            TeleportApp::Chrome => "chrome",
            TeleportApp::Firefox => "firefox",
        }
    }
}

/// One cookie as the bundle carries it (Chrome's row).
#[derive(Debug, Clone, PartialEq)]
pub struct CookieRow {
    pub host_key: String,
    pub name: String,
    pub value: Vec<u8>,
    pub path: String,
    /// Microseconds since 1601-01-01; 0 for a session cookie (a JavaScript number, so a double).
    pub expires_utc: f64,
    pub is_secure: bool,
    pub is_httponly: bool,
    /// -1 unspecified, 0 none, 1 lax, 2 strict.
    pub samesite: i64,
}

/// One localStorage value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageItem {
    pub origin: String,
    pub key: String,
    pub value: String,
}

/// A bundle file as bytes (what the tar holds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleFile {
    pub path: String,
    pub mode: u32,
    pub bytes: Vec<u8>,
}

/// A bundle entry before its JSON is encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct BundleEntry {
    pub path: String,
    pub mode: u32,
    pub value: Value,
}

impl BundleEntry {
    /// The entry as a file: its value as `JSON.stringify` writes it.
    pub fn file(&self) -> BundleFile {
        BundleFile {
            path: self.path.clone(),
            mode: self.mode,
            bytes: json_bytes(&self.value),
        }
    }
}

/// A value as compact UTF-8 JSON bytes, as `JSON.stringify` writes it.
pub fn json_bytes(value: &Value) -> Vec<u8> {
    huntaway_mcp::js::stringify(value).into_bytes()
}

/// A double as a JSON number (`NaN` and the infinities as `null`, as `JSON.stringify` writes them).
fn number(n: f64) -> Value {
    serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
}

/// The entries of a sign-in bundle for `app`, before its manifest: `tabs.json` (none), `cookies.json`,
/// `localstorage.json`.
pub fn sign_in_entries(
    app: TeleportApp,
    cookies: &[CookieRow],
    storage: &[StorageItem],
) -> Vec<BundleEntry> {
    let b64 = base64::engine::general_purpose::STANDARD;
    vec![
        BundleEntry {
            path: match app {
                TeleportApp::Chrome => "tabs.json",
                TeleportApp::Firefox => "firefox/tabs.json",
            }
            .into(),
            mode: 0o644,
            value: json!([]),
        },
        BundleEntry {
            path: "cookies.json".into(),
            mode: 0o600,
            value: Value::Array(
                cookies
                    .iter()
                    .map(|c| {
                        json!({
                            "host_key": c.host_key,
                            "name": c.name,
                            "value": b64.encode(&c.value),
                            "path": c.path,
                            "expires_utc": number(c.expires_utc),
                            "is_secure": c.is_secure,
                            "is_httponly": c.is_httponly,
                            "samesite": c.samesite,
                        })
                    })
                    .collect(),
            ),
        },
        BundleEntry {
            path: "localstorage.json".into(),
            mode: 0o600,
            value: Value::Array(
                storage
                    .iter()
                    .map(|s| json!({"origin": s.origin, "key": s.key, "value": s.value}))
                    .collect(),
            ),
        },
    ]
}

/// The `manifest.json` value for the (already-encoded) files `parts`, whose SHA-256s (lowercase hex) are `sums`.
pub fn manifest_value(app: TeleportApp, parts: &[BundleFile], sums: &[String]) -> Value {
    json!({
        "provider_id": app.as_str(),
        "app_display_name": match app {
            TeleportApp::Chrome => "Chromium",
            TeleportApp::Firefox => "Firefox",
        },
        "scope": "full_profile",
        "entries": parts
            .iter()
            .enumerate()
            .map(|(i, f)| json!({
                "rel_path": f.path,
                "mode": f.mode,
                "byte_len": f.bytes.len(),
                "sha256": sums.get(i).cloned().unwrap_or_default(),
            }))
            .collect::<Vec<_>>(),
    })
}

// ---- tar (POSIX ustar) ----

const BLOCK: usize = 512;

fn octal(n: u64, width: usize) -> String {
    format!("{:0>w$o}\0", n, w = width - 1)
}

fn header(f: &BundleFile) -> [u8; BLOCK] {
    let mut h = [0u8; BLOCK];
    let mut put = |at: usize, s: &str| {
        let b = s.as_bytes();
        let end = (at + b.len()).min(BLOCK);
        h[at..end].copy_from_slice(&b[..end - at]);
    };
    put(0, &f.path);
    put(100, &octal(f.mode as u64, 8));
    put(108, &octal(0, 8));
    put(116, &octal(0, 8));
    put(124, &octal(f.bytes.len() as u64, 12));
    put(136, &octal(0, 12));
    put(148, "        ");
    put(156, "0");
    put(257, "ustar\u{0}00");
    let sum: u64 = h.iter().map(|&b| b as u64).sum();
    let mut put = |at: usize, s: &str| h[at..at + s.len()].copy_from_slice(s.as_bytes());
    put(148, &format!("{sum:06o}\0 "));
    h
}

fn padded(n: usize) -> usize {
    n.div_ceil(BLOCK) * BLOCK
}

/// The files as a tar archive, in order (`manifest.json` first), ending with its two empty blocks.
pub fn tar(files: &[BundleFile]) -> Vec<u8> {
    let size = files
        .iter()
        .map(|f| BLOCK + padded(f.bytes.len()))
        .sum::<usize>()
        + 2 * BLOCK;
    let mut out = vec![0u8; size];
    let mut at = 0;
    for f in files {
        out[at..at + BLOCK].copy_from_slice(&header(f));
        out[at + BLOCK..at + BLOCK + f.bytes.len()].copy_from_slice(&f.bytes);
        at += BLOCK + padded(f.bytes.len());
    }
    out
}

/// A tar archive's file, by name (for tests and checks: ustar, a 512-byte header with the name and an octal size).
pub fn tar_file<'a>(tar: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let mut at = 0;
    while at + BLOCK <= tar.len() {
        let header = &tar[at..at + BLOCK];
        let entry = header[..100].split(|&b| b == 0).next().unwrap_or(&[]);
        if entry.is_empty() {
            return None;
        }
        let size_text = header[124..136].split(|&b| b == 0).next().unwrap_or(&[]);
        let size = usize::from_str_radix(std::str::from_utf8(size_text).ok()?.trim(), 8).ok()?;
        if entry == name.as_bytes() {
            return tar.get(at + BLOCK..at + BLOCK + size);
        }
        at += BLOCK + padded(size);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tar_whose_first_entry_is_the_manifest() {
        let cookie = CookieRow {
            host_key: ".github.com".into(),
            name: "sess".into(),
            value: vec![1, 2, 3],
            path: "/".into(),
            expires_utc: 0.0,
            is_secure: true,
            is_httponly: true,
            samesite: 1,
        };
        let storage = StorageItem {
            origin: "https://github.com".into(),
            key: "k".into(),
            value: "v".into(),
        };
        let parts: Vec<_> = sign_in_entries(TeleportApp::Chrome, &[cookie], &[storage])
            .iter()
            .map(BundleEntry::file)
            .collect();
        let sums: Vec<String> = parts.iter().map(|_| "x".into()).collect();
        let manifest = BundleFile {
            path: "manifest.json".into(),
            mode: 0o644,
            bytes: json_bytes(&manifest_value(TeleportApp::Chrome, &parts, &sums)),
        };
        let mut files = vec![manifest];
        files.extend(parts);
        let archive = tar(&files);
        assert!(archive.starts_with(b"manifest.json\0"));
        assert_eq!(archive.len() % 512, 0);
        assert!(archive[archive.len() - 1024..].iter().all(|&b| b == 0));
        let cookies =
            String::from_utf8(tar_file(&archive, "cookies.json").unwrap().to_vec()).unwrap();
        assert_eq!(
            cookies,
            r#"[{"host_key":".github.com","name":"sess","value":"AQID","path":"/","expires_utc":0,"is_secure":true,"is_httponly":true,"samesite":1}]"#
        );
        assert_eq!(
            tar_file(&archive, "localstorage.json"),
            Some(&br#"[{"origin":"https://github.com","key":"k","value":"v"}]"#[..])
        );
    }

    #[test]
    fn names_the_tabs_file_by_provider() {
        assert_eq!(
            sign_in_entries(TeleportApp::Chrome, &[], &[])[0].path,
            "tabs.json"
        );
        assert_eq!(
            sign_in_entries(TeleportApp::Firefox, &[], &[])[0].path,
            "firefox/tabs.json"
        );
    }

    #[test]
    fn the_header_is_ustars() {
        let h = header(&BundleFile {
            path: "a".into(),
            mode: 0o600,
            bytes: vec![0; 3],
        });
        assert_eq!(&h[100..108], b"0000600\0");
        assert_eq!(&h[124..136], b"00000000003\0");
        assert_eq!(&h[257..265], b"ustar\x0000");
        let sum: u64 = h
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                if (148..156).contains(&i) {
                    0x20
                } else {
                    b as u64
                }
            })
            .sum();
        assert_eq!(&h[148..156], format!("{sum:06o}\0 ").as_bytes());
    }
}
