//! What a UI holds (packages/client/src/session/sessions.ts with board.ts): the page's own server's session (the hub),
//! one session for each host it links (through its relay), each host's board followed live, and every host's merged
//! into [`Client::board`], with the moves and marks in flight shown on it. Calls, queries, mutations and threads go
//! to the host they are for.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use futures::future::LocalBoxFuture;
use futures::{FutureExt, StreamExt};
use huntaway_protocol::domain::Task;
use huntaway_protocol::host::{Host, PROTOCOL};
use indexmap::IndexMap;
use serde_json::{Value, json};

use crate::board::HostBoard;
use crate::board::merge::{Board, HostPart, merge_boards};
use crate::board::optimistic::{PendingMarks, PendingMove, shown};
use crate::board::watch::{LiveTaskChange, watch_board};
use crate::observable::Observable;
use crate::query::{Caller, Queries, Query, QueryOptions, groups_invalidated_by};
use crate::route::encode_component;
use crate::runtime::{Connector, HttpPost, Rt, TaskGuard, open, socket_url, spawn};
use crate::session::{Endpoint, Session, SessionOptions, SessionState, SessionView};
use crate::thread::Thread;
use crate::wire::CallError;

/// How long a change waits for the host's event before its optimistic copy goes anyway.
pub const EVENT_WAIT: Duration = Duration::from_secs(5);
/// How long a thread nobody shows stays subscribed.
pub const THREAD_KEEP: Duration = Duration::from_secs(10);

/// How a client reaches its server.
#[derive(Clone)]
pub struct ClientOptions {
    /// The websocket URL of the page's own server's RPC (`ws(s)://<host>/api/rpc`).
    pub server_url: String,
    /// The board token, sent on every request to it; none until it is known.
    pub token: Option<String>,
    /// The HTTP fallback for calls while the websocket is down.
    pub http: Option<Rc<dyn HttpPost>>,
}

/// A linked host that speaks another protocol: it shows "needs an update" and is not subscribed to.
pub fn needs_update(h: &Host) -> bool {
    !h.local
        && (h.status.as_deref() == Some("needs_update")
            || h.protocol.is_some_and(|p| p != PROTOCOL))
}

struct Slot {
    session: Option<Session>,
    _watch: Option<TaskGuard>,
}

impl Slot {
    /// Whether this linked host's slot no longer fits what the hub says of it, and is to be made again: the host needs
    /// an update now, or doesn't any more. A host whose own `host.info` said so (the hub hadn't noticed yet) stopped
    /// being watched; it is tried again once the hub has lost it, as it may come back updated.
    fn outlived(&self, entry: &Host) -> bool {
        match &self.session {
            None => !needs_update(entry),
            Some(s) => {
                needs_update(entry)
                    || !entry.connected
                        && s.view()
                            .with(|v| matches!(v.state, SessionState::NeedsUpdate { .. }))
            }
        }
    }
}

/// A thread the client keeps, and the timer that drops it once nothing has held it for a while.
type KeptThread = (Rc<Thread>, Option<TaskGuard>);

struct Inner {
    rt: Rt,
    connector: Rc<dyn Connector>,
    options: RefCell<ClientOptions>,
    hub: RefCell<Session>,
    local_host_id: Observable<Option<String>>,
    /// The hub's directory: None until it has said.
    hub_hosts: Observable<Option<Vec<Host>>>,
    token_pending: Observable<bool>,
    /// Each host's board, kept across sessions (a new token continues from what it had).
    boards: RefCell<IndexMap<String, Observable<Option<HostBoard>>>>,
    slots: RefCell<IndexMap<String, Slot>>,
    server_board: Observable<Board>,
    board: Observable<Board>,
    moves: Observable<Vec<PendingMove>>,
    marks: Observable<Vec<PendingMarks>>,
    /// Bumped when the hosts or sessions change shape, so the merger follows the new set.
    shape: Observable<u64>,
    next: Cell<u64>,
    live: RefCell<Vec<LiveTaskChange>>,
    queries: RefCell<Option<Rc<Queries>>>,
    threads: RefCell<HashMap<(String, String), KeptThread>>,
    tasks: RefCell<Vec<TaskGuard>>,
}

/// The client: see the module. Clones are the same client.
#[derive(Clone)]
pub struct Client(Rc<Inner>);

impl Client {
    pub fn new(rt: Rt, connector: Rc<dyn Connector>, options: ClientOptions) -> Client {
        let hub = hub_session(&rt, &connector, &options);
        let inner = Rc::new(Inner {
            rt: rt.clone(),
            connector,
            options: RefCell::new(options),
            hub: RefCell::new(hub),
            local_host_id: Observable::new(None),
            hub_hosts: Observable::new(None),
            token_pending: Observable::new(false),
            boards: RefCell::new(IndexMap::new()),
            slots: RefCell::new(IndexMap::new()),
            server_board: Observable::new(Board::default()),
            board: Observable::new(Board::default()),
            moves: Observable::new(vec![]),
            marks: Observable::new(vec![]),
            shape: Observable::new(0),
            next: Cell::new(0),
            live: RefCell::new(vec![]),
            queries: RefCell::new(None),
            threads: RefCell::new(HashMap::new()),
            tasks: RefCell::new(vec![]),
        });
        let weak = Rc::downgrade(&inner);
        let caller: Caller =
            Rc::new(
                move |host: &str, method: &str, payload: Value| match weak.upgrade() {
                    Some(i) => Client(i).call(host, method, payload),
                    None => futures::future::ready(Err(CallError::Disconnected(
                        "the client closed".into(),
                    )))
                    .boxed_local(),
                },
            );
        *inner.queries.borrow_mut() = Some(Queries::new(rt.clone(), caller));
        let client = Client(inner);
        client.start();
        client
    }

