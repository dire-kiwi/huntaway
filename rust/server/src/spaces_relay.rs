//! `/api/spaces/v/<ticket>/…` (apps/server/src/http/spaces.ts, HE-35; docs/plan/05-protocol.md, Plain HTTP): a
//! Space's spacesd, relayed, for its viewer in the board. The ticket (from `spaces.view`, good for an hour, for any
//! number of requests) names the Space; the rest of the path goes to its spacesd as it is: the viewer's page, its
//! gRPC-Web calls (which carry spacesd's viewer ticket) and its media WebSocket, piped frame for frame. spacesd's own
//! token is never added. Every answer is sandboxed and kept off the board's origin (`spacesd::response_headers`), and
//! a redirect goes back to the browser, never followed here.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use huntaway_machine::spaces::spacesd::{request_headers, response_headers};
use tokio_tungstenite::tungstenite;

use crate::rpc::Server;

const PREFIX: &str = "/api/spaces/v/";

fn json(status: StatusCode, error: &str) -> Response {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::json!({ "error": error }).to_string(),
        ))
        .expect("a JSON answer")
}

/// The relay's client: redirects go back to the browser as they came.
fn client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .expect("an HTTP client")
    })
}

pub(crate) async fn relay(
    State(server): State<Arc<Server>>,
    axum::extract::Path(params): axum::extract::Path<Vec<(String, String)>>,
    request: Request,
) -> Response {
    let ticket = params
        .iter()
        .find(|(k, _)| k == "ticket")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let Some(target) = server.spaces.relay_target(&ticket) else {
        return json(
            StatusCode::FORBIDDEN,
            "no such Space viewer ticket, or it expired: open the Space again",
        );
    };
    let prefix = format!("{PREFIX}{ticket}");
    let url = request
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default();
    let rest = url.strip_prefix(&prefix).unwrap_or("/");
    let path = if rest.starts_with('/') {
        rest.to_owned()
    } else {
        format!("/{rest}")
    };
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_owned(), v.to_owned()))
        })
        .collect();
    let upgrade = request
        .headers()
        .get("upgrade")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if upgrade {
        let protocols: Vec<String> = request
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(',')
            .map(|p| p.trim().to_owned())
            .filter(|p| !p.is_empty())
            .collect();
        let (mut parts, _) = request.into_parts();
        let ws = match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
            Ok(ws) => ws,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        };
        let space = format!("ws://127.0.0.1:{}{path}", target.port);
        return ws
            .protocols(protocols.clone())
            .on_upgrade(move |socket| pipe(socket, space, protocols))
            .into_response();
    }
    let method = request.method().clone();
    let body = if method == axum::http::Method::GET || method == axum::http::Method::HEAD {
        None
    } else {
        match axum::body::to_bytes(request.into_body(), crate::http::MAX_BODY).await {
            Ok(b) => Some(b),
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        }
    };
    let Ok(method) = reqwest::Method::from_bytes(method.as_str().as_bytes()) else {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    };
    let mut forwarded = client().request(method, format!("http://127.0.0.1:{}{path}", target.port));
    for (k, v) in request_headers(&headers) {
        forwarded = forwarded.header(k, v);
    }
    if let Some(b) = body {
        forwarded = forwarded.body(b);
    }
    let answer = match forwarded.send().await {
        Ok(a) => a,
        Err(_) => return json(StatusCode::BAD_GATEWAY, "the Space isn't answering"),
    };
    let status = StatusCode::from_u16(answer.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let got: Vec<(String, String)> = answer
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|v| (k.as_str().to_owned(), v.to_owned()))
        })
        .collect();
    let mut response = Response::builder().status(status);
    for (k, v) in response_headers(&got, &prefix) {
        if let (Ok(k), Ok(v)) = (HeaderName::try_from(k), HeaderValue::try_from(v)) {
            response = response.header(k, v);
        }
    }
    response
        .body(Body::from_stream(answer.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// The viewer's socket and the Space's, frame for frame, until either ends.
async fn pipe(client: axum::extract::ws::WebSocket, url: String, protocols: Vec<String>) {
    use tungstenite::client::IntoClientRequest;
    let Ok(mut request) = url.as_str().into_client_request() else {
        return;
    };
    if !protocols.is_empty()
        && let Ok(v) = HeaderValue::from_str(&protocols.join(", "))
    {
        request.headers_mut().insert("sec-websocket-protocol", v);
    }
    let dialed = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio_tungstenite::connect_async(request),
    )
    .await;
    let Ok(Ok((space, _))) = dialed else {
        let mut client = client;
        let _ = client.send(Message::Close(None)).await;
        return;
    };
    let (mut to_client, mut from_client) = client.split();
    let (mut to_space, mut from_space) = space.split();
    let up = async {
        while let Some(Ok(m)) = from_client.next().await {
            let out = match m {
                Message::Text(t) => tungstenite::Message::Text(t.as_str().into()),
                Message::Binary(b) => tungstenite::Message::Binary(b),
                Message::Ping(p) => tungstenite::Message::Ping(p),
                Message::Pong(p) => tungstenite::Message::Pong(p),
                Message::Close(_) => break,
            };
            if to_space.send(out).await.is_err() {
                break;
            }
        }
        let _ = to_space.close().await;
    };
    let down = async {
        while let Some(Ok(m)) = from_space.next().await {
            let out = match m {
                tungstenite::Message::Text(t) => Message::Text(t.as_str().into()),
                tungstenite::Message::Binary(b) => Message::Binary(b),
                tungstenite::Message::Ping(p) => Message::Ping(p),
                tungstenite::Message::Pong(p) => Message::Pong(p),
                tungstenite::Message::Close(_) => break,
                tungstenite::Message::Frame(_) => continue,
            };
            if to_client.send(out).await.is_err() {
                break;
            }
        }
        let _ = to_client.close().await;
    };
    tokio::select! {
        () = up => {}
        () = down => {}
    }
}
