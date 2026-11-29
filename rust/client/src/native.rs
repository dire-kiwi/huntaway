//! The client's platform natively (the desktop app, tests, tools): websockets by async-tungstenite over async-net,
//! timers by async-io, and a plain HTTP/1.1 POST for the HTTP fallback. They run on any executor (GPUI's, a
//! `LocalPool`): async-io drives its own reactor, so no tokio runtime is needed.
//!
//! Not yet: `wss://` and `https://` (TLS) natively; the web build has them from the browser.

use std::rc::Rc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_tungstenite::tungstenite::Message;
use futures::channel::mpsc;
use futures::executor::LocalSpawner;
use futures::future::LocalBoxFuture;
use futures::task::LocalSpawnExt;
use futures::{AsyncReadExt, AsyncWriteExt, StreamExt};

use crate::runtime::{Connector, HttpPost, Rt, Runtime, Socket, SocketEvent};

/// Resolves after `duration`, on async-io's timer.
pub fn sleep(duration: Duration) -> LocalBoxFuture<'static, ()> {
    Box::pin(async move {
        async_io::Timer::after(duration).await;
    })
}

/// Milliseconds since the epoch, from the system clock.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `n` random bytes from the system's source (a webhook's signing secret): `/dev/urandom`, else the keys std draws from
/// the system for its hash maps.
pub fn random_bytes(n: usize) -> Vec<u8> {
    use std::hash::{BuildHasher, Hasher};
    use std::io::Read;
    let mut out = vec![0u8; n];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut out))
        .is_ok()
    {
        return out;
    }
    for (i, chunk) in out.chunks_mut(8).enumerate() {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_usize(i);
        let len = chunk.len();
        chunk.copy_from_slice(&h.finish().to_le_bytes()[..len]);
    }
    out
}

/// A runtime on a `LocalPool`'s spawner (tests and tools; the UI uses GPUI's executors).
pub struct LocalRuntime(pub LocalSpawner);

impl Runtime for LocalRuntime {
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        let _ = self.0.spawn_local(task);
    }

    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        sleep(duration)
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }
}

/// `ws://host[:port]/path` or `http://…` as its host, port and path.
fn split_url(url: &str) -> Result<(String, u16, String), String> {
    let (rest, default_port) = if let Some(r) = url.strip_prefix("ws://") {
        (r, 80)
    } else if let Some(r) = url.strip_prefix("http://") {
        (r, 80)
    } else if url.starts_with("wss://") || url.starts_with("https://") {
        return Err(format!(
            "{url}: TLS isn't supported by the native client yet"
        ));
    } else {
        return Err(format!("{url}: not a ws:// or http:// URL"));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.ends_with(']') || authority.starts_with('[') => (
            h.trim_matches(['[', ']']).to_owned(),
            p.parse().map_err(|_| format!("{url}: a bad port"))?,
        ),
        _ => (authority.to_owned(), default_port),
    };
    Ok((host, port, path.to_owned()))
}

/// Opens websockets with async-tungstenite; its read and write pumps run on `rt`.
pub struct NativeConnector {
    pub rt: Rt,
}

impl Connector for NativeConnector {
    fn connect(&self, url: &str) -> LocalBoxFuture<'static, Result<Socket, String>> {
        let rt = self.rt.clone();
        let url = url.to_owned();
        Box::pin(async move {
            let (host, port, _) = split_url(&url)?;
            let tcp = async_net::TcpStream::connect((host.as_str(), port))
                .await
                .map_err(|e| format!("{url}: {e}"))?;
            let (ws, _) = async_tungstenite::client_async(url.as_str(), tcp)
                .await
                .map_err(|e| format!("{url}: {e}"))?;
            let (mut sink, mut stream) = ws.split();
            let (send, text) = mpsc::unbounded::<String>();
            let (binary, bytes) = mpsc::unbounded::<Vec<u8>>();
            let (incoming, events) = mpsc::unbounded();
            rt.spawn(Box::pin(async move {
                // Each kind in order; both senders gone ends it.
                let mut outgoing =
                    futures::stream::select(text.map(Message::text), bytes.map(Message::binary));
                while let Some(message) = outgoing.next().await {
                    if sink.send(message).await.is_err() {
                        break;
                    }
                }
                // Nothing will be sent: the session dropped the connection.
                let _ = sink.close(None).await;
            }));
            rt.spawn(Box::pin(async move {
                while let Some(message) = stream.next().await {
                    let event = match message {
                        Ok(Message::Text(t)) => SocketEvent::Text(t.to_string()),
                        Ok(Message::Binary(b)) => SocketEvent::Binary(b.to_vec()),
                        Ok(Message::Close(frame)) => {
                            let why = frame.map_or("closed".to_owned(), |f| {
                                format!("closed ({}) {}", f.code, f.reason)
                            });
                            let _ = incoming.unbounded_send(SocketEvent::Closed(why));
                            return;
                        }
                        Ok(_) => continue,
                        Err(e) => {
                            let _ = incoming.unbounded_send(SocketEvent::Closed(e.to_string()));
                            return;
                        }
                    };
                    if incoming.unbounded_send(event).is_err() {
                        return;
                    }
                }
                let _ = incoming.unbounded_send(SocketEvent::Closed("the socket closed".into()));
            }));
            Ok(Socket {
                send,
                binary,
                events,
            })
        })
    }
}