    fn start(&self) {
        let i = &self.0;
        let mut tasks = i.tasks.borrow_mut();
        tasks.clear();
        tasks.push(spawn(&*i.rt, health(Rc::downgrade(i))));
        tasks.push(spawn(&*i.rt, watch_hosts(Rc::downgrade(i))));
        tasks.push(spawn(&*i.rt, merger(Rc::downgrade(i))));
    }

    pub(crate) fn rt(&self) -> &Rt {
        &self.0.rt
    }

    /// Every host's board merged, with the changes in flight shown on it: what views read.
    pub fn board(&self) -> &Observable<Board> {
        &self.0.board
    }

    /// The same without the changes in flight.
    pub fn server_board(&self) -> &Observable<Board> {
        &self.0.server_board
    }

    /// A host's own board (`hostBoardAtom`): None until its first snapshot.
    pub fn host_board(&self, host: &str) -> Observable<Option<HostBoard>> {
        self.0
            .boards
            .borrow_mut()
            .entry(host.to_owned())
            .or_insert_with(|| Observable::new(None))
            .clone()
    }

    /// The page's own host's id, once its server has said (`public.health`).
    pub fn local_host_id(&self) -> &Observable<Option<String>> {
        &self.0.local_host_id
    }

    /// The hub's hosts with their live state (`hub.hosts.watch`), the page's own included.
    pub fn hub_hosts(&self) -> &Observable<Option<Vec<Host>>> {
        &self.0.hub_hosts
    }

    /// The page's own server's session.
    pub fn hub(&self) -> Session {
        self.0.hub.borrow().clone()
    }

    /// A host's session: the hub's for the page's own host (or before it is known).
    pub fn session(&self, host: &str) -> Option<Session> {
        let local = self.0.local_host_id.get();
        if local.is_none() || local.as_deref() == Some(host) {
            return Some(self.hub());
        }
        self.0
            .slots
            .borrow()
            .get(host)
            .and_then(|s| s.session.clone())
    }

    /// A host's session's state and what it says of itself (`hostSessionAtom`).
    pub fn session_view(&self, host: &str) -> SessionView {
        let outdated = self.0.hub_hosts.with(|h| {
            h.as_ref()
                .and_then(|h| h.iter().find(|x| x.id == host && needs_update(x)).cloned())
        });
        if let Some(h) = outdated {
            return SessionView {
                state: SessionState::NeedsUpdate {
                    protocol: h.protocol.unwrap_or(0),
                },
                info: None,
            };
        }
        self.session(host)
            .map(|s| s.view().get())
            .unwrap_or_default()
    }

    /// While true, no host's board is subscribed to (the app settles which token to use).
    pub fn set_token_pending(&self, pending: bool) {
        self.0.token_pending.set_if_changed(pending);
        self.bump();
    }

    pub fn token(&self) -> Option<String> {
        self.0.options.borrow().token.clone()
    }

    /// The page's own server's RPC address (`ws(s)://host:port/api/rpc`), as the client was made with.
    pub fn server_url(&self) -> String {
        self.0.options.borrow().server_url.clone()
    }

    /// Signs in with another token: every session is made again with it, and every board continues from what it had.
    pub fn set_token(&self, token: Option<String>) {
        if self.0.options.borrow().token == token {
            return;
        }
        self.0.options.borrow_mut().token = token;
        let options = self.0.options.borrow().clone();
        let old = self
            .0
            .hub
            .replace(hub_session(&self.0.rt, &self.0.connector, &options));
        old.close();
        for (_, slot) in self.0.slots.borrow_mut().drain(..) {
            if let Some(s) = slot.session {
                s.close();
            }
        }
        self.0.hub_hosts.set(None);
        self.start();
        self.bump();
    }

    fn bump(&self) {
        self.0.shape.update(|n| {
            *n += 1;
            true
        });
    }

    /// Calls `method` on `host` (a host id) over its session. A mutation's answer is not written into the board: the
    /// event that follows it is.
    pub fn call(
        &self,
        host: &str,
        method: &str,
        payload: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        match self.session(host) {
            Some(s) => s.call(method, payload),
            None => futures::future::ready(Err(CallError::Disconnected(format!(
                "host {host} isn't reachable"
            ))))
            .boxed_local(),
        }
    }

    /// Calls `method` on the page's own server (for what is asked before its host id is known).
    pub fn call_hub(
        &self,
        method: &str,
        payload: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        self.hub().call(method, payload)
    }

    /// The URL of a socket at `path` (`/api/terminal/<ticket>`, `/api/browser/<ticket>`) on `host`, with `search`
    /// (`?cols=…`, or empty) after it, as `hostSocketUrl` makes it: the page's own server for its own host (or before
    /// it knows which that is), else the hub's relay with a ticket for that path, which passes no query on.
    pub async fn host_socket_url(
        &self,
        host: &str,
        path: &str,
        search: &str,
    ) -> Result<String, String> {
        let (server, local) = (
            self.0.options.borrow().server_url.clone(),
            self.0.local_host_id.get(),
        );
        if local.as_deref().is_none_or(|l| l == host) {
            return Ok(format!("{}{search}", socket_url(&server, path)));
        }
        let answer = self
            .call_hub(
                "hub.hosts.openRelay",
                json!({ "host_id": host, "path": path }),
            )
            .await
            .map_err(|e| format!("the hub gave no relay ticket ({e})"))?;
        let ticket = answer
            .get("ticket")
            .and_then(Value::as_str)
            .ok_or("the hub gave no relay ticket")?;
        Ok(socket_url(
            &server,
            &format!("/api/relay/{}", encode_component(ticket)),
        ))
    }

