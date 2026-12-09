//! One live connection per linked host (apps/server/src/hosts/LinkConnections.ts; docs/plan/08-hosts.md, A link is a
//! control connection, The mesh; inventory 05 §2.2, §9).
//!
//! - A link this host dials (`outbound`): a websocket to the host's `/api/rpc` with a sealed session of kind `link`,
//!   `link.hello` both ways, the RPC client's ping, back-off from 1 s doubling to 30 s, from 1 s again after a
//!   connection that came up. Each link's loop is a task keyed by its id: starting it again replaces it, forgetting the
//!   link stops it. With its Mesh switch on it also holds `link.attach` open on that connection, so the host can ask this
//!   one for sockets (the host registers it as `reverse`).
//! - A host that dials in (`inbound`, with the hub token) holds `link.attach` open, saying who it is; this host asks it
//!   for sockets through that stream (`OpenStream`), which it answers on `/api/link/stream/<id>`. The RPC client for it
//!   runs over such a socket, a new one on each reconnect.
//! - A hub this host dialled in to (`--hub`), which lets it reach it back (`link.ticket`), is registered as `hub`.
//!
//! The trust rules are kept exactly: a dial-in is refused under an id already connected (either way), under the id of
//! a `reverse` link, and under a profile's assistant host this host dials, even while that link is down; a dialled
//! connection replaces whatever is registered; one that attaches back replaces a dial-in or reverse registration.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{
    AssertedSession, AssertedSessionKind, LINK_HEADER, LinkHello, LinkStatus, OpenStream,
    SESSION_HEADER, Scope as WireScope,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::host::PROTOCOL;
use huntaway_protocol::session::{Session, SessionKind};
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::link::{self as repo, LinkMode, LinkRow, NewLink};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::AbortHandle;

use crate::peer::{CallError, Connector, PING, PeerClient};
use crate::pipe::{self, End, PipeOptions, SPLIT_AT, dial, speaks_rpc, ws_url};
use crate::seal::{self, now_ms};

/// How a connection came: this host dialled it, it dialled in, it dialled this host and attached back on that
/// connection (`reverse`), or this host dialled in to it as a hub (`hub`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Dialled,
    DialIn,
    Reverse,
    Hub,
}

/// How a link looks now: the directory shows it, `hub.hosts.watch` streams it.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkView {
    pub status: LinkStatus,
    /// Why it is offline or refused.
    pub reason: Option<String>,
    /// What the host said of itself when it last connected.
    pub hello: Option<LinkHello>,
    pub last_message_at: Option<String>,
    pub via: Option<Via>,
}

impl LinkView {
    fn initial() -> LinkView {
        LinkView {
            status: LinkStatus::Connecting,
            reason: None,
            hello: None,
            last_message_at: None,
            via: None,
        }
    }
}

/// How a link is reached for another socket.
enum Opener {
    /// Dialled again, with the session sealed under the host's token.
    Dialled { url: String, token: String },
    /// Asked of the host on its attach stream.
    DialIn(Arc<DialIn>),
    /// A ticket of the hub's on the control connection, then its `/api/relay/<ticket>`.
    ViaHub {
        url: String,
        control: Arc<PeerClient>,
    },
}

/// A host that dialled in (or attached back): its requests for sockets, and why it was dropped.
pub struct DialIn {
    id: String,
    requests: mpsc::UnboundedSender<OpenStream>,
    dropped: watch::Sender<Option<String>>,
}

/// A connection this host can use: the host's client and what it said.
pub struct Live {
    pub id: String,
    pub hello: LinkHello,
    pub client: Arc<PeerClient>,
    pub via: Via,
    opener: Opener,
    /// Set when it is dropped (a dial-in's or a hub's).
    dropped: watch::Sender<Option<String>>,
}

/// The hub's own session on a host: every board scope and `link`, for 7 days.
pub fn link_session(now: i64) -> AssertedSession {
    AssertedSession {
        kind: AssertedSessionKind::Link,
        scopes: vec![
            WireScope::Read,
            WireScope::Operate,
            WireScope::Git,
            WireScope::Terminal,
            WireScope::Settings,
            WireScope::Admin,
            WireScope::Link,
        ],
        device_id: None,
        exp: now + LINK_SESSION.as_millis() as i64,
    }
}

/// A link's own session lasts this long; a connection that outlives it is dialled again.
const LINK_SESSION: Duration = Duration::from_secs(7 * 24 * 3600);
/// How long `link.hello` may take, and a dial-in host to answer a request for a socket.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const STREAM_TIMEOUT: Duration = Duration::from_secs(30);
/// An attach-back (or a hub's connection) that lasted this long resets its back-off.
pub const LASTED: Duration = Duration::from_secs(60);

