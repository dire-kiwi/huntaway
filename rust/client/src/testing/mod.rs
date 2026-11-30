//! What the client's tests run on (packages/client/test): a runtime whose clock they move ([`TestRuntime`], for
//! `TestClock`), and an in-memory host that speaks the wire ([`FakeHost`], for fakeHost.ts): it answers `board.watch`
//! from a snapshot and a log of events as the server does (replay after `since` from the same boot, else a snapshot),
//! and lets a test drop the connection, bring it back, or turn the token down.

pub mod fixtures;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::executor::{LocalPool, LocalSpawner};
use futures::future::LocalBoxFuture;
use futures::task::LocalSpawnExt;
use huntaway_protocol::envelope::{Cause, Exit, FromClient, FromServer, RequestId};
use serde_json::{Value, json};

use crate::runtime::{Connector, Runtime, Socket, SocketEvent};

/// A single-threaded executor and a clock that moves only when the test says.
pub struct TestRuntime {
    pool: RefCell<LocalPool>,
    spawner: LocalSpawner,
    now: Cell<i64>,
    timers: RefCell<Vec<(i64, u64, oneshot::Sender<()>)>>,
    order: Cell<u64>,
}

impl TestRuntime {
    pub fn new() -> Rc<TestRuntime> {
        let pool = LocalPool::new();
        let spawner = pool.spawner();
        Rc::new(TestRuntime {
            pool: RefCell::new(pool),
            spawner,
            now: Cell::new(1_795_000_000_000),
            timers: RefCell::new(Vec::new()),
            order: Cell::new(0),
        })
    }

    /// Runs everything that can run without the clock moving.
    pub fn run(&self) {
        self.pool.borrow_mut().run_until_stalled();
    }

    /// Moves the clock on by `ms`, firing the timers due on the way in order, and runs what they wake.
    pub fn advance(&self, ms: i64) {
        let target = self.now.get() + ms;
        loop {
            self.run();
            let due = {
                let timers = self.timers.borrow();
                timers
                    .iter()
                    .filter(|t| t.0 <= target)
                    .map(|t| (t.0, t.1))
                    .min()
            };
            let Some((at, _)) = due else { break };
            self.now.set(at);
            let fired: Vec<_> = {
                let mut timers = self.timers.borrow_mut();
                let (now, later): (Vec<_>, Vec<_>) = timers.drain(..).partition(|t| t.0 <= at);
                *timers = later;
                now
            };
            for (_, _, tx) in fired {
                let _ = tx.send(());
            }
        }
        self.now.set(target);
        self.run();
    }
}

impl Runtime for TestRuntime {
    fn spawn(&self, task: LocalBoxFuture<'static, ()>) {
        self.spawner.spawn_local(task).expect("the test pool runs");
    }

    fn sleep(&self, duration: Duration) -> LocalBoxFuture<'static, ()> {
        let (tx, rx) = oneshot::channel();
        let order = self.order.get();
        self.order.set(order + 1);
        self.timers
            .borrow_mut()
            .push((self.now.get() + duration.as_millis() as i64, order, tx));
        Box::pin(async move {
            let _ = rx.await;
        })
    }

    fn now_ms(&self) -> i64 {
        self.now.get()
    }
}

/// An answer to a call: its value, or its error (an encoded tagged error).
pub type Answer = LocalBoxFuture<'static, Result<Value, Value>>;
type Handler = Rc<dyn Fn(Value) -> Answer>;

#[derive(Default)]
struct HostState {
    /// Accepting connections.
    up: bool,
    /// The open connection's number (0: none) and its writer.
    conn: u32,
    to_client: Option<mpsc::UnboundedSender<SocketEvent>>,
    connections: u32,
    /// The `since` of each `board.watch`, oldest first.
    subscriptions: Vec<Option<(String, i64)>>,
    /// Every request but `board.watch`: method and payload.
    calls: Vec<(String, Value)>,
    /// Every line the client sent.
    received: Vec<Value>,
    snapshot: Value,
    log: Vec<Value>,
    boot: String,
    unreadable: bool,
    /// Answering nothing (see `go_silent`).
    silent: bool,
    /// The open `board.watch` (its request id).
    watch: Option<i64>,
    /// The open `hub.hosts.watch` subscriptions.
    hosts_watch: Vec<i64>,
    hosts: Value,
    handlers: HashMap<String, Handler>,
}

