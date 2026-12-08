//! One RPC connection to one host (packages/client/src/session: `HostSession`, `transport.ts`, and what Effect's
//! `RpcClient.layerProtocolSocket({ retryTransientErrors: true })` does under them).
//!
//! - Requests are numbered from 0 for the session's life, with the token in their `authorization` header.
//! - A stream's chunk is acknowledged (`Ack`) once taken, so the server sends the next; a stream (or a call) nothing
//!   waits on any more is interrupted (`Interrupt`).
//! - Every 5 seconds the session pings; a connection that has said nothing (no frame of any kind) since the ping before
//!   is dead, and is closed. Any frame counts as life.
//! - A connection that drops fails what was in flight (`CallError::Disconnected`) and is opened again after 0.5 s, then
//!   longer each time (×1.5, at most 5 s), as Effect's default retry schedule. Opening again starts the schedule over.
//!   An attempt that hasn't opened after 10 s has failed.
//! - Calls made before the first connection wait for it; calls made while it is down fail at once, unless the session
//!   has an HTTP fallback (`POST /api/rpc`), which then carries them.
//! - `connected` follows the connection: what resubscribes after a drop (the board's stream) waits on it.
//!
//! What the session's state *says* (connecting, live, offline…) is set by the board's stream (board::watch), as in
//! `watchBoard`: live on its `hello`, offline when it drops.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::channel::{mpsc, oneshot};
use futures::future::{Either, LocalBoxFuture, select};
use futures::{FutureExt, Stream, StreamExt};
use huntaway_protocol::envelope::{FromServer, RequestId};
use huntaway_protocol::host::HostInfo;
use huntaway_protocol::ndjson;
use serde_json::Value;

use crate::observable::Observable;
use crate::runtime::{
    Connector, HttpPost, OPEN_TIMEOUT, Rt, SocketEvent, TaskGuard, open, rpc_http_url, spawn,
};
use crate::wire::{CallError, ClientMessage, exit_result};

/// The RPC client's ping interval, and how long a connection may be silent after a ping.
pub const PING_INTERVAL: Duration = Duration::from_secs(5);

/// The reconnect delay after `attempt` failed or dropped connections (0-based): Effect's default retry schedule,
/// `Schedule.min([Schedule.exponential(500, 1.5), Schedule.spaced(5000)])`.
pub fn reconnect_delay(attempt: u32) -> Duration {
    let ms = 500.0 * 1.5_f64.powi(attempt.min(32) as i32);
    Duration::from_millis(ms.min(5000.0) as u64)
}

/// A session's state (docs/plan/09-frontend.md, Sessions).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum SessionState {
    /// Until the board stream first says hello.
    #[default]
    Connecting,
    Live,
    /// From when the board stream dropped (ms since the epoch), and why.
    Offline {
        since: i64,
        error: String,
    },
    /// The host turned the token down: the page's own session shows the token screen.
    Unauthorized,
    /// The host speaks another protocol.
    NeedsUpdate {
        protocol: i64,
    },
}

impl SessionState {
    pub fn is_live(&self) -> bool {
        matches!(self, SessionState::Live)
    }
}

/// A session's state and what the host last said of itself (`host.info`, read on every connection).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionView {
    pub state: SessionState,
    pub info: Option<HostInfo>,
}

/// Where a session connects: a fixed URL, or one asked for on every connection (a relay ticket, single-use).
#[derive(Clone)]
pub enum Endpoint {
    Url(String),
    Dynamic(Rc<dyn Fn() -> LocalBoxFuture<'static, Result<String, String>>>),
}

impl Endpoint {
    fn url(&self) -> LocalBoxFuture<'static, Result<String, String>> {
        match self {
            Endpoint::Url(u) => futures::future::ready(Ok(u.clone())).boxed_local(),
            Endpoint::Dynamic(f) => f(),
        }
    }
}

/// How a session is made.
#[derive(Clone)]
pub struct SessionOptions {
    /// Sent on every request; none for a relayed session (its requests cross to another host as they are).
    pub token: Option<String>,
    /// Carries calls while the websocket is down: `POST` to this URL (`http(s)://<host>/api/rpc`).
    pub http: Option<(Rc<dyn HttpPost>, String)>,
    pub ping_interval: Duration,
}

impl SessionOptions {
    pub fn new(token: Option<String>) -> Self {
        SessionOptions {
            token,
            http: None,
            ping_interval: PING_INTERVAL,
        }
    }