/// Whether a peer that said `hello` joins the mesh: it speaks this protocol and has the capability.
pub fn meshes(hello: &LinkHello) -> bool {
    hello.protocol == PROTOCOL && hello.capabilities.iter().any(|c| c == "mesh")
}

/// Whether this host shares its board with `live` (settings sync, the mesh's directory), `row` being its link: always
/// but for a host that dialled in, which is shared with only while its link's Mesh switch is on.
pub fn shared_with(via: Via, row: Option<&LinkRow>) -> bool {
    via != Via::DialIn || row.is_some_and(|r| r.mode == LinkMode::Inbound && r.mesh)
}

/// What a host may be asked to open for its peer (`STREAM_PATH`): its RPC, a terminal or a task's browser by its
/// ticket, or a relay by its ticket (a hop on the way to a host further on).
pub fn stream_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/") else {
        return false;
    };
    let ticket = |t: &str| {
        !t.is_empty()
            && t.len() <= 200
            && t.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    };
    rest == "rpc"
        || rest.strip_prefix("terminal/").is_some_and(ticket)
        || rest.strip_prefix("browser/").is_some_and(ticket)
        || rest.strip_prefix("relay/").is_some_and(|t| {
            t.len() == 64
                && t.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
}

/// `n` random bytes as lower-case hex.
pub fn random_hex(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).expect("the system's random source");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A host this one can't reach now.
pub fn offline(id: &str, name: &str) -> RpcError {
    RpcError::HostOffline {
        host_id: id.to_owned(),
        host_name: name.to_owned(),
    }
}

/// An `Unavailable`'s reason (another error's tag).
fn unavailable_reason(e: RpcError) -> String {
    match e {
        RpcError::Unavailable { reason, .. } => reason,
        other => other.tag().to_owned(),
    }
}

/// What the hosts area needs of the server.
pub struct HostsParts {
    pub db: Arc<Db>,
    pub events: Arc<Events>,
    pub host_id: String,
    pub host_name: String,
    /// This host's board token, and the hub token hosts dial in with.
    pub token: String,
    pub hub_token: String,
    /// What this host says of itself in `link.hello` now (its role as its settings have it).
    pub hello: Arc<dyn Fn() -> LinkHello + Send + Sync>,
    /// How SSH links are reached (none: an `ssh` link is shown offline).
    pub ssh: Option<crate::ssh::Ssh>,
}

#[derive(Default)]
struct State {
    views: HashMap<String, LinkView>,
    lives: HashMap<String, Arc<Live>>,
    handoffs: HashMap<String, oneshot::Sender<End>>,
    /// The dial-in hosts by the RPC connection they attached on.
    attached_on: HashMap<u64, Arc<Live>>,
    loops: HashMap<String, AbortHandle>,
}

pub struct Connections {
    pub parts: HostsParts,
    state: Mutex<State>,
    changes: watch::Sender<u64>,
    local: watch::Sender<Option<String>>,
    me: Weak<Connections>,
}

/// Ends a task when dropped.
pub struct Task(pub AbortHandle);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What `attach` gives the `link.attach` handler: the requests for sockets, why the host was dropped, and the
/// registration, which ends when it is dropped (the stream ended or its client went).
pub struct Attached {
    pub requests: mpsc::UnboundedReceiver<OpenStream>,
    pub dropped: watch::Receiver<Option<String>>,
    pub registration: Registration,
}

pub struct Registration {
    conns: Arc<Connections>,
    live: Arc<Live>,
    over: Option<u64>,
    _ticker: Task,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(over) = self.over {
            let mut s = self.conns.state();
            if s.attached_on
                .get(&over)
                .is_some_and(|l| Arc::ptr_eq(l, &self.live))
            {
                s.attached_on.remove(&over);
            }
        }
        self.conns.unregister(&self.live);
    }
}

type Boxed<T> = Pin<Box<dyn Future<Output = T> + Send>>;

impl Connections {
    pub fn new(parts: HostsParts) -> Arc<Connections> {
        Arc::new_cyclic(|me| Connections {
            parts,
            state: Mutex::default(),
            changes: watch::channel(0).0,
            local: watch::channel(None).0,
            me: me.clone(),
        })
    }