    /// Opens a websocket other than a session's (a terminal's, a browser's) with the client's connector; one that
    /// hasn't opened after 10 s has failed.
    pub fn connect(
        &self,
        url: &str,
    ) -> LocalBoxFuture<'static, Result<crate::runtime::Socket, String>> {
        let (rt, connector, url) = (self.0.rt.clone(), self.0.connector.clone(), url.to_owned());
        async move { open(&rt, &*connector, &url).await }.boxed_local()
    }

    /// Calls `method` on `host` as a change: the queries of its group there (and the groups it invalidates) are read
    /// again once it has run, whether it succeeded or not.
    ///
    /// The request goes out when this is called, not when the answer is first awaited: as the React page's call does,
    /// so what the page shows next (a switch's new state, "Starting…") never runs ahead of it.
    pub fn mutate(
        &self,
        host: &str,
        method: &str,
        payload: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        let call = self.call(host, method, payload);
        let (queries, host) = (self.queries(), host.to_owned());
        let groups: Vec<String> = groups_invalidated_by(method)
            .into_iter()
            .map(str::to_owned)
            .collect();
        async move {
            let r = call.await;
            let groups: Vec<&str> = groups.iter().map(String::as_str).collect();
            queries.invalidate(&host, &groups);
            r
        }
        .boxed_local()
    }

    /// Reads the queries of `groups` on `host` again (a "Search again", or after a change made another way).
    pub fn invalidate(&self, host: &str, groups: &[&str]) {
        self.queries().invalidate(host, groups);
    }

    fn queries(&self) -> Rc<Queries> {
        self.0
            .queries
            .borrow()
            .clone()
            .expect("the queries are made with the client")
    }

    /// A read of `host` that isn't in the board (see `query`), held while the returned query is.
    pub fn query(&self, host: &str, method: &str, payload: Value, options: QueryOptions) -> Query {
        let board = self.host_board(host).get();
        self.queries()
            .query(host, method, payload, options, board.as_ref())
    }

    /// The window got the focus back.
    pub fn window_focused(&self) {
        self.queries().focused();
    }

    /// Calls `f` for every task change that arrives live from now on (for notifications).
    pub fn on_live_task_change(&self, f: impl Fn(Option<&Arc<Task>>, &Arc<Task>) + 'static) {
        self.0.live.borrow_mut().push(Rc::new(f));
    }

    /// A task's thread, followed while the returned one is held and for ten seconds after.
    pub fn thread(&self, host: &str, task_id: &str) -> Option<ThreadHandle> {
        let key = (host.to_owned(), task_id.to_owned());
        let mut threads = self.0.threads.borrow_mut();
        let thread = match threads.get_mut(&key) {
            Some((t, evict)) => {
                evict.take();
                t.clone()
            }
            None => {
                let t = Thread::open(self.session(host)?, task_id);
                threads.insert(key.clone(), (t.clone(), None));
                t
            }
        };
        Some(ThreadHandle {
            thread,
            key,
            client: Rc::downgrade(&self.0),
        })
    }

    /// Moves, reorders or stars a task (`tasks.update`), shown on the board at once until the host's event for it
    /// comes, or taken back if the host refuses. A second move of the same card replaces the first. The call is made
    /// now, as the web app's is in its click (a check that reads the host next finds it there), and the future waits
    /// for its answer.
    pub fn move_task(
        &self,
        host: &str,
        id: &str,
        patch: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        let n = self.next_n();
        self.0.moves.update(|m| {
            m.retain(|p| !(p.host_id == host && p.id == id));
            m.push(PendingMove {
                host_id: host.into(),
                id: id.into(),
                patch: patch.clone(),
                n,
            });
            true
        });
        let wait = self.update_and_wait(host, id, patch);
        let this = self.clone();
        async move {
            let r = wait.await;
            this.0.moves.update(|m| {
                let before = m.len();
                m.retain(|p| p.n != n);
                m.len() != before
            });
            r
        }
        .boxed_local()
    }

    /// Stars, unstars, sets or clears a task's reminder (`tasks.update`), shown at once, each save on its own: a
    /// refused one takes back only its own change. The call is made now (see [`Client::move_task`]).
    pub fn save_marks(
        &self,
        host: &str,
        id: &str,
        patch: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        let n = self.next_n();
        self.0.marks.update(|m| {
            m.push(PendingMarks {
                host_id: host.into(),
                id: id.into(),
                patch: patch.clone(),
                n,
            });
            true
        });
        let wait = self.update_and_wait(host, id, patch);
        let this = self.clone();
        async move {
            let r = wait.await;
            this.0.marks.update(|m| {
                m.retain(|p| p.n != n);
                true
            });
            r
        }
        .boxed_local()
    }

    fn next_n(&self) -> u64 {
        let n = self.0.next.get();
        self.0.next.set(n + 1);
        n
    }

    /// `tasks.update`, made now, then a wait (at most [`EVENT_WAIT`]) for the board to have the task as the answer
    /// left it.
    fn update_and_wait(
        &self,
        host: &str,
        id: &str,
        patch: Value,
    ) -> LocalBoxFuture<'static, Result<Value, CallError>> {
        let call = self.call(host, "tasks.update", json!({"id": id, "patch": patch}));
        let (this, host, id) = (self.clone(), host.to_owned(), id.to_owned());
        async move {
            let task = call.await?;
            let updated = task
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let tid = task
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            let board = this.host_board(&host);
            let arrived = board.wait_until(move |b| {
                let at = b
                    .as_ref()
                    .and_then(|b| b.tasks.get(&tid))
                    .map_or(updated.as_str(), |t| t.updated_at.as_str());
                (at >= updated.as_str()).then_some(())
            });
            let timeout = this.0.rt.sleep(EVENT_WAIT);
            futures::future::select(Box::pin(arrived), timeout).await;
            Ok(task)
        }
        .boxed_local()
    }
}

/// A held thread (see [`Client::thread`]).
pub struct ThreadHandle {
    pub thread: Rc<Thread>,
    key: (String, String),
    client: Weak<Inner>,
}

impl std::ops::Deref for ThreadHandle {
    type Target = Thread;
    fn deref(&self) -> &Thread {
        &self.thread
    }
}

