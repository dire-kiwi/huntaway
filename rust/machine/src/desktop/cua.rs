//! Computer use's plain parts (apps/server/src/desktop/cua.ts): the pinned Cua Driver release, the graphical session
//! the driver needs, and what the agent is given of the driver's results. No I/O here.

use std::collections::BTreeMap;

use huntaway_git::paths::truncate;
use huntaway_mcp::js;
use serde_json::{Map, Value, json};

/// One of Cua's release archives: where it is, and what it must be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CuaRelease {
    pub version: String,
    pub url: String,
    pub bytes: u64,
    pub sha256: String,
}

/// The Cua Driver release the host's page installs. To bump, copy each archive's size and SHA-256 from the release's
/// assets (`gh api repos/trycua/cua/releases/tags/cua-driver-rs-v<version>`).
pub const CUA_VERSION: &str = "0.41.3";

const ARCHIVES: &[(&str, &str, u64, &str)] = &[
    (
        "linux-x64",
        "linux-x86_64",
        38_375_345,
        "a00a7bc4a648adbcbc93bfbf5a058daf71ce8838ee172e33b197aaf649ecee14",
    ),
    (
        "linux-arm64",
        "linux-arm64",
        37_825_705,
        "9fe4b3a28eb0e1df9b48b26ba56c1c454966824bdd6e0f077d59d283d7c76cc4",
    ),
    (
        "darwin-universal",
        "darwin-universal",
        54_042_598,
        "af23b26a6e2e1cd0917536244ca0050b1447f2d344c958cdb79bfb3342282268",
    ),
];

/// The pinned release for a platform (Node's names: `linux`, `darwin`; `x64`, `arm64`), or None where Cua has none.
pub fn pinned_release(platform: &str, arch: &str) -> Option<CuaRelease> {
    let key = match (platform, arch) {
        ("darwin", _) => "darwin-universal".to_owned(),
        ("linux", "x64" | "arm64") => format!("linux-{arch}"),
        _ => return None,
    };
    let (_, name, bytes, sha) = ARCHIVES.iter().find(|a| a.0 == key)?;
    Some(CuaRelease {
        version: CUA_VERSION.into(),
        url: format!(
            "https://github.com/trycua/cua/releases/download/cua-driver-rs-v{CUA_VERSION}/cua-driver-rs-{CUA_VERSION}-{name}-binary.tar.gz"
        ),
        bytes: *bytes,
        sha256: (*sha).into(),
    })
}

/// Node's `process.platform` for this build.
pub fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
}

/// Node's `process.arch` for this build.
pub fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
}

/// An installed version's folder name: digits and dots.
pub fn is_version(name: &str) -> bool {
    !name.is_empty()
        && name
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// `a.localeCompare(b, undefined, { numeric: true })` for versions: runs of digits compared as numbers.
fn numeric_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn parts(s: &str) -> Vec<Result<u128, String>> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut digits = false;
        for c in s.chars() {
            let d = c.is_ascii_digit();
            if !cur.is_empty() && d != digits {
                out.push(if digits {
                    Ok(cur.parse().unwrap_or(u128::MAX))
                } else {
                    Err(std::mem::take(&mut cur))
                });
                cur.clear();
            }
            digits = d;
            cur.push(c);
        }
        if !cur.is_empty() {
            out.push(if digits {
                Ok(cur.parse().unwrap_or(u128::MAX))
            } else {
                Err(cur)
            });
        }
        out
    }
    let (pa, pb) = (parts(a), parts(b));
    for (x, y) in pa.iter().zip(pb.iter()) {
        let o = match (x, y) {
            (Ok(m), Ok(n)) => m.cmp(n),
            (Err(m), Err(n)) => m.cmp(n),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        };
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    pa.len().cmp(&pb.len())
}

/// Versions newest first.
pub fn newest_first(versions: &[String]) -> Vec<String> {
    let mut v = versions.to_vec();
    v.sort_by(|a, b| numeric_cmp(b, a));
    v
}

/// A path in an archive that must not be unpacked: absolute, or with `..` in it.
pub fn unsafe_archive_path(listing: &str) -> Option<&str> {
    listing
        .split('\n')
        .find(|p| p.starts_with('/') || p.split('/').any(|s| s == ".."))
}

