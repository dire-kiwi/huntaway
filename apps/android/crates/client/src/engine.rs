//! The client's one thread: it owns every socket, waits on all of them at once, and shows what they brought.
//!
//! The UI's side ([`Engine`]) only sends it commands and reads what it last showed, so it never waits for a socket. Only
//! opening one blocks, on a thread of its own that ends with it.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::{Map, Value};
use tungstenite::{Error, Message};

use crate::board::{HostBoard, Part, merge, needs_update};
use crate::conn::{Call, Conn, Out};
use crate::model::{Host, Session, Task};
use crate::socket::{Ws, websocket};
use crate::thread::Snapshot;
use crate::wire::{lines, number, patched, ping, text};
use crate::{Answer, Board, BoardLink, CallError, Pending, PluginEvents, ThreadView, Wake};

/// How long opening a socket may take, a call waits for one, and a silent one is trusted.
const OPEN: Duration = Duration::from_secs(10);
const CALL: Duration = Duration::from_secs(20);
const PING: Duration = Duration::from_secs(5);
/// The wait before a socket is opened again, and the most it grows to.
const FIRST_RETRY: Duration = Duration::from_millis(500);
const MOST_RETRY: Duration = Duration::from_secs(5);
/// Threads kept to resume when one is opened again (`threadCacheAtom` in packages/client/src/thread/thread.ts).
const KEPT_THREADS: usize = 20;
/// The hub's key among the sockets; a relayed one's is its host.
const HUB: &str = "";

/// Where a watched thread's latest view is.
#[derive(Clone, Default)]
pub(crate) struct Slot(Arc<Mutex<Arc<ThreadView>>>);

impl Slot {
    pub fn get(&self) -> Arc<ThreadView> {
        lock(&self.0).clone()
    }

