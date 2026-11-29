//! The RPC server (effect 4.1.4's `RpcServer.make` and `makeNoSerialization`, as the TS server runs them on
//! `/api/rpc`): a client's messages in, its requests run, their exits and stream chunks out.
//!
//! A request goes as Effect's server takes it: an unknown method is a `Die` ("Unknown request tag: …"), then the
//! payload is decoded (a `Die` with why, if it doesn't), then the `Auth` middleware runs (`Unauthorized`,
//! `Forbidden`), then the handler. A method of the TS server's this one doesn't have yet is unknown here, which a
//! client takes as a host that needs an update (docs/plan/05-protocol.md, Versions).
//!
//! Over a websocket a stream waits for the client's `Ack` of each chunk before it sends the next; over HTTP it doesn't.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::FutureExt;
use huntaway_protocol::domain::{ProjectsGet, ProjectsList, TasksGet, TasksList};
use huntaway_protocol::envelope::{Exit, FromClient, FromServer, Request, RequestId, header};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::events::{BoardEvent, BoardMessage, BoardWatch, Hello};
use huntaway_protocol::ndjson::NdjsonError;
use huntaway_protocol::session::{Scope, Session, bearer};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::about::About;
use crate::bus::Bus;
use crate::config::Config;
use crate::db::{Db, Fail};
use crate::identity::Identity;

/// What a server needs to answer: its configuration, identity, board and bus.
pub struct Server {
    pub config: Config,
    pub identity: Identity,
    pub about: About,
    pub db: Db,
    pub bus: Bus,
    /// Numbers for the "fibers" an interrupt names, as Effect's are.
    fibers: AtomicI64,
}

/// How a method's payload is checked before it is decoded.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Payload {
    /// The method takes none: `null` or absent.
    Void,
    /// An object.
    Struct,
}

/// A method this server answers: its scope (`None` for `public.*`), payload and whether it streams.
struct Method {
    tag: &'static str,
    scope: Option<Scope>,
    payload: Payload,
}

const METHODS: &[Method] = &[
    Method {
        tag: "public.health",
        scope: None,
        payload: Payload::Void,
    },
    Method {
        tag: "public.openToken",
        scope: None,
        payload: Payload::Void,
    },
    Method {
        tag: "host.info",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "host.settings",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "host.usage",
        scope: Some(Scope::Read),
        payload: Payload::Struct,
    },
    Method {
        tag: "board.watch",
        scope: Some(Scope::Read),
        payload: Payload::Struct,
    },
    Method {
        tag: "tasks.list",
        scope: Some(Scope::Read),
        payload: Payload::Struct,
    },
    Method {
        tag: "tasks.get",
        scope: Some(Scope::Read),
        payload: Payload::Struct,
    },
    Method {
        tag: "profiles.list",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "configs.list",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "projects.list",
        scope: Some(Scope::Read),
        payload: Payload::Struct,
    },
    Method {
        tag: "projects.get",
        scope: Some(Scope::Read),
        payload: Payload::Struct,
    },
    Method {
        tag: "plugins.list",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "hub.hosts.watch",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "hub.hosts.list",
        scope: Some(Scope::Read),
        payload: Payload::Void,
    },
    Method {
        tag: "admin.status",
        scope: Some(Scope::Admin),
        payload: Payload::Void,
    },
];

/// A request of a method this server answers, its payload decoded.
enum Call {
    Health,
    OpenToken,
    HostInfo,
    HostSettings,
    HostUsage,
    BoardWatch(BoardWatch),
    TasksList(TasksList),
    TasksGet(TasksGet),
    ProfilesList,
    ConfigsList,
    ProjectsList(ProjectsList),
    ProjectsGet(ProjectsGet),
    PluginsList,
    HubHostsWatch,
    HubHostsList,
    AdminStatus,
}

/// `host.usage`'s payload.
#[derive(serde::Deserialize)]
struct HostUsage {
    #[serde(rename = "refresh")]
    _refresh: Option<bool>,
}

