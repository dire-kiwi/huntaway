//! Two websockets piped frame for frame, for the relay and a dial-in host's sockets (apps/server/src/hosts/pipe.ts;
//! docs/plan/08-hosts.md, Relay, To check early 2). Each frame read from one side is written to the other before the
//! next is read, and a write waits until the connection under it has taken the frame: a slow reader slows the sender,
//! both ways (what pipe.ts adds to Effect's `Socket` with its drain waits comes with tokio's sinks). Piped sockets are
//! never compressed (HE-71: neither tungstenite nor axum offers permessage-deflate).
//!
//! A listener takes a message of at most 16 MiB, but an RPC answer can be far longer (a big board's snapshot): a pipe
//! into a peer's listener is told to `split` an RPC socket's frames (`split_frame`), which RPC's NDJSON joins again.
//! `dial` takes a message as long as RPC does (`RPC_MAX_MESSAGE`).

use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use huntaway_protocol::ndjson::RPC_MAX_MESSAGE;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// A websocket message, whichever library carries it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
    /// The peer closed, with its code and reason (none given: 1005).
    Close(u16, String),
}

pub type FrameSink = Pin<Box<dyn Sink<Frame, Error = String> + Send>>;
pub type FrameStream = Pin<Box<dyn Stream<Item = Result<Frame, String>> + Send>>;

/// One end of a pipe, or an RPC client's socket: what it sends and what it receives.
pub struct End {
    pub tx: FrameSink,
    pub rx: FrameStream,
}

impl End {
    pub fn new(tx: FrameSink, rx: FrameStream) -> End {
        End { tx, rx }
    }
}

/// A frame as tungstenite's message; none for the pings and pongs it answers itself.
pub fn to_message(frame: Frame) -> Message {
    match frame {
        Frame::Text(t) => Message::Text(t.into()),
        Frame::Binary(b) => Message::Binary(b.into()),
        Frame::Close(code, reason) => Message::Close(sendable(code).map(|code| CloseFrame {
            code: CloseCode::from(code),
            reason: reason.into(),
        })),
    }
}

/// A code a peer may be sent: 1005, 1006 and 1015 are only ever reported, never sent.
pub fn sendable(code: u16) -> Option<u16> {
    match code {
        1000..=1003 | 1007..=1014 | 3000..=4999 => Some(code),
        _ => None,
    }
}

fn from_message(message: Message) -> Option<Frame> {
    match message {
        Message::Text(t) => Some(Frame::Text(t.as_str().to_owned())),
        Message::Binary(b) => Some(Frame::Binary(b.to_vec())),
        Message::Close(c) => Some(match c {
            Some(c) => Frame::Close(c.code.into(), c.reason.as_str().to_owned()),
            None => Frame::Close(1005, String::new()),
        }),
        Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => None,
    }
}

/// `http(s)://…` as the websocket URL of `path` there (`wsUrl`).
pub fn ws_url(url: &str, path: &str) -> String {
    let base = url.trim_end_matches('/');
    let base = if let Some(rest) = base.strip_prefix("http") {
        format!("ws{rest}")
    } else {
        base.to_owned()
    };
    format!("{base}{path}")
}

/// How long a dial may take to open.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(30);

/// A websocket to `url` with `headers` on its upgrade request, as one end of a pipe; no compression, messages as long
/// as RPC's.
pub async fn dial(url: &str, headers: &[(&str, &str)]) -> Result<End, String> {
    let mut request = url
        .into_client_request()
        .map_err(|e| format!("{url}: {e}"))?;
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes()).map_err(|e| e.to_string())?;
        let value = HeaderValue::from_str(v).map_err(|e| e.to_string())?;
        request.headers_mut().insert(name, value);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(RPC_MAX_MESSAGE))
        .max_frame_size(Some(RPC_MAX_MESSAGE));
    let connect = tokio_tungstenite::connect_async_with_config(request, Some(config), true);
    let (socket, _) = tokio::time::timeout(OPEN_TIMEOUT, connect)
        .await
        .map_err(|_| format!("{url}: no answer in time"))?
        .map_err(|e| format!("{url}: {e}"))?;
    Ok(end_of(socket))
}

