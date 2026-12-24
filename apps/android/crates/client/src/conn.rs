//! What is said with one host over its socket: its subscriptions, their backoff, and the calls in flight. It holds no
//! socket and reads no clock: the engine carries `outgoing` and passes the time in
//! (packages/client/src/board/watch.ts and thread/thread.ts).

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::board::HostBoard;
use crate::engine::Slot;
use crate::model::{Host, Prompt, Session};
use crate::thread::{Preview, Snapshot};
use crate::wire::{self, lenient, text};
use crate::{CallError, ThreadView};

const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MOST_BACKOFF: Duration = Duration::from_secs(30);
const PROMPTS_EVERY: Duration = Duration::from_secs(5);
const WINDOW_ITEMS: usize = 300;
const PAGE_ITEMS: usize = 200;

pub(crate) struct Call {
    pub method: String,
    pub payload: Value,
    pub reply: Sender<Result<Value, CallError>>,
    /// The change shown on the board until this is answered.
    pub overlay: Option<u64>,
}

/// What a request in flight is for.
enum Ask {
    Info,
    Board,
    Hosts,
    Prompts,
    Thread(String),
    Page(String),
    Relay(String),
    Call(Call),
}

/// What a host's messages mean for the rest of the client.
#[derive(Default)]
pub(crate) struct Out {
    /// The merged board has to be made again.
    pub board: bool,
    /// Something else the UI may be waiting for has come.
    pub woke: bool,
    pub hosts: Option<Vec<Host>>,
    /// Tickets asked for with [`Conn::ask_relay`], by host.
    pub relays: Vec<(String, Result<String, String>)>,
    /// Overlays whose call was answered.
    pub settled: Vec<u64>,
    /// Plugins' events, with their host.
    pub plugins: Vec<(String, Value)>,
}

/// A watched thread.
pub(crate) struct Thread {
    pub slot: Slot,
    pub snap: Option<Snapshot>,
    preview: Option<Preview>,
    failed: Option<String>,
    loading_older: bool,
    ask: Option<u64>,
    at: Option<Instant>,
    heard: bool,
    changed: bool,
}

pub(crate) struct Conn {
    /// Empty for a relayed socket: its ticket has said who asks.
    token: String,
    hub: bool,
    up: bool,
    next_id: u64,
    asks: HashMap<u64, Ask>,
    pub outgoing: String,
    pub session: Session,
    /// `host.info`, once it has come.
    pub info: Option<Host>,
    pub board: HostBoard,
    pub prompts: Vec<Prompt>,
    pub threads: HashMap<String, Thread>,
    /// The board's subscription: the next has no `since`, it heard more than a hello, and what it resumed from.
    fresh: bool,
    going: bool,
    resumed: Option<(String, u64)>,
    backoff: Duration,
    board_at: Option<Instant>,
    hosts_at: Option<Instant>,
    hosts_heard: bool,
    prompts_at: Option<Instant>,
}

impl Conn {
    pub fn new(token: String, hub: bool) -> Self {
        Self {
            token,
            hub,
            up: false,
            next_id: 0,
            asks: HashMap::new(),
            outgoing: String::new(),
            session: Session::Connecting,
            info: None,
            board: HostBoard::default(),
            prompts: Vec::new(),
            threads: HashMap::new(),
            fresh: false,
            going: false,
            resumed: None,
            backoff: FIRST_BACKOFF,
            board_at: None,
            hosts_at: None,
            hosts_heard: false,
            prompts_at: None,
        }
    }

    pub fn is_up(&self) -> bool {
        self.up
    }

    pub fn opened(&mut self, now: Instant) {
        self.up = true;
        self.outgoing.clear();
        // A board that keeps ending its stream before it has said anything is asked again more and more slowly.
        self.board_at.get_or_insert(now);
        self.hosts_at = self.hub.then_some(now);
        for thread in self.threads.values_mut() {
            thread.at = thread.failed.is_none().then_some(now);
        }
    }