/// An in-memory host (see the module).
#[derive(Clone)]
pub struct FakeHost {
    pub id: String,
    rt: Rc<TestRuntime>,
    state: Rc<RefCell<HostState>>,
}

impl FakeHost {
    pub fn new(rt: &Rc<TestRuntime>, id: &str) -> FakeHost {
        let host = FakeHost {
            id: id.to_owned(),
            rt: rt.clone(),
            state: Rc::new(RefCell::new(HostState {
                up: true,
                snapshot: fixtures::snapshot(json!({})),
                boot: "boot-1".into(),
                hosts: json!([fixtures::host_entry(
                    id,
                    json!({"name": format!("{id}'s machine"), "local": true, "mode": "local", "url": null})
                )]),
                ..Default::default()
            })),
        };
        let health = json!({"ok": true, "host_id": id, "version": "0.0.0-test", "protocol": huntaway_protocol::host::PROTOCOL, "capabilities": [], "commit": null});
        host.answer("public.health", move |_| Ok(health.clone()));
        let info = fixtures::info(id, json!({}));
        host.answer("host.info", move |_| Ok(info.clone()));
        host
    }

    /// Answers `method` with `f`, at once.
    pub fn answer(&self, method: &str, f: impl Fn(&Value) -> Result<Value, Value> + 'static) {
        self.on(method, move |p| {
            let r = f(&p);
            Box::pin(async move { r })
        });
    }

    /// Answers `method` with what `f`'s future gives.
    pub fn on(&self, method: &str, f: impl Fn(Value) -> Answer + 'static) {
        self.state
            .borrow_mut()
            .handlers
            .insert(method.to_owned(), Rc::new(f));
    }

    pub fn subscriptions(&self) -> Vec<Option<(String, i64)>> {
        self.state.borrow().subscriptions.clone()
    }

    pub fn calls(&self) -> Vec<(String, Value)> {
        self.state.borrow().calls.clone()
    }

    pub fn received(&self) -> Vec<Value> {
        self.state.borrow().received.clone()
    }

    pub fn connections(&self) -> u32 {
        self.state.borrow().connections
    }

    pub fn set_snapshot(&self, snapshot: Value) {
        self.state.borrow_mut().snapshot = snapshot;
    }

    pub fn snapshot_seq(&self) -> i64 {
        self.state.borrow().snapshot["seq"].as_i64().unwrap_or(0)
    }

    pub fn set_boot(&self, boot: &str) {
        self.state.borrow_mut().boot = boot.to_owned();
    }

    pub fn set_unreadable(&self, unreadable: bool) {
        self.state.borrow_mut().unreadable = unreadable;
    }

    fn head(s: &HostState) -> i64 {
        s.log
            .last()
            .and_then(|e| e["seq"].as_i64())
            .unwrap_or_else(|| s.snapshot["seq"].as_i64().unwrap_or(0))
    }

    fn send(s: &HostState, message: FromServer) {
        if s.silent {
            return;
        }
        if let Some(tx) = &s.to_client {
            let _ = tx.unbounded_send(SocketEvent::Text(message.to_line()));
        }
    }

    fn chunk(s: &HostState, id: i64, values: Vec<Value>) {
        FakeHost::send(
            s,
            FromServer::Chunk {
                request_id: RequestId::Number(id),
                values,
            },
        );
    }

    /// Numbers an event after the log's head, keeps it, and sends it to the subscription open now.
    pub fn emit(&self, mut event: Value) {
        let mut s = self.state.borrow_mut();
        let seq = FakeHost::head(&s) + 1;
        event["seq"] = json!(seq);
        s.log.push(event.clone());
        if let Some(id) = s.watch {
            FakeHost::chunk(&s, id, vec![event]);
        }
    }

