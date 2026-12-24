//! What is known of Cua Driver: its releases, the session it is to run in, and what it answers.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::platform::config::CuaRelease;
use crate::platform::text::cut;

const VERSION: &str = "0.41.3";

pub fn pinned(platform: &str) -> Option<CuaRelease> {
    let (name, bytes, sha256) = match platform {
        "linux-x64" => ("linux-x86_64", 38_375_345, "a00a7bc4a648adbcbc93bfbf5a058daf71ce8838ee172e33b197aaf649ecee14"),
        "linux-arm64" => ("linux-arm64", 37_825_705, "9fe4b3a28eb0e1df9b48b26ba56c1c454966824bdd6e0f077d59d283d7c76cc4"),
        "mac-x64" | "mac-arm64" => ("darwin-universal", 54_042_598, "af23b26a6e2e1cd0917536244ca0050b1447f2d344c958cdb79bfb3342282268"),
        _ => return None,
    };
    let url = format!("https://github.com/trycua/cua/releases/download/cua-driver-rs-v{VERSION}/cua-driver-rs-{VERSION}-{name}-binary.tar.gz");
    Some(CuaRelease { version: VERSION.into(), url, bytes, sha256: sha256.into() })
}

/// A version's numbers, for a name that is one.
pub fn numbers(name: &str) -> Option<Vec<u64>> {
    name.split('.').map(|n| n.bytes().all(|b| b.is_ascii_digit()).then(|| n.parse().ok()).flatten()).collect()
}