    /// The socket has gone, or never came. Whatever was in flight fails.
    pub fn closed(&mut self, why: &str, now: Instant, out: &mut Out) {
        self.up = false;
        self.outgoing.clear();
        self.prompts_at = None;
        self.set_session(Session::Offline(why.into()), out);
        for (_, ask) in std::mem::take(&mut self.asks) {
            self.finish(ask, Err(CallError::offline(format!("The connection to the board was lost ({why})."))), now, out);
        }
    }

    pub fn set_session(&mut self, session: Session, out: &mut Out) {
        // A host that turned the token down or is too old is so until it says otherwise.
        let keeps = matches!(self.session, Session::Unauthorized | Session::NeedsUpdate) && matches!(session, Session::Offline(_));
        if self.session != session && !keeps {
            self.session = session;
            out.board = true;
        }
    }

    pub fn call(&mut self, mut call: Call) {
        let (method, payload) = (call.method.clone(), std::mem::take(&mut call.payload));
        self.ask(&method, &payload, Ask::Call(call));
    }

    pub fn ask_relay(&mut self, host: String) {
        self.ask("hub.hosts.openRelay", &json!({ "host_id": host.clone() }), Ask::Relay(host));
    }

    fn ask(&mut self, method: &str, payload: &Value, ask: Ask) -> u64 {
        self.next_id += 1;
        self.outgoing.push_str(&wire::request(self.next_id, method, payload, &self.token));
        self.asks.insert(self.next_id, ask);
        self.next_id
    }

    fn stop(&mut self, id: Option<u64>) {
        if let Some(id) = id.filter(|id| self.asks.remove(id).is_some()) {
            self.outgoing.push_str(&wire::interrupt(id));
        }
    }

    pub fn watch(&mut self, task: &str, slot: Slot, snap: Option<Snapshot>, now: Instant) {
        let thread = Thread { slot, changed: snap.is_some(), snap, preview: None, failed: None, loading_older: false, ask: None, at: Some(now), heard: false };
        self.threads.insert(task.into(), thread);
    }

    pub fn unwatch(&mut self, task: &str) -> Option<Snapshot> {
        let thread = self.threads.remove(task)?;
        self.stop(thread.ask);
        thread.snap
    }

    pub fn load_older(&mut self, task: &str) {
        let Some(thread) = self.threads.get_mut(task).filter(|t| self.up && !t.loading_older) else { return };
        let Some(before) = thread.snap.as_ref().map(|s| s.start).filter(|start| *start > 0) else { return };
        thread.loading_older = true;
        thread.changed = true;
        self.ask("threads.page", &json!({ "task_id": task, "before": before, "limit": PAGE_ITEMS }), Ask::Page(task.into()));
    }

