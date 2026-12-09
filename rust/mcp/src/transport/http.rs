//! The board's MCP servers over HTTP, MCP's streamable HTTP transport (mcp/transport/http.ts;
//! docs/plan/inventory/03-mcp.md 2.2; docs/plan/05-protocol.md, Plain HTTP): `/api/mcp/<run id>/<server>` on the
//! host's internal URL, each run with a secret of its own as its bearer token (the store's `run_secret`), so a run can
//! only act as itself and never holds the board token. There are no sessions: each request stands alone.
//!
//! A call is answered as a server-sent event stream that starts with an event that has an id and no data (MCP's
//! priming event) and a `retry` time. If the stream breaks, as it does when this server restarts, Claude Code and Codex
//! reconnect with a GET that names that id (`Last-Event-ID`), and the call's answer comes on that stream instead: the
//! id names the call in `mcp_calls`, which carries on as at-most-once has it. A call with a progress token gets a
//! progress notification when its stream opens and every 20 seconds after (Claude Code drops a call 90 seconds after
//! its connection broke unless it has had progress since); one without gets a comment.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::Response;
use futures_util::StreamExt;
use huntaway_platform::identity::same_secret;
use huntaway_protocol::json_text;
use huntaway_shared::gh::{account_name, parse_account};
use serde_json::{Value, json};

use crate::calls::{CallInput, ToolCalls};
use crate::jsonrpc::{
    INVALID_REQUEST, Incoming, PARSE_ERROR, RpcId, call_params, call_result, read_message,
    rpc_error, rpc_result, tool_error,
};
use crate::tool::{Audience, BOARD_SERVER, is_server_name};

/// How long a client waits before it reconnects to a call's broken stream, in ms.
pub const RETRY_MS: u64 = 5000;

/// A progress notification (or a comment) on a call's stream this often.
pub const KEEPALIVE: Duration = Duration::from_secs(20);

/// The largest request a server takes.
pub const BODY_LIMIT: usize = 32 * 1024 * 1024;

/// What the routes need: the dispatcher, and the board token the runs' secrets are made from.
pub struct Http {
    pub calls: Arc<ToolCalls>,
    pub token: String,
}

/// `POST|GET|DELETE /api/mcp/<run id>/<server>`; any other method there is no route, as any other `/api` path.
pub fn router(state: Arc<Http>) -> Router {
    // Every method comes to `serve`, which answers the others as no route (axum's own fallback would add `Allow`).
    Router::new()
        .route("/api/mcp/{run}/{server}", axum::routing::any(serve))
        .with_state(state)
}

fn no_route(request: &Request) -> Response {
    let url = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    json_response(
        StatusCode::NOT_FOUND,
        &json!({ "error": format!("no such API route: {} {url}", request.method()) }),
        None,
    )
}

fn json_response(status: StatusCode, body: &Value, allow: Option<&'static str>) -> Response {
    let mut r = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(a) = allow {
        r = r.header(header::ALLOW, a);
    }
    r.body(Body::from(crate::js::stringify(body)))
        .expect("a JSON answer")
}

fn not_found() -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        &json!({ "error": "not found" }),
        None,
    )
}

fn not_allowed() -> Response {
    json_response(
        StatusCode::METHOD_NOT_ALLOWED,
        &rpc_error(&Value::Null, -32000, "Method not allowed"),
        Some("POST"),
    )
}

fn unknown_event() -> Response {
    json_response(
        StatusCode::NOT_FOUND,
        &rpc_error(&Value::Null, -32000, "unknown event id"),
        None,
    )
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding (effect's `Base64Url.encode`).
pub fn b64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..=chunk.len() {
            out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// Base64url, padded or not; None if it isn't.
pub fn unb64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    if text.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::new();
    let mut n: u32 = 0;
    let mut bits = 0;
    for c in text.bytes() {
        let v = B64.iter().position(|b| *b == c)? as u32;
        n = n << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits & 0xff) as u8);
        }
    }
    Some(out)
}

fn b64_json(v: &Value) -> String {
    b64(crate::js::stringify(v).as_bytes())
}

/// A call's stream's event id: its server, its call, the request's JSON-RPC id, and its progress token if it has one.
pub fn event_id(server: &str, call: &str, rpc_id: &RpcId, progress: Option<&RpcId>) -> String {
    let mut id = format!("{server}.{call}.{}", b64_json(rpc_id));
    if let Some(p) = progress {
        id.push('.');
        id.push_str(&b64_json(p));
    }
    id
}

/// What an event id names (`server.call.rpcId[.progress]`), if it is one.
#[derive(Debug, Clone, PartialEq)]
pub struct EventId {
    pub server: String,
    pub call: String,
    pub rpc_id: RpcId,
    pub progress: Option<RpcId>,
}