    /// Sends `resync` and ends the open subscription.
    pub fn resync(&self) {
        let mut s = self.state.borrow_mut();
        if let Some(id) = s.watch.take() {
            let seq = FakeHost::head(&s);
            FakeHost::chunk(&s, id, vec![json!({"type": "resync", "seq": seq})]);
            FakeHost::send(&s, FromServer::success(RequestId::Number(id), Value::Null));
        }
    }

    /// Drops the connection and takes no new one until [`FakeHost::reconnect`].
    pub fn drop_connection(&self) {
        let mut s = self.state.borrow_mut();
        s.up = false;
        if let Some(tx) = s.to_client.take() {
            let _ = tx.unbounded_send(SocketEvent::Closed("connection dropped".into()));
        }
        s.conn = 0;
        s.watch = None;
        s.hosts_watch.clear();
    }

    /// Takes connections again.
    pub fn reconnect(&self) {
        self.state.borrow_mut().up = true;
    }

    /// Sends `text` on the open connection as it is (lines this end may not be able to read).
    pub fn send_text(&self, text: &str) {
        if let Some(tx) = &self.state.borrow().to_client {
            let _ = tx.unbounded_send(SocketEvent::Text(text.to_owned()));
        }
    }

    /// Goes silent: the connection stays open but nothing comes from it (no answers, no pongs).
    pub fn go_silent(&self) {
        self.state.borrow_mut().silent = true;
    }

    /// Turns the token down: the open subscription fails with `Unauthorized`.
    pub fn refuse(&self) {
        let mut s = self.state.borrow_mut();
        if let Some(id) = s.watch.take() {
            FakeHost::send(
                &s,
                FromServer::fail(RequestId::Number(id), json!({"_tag": "Unauthorized"})),
            );
        }
    }

    /// As a hub: the hosts `hub.hosts.watch` gives, now and on every change.
    pub fn set_hosts(&self, hosts: Value) {
        let mut s = self.state.borrow_mut();
        s.hosts = hosts.clone();
        for id in s.hosts_watch.clone() {
            FakeHost::chunk(&s, id, vec![hosts.clone()]);
        }
    }

