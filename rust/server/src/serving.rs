//! The listener's connections, held to the time Node's `http.Server` gives a request (`headersTimeout`,
//! `requestTimeout`). `axum::serve` sets none, so a client that never finishes its request would keep its connection,
//! and the host's open file, for as long as it likes, with no token.

use std::future::Future as _;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use hyper::body::{Frame, Incoming, SizeHint};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::time::{Sleep, sleep};
use tower::ServiceExt as _;

/// How long a client has to send a request.
#[derive(Debug, Clone, Copy)]
pub struct Patience {
    /// Its headers, from when the connection is made or its last request was answered.
    pub headers: Duration,
    /// Its body, from when its headers are in.
    pub body: Duration,
}

/// Node's defaults.
impl Default for Patience {
    fn default() -> Self {
        Patience {
            headers: Duration::from_secs(60),
            body: Duration::from_secs(300),
        }
    }
}

/// Serves `app` on `listener` until it's dropped; the connections already made go on. HTTP/1 alone, with its upgrades
/// (the websockets, which no time limit holds once upgraded), as the TypeScript host serves.
pub async fn serve(mut listener: TcpListener, app: Router, patience: Patience) {
    let mut http = hyper::server::conn::http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(patience.headers);
    loop {
        // axum's own, which logs a failed accept and tries again.
        let (stream, _) = axum::serve::Listener::accept(&mut listener).await;
        let app = app.clone().map_request(move |r: hyper::Request<Incoming>| {
            r.map(|body| {
                if body.is_end_stream() {
                    Body::empty()
                } else {
                    Body::new(Timed {
                        body,
                        end: Box::pin(sleep(patience.body)),
                    })
                }
            })
        });
        let connection = http
            .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
            .with_upgrades();
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::trace!("a connection ended: {e}");
            }
        });
    }
}

/// A request's body that fails once its time is up.
struct Timed {
    body: Incoming,
    end: Pin<Box<Sleep>>,
}

impl HttpBody for Timed {
    type Data = Bytes;
    type Error = axum::BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::BoxError>>> {
        if let Poll::Ready(frame) = Pin::new(&mut self.body).poll_frame(cx) {
            return Poll::Ready(frame.map(|f| f.map_err(Into::into)));
        }
        self.end
            .as_mut()
            .poll(cx)
            .map(|()| Some(Err("the request took too long to arrive".into())))
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::WebSocketUpgrade;
    use axum::routing::{get, post};
    use futures_util::StreamExt as _;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpStream;

    const SHORT: Duration = Duration::from_millis(100);
    const LONG: Duration = Duration::from_secs(600);

    async fn serving(patience: Patience) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        let app = Router::new()
            .route("/said", post(|said: String| async { said }))
            .route(
                "/socket",
                get(|ws: WebSocketUpgrade| async {
                    ws.on_upgrade(|mut socket| async move {
                        // Long after a request's headers would have had to be in.
                        sleep(SHORT * 3).await;
                        let _ = socket.send("still here".into()).await;
                    })
                }),
            );
        tokio::spawn(serve(listener, app, patience));
        at
    }

    /// What's answered to `sent`, until the server closes the connection.
    async fn answer(at: std::net::SocketAddr, sent: &str) -> String {
        let mut c = TcpStream::connect(at).await.unwrap();
        c.write_all(sent.as_bytes()).await.unwrap();
        let mut got = String::new();
        tokio::time::timeout(Duration::from_secs(20), c.read_to_string(&mut got))
            .await
            .expect("the server closes it")
            .unwrap();
        got
    }

    #[tokio::test]
    async fn a_request_whose_headers_never_finish_is_dropped() {
        let at = serving(Patience {
            headers: SHORT,
            body: LONG,
        })
        .await;
        // Some of them, none at all, and none after a request that was answered.
        answer(at, "POST /said HTTP/1.1\r\nhost: x\r\nx-a").await;
        assert_eq!(answer(at, "").await, "");
        let got = answer(
            at,
            "POST /said HTTP/1.1\r\nhost: x\r\ncontent-length: 2\r\n\r\nhi",
        )
        .await;
        assert!(
            got.starts_with("HTTP/1.1 200") && got.contains("hi"),
            "{got}"
        );
    }

    #[tokio::test]
    async fn a_request_whose_body_never_finishes_is_dropped() {
        let at = serving(Patience {
            headers: LONG,
            body: SHORT,
        })
        .await;
        let got = answer(
            at,
            "POST /said HTTP/1.1\r\nhost: x\r\ncontent-length: 9\r\n\r\nhi",
        )
        .await;
        assert!(got.starts_with("HTTP/1.1 400"), "{got}");
    }

    #[tokio::test]
    async fn a_websocket_outlives_the_time_for_a_request() {
        let at = serving(Patience {
            headers: SHORT,
            body: SHORT,
        })
        .await;
        let (mut socket, _) = tokio_tungstenite::connect_async(format!("ws://{at}/socket"))
            .await
            .unwrap();
        let said = socket.next().await.unwrap().unwrap();
        assert_eq!(said.into_text().unwrap().as_str(), "still here");
    }
}
