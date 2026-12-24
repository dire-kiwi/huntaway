//! The board's MCP servers over HTTP: `/api/mcp/<run>/<server>`, with the run's own secret. A call is answered as a
//! stream of events, so that a client whose connection broke, or whose board restarted, asks for the rest of it by the
//! id of the last event it has.

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::{Stream, StreamExt, stream};
use serde_json::{Value, json};

use super::calls::{self, Call};
use super::{Audience, INVALID_REQUEST, Message, PARSE_ERROR, SERVERS, answer, call_result, is_given, is_id, message, result, rpc_error, text_content};
use crate::app::App;
use crate::github::accounts::Account;
use crate::http::json as reply;
use crate::info;
use crate::platform::json;
use crate::platform::text::{secs, uuid};
use crate::platform::time;
use crate::plugins;

const RETRY_MS: u32 = 5000;
const KEEPALIVE: std::time::Duration = secs(20);
const MOST: usize = 32 << 20;

fn write_id(v: &Value) -> String {
    URL_SAFE_NO_PAD.encode(v.to_string())
}
fn read_id(s: &str) -> Option<Value> {
    json::from_slice(&URL_SAFE_NO_PAD.decode(s).ok()?).ok().filter(is_id)
}
/// What an event's id says: the call it is of, and how its client knows that.
#[derive(Clone, Debug, PartialEq)]
struct Event {
    server: String,
    call: String,
    id: Value,
    progress: Option<Value>,
}
impl Event {
    fn text(&self) -> String {
        let progress = self.progress.as_ref().map(|p| format!(".{}", write_id(p))).unwrap_or_default();
        format!("{}.{}.{}{progress}", self.server, self.call, write_id(&self.id))
    }
    fn parse(given: &str) -> Option<Self> {
        let parts: Vec<&str> = given.split('.').collect();
        let (server, call, id, progress) = match parts[..] {
            [server, call, id] => (server, call, id, None),
            [server, call, id, progress] => (server, call, id, Some(read_id(progress)?)),
            _ => return None,
        };
        Some(Self { server: server.into(), call: call.into(), id: read_id(id)?, progress })
    }
}