    /// With the HTTP fallback, to the HTTP URL of the websocket URL `ws_url`.
    pub fn with_http(mut self, post: Rc<dyn HttpPost>, ws_url: &str) -> Self {
        self.http = Some((post, rpc_http_url(ws_url)));
        self
    }
}

enum Pending {
    Call(oneshot::Sender<Result<Value, CallError>>),
    Stream(mpsc::UnboundedSender<StreamItem>),
}

enum StreamItem {
    Values(Vec<Value>),
    End(Result<(), CallError>),
}

#[derive(Default)]
struct Conn {
    next_id: i64,
    pending: HashMap<i64, Pending>,
    /// The open connection's writer.
    out: Option<mpsc::UnboundedSender<String>>,
    /// Requests made before the first connection.
    queued: Vec<String>,
    /// It has been connected (calls made while it is down fail rather than wait).
    ever: bool,
    /// Why it is down.
    error: Option<String>,
}

struct Inner {
    rt: Rt,
    connector: Rc<dyn Connector>,
    endpoint: Endpoint,
    options: SessionOptions,
    conn: RefCell<Conn>,
    view: Observable<SessionView>,
    connected: Observable<bool>,
    connections: Cell<u32>,
    task: RefCell<Option<TaskGuard>>,
}

/// One host's RPC session. Clones are the same session; it closes when the last is dropped (or on [`Session::close`]).
#[derive(Clone)]
pub struct Session(Rc<Inner>);

/// How a request goes out.
enum Route {
    /// On the open connection, or queued for the first.
    Socket,
    Http(Rc<dyn HttpPost>, String),
    Down(String),
}

impl Session {
    /// A session to `endpoint`, connecting at once.
    pub fn new(
        rt: Rt,
        connector: Rc<dyn Connector>,
        endpoint: Endpoint,
        options: SessionOptions,
    ) -> Session {
        let inner = Rc::new(Inner {
            rt: rt.clone(),
            connector,
            endpoint,
            options,
            conn: RefCell::new(Conn::default()),
            view: Observable::new(SessionView::default()),
            connected: Observable::new(false),
            connections: Cell::new(0),
            task: RefCell::new(None),
        });
        let guard = spawn(&*rt, run(Rc::downgrade(&inner)));
        *inner.task.borrow_mut() = Some(guard);
        Session(inner)
    }

    /// Stops connecting, and fails what is in flight.
    pub fn close(&self) {
        self.0.task.borrow_mut().take();
        self.0.disconnected("the session closed".into());
    }

    /// The session's state and what its host says of itself.
    pub fn view(&self) -> &Observable<SessionView> {
        &self.0.view
    }

    /// Whether the connection is open now.
    pub fn connected(&self) -> &Observable<bool> {
        &self.0.connected
    }

    /// How many times it has connected.
    pub fn connections(&self) -> u32 {
        self.0.connections.get()
    }

    pub fn runtime(&self) -> &Rt {
        &self.0.rt
    }

    /// Sets the state, keeping what the host said of itself.
    pub fn set_state(&self, state: SessionState) {
        self.0.view.update(|v| {
            if v.state == state {
                return false;
            }
            v.state = state;
            true
        });
    }

    /// Marks it offline from now.
    pub fn set_offline(&self, error: String) {
        let since = self.0.rt.now_ms();
        self.set_state(SessionState::Offline { since, error });
    }

    /// Resolves once the connection is open (at once if it is).
    pub async fn wait_connected(&self) {
        self.0.connected.wait_until(|c| c.then_some(())).await
    }

    fn route(&self) -> Route {
        let conn = self.0.conn.borrow();
        if conn.out.is_some() {
            return Route::Socket;
        }
        // The first connection, not refused yet: calls wait for it, as the web app's (which has no fallback) do, and
        // so go over the socket the page's checks watch.
        if !conn.ever && conn.error.is_none() {
            return Route::Socket;
        }
        if let Some((post, url)) = &self.0.options.http {
            return Route::Http(post.clone(), url.clone());
        }
        if !conn.ever {
            return Route::Socket;
        }
        Route::Down(conn.error.clone().unwrap_or_else(|| "not connected".into()))
    }

    fn request_line(&self, id: i64, method: &str, payload: Value) -> String {
        let headers = match &self.0.options.token {
            Some(t) => vec![("authorization".to_owned(), format!("Bearer {t}"))],
            None => vec![],
        };
        ClientMessage::Request {
            id,
            tag: method.to_owned(),
            payload,
            headers,
        }
        .to_line()
    }

