//! Websockets of other servers, and passing one on to a client.

use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame as OtherClose;
use tokio_tungstenite::tungstenite::{self, Message as Other, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

pub type Dialed = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Opens a websocket: it, and which of the protocols was chosen.
pub async fn dial(url: &str, protocols: &[String], limit: Duration) -> Result<(Dialed, Option<String>), String> {
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    if !protocols.is_empty() {
        let offered = protocols.join(", ").parse().map_err(|_| "a protocol that isn't one")?;
        request.headers_mut().insert("sec-websocket-protocol", offered);
    }
    let any = tungstenite::protocol::WebSocketConfig::default().max_message_size(None).max_frame_size(None);
    let dialed = tokio::time::timeout(limit, connect_async_with_config(request, Some(any), true)).await;
    let (socket, answer) = dialed.map_err(|_| "it didn't answer in time")?.map_err(|e| e.to_string())?;
    let chosen = answer.headers().get("sec-websocket-protocol").and_then(|v| Some(v.to_str().ok()?.to_owned()));
    Ok((socket, chosen))
}

fn there(m: Message) -> Other {
    match m {
        Message::Text(t) => Other::Text(t.as_str().into()),
        Message::Binary(b) => Other::Binary(b),
        Message::Ping(b) => Other::Ping(b),
        Message::Pong(b) => Other::Pong(b),
        Message::Close(c) => Other::Close(c.map(|c| OtherClose { code: c.code.into(), reason: c.reason.as_str().into() })),
    }
}
fn back(m: Other) -> Option<Message> {
    Some(match m {
        Other::Text(t) => Message::Text(t.as_str().into()),
        Other::Binary(b) => Message::Binary(b),
        Other::Ping(b) => Message::Ping(b),
        Other::Pong(b) => Message::Pong(b),
        Other::Close(c) => Message::Close(c.map(|c| CloseFrame { code: c.code.into(), reason: c.reason.as_str().into() })),
        Other::Frame(_) => return None,
    })
}

/// Passes what each says on to the other until one is done.
pub async fn pipe(client: WebSocket, other: Dialed) {
    let (mut to_client, mut from_client) = client.split();
    let (mut to_other, mut from_other) = other.split();
    let up = async {
        while let Some(Ok(m)) = from_client.next().await {
            let last = matches!(m, Message::Close(_));
            if to_other.send(there(m)).await.is_err() || last {
                break;
            }
        }
    };
    let down = async {
        while let Some(Ok(m)) = from_other.next().await {
            let last = matches!(m, Other::Close(_));
            let Some(m) = back(m) else { continue };
            if to_client.send(m).await.is_err() || last {
                break;
            }
        }
    };
    tokio::select! {
        () = up => {}
        () = down => {}
    }
    let _ = tokio::join!(to_client.close(), to_other.close());
}