    fn arc(&self) -> Arc<Connections> {
        self.me
            .upgrade()
            .expect("the connections outlive their tasks")
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn row(&self, id: &str) -> Option<LinkRow> {
        self.parts.db.read(|c| repo::get(c, id)).ok().flatten()
    }

    pub fn rows(&self) -> Vec<LinkRow> {
        self.parts.db.read(repo::list).unwrap_or_default()
    }

    fn name_of(&self, id: &str) -> String {
        self.row(id)
            .map(|r| r.name)
            .unwrap_or_else(|| id.to_owned())
    }

    /// `HostOffline` for `id`.
    pub fn offline(&self, id: &str) -> RpcError {
        offline(id, &self.name_of(id))
    }

    fn bump(&self) {
        self.changes.send_modify(|n| *n += 1);
    }

    /// Tells `changes` that the links themselves changed.
    pub fn touch(&self) {
        self.bump();
    }

    /// Something about the hosts changed: a link's state, or the links themselves.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    fn set_view(&self, id: &str, change: impl FnOnce(&mut LinkView)) {
        {
            let mut s = self.state();
            change(
                s.views
                    .entry(id.to_owned())
                    .or_insert_with(LinkView::initial),
            );
        }
        self.bump();
    }

    /// Every link's state now.
    pub fn views(&self) -> HashMap<String, LinkView> {
        self.state().views.clone()
    }

    /// The live connection to `id`, or `HostOffline`.
    pub fn live(&self, id: &str) -> Result<Arc<Live>, RpcError> {
        let found = self.state().lives.get(id).cloned();
        found.ok_or_else(|| self.offline(id))
    }

    /// Every live connection.
    pub fn connected(&self) -> Vec<Arc<Live>> {
        self.state().lives.values().cloned().collect()
    }

    /// The dial-in host registered by `attach` on RPC connection `over`, while it is the registered one for its id.
    pub fn dial_in_over(&self, over: u64) -> Option<Arc<Live>> {
        let s = self.state();
        let live = s.attached_on.get(&over)?;
        s.lives
            .get(&live.id)
            .filter(|l| Arc::ptr_eq(l, live))
            .cloned()
    }

    /// The socket a host opened for request `id`: who is waiting for it, if anyone.
    pub fn arrived(&self, id: &str) -> Option<oneshot::Sender<End>> {
        self.state().handoffs.remove(id)
    }

    /// The server listens at `local` (`http://host:port`): sockets a peer asks for are piped to it from now on.
    pub fn listening(&self, local: &str) {
        self.local.send_replace(Some(local.to_owned()));
    }