    /// Asks what is due. Answers when to come back.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        if !self.up {
            return None;
        }
        let due = |at: &mut Option<Instant>| at.take_if(|at| *at <= now).is_some();
        if due(&mut self.board_at) {
            self.subscribe();
        }
        if due(&mut self.hosts_at) {
            self.hosts_heard = false;
            self.ask("hub.hosts.watch", &Value::Null, Ask::Hosts);
        }
        if due(&mut self.prompts_at) {
            self.ask("permissions.pending", &json!({}), Ask::Prompts);
        }
        let threads: Vec<String> = self.threads.iter_mut().filter_map(|(task, t)| due(&mut t.at).then(|| task.clone())).collect();
        for task in threads {
            let since = self.threads.get(&task).and_then(|t| Some(t.snap.as_ref()?.seq));
            let mut payload = json!({ "task_id": task, "limit": WINDOW_ITEMS });
            if let Some(since) = since {
                payload["since"] = since.into();
            }
            let id = self.ask("threads.watch", &payload, Ask::Thread(task.clone()));
            if let Some(thread) = self.threads.get_mut(&task) {
                thread.ask = Some(id);
                thread.heard = false;
            }
        }
        let threads = self.threads.values().filter_map(|t| t.at);
        [self.board_at, self.hosts_at, self.prompts_at].into_iter().flatten().chain(threads).min()
    }

    fn subscribe(&mut self) {
        let mut payload = json!({ "compact": true, "deltas": true });
        self.resumed = (self.board.loaded && !self.fresh).then(|| (self.board.boot.clone(), self.board.seq));
        if let Some((boot, seq)) = &self.resumed {
            payload["since"] = json!({ "boot": boot, "seq": seq });
        }
        self.fresh = false;
        self.going = false;
        self.ask("board.watch", &payload, Ask::Board);
    }

    /// Takes one message of the socket. An error is one that ends it.
    pub fn frame(&mut self, mut frame: Value, now: Instant, out: &mut Out) -> Result<(), String> {
        let id = frame.get("requestId").and_then(|id| id.as_u64().or_else(|| id.as_str()?.parse().ok()));
        match text(&frame, "_tag") {
            "Chunk" => {
                let Some(id) = id else { return Ok(()) };
                let Some(values) = frame.get_mut("values").and_then(Value::as_array_mut).map(std::mem::take) else { return Ok(()) };
                for value in values {
                    // An earlier value may have ended this stream.
                    match self.asks.get(&id) {
                        Some(Ask::Board) => self.board_message(value, now, out),
                        Some(Ask::Hosts) => {
                            out.hosts = Some(value.as_array().into_iter().flatten().map(lenient).collect());
                            self.hosts_heard = true;
                        }
                        Some(Ask::Thread(task)) => {
                            let task = task.clone();
                            self.thread_message(&task, &value);
                        }
                        _ => {}
                    }
                }
                if self.asks.contains_key(&id) {
                    self.outgoing.push_str(&wire::ack(id));
                }
            }
            "Exit" => {
                if let Some(ask) = id.and_then(|id| self.asks.remove(&id)) {
                    let answer = frame.get_mut("exit").map_or_else(|| Err(CallError::offline("The host gave no answer.")), wire::exit);
                    self.finish(ask, answer, now, out);
                }
            }
            // Either one ends every request.
            "Defect" | "ClientProtocolError" => return Err("the host broke off".into()),
            _ => {}
        }
        Ok(())
    }

    fn board_message(&mut self, message: Value, now: Instant, out: &mut Out) {
        let kind = text(&message, "type");
        let at = (text(&message, "boot").to_owned(), wire::number(&message, "seq").unwrap_or(0));
        if kind == "hello" {
            self.ask("host.info", &Value::Null, Ask::Info);
        }
        self.going |= kind != "hello" || self.resumed.as_ref() == Some(&at);
        self.fresh |= kind == "resync";
        let seq = self.board.seq;
        out.board |= self.board.apply(&message);
        if kind == "plugin" && self.board.seq > seq {
            out.plugins.push((self.board.host_id.clone(), message));
        } else if kind == "approval" {
            self.prompts_at = self.prompts_at.map(|_| now);
        }
    }

    fn thread_message(&mut self, task: &str, message: &Value) {
        let Some(thread) = self.threads.get_mut(task) else { return };
        if !std::mem::replace(&mut thread.heard, true) {
            // If the reply is still being written, the host sends it again from its start.
            thread.changed |= thread.preview.take().is_some();
        }
        if text(message, "type") == "snapshot" {
            let Some(snap) = Snapshot::read(message) else { return };
            thread.changed |= thread.snap.as_ref() != Some(&snap);
            thread.snap = Some(snap);
        } else if let Some(snap) = &mut thread.snap {
            thread.changed |= snap.apply(message);
        }
        thread.changed |= Preview::after(&mut thread.preview, message);
    }

    fn finish(&mut self, ask: Ask, answer: Result<Value, CallError>, now: Instant, out: &mut Out) {
        let denied = answer.as_ref().is_err_and(|e| e.tag == "Unauthorized");
        match ask {
            Ask::Info => match answer {
                Ok(info) => {
                    let host = Host { id: text(&info, "host_id").into(), name: text(&info, "host_name").into(), ..lenient(&info) };
                    let speaks = host.protocol == Some(wire::PROTOCOL);
                    out.board |= self.info.as_ref() != Some(&host);
                    self.info = Some(host);
                    if speaks {
                        self.set_session(Session::Live, out);
                        self.prompts_at = Some(now);
                    } else {
                        self.set_session(Session::NeedsUpdate, out);
                        self.stop_board();
                    }
                }
                Err(e) if self.up => {
                    self.stop_board();
                    self.board_ended(Err(e), denied, now, out);
                }
                Err(_) => {}
            },
            Ask::Board => self.board_ended(answer.map(drop), denied, now, out),
            Ask::Hosts => {
                self.hosts_at = (self.up && !denied).then(|| if self.hosts_heard { now } else { now + FIRST_BACKOFF });
            }
            Ask::Prompts => {
                self.prompts_at = self.up.then(|| now + PROMPTS_EVERY);
                if let Ok(Value::Array(list)) = answer {
                    let host_id = &self.board.host_id;
                    let prompts: Vec<Prompt> = list.iter().map(|p| Prompt { host_id: host_id.clone(), ..lenient(p) }).collect();
                    out.board |= prompts != self.prompts;
                    self.prompts = prompts;
                }
            }
            Ask::Thread(task) => {
                let Some(thread) = self.threads.get_mut(&task) else { return };
                thread.ask = None;
                let last = answer.err().and_then(|e| match e.tag.as_str() {
                    "NotFound" => Some("This task isn't on its host any more."),
                    "Unauthorized" | "Forbidden" => Some("This board's token can't read the thread."),
                    _ => None,
                });
                thread.at = (self.up && last.is_none()).then(|| if thread.heard { now } else { now + FIRST_BACKOFF });
                if let Some(why) = last {
                    thread.failed = Some(why.into());
                    thread.changed = true;
                }
            }
            Ask::Page(task) => {
                let Some(thread) = self.threads.get_mut(&task) else { return };
                thread.loading_older = false;
                thread.changed = true;
                if let (Ok(page), Some(snap)) = (answer, &mut thread.snap) {
                    snap.with_page(&page);
                }
            }
            Ask::Relay(host) => {
                let ticket = answer.map_err(|e| e.text).and_then(|a| Some(text(&a, "ticket").to_owned()).filter(|t| !t.is_empty()).ok_or("no ticket".into()));
                out.relays.push((host, ticket));
            }
            Ask::Call(call) => {
                if let Some(overlay) = call.overlay {
                    if let Ok(task) = &answer {
                        self.board.answered(task);
                    }
                    out.settled.push(overlay);
                    out.board = true;
                }
                if call.method == "permissions.answer" {
                    self.prompts_at = self.prompts_at.map(|_| now);
                }
                let _nobody_waits = call.reply.send(answer);
                out.woke = true;
            }
        }
    }

    fn stop_board(&mut self) {
        let id = self.asks.iter().find(|(_, ask)| matches!(ask, Ask::Board)).map(|(id, _)| *id);
        self.stop(id);
    }

    fn board_ended(&mut self, how: Result<(), CallError>, denied: bool, now: Instant, out: &mut Out) {
        if denied {
            return self.set_session(Session::Unauthorized, out);
        }
        if let Err(e) = how
            && self.up
        {
            self.set_session(Session::Offline(e.text), out);
        }
        let wait = if self.going { Duration::ZERO } else { self.backoff };
        self.backoff = if self.going { FIRST_BACKOFF } else { (self.backoff * 2).min(MOST_BACKOFF) };
        self.board_at = Some(now + wait);
    }

    /// Shows the threads that changed. True if any did.
    pub fn show_threads(&mut self) -> bool {
        let mut any = false;
        for thread in self.threads.values_mut().filter(|t| t.changed) {
            any = true;
            thread.changed = false;
            let snap = thread.snap.as_ref();
            thread.slot.set(ThreadView {
                revision: thread.slot.get().revision + 1,
                loaded: snap.is_some(),
                failed: thread.failed.clone(),
                items: snap.map(|s| s.items.iter().skip(s.context.len()).cloned().collect()).unwrap_or_default(),
                context: snap.map(|s| s.items.iter().take(s.context.len()).cloned().collect()).unwrap_or_default(),
                requests: snap.map(|s| s.requests.clone()).unwrap_or_default(),
                preview: thread.preview.as_ref().map(|p| p.text.clone()),
                older: snap.is_some_and(|s| s.start > 0),
                loading_older: thread.loading_older,
            });
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::tests::{snapshot, task};

    /// A connection and the time, with a host played by the test.
    struct Play {
        conn: Conn,
        now: Instant,
        out: Out,
    }

    impl Play {
        fn new() -> Self {
            let mut play = Self { conn: Conn::new("secret".into(), true), now: Instant::now(), out: Out::default() };
            play.conn.opened(play.now);
            play
        }

        /// What was asked since the last look, as `(id, method, payload)`; anything else as `(id, its tag, null)`.
        fn sent(&mut self) -> Vec<(u64, String, Value)> {
            self.conn.tick(self.now);
            let mut bytes = std::mem::take(&mut self.conn.outgoing).into_bytes();
            let read = |m: Value| match m["tag"].as_str() {
                Some(method) => (m["id"].as_u64().unwrap(), method.to_owned(), m["payload"].clone()),
                None => (m["requestId"].as_u64().unwrap(), m["_tag"].as_str().unwrap().to_owned(), Value::Null),
            };
            wire::lines(&mut bytes).into_iter().map(read).collect()
        }

        /// The one `method` asked since the last look.
        fn asked(&mut self, method: &str) -> (u64, Value) {
            let mut asked: Vec<_> = self.sent().into_iter().filter(|(_, m, _)| m == method).collect();
            assert_eq!(asked.len(), 1, "{method}");
            let (id, _, payload) = asked.remove(0);
            (id, payload)
        }

        fn chunk(&mut self, id: u64, values: &[Value]) {
            let frame = json!({ "_tag": "Chunk", "requestId": id, "values": values });
            self.conn.frame(frame, self.now, &mut self.out).unwrap();
        }

        fn ok(&mut self, id: u64, value: Value) {
            self.exit(id, json!({ "_tag": "Success", "value": value }));
        }

        fn fail(&mut self, id: u64, error: Value) {
            self.exit(id, json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] }));
        }

        fn exit(&mut self, id: u64, exit: Value) {
            self.conn.frame(json!({ "_tag": "Exit", "requestId": id, "exit": exit }), self.now, &mut self.out).unwrap();
        }

        fn reconnect(&mut self) {
            self.conn.closed("dropped", self.now, &mut self.out);
            self.conn.opened(self.now);
        }

        /// Answers `host.info` after a hello on the board's stream `id`.
        fn greet(&mut self, id: u64, boot: &str, protocol: i64) {
            self.chunk(id, &[json!({ "type": "hello", "host_id": "host-a", "boot": boot, "seq": 1 })]);
            let (info, _) = self.asked("host.info");
            self.ok(info, json!({ "host_id": "host-a", "host_name": "Studio", "protocol": protocol, "version": "1" }));
        }
    }

    #[test]
    fn subscribes_loads_and_resumes_where_it_was() {
        let mut p = Play::new();
        let sent = p.sent();
        assert_eq!(sent.iter().map(|(_, m, _)| m.as_str()).collect::<Vec<_>>(), ["board.watch", "hub.hosts.watch"]);
        assert_eq!(sent[0].2, json!({ "compact": true, "deltas": true }));
        p.greet(sent[0].0, "boot-1", 1);
        assert_eq!(p.conn.session, Session::Live);
        assert_eq!(p.conn.info.as_ref().map(|h| h.name.as_str()), Some("Studio"));
        p.chunk(sent[0].0, &[snapshot(4, &[task("t", "A")])]);
        assert!(p.sent().contains(&(sent[0].0, "Ack".into(), Value::Null)));
        assert_eq!((p.conn.board.loaded, p.conn.board.tasks.len()), (true, 1));

        for _ in 0..4 {
            p.reconnect();
            assert_eq!(p.conn.session, Session::Offline("dropped".into()));
            let (id, payload) = p.asked("board.watch");
            assert_eq!(payload["since"], json!({ "boot": "boot-1", "seq": 4 }), "at once, however often");
            p.chunk(id, &[json!({ "type": "hello", "host_id": "host-a", "boot": "boot-1", "seq": 4 })]);
        }
        assert_eq!(p.conn.board.tasks.len(), 1);
    }

    #[test]
    fn a_resync_starts_over() {
        let mut p = Play::new();
        let (id, _) = p.asked("board.watch");
        p.greet(id, "boot-1", 1);
        p.chunk(id, &[snapshot(4, &[]), json!({ "type": "resync", "seq": 9 })]);
        p.ok(id, Value::Null);
        let (_, payload) = p.asked("board.watch");
        assert_eq!(payload.get("since"), None);
        assert_eq!(p.conn.session, Session::Live, "an end that was asked for is no failure");
    }

    #[test]
    fn backs_off_from_a_board_that_says_nothing() {
        let mut p = Play::new();
        let (mut id, _) = p.asked("board.watch");
        for wait in [1, 2, 4, 8, 16, 30, 30] {
            p.exit(id, json!({ "_tag": "Failure", "cause": [{ "_tag": "Die", "defect": "unreadable" }] }));
            p.now += Duration::from_secs(wait) - Duration::from_millis(500);
            assert!(!p.sent().iter().any(|(_, m, _)| m == "board.watch"));
            p.now += Duration::from_millis(500);
            (id, _) = p.asked("board.watch");
        }
        assert_eq!(p.conn.session, Session::Offline("unreadable".into()));
        p.chunk(id, &[snapshot(1, &[])]);
        p.ok(id, Value::Null);
        p.asked("board.watch");
    }

    #[test]
    fn stops_at_a_refused_token_and_another_protocol_until_it_reconnects() {
        let mut p = Play::new();
        let (id, _) = p.asked("board.watch");
        p.fail(id, json!({ "_tag": "Unauthorized" }));
        assert_eq!(p.conn.session, Session::Unauthorized);
        p.now += Duration::from_secs(60);
        assert!(!p.sent().iter().any(|(_, m, _)| m == "board.watch"));
        p.reconnect();
        assert_eq!(p.conn.session, Session::Unauthorized);

        let (id, _) = p.asked("board.watch");
        p.greet(id, "boot-1", 2);
        assert_eq!(p.conn.session, Session::NeedsUpdate);
        assert!(p.sent().contains(&(id, "Interrupt".into(), Value::Null)));
        p.reconnect();
        let (id, _) = p.asked("board.watch");
        p.greet(id, "boot-2", 1);
        assert_eq!(p.conn.session, Session::Live);
    }

    #[test]
    fn asks_for_prompts_every_five_seconds_and_after_an_answer() {
        let mut p = Play::new();
        let (id, _) = p.asked("board.watch");
        p.greet(id, "boot-1", 1);
        let (prompts, _) = p.asked("permissions.pending");
        p.ok(prompts, json!([{ "id": "p1", "task_id": "t", "tool_name": "Bash", "input": { "x": null } }, 4]));
        assert_eq!((p.conn.prompts[0].host_id.as_str(), &p.conn.prompts[0].input), ("host-a", &json!({ "x": null })));
        p.now += Duration::from_secs(4);
        assert!(p.sent().is_empty());
        let (reply, mut answer) = crate::Pending::channel();
        p.conn.call(Call { method: "permissions.answer".into(), payload: json!({ "id": "p1" }), reply, overlay: None });
        let (id, _) = p.asked("permissions.answer");
        p.ok(id, json!({}));
        assert_eq!(answer.take(), Some(Ok(json!({}))));
        p.asked("permissions.pending");
    }

    #[test]
    fn follows_a_thread_across_drops_and_pages_it() {
        let mut p = Play::new();
        let slot = Slot::default();
        p.conn.watch("t", slot.clone(), None, p.now);
        let (id, payload) = p.asked("threads.watch");
        assert_eq!(payload, json!({ "task_id": "t", "limit": 300 }));
        let item = |id: &str, text: &str| json!({ "id": id, "type": "assistant_message", "text": text });
        let snapshot = json!({ "type": "snapshot", "thread": { "id": "t" }, "seq": 7, "start": 2, "context": [0], "requests": [],
            "items": [item("m0", "0"), item("m2", "2")], "preview": { "item_id": "s", "text": "Hel" } });
        p.chunk(id, &[snapshot]);
        assert!(p.conn.show_threads());
        assert!(!p.conn.show_threads());
        let view = slot.get();
        assert_eq!((view.revision, view.loaded, view.older, view.preview.as_deref()), (1, true, true, Some("Hel")));
        assert_eq!(view.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["m2"], "without the context");

        p.conn.load_older("t");
        p.conn.load_older("t");
        let (page, payload) = p.asked("threads.page");
        assert_eq!(payload, json!({ "task_id": "t", "before": 2, "limit": 200 }));
        p.conn.show_threads();
        assert!(slot.get().loading_older);
        p.ok(page, json!({ "thread_id": "t", "start": 0, "context": [], "items": [item("m0", "0"), item("m1", "1")], "requests": [], "seq": 7 }));
        p.conn.show_threads();
        let view = slot.get();
        assert_eq!((view.items.len(), view.older, view.loading_older), (3, false, false));

        p.reconnect();
        let (id, payload) = p.asked("threads.watch");
        assert_eq!(payload["since"], 7);
        p.chunk(id, &[json!({ "type": "item.added", "thread_id": "t", "seq": 8, "item": item("m3", "Hello") })]);
        p.conn.show_threads();
        assert_eq!((slot.get().items.len(), &slot.get().preview), (4, &None));

        p.fail(id, json!({ "_tag": "NotFound", "what": "task", "id": "t" }));
        p.conn.show_threads();
        assert_eq!(slot.get().failed.as_deref(), Some("This task isn't on its host any more."));
        assert_eq!(slot.get().items.len(), 4);
        p.now += Duration::from_secs(60);
        assert!(!p.sent().iter().any(|(_, m, _)| m == "threads.watch"));
        assert_eq!(p.conn.unwatch("t").map(|s| s.seq), Some(8));
    }

    #[test]
    fn stops_a_thread_nobody_watches() {
        let mut p = Play::new();
        p.conn.watch("t", Slot::default(), None, p.now);
        let (id, _) = p.asked("threads.watch");
        assert_eq!(p.conn.unwatch("t"), None);
        assert_eq!(p.sent(), [(id, "Interrupt".into(), Value::Null)]);
        p.chunk(id, &[json!({ "type": "snapshot" })]);
        assert!(p.sent().is_empty());
    }

    #[test]
    fn fails_calls_in_flight_and_survives_nonsense() {
        let mut p = Play::new();
        let (reply, mut answer) = crate::Pending::channel();
        p.conn.call(Call { method: "tasks.get".into(), payload: Value::Null, reply, overlay: Some(3) });
        for odd in [
            json!(null),
            json!([1]),
            json!({ "_tag": "Chunk" }),
            json!({ "_tag": "Exit", "requestId": 99 }),
            json!({ "_tag": "New" }),
            json!({ "_tag": "Pong" }),
        ] {
            p.conn.frame(odd, p.now, &mut p.out).unwrap();
        }
        assert!(p.conn.frame(json!({ "_tag": "Defect", "defect": "x" }), p.now, &mut p.out).is_err());
        p.conn.closed("the host broke off", p.now, &mut p.out);
        let error = answer.take().unwrap().unwrap_err();
        assert_eq!((error.tag.as_str(), error.text.contains("secret")), ("Offline", false));
        assert_eq!(p.out.settled, [3]);
    }

    #[test]
    fn passes_on_plugin_events() {
        let mut p = Play::new();
        let (id, _) = p.asked("board.watch");
        p.greet(id, "boot-1", 1);
        let event = |seq: u64| json!({ "type": "plugin", "plugin": "docs", "reload": true, "data": 1, "seq": seq });
        p.chunk(id, &[snapshot(4, &[]), event(4), event(5)]);
        assert_eq!(p.out.plugins, [("host-a".to_owned(), event(5))]);
    }
}