    fn next_id(&self) -> i64 {
        let mut conn = self.0.conn.borrow_mut();
        let id = conn.next_id;
        conn.next_id += 1;
        id
    }

    /// Calls `method` with `payload`, and answers its value (`null` for a method that answers nothing).
    pub fn call(
        &self,
        method: &str,
        payload: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        let id = self.next_id();
        let line = self.request_line(id, method, payload);
        match self.route() {
            Route::Down(why) => {
                futures::future::ready(Err(CallError::Disconnected(why))).boxed_local()
            }
            Route::Http(post, url) => {
                async move { http_call(&*post, &url, id, line).await }.boxed_local()
            }
            Route::Socket => {
                let (tx, rx) = oneshot::channel();
                self.0
                    .conn
                    .borrow_mut()
                    .pending
                    .insert(id, Pending::Call(tx));
                self.0.write(line);
                let guard = Interrupter {
                    session: Rc::downgrade(&self.0),
                    id,
                    done: false,
                };
                async move {
                    let mut guard = guard;
                    let r = rx.await.unwrap_or_else(|_| {
                        Err(CallError::Disconnected("the session closed".into()))
                    });
                    guard.done = true;
                    r
                }
                .boxed_local()
            }
        }
    }

    /// [`Session::call`] for what connecting waits on (a health check, a ticket, `host.info`): over the HTTP fallback,
    /// where no ping finds a dead server, it fails after [`OPEN_TIMEOUT`], so that it can be asked again.
    pub fn call_connecting(
        &self,
        method: &str,
        payload: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        let over_http = matches!(self.route(), Route::Http(..));
        let call = self.call(method, payload);
        if !over_http {
            return call;
        }
        let timeout = self.0.rt.sleep(OPEN_TIMEOUT);
        async move {
            match select(call, timeout).await {
                Either::Left((r, _)) => r,
                Either::Right(_) => Err(CallError::Disconnected("the server didn't answer".into())),
            }
        }
        .boxed_local()
    }

    /// Whether `other` is this same session.
    pub fn is(&self, other: &Session) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Calls a streaming method: its values as they come, then its end (`None`, or an error and then `None`).
    pub fn stream(&self, method: &str, payload: Value) -> RpcStream {
        let id = self.next_id();
        let line = self.request_line(id, method, payload);
        let (tx, rx) = mpsc::unbounded();
        match self.route() {
            Route::Socket => {
                self.0
                    .conn
                    .borrow_mut()
                    .pending
                    .insert(id, Pending::Stream(tx));
                self.0.write(line);
            }
            Route::Http(..) | Route::Down(_) => {
                let why = self
                    .0
                    .conn
                    .borrow()
                    .error
                    .clone()
                    .unwrap_or_else(|| "not connected".into());
                let _ = tx.unbounded_send(StreamItem::End(Err(CallError::Disconnected(why))));
            }
        }
        RpcStream {
            rx,
            buffer: Default::default(),
            guard: Interrupter {
                session: Rc::downgrade(&self.0),
                id,
                done: false,
            },
            ended: false,
        }
    }
}

impl Inner {
    fn write(&self, line: String) {
        let mut conn = self.conn.borrow_mut();
        match &conn.out {
            Some(out) => {
                let _ = out.unbounded_send(line);
            }
            None => conn.queued.push(line),
        }
    }

    fn connected(&self, out: mpsc::UnboundedSender<String>) {
        {
            let mut conn = self.conn.borrow_mut();
            for line in conn.queued.drain(..) {
                let _ = out.unbounded_send(line);
            }
            conn.out = Some(out);
            conn.ever = true;
            conn.error = None;
        }
        self.connections.set(self.connections.get() + 1);
        self.connected.set_if_changed(true);
    }

    fn disconnected(&self, why: String) {
        let pending = {
            let mut conn = self.conn.borrow_mut();
            conn.out = None;
            conn.error = Some(why.clone());
            // A request queued for the first connection stays queued: it is still the first.
            std::mem::take(&mut conn.pending)
        };
        self.connected.set_if_changed(false);
        for (_, p) in pending {
            p.end(Err(CallError::Disconnected(why.clone())));
        }
    }