fn is_part(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn parse_event_id(id: &str) -> Option<EventId> {
    let parts: Vec<&str> = id.split('.').collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let server = parts[0];
    let first = server.as_bytes().first()?;
    if !first.is_ascii_lowercase()
        || !server
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return None;
    }
    if parts[1].is_empty() || !parts[1..].iter().all(|p| is_part(p)) {
        return None;
    }
    let json = |p: &str| -> Option<Value> {
        let v: Value = serde_json::from_slice(&unb64(p)?).ok()?;
        (v.is_string() || v.is_number()).then_some(v)
    };
    let rpc_id = json(parts[2])?;
    let progress = match parts.get(3) {
        Some(p) => Some(json(p)?),
        None => None,
    };
    Some(EventId {
        server: server.to_owned(),
        call: parts[1].to_owned(),
        rpc_id,
        progress,
    })
}

/// One server-sent event carrying a JSON-RPC message.
fn message_event(event: &str, message: &Value) -> String {
    format!(
        "id: {event}\nevent: message\ndata: {}\n\n",
        crate::js::stringify(message)
    )
}

/// Answer a call: on an event stream if the client takes one (both CLIs do), else as JSON once it is done. The call
/// runs in the dispatcher's own task: a client that goes away leaves it running.
async fn reply(
    stream: bool,
    event: String,
    progress: Option<RpcId>,
    answer: impl std::future::Future<Output = Value> + Send + 'static,
) -> Response {
    if !stream {
        return json_response(StatusCode::OK, &answer.await, None);
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        let tick = || match &progress {
            None => ": keepalive\n\n".to_owned(),
            Some(token) => {
                // Its value only has to grow, across a restart too.
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                message_event(
                    &event,
                    &json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/progress",
                        "params": { "progressToken": token, "progress": now },
                    }),
                )
            }
        };
        // The priming event, and a tick at once (`Stream.tick`'s first), then one every `KEEPALIVE`.
        let prime = format!("id: {event}\nretry: {RETRY_MS}\ndata: \n\n");
        if tx.send(prime).is_err() || tx.send(tick()).is_err() {
            return;
        }
        let start = tokio::time::Instant::now() + KEEPALIVE;
        let mut ticks = tokio::time::interval_at(start, KEEPALIVE);
        tokio::pin!(answer);
        loop {
            tokio::select! {
                biased;
                _ = ticks.tick() => {
                    if tx.send(tick()).is_err() {
                        return;
                    }
                }
                response = &mut answer => {
                    let _ = tx.send(message_event(&event, &response));
                    return;
                }
            }
        }
    });
    let body = tokio_stream_from(rx).map(|s| Ok::<_, std::convert::Infallible>(Bytes::from(s)));
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from_stream(body))
        .expect("an event stream")
}

fn tokio_stream_from(
    rx: tokio::sync::mpsc::UnboundedReceiver<String>,
) -> impl futures_util::Stream<Item = String> {
    futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|s| (s, rx)) })
}

/// The board's call, as a `tools/call` answer.
async fn board(calls: Arc<ToolCalls>, input: CallInput, rpc_id: RpcId) -> Value {
    let server = input.server.clone();
    let result = calls.call(input).await;
    rpc_result(&rpc_id, call_result(&result, &server))
}

/// A call over HTTP: answered on its request, not on the run's input.
fn http_call(call: String, run: &str, server: &str, tool: String, args: Value) -> CallInput {
    CallInput {
        call_id: call,
        run: run.to_owned(),
        server: server.to_owned(),
        tool,
        args,
        answer: None,
    }
}

/// A client reconnecting for a call's answer (its stream broke): the call's answer comes on this stream.
async fn resume(state: &Http, run: &str, server: &str, last: &str) -> Response {
    let Some(event) = parse_event_id(last).filter(|e| e.server == server) else {
        return unknown_event();
    };
    tracing::info!("run={run} reconnected for its {server} call {}", event.call);
    let found = state.calls.repo().find(&event.call);
    let answered = |text: String| {
        let id = event.rpc_id.clone();
        async move { rpc_result(&id, tool_error(&text)) }
    };
    let row = match found {
        Err(e) => {
            let text = format!("The board couldn't look up this call: {e}. Call it again.");
            return reply(
                true,
                last.to_owned(),
                event.progress.clone(),
                answered(text),
            )
            .await;
        }
        Ok(row) => row,
    };
    match row {
        Some(row) if row.run_id != run => unknown_event(),
        // Not recorded, so it never ran: the server stopped before it got to it.
        None => {
            let text = "The board's server restarted before this call ran, so it wasn't run: call it again.".to_owned();
            reply(
                true,
                last.to_owned(),
                event.progress.clone(),
                answered(text),
            )
            .await
        }
        Some(row) => {
            let args = json_text::from_str(&row.args).unwrap_or(Value::Null);
            let input = http_call(event.call.clone(), run, server, row.tool, args);
            let answer = board(state.calls.clone(), input, event.rpc_id.clone());
            reply(true, last.to_owned(), event.progress.clone(), answer).await
        }
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v: &HeaderValue| v.to_str().ok())
}