pub type Env = BTreeMap<String, String>;
const SESSION: [&str; 10] = [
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
pub fn has(env: &Env, name: &str) -> bool {
    env.get(name).is_some_and(|v| !v.is_empty())
}
pub fn has_display(env: &Env) -> bool {
    has(env, "WAYLAND_DISPLAY") || has(env, "DISPLAY")
}
/// What this process knows of the user's session.
pub fn own_env() -> Env {
    let more = ["XDG_RUNTIME_DIR", "XDG_SESSION_ID", "CUA_DRIVER_RS_ENABLE_WAYLAND"];
    SESSION.iter().chain(&more).filter_map(|k| Some(((*k).to_owned(), std::env::var(k).ok()?))).collect()
}
/// The session to drive: a server started as a service knows nothing of it, but systemd does (`systemctl --user
/// show-environment`), or its socket says it is there.
pub fn session_env(mut env: Env, systemd: &str, sockets: &[String]) -> Env {
    if !has_display(&env) {
        for (name, value) in systemd.lines().filter_map(|l| l.split_once('=')) {
            if SESSION.contains(&name) && !has(&env, name) {
                env.insert(name.into(), value.into());
            }
        }
        let is_socket = |f: &&String| f.strip_prefix("wayland-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if !has_display(&env)
            && let Some(socket) = sockets.iter().find(is_socket)
        {
            env.insert("WAYLAND_DISPLAY".into(), socket.clone());
        }
    }
    if has(&env, "WAYLAND_DISPLAY") && !has(&env, "CUA_DRIVER_RS_ENABLE_WAYLAND") {
        env.insert("CUA_DRIVER_RS_ENABLE_WAYLAND".into(), "1".into());
    }
    env
}
pub fn session_kind(env: &Env, platform: &str) -> Option<&'static str> {
    match platform {
        "darwin" => Some("macos"),
        _ if has(env, "WAYLAND_DISPLAY") => Some("wayland"),
        _ if has(env, "DISPLAY") => Some("x11"),
        _ => None,
    }
}
/// Programs that lock a screen without their session saying so.
pub const LOCKERS: &str = "hyprlock|swaylock|gtklock|waylock|i3lock|xsecurelock|slock";

/// The texts of a tool's answer.
pub fn texts(result: &Value) -> String {
    let parts = result["content"].as_array().into_iter().flatten().filter(|c| c["type"] == "text");
    parts.filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}
/// Its first image, and what kind it is.
pub fn image(result: &Value) -> Option<(&str, &str)> {
    let image = result["content"].as_array()?.iter().find(|c| c["type"] == "image" && c["data"].is_string())?;
    Some((image["data"].as_str()?, image["mimeType"].as_str().unwrap_or("image/png")))
}
/// What an agent is told of an answer: what it says, and its structure where that isn't said already.
pub fn for_agent(result: &Value) -> Value {
    let mut content = result["content"].as_array().cloned().unwrap_or_default();
    if let Some(structure) = result["structuredContent"].as_object() {
        let said = texts(result);
        let is_said = |v: &Value| v.as_str().is_some_and(|v| v.chars().count() > 40 && said.contains(v));
        let rest: Map<_, _> = structure.iter().filter(|(_, v)| !is_said(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        if !rest.is_empty() {
            content.push(json!({"type": "text", "text": cut(&Value::from(rest).to_string(), 30_000)}));
        }
    }
    let mut told = json!({"content": content});
    if result["isError"] == true {
        told["isError"] = true.into();
    }
    told
}

/// In quotes, with what would break a line written out.
pub fn quoted(s: &str, max: usize) -> String {
    Value::from(cut(s, max)).to_string()
}
fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}
/// What an `act` does, in a line.
pub fn summary(steps: &[Value]) -> String {
    let say = |step: &Value| {
        let (tool, args) = (step["tool"].as_str().unwrap_or_default(), &step["args"]);
        match tool {
            "type_text" | "type" if args["text"].is_string() => format!("type {}", quoted(&plain(&args["text"]), 40)),
            "set_value" if args.get("value").is_some() => format!("set {}", quoted(&plain(&args["value"]), 40)),
            "press_key" | "press" if !args["key"].is_null() && args["key"] != "" => format!("press {}", plain(&args["key"])),
            "hotkey" if args["keys"].is_array() => {
                format!("press {}", args["keys"].as_array().into_iter().flatten().map(plain).collect::<Vec<_>>().join("+"))
            }
            _ => tool.replace('_', " "),
        }
    };
    let listed = steps.iter().take(4).map(say).collect::<Vec<_>>().join(", ");
    match steps.len() {
        0 => "no steps".into(),
        n if n > 4 => format!("{listed}, … ({n} steps)"),
        _ => listed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(all: &[(&str, &str)]) -> Env {
        all.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    }

    #[test]
    fn the_session_is_found_when_the_server_was_started_outside_it() {
        let systemd = "DISPLAY=:0\nWAYLAND_DISPLAY=wayland-1\nHOME=/elsewhere\nXDG_SESSION_TYPE=wayland\nbroken";
        let found = [("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-1"), ("XDG_SESSION_TYPE", "x11"), ("CUA_DRIVER_RS_ENABLE_WAYLAND", "1")];
        assert_eq!(session_env(env(&[("XDG_SESSION_TYPE", "x11")]), systemd, &[]), env(&found));
        let sockets = ["bus", "wayland-0.lock", "wayland-0"].map(str::to_owned);
        assert_eq!(session_env(Env::new(), "", &sockets), env(&[("WAYLAND_DISPLAY", "wayland-0"), ("CUA_DRIVER_RS_ENABLE_WAYLAND", "1")]));
        assert_eq!(session_env(env(&[("DISPLAY", ":1")]), "WAYLAND_DISPLAY=wayland-1", &[]), env(&[("DISPLAY", ":1")]));
        let kind = |all: &[_], platform| session_kind(&env(all), platform);
        assert_eq!((kind(&[("WAYLAND_DISPLAY", "w")], "linux"), kind(&[("DISPLAY", ":0")], "linux")), (Some("wayland"), Some("x11")));
        assert_eq!((kind(&[], "linux"), kind(&[], "darwin")), (None, Some("macos")));
    }

    #[test]
    fn an_act_is_told_in_a_line() {
        let of = |steps: Value| summary(steps.as_array().unwrap());
        assert_eq!(of(json!([{"tool": "type_text", "args": {"text": "hi"}}, {"tool": "press_key", "args": {"key": "return"}}])), "type \"hi\", press return");
        assert_eq!(of(json!([{"tool": "hotkey", "args": {"keys": ["ctrl", "s"]}}, {"tool": "set_value", "args": {"value": 3}}])), "press ctrl+s, set \"3\"");
        let many = json!([{"tool": "click"}, {"tool": "double_click"}, {"tool": "scroll"}, {"tool": "drag"}, {"tool": "move_cursor"}]);
        assert_eq!((of(many).as_str(), of(json!([])).as_str()), ("click, double click, scroll, drag, … (5 steps)", "no steps"));
    }

    #[test]
    fn an_agent_is_told_what_an_answer_has_once() {
        let tree = "snapshot s1\n[0] window \"untitled\"\n  [2] button \"Save\" with a long enough label";
        let told = for_agent(&json!({"content": [{"type": "text", "text": tree}], "structuredContent": {"snapshot_id": "s1", "tree_markdown": tree}}));
        assert_eq!(told, json!({"content": [{"type": "text", "text": tree}, {"type": "text", "text": "{\"snapshot_id\":\"s1\"}"}]}));
    }

    #[test]
    fn releases_and_their_versions() {
        assert!(pinned("linux-x64").unwrap().url.ends_with("/cua-driver-rs-v0.41.3/cua-driver-rs-0.41.3-linux-x86_64-binary.tar.gz"));
        assert_eq!((pinned("mac-arm64").unwrap().bytes, pinned("windows-x64").is_none()), (54_042_598, true));
        let mut all = ["0.9.0", "0.10.1", "0.10.0", ".install-1", "x"].iter().filter_map(|v| numbers(v)).collect::<Vec<_>>();
        all.sort();
        assert_eq!(all, [vec![0, 9, 0], vec![0, 10, 0], vec![0, 10, 1]]);
    }
}
