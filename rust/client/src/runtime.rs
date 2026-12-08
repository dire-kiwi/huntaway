//! What the client needs of the platform it runs on: an executor for its loops and timers ([`Runtime`]), websockets
//! ([`Connector`]) and, for the HTTP fallback, a POST ([`HttpPost`]). `crate::web` has the browser's, `crate::native`
//! async-io's (any executor), huntaway-ui GPUI's executors, and the tests a fake host on a clock they move.

use std::rc::Rc;
use std::time::Duration;

use futures::channel::mpsc;
use futures::future::{AbortHandle, Abortable, Either, LocalBoxFuture, select};

/// Spawning, sleeping and the time. Everything runs on one thread (the UI's), so futures need not be `Send`.
pub trait Runtime: 'static {
    fn spawn(&self, task: LocalBoxFuture<'static, ()>);
    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()>;
    /// Milliseconds since the epoch.
    fn now_ms(&self) -> i64;
}

pub type Rt = Rc<dyn Runtime>;

/// A spawned task, stopped when this is dropped.
#[must_use = "the task stops when its guard is dropped"]
pub struct TaskGuard(AbortHandle);

impl TaskGuard {
    /// Lets the task run on its own until it ends.
    pub fn detach(self) {
        std::mem::forget(self);
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Spawns `task` on `rt`, stopped when the guard is dropped.
pub fn spawn(rt: &dyn Runtime, task: impl std::future::Future<Output = ()> + 'static) -> TaskGuard {
    let (handle, registration) = AbortHandle::new_pair();
    let task = Abortable::new(task, registration);
    rt.spawn(Box::pin(async move {
        let _ = task.await;
    }));
    TaskGuard(handle)
}

/// What came on a socket.
#[derive(Debug, Clone, PartialEq)]
pub enum SocketEvent {
    Text(String),
    Binary(Vec<u8>),
    /// It closed (by either end), or failed: why. Nothing comes after.
    Closed(String),
}

/// An open websocket: text frames to send (dropping the sender closes it), binary frames to send (the terminal's
/// input), and what comes. The events end with `Closed`, or just end.
pub struct Socket {
    pub send: mpsc::UnboundedSender<String>,
    pub binary: mpsc::UnboundedSender<Vec<u8>>,
    pub events: mpsc::UnboundedReceiver<SocketEvent>,
}

/// The close code and reason in a [`SocketEvent::Closed`]'s text (`closed (1000) reason`), when the other end sent
/// one.
pub fn close_code(why: &str) -> Option<(u16, &str)> {
    let rest = why.strip_prefix("closed (")?;
    let (code, reason) = rest.split_once(')')?;
    Some((code.parse().ok()?, reason.trim_start()))
}

/// Opens websockets.
pub trait Connector: 'static {
    /// Opens `url` (`ws(s)://<host>/api/rpc`); fails if it can't be opened (the host is down, refused the upgrade).
    /// It sets no time limit ([`open`] does); dropping the future before it ends closes the socket.
    fn connect(&self, url: &str) -> LocalBoxFuture<'static, Result<Socket, String>>;
}

/// How long opening a websocket may take (Effect's `openTimeout`), and a call over the HTTP fallback that reconnecting
/// waits on: a server that takes the connection and never answers is tried again, as one that is down.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// Opens `url`, for at most [`OPEN_TIMEOUT`]. Giving up drops the connector's future, which closes what it had opened.
pub async fn open(rt: &Rt, connector: &dyn Connector, url: &str) -> Result<Socket, String> {
    match select(connector.connect(url), rt.sleep(OPEN_TIMEOUT)).await {
        Either::Left((opened, _)) => opened,
        Either::Right(_) => Err(format!("{url}: timed out opening the socket")),
    }
}

/// POSTs an NDJSON body and answers the response's body: the HTTP fallback's transport (`POST /api/rpc`).
pub trait HttpPost: 'static {
    fn post(&self, url: &str, body: String) -> LocalBoxFuture<'static, Result<String, String>>;
}

/// `http(s)://host[:port][/…]` or `ws(s)://…/api/rpc` as the websocket URL of its RPC (`ws(s)://host/api/rpc`), as
/// `rpcUrl` (apps/web/src/state/auth.ts) makes it from the page's location.
pub fn rpc_ws_url(server: &str) -> String {
    let s = server.trim().trim_end_matches('/');
    let s = s.strip_suffix("/api/rpc").unwrap_or(s);
    let s = if let Some(rest) = s.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = s.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if s.starts_with("ws://") || s.starts_with("wss://") {
        s.to_owned()
    } else {
        format!("ws://{s}")
    };
    format!("{s}/api/rpc")
}

/// The HTTP URL of a websocket URL's RPC (`ws://h/api/rpc` → `http://h/api/rpc`): where the HTTP fallback POSTs.
pub fn rpc_http_url(ws_url: &str) -> String {
    if let Some(rest) = ws_url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = ws_url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        ws_url.to_owned()
    }
}

/// The URL of `path` (`/api/relay/<ticket>`, `/api/terminal/<ticket>`) on the server whose RPC is at `ws_url`.
pub fn socket_url(ws_url: &str, path: &str) -> String {
    format!(
        "{}{path}",
        ws_url
            .trim_end_matches('/')
            .strip_suffix("/api/rpc")
            .unwrap_or(ws_url)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_close_code() {
        assert_eq!(close_code("closed (1000) "), Some((1000, "")));
        assert_eq!(close_code("closed (1011) no tmux"), Some((1011, "no tmux")));
        assert_eq!(close_code("closed"), None);
        assert_eq!(close_code("the socket closed"), None);
    }

    #[test]
    fn makes_the_rpc_urls() {
        assert_eq!(
            rpc_ws_url("http://127.0.0.1:4000"),
            "ws://127.0.0.1:4000/api/rpc"
        );
        assert_eq!(
            rpc_ws_url("https://board.example/"),
            "wss://board.example/api/rpc"
        );
        assert_eq!(rpc_ws_url("ws://h:1/api/rpc"), "ws://h:1/api/rpc");
        assert_eq!(rpc_ws_url("h:1"), "ws://h:1/api/rpc");
        assert_eq!(
            rpc_http_url("wss://b.example/api/rpc"),
            "https://b.example/api/rpc"
        );
        assert_eq!(rpc_http_url("ws://h:1/api/rpc"), "http://h:1/api/rpc");
        assert_eq!(
            socket_url("ws://h:1/api/rpc", "/api/relay/t%2F1"),
            "ws://h:1/api/relay/t%2F1"
        );
    }
}
