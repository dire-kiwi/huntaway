//! A stand-in for Cua Driver's `cua-driver mcp` (packages/testing/bin/fake-cua-driver.ts, ported for `cargo test`):
//! the server runs it as its driver when its `HUNTAWAY_CUA_DRIVER` names it. It never touches the desktop.
//!
//! It speaks MCP over stdio with a few of the driver's tools, answers them with canned results (one app, one window, a
//! small image), and logs each call (`{tool, args}`, a JSON line) to $HUNTAWAY_FAKE_CUA_LOG if that's set. Its knobs,
//! read on each call so a test can change them while it runs:
//!   HUNTAWAY_FAKE_CUA_FAIL=<tool>   that tool's calls fail
//!   HUNTAWAY_FAKE_CUA_DIR=<dir>     calls are logged to <dir>/calls.jsonl, and <dir>/fail (a tool's name) fails a tool

use std::io::{BufRead, Write};

use serde_json::{Map, Value, json};

/// A 160×100 PNG, a different colour on each call so a viewer can tell frames apart.
const SHADES: [&str; 2] = [
    "iVBORw0KGgoAAAANSUhEUgAAAKAAAABkCAIAAACO1KzYAAAAsUlEQVR42u3RAQkAAAgEsY9jJtMZ1Roig0twS/XocbEAsAALsAALsAALMGABFmABFmABFmDAAizAAizAAizAAgxYgAVYgAVYgAUYsAALsAALsAALMGABFmABFmABFmABBizAAizAAizAAgxYgAVYgAVYgAUYsAuABViABViABViAAQuwAAuwAAuwAAMWYAEWYAEWYAEWYMACLMACLMACLMCABViABViABViAAQuwAOteCwoU0Ru5sIrVAAAAAElFTkSuQmCC",
    "iVBORw0KGgoAAAANSUhEUgAAAKAAAABkCAIAAACO1KzYAAAAsUlEQVR42u3RAQkAAAgEsY9jJtMZ1Roig0twy3TpcbEAsAALsAALsAALMGABFmABFmABFmDAAizAAizAAizAAgxYgAVYgAVYgAUYsAALsAALsAALMGABFmABFmABFmABBizAAizAAizAAgxYgAVYgAVYgAUYsAuABViABViABViAAQuwAAuwAAuwAAMWYAEWYAEWYAEWYMACLMACLMACLMCABViABViABViAAQuwAOteC6V60RvvEKziAAAAAElFTkSuQmCC",
];

fn tools() -> Value {
    let session = json!({"type": "string"});
    let int = json!({"type": "integer"});
    let string = json!({"type": "string"});
    let boolean = json!({"type": "boolean"});
    let list: Vec<(&str, Value)> = vec![
        ("check_permissions", json!({})),
        ("list_apps", json!({})),
        (
            "list_windows",
            json!({"pid": int, "app": string, "on_screen_only": boolean}),
        ),
        (
            "get_window_state",
            json!({
                "session": session, "pid": int, "window_id": int, "include_accessibility_tree": boolean,
                "include_screenshot": boolean, "display_only": boolean, "max_image_dimension": int,
                "query": string, "since": string,
            }),
        ),
        ("get_desktop_state", json!({"session": session})),
        ("zoom", json!({"session": session, "pid": int})),
        (
            "verify_state",
            json!({"session": session, "pid": int, "expect": {"type": "array"}}),
        ),
        (
            "run_steps",
            json!({"session": session, "steps": {"type": "array"}, "observe": {}}),
        ),
        ("launch_app", json!({"name": string})),
        (
            "clipboard_read",
            json!({"session": session, "include_text": boolean}),
        ),
        (
            "clipboard_write",
            json!({"session": session, "text": string}),
        ),
    ];
    Value::Array(
        list.into_iter()
            .map(|(name, properties)| {
                json!({"name": name, "inputSchema": {"type": "object", "properties": properties}})
            })
            .collect(),
    )
}

struct Fake {
    dir: String,
    log: String,
    frame: usize,
    clipboard: String,
}

fn text(t: &str, structured: Option<Value>) -> Value {
    let mut out = json!({"content": [{"type": "text", "text": t}]});
    if let Some(s) = structured {
        out["structuredContent"] = s;
    }
    out
}

impl Fake {
    fn failing(&self) -> String {
        let own = std::env::var("HUNTAWAY_FAKE_CUA_FAIL").unwrap_or_default();
        if !own.is_empty() || self.dir.is_empty() {
            return own;
        }
        std::fs::read_to_string(format!("{}/fail", self.dir))
            .map(|s| s.trim().to_owned())
            .unwrap_or_default()
    }