    pub fn set(&self, view: ThreadView) {
        *lock(&self.0) = Arc::new(view);
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

type TaskKey = (String, String);

enum Command {
    Call { host: Option<String>, call: Call, patch: Option<(String, Value)> },
    Watch(TaskKey, Slot),
    Unwatch(TaskKey),
    Older(TaskKey),
    Opened { key: String, attempt: u64, socket: Result<Box<Ws>, String> },
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    board: Mutex<Arc<Board>>,
    plugins: Mutex<HashMap<(String, String), PluginEvents>>,
}

/// Wakes the thread from its wait.
#[derive(Clone)]
pub(crate) struct Bell(Arc<UnixStream>);

impl Bell {
    pub fn new(ring: UnixStream) -> Self {
        Self(Arc::new(ring))
    }

    pub fn ring(&self) {
        // A full pipe is rung already.
        let _rung = (&*self.0).write(&[1]);
    }
}

/// What calls the board from any thread. It doesn't keep the client: once that goes, its calls answer so.
#[derive(Clone)]
pub(crate) struct Caller {
    url: Arc<str>,
    shared: Arc<Shared>,
    commands: Sender<Command>,
    bell: Option<Bell>,
}

impl Caller {
    fn send(&self, command: Command) {
        if self.commands.send(command).is_ok()
            && let Some(bell) = &self.bell
        {
            bell.ring();
        }
    }

    pub fn call(&self, host: Option<&str>, method: &str, payload: Value, patch: Option<(String, Value)>) -> Answer {
        let (reply, pending) = Pending::channel();
        let call = Call { method: method.into(), payload, reply, overlay: None };
        self.send(Command::Call { host: host.map(str::to_owned), call, patch });
        pending
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// The hub's own host, once it has said who it is.
    pub fn local_host(&self) -> Option<String> {
        lock(&self.shared.board).local_host_id.clone()
    }
}

/// The UI's side. Dropping it ends the thread and its sockets, without waiting for either.
pub(crate) struct Engine {
    shared: Arc<Shared>,
    caller: Caller,
    watched: Mutex<HashMap<TaskKey, (usize, Slot)>>,
}

impl Engine {
    pub fn start(link: BoardLink, wake: Wake) -> Self {
        let shared = Arc::new(Shared::default());
        let (commands, inbox) = channel();
        let url = link.url.as_str().into();
        let bell = UnixStream::pair().and_then(|(ring, hear)| {
            ring.set_nonblocking(true)?;
            hear.set_nonblocking(true)?;
            let bell = Bell::new(ring);
            let worker = Worker {
                link,
                wake,
                shared: shared.clone(),
                inbox,
                outbox: commands.clone(),
                bell: bell.clone(),
                hear,
                conns: BTreeMap::new(),
                listed: None,
                waiting: Vec::new(),
                overlays: Vec::new(),
                watches: HashMap::new(),
                kept: VecDeque::new(),
                last_id: 0,
                out: Out::default(),
            };
            std::thread::Builder::new().name("huntaway-client".into()).spawn(move || worker.run())?;
            Ok(bell)
        });
        // Without its thread (the system is out of them) every call answers that the board went away.
        let caller = Caller { url, shared: shared.clone(), commands, bell: bell.ok() };
        Self { shared, caller, watched: Mutex::default() }
    }

    pub fn caller(&self) -> &Caller {
        &self.caller
    }

    pub fn board(&self) -> Arc<Board> {
        lock(&self.shared.board).clone()
    }

    pub fn plugin_events(&self, host: &str, plugin: &str) -> PluginEvents {
        lock(&self.shared.plugins).get(&(host.to_owned(), plugin.to_owned())).cloned().unwrap_or_default()
    }

    pub fn watch(&self, host: &str, task: &str) -> Slot {
        let key = (host.to_owned(), task.to_owned());
        // Sent under the lock, so a watch and an unwatch reach the thread in the order they were counted.
        let mut watched = lock(&self.watched);
        let (count, slot) = watched.entry(key.clone()).or_default();
        *count += 1;
        if *count == 1 {
            self.caller.send(Command::Watch(key, slot.clone()));
        }
        slot.clone()
    }

    pub fn unwatch(&self, host: &str, task: &str) {
        let key = (host.to_owned(), task.to_owned());
        let mut watched = lock(&self.watched);
        let Some((count, _)) = watched.get_mut(&key) else { return };
        *count -= 1;
        if *count == 0 {
            watched.remove(&key);
            self.caller.send(Command::Unwatch(key));
        }
    }

    pub fn load_older(&self, host: &str, task: &str) {
        self.caller.send(Command::Older((host.into(), task.into())));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(bell) = &self.caller.bell {
            bell.ring();
        }
    }
}

enum Line {
    Down {
        until: Instant,
    },
    /// A relayed host whose ticket or socket is on its way, or the hub's socket is.
    Opening(u64),
    Up(Box<Socket>),
}

struct Socket {
    ws: Ws,
    buffer: Vec<u8>,
    seen: Instant,
    ping_at: Instant,
    awaiting: bool,
    /// The system took only part of what was written.
    blocked: bool,
}

struct Link {
    conn: Conn,
    line: Line,
    retry: Duration,
}

/// A call whose host has no socket yet.
struct Waiting {
    host: Option<String>,
    until: Instant,
    call: Call,
}

/// A change shown before its host has answered.
struct Overlay {
    id: u64,
    host: String,
    task: String,
    patch: Map<String, Value>,
}

struct Worker {
    link: BoardLink,
    wake: Wake,
    shared: Arc<Shared>,
    inbox: Receiver<Command>,
    outbox: Sender<Command>,
    bell: Bell,
    hear: UnixStream,
    conns: BTreeMap<String, Link>,
    /// The other hosts, as the hub last listed them.
    listed: Option<Vec<Host>>,
    waiting: Vec<Waiting>,
    overlays: Vec<Overlay>,
    watches: HashMap<TaskKey, Slot>,
    kept: VecDeque<(TaskKey, Snapshot)>,
    last_id: u64,
    out: Out,
}

impl Worker {
    fn run(mut self) {
        let now = Instant::now();
        self.conns.insert(HUB.into(), Link::new(self.link.token.clone(), true, now));
        while !self.shared.stop.load(Ordering::Acquire) {
            let now = Instant::now();
            while let Ok(command) = self.inbox.try_recv() {
                self.command(command, now);
            }
            self.after_messages(now);
            let next = self.tick(now);
            self.show();
            self.wait(next);
        }
    }

    fn command(&mut self, command: Command, now: Instant) {
        match command {
            Command::Call { host, mut call, patch } => {
                if let (Some(host), Some((task, Value::Object(patch)))) = (&host, patch) {
                    self.last_id += 1;
                    call.overlay = Some(self.last_id);
                    self.overlays.push(Overlay { id: self.last_id, host: host.clone(), task, patch });
                    self.out.board = true;
                }
                // Somebody is waiting: don't sit out the wait to reconnect.
                let key = host.as_deref().map_or(HUB, |host| self.key_of(host)).to_owned();
                for key in [HUB, &key] {
                    if let Some(Link { line: Line::Down { until }, .. }) = self.conns.get_mut(key) {
                        *until = now;
                    }
                }
                self.waiting.push(Waiting { host, until: now + CALL, call });
            }
            Command::Watch(key, slot) => {
                self.watches.insert(key, slot);
                self.attach(now);
            }
            Command::Unwatch(key) => {
                self.watches.remove(&key);
                let conn = self.key_of(&key.0).to_owned();
                if let Some(snap) = self.conns.get_mut(&conn).and_then(|link| link.conn.unwatch(&key.1)) {
                    self.keep(key, snap);
                }
            }
            Command::Older((host, task)) => {
                let key = self.key_of(&host).to_owned();
                if let Some(link) = self.conns.get_mut(&key) {
                    link.conn.load_older(&task);
                }
            }
            Command::Opened { key, attempt, socket } => {
                let Some(link) = self.conns.get_mut(&key).filter(|link| matches!(link.line, Line::Opening(of) if of == attempt)) else { return };
                let ready = socket.and_then(|socket| match socket.get_ref().tcp().set_nonblocking(true) {
                    Ok(()) => Ok(socket),
                    Err(e) => Err(e.to_string()),
                });
                match ready {
                    Ok(ws) => {
                        link.line = Line::Up(Box::new(Socket { ws: *ws, buffer: Vec::new(), seen: now, ping_at: now + PING, awaiting: false, blocked: false }));
                        link.conn.opened(now);
                        link.read(now, &mut self.out);
                    }
                    Err(why) => link.close(&why, now, &mut self.out),
                }
            }
        }
    }

    /// The hub's own host goes over the hub's socket.
    fn key_of<'a>(&self, host: &'a str) -> &'a str {
        if self.conns.get(HUB).is_some_and(|hub| hub.conn.board.host_id == host) { HUB } else { host }
    }

    fn keep(&mut self, key: TaskKey, snap: Snapshot) {
        self.kept.retain(|(had, _)| *had != key);
        self.kept.push_back((key, snap));
        if self.kept.len() > KEPT_THREADS {
            self.kept.pop_front();
        }
    }

    /// Gives each watched thread to its host's connection, once there is one.
    fn attach(&mut self, now: Instant) {
        let own = self.conns.get(HUB).map(|hub| hub.conn.board.host_id.clone()).unwrap_or_default();
        for (key, slot) in &self.watches {
            let conn = if key.0 == own { HUB } else { &key.0 };
            let Some(link) = self.conns.get_mut(conn).filter(|link| !link.conn.threads.contains_key(&key.1)) else { continue };
            let kept = self.kept.iter().position(|(had, _)| had == key).and_then(|at| self.kept.remove(at));
            link.conn.watch(&key.1, slot.clone(), kept.map(|(_, snap)| snap), now);
        }
    }

    /// Does what the messages of this turn ask of the rest of the client.
    fn after_messages(&mut self, now: Instant) {
        if let Some(hosts) = self.out.hosts.take() {
            self.list(hosts, now);
        }
        for (host, ticket) in std::mem::take(&mut self.out.relays) {
            let Some(link) = self.conns.get_mut(&host) else { continue };
            let Line::Opening(attempt) = link.line else { continue };
            match ticket {
                Ok(ticket) => self.open(host, attempt, format!("/api/relay/{ticket}")),
                Err(why) => link.close(&why, now, &mut self.out),
            }
        }
        for id in std::mem::take(&mut self.out.settled) {
            self.overlays.retain(|o| o.id != id);
        }
        if self.out.board {
            // The hub's host id may be new.
            self.attach(now);
        }
    }

    /// Takes the hub's list of hosts.
    fn list(&mut self, hosts: Vec<Host>, now: Instant) {
        let own = self.conns.get(HUB).map(|hub| hub.conn.board.host_id.clone()).unwrap_or_default();
        let hosts: Vec<Host> = hosts.into_iter().filter(|h| !h.local && !h.id.is_empty() && h.id != own).collect();
        if self.listed.as_ref() == Some(&hosts) {
            return;
        }
        self.out.board = true;
        let listed = |key: &str| key == HUB || hosts.iter().any(|h| h.id == key);
        let gone: Vec<String> = self.conns.keys().filter(|key| !listed(key)).cloned().collect();
        for key in gone {
            if let Some(mut link) = self.conns.remove(&key) {
                link.close("it was removed", now, &mut self.out);
                for (task, thread) in link.conn.threads {
                    if let Some(snap) = thread.snap {
                        self.keep((key.clone(), task), snap);
                    }
                }
            }
        }
        for host in hosts.iter().filter(|host| !self.listed.iter().flatten().any(|had| had == *host)) {
            let link = self.conns.entry(host.id.clone()).or_insert_with(|| Link::new(String::new(), false, now));
            if needs_update(host) {
                if !matches!(link.line, Line::Down { .. }) {
                    link.close("it needs an update", now, &mut self.out);
                }
                link.conn.set_session(Session::NeedsUpdate, &mut self.out);
            } else if !link.conn.is_up() {
                let why = host.status_reason.clone().filter(|why| !why.is_empty()).unwrap_or_else(|| "not connected".into());
                link.conn.set_session(if host.connected { Session::Connecting } else { Session::Offline(why) }, &mut self.out);
                if let Line::Down { until } = &mut link.line {
                    *until = now;
                }
            }
        }
        self.listed = Some(hosts);
    }

    /// Whether `key`'s socket can be opened now: the hub gives the tickets for the others.
    fn reachable(&self, key: &str) -> bool {
        let hub_up = self.conns.get(HUB).is_some_and(|hub| hub.conn.is_up());
        key == HUB || hub_up && self.listed.iter().flatten().any(|h| h.id == key && h.connected && !needs_update(h))
    }

    fn open(&mut self, key: String, attempt: u64, path: String) {
        let (url, outbox, bell) = (self.link.url.clone(), self.outbox.clone(), self.bell.clone());
        let failed = (key.clone(), self.outbox.clone());
        let opening = move || {
            let socket = websocket(&url, &path, OPEN).map(Box::new);
            // Nobody hears it once the client has gone, and the socket closes here.
            if outbox.send(Command::Opened { key, attempt, socket }).is_ok() {
                bell.ring();
            }
        };
        if let Err(e) = std::thread::Builder::new().name("huntaway-connect".into()).spawn(opening) {
            let (key, outbox) = failed;
            let _to_itself = outbox.send(Command::Opened { key, attempt, socket: Err(e.to_string()) });
            self.bell.ring();
        }
    }

    /// Does what is due and writes what there is to write. Answers when there is more to do.
    fn tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Vec<Instant> = Vec::new();
        let keys: Vec<String> = self.conns.keys().cloned().collect();
        for key in &keys {
            let Some(Link { line: Line::Down { until }, .. }) = self.conns.get(key) else { continue };
            if !self.reachable(key) {
                continue;
            }
            if *until > now {
                next.push(*until);
                continue;
            }
            self.last_id += 1;
            let attempt = self.last_id;
            if let Some(link) = self.conns.get_mut(key) {
                link.line = Line::Opening(attempt);
            }
            if key == HUB {
                self.open(key.clone(), attempt, "/api/rpc".into());
            } else if let Some(hub) = self.conns.get_mut(HUB) {
                hub.conn.ask_relay(key.clone());
            }
        }
        for waiting in std::mem::take(&mut self.waiting) {
            let key = waiting.host.as_deref().map_or(HUB, |host| self.key_of(host)).to_owned();
            match self.conns.get_mut(&key).filter(|link| link.conn.is_up()) {
                Some(link) => link.conn.call(waiting.call),
                None if waiting.until > now => {
                    next.push(waiting.until);
                    self.waiting.push(waiting);
                }
                None => {
                    self.overlays.retain(|o| Some(o.id) != waiting.call.overlay);
                    self.out.board |= waiting.call.overlay.is_some();
                    self.out.woke = true;
                    let _nobody_waits = waiting.call.reply.send(Err(CallError::offline("The board can't be reached.")));
                }
            }
        }
        for link in self.conns.values_mut() {
            next.extend(link.conn.tick(now));
            next.extend(link.write(now, &mut self.out));
        }
        next.into_iter().min()
    }

