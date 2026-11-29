//! A terminal's socket relayed to its pty (apps/server/src/terminal/attach.ts): output as binary frames, input from
//! binary frames, and JSON text frames for the rest (`TerminalClientFrame`). The client acknowledges output once xterm
//! has drawn it, and the pty isn't read while too much is unacknowledged, so a flood of output can't pile up in the
//! browser. A `ping` every 15 seconds, which the board answers with `pong`: a hub's relay may answer websocket pings
//! itself, so only the `pong` says the browser is still there. A board that has never answered one isn't held to it.
//!
//! The socket is a pair of channels ([`Incoming`] in, [`Outgoing`] out), so the HTTP edge's websocket and a test's
//! socket in memory are the same to it.

use std::time::Duration;

use serde_json::Value;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::pty::PtyInput;
use super::tmux::resize;

/// Output sent ahead of the client's acknowledgements.
pub const MAX_UNACKED: usize = 384 * 1024;
pub const PING_EVERY: Duration = Duration::from_secs(15);
/// How long a board that has answered a `ping` may go without answering before its terminal is closed.
pub const PONG_WITHIN: Duration = Duration::from_secs(60);

pub const READY: &str = r#"{"type":"ready"}"#;
pub const PING: &str = r#"{"type":"ping"}"#;

/// A frame from the socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    Binary(Vec<u8>),
    Text(String),
}

/// A frame to the socket; `Close` ends it with a code and a reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outgoing {
    Binary(Vec<u8>),
    Text(String),
    Close(u16, String),
}

/// How a relay ended: the session's command exited (or the session was killed), the socket closed, the board went
/// silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayEnd {
    Ended,
    Closed,
    Silent,
}

/// A client's control frame, as `TerminalClientFrame` decodes it (anything else is left alone).
#[derive(Debug, Clone, PartialEq)]
enum Frame {
    Resize(f64, f64),
    Ack(f64),
    Pong,
}

/// An `Int`: a number with no fraction, within JavaScript's safe integers.
fn int(v: Option<&Value>) -> Option<f64> {
    let n = v?.as_f64()?;
    (n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_991.0).then_some(n)
}

fn decode(text: &str) -> Option<Frame> {
    let v: Value = serde_json::from_str(text).ok()?;
    match v.get("type")?.as_str()? {
        "resize" => Some(Frame::Resize(int(v.get("cols"))?, int(v.get("rows"))?)),
        "ack" => Some(Frame::Ack(int(v.get("bytes"))?)),
        "pong" => Some(Frame::Pong),
        _ => None,
    }
}