/// A tungstenite websocket (one this host dialled, or accepted) as one end of a pipe.
pub fn end_of<S>(socket: tokio_tungstenite::WebSocketStream<S>) -> End
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (sink, stream) = socket.split();
    let tx = frame_sink(sink, to_message);
    let rx = stream.filter_map(|m| {
        futures_util::future::ready(match m {
            Ok(m) => from_message(m).map(Ok),
            Err(e) => Some(Err(e.to_string())),
        })
    });
    End::new(Box::pin(tx), Box::pin(rx))
}

/// A websocket's sink as a [`FrameSink`]: each frame made a message by `message`, each of its errors as text.
///
/// Not `sink_map_err`: futures' takes an `FnOnce`, so a sink's second error (closing it after a send failed, as `pipe`
/// does when a relayed host goes) panics with "polled MapErr after completion", and a panic aborts a build that doesn't
/// unwind (Cranelift's debug builds): the whole server.
pub fn frame_sink<S, M>(sink: S, message: fn(Frame) -> M) -> FrameSink
where
    S: Sink<M> + Send + Unpin + 'static,
    S::Error: std::fmt::Display,
    M: 'static,
{
    Box::pin(Frames { sink, message })
}

struct Frames<S, M> {
    sink: S,
    message: fn(Frame) -> M,
}

impl<S, M> Sink<Frame> for Frames<S, M>
where
    S: Sink<M> + Unpin,
    S::Error: std::fmt::Display,
{
    type Error = String;

    fn poll_ready(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), String>> {
        Pin::new(&mut self.get_mut().sink)
            .poll_ready(cx)
            .map_err(|e| e.to_string())
    }

    fn start_send(self: Pin<&mut Self>, frame: Frame) -> Result<(), String> {
        let me = self.get_mut();
        Pin::new(&mut me.sink)
            .start_send((me.message)(frame))
            .map_err(|e| e.to_string())
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), String>> {
        Pin::new(&mut self.get_mut().sink)
            .poll_flush(cx)
            .map_err(|e| e.to_string())
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), String>> {
        Pin::new(&mut self.get_mut().sink)
            .poll_close(cx)
            .map_err(|e| e.to_string())
    }
}

/// Whether the socket at `path` speaks RPC, so its frames may be cut anywhere: not a relay's (`/api/relay/<ticket>`, a
/// mesh hop), whose ticket may be for a terminal's or a browser's socket, whose frames are messages.
pub fn speaks_rpc(path: &str) -> bool {
    path == "/api/rpc"
}

/// The longest frame a splitting pipe passes on whole: 4 Mi UTF-16 code units (as the TS counts them), or 4 MiB of
/// bytes; within a listener's 16 MiB.
pub const SPLIT_AT: usize = 4 * 1024 * 1024;

/// `frame` cut in parts of at most `max` UTF-16 code units (a text, never inside a character) or bytes (`splitFrame`).
pub fn split_frame(frame: Frame, max: usize) -> Vec<Frame> {
    match frame {
        Frame::Text(t) => {
            let units: usize = t.chars().map(char::len_utf16).sum();
            if units <= max {
                return vec![Frame::Text(t)];
            }
            let mut parts = Vec::new();
            let (mut start, mut count) = (0usize, 0usize);
            for (i, c) in t.char_indices() {
                let n = c.len_utf16();
                if count + n > max {
                    parts.push(Frame::Text(t[start..i].to_owned()));
                    start = i;
                    count = 0;
                }
                count += n;
            }
            parts.push(Frame::Text(t[start..].to_owned()));
            parts
        }
        Frame::Binary(b) if b.len() > max => {
            b.chunks(max).map(|c| Frame::Binary(c.to_vec())).collect()
        }
        other => vec![other],
    }
}

/// How a pipe is run: whether frames going into `a` are cut (`split`, for an RPC socket into a peer's listener).
#[derive(Debug, Clone, Copy, Default)]
pub struct PipeOptions {
    pub split: Option<usize>,
}