    /// Shows what changed in this turn, and says so once.
    fn show(&mut self) {
        // What a socket that closed in this turn asks of the others stays for the next, which comes at once.
        let Out { board, woke, plugins, .. } = &mut self.out;
        let (board, mut woke, plugins) = (std::mem::take(board), std::mem::take(woke), std::mem::take(plugins));
        if board {
            let mut board = self.merged();
            let mut shown = lock(&self.shared.board);
            board.revision = shown.revision;
            if board != **shown {
                board.revision += 1;
                *shown = Arc::new(board);
                woke = true;
            }
        }
        for (host, event) in plugins {
            let seq = number(&event, "seq").unwrap_or(0);
            let mut plugins = lock(&self.shared.plugins);
            let said = plugins.entry((host, text(&event, "plugin").into())).or_default();
            if event.get("reload") == Some(&Value::Bool(true)) {
                said.reload = seq;
            }
            said.seq = seq;
            said.last = Some(Arc::new(event));
            woke = true;
        }
        for link in self.conns.values_mut() {
            woke |= link.conn.show_threads();
        }
        if woke {
            (self.wake)();
        }
    }

    fn merged(&self) -> Board {
        let Some(hub) = self.conns.get(HUB) else { return Board::default() };
        let mut parts = Vec::new();
        if !hub.conn.board.host_id.is_empty() {
            let host = Host { id: hub.conn.board.host_id.clone(), local: true, ..hub.conn.info.clone().unwrap_or_default() };
            let name = if host.name.is_empty() { host.id.clone() } else { host.name.clone() };
            parts.push(part(&hub.conn, Host { name, ..host }));
        }
        for host in self.listed.iter().flatten().filter(|_| !parts.is_empty()).cloned().collect::<Vec<_>>() {
            if let Some(link) = self.conns.get(&host.id) {
                parts.push(part(&link.conn, host));
            }
        }
        let was_loaded = lock(&self.shared.board).loaded;
        let mut board = merge(was_loaded, &parts, self.listed.is_some());
        if parts.is_empty() {
            // The hub hasn't said who it is, but the UI can say how the connection is.
            board.sessions.insert(HUB.into(), hub.conn.session.clone());
        }
        for overlay in &self.overlays {
            if let Some(task) = board.tasks.get_mut(&(overlay.host.clone(), overlay.task.clone())) {
                *task = Arc::new(Task { host_id: overlay.host.clone(), ..patched(&**task, &overlay.patch) });
            }
        }
        board
    }