/// POSTs over plain HTTP/1.1 (`Connection: close`), reading a body of a set length, chunked, or to the end.
pub struct NativeHttp;

impl HttpPost for NativeHttp {
    fn post(&self, url: &str, body: String) -> LocalBoxFuture<'static, Result<String, String>> {
        let url = url.to_owned();
        Box::pin(async move {
            let (host, port, path) = split_url(&url)?;
            let mut tcp = async_net::TcpStream::connect((host.as_str(), port))
                .await
                .map_err(|e| format!("{url}: {e}"))?;
            let request = format!(
                "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tcp.write_all(request.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            let mut response = Vec::new();
            tcp.read_to_end(&mut response)
                .await
                .map_err(|e| e.to_string())?;
            parse_response(&response).map_err(|e| format!("{url}: {e}"))
        })
    }
}

fn parse_response(response: &[u8]) -> Result<String, String> {
    let end = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("no end to the response's headers")?;
    let head = String::from_utf8_lossy(&response[..end]).to_string();
    let mut body = &response[end + 4..];
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("no status")?;
    let header = |name: &str| {
        head.lines().skip(1).find_map(|l| {
            l.split_once(':')
                .filter(|(k, _)| k.trim().eq_ignore_ascii_case(name))
                .map(|(_, v)| v.trim().to_owned())
        })
    };
    let decoded;
    if header("transfer-encoding").is_some_and(|t| t.eq_ignore_ascii_case("chunked")) {
        let mut out = Vec::new();
        loop {
            let line_end = body
                .windows(2)
                .position(|w| w == b"\r\n")
                .ok_or("a chunk without a size")?;
            let size = usize::from_str_radix(
                String::from_utf8_lossy(&body[..line_end])
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim(),
                16,
            )
            .map_err(|e| e.to_string())?;
            body = &body[line_end + 2..];
            if size == 0 {
                break;
            }
            out.extend_from_slice(body.get(..size).ok_or("a short chunk")?);
            body = body.get(size + 2..).unwrap_or(&[]);
        }
        decoded = out;
        body = &decoded;
    } else if let Some(n) = header("content-length").and_then(|n| n.parse::<usize>().ok()) {
        body = &body[..n.min(body.len())];
    }
    let text = String::from_utf8_lossy(body).to_string();
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}: {text}"));
    }
    Ok(text)
}

/// A native connector and HTTP fallback on `rt`.
pub fn platform(rt: Rt) -> (Rc<dyn Connector>, Rc<dyn HttpPost>) {
    (Rc::new(NativeConnector { rt }), Rc::new(NativeHttp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        assert_eq!(
            split_url("ws://127.0.0.1:4000/api/rpc").unwrap(),
            ("127.0.0.1".into(), 4000, "/api/rpc".into())
        );
        assert_eq!(
            split_url("http://board").unwrap(),
            ("board".into(), 80, "/".into())
        );
        assert!(split_url("wss://board/api/rpc").is_err());
    }

    #[test]
    fn reads_chunked_and_sized_bodies() {
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), "hello world");
        let sized = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nokxx";
        assert_eq!(parse_response(sized).unwrap(), "ok");
        assert!(parse_response(b"HTTP/1.1 401 Unauthorized\r\n\r\nno").is_err());
    }
}
