//! The RPC server (effect 4.1.4's `RpcServer.make` and `makeNoSerialization`, as the TS server runs them on
//! `/api/rpc`): a client's messages in, its requests run, their exits and stream chunks out.
//!
//! # The shape of an RPC group
//!
//! A group is one file here, named for its file in apps/server/src/rpc (`tasks.rs` for `tasks.ts`), with one function,
//! `register`, that adds its methods to the [`Registry`]; [`registry`] below calls each group's `register`, one line
//! per group. Adding a group is adding its file, its `mod` line and its `register` line: nothing else here changes.
//!
//! ```ignore
//! pub fn register(r: &mut Registry) {
//!     r.void("profiles.list", Some(Scope::Read), |call| async move {
//!         answer(call.server.board.profiles_list())
//!     });
//!     r.unary("tasks.get", Some(Scope::Read), |call, p: TasksGet| async move {
//!         answer(call.server.board.tasks_get(&p.id))
//!     });
//! }
//! ```
//!
//! A method is its tag, the scope it needs (None for `public.*`) and its handler. [`Registry::void`] takes a method
//! with no payload (`null` or absent); [`Registry::unary`] one whose payload is an object, decoded into the handler's
//! payload type (in `huntaway-protocol`, the contract's). A handler gets a [`Call`] (the server, the request's headers,
//! the session that was let in) and gives a [`Reply`]: an exit ([`answer`], [`success`], [`fail`], [`die`]), or a
//! stream of chunks ([`Reply::Stream`]: the handler spawns what feeds it, and the stream ends with a successful exit
//! when that drops its sender; it stops when the client interrupts or goes, which closes the receiver). The registry is
//! keyed by tag alone, so the full catalog of methods (R1.3) can supply each method's scope and payload type and this
//! file keep only the handlers.
//!
//! A request goes as Effect's server takes it: an unknown method is a `Die` ("Unknown request tag: …"), then the
//! payload is decoded (a `Die` with why, if it doesn't), then the `Auth` middleware runs (`Unauthorized`,
//! `Forbidden`), then the handler. A method of the TS server's this one doesn't have yet is unknown here, which a
//! client takes as a host that needs an update (docs/plan/05-protocol.md, Versions).
//!
//! Over a websocket a stream waits for the client's `Ack` of each chunk before it sends the next; over HTTP it doesn't.

pub mod admin;
pub mod attachments;
pub mod board;
pub mod host;
pub mod hub;
pub mod pens;
pub mod plugins;
pub mod profiles;
pub mod projects;
pub mod public;
pub mod tasks;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::FutureExt;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::envelope::{
    Cause, Exit, FromClient, FromServer, Request, RequestId, header,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::ndjson::NdjsonError;
use huntaway_protocol::session::{Scope, Session, bearer};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Notify, mpsc, oneshot};

use crate::about::About;
use crate::board::{Board, Fail};

/// The groups' methods, in the order `huntaway-rs methods` lists them. One line per group.
pub fn registry() -> Registry {
    let mut r = Registry::default();
    public::register(&mut r);
    host::register(&mut r);
    board::register(&mut r);
    tasks::register(&mut r);
    profiles::register(&mut r);
    projects::register(&mut r);
    pens::register(&mut r);
    attachments::register(&mut r);
    plugins::register(&mut r);
    hub::register(&mut r);
    admin::register(&mut r);
    r
}

/// What a server needs to answer: its configuration, identity, database, board and bus.
pub struct Server {
    pub config: ServerConfig,
    pub identity: Identity,
    pub about: About,
    pub db: Arc<Db>,
    pub board: Board,
    pub events: Arc<Events>,
    /// The board's writes (`huntaway-board`).
    pub areas: Arc<huntaway_board::Areas>,
    methods: Registry,
    /// Numbers for the "fibers" an interrupt names, as Effect's are.
    fibers: AtomicI64,
}