    /// Waits for a socket, a command or `next`, and reads what came.
    fn wait(&mut self, next: Option<Instant>) {
        let ready: Vec<String> = {
            let up: Vec<(&String, &Socket)> = self.conns.iter().filter_map(|(k, l)| if let Line::Up(s) = &l.line { Some((k, &**s)) } else { None }).collect();
            let mut fds = vec![PollFd::new(&self.hear, PollFlags::IN)];
            fds.extend(up.iter().map(|(_, s)| PollFd::new(s.ws.get_ref().tcp(), if s.blocked { PollFlags::IN | PollFlags::OUT } else { PollFlags::IN })));
            let timeout = next.map(|at| at.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
            let timeout = timeout.and_then(|t| Timespec::try_from(t).ok());
            if poll(&mut fds, timeout.as_ref()).is_err() {
                return;
            }
            up.iter().zip(&fds[1..]).filter(|(_, fd)| !fd.revents().is_empty()).map(|((key, _), _)| (*key).clone()).collect()
        };
        let mut rung = [0; 64];
        while (&self.hear).read(&mut rung).is_ok_and(|n| n == rung.len()) {}
        let now = Instant::now();
        for key in ready {
            if let Some(link) = self.conns.get_mut(&key) {
                link.read(now, &mut self.out);
            }
        }
    }
}

fn part(conn: &Conn, host: Host) -> Part<'_> {
    Part { board: Some(&conn.board).filter(|b: &&HostBoard| b.loaded), session: &conn.session, host, prompts: &conn.prompts }
}

