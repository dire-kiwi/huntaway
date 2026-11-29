//! A fake spacesd on 127.0.0.1 (packages/testing/src/fakeSpacesd.ts, in Rust): its health check, a viewer ticket, and
//! teleports (`cua.env.v1.TeleportService` over gRPC-Web, HE-49): `GetManifest` says it supports `chrome` and `firefox`
//! at bundle version 1; `ImportSession` gathers the chunks of each import (refusing an offset that isn't where the last
//! ended) and, on the committing chunk, checks the bundle's SHA-256 and keeps it in `teleports`; `WipeImport` records
//! the id in `wiped`, answering NOT_FOUND for one it never took. A call without a bearer token is refused
//! (UNAUTHENTICATED). It never touches a desktop. Anything else answers 404 (`/mcp` comes with the Spaces' tests).
//!
//! `refuse(rpc, status, message)` makes a teleport method refuse in its headers from then on.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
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
        let state = Arc::new(Mutex::new(FakeState::default()));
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
    StatusCode::NOT_FOUND.into_response()
}
