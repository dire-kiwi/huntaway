//! The language servers behind the editors of a guide: each runs on the subject's host, and is talked with over a socket
//! of its own (`Session` in apps/web/src/components/learning/guide/MonacoEditor.tsx).

use std::collections::HashMap;
use std::time::Duration;

use huntaway_client::logic::learning::editors::server_for;
use huntaway_client::logic::learning::lsp::{Event, PING, Problem, Talk, Ticket};
use huntaway_client::{Channel, Door, Heard, Said};
use rune::tok::TextStyle;
use rune::{El, Tx, row, text};
use serde::Deserialize;
use serde_json::json;

use super::editor;
use crate::state::State;
use crate::theme;
use crate::ui;

const RETRIES: u32 = 4;
/// How long a connection has to hold for the next loss to count as the first.
const HOLDS: i64 = 10_000;
/// The host ends one that is silent for two minutes.
const PINGS: i64 = 20_000;
/// How long one stays after the last editor that used it is gone.
const LINGERS: i64 = 45_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    /// By its name.
    Ready(String),
    /// The host has none for the language, and why.
    None(String),
    Closed(String),
}

struct Session {
    /// The server, and one of the languages that it reads.
    id: &'static str,
    language: String,
    status: Status,
    /// Counts its connections: an answer to an earlier one is no answer.
    turn: u64,
    ticket: Option<Ticket>,
    channel: Option<Channel>,
    talk: Option<Talk>,
    retries: u32,
    connect_at: Option<i64>,
    holds_at: Option<i64>,
    ping_at: i64,
    unused_at: Option<i64>,
    problems: HashMap<String, Vec<Problem>>,
}

/// Whose files the servers read.
type Of = (String, String);

#[derive(Default)]
pub struct Ui {
    of: Of,
    sessions: Vec<Session>,
    turns: u64,
}

/// A file that an editor shows.
pub struct Shown {
    pub uri: String,
    pub language: String,
    pub text: String,
}

/// What is asked of a name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Hover,
    Definition,
    Offers,
}

impl Session {
    fn new(id: &'static str, language: &str, now: i64) -> Self {
        Self {
            id,
            language: language.to_owned(),
            status: Status::Connecting,
            turn: 0,
            ticket: None,
            channel: None,
            talk: None,
            retries: 0,
            connect_at: Some(now),
            holds_at: None,
            ping_at: 0,
            unused_at: None,
            problems: HashMap::new(),
        }
    }

    fn lost(&mut self, why: String, now: i64) {
        (self.channel, self.talk, self.ticket, self.holds_at) = (None, None, None, None);
        self.problems.clear();
        if self.retries >= RETRIES {
            self.status = Status::Closed(why);
            return;
        }
        self.retries += 1;
        self.status = Status::Connecting;
        self.connect_at = Some(now + (500_i64 << self.retries).min(8000));
    }

    /// Reads what came since the last poll.
    fn hear(&mut self, now: i64, events: &mut Vec<Event>) -> bool {
        let mut changed = false;
        while let Some(heard) = self.channel.as_ref().and_then(Channel::take) {
            changed = true;
            match heard {
                Heard::Open => {
                    let ticket = self.ticket.clone().unwrap_or_default();
                    self.status = Status::Ready(ticket.name.clone());
                    self.talk = Some(Talk::new(ticket));
                    (self.holds_at, self.ping_at) = (Some(now + HOLDS), now + PINGS);
                }
                Heard::Text(said) => match self.talk.as_mut().and_then(|talk| talk.hear(&said)) {
                    Some(Event::Problems(uri, all)) => {
                        self.problems.insert(uri, all);
                    }
                    Some(event) => events.push(event),
                    None => {}
                },
                Heard::Bytes(_) => {}
                Heard::Closed { why, .. } => {
                    let why = if why.is_empty() { "The language server's connection closed".to_owned() } else { why };
                    self.lost(why, now);
                }
            }
        }
        changed
    }

    /// Says what changed in the files that are shown, and what was asked.
    fn say(&mut self, shown: &[&Shown], now: i64) {
        let (Some(channel), Some(talk)) = (&self.channel, &mut self.talk) else { return };
        for uri in talk.shown() {
            if !shown.iter().any(|f| f.uri == uri) {
                talk.close(&uri);
                self.problems.remove(&uri);
            }
        }
        for file in shown {
            talk.show(&file.uri, &file.text);
        }
        while let Some(said) = talk.says() {
            channel.say(Said::Text(said));
        }
        if self.ping_at <= now {
            channel.say(Said::Text(PING.to_owned()));
            self.ping_at = now + PINGS;
        }
    }

    /// When there is something to do for it again, without anything being heard.
    fn next(&self) -> Option<i64> {
        let pings = self.talk.is_some().then_some(self.ping_at);
        [self.connect_at, self.holds_at, pings, self.unused_at.map(|at| at + LINGERS)].into_iter().flatten().min()
    }
}