/// The environment of the user's graphical session, which a server started as a service may not have.
pub const SESSION_VARS: [&str; 10] = [
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_DESKTOP",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "NIRI_SOCKET",
];

/// An environment: variables by name.
pub type Env = BTreeMap<String, String>;

fn has(env: &Env, k: &str) -> bool {
    env.get(k).is_some_and(|v| !v.is_empty())
}

/// `env` with what's missing of the graphical session filled in from `systemctl --user show-environment`'s output,
/// else a Wayland socket found in `XDG_RUNTIME_DIR` (`sockets`: that folder's names). Only on Linux and only when
/// neither display is set. Wayland needs `CUA_DRIVER_RS_ENABLE_WAYLAND`.
pub fn session_env(env: &Env, linux: bool, systemd: &str, sockets: &[String]) -> Env {
    let mut out = env.clone();
    if linux && !has(&out, "WAYLAND_DISPLAY") && !has(&out, "DISPLAY") {
        for line in systemd.split('\n') {
            if let Some(eq) = line.find('=')
                && eq > 0
            {
                let k = &line[..eq];
                if SESSION_VARS.contains(&k) && !has(&out, k) {
                    out.insert(k.to_owned(), line[eq + 1..].to_owned());
                }
            }
        }
        if !has(&out, "WAYLAND_DISPLAY") && !has(&out, "DISPLAY") {
            let sock = sockets.iter().find(|f| {
                f.strip_prefix("wayland-")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            });
            if let Some(s) = sock {
                out.insert("WAYLAND_DISPLAY".into(), s.clone());
            }
        }
    }
    if has(&out, "WAYLAND_DISPLAY") && !has(&out, "CUA_DRIVER_RS_ENABLE_WAYLAND") {
        out.insert("CUA_DRIVER_RS_ENABLE_WAYLAND".into(), "1".into());
    }
    out
}

/// What kind of desktop the driver sees: "wayland", "x11", "macos", or None for none.
pub fn session_kind(env: &Env, platform: &str) -> Option<&'static str> {
    if platform == "darwin" {
        Some("macos")
    } else if has(env, "WAYLAND_DISPLAY") {
        Some("wayland")
    } else if has(env, "DISPLAY") {
        Some("x11")
    } else {
        None
    }
}

/// Screen lockers, which a locked screen on Linux is running even when logind isn't told.
pub const LOCKERS: [&str; 7] = [
    "hyprlock",
    "swaylock",
    "gtklock",
    "waylock",
    "i3lock",
    "xsecurelock",
    "slock",
];

/// A tool's MCP result as the driver gives it: content (text, images), structured fields, and whether it failed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CuaResult {
    pub content: Option<Vec<Value>>,
    pub structured: Option<Value>,
    pub is_error: Option<bool>,
}

impl CuaResult {
    /// Decodes a result as `Schema.decodeUnknownOption(CuaResult)` does: None if it isn't one.
    pub fn decode(v: &Value) -> Option<CuaResult> {
        let o = v.as_object()?;
        let content = match o.get("content") {
            None => None,
            Some(Value::Array(a)) => Some(a.clone()),
            Some(_) => return None,
        };
        let is_error = match o.get("isError") {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return None,
        };
        Some(CuaResult {
            content,
            structured: o.get("structuredContent").cloned(),
            is_error,
        })
    }

    pub fn content(&self) -> &[Value] {
        self.content.as_deref().unwrap_or(&[])
    }

    pub fn failed(&self) -> bool {
        self.is_error == Some(true)
    }
}

/// A text answer, an error when `is_error`.
pub fn text(t: &str, is_error: bool) -> Value {
    if is_error {
        json!({"content": [{"type": "text", "text": t}], "isError": true})
    } else {
        json!({"content": [{"type": "text", "text": t}]})
    }
}