/// Relay a pty (its `output`, and its `input` to write to) and a socket (`from`, `to`) until one of them ends;
/// `on_ping` runs with each ping (a tool's session renews its lease). The caller says `ready` first and closes the
/// socket after.
pub async fn relay(
    output: &mut mpsc::Receiver<Vec<u8>>,
    input: &mpsc::UnboundedSender<PtyInput>,
    from: &mut mpsc::Receiver<Incoming>,
    to: &mpsc::Sender<Outgoing>,
    on_ping: impl Fn(),
) -> RelayEnd {
    let mut unacked: usize = 0;
    let mut ponged_at: Option<Instant> = None;
    let mut next_ping = Instant::now() + PING_EVERY;
    loop {
        tokio::select! {
            chunk = output.recv(), if unacked < MAX_UNACKED => match chunk {
                None => return RelayEnd::Ended,
                Some(chunk) => {
                    let n = chunk.len();
                    if to.send(Outgoing::Binary(chunk)).await.is_err() {
                        return RelayEnd::Closed;
                    }
                    unacked += n;
                }
            },
            frame = from.recv() => match frame {
                None => return RelayEnd::Closed,
                Some(Incoming::Binary(data)) => {
                    let _ = input.send(PtyInput::Write(data));
                }
                Some(Incoming::Text(text)) => match decode(&text) {
                    Some(Frame::Resize(cols, rows)) => {
                        if let Some((c, r)) = resize(cols, rows) {
                            let _ = input.send(PtyInput::Resize(c, r));
                        }
                    }
                    Some(Frame::Pong) => ponged_at = Some(Instant::now()),
                    Some(Frame::Ack(bytes)) if bytes >= 0.0 => {
                        unacked = unacked.saturating_sub(bytes.min(usize::MAX as f64) as usize);
                    }
                    Some(Frame::Ack(_)) | None => {}
                },
            },
            _ = tokio::time::sleep_until(next_ping) => {
                let now = Instant::now();
                if ponged_at.is_some_and(|p| now - p > PONG_WITHIN) {
                    return RelayEnd::Silent;
                }
                on_ping();
                let _ = to.send(Outgoing::Text(PING.into())).await;
                next_ping = now + PING_EVERY;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    // attach.test.ts: a pty and a socket in memory, on tokio's paused clock.
    struct T {
        out: mpsc::Sender<Vec<u8>>,
        typed: mpsc::UnboundedReceiver<PtyInput>,
        send: mpsc::Sender<Incoming>,
        sent: mpsc::Receiver<Outgoing>,
        pings: Arc<AtomicUsize>,
        relay: tokio::task::JoinHandle<RelayEnd>,
    }

    fn start() -> T {
        let (out, mut output) = mpsc::channel(64);
        let (input, typed) = mpsc::unbounded_channel();
        let (send, mut from) = mpsc::channel(64);
        let (to, sent) = mpsc::channel(64);
        let pings = Arc::new(AtomicUsize::new(0));
        let p = pings.clone();
        let relay = tokio::spawn(async move {
            relay(&mut output, &input, &mut from, &to, move || {
                p.fetch_add(1, Ordering::SeqCst);
            })
            .await
        });
        T {
            out,
            typed,
            send,
            sent,
            pings,
            relay,
        }
    }

    fn text(o: Outgoing) -> String {
        match o {
            Outgoing::Binary(b) => String::from_utf8(b).unwrap(),
            Outgoing::Text(t) => t,
            Outgoing::Close(c, r) => format!("<close {c} {r}>"),
        }
    }

    async fn settle() {
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn relays_output_and_input_and_resizes_and_ends_when_the_session_does() {
        let mut t = start();
        t.out.send(b"$ ".to_vec()).await.unwrap();
        assert_eq!(text(t.sent.recv().await.unwrap()), "$ ");
        t.send
            .send(Incoming::Binary(b"ls\r".to_vec()))
            .await
            .unwrap();
        assert_eq!(
            t.typed.recv().await.unwrap(),
            PtyInput::Write(b"ls\r".to_vec())
        );
        // A size that makes no sense, and a frame that isn't one of ours, are left alone; a huge one is clamped.
        for f in [
            r#"{"type":"resize","cols":1,"rows":30}"#,
            "not json",
            r#"{"type":"resize","cols":120,"rows":40}"#,
        ] {
            t.send.send(Incoming::Text(f.into())).await.unwrap();
        }
        assert_eq!(t.typed.recv().await.unwrap(), PtyInput::Resize(120, 40));
        t.send
            .send(Incoming::Text(
                r#"{"type":"resize","cols":5000,"rows":40}"#.into(),
            ))
            .await
            .unwrap();
        assert_eq!(t.typed.recv().await.unwrap(), PtyInput::Resize(1000, 40));
        // The shell exited: the pty's output ends.
        drop(t.out);
        assert_eq!(t.relay.await.unwrap(), RelayEnd::Ended);
    }

    #[tokio::test(start_paused = true)]
    async fn stops_reading_the_pty_while_384_kib_is_unacknowledged_and_goes_on_once_the_board_has_drawn_some()
     {
        let mut t = start();
        let chunk = vec![b'x'; MAX_UNACKED / 3];
        for _ in 0..4 {
            t.out.send(chunk.clone()).await.unwrap();
        }
        for _ in 0..3 {
            t.sent.recv().await.unwrap();
        }
        settle().await;
        assert!(t.sent.try_recv().is_err(), "the fourth chunk waits");
        // An acknowledgement that leaves it at the limit isn't enough.
        t.send
            .send(Incoming::Text(r#"{"type":"ack","bytes":0}"#.into()))
            .await
            .unwrap();
        settle().await;
        assert!(t.sent.try_recv().is_err());
        t.send
            .send(Incoming::Text(format!(
                r#"{{"type":"ack","bytes":{}}}"#,
                chunk.len()
            )))
            .await
            .unwrap();
        assert_eq!(text(t.sent.recv().await.unwrap()).len(), chunk.len());
        drop(t.send);
        assert_eq!(t.relay.await.unwrap(), RelayEnd::Closed);
    }

    #[tokio::test(start_paused = true)]
    async fn pings_every_15_seconds_and_a_board_that_answered_once_and_then_went_silent_for_a_minute_is_closed()
     {
        let mut t = start();
        tokio::time::advance(PING_EVERY).await;
        assert_eq!(text(t.sent.recv().await.unwrap()), PING);
        t.send
            .send(Incoming::Text(r#"{"type":"pong"}"#.into()))
            .await
            .unwrap();
        settle().await;
        // 60 seconds since its pong is still within the minute.
        for _ in 0..4 {
            tokio::time::advance(PING_EVERY).await;
            assert_eq!(text(t.sent.recv().await.unwrap()), PING);
        }
        tokio::time::advance(PING_EVERY).await;
        assert_eq!(t.relay.await.unwrap(), RelayEnd::Silent);
        assert_eq!(
            t.pings.load(Ordering::SeqCst),
            5,
            "each ping renews a tool's lease"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_board_that_never_answers_a_ping_isnt_held_to_it() {
        let mut t = start();
        for _ in 0..40 {
            tokio::time::advance(PING_EVERY).await;
            assert_eq!(text(t.sent.recv().await.unwrap()), PING);
        }
        settle().await;
        assert!(!t.relay.is_finished());
        assert_eq!(t.pings.load(Ordering::SeqCst), 40);
        drop(t.send);
        assert_eq!(t.relay.await.unwrap(), RelayEnd::Closed);
    }
}