/// Pipes `a` and `b` until either closes (or fails): each side's frames go to the other, in order, a close's code and
/// reason passed on. Frames into `a` are cut as `options` say.
pub async fn pipe(a: End, b: End, options: PipeOptions) {
    let End {
        tx: mut a_tx,
        rx: mut a_rx,
    } = a;
    let End {
        tx: mut b_tx,
        rx: mut b_rx,
    } = b;
    let a_to_b = async {
        while let Some(frame) = a_rx.next().await {
            let Ok(frame) = frame else {
                let _ = b_tx.send(Frame::Close(1011, String::new())).await;
                break;
            };
            let closing = matches!(frame, Frame::Close(..));
            if b_tx.send(frame).await.is_err() || closing {
                break;
            }
        }
        let _ = b_tx.close().await;
    };
    let b_to_a = async {
        while let Some(frame) = b_rx.next().await {
            let Ok(frame) = frame else {
                let _ = a_tx.send(Frame::Close(1011, String::new())).await;
                break;
            };
            let closing = matches!(frame, Frame::Close(..));
            let parts = match options.split {
                Some(max) => split_frame(frame, max),
                None => vec![frame],
            };
            let mut failed = false;
            for part in parts {
                if a_tx.send(part).await.is_err() {
                    failed = true;
                    break;
                }
            }
            if failed || closing {
                break;
            }
        }
        let _ = a_tx.close().await;
    };
    // Either direction ending ends the pipe: the other side is closed with it.
    tokio::select! {
        _ = a_to_b => {}
        _ = b_to_a => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_text_by_utf16_units_never_inside_a_character() {
        let parts = split_frame(Frame::Text("ab😀cd".into()), 3);
        assert_eq!(
            parts,
            vec![
                Frame::Text("ab".into()),
                Frame::Text("😀c".into()),
                Frame::Text("d".into())
            ]
        );
        assert_eq!(
            split_frame(Frame::Text("abc".into()), 3),
            vec![Frame::Text("abc".into())]
        );
        assert_eq!(
            split_frame(Frame::Binary(vec![1, 2, 3, 4, 5]), 2),
            vec![
                Frame::Binary(vec![1, 2]),
                Frame::Binary(vec![3, 4]),
                Frame::Binary(vec![5])
            ]
        );
    }

    /// A websocket over an in-memory stream whose other end is already gone: every write to it fails.
    async fn broken() -> End {
        let (here, there) = tokio::io::duplex(1024);
        drop(there);
        end_of(
            tokio_tungstenite::WebSocketStream::from_raw_socket(
                here,
                tokio_tungstenite::tungstenite::protocol::Role::Server,
                None,
            )
            .await,
        )
    }

    #[tokio::test]
    async fn a_socket_that_failed_fails_again_rather_than_panicking() {
        let mut end = broken().await;
        assert!(end.tx.send(Frame::Text("a".into())).await.is_err());
        assert!(end.tx.send(Frame::Text("b".into())).await.is_err());
        let _ = end.tx.close().await;
    }

    #[tokio::test]
    async fn a_pipe_whose_other_side_went_ends_without_panicking() {
        // The relayed host's socket is gone, mid-relay: the client's frame can't be passed on, and closing that side
        // fails too (the hub aborted on it: HE-141, hostPage.test.mjs's "Remove from board").
        let End { tx, .. } = broken().await;
        let gone = End::new(tx, Box::pin(futures_util::stream::pending()));
        let client = End::new(
            Box::pin(futures_util::sink::drain().sink_map_err(|e| match e {})),
            Box::pin(
                futures_util::stream::iter([Ok(Frame::Text("hi".into()))])
                    .chain(futures_util::stream::pending()),
            ),
        );
        pipe(client, gone, PipeOptions::default()).await;
    }

    #[test]
    fn websocket_urls_of_http_ones() {
        assert_eq!(ws_url("http://h:1/", "/api/rpc"), "ws://h:1/api/rpc");
        assert_eq!(ws_url("https://h", "/api/relay/x"), "wss://h/api/relay/x");
    }
}
