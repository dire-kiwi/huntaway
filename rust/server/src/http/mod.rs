//! The HTTP the server answers: the RPC, the UI, and the odd plain route.

pub mod ui;

use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{Predicate, SizeAbove};
use tower_http::cors::{AllowHeaders, Any, CorsLayer};

use crate::app::App;
use crate::rpc::{Client, Headers, MAX_MESSAGE};

/// A websocket, which one that isn't asked for is told of only once its ticket was looked at.
pub type Upgrade = Result<WebSocketUpgrade, WebSocketUpgradeRejection>;

pub fn json(status: StatusCode, body: &serde_json::Value) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

/// Whether it is worth compressing: text of some kind, but not a stream of events, which is read as it comes.
fn compressible(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let texts = ["application/x-ndjson", "application/json", "application/javascript", "application/xml", "image/svg+xml", "application/wasm"];
    kind != "text/event-stream" && (kind.starts_with("text/") || texts.contains(&kind.as_str()) || kind.ends_with("+json") || kind.ends_with("+xml"))
}

pub fn router(app: App) -> Router {
    let is_text = |_: StatusCode, _: axum::http::Version, headers: &HeaderMap, _: &axum::http::Extensions| {
        headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(compressible)
    };
    let mut router = Router::new()
        .route("/api/rpc", get(socket).post(post))
        // The clients that post put a slash at its end.
        .route("/api/rpc/", get(socket).post(post))
        .route("/api/health", get(async |State(app): State<App>| json(StatusCode::OK, &serde_json::to_value(&app.about.health).unwrap_or_default())))
        .route("/api/mcp/{run}/{server}", any(crate::mcp::http::serve))
        .route(
            "/api/hooks/{id}/{token}",
            axum::routing::post(crate::automations::webhooks::hook).layer(DefaultBodyLimit::max(crate::automations::model::MAX_BODY)),
        )
        .route("/api/otlp/{run}/v1/{signal}", axum::routing::post(crate::telemetry::otlp::take))
        .route("/api/browser/{ticket}", get(crate::browser::socket))
        .route("/api/link/stream/{id}", get(crate::hosts::connections::arrives))
        .route("/api/relay/{ticket}", get(crate::hosts::relay::relay))
        .route("/api/lsp/{ticket}", get(crate::lsp::socket))
        .route("/api/spaces/v/{ticket}/{*path}", any(crate::spaces::relay::relay))
        .route("/api/spaces/v/{ticket}/", any(crate::spaces::relay::relay))
        .route("/api/terminal/{ticket}", get(crate::terminal::socket))
        .route("/plugins/{plugin}/{*path}", any(crate::plugins::route))
        .route("/api/{*rest}", any(unknown));
    router = match ui::service(&app.config) {
        Some(ui) => router.fallback_service(ui),
        None => router.fallback(async || (StatusCode::NOT_FOUND, "no UI here: run pnpm build")),
    };
    let cors = CorsLayer::new().allow_origin(Any).allow_methods(Any).allow_headers(AllowHeaders::mirror_request()).max_age(Duration::from_secs(86_400));
    router.layer(DefaultBodyLimit::max(MAX_MESSAGE)).layer(CompressionLayer::new().compress_when(SizeAbove::new(1024).and(is_text))).layer(cors).with_state(app)
}

async fn unknown(method: Method, uri: Uri) -> Response {
    json(StatusCode::NOT_FOUND, &serde_json::json!({"error": format!("no such API route: {method} {uri}")}))
}

/// `POST /api/rpc`: the calls are the body, their answers come as they are ready.
async fn post(State(app): State<App>, headers: HeaderMap, body: Bytes) -> Response {
    let Ok(text) = String::from_utf8(body.to_vec()) else { return (StatusCode::BAD_REQUEST, "that isn't text").into_response() };
    let (sender, receiver) = mpsc::channel(256);
    let mut client = Client::new(app, Headers::of_http(&headers), sender, false);
    tokio::spawn(async move {
        client.take(&text).await;
        client.finish().await;
        client.settled().await;
    });
    let lines = ReceiverStream::new(receiver).map(Ok::<String, std::convert::Infallible>);
    ([(header::CONTENT_TYPE, "application/ndjson")], Body::from_stream(lines)).into_response()
}

/// `GET /api/rpc`: the calls and their answers over a websocket.
async fn socket(State(app): State<App>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    let headers = Headers::of_http(&headers);
    upgrade.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).on_upgrade(async |socket| serve(app, headers, socket).await)
}

async fn serve(app: App, headers: Headers, socket: WebSocket) {
    let (mut to, mut from) = socket.split();
    let (sender, mut receiver) = mpsc::channel::<String>(256);
    let writing = tokio::spawn(async move {
        while let Some(text) = receiver.recv().await {
            if to.send(Message::Text(text.into())).await.is_err() {
                break;
            }
        }
    });
    let mut client = Client::new(app, headers, sender, true);
    while let Some(Ok(message)) = from.next().await {
        match message {
            Message::Text(text) => client.take(&text).await,
            Message::Binary(bytes) => client.take(&String::from_utf8_lossy(&bytes)).await,
            Message::Close(_) => break,
            Message::Ping(_) | Message::Pong(_) => {}
        }
    }
    drop(client);
    writing.abort();
}

#[cfg(test)]
mod tests {
    use super::compressible;

    #[test]
    fn text_is_compressed() {
        assert!(compressible("text/html; charset=utf-8") && compressible("application/ld+json") && compressible("Application/JSON"));
        assert!(!compressible("text/event-stream") && !compressible("image/png"));
    }
}
