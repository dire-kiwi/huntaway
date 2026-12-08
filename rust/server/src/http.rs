//! The HTTP edge (apps/server/src/Main.ts `RoutesLive`, http/routes.ts; docs/plan/05-protocol.md, Plain HTTP): RPC
//! over a websocket and over HTTP POST on `/api/rpc`, `GET /api/health`, a JSON 404 for any other `/api` path, the
//! built UI for everything else; an automation's webhook on `POST /api/hooks/<id>/<token>`; a task's terminal on
//! `GET /api/terminal/<ticket>`, its browser on `GET /api/browser/<ticket>`; a language server on `GET /api/lsp/<ticket>`; CORS open (`HttpRouter.cors({ maxAge: 86400 })`), and a request body over 16 MiB
//! answered 413.

use std::sync::Arc;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, FromRequestParts, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use huntaway_machine::terminal::{Attach, Incoming, Outgoing, TerminalError, TerminalSize};
use huntaway_protocol::envelope::FromServer;
use huntaway_protocol::json_text;
use huntaway_protocol::ndjson::{MAX_LINE, NdjsonError, Parser};
use tokio::sync::mpsc;

use crate::rpc::{Client, Server};

/// The largest request body read (`MAX_BODY` in routes.ts): an attachment's 10 MiB as base64 in one RPC, with room.
pub const MAX_BODY: usize = 16 * 1024 * 1024;

/// The edge without the areas' own routes (the tests').
pub fn router(server: Arc<Server>) -> Router {
    router_with(server, Router::new())
}

/// A read-only rehearsal's edge (`ReadOnlyRoutes`, R9.4): the RPC, the health and the UI. No webhook, MCP, hook, OTLP,
/// relay, link-stream or terminal path.
pub fn read_only_router(server: Arc<Server>) -> Router {
    Router::new()
        .route("/api/health", axum::routing::get(health))
        .route("/api/rpc", axum::routing::get(rpc_socket).post(rpc_http))
        .route("/api/rpc/", axum::routing::get(rpc_socket).post(rpc_http))
        .route("/api", axum::routing::any(api_not_found))
        .route("/api/{*rest}", axum::routing::any(api_not_found))
        .fallback(ui)
        .with_state(server)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(cors))
}

/// The edge, with the areas' own routes (`areas`: the MCP servers' `/api/mcp/<run>/<server>`) beside the RPC's.
pub fn router_with(server: Arc<Server>, areas: Router) -> Router {
    Router::new()
        .route("/api/health", axum::routing::get(health))
        .route("/api/rpc", axum::routing::get(rpc_socket).post(rpc_http))
        .route("/api/rpc/", axum::routing::get(rpc_socket).post(rpc_http))
        .route(
            "/api/terminal/{ticket}",
            axum::routing::get(terminal_socket),
        )
        .route("/api/browser/{ticket}", axum::routing::get(browser_socket))
        .route(
            "/api/spaces/v/{ticket}/",
            axum::routing::any(crate::spaces_relay::relay),
        )
        .route(
            "/api/spaces/v/{ticket}/{*rest}",
            axum::routing::any(crate::spaces_relay::relay),
        )
        .route("/api/hooks/{id}/{token}", axum::routing::post(webhook))
        .route("/api/lsp/{ticket}", axum::routing::get(lsp_socket))
        .route(
            "/api/relay/{ticket}",
            axum::routing::get(crate::hosts_routes::relay_socket),
        )
        .route(
            "/api/link/stream/{id}",
            axum::routing::get(crate::hosts_routes::link_stream),
        )
        .route("/api/otlp/{run}/v1/{signal}", axum::routing::post(otlp))
        .route("/api", axum::routing::any(api_not_found))
        .route("/api/{*rest}", axum::routing::any(api_not_found))
        .fallback(ui)
        .with_state(server)
        .merge(areas)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn(cors))
}

fn json(status: StatusCode, body: String) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .expect("a JSON answer")
}

