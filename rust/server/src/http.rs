//! The HTTP edge (apps/server/src/Main.ts `RoutesLive`, http/routes.ts; docs/plan/05-protocol.md, Plain HTTP): RPC
//! over a websocket and over HTTP POST on `/api/rpc`, `GET /api/health`, a JSON 404 for any other `/api` path, the
//! built UI for everything else; CORS open (`HttpRouter.cors({ maxAge: 86400 })`), and a request body over 16 MiB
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
use huntaway_protocol::envelope::FromServer;
use huntaway_protocol::ndjson::{MAX_LINE, NdjsonError, Parser};
use tokio::sync::mpsc;

use crate::rpc::{Client, Server};

/// The largest request body read (`MAX_BODY` in routes.ts): an attachment's 10 MiB as base64 in one RPC, with room.
pub const MAX_BODY: usize = 16 * 1024 * 1024;

/// The edge without the areas' own routes (the tests').
pub fn router(server: Arc<Server>) -> Router {
    router_with(server, Router::new())
}

/// The edge, with the areas' own routes (`areas`: the MCP servers' `/api/mcp/<run>/<server>`) beside the RPC's.
pub fn router_with(server: Arc<Server>, areas: Router) -> Router {
    Router::new()
        .route("/api/health", axum::routing::get(health))
        .route("/api/rpc", axum::routing::get(rpc_socket).post(rpc_http))
        .route("/api/rpc/", axum::routing::get(rpc_socket).post(rpc_http))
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

async fn ui(State(server): State<Arc<Server>>, request: Request) -> Response {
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
    crate::ui::serve(
        &server.config.ui_root(),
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
    let mut parser = Parser::new(MAX_LINE);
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
    match Parser::new(MAX_LINE).decode(&body) {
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
