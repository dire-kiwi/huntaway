//! A fake spacesd on 127.0.0.1 (packages/testing/src/fakeSpacesd.ts, in Rust): its health check, a viewer ticket, and
//! teleports (`cua.env.v1.TeleportService` over gRPC-Web, HE-49): `GetManifest` says it supports `chrome` and `firefox`
//! at bundle version 1; `ImportSession` gathers the chunks of each import (refusing an offset that isn't where the last
//! ended) and, on the committing chunk, checks the bundle's SHA-256 and keeps it in `teleports`; `WipeImport` records
//! the id in `wiped`, answering NOT_FOUND for one it never took. A call without a bearer token is refused
//! (UNAUTHENTICATED). And its `POST /mcp` (HE-37): Cua Driver with a few of its tools, the ones that only look saying
//! so, one of spacesd's own Spaces tools (which the board hides), and one scripted browser tab (HE-48: a page whose
//! path is `/login` shows a login form; clicking submit sends it by GET, so the address after has the password in it).
//! It never touches a desktop. Anything else answers 404.
//!
//! `refuse(rpc, status, message)` makes a teleport method refuse in its headers from then on.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// A teleport the fake took: the import's id, the app, the whole bundle and its self-wipe time (0: none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeTeleport {
    pub import_id: String,
    pub app: String,
    pub bundle: Vec<u8>,
    pub expires_at_ms: u64,
}

/// What the fake holds, which a test reads and changes.
#[derive(Debug, Default)]
pub struct FakeState {
    /// The teleports committed, in order.
    pub teleports: Vec<FakeTeleport>,
    /// The imports wiped (`WipeImport`), in order.
    pub wiped: Vec<String>,
    /// Every request's method and path, in order.
    pub asked: Vec<String>,
    /// Teleport methods (`GetManifest`, `ImportSession`, `WipeImport`) to refuse, with their status and message.
    pub refusing: HashMap<String, (u32, String)>,
    /// Imports being received: their app and the bytes so far.
    importing: HashMap<String, (String, Vec<u8>)>,
    /// What `/mcp` was given and holds.
    pub mcp: McpState,
}

pub struct FakeSpacesd {
    pub port: u16,
    pub state: Arc<Mutex<FakeState>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for FakeSpacesd {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl FakeSpacesd {
    /// A fake spacesd on a free port of 127.0.0.1, for as long as it is kept.
    pub async fn start() -> FakeSpacesd {
        let mut fresh = FakeState::default();
        fresh.mcp.browser.url = "about:blank".into();
        let state = Arc::new(Mutex::new(fresh));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let held = state.clone();
        let app = axum::Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
                let state = held.clone();
                async move { answer(&state, &method, &uri, &headers, &body) }
            },
        );
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        FakeSpacesd {
            port,
            state,
            server,
        }
    }

    pub fn teleports(&self) -> Vec<FakeTeleport> {
        self.state.lock().unwrap().teleports.clone()
    }

    pub fn wiped(&self) -> Vec<String> {
        self.state.lock().unwrap().wiped.clone()
    }

    /// The tool calls `/mcp` was given, in order.
    pub fn calls(&self) -> Vec<SpacesdCall> {
        self.state.lock().unwrap().mcp.calls.clone()
    }

    /// Its browser tab.
    pub fn browser(&self) -> FakeBrowser {
        self.state.lock().unwrap().mcp.browser.clone()
    }

    /// The requests it was asked, as `<METHOD> <path>`.
    pub fn asked(&self) -> Vec<String> {
        self.state.lock().unwrap().asked.clone()
    }

    /// Make teleport method `rpc` refuse with `status` and `message` (in the headers) from now on.
    pub fn refuse(&self, rpc: &str, status: u32, message: &str) {
        self.state
            .lock()
            .unwrap()
            .refusing
            .insert(rpc.into(), (status, message.into()));
    }
}

// ---- protobuf, enough for the teleport's messages ----

enum Field {
    Int(u64),
    Bytes(Vec<u8>),
}