/// The texts of some content, joined by lines.
pub fn texts_of(content: &[Value]) -> String {
    content
        .iter()
        .filter(|c| c.get("type") == Some(&Value::String("text".into())))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The first image of a result, if any: its data and type.
pub fn image_of(r: &CuaResult) -> Option<(String, String)> {
    r.content().iter().find_map(|c| {
        if c.get("type")?.as_str()? != "image" {
            return None;
        }
        let data = c.get("data")?.as_str()?.to_owned();
        let mime = match c.get("mimeType") {
            None => "image/png".to_owned(),
            Some(Value::String(m)) => m.clone(),
            Some(_) => return None,
        };
        Some((data, mime))
    })
}

/// A number field of a result's structured content, if it is one.
pub fn structured_number(r: &CuaResult, key: &str) -> Option<f64> {
    r.structured
        .as_ref()?
        .as_object()?
        .get(key)?
        .as_f64()
        .filter(|n| n.is_finite())
}

/// An integer, or None.
pub fn int_or_null(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    v.as_f64()
        .filter(|f| f.fract() == 0.0 && f.is_finite())
        .map(|f| f as i64)
}

/// The most of a result's structured fields given to the agent as JSON.
const STRUCTURED_MAX: usize = 30_000;

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// A driver's result as the agent gets it: its text and images, and its structured fields as one more line of JSON,
/// without those whose text is in the text already. Not as `structuredContent`: Claude Code gives the model a result's
/// structured content in place of its text when it has some, which would hide the tree rows and hints Cua writes as text.
pub fn for_agent(r: &CuaResult) -> Value {
    let mut content: Vec<Value> = r.content().to_vec();
    if let Some(Value::Object(sc)) = &r.structured {
        let said = texts_of(&content);
        let rest: Map<String, Value> = sc
            .iter()
            .filter(|(_, v)| !matches!(v, Value::String(s) if js_len(s) > 40 && said.contains(s.as_str())))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !rest.is_empty() {
            let json = js::stringify(&Value::Object(rest));
            content.push(json!({"type": "text", "text": truncate(&json, STRUCTURED_MAX)}));
        }
    }
    if r.failed() {
        json!({"content": content, "isError": true})
    } else {
        json!({"content": content})
    }
}

/// The text of a result (MCP content), without its images, for the journal.
pub fn result_text(r: &Value) -> String {
    let content = r
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    truncate(&texts_of(&content), 20_000)
}

/// `s` as JSON (a quoted string), as the old summaries wrote it.
pub fn quoted(s: &str) -> String {
    js::stringify(&Value::String(s.to_owned()))
}

/// A value as text: a string as it is, anything else as JSON.
fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => js::stringify(other),
    }
}

/// A line for the board saying what an `act` does: its steps (`{tool, args?}`).
pub fn act_summary(steps: &[Value]) -> String {
    let say = |st: &Value| -> String {
        let t = st.get("tool").and_then(Value::as_str).unwrap_or("");
        let empty = Map::new();
        let args = st.get("args").and_then(Value::as_object).unwrap_or(&empty);
        let text_arg = args.get("text");
        let value = args.get("value");
        let key = args.get("key");
        let keys = args.get("keys");
        if (t == "type_text" || t == "type")
            && let Some(Value::String(s)) = text_arg
        {
            return format!("type {}", quoted(&truncate(s, 40)));
        }
        if t == "set_value"
            && let Some(v) = value
        {
            return format!("set {}", quoted(&truncate(&plain(v), 40)));
        }
        if (t == "press_key" || t == "press")
            && let Some(k) = key
            && !k.is_null()
            && k != &Value::String(String::new())
        {
            return format!("press {}", plain(k));
        }
        if t == "hotkey"
            && let Some(Value::Array(ks)) = keys
        {
            return format!(
                "press {}",
                ks.iter().map(plain).collect::<Vec<_>>().join("+")
            );
        }
        t.replace('_', " ")
    };
    let listed = steps.iter().take(4).map(say).collect::<Vec<_>>().join(", ");
    if steps.len() > 4 {
        format!("{listed}, … ({} steps)", steps.len())
    } else if listed.is_empty() {
        "no steps".into()
    } else {
        listed
    }
}