    fn handle(&self, conn: u32, line: Value) {
        if self.state.borrow().conn != conn {
            return;
        }
        self.state.borrow_mut().received.push(line.clone());
        let Ok(message) = FromClient::from_value(line) else {
            return;
        };
        let s = &self.state;
        match message {
            FromClient::Ping => FakeHost::send(&s.borrow(), FromServer::Pong),
            FromClient::Ack { .. } | FromClient::Eof => {}
            FromClient::Interrupt { request_id } => {
                let RequestId::Number(id) = request_id else {
                    return;
                };
                let mut st = s.borrow_mut();
                if st.watch == Some(id) {
                    st.watch = None;
                }
                st.hosts_watch.retain(|w| *w != id);
                FakeHost::send(&st, FromServer::interrupted(RequestId::Number(id), 1));
            }
            FromClient::Request(r) => {
                let RequestId::Number(id) = r.id else { return };
                match r.tag.as_str() {
                    "board.watch" => {
                        let since = r.payload.get("since").map(|s| {
                            (
                                s["boot"].as_str().unwrap_or("").to_owned(),
                                s["seq"].as_i64().unwrap_or(0),
                            )
                        });
                        let mut st = s.borrow_mut();
                        st.subscriptions.push(since.clone());
                        st.watch = Some(id);
                        let head = FakeHost::head(&st);
                        let hello = json!({"type": "hello", "host_id": self.id, "boot": st.boot, "seq": head});
                        FakeHost::chunk(&st, id, vec![hello]);
                        let snap_seq = st.snapshot["seq"].as_i64().unwrap_or(0);
                        match since {
                            Some((boot, seq)) if boot == st.boot && seq >= snap_seq => {
                                let replay: Vec<Value> = st
                                    .log
                                    .iter()
                                    .filter(|e| e["seq"].as_i64() > Some(seq))
                                    .cloned()
                                    .collect();
                                if !replay.is_empty() {
                                    FakeHost::chunk(&st, id, replay);
                                }
                            }
                            _ if st.unreadable => {
                                st.watch = None;
                                FakeHost::send(
                                    &st,
                                    FromServer::Exit {
                                        request_id: RequestId::Number(id),
                                        exit: Exit::Failure {
                                            cause: vec![Cause::Die {
                                                defect: json!("the snapshot couldn't be read"),
                                            }],
                                        },
                                    },
                                );
                            }
                            _ => {
                                let mut snap = st.snapshot.clone();
                                snap["seq"] = json!(head);
                                FakeHost::chunk(&st, id, vec![snap]);
                            }
                        }
                    }
                    "hub.hosts.watch" => {
                        let mut st = s.borrow_mut();
                        st.calls.push((r.tag.clone(), r.payload.clone()));
                        st.hosts_watch.push(id);
                        let hosts = st.hosts.clone();
                        FakeHost::chunk(&st, id, vec![hosts]);
                    }
                    method => {
                        let handler = {
                            let mut st = s.borrow_mut();
                            st.calls.push((method.to_owned(), r.payload.clone()));
                            st.handlers.get(method).cloned()
                        };
                        let host = self.clone();
                        let answer = match handler {
                            Some(h) => h(r.payload),
                            None => {
                                let m = method.to_owned();
                                Box::pin(async move {
                                    Err(json!({"__die": format!("Unknown request tag: {m}")}))
                                })
                            }
                        };
                        self.rt.spawn(Box::pin(async move {
                            let result = answer.await;
                            let st = host.state.borrow();
                            if st.conn != conn {
                                return;
                            }
                            let message = match result {
                                Ok(v) => FromServer::success(RequestId::Number(id), v),
                                Err(e) if e.get("__die").is_some() => FromServer::die(
                                    RequestId::Number(id),
                                    e["__die"].as_str().unwrap_or(""),
                                ),
                                Err(e) => FromServer::fail(RequestId::Number(id), e),
                            };
                            FakeHost::send(&st, message);
                        }));
                    }
                }
            }
        }
    }
}

impl Connector for FakeHost {
    fn connect(&self, _url: &str) -> LocalBoxFuture<'static, Result<Socket, String>> {
        let host = self.clone();
        Box::pin(async move {
            let conn = {
                let mut s = host.state.borrow_mut();
                if !s.up {
                    return Err("connection refused".into());
                }
                s.connections += 1;
                s.conn = s.connections;
                s.silent = false;
                s.connections
            };
            let (to_host, mut from_client) = mpsc::unbounded::<String>();
            let (to_client, events) = mpsc::unbounded();
            host.state.borrow_mut().to_client = Some(to_client);
            let h = host.clone();
            host.rt.spawn(Box::pin(async move {
                let mut parser = huntaway_protocol::ndjson::Parser::default();
                while let Some(text) = from_client.next().await {
                    for v in parser.decode(text.as_bytes()).unwrap_or_default() {
                        h.handle(conn, v);
                    }
                }
            }));
            Ok(Socket {
                send: to_host,
                binary: mpsc::unbounded().0,
                events,
            })
        })
    }
}

/// Connects to one of several fake hosts by the URL's host part (`ws://<id>/api/rpc`, or a relay URL ending in the
/// host's id): a hub and the hosts it links.
#[derive(Clone)]
pub struct FakeNetwork(pub Vec<FakeHost>);

impl Connector for FakeNetwork {
    fn connect(&self, url: &str) -> LocalBoxFuture<'static, Result<Socket, String>> {
        let found = self.0.iter().find(|h| {
            url.starts_with(&format!("ws://{}/api/rpc", h.id))
                || url.ends_with(&format!("/{}", h.id))
        });
        match found {
            Some(h) => h.connect(url),
            None => {
                let url = url.to_owned();
                Box::pin(async move { Err(format!("no fake host at {url}")) })
            }
        }
    }
}