impl Call {
    fn decode(method: &Method, payload: &Value) -> Result<Call, String> {
        if method.payload == Payload::Void && !payload.is_null() {
            return Err("Expected null".into());
        }
        Ok(match method.tag {
            "public.health" => Call::Health,
            "public.openToken" => Call::OpenToken,
            "host.info" => Call::HostInfo,
            "host.settings" => Call::HostSettings,
            "host.usage" => {
                decode::<HostUsage>(payload)?;
                Call::HostUsage
            }
            "board.watch" => Call::BoardWatch(decode(payload)?),
            "tasks.list" => Call::TasksList(decode(payload)?),
            "tasks.get" => Call::TasksGet(decode(payload)?),
            "profiles.list" => Call::ProfilesList,
            "configs.list" => Call::ConfigsList,
            "projects.list" => Call::ProjectsList(decode(payload)?),
            "projects.get" => Call::ProjectsGet(decode(payload)?),
            "plugins.list" => Call::PluginsList,
            "hub.hosts.watch" => Call::HubHostsWatch,
            "hub.hosts.list" => Call::HubHostsList,
            "admin.status" => Call::AdminStatus,
            other => return Err(format!("Unknown request tag: {other}")),
        })
    }
}

/// The names of the methods this server answers.
pub fn method_names() -> impl Iterator<Item = &'static str> {
    METHODS.iter().map(|m| m.tag)
}

/// What a request gives: its exit, or a stream of chunks that ends with a successful exit when the sender is dropped.
pub enum Reply {
    Exit(Exit),
    Stream(mpsc::Receiver<Vec<Value>>),
}

fn success(value: impl Serialize) -> Reply {
    match serde_json::to_value(value) {
        Ok(v) => Reply::Exit(Exit::Success { value: Some(v) }),
        Err(e) => die(format!("Failed to encode response: {e}")),
    }
}

fn die(defect: impl Into<String>) -> Reply {
    Reply::Exit(Exit::Failure {
        cause: vec![huntaway_protocol::envelope::Cause::Die {
            defect: Value::String(defect.into()),
        }],
    })
}

fn fail(error: RpcError) -> Reply {
    Reply::Exit(Exit::Failure {
        cause: vec![huntaway_protocol::envelope::Cause::Fail {
            error: serde_json::to_value(error).expect("an error always encodes"),
        }],
    })
}