/// `quoted`, for the clipboard's summary.
pub fn quote(s: &str, max: usize) -> String {
    quoted(&truncate(s, max))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    // cua.test.ts: the driver's session.
    #[test]
    fn fills_a_services_missing_session() {
        let systemd = "DISPLAY=:0\nWAYLAND_DISPLAY=wayland-1\nHOME=/elsewhere\nXDG_SESSION_TYPE=wayland\nbroken";
        assert_eq!(
            session_env(&env(&[("XDG_SESSION_TYPE", "x11")]), true, systemd, &[]),
            env(&[
                ("DISPLAY", ":0"),
                ("WAYLAND_DISPLAY", "wayland-1"),
                ("XDG_SESSION_TYPE", "x11"),
                ("CUA_DRIVER_RS_ENABLE_WAYLAND", "1"),
            ])
        );
        let socks: Vec<String> = ["bus", "wayland-0.lock", "wayland-0"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(
            session_env(&Env::new(), true, "", &socks),
            env(&[
                ("WAYLAND_DISPLAY", "wayland-0"),
                ("CUA_DRIVER_RS_ENABLE_WAYLAND", "1")
            ])
        );
        assert_eq!(
            session_env(
                &env(&[("DISPLAY", ":1")]),
                true,
                "WAYLAND_DISPLAY=wayland-1",
                &[]
            ),
            env(&[("DISPLAY", ":1")])
        );
        assert_eq!(
            session_env(&Env::new(), false, "DISPLAY=:0", &["wayland-0".into()]),
            Env::new()
        );
        assert_eq!(
            [
                session_kind(&env(&[("WAYLAND_DISPLAY", "w")]), "linux"),
                session_kind(&env(&[("DISPLAY", ":0")]), "linux"),
                session_kind(&Env::new(), "linux"),
                session_kind(&Env::new(), "darwin"),
            ],
            [Some("wayland"), Some("x11"), None, Some("macos")]
        );
    }

    // cua.test.ts: the journal's summaries.
    #[test]
    fn act_summaries() {
        assert_eq!(
            act_summary(&[
                json!({"tool": "type_text", "args": {"text": "hi"}}),
                json!({"tool": "press_key", "args": {"key": "return"}}),
            ]),
            r#"type "hi", press return"#
        );
        assert_eq!(
            act_summary(&[
                json!({"tool": "hotkey", "args": {"keys": ["ctrl", "s"]}}),
                json!({"tool": "set_value", "args": {"value": 3}}),
            ]),
            r#"press ctrl+s, set "3""#
        );
        assert_eq!(
            act_summary(&[
                json!({"tool": "click"}),
                json!({"tool": "double_click"}),
                json!({"tool": "scroll"}),
                json!({"tool": "drag"}),
                json!({"tool": "move_cursor"}),
            ]),
            "click, double click, scroll, drag, … (5 steps)"
        );
        assert_eq!(act_summary(&[]), "no steps");
    }

    // cua.test.ts: installing.
    #[test]
    fn archive_paths_and_versions() {
        assert_eq!(unsafe_archive_path("./\n./cua-driver\n./lib/x.so"), None);
        assert_eq!(
            unsafe_archive_path("./cua-driver\n../evil"),
            Some("../evil")
        );
        assert_eq!(unsafe_archive_path("/etc/passwd"), Some("/etc/passwd"));
        let v: Vec<String> = ["0.9.0", "0.10.1", "0.10.0"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(newest_first(&v), ["0.10.1", "0.10.0", "0.9.0"]);
        assert!(is_version("1.2.3") && !is_version("1.x") && !is_version(".install-1"));
    }

    // CuaInstall.test.ts: the pinned releases.
    #[test]
    fn pins_a_release_for_linux_and_macos() {
        assert_eq!(
            pinned_release("linux", "x64").unwrap().url,
            "https://github.com/trycua/cua/releases/download/cua-driver-rs-v0.41.3/cua-driver-rs-0.41.3-linux-x86_64-binary.tar.gz"
        );
        assert_eq!(pinned_release("darwin", "arm64").unwrap().bytes, 54_042_598);
        assert_eq!(pinned_release("win32", "x64"), None);
        assert_eq!(pinned_release("linux", "ia32"), None);
    }

    // desktop.test.ts: agents get a result's text with its structured fields as JSON.
    #[test]
    fn structured_fields_as_a_line_of_json() {
        let tree =
            "snapshot s1\n[0] window \"untitled\"\n  [2] button \"Save\" with a long enough label";
        let r = CuaResult::decode(&json!({
            "content": [{"type": "text", "text": tree}],
            "structuredContent": {"snapshot_id": "s1", "tree_markdown": tree},
        }))
        .unwrap();
        assert_eq!(
            for_agent(&r),
            json!({"content": [
                {"type": "text", "text": tree},
                {"type": "text", "text": "{\"snapshot_id\":\"s1\"}"},
            ]})
        );
        assert_eq!(CuaResult::decode(&json!({"content": null})), None);
    }
}