/// `POST /api/otlp/<run>/v1/(logs|metrics|traces)` (http/otlp.ts): a run's agent's own OpenTelemetry, with the run's own
/// secret as its bearer token, so a run can only send as itself. Only OTLP/JSON, at most 4 MiB gzipped or not. Metrics
/// and traces are taken and dropped; a log request's records become `agent_events` rows of the run's task.
async fn otlp(
    State(server): State<Arc<Server>>,
    axum::extract::Path((run, signal)): axum::extract::Path<(String, String)>,
    request: Request,
) -> Response {
    use huntaway_platform::telemetry::otlp::{OTLP_MAX_BODY, map_request};
    use std::io::Read as _;
    let error = |status: StatusCode, why: &str| json(status, format!("{{\"error\":\"{why}\"}}"));
    if !matches!(signal.as_str(), "logs" | "metrics" | "traces") {
        return error(StatusCode::NOT_FOUND, "not found");
    }
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let authorised = given.is_some_and(|g| {
        huntaway_platform::identity::same_secret(&server.identity.run_secret(&run), g)
    });
    if !authorised {
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let has = |headers: &axum::http::HeaderMap, name: header::HeaderName, what: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains(what))
    };
    if !has(request.headers(), header::CONTENT_TYPE, "json") {
        return error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "only OTLP/JSON is taken",
        );
    }
    let gzipped = has(request.headers(), header::CONTENT_ENCODING, "gzip");
    let Ok(raw) = axum::body::to_bytes(request.into_body(), OTLP_MAX_BODY).await else {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "over 4 MB");
    };
    let body = if gzipped {
        let mut out = Vec::new();
        let read = flate2::read::GzDecoder::new(raw.as_ref())
            .take(OTLP_MAX_BODY as u64 + 1)
            .read_to_end(&mut out);
        if read.is_err() || out.len() > OTLP_MAX_BODY {
            return error(StatusCode::PAYLOAD_TOO_LARGE, "over 4 MB");
        }
        out
    } else {
        raw.to_vec()
    };
    if signal != "logs" {
        return json(StatusCode::OK, "{}".into());
    }
    let Ok(value) = json_text::from_str_shallow::<serde_json::Value>(&json_text::text_of(&body))
    else {
        return error(StatusCode::BAD_REQUEST, "not JSON");
    };
    let now = huntaway_store::columns::now_timestamp();
    let telemetry = server.telemetry.clone();
    let rows = map_request(&value, &now);
    let _ = tokio::task::spawn_blocking(move || telemetry.agent_events(&run, rows)).await;
    json(StatusCode::OK, "{}".into())
}

/// `POST /api/hooks/<id>/<token>` (http/webhooks.ts): an automation's webhook, with no board token (the token in the
/// path is the automation's own). Bodies over 1 MiB get a 413.
async fn webhook(
    State(server): State<Arc<Server>>,
    axum::extract::Path((id, token)): axum::extract::Path<(String, String)>,
    request: Request,
) -> Response {
    use huntaway_flow::automations::model::MAX_BODY as MAX_HOOK_BODY;
    let query = request.uri().query().map(str::to_owned);
    let headers = header_pairs(request.headers());
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_HOOK_BODY).await else {
        return json(
            StatusCode::PAYLOAD_TOO_LARGE,
            serde_json::json!({ "error": format!("the body is over {MAX_HOOK_BODY} bytes") })
                .to_string(),
        );
    };
    let answer = server
        .automations()
        .deliver(&id, &token, &headers, query.as_deref(), &body)
        .await;
    json(
        StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        answer.body.to_string(),
    )
}

/// `GET /api/health`, with no token.
async fn health(State(server): State<Arc<Server>>) -> Response {
    let body = serde_json::to_string(&server.about.health.route()).expect("health always encodes");
    json(StatusCode::OK, body)
}

/// Anything else under `/api` is not a route: a JSON 404, never the UI.
async fn api_not_found(request: Request) -> Response {
    let url = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str())
        .unwrap_or("/");
    let body =
        serde_json::json!({ "error": format!("no such API route: {} {url}", request.method()) });
    json(StatusCode::NOT_FOUND, body.to_string())
}