    fn dispatch(&self, message: FromServer) {
        match message {
            FromServer::Chunk { request_id, values } => {
                let Some(id) = number(&request_id) else {
                    return;
                };
                let conn = self.conn.borrow();
                if let Some(Pending::Stream(tx)) = conn.pending.get(&id)
                    && tx.unbounded_send(StreamItem::Values(values)).is_ok()
                    && let Some(out) = &conn.out
                {
                    let _ = out.unbounded_send(ClientMessage::Ack { request_id: id }.to_line());
                }
            }
            FromServer::Exit { request_id, exit } => {
                let Some(id) = number(&request_id) else {
                    return;
                };
                let pending = self.conn.borrow_mut().pending.remove(&id);
                if let Some(p) = pending {
                    p.end(exit_result(exit));
                }
            }
            FromServer::Defect { defect } => {
                let pending = std::mem::take(&mut self.conn.borrow_mut().pending);
                for (_, p) in pending {
                    p.end(Err(CallError::Died(defect.clone())));
                }
            }
            FromServer::Pong => {}
        }
    }

    /// A message read as JSON: dispatched, or, when it isn't a message, failing the request it names.
    fn receive(&self, v: Value) {
        let id = v.get("requestId").and_then(|id| match id {
            Value::String(s) => s.parse().ok(),
            other => other.as_i64(),
        });
        match serde_json::from_value::<FromServer>(v) {
            Ok(m) => self.dispatch(m),
            Err(e) => self.unreadable(id, format!("a message this client can't read: {e}")),
        }
    }

    /// A message that can't be read: fails the request it answers, when that can be told (and stops it at the server,
    /// a stream otherwise waiting for its chunk's `Ack`), else every request in flight, as Effect's client does. The
    /// other requests read on, so their streams are not subscribed again.
    fn unreadable(&self, id: Option<i64>, why: String) {
        log::warn!("{why}");
        let Some(id) = id else {
            let pending = std::mem::take(&mut self.conn.borrow_mut().pending);
            for (_, p) in pending {
                p.end(Err(CallError::Decode(why.clone())));
            }
            return;
        };
        let Some(p) = self.conn.borrow_mut().pending.remove(&id) else {
            return;
        };
        if let Some(out) = &self.conn.borrow().out {
            let _ = out.unbounded_send(ClientMessage::Interrupt { request_id: id }.to_line());
        }
        p.end(Err(CallError::Decode(why)));
    }

    /// Something stopped waiting on request `id`: forgets it, and tells the server.
    fn interrupt(&self, id: i64) {
        let mut conn = self.conn.borrow_mut();
        if conn.pending.remove(&id).is_none() {
            return;
        }
        let line = ClientMessage::Interrupt { request_id: id }.to_line();
        if let Some(out) = &conn.out {
            let _ = out.unbounded_send(line);
        } else {
            // Not sent yet: take the request back out of the queue.
            let marker = format!("{{\"_tag\":\"Request\",\"id\":{id},");
            conn.queued.retain(|l| !l.starts_with(&marker));
        }
    }
}

impl Pending {
    fn end(self, result: Result<Value, CallError>) {
        match self {
            Pending::Call(tx) => {
                let _ = tx.send(result);
            }
            Pending::Stream(tx) => {
                let _ = tx.unbounded_send(StreamItem::End(result.map(|_| ())));
            }
        }
    }
}

fn number(id: &RequestId) -> Option<i64> {
    match id {
        RequestId::Number(n) => Some(*n),
        RequestId::String(s) => s.parse().ok(),
    }
}

/// Interrupts its request when dropped before the request ended.
struct Interrupter {
    session: Weak<Inner>,
    id: i64,
    done: bool,
}

impl Drop for Interrupter {
    fn drop(&mut self) {
        if !self.done
            && let Some(s) = self.session.upgrade()
        {
            s.interrupt(self.id);
        }
    }
}

/// A streaming call's values (see [`Session::stream`]). Dropping it before it ends interrupts it.
pub struct RpcStream {
    rx: mpsc::UnboundedReceiver<StreamItem>,
    buffer: std::collections::VecDeque<Value>,
    guard: Interrupter,
    ended: bool,
}

impl Stream for RpcStream {
    type Item = Result<Value, CallError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            if let Some(v) = self.buffer.pop_front() {
                return Poll::Ready(Some(Ok(v)));
            }
            if self.ended {
                return Poll::Ready(None);
            }
            match self.rx.poll_next_unpin(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(StreamItem::Values(values))) => self.buffer.extend(values),
                Poll::Ready(Some(StreamItem::End(result))) => {
                    self.ended = true;
                    self.guard.done = true;
                    if let Err(e) = result {
                        return Poll::Ready(Some(Err(e)));
                    }
                }
                Poll::Ready(None) => {
                    self.ended = true;
                    self.guard.done = true;
                    return Poll::Ready(Some(Err(CallError::Disconnected(
                        "the session closed".into(),
                    ))));
                }
            }
        }
    }
}