impl Drop for ThreadHandle {
    fn drop(&mut self) {
        let Some(inner) = self.client.upgrade() else {
            return;
        };
        // The client's own reference and this one: this is the last holder.
        if Rc::strong_count(&self.thread) > 2 {
            return;
        }
        let (rt, weak, key) = (inner.rt.clone(), self.client.clone(), self.key.clone());
        let guard = spawn(&*inner.rt, async move {
            rt.sleep(THREAD_KEEP).await;
            if let Some(i) = weak.upgrade() {
                let mut threads = i.threads.borrow_mut();
                if threads
                    .get(&key)
                    .is_some_and(|(t, _)| Rc::strong_count(t) == 1)
                {
                    threads.remove(&key);
                }
            }
        });
        if let Some(entry) = inner.threads.borrow_mut().get_mut(&self.key) {
            entry.1 = Some(guard);
        }
    }
}

fn hub_session(rt: &Rt, connector: &Rc<dyn Connector>, options: &ClientOptions) -> Session {
    let mut o = SessionOptions::new(options.token.clone());
    if let Some(http) = &options.http {
        o = o.with_http(http.clone(), &options.server_url);
    }
    Session::new(
        rt.clone(),
        connector.clone(),
        Endpoint::Url(options.server_url.clone()),
        o,
    )
}

/// What the page's own server says of itself without a token (`public.health`), asked again each second until it
/// answers: its host id.
async fn health(client: Weak<Inner>) {
    loop {
        let Some((call, rt)) = client.upgrade().map(|i| {
            (
                i.hub.borrow().call_connecting("public.health", Value::Null),
                i.rt.clone(),
            )
        }) else {
            return;
        };
        if let Ok(h) = call.await
            && let Some(id) = h.get("host_id").and_then(Value::as_str)
        {
            if let Some(i) = client.upgrade() {
                i.local_host_id.set_if_changed(Some(id.to_owned()));
                Client(i).bump();
            }
            return;
        }
        rt.sleep(Duration::from_secs(1)).await;
    }
}

/// The hub's directory (`hub.hosts.watch`), subscribed again when the hub's connection comes back. A token turned down
/// ends it. A server without a directory (one that doesn't know the method) is taken as linking no host.
async fn watch_hosts(client: Weak<Inner>) {
    loop {
        let Some((hub, rt)) = client
            .upgrade()
            .map(|i| (i.hub.borrow().clone(), i.rt.clone()))
        else {
            return;
        };
        let mut heard = false;
        let mut stream = hub.stream("hub.hosts.watch", Value::Null);
        let failed = loop {
            match stream.next().await {
                None => break None,
                Some(Err(e)) => break Some(e),
                Some(Ok(hosts)) => {
                    heard = true;
                    let hosts: Vec<Host> = serde_json::from_value(hosts).unwrap_or_else(|e| {
                        log::warn!("a host list this client can't read: {e}");
                        vec![]
                    });
                    let Some(i) = client.upgrade() else { return };
                    i.hub_hosts.set(Some(hosts));
                    Client(i).bump();
                }
            }
        };
        drop(stream);
        match failed {
            Some(e) if e.is_tagged("Unauthorized") => return,
            Some(CallError::Died(_)) | Some(CallError::Failed(_)) => {
                if let Some(i) = client.upgrade() {
                    if i.hub_hosts.with(Option::is_none) {
                        i.hub_hosts.set(Some(vec![]));
                    }
                    Client(i).bump();
                }
                return;
            }
            _ => {}
        }
        hub.wait_connected().await;
        if !heard {
            rt.sleep(Duration::from_secs(1)).await;
        }
    }
}

/// Keeps the hosts' sessions and subscriptions as the hub's directory says, and the merged board as their boards and
/// sessions are: once now, and again on every change.
async fn merger(client: Weak<Inner>) {
    loop {
        let changes = {
            let Some(i) = client.upgrade() else { return };
            let c = Client(i);
            c.ensure_slots();
            c.merge();
            c.changes()
        };
        let mut all = futures::stream::select_all(changes);
        all.next().await;
    }
}

impl Client {
    fn host_ids(&self) -> Vec<String> {
        if self.0.token_pending.get() {
            return vec![];
        }
        let Some(local) = self.0.local_host_id.get() else {
            return vec![];
        };
        let mut ids = vec![local.clone()];
        self.0.hub_hosts.with(|h| {
            for x in h.iter().flatten() {
                if !x.local && x.id != local {
                    ids.push(x.id.clone());
                }
            }
        });
        ids
    }

    /// Sessions and board subscriptions for the hosts on the board, and none for the others.
    fn ensure_slots(&self) {
        let ids = self.host_ids();
        let local = self.0.local_host_id.get();
        self.0.slots.borrow_mut().retain(|id, slot| {
            let keep = ids.contains(id)
                && (Some(id) == local.as_ref()
                    || self.0.hub_hosts.with(|h| {
                        h.iter()
                            .flatten()
                            .find(|h| h.id == *id)
                            .is_none_or(|h| !slot.outlived(h))
                    }));
            if !keep
                && let Some(s) = &slot.session
                && Some(id) != local.as_ref()
            {
                s.close();
            }
            keep
        });
        for id in ids {
            if self.0.slots.borrow().contains_key(&id) {
                continue;
            }
            let entry = self.0.hub_hosts.with(|h| {
                h.as_ref()
                    .and_then(|h| h.iter().find(|x| x.id == id).cloned())
            });
            let is_local = Some(&id) == local.as_ref();
            let slot = if !is_local && entry.as_ref().is_some_and(needs_update) {
                Slot {
                    session: None,
                    _watch: None,
                }
            } else {
                let session = if is_local {
                    self.hub()
                } else {
                    self.relay_session(&id)
                };
                let board = self.host_board(&id);
                let weak = Rc::downgrade(&self.0);
                let on_live: LiveTaskChange = Rc::new(move |was, now| {
                    if let Some(i) = weak.upgrade() {
                        for f in i.live.borrow().iter() {
                            f(was, now);
                        }
                    }
                });
                let watch = spawn(
                    &*self.0.rt,
                    watch_board(session.clone(), id.clone(), board, Some(on_live)),
                );
                // What was read or followed on the host's session before goes on with this one.
                for ((host, _), (thread, _)) in self.0.threads.borrow().iter() {
                    if *host == id {
                        thread.follow(&session);
                    }
                }
                Slot {
                    session: Some(session),
                    _watch: Some(watch),
                }
            };
            let reachable = slot.session.is_some();
            self.0.slots.borrow_mut().insert(id.clone(), slot);
            if reachable {
                self.queries().reachable(&id);
            }
        }
    }