/// Connects the servers of the files that are shown, and tells the editors what they said.
pub fn follow(s: &mut State, now: i64, tx: &mut Tx) -> bool {
    let shown = editor::shown(s);
    if s.learn.servers.sessions.is_empty() && shown.is_none() {
        return false;
    }
    let (of, files) = shown.unwrap_or_else(|| (s.learn.servers.of.clone(), Vec::new()));
    if s.learn.servers.of != of {
        (s.learn.servers.sessions, s.learn.servers.of) = (Vec::new(), of.clone());
    }
    for file in &files {
        if let Some(id) = server_for(&file.language)
            && !s.learn.servers.sessions.iter().any(|x| x.id == id)
        {
            s.learn.servers.sessions.push(Session::new(id, &file.language, now));
        }
    }
    let mut sessions = std::mem::take(&mut s.learn.servers.sessions);
    let (mut changed, mut events) = (false, Vec::new());
    for session in &mut sessions {
        let own: Vec<&Shown> = files.iter().filter(|f| server_for(&f.language) == Some(session.id)).collect();
        session.unused_at = if own.is_empty() { session.unused_at.or(Some(now)) } else { None };
        if session.holds_at.is_some_and(|at| at <= now) {
            (session.holds_at, session.retries) = (None, 0);
        }
        changed |= session.hear(now, &mut events);
        if session.connect_at.is_some_and(|at| at <= now) {
            session.connect_at = None;
            connect(s, session, &of);
        }
        session.say(&own, now);
    }
    let had = sessions.len();
    sessions.retain(|x| x.unused_at.is_none_or(|at| now - at < LINGERS) && !(x.unused_at.is_some() && x.talk.is_none()));
    changed |= sessions.len() != had;
    if let Some(at) = sessions.iter().filter_map(Session::next).min() {
        tx.wake_after(Duration::from_millis((at - now).max(1).unsigned_abs()));
    }
    s.learn.servers.sessions = sessions;
    for event in events {
        editor::heard(s, event, tx);
    }
    changed
}

/// Asks the host for a way to the server, and goes there.
fn connect(s: &mut State, session: &mut Session, (host, subject): &Of) {
    let Some(client) = s.client.clone() else { return };
    s.learn.servers.turns += 1;
    session.turn = s.learn.servers.turns;
    session.status = Status::Connecting;
    let (turn, host, wake) = (session.turn, host.clone(), s.wake());
    let answer = client.call(&host, "learning.languageServer", json!({ "id": subject, "language": session.language }));
    s.when(answer, move |s, answer, _| {
        let Some(session) = s.learn.servers.sessions.iter_mut().find(|x| x.turn == turn) else { return };
        match answer {
            Ok(given) => {
                let ticket = Ticket::deserialize(&given).unwrap_or_default();
                let door = Door { method: "", payload: ticket.ticket.as_str().into(), path: "/api/lsp/", search: String::new() };
                session.channel = Some(client.channel(&host, door, wake));
                session.ticket = Some(ticket);
            }
            Err(why) if why.tag == "Unavailable" => session.status = Status::None(why.text),
            Err(why) => session.lost(why.text, crate::now()),
        }
    });
}

/// Asks about the name at `byte`. The answer goes to the editor with the number this gives.
pub fn ask(s: &mut State, language: &str, uri: &str, now: &str, byte: usize, what: Ask) -> Option<u64> {
    let session = s.learn.servers.sessions.iter_mut().find(|x| Some(x.id) == server_for(language))?;
    let talk = session.talk.as_mut()?;
    // It is asked of the text as it is, which may have changed since the last poll.
    talk.show(uri, now);
    match what {
        Ask::Hover => talk.hover(uri, byte),
        Ask::Definition => talk.definition(uri, byte),
        Ask::Offers => talk.completion(uri, byte),
    }
}

/// What is wrong with the file at `uri`.
pub fn problems<'a>(s: &'a State, uri: &str) -> &'a [Problem] {
    s.learn.servers.sessions.iter().find_map(|x| x.problems.get(uri)).map_or(&[], Vec::as_slice)
}

/// The address of a file of the subject's, once there is a server that has one for it.
pub fn status_of<'a>(s: &'a State, language: &str) -> Option<&'a Status> {
    s.learn.servers.sessions.iter().find(|x| Some(x.id) == server_for(language)).map(|x| &x.status)
}

/// How the server of a language is, in the head of an editor.
pub fn status(s: &State, key: &str, language: &str) -> Option<El> {
    let small = |said: String| text(said).font(TextStyle::new(10.5, 400.0)).color(theme::faint());
    let line = |mark: El, said: String| row().key("server").items_center().gap(4.0).child(mark).child(small(said));
    Some(match status_of(s, language)? {
        Status::Ready(name) => {
            line(ui::dot(6.0, theme::green()), name.clone()).help(format!("{name} is running on the host: hover a name, or Ctrl+click it for its definition"))
        }
        Status::Connecting => line(ui::spinner(10.0, theme::faint()), "language server".to_owned()).help("Starting the language server on the host"),
        Status::None(why) => small("no language server".to_owned()).key("server").help(why.clone()),
        Status::Closed(why) => {
            let of = server_for(language);
            let said = small("language server stopped".to_owned()).color(theme::amber_ink());
            ui::tap(format!("{key}/server"), "language server stopped").help(format!("{why}. Click to start it again.")).child(said).on_press(
                move |s: &mut State| {
                    if let Some(session) = s.learn.servers.sessions.iter_mut().find(|x| Some(x.id) == of) {
                        (session.retries, session.connect_at, session.status) = (0, Some(0), Status::Connecting);
                    }
                },
            )
        }
    })
}
