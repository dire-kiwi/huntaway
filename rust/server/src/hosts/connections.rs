//! The connections to the hosts linked to this one: those it dials, those that dial in or let it back, and the hubs it
//! dialled in to that let it reach them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State as Given};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use super::peer::{self, PING, Peer};
use super::repo::{self, Link};
use super::seal::{LINK_HEADER, SESSION_HEADER, link_session, seal};
use super::{Backoff, Task, has, link_refused, ssh};
use crate::app::App;
use crate::contract::types::{AssertedSession, BrowserOpenAnswer, HostMode, LinkHello, LinkStatus, LinkTicketPayload, OpenStream, PROTOCOL};
use crate::error::{Error, Res};
use crate::platform::lock::held;
use crate::platform::row::Rows;
use crate::platform::text::{random_hex, same_secret};
use crate::platform::time;
use crate::platform::ws::{self, End};
use crate::rpc::session::Kind;
use crate::rpc::{Answer, Headers, MAX_MESSAGE, Session, stream};
use crate::{debug, info};

/// Longer than this, text is passed on in parts: the RPC reads lines, whatever messages they come in.
const SPLIT_AT: usize = 4 * 1024 * 1024;
const STREAM_LIMIT: Duration = Duration::from_secs(30);
const HELLO_LIMIT: Duration = Duration::from_secs(10);
/// A connection is made anew before the session it was opened with is over.
const RENEW: Duration = Duration::from_secs(6 * 24 * 3600);

/// Which way a host is connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    Dialled,
    /// It dialled in with the hub token.
    DialIn,
    /// It links this host, and lets it back.
    Reverse,
    /// It is a hub this host dialled in to.
    Hub,
}

/// How a link is, for the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub status: LinkStatus,
    pub reason: Option<String>,
    pub hello: Option<LinkHello>,
    pub last_message_at: Option<String>,
    pub via: Option<Via>,
}

enum Way {
    Dialled {
        peer: Peer,
        url: String,
        token: String,
    },
    /// Each socket is asked for over the connection it attached on.
    Back(mpsc::UnboundedSender<OpenStream>),
    Hub {
        control: Peer,
        url: String,
    },
}

/// A host that is connected now.
pub struct Live {
    pub id: String,
    pub hello: LinkHello,
    pub via: Via,
    way: Way,
    /// The connection to call one with that this host didn't dial, opened when it is needed.
    called: tokio::sync::Mutex<Option<(Peer, Instant)>>,
    /// Why it was let go, once it was.
    dropped: watch::Sender<Option<String>>,
}

#[derive(Default)]
pub struct State {
    views: Mutex<HashMap<String, View>>,
    lives: Mutex<HashMap<String, Arc<Live>>>,
    /// The sockets asked for that haven't come yet, by what they were asked for with.
    waiting: Mutex<HashMap<String, oneshot::Sender<End>>>,
    /// Who attached over which connection to this host.
    attached: Mutex<HashMap<u64, Arc<Live>>>,
    dialling: Mutex<HashMap<String, JoinHandle<()>>>,
    changes: watch::Sender<u64>,
}