    /// A linked host's session through the hub's relay: each connection asks the hub for a single-use ticket, once
    /// the hub says the host is connected. Its requests carry no token (the hub pipes them to the host as they are).
    fn relay_session(&self, host: &str) -> Session {
        let weak = Rc::downgrade(&self.0);
        let host = host.to_owned();
        let ticket = Rc::new(move || -> LocalBoxFuture<'static, Result<String, String>> {
            let (weak, host) = (weak.clone(), host.clone());
            Box::pin(async move {
                let i = weak.upgrade().ok_or("the client closed")?;
                let listed = i.hub_hosts.clone();
                drop(i);
                let h = host.clone();
                listed
                    .wait_until(move |hs| {
                        hs.as_ref()?
                            .iter()
                            .any(|x| x.id == h && x.connected)
                            .then_some(())
                    })
                    .await;
                let i = weak.upgrade().ok_or("the client closed")?;
                let (hub, server) = (
                    i.hub.borrow().clone(),
                    i.options.borrow().server_url.clone(),
                );
                drop(i);
                let answer = hub
                    .call_connecting("hub.hosts.openRelay", json!({"host_id": host}))
                    .await
                    .map_err(|e| format!("the hub gave no relay ticket ({e})"))?;
                let ticket = answer
                    .get("ticket")
                    .and_then(Value::as_str)
                    .ok_or("the hub gave no relay ticket")?;
                Ok(socket_url(
                    &server,
                    &format!("/api/relay/{}", encode_component(ticket)),
                ))
            })
        });
        Session::new(
            self.0.rt.clone(),
            self.0.connector.clone(),
            Endpoint::Dynamic(ticket),
            SessionOptions::new(None),
        )
    }

    /// Everything the merged board is made from changing.
    fn changes(&self) -> Vec<futures::stream::LocalBoxStream<'static, ()>> {
        let i = &self.0;
        let mut out: Vec<futures::stream::LocalBoxStream<'static, ()>> = vec![
            i.shape.changes().boxed_local(),
            i.hub_hosts.changes().boxed_local(),
            i.local_host_id.changes().boxed_local(),
            i.moves.changes().boxed_local(),
            i.marks.changes().boxed_local(),
            i.hub.borrow().view().changes().boxed_local(),
        ];
        for b in i.boards.borrow().values() {
            out.push(b.changes().boxed_local());
        }
        for s in i.slots.borrow().values() {
            if let Some(s) = &s.session {
                out.push(s.view().changes().boxed_local());
            }
        }
        out
    }

    fn merge(&self) {
        let i = &self.0;
        let local = i.local_host_id.get();
        let listed = i.hub_hosts.with(Option::is_some);
        let entries = i.hub_hosts.get().unwrap_or_default();
        let parts: Vec<HostPart> = self
            .host_ids()
            .into_iter()
            .map(|id| {
                let session = self.session_view(&id);
                let outdated = Some(&id) != local.as_ref()
                    && matches!(session.state, SessionState::NeedsUpdate { .. });
                HostPart {
                    board: if outdated {
                        None
                    } else {
                        self.host_board(&id).get()
                    },
                    entry: entries.iter().find(|h| h.id == id).cloned(),
                    host_id: id,
                    session,
                }
            })
            .collect();
        let queries = self.queries();
        for p in &parts {
            if let Some(b) = &p.board {
                queries.board_changed(&p.host_id, b);
            }
        }
        let server = i
            .server_board
            .with(|prev| merge_boards(prev, &parts, local.as_deref(), listed));
        let board = i.moves.with(|m| i.marks.with(|k| shown(&server, m, k)));
        i.server_board.set(server);
        i.board.set(board);
    }
}

#[cfg(test)]
mod tests {
    // The cases of packages/client/test/sessions.test.ts: sessions, the board, optimistic moves.
    use super::*;
    use crate::runtime::Runtime as _;
    use crate::testing::fixtures::{host_entry, info, snapshot, task};
    use crate::testing::{FakeHost, FakeNetwork, TestRuntime};
    use futures::channel::oneshot;

    const LATER: &str = "2026-11-02T09:00:00.000Z";

    fn client(rt: &Rc<TestRuntime>, net: FakeNetwork) -> Client {
        let own = net.0[0].id.clone();
        let c = Client::new(
            rt.clone(),
            Rc::new(net),
            ClientOptions {
                server_url: format!("ws://{own}/api/rpc"),
                token: Some("t".into()),
                http: None,
            },
        );
        rt.run();
        c
    }

    fn title(c: &Client, id: &str) -> Option<String> {
        c.board().with(|b| b.tasks.get(id).map(|t| t.title.clone()))
    }

