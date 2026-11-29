//! The Spaces' fakes (packages/testing's fakeDocker and fakeSpacesd, ported): Docker as this crate's `fake-docker`
//! over a folder, and a spacesd on 127.0.0.1 with its health check, a viewer ticket and its `POST /mcp` (Cua Driver
//! over streamable-HTTP MCP) with a few of the driver's tools and one scripted browser tab. Never this machine's Docker,
//! never a desktop.

#![allow(dead_code)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

const FAKE_DOCKER: &str = env!("CARGO_BIN_EXE_fake-docker");

/// A fake Docker CLI in a folder of its own.
pub struct FakeDocker {
    pub dir: PathBuf,
    /// The CLI to give the server (`HUNTAWAY_DOCKER`).
    pub bin: String,
}

impl FakeDocker {
    pub fn new(dir: &Path) -> FakeDocker {
        std::fs::create_dir_all(dir).unwrap();
        let bin = dir.join("docker");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nHUNTAWAY_FAKE_DOCKER_DIR='{}' exec '{FAKE_DOCKER}' \"$@\"\n",
                dir.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        FakeDocker {
            dir: dir.to_path_buf(),
            bin: bin.display().to_string(),
        }
    }

    /// Every command it was given (its arguments), in order.
    pub fn calls(&self) -> Vec<Vec<String>> {
        std::fs::read_to_string(self.dir.join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    /// The files written into container `name`'s home, by path.
    pub fn files(&self, name: &str) -> serde_json::Map<String, Value> {
        let state: Value = serde_json::from_str(
            &std::fs::read_to_string(self.dir.join("state.json")).unwrap_or_else(|_| "{}".into()),
        )
        .unwrap();
        state["containers"][name]["files"]
            .as_object()
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_spacesd_port(&self, port: u16) {
        std::fs::write(self.dir.join("spacesd-port"), port.to_string()).unwrap();
    }

    /// Make `command` fail with `reason` from now on, or (None) work again.
    pub fn set_fail(&self, command: &str, reason: Option<&str>) {
        let f = self.dir.join(format!("fail-{command}"));
        match reason {
            Some(r) => std::fs::write(f, r).unwrap(),
            None => {
                let _ = std::fs::remove_file(f);
            }
        }
    }

    pub fn set_down(&self, down: bool) {
        let f = self.dir.join("down");
        if down {
            std::fs::write(f, "").unwrap();
        } else {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// A tool call the fake spacesd was given, with the bearer token and the MCP session it came with.
#[derive(Debug, Clone, PartialEq)]
pub struct SpacesdCall {
    pub tool: String,
    pub args: Value,
    pub token: String,
    pub session: Option<String>,
}

/// The fake's browser tab: where it is, and what was typed and clicked in it.
#[derive(Debug, Clone, Default)]
pub struct FakeBrowser {
    pub url: String,
    pub typed: Vec<(String, String)>,
    pub clicked: Vec<String>,
    /// `browser_type` into the password field refuses, saying what it was given.
    pub refuse_type: bool,
}

#[derive(Debug, Default)]
pub struct SpacesdState {
    pub calls: Vec<SpacesdCall>,
    pub listed: usize,
    pub sessions: HashSet<String>,
    pub opened: usize,
    pub browser: FakeBrowser,
}

/// The login form's refs, as `get_browser_state` gives a `dom_refs_v1` snapshot's.
pub fn login_refs() -> Value {
    json!([
        {"frame": "main", "label": null, "node": "label", "ref": "p1:0"},
        {"frame": "main", "label": "name=email id=email type=email", "node": "input", "ref": "p1:1"},
        {"frame": "main", "label": "name=pw id=pw type=password", "node": "input", "ref": "p1:3"},
        {"frame": "main", "label": "type=button", "node": "button", "ref": "p1:4"},
        {"frame": "main", "label": "type=submit", "node": "button", "ref": "p1:5"}
    ])
}

/// A one-pixel PNG.
pub const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn tools() -> Value {
    let look = json!({"readOnlyHint": true, "destructiveHint": false});
    let act = json!({"readOnlyHint": false, "destructiveHint": true});
    json!([
        {"name": "get_desktop_state", "description": "A screenshot of the whole desktop. And its windows.", "annotations": look,
         "inputSchema": {"type": "object", "properties": {"session": {"type": "string"}}}},
        {"name": "list_windows", "description": "Open windows.", "annotations": look,
         "inputSchema": {"type": "object", "properties": {"pid": {"type": "integer"}, "session": {"type": "string"}}}},
        {"name": "click", "description": "Click an element or a point.", "annotations": act,
         "inputSchema": {"type": "object", "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "pid": {"type": "integer"}}, "required": ["pid"]}},
        {"name": "create_space", "description": "Create a Cua Space.", "inputSchema": {"type": "object", "properties": {"name": {"type": "string"}}}}
    ])
}

fn on_login(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| u.path() == "/login")
}

fn ok(structured: Value, text: &str) -> Value {
    let mut sc = json!({"status": "ok"});
    if let (Some(o), Value::Object(more)) = (sc.as_object_mut(), structured) {
        o.extend(more);
    }
    json!({"content": [{"type": "text", "text": text}], "structuredContent": sc})
}

fn arg_text(args: &Value, key: &str) -> String {
    args[key].as_str().unwrap_or("").to_owned()
}

fn result_of(tool: &str, args: &Value, browser: &mut FakeBrowser) -> Value {
    match tool {
        "browser_prepare" => ok(json!({"prepared": true, "prepared_pid": 349}), "ok"),
        "get_browser_state" => {
            if !args["pid"].is_null() {
                return ok(
                    json!({"target_id": "bt-1", "tabs": [{"tab_id": "tab-1", "active": true, "url": browser.url}]}),
                    "ok",
                );
            }
            let refs = if on_login(&browser.url) {
                login_refs()
            } else {
                json!([])
            };
            ok(json!({"url": browser.url, "refs": refs}), "ok")
        }
        "browser_navigate" => {
            browser.url = arg_text(args, "url");
            ok(json!({"url": browser.url}), "ok")
        }
        "browser_type" => {
            let text = arg_text(args, "text");
            if browser.refuse_type && arg_text(args, "ref") == "p1:3" {
                return json!({"content": [{"type": "text", "text": format!("refused: could not type {text}")}],
                    "structuredContent": {"status": "refused", "effect": "refused"}, "isError": true});
            }
            browser.typed.push((arg_text(args, "ref"), text.clone()));
            ok(
                json!({}),
                &format!("typed {} char(s)", text.encode_utf16().count()),
            )
        }
        "browser_click" => {
            let r = arg_text(args, "ref");
            browser.clicked.push(r.clone());
            if r == "p1:5" && on_login(&browser.url) {
                let pw = browser
                    .typed
                    .iter()
                    .rev()
                    .find(|(r, _)| r == "p1:3")
                    .map(|(_, t)| t.clone())
                    .unwrap_or_default();
                let origin = url::Url::parse(&browser.url)
                    .unwrap()
                    .origin()
                    .ascii_serialization();
                // As a browser sends a GET form: application/x-www-form-urlencoded.
                let q: String = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("pw", &pw)
                    .finish();
                browser.url = format!("{origin}/done?{q}");
            }
            ok(json!({}), "clicked")
        }
        "get_desktop_state" => json!({
            "content": [
                {"type": "image", "data": PIXEL, "mimeType": "image/png"},
                {"type": "text", "text": "Desktop screenshot 1280x800\n- pid=226 window_id=7 \"Desktop\""}
            ],
            "structuredContent": {"screen_width": 1280, "screen_height": 800}
        }),
        "list_windows" => json!({
            "content": [{"type": "text", "text": "window_id=7 pid=226 \"Desktop\""}],
            "structuredContent": {"windows": [{"pid": 226, "window_id": 7}, {"pid": 349, "window_id": 9}]}
        }),
        "click" => json!({"content": [{"type": "text", "text": "clicked"}]}),
        other => {
            json!({"content": [{"type": "text", "text": format!("no tool {other}")}], "isError": true})
        }
    }
}

fn answer(status: u16, headers: &[(&str, &str)], body: impl Into<axum::body::Body>) -> Response {
    let mut r = Response::builder().status(StatusCode::from_u16(status).unwrap());
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.body(body.into()).unwrap()
}

fn handle(
    state: &Mutex<SpacesdState>,
    method: &Method,
    path: &str,
    headers: &HeaderMap,
    raw: &[u8],
) -> Response {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let auth = header("authorization").unwrap_or_default();
    if method == Method::GET && path == "/health" {
        return answer(204, &[], "");
    }
    // A viewer ticket, `v1.tick`, in a gRPC-Web frame.
    if method == Method::POST && path == "/cua.env.v1.SystemService/CreateViewerTicket" {
        let ticket = b"v1.tick";
        let mut message = vec![0x0a, ticket.len() as u8];
        message.extend_from_slice(ticket);
        let mut body = vec![0, 0, 0, 0, message.len() as u8];
        body.extend(message);
        return answer(200, &[("content-type", "application/grpc-web+proto")], body);
    }
    if method != Method::POST || path != "/mcp" {
        return answer(404, &[], "");
    }
    if !auth.starts_with("Bearer ") || auth.len() <= 7 {
        return answer(401, &[], "unauthorized");
    }
    let mut s = state.lock().unwrap();
    let session = header("mcp-session-id");
    if let Some(sess) = &session {
        if !s.sessions.contains(sess) {
            return answer(404, &[], "");
        }
        if header("mcp-protocol-version").is_none() {
            return answer(400, &[], "");
        }
    }
    let Ok(request) = serde_json::from_slice::<Value>(raw) else {
        return answer(400, &[], "");
    };
    let id = request.get("id").cloned();
    let Some(id) = id else {
        return answer(202, &[], "");
    };
    let rpc = request["method"].as_str().unwrap_or("");
    match rpc {
        "initialize" => {
            s.opened += 1;
            let opened = format!("mcp-fake-{}", s.opened);
            s.sessions.insert(opened.clone());
            let body = json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2025-06-18"}});
            answer(
                200,
                &[("content-type", "application/json"), ("mcp-session-id", &opened)],
                body.to_string(),
            )
        }
        "tools/list" => {
            s.listed += 1;
            let body = json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools()}});
            answer(200, &[("content-type", "application/json")], body.to_string())
        }
        "tools/call" => {
            let tool = request["params"]["name"].as_str().unwrap_or("").to_owned();
            let args = request["params"]
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            s.calls.push(SpacesdCall {
                tool: tool.clone(),
                args: args.clone(),
                token: auth[7..].to_owned(),
                session: session.clone(),
            });
            let result = result_of(&tool, &args, &mut s.browser);
            let body = json!({"jsonrpc": "2.0", "id": id, "result": result});
            answer(
                200,
                &[("content-type", "text/event-stream")],
                format!("event: message\ndata: {body}\n\n"),
            )
        }
        _ => {
            let body = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}});
            answer(200, &[("content-type", "application/json")], body.to_string())
        }
    }
}

/// A fake spacesd on 127.0.0.1, until it is dropped.
pub struct FakeSpacesd {
    pub port: u16,
    pub state: Arc<Mutex<SpacesdState>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeSpacesd {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeSpacesd {
    pub async fn start() -> FakeSpacesd {
        let state = Arc::new(Mutex::new(SpacesdState {
            browser: FakeBrowser {
                url: "about:blank".into(),
                ..FakeBrowser::default()
            },
            ..SpacesdState::default()
        }));
        let shared = state.clone();
        let app = axum::Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let shared = shared.clone();
                async move { handle(&shared, &method, uri.path(), &headers, &body).into_response() }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        FakeSpacesd { port, state, task }
    }

    pub fn calls(&self) -> Vec<SpacesdCall> {
        self.state.lock().unwrap().calls.clone()
    }

    pub fn browser(&self) -> FakeBrowser {
        self.state.lock().unwrap().browser.clone()
    }
}