/// The connection loop: open, serve until it drops, wait, open again; until the session goes.
async fn run(session: Weak<Inner>) {
    let mut attempt = 0u32;
    loop {
        let Some((url, connector, rt)) = session
            .upgrade()
            .map(|s| (s.endpoint.url(), s.connector.clone(), s.rt.clone()))
        else {
            return;
        };
        let opened = match url.await {
            Ok(url) => open(&rt, &*connector, &url).await,
            Err(e) => Err(e),
        };
        match opened {
            Ok(socket) => {
                attempt = 0;
                let why = serve(&session, &rt, socket).await;
                let Some(s) = session.upgrade() else { return };
                log::info!("the connection dropped: {why}");
                s.disconnected(why);
            }
            // Opening failed: what's in flight waits (as a transient error in Effect's client).
            Err(e) => {
                log::debug!("couldn't connect: {e}");
                // Before it was ever up, calls go over the HTTP fallback from now on (see `route`).
                if let Some(s) = session.upgrade() {
                    let mut conn = s.conn.borrow_mut();
                    if !conn.ever {
                        conn.error = Some(e.to_string());
                    }
                }
            }
        }
        rt.sleep(reconnect_delay(attempt)).await;
        attempt = attempt.saturating_add(1);
    }
}

/// Serves one open connection until it drops; answers why.
async fn serve(session: &Weak<Inner>, rt: &Rt, socket: crate::runtime::Socket) -> String {
    let crate::runtime::Socket {
        send, mut events, ..
    } = socket;
    let ping = match session.upgrade() {
        Some(s) => {
            s.connected(send.clone());
            s.options.ping_interval
        }
        None => return "the session closed".into(),
    };
    let mut parser = ndjson::Parser::new(ndjson::RPC_MAX_MESSAGE);
    let mut last_seen = rt.now_ms();
    let mut awaiting = false;
    let mut tick = rt.sleep(ping).fuse();
    loop {
        futures::select_biased! {
            event = events.next() => {
                let bytes = match event {
                    Some(SocketEvent::Text(t)) => t.into_bytes(),
                    Some(SocketEvent::Binary(b)) => b,
                    Some(SocketEvent::Closed(why)) => return why,
                    None => return "the socket closed".into(),
                };
                let Some(s) = session.upgrade() else { return "the session closed".into() };
                match parser.decode_lines(&bytes) {
                    Ok(lines) => {
                        if !lines.is_empty() {
                            last_seen = rt.now_ms();
                            awaiting = false;
                        }
                        for line in lines {
                            match line {
                                Ok(v) => s.receive(v),
                                Err(bad) => s.unreadable(
                                    bad.request_id.as_deref().and_then(|id| id.parse().ok()),
                                    format!("a message this client can't read: {}", bad.error),
                                ),
                            }
                        }
                    }
                    // A line past the limit: Effect's client fails what is in flight ("Error decoding message") and
                    // reads on.
                    Err(e) => s.unreadable(None, format!("{e:?}")),
                }
            }
            _ = tick => {
                if awaiting && rt.now_ms() - last_seen > ping.as_millis() as i64 {
                    return "ping timeout".into();
                }
                awaiting = true;
                let _ = send.unbounded_send(ClientMessage::Ping.to_line());
                tick = rt.sleep(ping).fuse();
            }
        }
    }
}