/// R7.13: a plugin's route, `/plugins/<id><path>` (http/plugins.ts), answered by the plugin host. A route is the
/// board's unless it says it's public: it then needs the board token as its bearer token.
async fn plugin_route(
    server: &Arc<Server>,
    plugins: &huntaway_mcp::plugins::Plugins,
    matched: huntaway_mcp::plugins::Matched,
    request: Request,
) -> Response {
    let path = request.uri().path().to_owned();
    if matched.route.auth != "public" {
        let given = huntaway_protocol::session::bearer(
            request
                .headers()
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok()),
        );
        if !given
            .is_some_and(|t| huntaway_platform::identity::same_secret(t, &server.identity.token))
        {
            return json(
                StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": "unauthorized" }).to_string(),
            );
        }
    }
    let method = request.method().as_str().to_owned();
    // The path and query as matched: the plugin host runs `matched` alone, on a URL of its own authority, so neither a
    // `Host` header nor a path its router reads differently can reach another route than the one authorised here.
    let target = request
        .uri()
        .path_and_query()
        .map_or(path.clone(), |p| p.as_str().to_owned());
    let headers = header_pairs(request.headers());
    let Ok(body) = axum::body::to_bytes(request.into_body(), MAX_BODY).await else {
        return json(
            StatusCode::PAYLOAD_TOO_LARGE,
            serde_json::json!({ "error": "the body is too large" }).to_string(),
        );
    };
    let reply = match plugins
        .route(&matched, &method, &target, headers, &body)
        .await
    {
        Ok(r) => r,
        Err(f) => {
            tracing::error!(
                module = "plugins",
                plugin = matched.plugin,
                "{path}: {}",
                f.message
            );
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let mut response = Response::builder()
        .status(StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    for (name, value) in reply.headers {
        // The body is whole here: its length is axum's to give.
        if name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        response = response.header(name, value);
    }
    response
        .body(Body::from(reply.body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn ui(State(server): State<Arc<Server>>, request: Request) -> Response {
    if request.uri().path().starts_with("/plugins/") {
        let plugins = server.plugins();
        if let Some(matched) = plugins.route_for(request.method().as_str(), request.uri().path()) {
            return plugin_route(&server, &plugins, matched, request).await;
        }
    }
    let url = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "/".into());
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return (
            StatusCode::NOT_FOUND,
            format!("RouteNotFound ({} {url})", request.method()),
        )
            .into_response();
    }
    // G6.3: the GPUI build, or the React one behind the `huntaway_ui` cookie.
    let (react, web, default) = crate::ui::builds_of(&server.config);
    crate::ui::serve(
        &crate::ui::Builds {
            react: &react,
            web: &web,
            default,
        },
        request.method(),
        &url,
        request.headers(),
    )
    .await
}

/// effect's `HttpRouter.cors({ maxAge: 86400 })`: any origin; a preflight answered 204 with the methods, the headers it
/// asked for, and how long to keep them.
async fn cors(request: Request, next: Next) -> Response {
    if request.method() == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let h = response.headers_mut();
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, HEAD, PUT, PATCH, POST, DELETE"),
        );
        h.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("86400"),
        );
        h.insert(
            header::VARY,
            HeaderValue::from_static("Access-Control-Request-Headers"),
        );
        if let Some(asked) = request
            .headers()
            .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        {
            h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, asked.clone());
        }
        return response;
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response
}

/// A request's headers as pairs, names in lower case, for the RPC server to put before each request's own.
fn header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_owned(), v.to_owned()))
        })
        .collect()
}

/// `GET /api/rpc`: the websocket the web and desktop apps keep open. One message per text frame, each ending in a
/// newline; what comes in may hold several lines or part of one.
async fn rpc_socket(State(server): State<Arc<Server>>, request: Request) -> Response {
    let headers = header_pairs(request.headers());
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_LINE)
            .on_upgrade(move |socket| socket_session(server, socket, headers)),
        Err(rejection) => rejection.into_response(),
    }
}

async fn socket_session(server: Arc<Server>, socket: WebSocket, headers: Vec<(String, String)>) {
    let (mut sink, mut stream) = socket.split();
    let (out, mut outgoing) = mpsc::unbounded_channel::<FromServer>();
    let (close_tx, mut close_rx) = mpsc::unbounded_channel::<CloseFrame>();
    let writer = tokio::spawn(async move {
        loop {
            tokio::select! {
                message = outgoing.recv() => match message {
                    Some(m) => if sink.send(Message::Text(m.to_line().into())).await.is_err() { break },
                    None => break,
                },
                Some(frame) = close_rx.recv() => {
                    let _ = sink.send(Message::Close(Some(frame))).await;
                    break;
                }
            }
        }
    });
    let client = Client::new(server, out, true, headers);
    let mut parser = Parser::inbound(MAX_LINE);
    while let Some(Ok(message)) = stream.next().await {
        let bytes: Bytes = match message {
            Message::Text(t) => Bytes::from(t.as_str().to_owned()),
            Message::Binary(b) => b,
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => continue,
        };
        match parser.decode(&bytes) {
            Ok(values) => values.into_iter().for_each(|v| client.on_message(v)),
            Err(e @ NdjsonError::TooLong { .. }) => {
                let reason = format!(
                    "MaxBufferSizeExceeded: {}",
                    e.defect()["message"].as_str().unwrap_or("")
                );
                let _ = close_tx.send(CloseFrame {
                    code: 1009,
                    reason: reason.into(),
                });
                break;
            }
            Err(e) => client.on_parse_error(&e),
        }
    }
    client.close();
    drop(client);
    let _ = writer.await;
}