pub fn offline(app: &App, id: &str) -> Error {
    let name = app.read(|t| repo::get(t, id)).ok().flatten().map(|l| l.name);
    Error::HostOffline { host_id: id.into(), host_name: name.unwrap_or_else(|| id.into()) }
}
pub fn ws_url(url: &str, path: &str) -> String {
    let url = url.trim_end_matches('/');
    format!("{}{path}", url.strip_prefix("http").map_or_else(|| url.to_owned(), |rest| format!("ws{rest}")))
}
pub fn speaks_rpc(path: &str) -> bool {
    path == "/api/rpc"
}
fn is_ticket(s: &str) -> bool {
    (1..=200).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
/// What may be asked for on a host by a client of another: its RPC, and these of its sockets.
pub fn is_path(path: &str, sockets: &[&str]) -> bool {
    speaks_rpc(path) || path.strip_prefix("/api/").and_then(|p| p.split_once('/')).is_some_and(|(of, ticket)| sockets.contains(&of) && is_ticket(ticket))
}
/// What one host asks another for: also a relay to a third.
pub fn is_stream(path: &str) -> bool {
    let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    is_path(path, &["terminal", "browser"]) || path.strip_prefix("/api/relay/").is_some_and(hex)
}
/// Whether what is behind this host is shown to that one, and the other way round: not for one that dialled in, unless
/// the user said so.
pub fn shared_with(live: &Live, link: Option<&Link>) -> bool {
    live.via != Via::DialIn || link.is_some_and(|l| l.mode == HostMode::Inbound && l.mesh)
}

/// Opens one of this server's own sockets, for a client that came through another host.
pub async fn own(app: &App, path: &str, session: &AssertedSession, via: &str) -> Res<End> {
    let no = || offline(app, &app.identity.host_id);
    if !is_stream(path) || app.port() == 0 {
        return Err(no());
    }
    let host = match app.config.host.trim_matches(['[', ']']) {
        "0.0.0.0" => "127.0.0.1".into(),
        "::" => "[::1]".into(),
        host if host.contains(':') => format!("[{host}]"),
        host => host.to_owned(),
    };
    let headers = [(LINK_HEADER, via.to_owned()), (SESSION_HEADER, seal(&app.identity.token, session))];
    let dialled = ws::dial(&format!("ws://{host}:{}{path}", app.port()), &[], &headers, STREAM_LIMIT).await;
    dialled.map(|(socket, _)| socket.into()).map_err(|_| no())
}

/// Gives another host the socket it asked for: this server's own, over one dialled to it.
async fn answer(app: App, url: String, token: String, via: String, asked: OpenStream) {
    let answering = async {
        let here = own(&app, &asked.path, &asked.session, &via).await?;
        let headers = [("authorization", format!("Bearer {token}"))];
        let dialled = ws::dial(&ws_url(&url, &format!("/api/link/stream/{}", asked.id)), &[], &headers, STREAM_LIMIT).await;
        let (there, _) = dialled.map_err(|_| peer::lost())?;
        ws::pipe(there.into(), here, speaks_rpc(&asked.path).then_some(SPLIT_AT)).await;
        Ok::<_, Error>(())
    };
    if let Err(e) = answering.await {
        debug!("links", "{} asked for {}: {e}", via, asked.path);
    }
}
/// Lets a host reach this one back, over the connection to it, for as long as it takes that.
pub async fn let_back(app: &App, peer: &Peer, url: &str, token: &str, host: &str) -> Res<()> {
    let mut asked = peer.stream("link.attach", super::hello(app)?)?;
    let mut answers = JoinSet::new();
    while let Some(one) = asked.next::<OpenStream>().await? {
        while answers.try_join_next().is_some() {}
        answers.spawn(answer(app.clone(), url.to_owned(), token.to_owned(), host.to_owned(), one));
    }
    Ok(())
}

impl Live {
    fn new(id: &str, hello: LinkHello, via: Via, way: Way) -> Arc<Self> {
        Arc::new(Self { id: id.into(), hello, via, way, called: tokio::sync::Mutex::default(), dropped: watch::Sender::new(None) })
    }
    /// Lets it go, saying why to who holds it.
    pub fn end(&self, why: &str) {
        self.dropped.send_replace(Some(why.into()));
        if let Way::Dialled { peer, .. } = &self.way {
            peer.close();
        }
        if let Some((peer, _)) = self.called.try_lock().ok().and_then(|mut called| called.take()) {
            peer.close();
        }
    }
    async fn is_dropped(&self) -> String {
        let mut dropped = self.dropped.subscribe();
        let why = dropped.wait_for(Option::is_some).await;
        why.ok().and_then(|w| w.clone()).unwrap_or_default()
    }

    /// Opens a socket there, for a session.
    pub async fn open(&self, app: &App, path: &str, session: &AssertedSession) -> Res<End> {
        let no = || offline(app, &self.id);
        if self.dropped.borrow().is_some() {
            return Err(no());
        }
        match &self.way {
            Way::Dialled { url, token, .. } => {
                let headers =
                    [(LINK_HEADER, app.identity.host_id.clone()), (SESSION_HEADER, seal(token, session)), ("authorization", format!("Bearer {token}"))];
                ws::dial(&ws_url(url, path), &[], &headers, STREAM_LIMIT).await.map(|(socket, _)| socket.into()).map_err(|_| no())
            }
            Way::Back(requests) => {
                let id = random_hex(24);
                let (sender, receiver) = oneshot::channel();
                held(&app.hosts.connections.waiting).insert(id.clone(), sender);
                let sent = requests.send(OpenStream { id: id.clone(), path: path.into(), session: session.clone() }).is_ok();
                let came = if sent { tokio::time::timeout(STREAM_LIMIT, receiver).await.ok().and_then(Result::ok) } else { None };
                held(&app.hosts.connections.waiting).remove(&id);
                came.ok_or_else(no)
            }
            Way::Hub { control, url } => {
                let asked = LinkTicketPayload { path: path.into(), session: session.clone() };
                let given: BrowserOpenAnswer = control.call("link.ticket", asked).await.map_err(|_| no())?;
                let dialled = ws::dial(&ws_url(url, &format!("/api/relay/{}", given.ticket)), &[], &[], STREAM_LIMIT).await;
                dialled.map(|(socket, _)| socket.into()).map_err(|_| no())
            }
        }
    }

    /// What to call it with.
    pub async fn peer(&self, app: &App) -> Res<Peer> {
        if let Way::Dialled { peer, .. } = &self.way {
            return Ok(peer.clone());
        }
        let mut called = self.called.lock().await;
        if let Some((there, _)) = called.as_ref().filter(|(peer, since)| !peer.is_gone() && since.elapsed() < RENEW) {
            return Ok(there.clone());
        }
        let peer = Peer::over(self.open(app, "/api/rpc", &link_session()).await?, None);
        if self.dropped.borrow().is_some() {
            return Err(offline(app, &self.id));
        }
        *called = Some((peer.clone(), Instant::now()));
        Ok(peer)
    }
    pub async fn call<T: serde::de::DeserializeOwned>(&self, app: &App, name: &str, payload: impl serde::Serialize) -> Res<T> {
        self.peer(app).await?.call(name, payload).await
    }
}

/// Told whenever a link, or what is known through one, changes.
pub fn changes(app: &App) -> watch::Receiver<u64> {
    app.hosts.connections.changes.subscribe()
}
pub fn touch(app: &App) {
    app.hosts.connections.changes.send_modify(|n| *n += 1);
}
pub fn views(app: &App) -> HashMap<String, View> {
    held(&app.hosts.connections.views).clone()
}
pub fn live(app: &App, id: &str) -> Res<Arc<Live>> {
    let there = held(&app.hosts.connections.lives).get(id).cloned();
    there.ok_or_else(|| offline(app, id))
}
/// The hosts connected now, by their id.
pub fn connected(app: &App) -> Vec<Arc<Live>> {
    let mut all: Vec<_> = held(&app.hosts.connections.lives).values().cloned().collect();
    all.sort_by(|a, b| a.id.cmp(&b.id));
    all
}
pub fn is_live(app: &App, live: &Arc<Live>) -> bool {
    held(&app.hosts.connections.lives).get(&live.id).is_some_and(|l| Arc::ptr_eq(l, live))
}
/// The host that attached over this connection to this one.
pub fn attached_over(app: &App, connection: u64) -> Option<Arc<Live>> {
    let there = held(&app.hosts.connections.attached).get(&connection).cloned();
    there.filter(|l| is_live(app, l))
}

fn see(app: &App, id: &str, change: impl FnOnce(&mut View)) {
    change(held(&app.hosts.connections.views).entry(id.into()).or_default());
    touch(app);
}
fn seen_as(app: &App, id: &str, status: LinkStatus, reason: impl Into<String>) {
    let reason = Some(reason.into());
    see(app, id, |v| (v.status, v.reason) = (status, reason));
}

/// A host that is connected for as long as this is held.
struct Registered {
    app: App,
    live: Arc<Live>,
}
impl Drop for Registered {
    fn drop(&mut self) {
        let (app, id) = (&self.app, &self.live.id);
        if self.live.dropped.borrow().is_none() {
            self.live.end("gone");
        }
        let was = {
            let mut lives = held(&app.hosts.connections.lives);
            let was = lives.get(id).is_some_and(|l| Arc::ptr_eq(l, &self.live));
            if was {
                lives.remove(id);
            }
            was
        };
        if !was {
            return;
        }
        let heard = held(&app.hosts.connections.views).get(id).and_then(|v| v.last_message_at.clone());
        if let Some(at) = heard
            && let Err(e) = app.tx(|t| t.run("UPDATE links SET last_seen = ? WHERE id = ?", [&at, id]))
        {
            crate::warn!("links", "keeping when {id} was last heard of: {e}");
        }
        see(app, id, |v| {
            if v.status != LinkStatus::Refused {
                v.status = LinkStatus::Offline;
            }
            v.via = None;
        });
    }
}
/// Takes a host as connected; the one there was goes when it may be replaced.
fn register(app: &App, live: &Arc<Live>, why: &str, replaces: impl FnOnce(&Live) -> bool) -> Option<Registered> {
    let old = {
        let mut lives = held(&app.hosts.connections.lives);
        if lives.get(&live.id).is_some_and(|there| !replaces(there)) {
            return None;
        }
        lives.insert(live.id.clone(), live.clone())
    };
    if let Some(old) = old {
        old.end(why);
    }
    let speaks = live.hello.protocol == PROTOCOL;
    let view = View {
        status: if speaks { LinkStatus::Connected } else { LinkStatus::NeedsUpdate },
        reason: (!speaks).then(|| format!("it speaks protocol {}, this hub {PROTOCOL}", live.hello.protocol)),
        hello: Some(live.hello.clone()),
        last_message_at: Some(time::now()),
        via: Some(live.via),
    };
    see(app, &live.id, |v| *v = view);
    Some(Registered { app: app.clone(), live: live.clone() })
}
/// Notes that a host is still there, for as long as it is.
async fn hearing(app: &App, id: &str) {
    loop {
        tokio::time::sleep(PING).await;
        see(app, id, |v| v.last_message_at = Some(time::now()));
    }
}

// Those this host dials.

/// Dials a host and keeps at it until the connection is lost: whether there was one.
async fn dialled(app: &App, link: &Link, url: &str, token: &str) -> Res<bool> {
    let id = &link.id;
    let headers = [(LINK_HEADER, app.identity.host_id.clone()), (SESSION_HEADER, seal(token, &link_session()))];
    let greeting = async {
        let (socket, _) = ws::dial(&ws_url(url, "/api/rpc"), &[], &headers, STREAM_LIMIT).await.map_err(|_| peer::lost())?;
        let peer = Peer::over(socket.into(), Some(token));
        let hello = tokio::time::timeout(HELLO_LIMIT, peer.call::<LinkHello>("link.hello", super::hello(app)?)).await;
        Ok::<_, Error>((peer, hello.ok().transpose()?))
    };
    let (peer, hello) = match greeting.await {
        Ok((peer, Some(hello))) => (peer, hello),
        Ok((_, None)) => {
            seen_as(app, id, LinkStatus::Offline, "it didn't answer in time");
            return Ok(false);
        }
        Err(e) => {
            match peer::tag(&e).as_str() {
                "LinkRefused" => seen_as(app, id, LinkStatus::Refused, e.text()),
                "Unauthorized" => seen_as(app, id, LinkStatus::Refused, "it didn't accept this hub's token for it; link it again"),
                _ => seen_as(app, id, LinkStatus::Offline, "can't reach it"),
            }
            return Ok(false);
        }
    };
    if hello.host_id != *id {
        seen_as(app, id, LinkStatus::Refused, format!("it answers as another host ({})", hello.host_id));
        return Ok(false);
    }
    let backs = link.mesh && has(&hello, "mesh");
    let live = Live::new(id, hello, Via::Dialled, Way::Dialled { peer: peer.clone(), url: url.into(), token: token.into() });
    let _here = register(app, &live, &format!("{} dials {} itself again", app.identity.host_name, link.name), |_| true);
    info!("links", "connected to host {}", link.name);
    let reaching_back = async {
        if !backs {
            return std::future::pending().await;
        }
        let mut backoff = Backoff::new();
        loop {
            let began = Instant::now();
            if let Err(e) = let_back(app, &peer, url, token, id).await {
                debug!("links", "host {} doesn't reach this host back: {e}", link.name);
            }
            backoff.after(began.elapsed() >= Duration::from_secs(60)).await;
        }
    };
    tokio::select! {
        () = peer.gone() => {}
        _ = live.is_dropped() => {}
        () = tokio::time::sleep(RENEW) => {}
        () = hearing(app, id) => {}
        () = reaching_back => {}
    }
    info!("links", "lost host {}", link.name);
    Ok(true)
}

async fn attempt(app: &App, link: &Link) -> Res<bool> {
    let refused = |why: &str| {
        seen_as(app, &link.id, LinkStatus::Refused, why);
        Ok(false)
    };
    if link.mode != HostMode::Ssh {
        let (Some(url), Some(token)) = (&link.url, &link.token) else { return refused("the link has no URL or token") };
        return dialled(app, link, url, token).await;
    }
    let Some(target) = &link.ssh else { return refused("the link has no SSH target") };
    let reached = async {
        let details = ssh::details(app, target, false).await?;
        if Some(&details.token) != link.token.as_ref() {
            app.tx(|t| t.run("UPDATE links SET token = ? WHERE id = ?", [&details.token, &link.id]))?;
        }
        Ok::<_, Error>((ssh::tunnel(app, target, details.port).await?, details.token))
    };
    let (mut tunnel, token) = match reached.await {
        Ok(reached) => reached,
        Err(e @ Error::Unavailable { .. }) => {
            seen_as(app, &link.id, LinkStatus::Offline, e.text());
            return Ok(false);
        }
        Err(e) => return Err(e),
    };
    let url = format!("http://127.0.0.1:{}", tunnel.port);
    tokio::select! {
        done = dialled(app, link, &url, &token) => done,
        _ = tunnel.exited() => Ok(false),
    }
}

/// Dials a host, and again whenever it is lost.
pub fn start(app: &App, link: Link) {
    see(app, &link.id, |v| *v = View::default());
    let mut dialling = held(&app.hosts.connections.dialling);
    let old = dialling.remove(&link.id);
    if let Some(old) = &old {
        old.abort();
    }
    let (app, id) = (app.clone(), link.id.clone());
    let work = tokio::spawn(async move {
        if let Some(old) = old {
            let _ = old.await;
        }
        let mut backoff = Backoff::new();
        loop {
            see(&app, &link.id, |v| {
                if v.status != LinkStatus::Refused {
                    v.status = LinkStatus::Connecting;
                }
            });
            let went_well = attempt(&app, &link).await.unwrap_or_else(|e| {
                debug!("links", "link {}: {e}", link.name);
                false
            });
            backoff.after(went_well).await;
        }
    });
    dialling.insert(id, work);
}
/// Lets a host go, and stops dialling it.
pub fn stop(app: &App, id: &str) {
    let state = &app.hosts.connections;
    if let Some(work) = held(&state.dialling).remove(id) {
        work.abort();
    }
    let live = held(&state.lives).remove(id);
    if let Some(live) = live {
        live.end("removed from the hub");
    }
    held(&state.views).remove(id);
    touch(app);
}

/// Dials the hosts there are, and lets go of one that dialled in once it is another's to be.
pub async fn dialling(app: App) -> Res<()> {
    for link in app.read(|t| repo::list(t))? {
        if link.dials() {
            start(&app, link);
        }
    }
    let mut events = app.events.watch(None).live;
    while let Some(event) = events.recv().await {
        if event["type"] != "profiles_changed" {
            continue;
        }
        let assistants = app.read(|t| repo::assistant_hosts(t))?;
        for live in connected(&app).iter().filter(|l| l.via == Via::DialIn && assistants.contains(&l.id)) {
            if let Some(link) = app.read(|t| repo::get(t, &live.id))?.filter(Link::dials) {
                live.end(&taken(&app, &link, ""));
            }
        }
    }
    Ok(())
}
fn taken(app: &App, link: &Link, id: &str) -> String {
    format!("{} links assistant host {} itself, so a host that dials in under its id{id} isn't taken for it", app.identity.host_name, link.name)
}

// Those that dial in, or let this host back.

fn refusal(app: &App, hello: &LinkHello, session: &Session) -> Res<Option<String>> {
    let (id, here) = (&hello.host_id, &app.identity.host_name);
    let reverse = session.kind == Kind::Link && session.via_link.as_ref() == Some(id);
    if session.kind != Kind::Link || (session.via_link.is_some() && !reverse) {
        return Ok(Some("a host dials in with the hub token".into()));
    }
    if *id == app.identity.host_id {
        return Ok(Some("a host can't link to itself".into()));
    }
    if live(app, id).is_ok_and(|l| !(reverse && may_replace(&l))) {
        return Ok(Some(format!("host {id} is already connected to this hub")));
    }
    let Some(link) = app.read(|t| repo::get(t, id))?.filter(|_| !reverse) else { return Ok(None) };
    let under = format!(" ({id})");
    if link.mode == HostMode::Reverse {
        return Ok(Some(format!("{} links {here} itself, so a host that dials in under its id{under} with the hub token isn't taken for it", link.name)));
    }
    let assistant = link.dials() && app.read(|t| repo::assistant_hosts(t))?.contains(id);
    Ok(assistant.then(|| taken(app, &link, &under)))
}
/// Whether a host that lets this one back may take the place of a connection.
fn may_replace(live: &Live) -> bool {
    matches!(live.via, Via::Reverse | Via::DialIn)
}

/// `link.attach`: a host that lets this one reach it. It is told which sockets to open to here.
pub fn attach(app: &App, hello: LinkHello, session: &Session, connection: u64) -> Res<Answer> {
    if let Some(why) = refusal(app, &hello, session)? {
        return Err(link_refused(why));
    }
    let (id, name) = (hello.host_id.clone(), hello.name.clone());
    let via = if session.via_link.is_none() { Via::DialIn } else { Via::Reverse };
    let mode = if via == Via::Reverse { HostMode::Reverse } else { HostMode::Inbound };
    app.tx(|t| repo::upsert(t, &Link { id: id.clone(), name: name.clone(), mode, ..Link::default() }))?;
    let (requests, mut asked) = mpsc::unbounded_channel();
    let live = Live::new(&id, hello, via, Way::Back(requests));
    let here = register(app, &live, &format!("{name} attached back again"), |old| via == Via::Reverse && may_replace(old))
        .ok_or_else(|| link_refused(format!("host {id} is already connected to this hub")))?;
    let attached = Attached { app: app.clone(), connection };
    held(&app.hosts.connections.attached).insert(connection, live.clone());
    if via == Via::Reverse {
        info!("links", "host {name} lets this host reach it back");
    } else {
        info!("links", "host {name} connected in");
    }
    let app = app.clone();
    Ok(stream(move |sender| async move {
        let _held = (here, attached);
        let passing_on = async {
            while let Some(one) = asked.recv().await {
                if sender.send(Ok(json!(one))).await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = passing_on => {}
            () = hearing(&app, &live.id) => {}
            why = live.is_dropped() => {
                let _ = sender.send(Err(link_refused(why))).await;
            }
        }
    }))
}
struct Attached {
    app: App,
    connection: u64,
}
impl Drop for Attached {
    fn drop(&mut self) {
        held(&self.app.hosts.connections.attached).remove(&self.connection);
    }
}

/// `GET /api/link/stream/{id}`: a socket that was asked for.
pub async fn arrives(Given(app): Given<App>, Path(id): Path<String>, headers: HeaderMap, upgrade: crate::http::Upgrade) -> Response {
    let headers = Headers::of_http(&headers);
    let known = headers.bearer().is_some_and(|t| same_secret(t, &app.identity.hub_token) || same_secret(t, &app.identity.token));
    if !known {
        return crate::http::json(StatusCode::UNAUTHORIZED, &json!({"error": "unauthorized"}));
    }
    let upgrade = match upgrade {
        Ok(upgrade) => upgrade,
        Err(no) => return no.into_response(),
    };
    let waiting = held(&app.hosts.connections.waiting).remove(&id);
    let Some(waiting) = waiting else { return crate::http::json(StatusCode::NOT_FOUND, &json!({"error": "no such request for a socket"})) };
    let upgraded = upgrade.max_message_size(MAX_MESSAGE).max_frame_size(MAX_MESSAGE).on_upgrade(async move |socket| {
        let _ = waiting.send(socket.into());
    });
    upgraded.into_response()
}

// A hub this host dialled in to.

/// Reaches a hub back, when it lets this host, for as long as the connection to it lasts.
pub async fn via_hub(app: &App, url: &str, hello: &LinkHello, control: &Peer) -> Res<()> {
    let id = &hello.host_id;
    if *id == app.identity.host_id || !has(hello, "mesh") || app.read(|t| repo::get(t, id))?.is_some_and(|l| l.dials()) {
        return Ok(());
    }
    let mut tries = 0;
    // It may not have taken this host as attached yet.
    while control.call::<BrowserOpenAnswer>("link.ticket", LinkTicketPayload { path: "/api/rpc".into(), session: link_session() }).await.is_err() {
        tries += 1;
        if tries > 20 {
            info!("links", "hub {} doesn't let this host reach it back", hello.name);
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    app.tx(|t| repo::upsert(t, &Link { id: id.clone(), name: hello.name.clone(), mode: HostMode::Hub, url: Some(url.into()), ..Link::default() }))?;
    let live = Live::new(id, hello.clone(), Via::Hub, Way::Hub { control: control.clone(), url: url.into() });
    let Some(_here) = register(app, &live, "", |_| false) else { return Ok(()) };
    info!("links", "hub {} lets this host reach it back", hello.name);
    hearing(app, id).await;
    Ok(())
}

/// Runs something for each of the hosts picked, for as long as it is connected and picked.
pub async fn each<F: Future<Output = ()> + Send + 'static>(
    app: &App,
    pick: impl Fn(&App) -> Res<Vec<Arc<Live>>>,
    run: impl Fn(App, Arc<Live>) -> F,
    gone: impl Fn(&App, &str),
) -> Res<()> {
    let mut changes = changes(app);
    let mut on: HashMap<String, (Arc<Live>, Task)> = HashMap::new();
    loop {
        changes.borrow_and_update();
        let now = pick(app)?;
        on.retain(|id, (live, _)| {
            let stays = now.iter().any(|l| Arc::ptr_eq(l, live));
            if !stays {
                gone(app, id);
            }
            stays
        });
        for live in now {
            if !on.contains_key(&live.id) {
                let task = Task::spawn(run(app.clone(), live.clone()));
                on.insert(live.id.clone(), (live, task));
            }
        }
        if changes.changed().await.is_err() {
            return Ok(());
        }
    }
}