/// A call over the HTTP fallback: the request POSTed, its exit read from the NDJSON answer.
async fn http_call(
    post: &dyn HttpPost,
    url: &str,
    id: i64,
    line: String,
) -> Result<Value, CallError> {
    let body = post
        .post(url, line)
        .await
        .map_err(CallError::Disconnected)?;
    let mut parser = ndjson::Parser::new(ndjson::RPC_MAX_MESSAGE);
    let mut body = body.into_bytes();
    if !body.ends_with(b"\n") {
        body.push(b'\n');
    }
    let lines = parser
        .decode_lines(&body)
        .map_err(|e| CallError::Decode(format!("{e:?}")))?;
    for line in lines {
        let v = match line {
            Ok(v) => v,
            Err(bad) if bad.request_id.as_deref().and_then(|r| r.parse().ok()) == Some(id) => {
                return Err(CallError::Decode(format!(
                    "a message this client can't read: {}",
                    bad.error
                )));
            }
            Err(_) => continue,
        };
        match serde_json::from_value::<FromServer>(v) {
            Ok(FromServer::Exit { request_id, exit }) if number(&request_id) == Some(id) => {
                return exit_result(exit);
            }
            Ok(FromServer::Defect { defect }) => return Err(CallError::Died(defect)),
            _ => {}
        }
    }
    Err(CallError::Decode("the answer had no exit".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::Runtime as _;
    use crate::testing::{FakeHost, TestRuntime};
    use serde_json::json;

    fn session(rt: &Rc<TestRuntime>, a: &FakeHost) -> Session {
        Session::new(
            rt.clone(),
            Rc::new(a.clone()),
            Endpoint::Url("ws://host-a/api/rpc".into()),
            SessionOptions::new(Some("t".into())),
        )
    }

    /// Runs `f` on the test runtime; its result once it has ended.
    fn run<T: 'static>(
        rt: &Rc<TestRuntime>,
        f: LocalBoxFuture<'static, T>,
    ) -> Rc<RefCell<Option<T>>> {
        let out = Rc::new(RefCell::new(None));
        let o = out.clone();
        rt.spawn(Box::pin(async move { *o.borrow_mut() = Some(f.await) }));
        rt.run();
        out
    }

    #[test]
    fn reconnects_after_half_a_second_then_longer_up_to_five() {
        let delays: Vec<u64> = (0..8)
            .map(|n| reconnect_delay(n).as_millis() as u64)
            .collect();
        assert_eq!(delays, [500, 750, 1125, 1687, 2531, 3796, 5000, 5000]);
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.drop_connection();
        let s = session(&rt, &a);
        rt.run();
        assert!(!s.connected().get());
        rt.advance(500 + 750 + 1125);
        assert_eq!(a.connections(), 0);
        a.reconnect();
        rt.advance(1686);
        assert_eq!(a.connections(), 0);
        rt.advance(1);
        assert_eq!(a.connections(), 1);
        assert!(s.connected().get());
    }

    /// The first connection never opens nor fails; the ones after reach `host`.
    struct StuckOnce {
        host: FakeHost,
        asked: Cell<u32>,
        /// Dropped with the stuck attempt.
        stuck: RefCell<Option<oneshot::Sender<()>>>,
    }

    impl Connector for StuckOnce {
        fn connect(
            &self,
            url: &str,
        ) -> LocalBoxFuture<'static, Result<crate::runtime::Socket, String>> {
            self.asked.set(self.asked.get() + 1);
            match self.stuck.take() {
                Some(tx) => async move {
                    let _tx = tx;
                    futures::future::pending().await
                }
                .boxed_local(),
                None => self.host.connect(url),
            }
        }
    }

    #[test]
    fn a_socket_that_never_opens_is_given_up_after_ten_seconds_and_tried_again() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let (tx, mut gone) = oneshot::channel();
        let connector = Rc::new(StuckOnce {
            host: a.clone(),
            asked: Cell::new(0),
            stuck: RefCell::new(Some(tx)),
        });
        let s = Session::new(
            rt.clone(),
            connector.clone(),
            Endpoint::Url("ws://host-a/api/rpc".into()),
            SessionOptions::new(Some("t".into())),
        );
        let health = run(&rt, s.call("public.health", Value::Null));
        rt.advance(9_999);
        assert_eq!(connector.asked.get(), 1);
        assert_eq!(gone.try_recv(), Ok(None));
        rt.advance(1);
        // The attempt is dropped (its socket with it), and the next comes after the usual wait.
        assert!(gone.try_recv().is_err());
        rt.advance(499);
        assert_eq!(connector.asked.get(), 1);
        rt.advance(1);
        assert_eq!((connector.asked.get(), a.connections()), (2, 1));
        assert!(s.connected().get());
        assert!(health.borrow().clone().unwrap().is_ok());
    }

    /// An HTTP fallback whose server takes the request and never answers.
    struct SilentHttp;

    impl HttpPost for SilentHttp {
        fn post(&self, _: &str, _: String) -> LocalBoxFuture<'static, Result<String, String>> {
            futures::future::pending().boxed_local()
        }
    }

    #[test]
    fn what_connecting_waits_on_gives_up_on_a_silent_http_fallback() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let s = Session::new(
            rt.clone(),
            Rc::new(a.clone()),
            Endpoint::Url("ws://host-a/api/rpc".into()),
            SessionOptions::new(None).with_http(Rc::new(SilentHttp), "ws://host-a/api/rpc"),
        );
        rt.run();
        a.drop_connection();
        rt.run();
        let asked = run(&rt, s.call_connecting("host.info", Value::Null));
        let long = run(&rt, s.call("projects.clone", Value::Null));
        rt.advance(9_999);
        assert!(asked.borrow().is_none());
        rt.advance(1);
        assert!(matches!(
            asked.borrow().clone(),
            Some(Err(CallError::Disconnected(_)))
        ));
        // A call the user made may take as long as it takes.
        assert!(long.borrow().is_none());
    }

    #[test]
    fn a_call_before_the_first_connection_waits_and_one_while_it_is_down_fails() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.drop_connection();
        let s = session(&rt, &a);
        let first = run(&rt, s.call("public.health", Value::Null));
        assert!(first.borrow().is_none());
        a.reconnect();
        rt.advance(500);
        assert_eq!(
            first.borrow().clone().unwrap().unwrap()["host_id"],
            "host-a"
        );
        // In flight when it drops: fails. Made while it is down: fails at once.
        a.on("slow", |_| Box::pin(futures::future::pending()));
        let slow = run(&rt, s.call("slow", Value::Null));
        a.drop_connection();
        rt.run();
        assert!(matches!(
            slow.borrow().clone().unwrap(),
            Err(CallError::Disconnected(_))
        ));
        let down = run(&rt, s.call("public.health", Value::Null));
        assert!(matches!(
            down.borrow().clone().unwrap(),
            Err(CallError::Disconnected(_))
        ));
    }

    #[test]
    fn a_silent_connection_is_dead_after_a_ping_goes_unanswered() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let s = session(&rt, &a);
        rt.run();
        rt.advance(5_000);
        // A ping every five seconds, answered.
        assert_eq!(
            a.received().iter().filter(|m| m["_tag"] == "Ping").count(),
            1
        );
        rt.advance(5_000);
        assert!(s.connected().get());
        a.go_silent();
        rt.advance(5_000);
        assert!(s.connected().get());
        rt.advance(5_000);
        assert!(!s.connected().get(), "dead once a ping went unanswered");
        // And opened again.
        rt.advance(500);
        assert!(s.connected().get());
        assert_eq!(a.connections(), 2);
    }

    #[test]
    fn a_stream_nothing_reads_any_more_is_interrupted_and_its_chunks_were_acked() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let s = session(&rt, &a);
        let mut stream = s.stream("board.watch", json!({}));
        let first = run(
            &rt,
            Box::pin(async move {
                let v = stream.next().await;
                (v, stream)
            }),
        );
        let (hello, stream) = first.borrow_mut().take().unwrap();
        assert_eq!(hello.unwrap().unwrap()["type"], "hello");
        let acks = a.received().iter().filter(|m| m["_tag"] == "Ack").count();
        assert_eq!(acks, 2, "hello and the snapshot came in two chunks");
        drop(stream);
        rt.run();
        assert_eq!(
            a.received().last().cloned().unwrap(),
            json!({"_tag": "Interrupt", "requestId": 0})
        );
    }

    #[test]
    fn a_methods_error_and_a_defect_come_back_as_they_were_sent() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.answer("tasks.get", |_| {
            Err(json!({"_tag": "NotFound", "what": "task", "id": "x"}))
        });
        let s = session(&rt, &a);
        let failed = run(&rt, s.call("tasks.get", json!({"id": "x"})));
        assert!(
            failed
                .borrow()
                .clone()
                .unwrap()
                .unwrap_err()
                .is_tagged("NotFound")
        );
        let died = run(&rt, s.call("nope.nothing", Value::Null));
        assert_eq!(
            died.borrow().clone().unwrap(),
            Err(CallError::Died(json!("Unknown request tag: nope.nothing")))
        );
    }

    #[test]
    fn a_message_that_cant_be_read_fails_only_its_own_request() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let s = session(&rt, &a);
        let mut watch = s.stream("board.watch", json!({}));
        let got = Rc::new(RefCell::new(vec![]));
        let g = got.clone();
        let watching = run(
            &rt,
            Box::pin(async move {
                while let Some(v) = watch.next().await {
                    g.borrow_mut().push(v);
                }
            }),
        );
        assert_eq!(got.borrow().len(), 2, "hello and the snapshot");
        a.on("slow", |_| Box::pin(futures::future::pending()));
        let slow = run(&rt, s.call("slow", Value::Null));
        let bad = run(&rt, s.call("slow", Value::Null));
        let watch_id = 0;
        let bad_id = 2;
        // An emoji cut in half, as the TypeScript host sends a stored string, reads as U+FFFD.
        a.send_text(&format!(
            "{{\"_tag\":\"Chunk\",\"requestId\":\"{watch_id}\",\"values\":[{{\"type\":\"x\",\"text\":\"abc\\ud83d\"}}]}}\n"
        ));
        // Deeper than anything reads: only the call it answers fails, and the server is told to stop it.
        let levels = huntaway_protocol::json_text::MAX_DEPTH + 1;
        a.send_text(&format!(
            "{{\"_tag\":\"Exit\",\"requestId\":\"{bad_id}\",\"exit\":{{\"_tag\":\"Success\",\"value\":{}1{}}}}}\n",
            "[".repeat(levels),
            "]".repeat(levels)
        ));
        // A message that is JSON but not a message: the same.
        let odd = run(&rt, s.call("slow", Value::Null));
        a.send_text("{\"_tag\":\"Exit\",\"requestId\":\"3\",\"exit\":{\"_tag\":\"Nope\"}}\n");
        rt.run();
        assert_eq!(got.borrow()[2].as_ref().unwrap()["text"], "abc\u{fffd}");
        assert!(
            matches!(bad.borrow().clone(), Some(Err(CallError::Decode(why))) if why.contains("levels deep"))
        );
        assert!(matches!(
            odd.borrow().clone(),
            Some(Err(CallError::Decode(_)))
        ));
        assert!(slow.borrow().is_none(), "the other call still waits");
        assert!(watching.borrow().is_none(), "the stream still runs");
        assert!(s.connected().get());
        assert!(
            a.received()
                .contains(&json!({"_tag": "Interrupt", "requestId": bad_id}))
        );
        // A chunk of a stream that can't be read ends that stream.
        a.send_text(&format!(
            "{{\"_tag\":\"Chunk\",\"requestId\":\"{watch_id}\",\"values\":[{}]}}\n",
            "[".repeat(levels)
        ));
        rt.run();
        assert!(watching.borrow().is_some());
        assert!(matches!(
            got.borrow().last(),
            Some(Err(CallError::Decode(_)))
        ));
        assert!(slow.borrow().is_none());
        // A line whose request can't be told fails what is in flight, as Effect's client does.
        a.send_text("{nope\n");
        rt.run();
        assert!(matches!(
            slow.borrow().clone(),
            Some(Err(CallError::Decode(_)))
        ));
    }

    struct FakeHttp(Rc<RefCell<Vec<String>>>);

    impl HttpPost for FakeHttp {
        fn post(&self, url: &str, body: String) -> LocalBoxFuture<'static, Result<String, String>> {
            self.0.borrow_mut().push(format!("{url} {body}"));
            let id = serde_json::from_str::<Value>(&body).unwrap()["id"].clone();
            let line = format!(
                "{{\"_tag\":\"Exit\",\"requestId\":{id},\"exit\":{{\"_tag\":\"Success\",\"value\":\"over http\"}}}}\n"
            );
            Box::pin(async move { Ok(line) })
        }
    }

    #[test]
    fn calls_go_over_http_while_the_websocket_is_down() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.drop_connection();
        let posted = Rc::new(RefCell::new(vec![]));
        let s = Session::new(
            rt.clone(),
            Rc::new(a.clone()),
            Endpoint::Url("ws://host-a/api/rpc".into()),
            SessionOptions::new(Some("t".into()))
                .with_http(Rc::new(FakeHttp(posted.clone())), "ws://host-a/api/rpc"),
        );
        // Its first connection is refused.
        rt.advance(0);
        let r = run(&rt, s.call("host.info", Value::Null));
        assert_eq!(r.borrow().clone().unwrap(), Ok(json!("over http")));
        assert_eq!(posted.borrow().len(), 1);
        assert!(posted.borrow()[0].starts_with(
            "http://host-a/api/rpc {\"_tag\":\"Request\",\"id\":0,\"tag\":\"host.info\""
        ));
        assert!(posted.borrow()[0].contains("[[\"authorization\",\"Bearer t\"]]"));
        // Once it is up, the websocket.
        a.reconnect();
        rt.advance(500);
        let r = run(&rt, s.call("host.info", Value::Null));
        assert_eq!(r.borrow().clone().unwrap().unwrap()["host_id"], "host-a");
        assert_eq!(posted.borrow().len(), 1);
    }
}