fn event(id: &str, message: &Value) -> String {
    format!("id: {id}\nevent: message\ndata: {message}\n\n")
}
/// The answer once it is there, and until then a sign every while that it is still coming.
fn events(of: &Event, done: impl Future<Output = Value> + Send + 'static) -> Response {
    let (id, progress) = (of.text(), of.progress.clone());
    let first = format!("id: {id}\nretry: {RETRY_MS}\ndata: \n\n");
    let last = {
        let id = id.clone();
        async move { (event(&id, &done.await), true) }
    };
    let ticks = stream::unfold(tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE), |mut every| async {
        every.tick().await;
        Some(((), every))
    });
    let still = ticks.map(move |()| match &progress {
        None => (": keepalive\n\n".to_owned(), false),
        Some(token) => {
            let params = json!({"progressToken": token, "progress": time::now_ms() / 1000});
            (event(&id, &json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": params})), false)
        }
    });
    let rest = stream::select(stream::once(last).boxed(), still.boxed());
    let body = until_last(stream::once(async { (first, false) }).chain(rest));
    let headers = [(header::CONTENT_TYPE, "text/event-stream"), (header::CACHE_CONTROL, "no-cache")];
    (headers, Body::from_stream(body.map(Ok::<_, std::convert::Infallible>))).into_response()
}
fn until_last(of: impl Stream<Item = (String, bool)> + Send + 'static) -> impl Stream<Item = String> + Send + 'static {
    stream::unfold(Some(of.boxed()), |rest| async {
        let mut rest = rest?;
        let (text, is_last) = rest.next().await?;
        Some((text, (!is_last).then_some(rest)))
    })
}

async fn run_call(app: App, call: Call, id: Value) -> Value {
    let server = call.server.clone();
    result(&id, call_result(calls::call(&app, call).await, &server))
}

/// Gives a client the rest of the call that it lost the connection of.
fn resume(app: &App, run: &str, server: &str, last: &str) -> Response {
    let unknown = || reply(StatusCode::NOT_FOUND, &rpc_error(&Value::Null, -32000, "unknown event id"));
    let Some(of) = Event::parse(last).filter(|e| e.server == server) else { return unknown() };
    info!("mcp", "run={run} reconnected for its {server} call {}", of.call);
    let id = of.id.clone();
    let failed = |why: String| events(&of, std::future::ready(result(&id, text_content(why, true))));
    match app.read(|t| calls::kept(t, &of.call)) {
        Err(e) => failed(format!("The board couldn't look up this call: {e}. Call it again.")),
        Ok(None) => failed("The board's server restarted before this call ran, so it wasn't run: call it again.".into()),
        Ok(Some(row)) if row.run_id != run => unknown(),
        Ok(Some(row)) => {
            let call = Call { id: of.call.clone(), run: run.into(), server: server.into(), tool: row.tool, args: row.args.read(), answer: None, from: None };
            events(&of, run_call(app.clone(), call, id))
        }
    }
}

pub async fn serve(State(app): State<App>, Path((run, server)): Path<(String, String)>, headers: HeaderMap, request: Request) -> Response {
    let nothing = || reply(StatusCode::NOT_FOUND, &json!({"error": "not found"}));
    let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let is_plugins = !SERVERS.contains_key(&server);
    if !text(header::AUTHORIZATION).strip_prefix("Bearer ").is_some_and(|secret| app.identity.is_run_secret(&run, secret)) {
        return reply(StatusCode::UNAUTHORIZED, &json!({"error": "unauthorized"}));
    }
    if is_plugins {
        plugins::ready(&app).await;
        if !plugins::serves(&app, &server) {
            return nothing();
        }
    }
    let Some(settings) = app.run_dir(&run).mcp_run() else { return reply(StatusCode::NOT_FOUND, &json!({"error": "unknown run"})) };
    if !is_given(&settings, &server) {
        return nothing();
    }
    let not_allowed = || {
        let mut response = reply(StatusCode::METHOD_NOT_ALLOWED, &rpc_error(&Value::Null, -32000, "Method not allowed"));
        response.headers_mut().insert(header::ALLOW, header::HeaderValue::from_static("POST"));
        response
    };
    if request.method() == Method::GET {
        return match headers.get("last-event-id").and_then(|v| v.to_str().ok()) {
            Some(last) => resume(&app, &run, &server, last),
            None => not_allowed(),
        };
    }
    if request.method() != Method::POST {
        return not_allowed();
    }
    let bad = |code: i64, why: &str| reply(StatusCode::BAD_REQUEST, &rpc_error(&Value::Null, code, why));
    let most = if is_plugins { plugins::most(&app, &server) } else { MOST };
    let body = axum::body::to_bytes(request.into_body(), most).await.ok();
    let Some(body) = body.and_then(|b| json::from_slice::<Value>(&b).ok()) else { return bad(PARSE_ERROR, "Parse error") };
    if body.is_array() {
        return bad(INVALID_REQUEST, "batches aren't supported");
    }
    let Message::Request { id, method, params } = message(&body) else { return StatusCode::ACCEPTED.into_response() };
    if method != "tools/call" {
        if is_plugins {
            return reply(StatusCode::OK, &plugins::answer(&app, &run, &server, (id, method, params)).await);
        }
        let account = settings.github_account.as_deref().and_then(Account::parse).map(|a| a.name());
        return reply(StatusCode::OK, &answer(&app, &run, &server, Audience::recorded(&settings), (id, method, params), account.as_deref()));
    }
    let progress = Some(params["_meta"]["progressToken"].clone()).filter(is_id);
    let of = Event { server: server.clone(), call: uuid(), id: id.clone(), progress };
    let tool = params["name"].as_str().unwrap_or_default().to_owned();
    let call = Call { id: of.call.clone(), run, server, tool, args: params["arguments"].clone(), answer: None, from: None };
    let done = run_call(app, call, id.clone());
    if text(header::ACCEPT).contains("text/event-stream") { events(&of, done) } else { reply(StatusCode::OK, &done.await) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_names_its_call() {
        let of = Event { server: "gh".into(), call: "a-b".into(), id: json!(7), progress: Some(json!("p.1")) };
        assert_eq!(Event::parse(&of.text()), Some(of.clone()));
        assert_eq!(Event::parse("gh.a-b"), None);
        assert_eq!(Event::parse("gh.a-b.!!"), None);
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_ends_its_stream() {
        let of = Event { server: "gh".into(), call: "c".into(), id: json!(1), progress: None };
        let slow = async {
            tokio::time::sleep(secs(30)).await;
            json!({"ok": true})
        };
        let body = axum::body::to_bytes(events(&of, slow).into_body(), MOST).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert_eq!(text, "id: gh.c.MQ\nretry: 5000\ndata: \n\n: keepalive\n\nid: gh.c.MQ\nevent: message\ndata: {\"ok\":true}\n\n");
    }
}