async fn serve(
    State(state): State<Arc<Http>>,
    Path((run, server)): Path<(String, String)>,
    request: Request,
) -> Response {
    if ![Method::POST, Method::GET, Method::DELETE].contains(request.method()) {
        return no_route(&request);
    }
    let servers = state.calls.servers();
    if !is_server_name(&server) || !servers.known(&server) {
        return not_found();
    }
    let headers = request.headers().clone();
    let authorised = header_str(&headers, "authorization")
        .and_then(|a| a.strip_prefix("Bearer "))
        .is_some_and(|given| {
            same_secret(
                given,
                &huntaway_store::datadir::identity::run_secret(&state.token, &run),
            )
        });
    if !authorised {
        return json_response(
            StatusCode::UNAUTHORIZED,
            &json!({ "error": "unauthorized" }),
            None,
        );
    }
    let Some(settings) = state.calls.dirs().folder(&run).mcp_run() else {
        return json_response(
            StatusCode::NOT_FOUND,
            &json!({ "error": "unknown run" }),
            None,
        );
    };
    // Its board tools are answered on its own output; and only a run launched with the desktop server has it, or with
    // the spaces or browser server (the run's secret is its gh server's too).
    if (settings.in_process && server == BOARD_SERVER)
        || (!settings.desktop && server == "desktop")
        || (!settings.spaces && server == "spaces")
        || (!settings.browser && server == "browser")
    {
        return not_found();
    }
    if request.method() == Method::GET {
        // No stream of the server's own: it sends nothing but answers.
        return match header_str(&headers, "last-event-id") {
            None => not_allowed(),
            Some(last) => resume(&state, &run, &server, last).await,
        };
    }
    if request.method() != Method::POST {
        return not_allowed();
    }
    // A plugin's server takes as large a request as it says (a publish with images), the board's own BODY_LIMIT.
    let limit = servers.max_request_bytes(&server).unwrap_or(BODY_LIMIT);
    let body = match axum::body::to_bytes(request.into_body(), limit).await {
        Ok(b) => b,
        Err(_) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &rpc_error(&Value::Null, PARSE_ERROR, "Parse error"),
                None,
            );
        }
    };
    // As the TypeScript reads it, but no deeper than any client's request: a call whose arguments have half an emoji is
    // one to answer.
    let Ok(body) = json_text::from_str_shallow::<Value>(&json_text::text_of(&body)) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            &rpc_error(&Value::Null, PARSE_ERROR, "Parse error"),
            None,
        );
    };
    if body.is_array() {
        return json_response(
            StatusCode::BAD_REQUEST,
            &rpc_error(&Value::Null, INVALID_REQUEST, "batches aren't supported"),
            None,
        );
    }
    // Notifications (`initialized`, `cancelled`) and responses get no answer.
    let Incoming::Request { id, method, params } = read_message(&body) else {
        return Response::builder()
            .status(StatusCode::ACCEPTED)
            .body(Body::empty())
            .expect("202");
    };
    if method.is_empty() {
        return Response::builder()
            .status(StatusCode::ACCEPTED)
            .body(Body::empty())
            .expect("202");
    }
    if method != "tools/call" {
        let account = settings
            .github_account
            .as_deref()
            .and_then(parse_account)
            .map(|a| account_name(&a));
        let answer = servers
            .answer_for(
                &server,
                Audience::recorded(&settings),
                &id,
                &method,
                &params,
                account.as_deref(),
                &run,
            )
            .await;
        return json_response(StatusCode::OK, &answer, None);
    }
    let call = uuid::Uuid::new_v4().to_string();
    let p = call_params(&params);
    let event = event_id(&server, &call, &id, p.progress_token.as_ref());
    let stream = header_str(&headers, "accept")
        .unwrap_or("")
        .contains("text/event-stream");
    let input = http_call(call, &run, &server, p.name, p.args);
    let answer = board(state.calls.clone(), input, id);
    reply(stream, event, p.progress_token, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_ids_name_the_call() {
        assert_eq!(b64(b"9"), "OQ");
        assert_eq!(b64(b"hello?"), "aGVsbG8_");
        assert_eq!(unb64("aGVsbG8_").unwrap(), b"hello?");
        assert_eq!(unb64("Zm8=").unwrap(), b"fo");
        let id = event_id("huntaway", "c-1", &json!(7), Some(&json!("t")));
        assert_eq!(
            parse_event_id(&id),
            Some(EventId {
                server: "huntaway".into(),
                call: "c-1".into(),
                rpc_id: json!(7),
                progress: Some(json!("t"))
            })
        );
        assert_eq!(parse_event_id("huntaway.c0.OQ").unwrap().rpc_id, json!(9));
        for bad in [
            "nonsense",
            "Huntaway.c.OQ",
            "huntaway..OQ",
            "huntaway.c.e30",
            "huntaway.c.OQ.x.y",
        ] {
            assert_eq!(parse_event_id(bad), None, "{bad}");
        }
    }
}