impl Link {
    fn new(token: String, hub: bool, now: Instant) -> Self {
        Self { conn: Conn::new(token, hub), line: Line::Down { until: now }, retry: FIRST_RETRY }
    }

    fn close(&mut self, why: &str, now: Instant, out: &mut Out) {
        self.line = Line::Down { until: now + self.retry };
        self.retry = (self.retry * 3 / 2).min(MOST_RETRY);
        self.conn.closed(why, now, out);
    }

    /// Reads all that has come.
    fn read(&mut self, now: Instant, out: &mut Out) {
        while let Line::Up(socket) = &mut self.line {
            match socket.ws.read() {
                Ok(message @ (Message::Text(_) | Message::Binary(_))) => {
                    socket.buffer.extend_from_slice(&message.into_data());
                    let frames = lines(&mut socket.buffer);
                    if !frames.is_empty() {
                        (socket.seen, socket.awaiting) = (now, false);
                        self.retry = FIRST_RETRY;
                    }
                    if let Err(why) = frames.into_iter().try_for_each(|frame| self.conn.frame(frame, now, out)) {
                        return self.close(&why, now, out);
                    }
                }
                Ok(_) => {}
                Err(e) if waits(&e) => return,
                Err(e) => return self.close(&said(&e), now, out),
            }
        }
    }