fn answer<A: Serialize>(result: Result<A, Fail>) -> Reply {
    match result {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

/// A payload as Effect's schema decoding words its refusals, for the common ones.
fn decode<A: DeserializeOwned>(payload: &Value) -> Result<A, String> {
    if !payload.is_object() {
        return Err("Expected object".into());
    }
    serde_json::from_value(payload.clone()).map_err(|e| {
        let text = e.to_string();
        match text
            .strip_prefix("missing field `")
            .and_then(|r| r.split('`').next())
        {
            Some(key) => format!("Missing key\n  at [\"{key}\"]"),
            None => text,
        }
    })
}

/// `public.openToken`'s guard: a server bound to this machine only (any 127.x address, localhost or ::1) gives the
/// token only for a loopback `Host` header, against DNS rebinding.
fn loopback_only(host: &str) -> bool {
    host.starts_with("127.") || host == "localhost" || host == "::1"
}

fn loopback_host_header(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let name = match lower.rsplit_once(':') {
        Some((name, port))
            if !name.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) =>
        {
            // `[::1]:80` splits at the port's colon; a bare `[::1]` has no port.
            name.to_owned()
        }
        _ => lower.clone(),
    };
    if name == "localhost" || name == "[::1]" {
        return true;
    }
    let mut parts = name.split('.');
    parts.next() == Some("127")
        && parts.clone().count() == 3
        && parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

impl Server {
    pub fn new(config: Config, identity: Identity, db: Db) -> Server {
        let about = About::new(&config, &identity);
        Server {
            config,
            identity,
            about,
            db,
            bus: Bus::new(),
            fibers: AtomicI64::new(1),
        }
    }

    fn next_fiber(&self) -> i64 {
        self.fibers.fetch_add(1, Ordering::Relaxed)
    }

    /// The `Auth` middleware (apps/server/src/rpc/AuthLive.ts): the board token gives every scope but `link`, the hub
    /// token `link` alone. (Paired devices and a hub's sealed sessions come later.)
    fn authorize(&self, headers: &[(String, String)], scope: Scope) -> Result<Session, RpcError> {
        if header(headers, "x-huntaway-link").is_some()
            || header(headers, "x-huntaway-session").is_some()
        {
            return Err(RpcError::Unauthorized {});
        }
        let authorization = header(headers, "authorization");
        let given = bearer(authorization.as_deref()).ok_or(RpcError::Unauthorized {})?;
        let session = if self.identity.is_board_token(given) {
            Session::BOARD
        } else if self.identity.is_hub_token(given) {
            Session::HUB
        } else {
            return Err(RpcError::Unauthorized {});
        };
        if session.has(scope) {
            Ok(session)
        } else {
            Err(RpcError::forbidden(scope.as_str()))
        }
    }

    /// Runs a request: `headers` are the connection's (the upgrade's, or the HTTP request's) followed by its own.
    pub async fn dispatch(
        self: &Arc<Self>,
        request: &Request,
        headers: &[(String, String)],
    ) -> Reply {
        let Some(method) = METHODS.iter().find(|m| m.tag == request.tag) else {
            return die(format!("Unknown request tag: {}", request.tag));
        };
        // The payload is decoded before the middleware runs.
        let call = match Call::decode(method, &request.payload) {
            Ok(call) => call,
            Err(why) => return die(why),
        };
        if let Some(scope) = method.scope
            && let Err(e) = self.authorize(headers, scope)
        {
            return fail(e);
        }
        match call {
            Call::Health => success(&self.about.health),
            Call::OpenToken => {
                let host = header(headers, "host")
                    .map(|h| h.into_owned())
                    .unwrap_or_default();
                if self.config.open_token
                    && (!loopback_only(&self.config.host) || loopback_host_header(&host))
                {
                    success(serde_json::json!({ "token": self.identity.token }))
                } else {
                    fail(RpcError::not_found("route", "public.openToken"))
                }
            }
            Call::HostInfo => answer(
                self.db
                    .host_settings()
                    .map(|s| self.about.info(s.role.map(|r| r.as_str()))),
            ),
            Call::HostSettings => answer(self.db.host_settings()),
            Call::HostUsage => answer(self.db.usage()),
            Call::BoardWatch(watch) => self.board_watch(watch),
            Call::TasksList(p) => answer(self.db.tasks_list(&p.filter)),
            Call::TasksGet(p) => answer(self.db.tasks_get(&p.id)),
            Call::ProfilesList => answer(self.db.profiles_list()),
            Call::ConfigsList => answer(self.db.configs_list()),
            Call::ProjectsList(p) => answer(self.db.projects_list(&p)),
            Call::ProjectsGet(p) => answer(self.db.projects_get(&p)),
            // The TS server's plugins are TypeScript modules it loads; this server runs none yet.
            Call::PluginsList => success(Vec::<Value>::new()),
            Call::HubHostsList => answer(
                self.db
                    .host_settings()
                    .map(|s| vec![self.about.host_entry(s.role.map(|r| r.as_str()))]),
            ),
            Call::HubHostsWatch => {
                let hosts = match self.db.host_settings() {
                    Ok(s) => vec![self.about.host_entry(s.role.map(|r| r.as_str()))],
                    Err(Fail::Error(e)) => return fail(e),
                    Err(Fail::Defect(d)) => return die(d),
                };
                let (tx, rx) = mpsc::channel(1);
                tokio::spawn(async move {
                    let value = serde_json::to_value(hosts).expect("hosts always encode");
                    if tx.send(vec![value]).await.is_ok() {
                        // No links yet: the list never changes, and the stream lasts until the client stops it.
                        tx.closed().await;
                    }
                });
                Reply::Stream(rx)
            }
            Call::AdminStatus => success(self.about.status().await),
        }
    }

    /// `board.watch` (apps/server/src/board/Board.ts): `hello`, then the events after `since` when this boot can replay
    /// them, else a snapshot (none with `events_only`); then every event, ending with `resync` if the client falls too
    /// far behind.
    fn board_watch(self: &Arc<Self>, watch: BoardWatch) -> Reply {
        let events_only = watch.events_only == Some(true);
        let mut sub = self.bus.watch(if events_only {
            None
        } else {
            watch.since.as_ref()
        });
        let mut first = vec![BoardMessage::Hello(Hello::new(
            &self.identity.host_id,
            &self.bus.boot,
            sub.seq,
        ))];
        if !events_only {
            match sub.replay.take() {
                Some(events) => first.extend(events.into_iter().map(BoardMessage::Event)),
                None => match self.db.snapshot(sub.seq) {
                    Ok(s) => first.push(BoardMessage::Snapshot(Box::new(s))),
                    Err(Fail::Error(e)) => return fail(e),
                    Err(Fail::Defect(d)) => return die(d),
                },
            }
        }
        let first: Result<Vec<Value>, _> = first.iter().map(serde_json::to_value).collect();
        let first = match first {
            Ok(f) => f,
            Err(e) => {
                return die(format!(
                    "Failed to encode response for RPC \"board.watch\": {e}"
                ));
            }
        };
        let (tx, rx) = mpsc::channel(1);
        let server = self.clone();
        tokio::spawn(async move {
            if tx.send(first).await.is_err() {
                return;
            }
            loop {
                tokio::select! {
                    event = sub.live.recv() => {
                        let event = event.unwrap_or_else(|| BoardEvent::resync(server.bus.seq()));
                        let resync = event.kind() == "resync";
                        let value = serde_json::to_value(&event).expect("an event always encodes");
                        if tx.send(vec![value]).await.is_err() || resync {
                            return;
                        }
                    }
                    _ = tx.closed() => return,
                }
            }
        });
        Reply::Stream(rx)
    }
}

/// A request in flight: what stops it, and what its stream waits on for the client's `Ack`.
struct Running {
    abort: tokio::task::AbortHandle,
    ack: Arc<Notify>,
}

/// One client of the RPC server: a websocket, or an HTTP request's body. Its answers go to `out`, in order.
pub struct Client {
    server: Arc<Server>,
    out: mpsc::UnboundedSender<FromServer>,
    /// Streams wait for an `Ack` of each chunk (websocket); not over HTTP.
    acks: bool,
    /// The upgrade's or the HTTP request's headers, which go before each request's own.
    headers: Vec<(String, String)>,
    running: Arc<Mutex<HashMap<RequestId, Running>>>,
}

impl Client {
    pub fn new(
        server: Arc<Server>,
        out: mpsc::UnboundedSender<FromServer>,
        acks: bool,
        headers: Vec<(String, String)>,
    ) -> Client {
        Client {
            server,
            out,
            acks,
            headers,
            running: Arc::default(),
        }
    }

    fn send(&self, message: FromServer) {
        let _ = self.out.send(message);
    }

    /// A line the NDJSON parser couldn't read.
    pub fn on_parse_error(&self, error: &NdjsonError) {
        self.send(FromServer::Defect {
            defect: error.defect(),
        });
    }

    /// One message from the client.
    pub fn on_message(&self, value: Value) {
        let message = match FromClient::from_value(value) {
            Ok(m) => m,
            Err(e) => return self.send(FromServer::Defect { defect: e.defect() }),
        };
        match message {
            FromClient::Request(request) => self.start(request),
            FromClient::Ack { request_id } => {
                if let Some(r) = self
                    .running
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&request_id)
                {
                    r.ack.notify_one();
                }
            }
            FromClient::Interrupt { request_id } => {
                let running = self
                    .running
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&request_id);
                if let Some(r) = running {
                    r.abort.abort();
                    self.send(FromServer::interrupted(
                        request_id,
                        self.server.next_fiber(),
                    ));
                }
            }
            FromClient::Ping => self.send(FromServer::Pong),
            // The client sends nothing more: what it asked for still runs (and over HTTP, the answer ends with it).
            FromClient::Eof => {}
        }
    }

    fn start(&self, request: Request) {
        // A notification gets no answer, and this server has none to take.
        if request.is_notification == Some(true) {
            return;
        }
        let id = request.id.clone();
        if self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&id)
        {
            return;
        }
        let headers: Vec<(String, String)> = self
            .headers
            .iter()
            .cloned()
            .chain(request.headers.iter().cloned())
            .collect();
        let server = self.server.clone();
        let mut reply: Pin<Box<dyn Future<Output = Reply> + Send>> =
            Box::pin(async move { server.dispatch(&request, &headers).await });
        // Most methods answer without waiting (a read of the database): they are answered here, in the order they
        // came, as the TS server's single thread answers them.
        let ready = (&mut reply).now_or_never();
        if let Some(Reply::Exit(exit)) = ready {
            return self.send(FromServer::Exit {
                request_id: id,
                exit,
            });
        }
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let ack = Arc::new(Notify::new());
        let (go, wait) = oneshot::channel::<()>();
        let out = self.out.clone();
        let acks = self.acks;
        let table = self.running.clone();
        let ack_wait = ack.clone();
        let request_id = id.clone();
        let task = tokio::spawn(async move {
            // Wait until it is in the table, so that its end always finds it there.
            if wait.await.is_err() {
                return;
            }
            let reply = match ready {
                Some(reply) => reply,
                None => reply.await,
            };
            let id = request_id;
            let exit = match reply {
                Reply::Exit(exit) => exit,
                Reply::Stream(mut chunks) => loop {
                    tokio::select! {
                        chunk = chunks.recv() => match chunk {
                            Some(values) => {
                                if out.send(FromServer::Chunk { request_id: id.clone(), values }).is_err() {
                                    return;
                                }
                                if acks {
                                    ack_wait.notified().await;
                                }
                            }
                            None => break Exit::Success { value: None },
                        },
                        _ = out.closed() => return,
                    }
                },
            };
            // Only if it wasn't interrupted meanwhile.
            if table
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id)
                .is_some()
            {
                let _ = out.send(FromServer::Exit {
                    request_id: id,
                    exit,
                });
            }
        });
        running.insert(
            id,
            Running {
                abort: task.abort_handle(),
                ack,
            },
        );
        let _ = go.send(());
    }

    /// The connection is gone: stop what it asked for.
    pub fn close(&self) {
        for (_, r) in self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
        {
            r.abort.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_host_headers() {
        for ok in [
            "localhost",
            "127.0.0.1:8080",
            "127.1.2.3",
            "[::1]:99",
            "LOCALHOST:1",
        ] {
            assert!(loopback_host_header(ok), "{ok}");
        }
        for no in [
            "",
            "example.com",
            "127.0.0.1.evil.com",
            "10.0.0.1:80",
            "[::2]",
        ] {
            assert!(!loopback_host_header(no), "{no}");
        }
    }

    #[test]
    fn payload_refusals_read_as_effects() {
        let missing: Result<TasksGet, String> = decode(&serde_json::json!({ "nope": 1 }));
        assert_eq!(missing.unwrap_err(), "Missing key\n  at [\"id\"]");
        let not_object: Result<TasksGet, String> = decode(&Value::Null);
        assert_eq!(not_object.unwrap_err(), "Expected object");
    }
}
