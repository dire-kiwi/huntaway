//! Websockets of other servers, and passing one on to another.

use std::pin::Pin;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame as OtherClose;
use tokio_tungstenite::tungstenite::{self, Message as Other, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

pub type Dialed = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Opens a websocket: it, and which of the protocols was chosen.
pub async fn dial(url: &str, protocols: &[String], headers: &[(&'static str, String)], limit: Duration) -> Result<(Dialed, Option<String>), String> {
    let mut request = url.into_client_request().map_err(|e| e.to_string())?;
    if !protocols.is_empty() {
        let offered = protocols.join(", ").parse().map_err(|_| "a protocol that isn't one")?;
        request.headers_mut().insert("sec-websocket-protocol", offered);
    }
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse().map_err(|_| "a header that isn't one")?);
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

pub type Writes = Pin<Box<dyn Sink<Message, Error = String> + Send>>;
pub type Reads = Pin<Box<dyn Stream<Item = Message> + Send>>;

/// One side of a websocket, whoever opened it. What it reads ends when the connection does.
pub struct End {
    pub to: Writes,
    pub from: Reads,
}
impl From<WebSocket> for End {
    fn from(socket: WebSocket) -> Self {
        let (to, from) = socket.split();
        Self { to: Box::pin(to.sink_map_err(|e| e.to_string())), from: Box::pin(until_lost(from)) }
    }
}
impl From<Dialed> for End {
    fn from(socket: Dialed) -> Self {
        let (to, from) = socket.split();
        let to = to.sink_map_err(|e| e.to_string()).with(|m: Message| std::future::ready(Ok::<_, String>(there(m))));
        Self { to: Box::pin(to), from: Box::pin(until_lost(from).filter_map(|m| std::future::ready(back(m)))) }
    }
}
fn until_lost<M, E>(from: impl Stream<Item = Result<M, E>>) -> impl Stream<Item = M> {
    from.take_while(|m| std::future::ready(m.is_ok())).filter_map(|m| std::future::ready(m.ok()))
}

/// Closes a websocket, saying why.
pub async fn close(to: &mut Writes, code: u16, why: &str) {
    let _ = to.send(Message::Close(Some(CloseFrame { code, reason: super::text::cut_at(why, 120).into() }))).await;
    let _ = to.close().await;
}

/// A code as it may be sent: some only say what one side saw.
fn sendable(code: u16) -> u16 {
    if matches!(code, 1000..=1004 | 1007..=1014 | 3000..=4999) { code } else { 1011 }
}

/// The parts of a message no longer than this, for what reads a stream of text and not messages.
fn parts(message: Message, max: Option<usize>) -> Vec<Message> {
    let Some(max) = max else { return vec![message] };
    match message {
        Message::Text(text) if text.len() > max => {
            let (mut rest, mut out) = (text.as_str(), vec![]);
            while !rest.is_empty() {
                let (part, more) = rest.split_at(super::text::cut_at(rest, max).len());
                out.push(Message::Text(part.into()));
                rest = more;
            }
            out
        }
        Message::Binary(bytes) if bytes.len() > max => {
            (0..bytes.len()).step_by(max).map(|at| Message::Binary(bytes.slice(at..bytes.len().min(at + max)))).collect()
        }
        message => vec![message],
    }
}

/// Passes on what one says until it is done, and then why it was.
async fn forward(mut from: Reads, mut to: Writes, split: Option<usize>) {
    let ended = 'all: loop {
        match from.next().await {
            // Each side answers its own pings.
            Some(Message::Ping(_) | Message::Pong(_)) => {}
            Some(Message::Close(why)) => break why.map_or((1000, String::new()), |c| (sendable(c.code), c.reason.to_string())),
            None => break (1011, "connection lost".into()),
            Some(message) => {
                for part in parts(message, split) {
                    if to.send(part).await.is_err() {
                        break 'all (1011, "connection lost".into());
                    }
                }
            }
        }
    };
    close(&mut to, ended.0, &ended.1).await;
}

/// Passes what each says on to the other until one is done.
pub async fn pipe(a: End, b: End, split: Option<usize>) {
    tokio::select! {
        () = forward(a.from, b.to, split) => {}
        () = forward(b.from, a.to, split) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_messages_are_split_between_characters() {
        let text = "aé".repeat(5);
        let split = parts(Message::Text(text.as_str().into()), Some(4));
        let texts: Vec<&str> = split.iter().map(|m| if let Message::Text(t) = m { t.as_str() } else { "" }).collect();
        assert!(texts.concat() == text && texts.iter().all(|t| !t.is_empty() && t.len() <= 4), "{texts:?}");
        assert_eq!(parts(Message::Binary(vec![1; 9].into()), Some(4)).len(), 3);
        assert_eq!(parts(Message::Text("abc".into()), Some(3)).len(), 1);
        assert_eq!([1000, 1005, 1006, 1015, 3000, 4999, 900].map(sendable), [1000, 1011, 1011, 1011, 3000, 4999, 1011]);
    }
}