/// `POST /api/rpc`: one or more NDJSON lines in, an NDJSON answer that ends once every request has (a stream's chunks
/// as they come).
async fn rpc_http(State(server): State<Arc<Server>>, headers: HeaderMap, body: Bytes) -> Response {
    let (out, outgoing) = mpsc::unbounded_channel::<FromServer>();
    let client = Client::new(server, out, false, header_pairs(&headers));
    match Parser::inbound(MAX_LINE).decode(&body) {
        Ok(values) => values.into_iter().for_each(|v| client.on_message(v)),
        Err(e) => client.on_parse_error(&e),
    }
    // The client's own sender goes; the answer ends when the last request's does.
    drop(client);
    let lines = futures_util::stream::unfold(outgoing, |mut rx| async move {
        let message = rx.recv().await?;
        Some((
            Ok::<_, std::convert::Infallible>(Bytes::from(message.to_line())),
            rx,
        ))
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/x-ndjson")
        .body(Body::from_stream(lines))
        .expect("an RPC answer")
}

/// `GET /api/terminal/<ticket>?cols=&rows=` (apps/server/src/http/terminal.ts): a task's terminal as a websocket, opened
/// by a ticket from `terminal.open` (a browser can't put the board token on a websocket, and a long-lived token mustn't
/// sit in a URL). A bad ticket (403), a task that's gone (404) or a host without tmux (503) is answered before the
/// upgrade. Binary frames carry the terminal's output and input, JSON text frames the control messages.
async fn terminal_socket(
    State(server): State<Arc<Server>>,
    axum::extract::Path(ticket): axum::extract::Path<String>,
    request: Request,
) -> Response {
    let query = request.uri().query().unwrap_or("");
    let first = |key: &str| {
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    let size = TerminalSize {
        cols: huntaway_machine::terminal::tmux::size(first("cols").as_deref(), 80),
        rows: huntaway_machine::terminal::tmux::size(first("rows").as_deref(), 24),
    };
    let attach = match server.terminals.prepare(&ticket, size).await {
        Ok(a) => a,
        Err(e) => {
            let (status, error) = match e {
                TerminalError::TicketInvalid => (
                    StatusCode::FORBIDDEN,
                    "no such terminal ticket, or it expired".to_owned(),
                ),
                TerminalError::TaskNotFound(id) => {
                    (StatusCode::NOT_FOUND, format!("task {id} not found"))
                }
                TerminalError::Unavailable(reason) => (StatusCode::SERVICE_UNAVAILABLE, reason),
                TerminalError::ToolNotFound(id) => (
                    StatusCode::NOT_FOUND,
                    format!("terminal tool {id} not found"),
                ),
                TerminalError::Defect(d) => (StatusCode::INTERNAL_SERVER_ERROR, d),
            };
            return json(status, serde_json::json!({ "error": error }).to_string());
        }
    };
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_BODY)
            .on_upgrade(move |socket| terminal_session(attach, socket)),
        Err(rejection) => rejection.into_response(),
    }
}

/// `GET /api/browser/<ticket>?width=&height=&url=` (apps/server/src/http/browser.ts): a task's browser as a websocket,
/// opened by a ticket from `browser.open` (a viewer of its headless page's stream) or `browser.pane` (the desktop app's
/// pane handing its <webview> to the server). A bad ticket is answered 403 before the upgrade.
async fn browser_socket(
    State(server): State<Arc<Server>>,
    axum::extract::Path(ticket): axum::extract::Path<String>,
    request: Request,
) -> Response {
    use huntaway_machine::browser::{DEFAULT_SIZE, ViewQuery};
    let query = request.uri().query().unwrap_or("");
    let first = |key: &str| {
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    // `Number(v)`, when it's a positive number; else the default.
    let int = |v: Option<String>, fallback: i64| {
        v.and_then(|v| {
            let t = v.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok()
            }
        })
        .filter(|n| n.is_finite() && *n > 0.0)
        .map_or(fallback, |n| n.round() as i64)
    };
    let view = ViewQuery {
        width: int(first("width"), DEFAULT_SIZE.width),
        height: int(first("height"), DEFAULT_SIZE.height),
        url: first("url").filter(|u| !u.is_empty()),
    };
    let serve = match server.browsers.prepare(&ticket) {
        Ok(s) => s,
        Err(_) => {
            return json(
                StatusCode::FORBIDDEN,
                serde_json::json!({ "error": "no such browser ticket, or it expired" }).to_string(),
            );
        }
    };
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_BODY)
            .on_upgrade(move |socket| {
                relay_socket(socket, move |from, to| serve.run(view, from, to))
            }),
        Err(rejection) => rejection.into_response(),
    }
}