fn proto_fields(b: &[u8]) -> HashMap<u64, Field> {
    let mut out = HashMap::new();
    let mut i = 0usize;
    let varint = |i: &mut usize| {
        let mut v = 0u64;
        let mut shift = 0;
        while let Some(&x) = b.get(*i) {
            *i += 1;
            v |= ((x & 0x7f) as u64) << shift;
            shift += 7;
            if x < 0x80 {
                break;
            }
        }
        v
    };
    while i < b.len() {
        let key = varint(&mut i);
        let no = key / 8;
        match key % 8 {
            0 => {
                let v = varint(&mut i);
                out.insert(no, Field::Int(v));
            }
            2 => {
                let len = varint(&mut i) as usize;
                let end = (i + len).min(b.len());
                out.insert(no, Field::Bytes(b[i..end].to_vec()));
                i = end;
            }
            _ => break,
        }
    }
    out
}

fn text_of(f: Option<&Field>) -> String {
    match f {
        Some(Field::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

fn int_of(f: Option<&Field>) -> u64 {
    match f {
        Some(Field::Int(n)) => *n,
        _ => 0,
    }
}

fn pb_varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while v >= 0x80 {
        out.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
    out
}

fn pb_text(no: u64, s: &str) -> Vec<u8> {
    [
        pb_varint(no * 8 + 2),
        pb_varint(s.len() as u64),
        s.as_bytes().to_vec(),
    ]
    .concat()
}

fn pb_message(no: u64, m: &[u8]) -> Vec<u8> {
    [pb_varint(no * 8 + 2), pb_varint(m.len() as u64), m.to_vec()].concat()
}

const GRPC: &str = "application/grpc-web+proto";

/// A gRPC-Web answer: one data frame, then trailers with grpc-status 0.
fn grpc_answer(message: &[u8]) -> Response {
    let trailer = b"grpc-status: 0\r\n";
    let mut body = vec![0u8];
    body.extend((message.len() as u32).to_be_bytes());
    body.extend_from_slice(message);
    body.push(0x80);
    body.extend((trailer.len() as u32).to_be_bytes());
    body.extend_from_slice(trailer);
    ([("content-type", GRPC)], body).into_response()
}

/// `encodeURIComponent`, for the refusal's message.
fn uri_component(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A gRPC-Web refusal, in the headers.
fn grpc_refusal(status: u32, message: &str) -> Response {
    (
        [
            ("content-type", GRPC.to_owned()),
            ("grpc-status", status.to_string()),
            ("grpc-message", uri_component(message)),
        ],
        Vec::<u8>::new(),
    )
        .into_response()
}

fn teleport(state: &Mutex<FakeState>, rpc: &str, raw: &[u8]) -> Response {
    let mut s = state.lock().unwrap();
    if let Some((status, message)) = s.refusing.get(rpc).cloned() {
        return grpc_refusal(status, &message);
    }
    let f = proto_fields(raw.get(5..).unwrap_or(&[]));
    match rpc {
        "GetManifest" => {
            let app = text_of(f.get(&1));
            let supported = app == "chrome" || app == "firefox";
            let m = [
                vec![8, supported as u8, 40, 1],
                pb_text(7, "chrome"),
                pb_text(7, "firefox"),
            ]
            .concat();
            grpc_answer(&m)
        }
        "ImportSession" => {
            let id = text_of(f.get(&1));
            let offset = int_of(f.get(&4));
            let data = match f.get(&5) {
                Some(Field::Bytes(b)) => b.clone(),
                _ => Vec::new(),
            };
            let app = text_of(f.get(&2));
            let held = s.importing.entry(id.clone()).or_insert((app, Vec::new()));
            if offset != held.1.len() as u64 {
                let had = held.1.len();
                return grpc_refusal(9, &format!("offset {offset} isn't {had}"));
            }
            held.1.extend(data);
            let received = held.1.len() as u64;
            if int_of(f.get(&6)) != 1 {
                return grpc_answer(&[vec![8], pb_varint(received)].concat());
            }
            let (app, bundle) = s.importing.remove(&id).unwrap_or_default();
            let sum: String = Sha256::digest(&bundle)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if sum != text_of(f.get(&7)) {
                return grpc_refusal(9, "bundle sha256 doesn't match");
            }
            let expires_at_ms = match f.get(&8) {
                Some(Field::Bytes(o)) => int_of(proto_fields(o).get(&4)),
                _ => 0,
            };
            s.teleports.push(FakeTeleport {
                import_id: id,
                app,
                bundle,
                expires_at_ms,
            });
            let result = [pb_text(1, "cookies.json"), pb_text(1, "localstorage.json")].concat();
            grpc_answer(&[vec![8], pb_varint(received), pb_message(3, &result)].concat())
        }
        "WipeImport" => {
            let id = text_of(f.get(&1));
            if !s.teleports.iter().any(|t| t.import_id == id) || s.wiped.contains(&id) {
                return grpc_refusal(5, &format!("no import {id}"));
            }
            s.wiped.push(id.clone());
            grpc_answer(&pb_text(1, &id))
        }
        other => grpc_refusal(12, &format!("no method {other}")),
    }
}

fn answer(
    state: &Mutex<FakeState>,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    let path = uri.path();
    state.lock().unwrap().asked.push(format!("{method} {path}"));
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let bearer = auth.starts_with("Bearer ") && auth.len() > 7;
    if method == Method::GET && path == "/health" {
        return StatusCode::NO_CONTENT.into_response();
    }
    // A viewer ticket, `v1.tick`, in a gRPC-Web frame.
    if method == Method::POST && path == "/cua.env.v1.SystemService/CreateViewerTicket" {
        let ticket = b"v1.tick";
        let mut message = vec![0x0a, ticket.len() as u8];
        message.extend_from_slice(ticket);
        let mut out = vec![0u8, 0, 0, 0, message.len() as u8];
        out.extend(message);
        return ([("content-type", GRPC)], out).into_response();
    }
    if method == Method::POST
        && let Some(rpc) = path.strip_prefix("/cua.env.v1.TeleportService/")
    {
        if !bearer {
            return grpc_refusal(16, "unauthenticated");
        }
        return teleport(state, rpc, body);
    }
    if method == Method::POST && path == "/mcp" {
        return mcp(state, headers, body);
    }
    StatusCode::NOT_FOUND.into_response()
}

// ---- `/mcp`: Cua Driver ----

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
pub struct McpState {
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

fn reply(status: u16, headers: &[(&str, &str)], body: impl Into<axum::body::Body>) -> Response {
    let mut r = Response::builder().status(StatusCode::from_u16(status).unwrap());
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.body(body.into()).unwrap()
}

/// `POST /mcp`: Cua Driver over streamable-HTTP MCP, as spacesd serves it. As spacesd does, it opens an MCP session on
/// `initialize`, answers 404 for one it doesn't know and 400 for one without `mcp-protocol-version`, and answers a
/// request without a session too. `tools/list` is JSON, `tools/call` an event stream.
fn mcp(state: &Mutex<FakeState>, headers: &HeaderMap, raw: &[u8]) -> Response {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let auth = header("authorization").unwrap_or_default();
    if !auth.starts_with("Bearer ") || auth.len() <= 7 {
        return reply(401, &[], "unauthorized");
    }
    let mut guard = state.lock().unwrap();
    let s = &mut guard.mcp;
    let session = header("mcp-session-id");
    if let Some(sess) = &session {
        if !s.sessions.contains(sess) {
            return reply(404, &[], "");
        }
        if header("mcp-protocol-version").is_none() {
            return reply(400, &[], "");
        }
    }
    let Ok(request) = serde_json::from_slice::<Value>(raw) else {
        return reply(400, &[], "");
    };
    let id = request.get("id").cloned();
    let Some(id) = id else {
        return reply(202, &[], "");
    };
    let rpc = request["method"].as_str().unwrap_or("");
    match rpc {
        "initialize" => {
            s.opened += 1;
            let opened = format!("mcp-fake-{}", s.opened);
            s.sessions.insert(opened.clone());
            let body =
                json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": "2025-06-18"}});
            reply(
                200,
                &[
                    ("content-type", "application/json"),
                    ("mcp-session-id", &opened),
                ],
                body.to_string(),
            )
        }
        "tools/list" => {
            s.listed += 1;
            let body = json!({"jsonrpc": "2.0", "id": id, "result": {"tools": tools()}});
            reply(
                200,
                &[("content-type", "application/json")],
                body.to_string(),
            )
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
            reply(
                200,
                &[("content-type", "text/event-stream")],
                format!("event: message\ndata: {body}\n\n"),
            )
        }
        _ => {
            let body = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "method not found"}});
            reply(
                200,
                &[("content-type", "application/json")],
                body.to_string(),
            )
        }
    }
}
