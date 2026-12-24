//! What a Space's spacesd takes sign-ins as: a tar of the cookies and the local storage, and of what is in it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde_json::{Value, json};

use super::storage::Item;
use crate::platform::text::hash;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Cookie {
    #[serde(rename = "host_key")]
    pub host: String,
    pub name: String,
    #[serde(serialize_with = "in_base64")]
    pub value: Vec<u8>,
    pub path: String,
    /// In microseconds since 1601, as Chromium has it; 0 for the browser's own time.
    pub expires_utc: i64,
    pub is_secure: bool,
    pub is_httponly: bool,
    pub samesite: i64,
}
fn in_base64<S: serde::Serializer>(value: &[u8], to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&STANDARD.encode(value))
}

struct Part {
    path: &'static str,
    mode: u32,
    bytes: Vec<u8>,
}
const BLOCK: usize = 512;

fn tar(files: &[Part]) -> Vec<u8> {
    let mut out = vec![];
    for f in files {
        let mut head = [0_u8; BLOCK];
        let mut put = |at: usize, text: &str| head[at..at + text.len()].copy_from_slice(text.as_bytes());
        put(0, f.path);
        put(100, &format!("{:07o}", f.mode));
        put(108, "0000000");
        put(116, "0000000");
        put(124, &format!("{:011o}", f.bytes.len()));
        put(136, "00000000000");
        // The sum of its bytes, with its own as spaces.
        put(148, "        ");
        put(156, "0");
        put(257, "ustar\u{0}00");
        let sum: u32 = head.iter().map(|b| u32::from(*b)).sum();
        head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        out.extend(head);
        out.extend(&f.bytes);
        out.resize(out.len().next_multiple_of(BLOCK), 0);
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    out
}

/// The bundle for a browser of a Space's (`chrome` or `firefox`).
pub fn pack(app: &str, cookies: &[Cookie], storage: &[Item]) -> Vec<u8> {
    let part = |path, mode, value: Value| Part { path, mode, bytes: value.to_string().into_bytes() };
    let is_chrome = app == "chrome";
    let parts = [
        part(if is_chrome { "tabs.json" } else { "firefox/tabs.json" }, 0o644, json!([])),
        part("cookies.json", 0o600, json!(cookies)),
        part("localstorage.json", 0o600, json!(storage)),
    ];
    let entry = |p: &Part| json!({"rel_path": p.path, "mode": p.mode, "byte_len": p.bytes.len(), "sha256": hash(&p.bytes)});
    let manifest = json!({
        "provider_id": app,
        "app_display_name": if is_chrome { "Chromium" } else { "Firefox" },
        "scope": "full_profile",
        "entries": parts.iter().map(entry).collect::<Vec<_>>(),
    });
    let mut all = vec![part("manifest.json", 0o644, manifest)];
    all.extend(parts);
    tar(&all)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A file of a tar's, if its header is sound.
    pub fn file(tar: &[u8], name: &str) -> Option<Vec<u8>> {
        let mut rest = tar;
        while let Some((head, after)) = rest.split_at_checked(BLOCK) {
            let text = |at: std::ops::Range<usize>| String::from_utf8_lossy(&head[at]).trim_matches(['\0', ' ']).to_owned();
            if text(0..100).is_empty() {
                return None;
            }
            let sum: u32 = head.iter().enumerate().map(|(at, b)| if (148..156).contains(&at) { 32 } else { u32::from(*b) }).sum();
            assert_eq!(u32::from_str_radix(&text(148..156), 8), Ok(sum));
            let size = usize::from_str_radix(&text(124..136), 8).unwrap();
            if text(0..100) == name {
                return Some(after[..size].to_vec());
            }
            rest = &after[size.next_multiple_of(BLOCK)..];
        }
        None
    }

    #[test]
    fn a_bundle_says_what_is_in_it() {
        let item = Item { origin: "https://a.test".into(), key: "k".into(), value: "v".into() };
        let bundle = pack("firefox", &[], &[item]);
        assert_eq!(bundle.len() % BLOCK, 0);
        let manifest: Value = serde_json::from_slice(&file(&bundle, "manifest.json").unwrap()).unwrap();
        let storage = file(&bundle, "localstorage.json").unwrap();
        assert_eq!((manifest["provider_id"].as_str(), manifest["entries"][0]["rel_path"].as_str()), (Some("firefox"), Some("firefox/tabs.json")));
        assert_eq!((&manifest["entries"][2]["sha256"], &manifest["entries"][2]["mode"]), (&json!(hash(&storage)), &json!(0o600)));
        assert_eq!(storage, br#"[{"origin":"https://a.test","key":"k","value":"v"}]"#);
    }
}
