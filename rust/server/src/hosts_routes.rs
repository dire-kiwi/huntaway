//! The hosts area's routes (apps/server/src/http/relay.ts, http/linkStream.ts): `/api/relay/<ticket>` and
//! `/api/link/stream/<id>`, and an accepted websocket as one end of a pipe.

use std::sync::Arc;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use huntaway_hosts::pipe::{End, Frame};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::ndjson::MAX_LINE;

use crate::rpc::Server;

fn json(status: StatusCode, body: serde_json::Value) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .expect("a JSON answer")
}

/// An accepted websocket as one end of a pipe (huntaway-hosts' `End`).
pub fn socket_end(socket: WebSocket) -> End {
    let (sink, stream) = socket.split();
    let tx = sink.sink_map_err(|e| e.to_string()).with(|f: Frame| {
        futures_util::future::ready(Ok::<_, String>(match f {
            Frame::Text(t) => Message::Text(t.into()),
            Frame::Binary(b) => Message::Binary(b.into()),
            Frame::Close(code, reason) => {
                Message::Close(huntaway_hosts::pipe::sendable(code).map(|code| CloseFrame {
                    code,
                    reason: reason.into(),
                }))
            }
        }))
    });
    let rx = stream.filter_map(|m| {
        futures_util::future::ready(match m {
            Ok(Message::Text(t)) => Some(Ok(Frame::Text(t.as_str().to_owned()))),
            Ok(Message::Binary(b)) => Some(Ok(Frame::Binary(b.to_vec()))),
            Ok(Message::Close(c)) => Some(Ok(match c {
                Some(c) => Frame::Close(c.code, c.reason.as_str().to_owned()),
                None => Frame::Close(1005, String::new()),
            })),
            Ok(Message::Ping(_) | Message::Pong(_)) => None,
            Err(e) => Some(Err(e.to_string())),
        })
    });
    End::new(Box::pin(tx), Box::pin(rx))
}

/// `GET /api/relay/<ticket>` (docs/plan/08-hosts.md, Relay): the ticket alone is the auth. A bad or used ticket is a
/// JSON 404 and a host that has gone offline a 503, both before the upgrade; then the client's socket and the host's
/// are piped until either closes, the relayed session ends, or the link the session came over goes or no longer lets it
/// in.
pub async fn relay_socket(
    State(server): State<Arc<Server>>,
    axum::extract::Path(ticket): axum::extract::Path<String>,
    request: Request,
) -> Response {
    let opened = match server.hosts.relay.take(&ticket) {
        Err(RpcError::HostOffline { host_name, .. }) => {
            return json(
                StatusCode::SERVICE_UNAVAILABLE,
                serde_json::json!({ "error": format!("host {host_name} is offline") }),
            );
        }
        Ok(Some(opened)) => opened,
        _ => {
            return json(
                StatusCode::NOT_FOUND,
                serde_json::json!({ "error": "no such relay ticket, or it was used or has expired" }),
            );
        }
    };
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_LINE)
            .on_upgrade(move |socket| async move {
                let client = socket_end(socket);
                let Ok(host) = opened.end().await else {
                    return;
                };
                let left = (opened.expires - huntaway_hosts::seal::now_ms()).max(0) as u64;
                // R9.3: a paired device's socket ends when the device is unpaired here.
                let device = opened.device_id().map(str::to_owned);
                let unpaired = async {
                    match &device {
                        Some(id) => server.devices.revoked(id).await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    _ = tokio::time::timeout(
                        std::time::Duration::from_millis(left),
                        huntaway_hosts::pipe::pipe(client, host, Default::default()),
                    ) => {}
                    _ = opened.revoked() => {}
                    _ = unpaired => {}
                }
            }),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// `GET /api/link/stream/<id>`: a host that dialled in answering this hub's request for one more socket (or a host this
/// one dials, on the link it attached back on). The hub token (or this host's board token) and a pending request's id
/// are the auth, checked before the upgrade; the socket is handed to whoever asked.
pub async fn link_stream(
    State(server): State<Arc<Server>>,
    axum::extract::Path(id): axum::extract::Path<String>,
    request: Request,
) -> Response {
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let given = huntaway_protocol::session::bearer(authorization.as_deref());
    if !given.is_some_and(|t| server.identity.is_hub_token(t) || server.identity.is_board_token(t))
    {
        return json(
            StatusCode::UNAUTHORIZED,
            serde_json::json!({ "error": "unauthorized" }),
        );
    }
    let Some(waiting) = server.hosts.conns.arrived(&id) else {
        return json(
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "no such request for a socket" }),
        );
    };
    let (mut parts, _) = request.into_parts();
    match WebSocketUpgrade::from_request_parts(&mut parts, &()).await {
        Ok(upgrade) => upgrade
            .max_message_size(MAX_LINE)
            .on_upgrade(move |socket| async move {
                let _ = waiting.send(socket_end(socket));
            }),
        Err(_) => StatusCode::BAD_REQUEST.into_response(),
    }
}