    /// Connected (or `needs_update`): its state, and its heard time kept current while the ticker lasts.
    fn connected_view(&self, id: &str, hello: &LinkHello, via: Via) -> Task {
        let heard = now_timestamp();
        let same = hello.protocol == PROTOCOL;
        let hello = hello.clone();
        let protocol = hello.protocol;
        self.set_view(id, |v| {
            *v = LinkView {
                status: if same {
                    LinkStatus::Connected
                } else {
                    LinkStatus::NeedsUpdate
                },
                reason: (!same)
                    .then(|| format!("it speaks protocol {protocol}, this hub {PROTOCOL}")),
                hello: Some(hello),
                last_message_at: Some(heard),
                via: Some(via),
            }
        });
        // The ping ends a connection silent for a minute, so a live one was heard from within one ping.
        let me = self.me.clone();
        let id = id.to_owned();
        Task(
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(PING).await;
                    let Some(me) = me.upgrade() else { return };
                    let at = now_timestamp();
                    me.set_view(&id, |v| v.last_message_at = Some(at));
                }
            })
            .abort_handle(),
        )
    }

    /// When `live` ends: unregistered if still the registered one, `last_seen` written, shown offline.
    fn unregister(&self, live: &Arc<Live>) {
        let was = {
            let mut s = self.state();
            if s.lives.get(&live.id).is_some_and(|l| Arc::ptr_eq(l, live)) {
                s.lives.remove(&live.id);
                true
            } else {
                false
            }
        };
        if !was {
            return;
        }
        let heard = self
            .state()
            .views
            .get(&live.id)
            .and_then(|v| v.last_message_at.clone());
        if let Some(at) = heard {
            let _ = self
                .parts
                .db
                .tx(|tx| repo::set_last_seen(tx, &live.id, &at));
        }
        self.set_view(&live.id, |v| {
            if v.status != LinkStatus::Refused {
                v.status = LinkStatus::Offline;
            }
            v.via = None;
        });
    }

    /// Ends `live`'s connection with `reason`.
    fn drop_live(live: &Arc<Live>, reason: &str) {
        live.dropped.send_replace(Some(reason.to_owned()));
        if let Opener::DialIn(d) = &live.opener {
            d.dropped.send_replace(Some(reason.to_owned()));
        }
        if matches!(live.opener, Opener::Dialled { .. }) {
            let client = live.client.clone();
            tokio::spawn(async move { client.close().await });
        }
    }

    /// A socket to `path` on `live`'s host carrying `session` (sealed for the host on the way).
    pub async fn open(
        &self,
        live: &Arc<Live>,
        path: &str,
        session: &AssertedSession,
    ) -> Result<End, RpcError> {
        match &live.opener {
            Opener::Dialled { url, token } => {
                let sealed = seal::seal(token, session);
                let bearer = format!("Bearer {token}");
                dial(
                    &ws_url(url, path),
                    &[
                        (LINK_HEADER, &self.parts.host_id),
                        (SESSION_HEADER, &sealed),
                        ("authorization", &bearer),
                    ],
                )
                .await
                .map_err(|_| self.offline(&live.id))
            }
            Opener::DialIn(d) => self.ask(d, path, session).await,
            Opener::ViaHub { url, control } => {
                if live.dropped.borrow().is_some() {
                    return Err(self.offline(&live.id));
                }
                #[derive(serde::Serialize)]
                struct Ask<'a> {
                    path: &'a str,
                    session: &'a AssertedSession,
                }
                #[derive(serde::Deserialize)]
                struct Ticket {
                    ticket: String,
                }
                let t: Ticket = control
                    .call("link.ticket", &Ask { path, session })
                    .await
                    .map_err(|_| self.offline(&live.id))?;
                dial(&ws_url(url, &format!("/api/relay/{}", t.ticket)), &[])
                    .await
                    .map_err(|_| self.offline(&live.id))
            }
        }
    }

    /// A socket to `path` on a host that dialled in: asked for on its attach stream, answered on
    /// `/api/link/stream/<id>`.
    async fn ask(
        &self,
        d: &DialIn,
        path: &str,
        session: &AssertedSession,
    ) -> Result<End, RpcError> {
        if d.dropped.borrow().is_some() {
            return Err(self.offline(&d.id));
        }
        let stream_id = random_hex(24);
        let (tx, rx) = oneshot::channel();
        self.state().handoffs.insert(stream_id.clone(), tx);
        let sent = d.requests.send(OpenStream {
            id: stream_id.clone(),
            path: path.to_owned(),
            session: session.clone(),
        });
        let arrived = match sent {
            Ok(()) => tokio::time::timeout(STREAM_TIMEOUT, rx)
                .await
                .ok()
                .and_then(Result::ok),
            Err(_) => None,
        };
        self.state().handoffs.remove(&stream_id);
        arrived.ok_or_else(|| self.offline(&d.id))
    }

    /// A socket to this host's own `path` carrying `session`, sealed under its own token, asked for by peer `via`:
    /// what a peer's ticket or request for a socket is answered with. Waits for the listener.
    pub async fn self_socket(
        &self,
        path: &str,
        session: &AssertedSession,
        via: &str,
    ) -> Result<End, RpcError> {
        let me = self.parts.host_id.clone();
        if !stream_path(path) {
            return Err(self.offline(&me));
        }
        let mut local = self.local.subscribe();
        let at = tokio::time::timeout(STREAM_TIMEOUT, local.wait_for(Option::is_some))
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|v| v.clone());
        let Some(at) = at else {
            return Err(self.offline(&me));
        };
        let sealed = seal::seal(&self.parts.token, session);
        dial(
            &ws_url(&at, path),
            &[(LINK_HEADER, via), (SESSION_HEADER, &sealed)],
        )
        .await
        .map_err(|_| self.offline(&me))
    }

    /// Answers a peer's request for a socket: `there` is the peer's end (its `/api/link/stream/<id>`), piped to this
    /// host's own `path` until either closes.
    pub async fn answer(
        &self,
        peer: &str,
        request: OpenStream,
        there: impl FnOnce(String) -> Boxed<Result<End, String>>,
    ) {
        let Ok(here) = self
            .self_socket(&request.path, &request.session, peer)
            .await
        else {
            return;
        };
        let Ok(end) = there(format!("/api/link/stream/{}", request.id)).await else {
            return;
        };
        let split = speaks_rpc(&request.path).then_some(SPLIT_AT);
        pipe::pipe(end, here, PipeOptions { split }).await;
    }

    /// Connects to `link` (one this host dials), replacing any connection it had.
    pub fn start(&self, link: LinkRow) {
        let id = link.id.clone();
        {
            let mut s = self.state();
            s.views.insert(id.clone(), LinkView::initial());
        }
        self.bump();
        let me = self.arc();
        let task = tokio::spawn(async move { me.dial_loop(link).await });
        if let Some(before) = self.state().loops.insert(id, task.abort_handle()) {
            before.abort();
        }
    }

    /// Ends `id`'s connection, whichever way it came, and forgets its state.
    pub fn stop(&self, id: &str) {
        let (lp, live) = {
            let mut s = self.state();
            (s.loops.remove(id), s.lives.get(id).cloned())
        };
        if let Some(lp) = lp {
            lp.abort();
        }
        if let Some(live) = live {
            Connections::drop_live(&live, "removed from the hub");
            // Its connection ends here: when it was last heard from is written, as when it ends by itself (the TS
            // server's dropped stream unregisters it).
            self.unregister(&live);
        }
        self.state().views.remove(id);
        self.bump();
    }

    /// Dials every link this host dials, and keeps a dial-in host that has become a profile's assistant host only
    /// the way it is linked (`profiles_changed`).
    pub fn start_all(&self) -> Task {
        for link in self.rows() {
            if link.dials() {
                self.start(link);
            }
        }
        let me = self.me.clone();
        let mut watch = self.parts.events.watch(None);
        Task(
            tokio::spawn(async move {
                while let Some(event) = watch.live.recv().await {
                    if event.kind() != "profiles_changed" {
                        continue;
                    }
                    let Some(me) = me.upgrade() else { return };
                    me.drop_misplaced();
                }
            })
            .abort_handle(),
        )
    }

    fn assistant_hosts(&self) -> Vec<String> {
        self.parts
            .db
            .read(repo::assistant_hosts)
            .unwrap_or_default()
    }

    /// A host that becomes a profile's assistant host is taken only the way it is linked: a dial-in standing in for one
    /// this host dials is dropped (the old `drop_misplaced`).
    fn drop_misplaced(&self) {
        let assistants = self.assistant_hosts();
        for live in self.connected() {
            if live.via != Via::DialIn || !assistants.contains(&live.id) {
                continue;
            }
            if let Some(row) = self.row(&live.id).filter(LinkRow::dials) {
                Connections::drop_live(
                    &live,
                    &format!(
                        "{} links assistant host {} itself, so a host that dials in under its id isn't taken for it",
                        self.parts.host_name, row.name
                    ),
                );
            }
        }
    }

    /// Dials `link` for as long as this host keeps it, backing off between failures.
    async fn dial_loop(self: Arc<Self>, link: LinkRow) {
        let mut backoff = Duration::from_secs(1);
        loop {
            self.set_view(&link.id, |v| {
                if v.status != LinkStatus::Refused {
                    v.status = LinkStatus::Connecting;
                }
            });
            let came_up = self.attempt(&link).await;
            backoff = if came_up {
                Duration::from_secs(1)
            } else {
                (backoff * 2).min(Duration::from_secs(30))
            };
            tokio::time::sleep(backoff).await;
        }
    }

    /// One connection to an SSH host: its forced command, a tunnel, then as a dialled host through it.
    async fn over_ssh(&self, link: &LinkRow) -> bool {
        let offline = |reason: String| {
            self.set_view(&link.id, |v| {
                v.status = LinkStatus::Offline;
                v.reason = Some(reason);
            });
            false
        };
        let Some(ssh) = &self.parts.ssh else {
            return offline("this host doesn't reach hosts over SSH".into());
        };
        let Some(target) = &link.ssh else {
            self.set_view(&link.id, |v| {
                v.status = LinkStatus::Refused;
                v.reason = Some("the link has no SSH target".into());
            });
            return false;
        };
        let details = match ssh.details(target, false).await {
            Ok(d) => d,
            Err(e) => return offline(unavailable_reason(e)),
        };
        if link.token.as_deref() != Some(details.token.as_str()) {
            let _ = self
                .parts
                .db
                .tx(|tx| repo::set_token(tx, &link.id, &details.token));
        }
        let mut tunnel = match ssh.tunnel(target, details.port).await {
            Ok(t) => t,
            Err(e) => return offline(unavailable_reason(e)),
        };
        let url = format!("http://127.0.0.1:{}", tunnel.port);
        tokio::select! {
            came_up = self.dialled(link, &url, &details.token) => came_up,
            _ = tunnel.process.exited() => false,
        }
    }

    async fn attempt(&self, link: &LinkRow) -> bool {
        if link.mode == LinkMode::Ssh {
            return self.over_ssh(link).await;
        }
        match (&link.url, &link.token) {
            (Some(url), Some(token)) => self.dialled(link, url, token).await,
            _ => {
                self.set_view(&link.id, |v| {
                    v.status = LinkStatus::Refused;
                    v.reason = Some("the link has no URL or token".into());
                });
                false
            }
        }
    }

    /// One connection to a host this one dials at `url` with `token`, until it ends: whether it came up.
    async fn dialled(&self, link: &LinkRow, url: &str, token: &str) -> bool {
        let sealed = seal::seal(token, &link_session(now_ms()));
        let end = dial(
            &ws_url(url, "/api/rpc"),
            &[
                (LINK_HEADER, &self.parts.host_id),
                (SESSION_HEADER, &sealed),
            ],
        )
        .await;
        let client = match end {
            Ok(end) => Arc::new(PeerClient::over(end, token)),
            Err(_) => {
                self.set_view(&link.id, |v| {
                    v.status = LinkStatus::Offline;
                    v.reason = Some("can't reach it".into());
                });
                return false;
            }
        };
        let mine = (self.parts.hello)();
        let theirs = tokio::time::timeout(
            HELLO_TIMEOUT,
            client.call::<_, LinkHello>("link.hello", &mine),
        )
        .await;
        let hello = match theirs {
            Ok(Ok(h)) => h,
            failed => {
                let (refused, reason) = match &failed {
                    Err(_) => (false, "it didn't answer in time".to_owned()),
                    Ok(Err(e)) if e.tag() == Some("LinkRefused") => (true, e.reason()),
                    Ok(Err(e)) if e.tag() == Some("Unauthorized") => (
                        true,
                        "it didn't accept this hub's token for it; link it again".to_owned(),
                    ),
                    Ok(_) => (false, "can't reach it".to_owned()),
                };
                self.set_view(&link.id, |v| {
                    v.status = if refused {
                        LinkStatus::Refused
                    } else {
                        LinkStatus::Offline
                    };
                    v.reason = Some(reason);
                });
                client.close().await;
                return false;
            }
        };
        if hello.host_id != link.id {
            let other = hello.host_id.clone();
            self.set_view(&link.id, |v| {
                v.status = LinkStatus::Refused;
                v.reason = Some(format!("it answers as another host ({other})"));
            });
            client.close().await;
            return false;
        }
        let live = Arc::new(Live {
            id: link.id.clone(),
            hello: hello.clone(),
            client: client.clone(),
            via: Via::Dialled,
            opener: Opener::Dialled {
                url: url.to_owned(),
                token: token.to_owned(),
            },
            dropped: watch::channel(None).0,
        });
        // A dialled connection replaces whatever is registered for its host (a dial-in standing in for it).
        let before = self.state().lives.insert(link.id.clone(), live.clone());
        if let Some(before) = before.filter(|b| !Arc::ptr_eq(b, &live)) {
            Connections::drop_live(
                &before,
                &format!("{} dials {} itself again", self.parts.host_name, link.name),
            );
        }
        let _ticker = self.connected_view(&link.id, &hello, Via::Dialled);
        tracing::info!(module = "hosts", "connected to host {}", link.name);
        // Both ways: the host may ask this one for sockets on this connection (it registers this host as `reverse`).
        let _attach_back = (link.mesh && meshes(&hello)).then(|| {
            let me = self.arc();
            let (client, mine, url, token, id, name) = (
                client.clone(),
                mine.clone(),
                url.to_owned(),
                token.to_owned(),
                link.id.clone(),
                link.name.clone(),
            );
            Task(
                tokio::spawn(
                    async move { me.attach_back(client, mine, url, token, id, name).await },
                )
                .abort_handle(),
            )
        });
        client.closed().await;
        self.unregister(&live);
        tracing::info!(module = "hosts", "lost host {}", link.name);
        true
    }

    /// Holds `link.attach` open on a dialled connection for as long as it lasts, attached again with back-off whenever it
    /// ends or is refused; each socket the host asks for is answered, until this connection ends (the host forgotten, its
    /// Mesh turned off): then they're cut too.
    async fn attach_back(
        self: Arc<Self>,
        client: Arc<PeerClient>,
        mine: LinkHello,
        url: String,
        token: String,
        id: String,
        name: String,
    ) {
        let mut backoff = Duration::from_secs(1);
        let mut answers: Vec<Task> = Vec::new();
        loop {
            let started = tokio::time::Instant::now();
            match client.stream("link.attach", &mine).await {
                Ok(mut requests) => {
                    while let Some(Ok(value)) = requests.next().await {
                        let Ok(request) = serde_json::from_value::<OpenStream>(value) else {
                            continue;
                        };
                        let me = self.clone();
                        let (url, token, id) = (url.clone(), token.clone(), id.clone());
                        let answer = tokio::spawn(async move {
                            me.answer(&id, request, move |path| {
                                Box::pin(async move {
                                    let bearer = format!("Bearer {token}");
                                    dial(&ws_url(&url, &path), &[("authorization", &bearer)]).await
                                })
                            })
                            .await
                        });
                        answers.retain(|t| !t.0.is_finished());
                        answers.push(Task(answer.abort_handle()));
                    }
                }
                Err(e) => tracing::debug!(
                    module = "hosts",
                    "host {name} doesn't reach this host back: {e}"
                ),
            }
            backoff = if started.elapsed() >= LASTED {
                Duration::from_secs(1)
            } else {
                (backoff * 2).min(Duration::from_secs(30))
            };
            tokio::time::sleep(backoff).await;
        }
    }

    /// Why a dial-in under `hello`'s id is refused, if it is. One on a dialled connection of that host's own (a session
    /// it sealed with this host's token, naming itself) attaches back (`reverse`).
    fn refusal(&self, hello: &LinkHello, session: &Session) -> Option<String> {
        let reverse = session.kind == SessionKind::Link
            && session.via_link.as_deref() == Some(hello.host_id.as_str());
        if session.kind != SessionKind::Link || (session.via_link.is_some() && !reverse) {
            return Some("a host dials in with the hub token".into());
        }
        if hello.host_id == self.parts.host_id {
            return Some("a host can't link to itself".into());
        }
        let id = hello.host_id.as_str();
        let existing = self.state().lives.get(id).map(|l| l.via);
        if let Some(via) = existing
            && !(reverse && matches!(via, Via::Reverse | Via::DialIn))
        {
            return Some(format!("host {id} is already connected to this hub"));
        }
        let row = self.row(id);
        if !reverse && let Some(row) = row.as_ref().filter(|r| r.mode == LinkMode::Reverse) {
            return Some(format!(
                "{} links {} itself, so a host that dials in under its id ({id}) with the hub token isn't taken for it",
                row.name, self.parts.host_name
            ));
        }
        if !reverse
            && let Some(row) = row.as_ref().filter(|r| r.dials())
            && self.assistant_hosts().iter().any(|a| a == id)
        {
            return Some(format!(
                "{} links assistant host {} itself, so a host that dials in under its id ({id}) isn't taken for it",
                self.parts.host_name, row.name
            ));
        }
        None
    }

    /// A host dialling in (or attaching back), saying `hello`, with `session`: the requests for sockets this host makes of
    /// it, until either end goes. `over` is the RPC connection it came on. Refused as the trust rules say
    /// (`LinkRefused`).
    pub fn attach(
        &self,
        hello: LinkHello,
        session: &Session,
        over: Option<u64>,
    ) -> Result<Attached, RpcError> {
        let refused = |reason: String| RpcError::LinkRefused { reason };
        if let Some(reason) = self.refusal(&hello, session) {
            return Err(refused(reason));
        }
        let id = hello.host_id.clone();
        let via = if session.via_link.is_none() {
            Via::DialIn
        } else {
            Via::Reverse
        };
        let now = now_timestamp();
        let _ = self.parts.db.tx(|tx| {
            repo::upsert(
                tx,
                &NewLink {
                    id: &id,
                    name: &hello.name,
                    mode: if via == Via::Reverse {
                        LinkMode::Reverse
                    } else {
                        LinkMode::Inbound
                    },
                    url: None,
                    token: None,
                    ssh: None,
                    now: &now,
                },
            )
        });
        let (requests_tx, requests) = mpsc::unbounded_channel();
        let (dropped_tx, dropped) = watch::channel(None);
        let dial_in = Arc::new(DialIn {
            id: id.clone(),
            requests: requests_tx,
            dropped: dropped_tx,
        });
        let connector: Connector = {
            let me = self.me.clone();
            let d = dial_in.clone();
            Arc::new(move || {
                let me = me.clone();
                let d = d.clone();
                Box::pin(async move {
                    let me = me.upgrade().ok_or("gone")?;
                    me.ask(&d, "/api/rpc", &link_session(now_ms()))
                        .await
                        .map_err(|e| format!("{e:?}"))
                })
            })
        };
        let live = Arc::new(Live {
            id: id.clone(),
            hello: hello.clone(),
            client: Arc::new(PeerClient::reopening(connector, "")),
            via,
            opener: Opener::DialIn(dial_in),
            dropped: watch::channel(None).0,
        });
        let replaces =
            |other: Via| via == Via::Reverse && matches!(other, Via::Reverse | Via::DialIn);
        let old = {
            let mut s = self.state();
            match s.lives.get(&id) {
                Some(other) if !replaces(other.via) => None,
                other => {
                    let old = other.cloned();
                    s.lives.insert(id.clone(), live.clone());
                    Some(old)
                }
            }
        };
        let Some(old) = old else {
            return Err(refused(format!(
                "host {id} is already connected to this hub"
            )));
        };
        if let Some(old) = old {
            Connections::drop_live(&old, &format!("{} attached back again", hello.name));
        }
        if let Some(over) = over {
            self.state().attached_on.insert(over, live.clone());
        }
        self.touch();
        let ticker = self.connected_view(&id, &hello, via);
        if via == Via::Reverse {
            tracing::info!(
                module = "hosts",
                "host {} lets this host reach it back",
                hello.name
            );
        } else {
            tracing::info!(module = "hosts", "host {} connected in", hello.name);
        }
        Ok(Attached {
            requests,
            dropped,
            registration: Registration {
                conns: self.arc(),
                live,
                over,
                _ticker: ticker,
            },
        })
    }

    /// The hub at `url` this host dialled in to (`--hub`), which said `hello` and takes `link.ticket`s on `control`:
    /// registered as a `hub` link while the returned guard lasts, if it lets this host reach it back.
    pub async fn via_hub(
        &self,
        url: &str,
        hello: &LinkHello,
        control: Arc<PeerClient>,
    ) -> Option<Registration> {
        let id = hello.host_id.clone();
        if id == self.parts.host_id || !meshes(hello) {
            return None;
        }
        // A host this one links itself (by URL or over SSH) is reached that way.
        if self.row(&id).is_some_and(|r| r.dials()) {
            return None;
        }
        // Whether it lets this host reach it: a ticket it gives (unused, it lapses). The hub registers this host as it
        // attaches, which may not have happened yet, so it is asked again for a few seconds.
        #[derive(serde::Serialize)]
        struct Ask {
            path: &'static str,
            session: AssertedSession,
        }
        let mut lets = false;
        for _ in 0..21 {
            let asked: Result<serde_json::Value, CallError> = control
                .call(
                    "link.ticket",
                    &Ask {
                        path: "/api/rpc",
                        session: link_session(now_ms()),
                    },
                )
                .await;
            if asked.is_ok() {
                lets = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if !lets {
            tracing::info!(
                module = "hosts",
                "hub {} doesn't let this host reach it back",
                hello.name
            );
            return None;
        }
        let (dropped, _) = watch::channel(None);
        let live_cell: Arc<Mutex<Option<Weak<Live>>>> = Arc::default();
        let connector: Connector = {
            let me = self.me.clone();
            let cell = live_cell.clone();
            Arc::new(move || {
                let me = me.clone();
                let cell = cell.clone();
                Box::pin(async move {
                    let me = me.upgrade().ok_or("gone")?;
                    let live = cell
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .and_then(Weak::upgrade)
                        .ok_or("gone")?;
                    me.open(&live, "/api/rpc", &link_session(now_ms()))
                        .await
                        .map_err(|e| format!("{e:?}"))
                })
            })
        };
        let now = now_timestamp();
        let _ = self.parts.db.tx(|tx| {
            repo::upsert(
                tx,
                &NewLink {
                    id: &id,
                    name: &hello.name,
                    mode: LinkMode::Hub,
                    url: Some(url),
                    token: None,
                    ssh: None,
                    now: &now,
                },
            )
        });
        let live = Arc::new(Live {
            id: id.clone(),
            hello: hello.clone(),
            client: Arc::new(PeerClient::reopening(connector, "")),
            via: Via::Hub,
            opener: Opener::ViaHub {
                url: url.to_owned(),
                control,
            },
            dropped,
        });
        *live_cell.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(&live));
        {
            let mut s = self.state();
            if s.lives.contains_key(&id) {
                return None;
            }
            s.lives.insert(id.clone(), live.clone());
        }
        self.touch();
        let ticker = self.connected_view(&id, hello, Via::Hub);
        tracing::info!(
            module = "hosts",
            "hub {} lets this host reach it back",
            hello.name
        );
        Some(Registration {
            conns: self.arc(),
            live,
            over: None,
            _ticker: ticker,
        })
    }
}