    #[test]
    fn folds_the_page_s_own_hosts_board_stream_and_its_session_goes_live() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        let b = c.board().get();
        assert!(b.loaded);
        assert_eq!((b.authed, b.connected), (Some(true), true));
        assert_eq!(b.local_host_id.as_deref(), Some("host-a"));
        assert_eq!(
            b.hosts
                .iter()
                .map(|h| (h.id.as_str(), h.name.as_str(), h.local, h.connected))
                .collect::<Vec<_>>(),
            [("host-a", "host-a's machine", true, true)]
        );
        assert_eq!(b.tasks.keys().collect::<Vec<_>>(), ["task-1"]);
        assert_eq!(&*b.tasks["task-1"].host_id, "host-a");
        // Live events.
        a.emit(
            json!({"type": "task", "task": task(json!({"title": "Changed", "updated_at": LATER}))}),
        );
        rt.run();
        assert_eq!(title(&c, "task-1").as_deref(), Some("Changed"));
        // Every request carried the token.
        let requests: Vec<Value> = a
            .received()
            .into_iter()
            .filter(|m| m["_tag"] == "Request")
            .collect();
        assert!(
            requests
                .iter()
                .all(|r| r["headers"] == json!([["authorization", "Bearer t"]]))
        );
        // The chunks were acknowledged.
        assert!(a.received().iter().any(|m| m["_tag"] == "Ack"));
    }

    #[test]
    fn a_dropped_connection_keeps_the_board_then_resubscribes_from_the_last_event_it_had() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        a.emit(
            json!({"type": "task", "task": task(json!({"title": "Before", "updated_at": LATER}))}),
        );
        rt.run();
        a.drop_connection();
        rt.run();
        let offline = c.board().get();
        // Offline, it shows what it had: a failed connection does not empty a host's board.
        assert!(!offline.connected);
        assert_eq!((offline.authed, offline.loaded), (Some(true), true));
        assert_eq!(title(&c, "task-1").as_deref(), Some("Before"));
        assert!(matches!(
            c.session_view("host-a").state,
            SessionState::Offline { .. }
        ));
        // What happened meanwhile is replayed after the `since` it gives.
        a.emit(json!({"type": "task", "task": task(json!({"title": "Meanwhile", "updated_at": LATER}))}));
        a.reconnect();
        rt.advance(500);
        assert!(c.board().with(|b| b.connected));
        assert_eq!(title(&c, "task-1").as_deref(), Some("Meanwhile"));
        assert_eq!(a.subscriptions(), [None, Some(("boot-1".into(), 2))]);
    }

    #[test]
    fn after_resync_and_after_the_host_restarted_it_takes_a_fresh_snapshot() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        a.set_snapshot(snapshot(
            json!({"seq": 5, "tasks": [task(json!({"title": "From the snapshot"}))]}),
        ));
        a.resync();
        rt.run();
        assert_eq!(title(&c, "task-1").as_deref(), Some("From the snapshot"));
        assert_eq!(a.subscriptions().last().cloned().flatten(), None);
        // A new boot cannot replay the old one's events.
        a.drop_connection();
        rt.run();
        a.set_boot("boot-2");
        a.set_snapshot(snapshot(
            json!({"seq": 1, "tasks": [task(json!({"title": "After the restart"}))]}),
        ));
        a.reconnect();
        rt.advance(500);
        assert_eq!(title(&c, "task-1").as_deref(), Some("After the restart"));
        assert_eq!(
            a.subscriptions().last().cloned().flatten(),
            Some(("boot-1".into(), 5))
        );
        let hb = c.host_board("host-a").get().unwrap();
        assert_eq!((hb.boot.as_str(), hb.seq), ("boot-2", 1));
    }

    #[test]
    fn the_page_s_own_host_turning_the_token_down_shows_the_token_screen() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        a.refuse();
        rt.run();
        let b = c.board().get();
        assert_eq!((b.authed, b.connected), (Some(false), false));
        assert_eq!(c.session_view("host-a").state, SessionState::Unauthorized);
        // A new token makes the session again, and the board continues from what it had.
        c.set_token(Some("t2".into()));
        rt.run();
        assert_eq!(
            c.board().with(|b| (b.authed, b.connected)),
            (Some(true), true)
        );
        assert_eq!(
            a.subscriptions().last().cloned().flatten(),
            Some(("boot-1".into(), 1))
        );
    }

    #[test]
    fn a_host_that_speaks_another_protocol_needs_an_update() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let newer = info("host-a", json!({"protocol": PROTOCOL + 1}));
        a.answer("host.info", move |_| Ok(newer.clone()));
        let c = client(&rt, FakeNetwork(vec![a]));
        assert_eq!(
            c.session_view("host-a").state,
            SessionState::NeedsUpdate {
                protocol: PROTOCOL + 1
            }
        );
    }

    #[test]
    fn each_host_has_a_session_of_its_own_through_the_hubs_relay() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let b = FakeHost::new(&rt, "host-b");
        b.set_snapshot(snapshot(json!({"tasks": [task(json!({"title": "On b"}))]})));
        b.answer("tasks.get", |_| Ok(task(json!({"title": "Got from b"}))));
        // The relay URL ends in the ticket, which the fake network routes by: here the host's id.
        a.answer("hub.hosts.openRelay", |p| {
            Ok(json!({"ticket": p["host_id"]}))
        });
        let c = client(&rt, FakeNetwork(vec![a.clone(), b.clone()]));
        a.set_hosts(json!([
            host_entry(
                "host-a",
                json!({"name": "host-a's machine", "local": true, "mode": "local", "url": null})
            ),
            host_entry("host-b", json!({}))
        ]));
        rt.run();
        let board = c.board().get();
        assert!(board.loaded);
        assert_eq!(
            c.host_board("host-b").get().unwrap().tasks["task-1"].title,
            "On b"
        );
        assert_eq!(
            c.session_view("host-b").info.unwrap().host_name,
            "host-b's machine"
        );
        assert_eq!(
            board
                .hosts
                .iter()
                .map(|h| (h.id.as_str(), h.local, h.connected))
                .collect::<Vec<_>>(),
            [("host-a", true, true), ("host-b", false, true)]
        );
        // One connection each; the relayed one carries no token.
        assert_eq!((a.connections(), b.connections()), (1, 1));
        assert!(
            b.received()
                .iter()
                .filter(|m| m["_tag"] == "Request")
                .all(|r| r["headers"] == json!([]))
        );
        let got = Rc::new(RefCell::new(None));
        let g = got.clone();
        let call = c.call("host-b", "tasks.get", json!({"id": "DEMO-1"}));
        rt.spawn(Box::pin(async move { *g.borrow_mut() = Some(call.await) }));
        rt.run();
        assert_eq!(
            got.borrow().clone().unwrap().unwrap()["title"],
            "Got from b"
        );
        assert!(b.calls().iter().any(|(m, _)| m == "tasks.get"));
        assert!(!a.calls().iter().any(|(m, _)| m == "tasks.get"));
        // The merged board has a's task under the id both have.
        assert_eq!(title(&c, "task-1").as_deref(), Some("A task"));
    }

    /// Host a linking host b (its entry with `patch` over it), and the client of a page opened on a.
    fn linked(patch: Value) -> (Rc<TestRuntime>, FakeHost, FakeHost, Client) {
        let rt = TestRuntime::new();
        let (a, b) = (FakeHost::new(&rt, "host-a"), FakeHost::new(&rt, "host-b"));
        b.set_snapshot(snapshot(
            json!({"tasks": [task(json!({"id": "task-b", "title": "On b"}))]}),
        ));
        a.answer("hub.hosts.openRelay", |p| {
            Ok(json!({"ticket": p["host_id"]}))
        });
        a.set_hosts(hosts_with(patch));
        let c = client(&rt, FakeNetwork(vec![a.clone(), b.clone()]));
        (rt, a, b, c)
    }

    fn hosts_with(patch: Value) -> Value {
        json!([
            host_entry(
                "host-a",
                json!({"name": "host-a's machine", "local": true, "mode": "local", "url": null})
            ),
            host_entry("host-b", patch)
        ])
    }

    fn outdated() -> Value {
        json!({"connected": false, "protocol": PROTOCOL + 1, "status": "needs_update"})
    }

    fn away() -> Value {
        json!({"connected": false, "protocol": null, "status": "offline"})
    }

    fn needs_update_state() -> SessionState {
        SessionState::NeedsUpdate {
            protocol: PROTOCOL + 1,
        }
    }

    #[test]
    fn a_linked_host_that_needed_an_update_is_subscribed_to_once_it_is_updated() {
        let (rt, a, b, c) = linked(outdated());
        b.answer("host.status", |_| Ok(json!({"ok": true})));
        assert_eq!(c.session_view("host-b").state, needs_update_state());
        assert_eq!((b.connections(), title(&c, "task-b")), (0, None));
        // A page of it open meanwhile: it can't be read yet.
        let read = c.query(
            "host-b",
            "host.status",
            Value::Null,
            QueryOptions::default(),
        );
        rt.run();
        assert!(matches!(read.state.get().value, Some(Err(_))));
        // It restarts into the update.
        a.set_hosts(hosts_with(away()));
        rt.run();
        a.set_hosts(hosts_with(json!({})));
        rt.run();
        assert!(c.session_view("host-b").state.is_live());
        assert_eq!(title(&c, "task-b").as_deref(), Some("On b"));
        assert_eq!(read.state.get().value, Some(Ok(json!({"ok": true}))));
        assert_eq!((b.connections(), b.subscriptions().len()), (1, 1));
    }

    #[test]
    fn a_linked_host_that_comes_to_need_an_update_is_left_and_its_threads_go_on_after() {
        let (rt, a, b, c) = linked(json!({}));
        let thread = c.thread("host-b", "task-b").unwrap();
        rt.run();
        let watched = || {
            b.calls()
                .iter()
                .filter(|(m, _)| m == "threads.watch")
                .count()
        };
        assert_eq!(watched(), 1);
        a.set_hosts(hosts_with(outdated()));
        rt.run();
        assert_eq!(c.session_view("host-b").state, needs_update_state());
        assert_eq!(title(&c, "task-b"), None);
        rt.advance(60_000);
        assert_eq!((b.connections(), watched()), (1, 1));
        a.set_hosts(hosts_with(json!({})));
        rt.run();
        assert!(c.session_view("host-b").state.is_live());
        assert_eq!(title(&c, "task-b").as_deref(), Some("On b"));
        // The thread a view still holds is followed on the new session, as is one asked for now.
        assert_eq!((b.connections(), watched()), (2, 2));
        assert!(Rc::ptr_eq(
            &thread.thread,
            &c.thread("host-b", "task-b").unwrap().thread
        ));
    }

    #[test]
    fn a_linked_host_that_said_itself_it_needs_an_update_is_tried_again_once_it_was_away() {
        let (rt, a, b, c) = linked(away());
        // The hub still has it as it was when the page reaches the newer one.
        b.answer("host.info", |_| {
            Ok(info("host-b", json!({"protocol": PROTOCOL + 1})))
        });
        a.set_hosts(hosts_with(json!({})));
        rt.run();
        assert_eq!(c.session_view("host-b").state, needs_update_state());
        rt.advance(60_000);
        assert_eq!(b.subscriptions().len(), 1);
        b.answer("host.info", |_| Ok(info("host-b", json!({}))));
        a.set_hosts(hosts_with(away()));
        rt.run();
        a.set_hosts(hosts_with(json!({})));
        rt.run();
        assert!(c.session_view("host-b").state.is_live());
        assert_eq!(title(&c, "task-b").as_deref(), Some("On b"));
    }

    /// A move's answer, given by the test; and what the move gave, once it has.
    type Answer = oneshot::Sender<Result<Value, Value>>;
    type Done = Rc<RefCell<Option<Result<Value, CallError>>>>;

    fn moving() -> (Rc<TestRuntime>, FakeHost, Client, Answer, Done) {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let (tx, rx) = oneshot::channel::<Result<Value, Value>>();
        let rx = RefCell::new(Some(rx));
        a.on("tasks.update", move |_| {
            let rx = rx.borrow_mut().take().unwrap();
            Box::pin(async move { rx.await.unwrap() })
        });
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        let done = Rc::new(RefCell::new(None));
        let (c2, d) = (c.clone(), done.clone());
        rt.spawn(Box::pin(async move {
            *d.borrow_mut() = Some(
                c2.move_task(
                    "host-a",
                    "task-1",
                    json!({"status": "in_progress", "position": 3}),
                )
                .await,
            );
        }));
        rt.run();
        (rt, a, c, tx, done)
    }

    #[test]
    fn a_moved_card_shows_in_its_new_place_at_once_and_stays_when_the_hosts_event_comes() {
        let (rt, a, c, answer, done) = moving();
        let shown = c.board().get();
        assert_eq!(shown.tasks["task-1"].status.as_str(), "in_progress");
        assert_eq!(shown.tasks["task-1"].position, 3.0);
        assert_eq!(
            c.server_board().get().tasks["task-1"].status.as_str(),
            "todo"
        );
        assert_eq!(
            a.calls()
                .into_iter()
                .filter(|(m, _)| m == "tasks.update")
                .collect::<Vec<_>>(),
            [(
                "tasks.update".to_owned(),
                json!({"id": "task-1", "patch": {"status": "in_progress", "position": 3}})
            )]
        );
        let moved = task(json!({"status": "in_progress", "position": 3, "updated_at": LATER}));
        a.emit(json!({"type": "task", "task": moved.clone()}));
        answer.send(Ok(moved)).unwrap();
        rt.run();
        assert!(done.borrow().as_ref().unwrap().is_ok());
        let b = c.board().get();
        assert_eq!(
            (
                b.tasks["task-1"].status.as_str(),
                b.tasks["task-1"].updated_at.as_str()
            ),
            ("in_progress", LATER)
        );
    }

    #[test]
    fn a_move_the_host_refuses_goes_back() {
        let (rt, _a, c, answer, done) = moving();
        assert_eq!(
            c.board().get().tasks["task-1"].status.as_str(),
            "in_progress"
        );
        answer.send(Err(json!({"_tag": "Conflict", "reason": "todos_unfinished", "detail": "its todo list is not done"}))).unwrap();
        rt.run();
        assert!(
            done.borrow()
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .is_tagged("Conflict")
        );
        assert_eq!(c.board().get().tasks["task-1"].status.as_str(), "todo");
    }

    #[test]
    fn a_move_whose_event_never_comes_stops_showing_after_five_seconds() {
        let (rt, _a, c, answer, done) = moving();
        answer
            .send(Ok(task(
                json!({"status": "in_progress", "position": 3, "updated_at": LATER}),
            )))
            .unwrap();
        rt.run();
        assert!(done.borrow().is_none());
        assert_eq!(
            c.board().get().tasks["task-1"].status.as_str(),
            "in_progress"
        );
        rt.advance(5_000);
        assert!(done.borrow().is_some());
        assert_eq!(c.board().get().tasks["task-1"].status.as_str(), "todo");
    }

    #[test]
    fn notifies_live_task_changes_and_not_what_a_snapshot_or_replay_brings() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.emit(json!({"type": "task", "task": task(json!({"title": "Before the page"}))}));
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        let seen = Rc::new(RefCell::new(vec![]));
        let s = seen.clone();
        c.on_live_task_change(move |was, now| {
            s.borrow_mut()
                .push((was.map(|w| w.title.clone()), now.title.clone()))
        });
        a.emit(
            json!({"type": "task", "task": task(json!({"title": "Live", "updated_at": LATER}))}),
        );
        rt.run();
        a.drop_connection();
        rt.run();
        a.emit(json!({"type": "task", "task": task(json!({"title": "Replayed", "updated_at": LATER}))}));
        a.reconnect();
        rt.advance(500);
        assert_eq!(title(&c, "task-1").as_deref(), Some("Replayed"));
        // What the page loaded with (the snapshot) and what a replay brought are not notified.
        assert_eq!(
            *seen.borrow(),
            [(Some("A task".to_owned()), "Live".to_owned())]
        );
    }

    #[test]
    fn a_thread_is_followed_while_held_and_ten_seconds_after() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        let t = c.thread("host-a", "task-1").unwrap();
        rt.run();
        // The fake has no threads.watch: the subscription fails as a defect and is tried again later.
        assert!(
            a.calls()
                .iter()
                .any(|(m, p)| m == "threads.watch" && p["limit"] == 300)
        );
        drop(t);
        rt.advance(9_000);
        assert_eq!(c.0.threads.borrow().len(), 1);
        rt.advance(1_000);
        assert!(c.0.threads.borrow().is_empty());
    }

    // packages/client/test/thread.test.ts: a thread that failed is asked for again when the user says.
    #[test]
    fn a_failed_thread_is_read_again_when_asked() {
        let rt = TestRuntime::new();
        let a = FakeHost::new(&rt, "host-a");
        a.answer("threads.watch", |_| Err(json!({"_tag": "NotFound"})));
        let c = client(&rt, FakeNetwork(vec![a.clone()]));
        let t = c.thread("host-a", "task-1").unwrap();
        rt.run();
        assert_eq!(
            t.view.get().failed.as_deref(),
            Some("This task isn't on its host any more.")
        );
        let asked = || {
            a.calls()
                .iter()
                .filter(|(m, _)| m == "threads.watch")
                .count()
        };
        // It isn't tried again by itself.
        rt.advance(60_000);
        assert_eq!(asked(), 1);
        t.thread.reload();
        assert_eq!(t.view.get().failed, None);
        rt.run();
        assert_eq!(asked(), 2);
        assert!(t.view.get().failed.is_some());
    }
}