    fn image(&mut self) -> Value {
        let data = SHADES[self.frame % SHADES.len()];
        self.frame += 1;
        json!({"type": "image", "data": data, "mimeType": "image/png"})
    }

    fn answer(&mut self, tool: &str, args: &Map<String, Value>) -> Value {
        if self.failing() == tool {
            return json!({"content": [{"type": "text", "text": format!("{tool} failed (FAKE_CUA_FAIL)")}], "isError": true});
        }
        match tool {
            "check_permissions" => text("accessibility: granted\nscreen_recording: granted", None),
            "list_apps" => text(
                "Fake Notes (pid 4242) running",
                Some(json!({"apps": [{"name": "Fake Notes", "pid": 4242, "running": true}]})),
            ),
            "list_windows" => text(
                "[4242/7] Fake Notes — untitled",
                Some(
                    json!({"windows": [{"pid": 4242, "window_id": 7, "app": "Fake Notes", "title": "untitled", "z_index": 1}]}),
                ),
            ),
            "get_window_state" => {
                let mut content = Vec::new();
                if args.get("include_accessibility_tree") != Some(&Value::Bool(false)) {
                    content.push(json!({"type": "text", "text": "snapshot s00000001\n[0] window \"untitled\"\n  [1] text \"body\"\n  [2] button \"Save\""}));
                }
                if args.get("include_screenshot") == Some(&Value::Bool(true)) {
                    content.push(self.image());
                }
                json!({"content": content, "structuredContent": {"snapshot_id": "s00000001", "screenshot_width": 160, "screenshot_height": 100}})
            }
            "get_desktop_state" => {
                let img = self.image();
                json!({"content": [{"type": "text", "text": "desktop"}, img], "structuredContent": {"screenshot_width": 160, "screenshot_height": 100}})
            }
            "zoom" => {
                let img = self.image();
                json!({"content": [img]})
            }
            "verify_state" => text("satisfied", Some(json!({"result": "satisfied"}))),
            "run_steps" => {
                let steps = args
                    .get("steps")
                    .and_then(Value::as_array)
                    .map_or(0, Vec::len);
                text(
                    &format!("ran {steps} steps\n~ [1] text \"body\" value=\"hi\""),
                    Some(json!({"steps": vec![json!({"ok": true}); steps], "failed_step": null})),
                )
            }
            "launch_app" => {
                let name = match args.get("name") {
                    Some(Value::String(s)) => s.clone(),
                    None => "undefined".into(),
                    Some(other) => other.to_string(),
                };
                text(
                    &format!("launched {name}"),
                    Some(json!({"pid": 5151, "windows": [{"window_id": 9}]})),
                )
            }
            "clipboard_read" => {
                // As Cua's: the text only when it's asked for.
                if args.get("include_text") == Some(&Value::Bool(true)) {
                    text(
                        &self.clipboard.clone(),
                        Some(json!({"supported": true, "text": self.clipboard})),
                    )
                } else {
                    text(
                        "text/plain",
                        Some(json!({"supported": true, "types": ["text/plain"]})),
                    )
                }
            }
            "clipboard_write" => {
                self.clipboard = args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                text("ok", None)
            }
            other => {
                json!({"content": [{"type": "text", "text": format!("Unknown tool: {other}")}], "isError": true})
            }
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() != Some("mcp") {
        eprintln!("fake-cua-driver: only `mcp` is faked");
        std::process::exit(2);
    }
    let dir = std::env::var("HUNTAWAY_FAKE_CUA_DIR").unwrap_or_default();
    let log = std::env::var("HUNTAWAY_FAKE_CUA_LOG").unwrap_or_else(|_| {
        if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/calls.jsonl")
        }
    });
    let mut fake = Fake {
        dir,
        log,
        frame: 0,
        clipboard: String::new(),
    };
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(Value::Object(msg)) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let empty = Map::new();
        let params = msg
            .get("params")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let reply = match method {
            "initialize" => json!({"jsonrpc": "2.0", "id": id, "result": {
                "protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "cua-driver", "version": "0.0.0-fake"},
            }}),
            "tools/list" => json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools()}}),
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let args = params
                    .get("arguments")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                if !fake.log.is_empty()
                    && let Ok(mut f) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&fake.log)
                {
                    let _ = writeln!(f, "{}", json!({"tool": name, "args": args}));
                }
                let result = fake.answer(name, &args);
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            }
            other => {
                let shown = msg
                    .get("method")
                    .map_or("undefined".to_owned(), |m| match m {
                        Value::String(_) => other.to_owned(),
                        v => v.to_string(),
                    });
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {shown}")}})
            }
        };
        if writeln!(out, "{reply}").is_err() || out.flush().is_err() {
            break;
        }
    }
}