/// The terminal's websocket as the channels `Attach::run` relays.
async fn terminal_session(attach: Attach, socket: WebSocket) {
    relay_socket(socket, move |from, to| attach.run(from, to)).await;
}

/// A websocket as a pair of channels for `run` (its frames in, what it sends out), until `run` ends; a close frame
/// `run` sends ends the socket with its code and reason, and the socket closes once `run` is done.
async fn relay_socket<F, Fut>(socket: WebSocket, run: F)
where
    F: FnOnce(mpsc::Receiver<Incoming>, mpsc::Sender<Outgoing>) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let (mut sink, mut stream) = socket.split();
    let (incoming, from) = mpsc::channel::<Incoming>(64);
    let (to, mut outgoing) = mpsc::channel::<Outgoing>(64);
    let reader = tokio::spawn(async move {
        while let Some(Ok(message)) = stream.next().await {
            let frame = match message {
                Message::Binary(b) => Incoming::Binary(b.to_vec()),
                Message::Text(t) => Incoming::Text(t.as_str().to_owned()),
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) => continue,
            };
            if incoming.send(frame).await.is_err() {
                break;
            }
        }
    });
    let writer = tokio::spawn(async move {
        while let Some(out) = outgoing.recv().await {
            let message = match out {
                Outgoing::Binary(b) => Message::Binary(b.into()),
                Outgoing::Text(t) => Message::Text(t.into()),
                Outgoing::Close(code, reason) => {
                    let _ = sink
                        .send(Message::Close(Some(CloseFrame {
                            code,
                            reason: reason.into(),
                        })))
                        .await;
                    break;
                }
            };
            if sink.send(message).await.is_err() {
                break;
            }
        }
    });
    run(from, to).await;
    let _ = writer.await;
    reader.abort();
}

/// `GET /api/lsp/<ticket>` (apps/server/src/http/lsp.ts; HE-137): a language server as a websocket, opened by a ticket
/// from `learning.languageServer`. A text frame is one message of the Language Server Protocol, either way. A bad
/// ticket is answered before the upgrade (403).
async fn lsp_socket(
    State(server): State<Arc<Server>>,
    axum::extract::Path(ticket): axum::extract::Path<String>,
    request: Request,
) -> Response {
    let Some(ticket) = server.learning.servers.redeem(&ticket) else {
        return json(
            StatusCode::FORBIDDEN,
            serde_json::json!({ "error": "no such language server ticket, or it expired" })
                .to_string(),
        );
    };
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_BODY)
            .on_upgrade(move |socket| async move {
                use huntaway_assistant::lsp::{FromClient, ToClient};
                let (sink, stream) = socket.split();
                let incoming = Box::pin(
                    stream
                        .take_while(|m| {
                            futures_util::future::ready(
                                matches!(m, Ok(msg) if !matches!(msg, Message::Close(_))),
                            )
                        })
                        .filter_map(|m| {
                            futures_util::future::ready(match m {
                                Ok(Message::Text(t)) => {
                                    Some(FromClient::Text(t.as_str().to_owned()))
                                }
                                Ok(Message::Binary(b)) => Some(FromClient::Binary(b.to_vec())),
                                _ => None,
                            })
                        }),
                );
                let outgoing = Box::pin(sink.with(|out: ToClient| {
                    futures_util::future::ready(Ok::<_, axum::Error>(match out {
                        ToClient::Text(t) => Message::Text(t.into()),
                        ToClient::Close(code, reason) => Message::Close(Some(CloseFrame {
                            code,
                            reason: reason.into(),
                        })),
                    }))
                }));
                server
                    .learning
                    .servers
                    .serve(ticket, incoming, outgoing)
                    .await;
            }),
        Err(rejection) => rejection.into_response(),
    }
}