impl Live {
    /// Whether it was dropped, and why.
    pub fn dropped(&self) -> Option<String> {
        self.dropped.borrow().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_host_may_be_asked_to_open() {
        assert!(stream_path("/api/rpc"));
        assert!(stream_path("/api/terminal/abc_-1"));
        assert!(stream_path("/api/browser/x"));
        assert!(stream_path(&format!("/api/relay/{}", "a".repeat(64))));
        assert!(!stream_path(&format!("/api/relay/{}", "A".repeat(64))));
        assert!(!stream_path("/api/lsp/x"));
        assert!(!stream_path("/api/rpc/"));
        assert!(!stream_path("/api/terminal/"));
        assert!(!stream_path("/api/hooks/a/b"));
    }

    #[test]
    fn a_dial_in_is_shared_with_only_once_its_switch_is_on() {
        let row = |mode, mesh| LinkRow {
            id: "h".into(),
            name: "h".into(),
            mode,
            url: None,
            token: None,
            ssh: None,
            uplink: false,
            mesh,
            last_seen: None,
            created_at: String::new(),
        };
        assert!(shared_with(Via::Dialled, None));
        assert!(shared_with(Via::Reverse, None));
        assert!(!shared_with(
            Via::DialIn,
            Some(&row(LinkMode::Inbound, false))
        ));
        assert!(shared_with(
            Via::DialIn,
            Some(&row(LinkMode::Inbound, true))
        ));
        assert!(!shared_with(Via::DialIn, None));
    }
}