    /// Writes what the connection has to say, and a ping when it is time. Answers when the next is.
    fn write(&mut self, now: Instant, out: &mut Out) -> Option<Instant> {
        let Line::Up(socket) = &mut self.line else { return None };
        if socket.ping_at <= now {
            if socket.awaiting && now.saturating_duration_since(socket.seen) > PING {
                self.close("it stopped answering", now, out);
                return Some(now);
            }
            socket.awaiting = true;
            socket.ping_at = now + PING;
            self.conn.outgoing.push_str(&ping());
        }
        let next = socket.ping_at;
        let outgoing = std::mem::take(&mut self.conn.outgoing);
        if outgoing.is_empty() && !socket.blocked {
            return Some(next);
        }
        let written = if outgoing.is_empty() { Ok(()) } else { socket.ws.write(Message::text(outgoing)) };
        match written.and_then(|()| socket.ws.flush()) {
            Ok(()) => socket.blocked = false,
            Err(e) if waits(&e) => socket.blocked = true,
            Err(e) => {
                self.close(&said(&e), now, out);
                return Some(now);
            }
        }
        Some(next)
    }
}

pub(crate) fn waits(e: &Error) -> bool {
    matches!(e, Error::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted))
}

pub(crate) fn said(e: &Error) -> String {
    match e {
        Error::ConnectionClosed | Error::AlreadyClosed | Error::Protocol(_) => "the board closed it".into(),
        e => e.to_string(),
    }
}