/// What a request gives: its exit, or a stream of chunks that ends with a successful exit when the sender is dropped.
pub enum Reply {
    Exit(Exit),
    Stream(mpsc::Receiver<Vec<Value>>),
}

/// A successful exit with `value`.
pub fn success(value: impl Serialize) -> Reply {
    match serde_json::to_value(value) {
        Ok(v) => Reply::Exit(Exit::Success { value: Some(v) }),
        Err(e) => die(format!("Failed to encode response: {e}")),
    }
}

/// A defect: the request failed in a way its contract doesn't name.
pub fn die(defect: impl Into<String>) -> Reply {
    Reply::Exit(Exit::Failure {
        cause: vec![Cause::Die {
            defect: Value::String(defect.into()),
        }],
    })
}

/// A failure with one of the contract's errors.
pub fn fail(error: RpcError) -> Reply {
    Reply::Exit(Exit::Failure {
        cause: vec![Cause::Fail {
            error: serde_json::to_value(error).expect("an error always encodes"),
        }],
    })
}

/// A board read's result as an exit.
pub fn answer<A: Serialize>(result: Result<A, Fail>) -> Reply {
    match result {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

/// A payload as Effect's schema decoding words its refusals, for the common ones.
pub fn decode<A: DeserializeOwned>(payload: &Value) -> Result<A, String> {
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

/// What a handler is given besides its payload.
pub struct Call {
    pub server: Arc<Server>,
    /// The connection's headers (the upgrade's, or the HTTP request's) followed by the request's own.
    pub headers: Vec<(String, String)>,
    /// Who was let in; None for a `public.*` method, which checks none.
    pub session: Option<Session>,
}

impl Call {
    /// A header's value, by name in any case.
    pub fn header(&self, name: &str) -> Option<String> {
        header(&self.headers, name).map(|h| h.into_owned())
    }
}

/// A handler's future.
pub type Handling = Pin<Box<dyn Future<Output = Reply> + Send>>;
/// A request whose payload decoded, waiting for its call (after the middleware).
type Prepared = Box<dyn FnOnce(Call) -> Handling + Send>;
/// Decodes a payload, or says why it doesn't.
type Prepare = Box<dyn Fn(&Value) -> Result<Prepared, String> + Send + Sync>;

/// A method this server answers.
pub struct Method {
    pub tag: &'static str,
    /// The scope a session needs; None for `public.*`.
    pub scope: Option<Scope>,
    prepare: Prepare,
}

/// The methods this server answers, by tag.
#[derive(Default)]
pub struct Registry {
    methods: Vec<Method>,
    by_tag: HashMap<&'static str, usize>,
}

impl Registry {
    fn add(&mut self, tag: &'static str, scope: Option<Scope>, prepare: Prepare) {
        assert!(!self.by_tag.contains_key(tag), "{tag} is registered twice");
        self.by_tag.insert(tag, self.methods.len());
        self.methods.push(Method {
            tag,
            scope,
            prepare,
        });
    }

    /// A method that takes no payload: `null` or absent (else "Expected null").
    pub fn void<F, Fut>(&mut self, tag: &'static str, scope: Option<Scope>, handler: F)
    where
        F: Fn(Call) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.add(
            tag,
            scope,
            Box::new(move |payload| {
                if !payload.is_null() {
                    return Err("Expected null".into());
                }
                let handler = handler.clone();
                Ok(Box::new(move |call| Box::pin(handler(call)) as Handling))
            }),
        );
    }

    /// A method whose payload is an object, decoded into `P` before the middleware runs.
    pub fn unary<P, F, Fut>(&mut self, tag: &'static str, scope: Option<Scope>, handler: F)
    where
        P: DeserializeOwned + Send + 'static,
        F: Fn(Call, P) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Reply> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.add(
            tag,
            scope,
            Box::new(move |payload| {
                let p: P = decode(payload)?;
                let handler = handler.clone();
                Ok(Box::new(move |call| Box::pin(handler(call, p)) as Handling))
            }),
        );
    }

    pub fn get(&self, tag: &str) -> Option<&Method> {
        self.by_tag.get(tag).map(|&i| &self.methods[i])
    }

    /// The tags, in the order they were registered.
    pub fn tags(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.methods.iter().map(|m| m.tag)
    }
}

/// The names of the methods this server answers.
pub fn method_names() -> Vec<&'static str> {
    registry().tags().collect()
}

impl Server {
    pub fn new(
        config: ServerConfig,
        identity: Identity,
        db: Arc<Db>,
        board: Board,
        events: Arc<Events>,
    ) -> Server {
        let about = About::new(&config, &identity);
        let areas = Arc::new(huntaway_board::Areas::new(
            db.clone(),
            huntaway_store::datadir::DataDir::at(&config.data_dir),
            config.home.clone(),
            config.no_agents,
        ));
        Server {
            areas,
            config,
            identity,
            about,
            db,
            board,
            events,
            methods: registry(),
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
        headers: Vec<(String, String)>,
    ) -> Reply {
        let Some(method) = self.methods.get(&request.tag) else {
            return die(format!("Unknown request tag: {}", request.tag));
        };
        // The payload is decoded before the middleware runs.
        let prepared = match (method.prepare)(&request.payload) {
            Ok(p) => p,
            Err(why) => return die(why),
        };
        let session = match method.scope {
            None => None,
            Some(scope) => match self.authorize(&headers, scope) {
                Ok(s) => Some(s),
                Err(e) => return fail(e),
            },
        };
        prepared(Call {
            server: self.clone(),
            headers,
            session,
        })
        .await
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
            Box::pin(async move { server.dispatch(&request, headers).await });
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
    use huntaway_protocol::domain::TasksGet;

    #[test]
    fn payload_refusals_read_as_effects() {
        let missing: Result<TasksGet, String> = decode(&serde_json::json!({ "nope": 1 }));
        assert_eq!(missing.unwrap_err(), "Missing key\n  at [\"id\"]");
        let not_object: Result<TasksGet, String> = decode(&Value::Null);
        assert_eq!(not_object.unwrap_err(), "Expected object");
    }

    #[test]
    fn every_group_registers_its_methods_once() {
        let names = method_names();
        assert_eq!(
            names,
            [
                "public.health",
                "public.openToken",
                "host.info",
                "host.settings",
                "host.usage",
                "board.watch",
                "tasks.list",
                "tasks.get",
                "tasks.create",
                "tasks.update",
                "tasks.delete",
                "tasks.send",
                "tasks.stop",
                "tasks.dropQueued",
                "tasks.stopServer",
                "tasks.forwardServer",
                "tasks.stopBackground",
                "tasks.waitForLimit",
                "tasks.review",
                "tasks.extendReview",
                "tasks.summarize",
                "tasks.context",
                "tasks.fixChecks",
                "tasks.mergeTarget",
                "tasks.mergeStack",
                "tasks.updateStack",
                "tasks.stackThread",
                "tasks.unmerged",
                "tasks.skills",
                "profiles.list",
                "configs.list",
                "projects.list",
                "projects.get",
                "projects.create",
                "projects.update",
                "projects.delete",
                "projects.systemPrompt",
                "projects.branches",
                "projects.removeMergedWorktrees",
                "projects.setupThread",
                "pens.list",
                "pens.create",
                "pens.update",
                "pens.delete",
                "pens.thread",
                "pens.penThread",
                "attachments.upload",
                "attachments.get",
                "plugins.list",
                "hub.hosts.watch",
                "hub.hosts.list",
                "admin.status",
            ]
        );
        let r = registry();
        assert_eq!(r.get("admin.status").unwrap().scope, Some(Scope::Admin));
        assert_eq!(r.get("public.health").unwrap().scope, None);
    }
}
