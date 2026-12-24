//! A socket of its own to a host, opened with a ticket the host gives for it: a terminal's, or a task's browser's
//! (`hostSocketUrl` in packages/client/src/session/sessions.ts). Each has a thread that ends with it.

use std::io::Read;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, poll};
use serde_json::{Value, json};
use tungstenite::Message;

use crate::Wake;
use crate::engine::{Bell, Caller, said, waits};
use crate::socket::{Ws, websocket};

const OPEN: Duration = Duration::from_secs(10);
/// The bell and the socket come in turns when a lot is said: this many messages at once, then what the UI says.
const AT_ONCE: usize = 64;

/// What a channel is opened with.
#[derive(Clone, Debug, PartialEq)]
pub struct Door {
    /// The call that gives the ticket, and what it takes. Without a method, the payload is a ticket that was given.
    pub method: &'static str,
    pub payload: Value,
    /// Where the ticket is used: `/api/terminal/`.
    pub path: &'static str,
    /// What goes with it (`?cols=80&rows=24`). A relayed host never gets it: the hub's own ticket is all that is said.
    pub search: String,
}

/// What a channel brought.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    Open,
    Text(String),
    Bytes(Vec<u8>),
    /// The last of it. Without a code it never opened, or was lost.
    Closed {
        code: Option<u16>,
        why: String,
    },
}

/// What is said over a channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Text(String),
    Bytes(Vec<u8>),
}

/// The UI's side. Dropping it closes the socket.
pub struct Channel {
    heard: Receiver<Heard>,
    say: Option<Sender<Said>>,
    bell: Option<Bell>,
}

impl Channel {
    pub(crate) fn open(caller: Caller, host: &str, door: Door, wake: Wake) -> Self {
        let (tell, heard) = channel();
        let (say, asked) = channel();
        let host = host.to_owned();
        let failed = tell.clone();
        let started = UnixStream::pair().and_then(|(ring, hear)| {
            ring.set_nonblocking(true)?;
            hear.set_nonblocking(true)?;
            let line = move || {
                let tell = |what| {
                    let there = tell.send(what).is_ok();
                    wake();
                    there
                };
                let (code, why) = match connect(&caller, &host, door) {
                    Ok(ws) if tell(Heard::Open) => carry(ws, &asked, &hear, &tell),
                    Ok(_) => return,
                    Err(why) => (None, why),
                };
                tell(Heard::Closed { code, why });
            };
            std::thread::Builder::new().name("huntaway-channel".into()).spawn(line)?;
            Ok(Bell::new(ring))
        });
        if let Err(e) = &started {
            let _to_itself = failed.send(Heard::Closed { code: None, why: e.to_string() });
        }
        Self { heard, say: Some(say), bell: started.ok() }
    }

    /// A channel to nowhere, and what is at its other end.
    pub(crate) fn fake(host: &str, door: Door) -> (Self, Peer) {
        let (tell, heard) = channel();
        let (say, asked) = channel();
        (Self { heard, say: Some(say), bell: None }, Peer { host: host.into(), door, tell, asked })
    }

    /// The next thing it brought.
    pub fn take(&self) -> Option<Heard> {
        self.heard.try_recv().ok()
    }

    pub fn say(&self, what: Said) {
        if self.say.as_ref().is_some_and(|say| say.send(what).is_ok())
            && let Some(bell) = &self.bell
        {
            bell.ring();
        }
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.say = None;
        if let Some(bell) = &self.bell {
            bell.ring();
        }
    }
}

/// The other end of a fake client's channel ([`crate::Client::peers`]).
pub struct Peer {
    pub host: String,
    pub door: Door,
    tell: Sender<Heard>,
    asked: Receiver<Said>,
}

impl Peer {
    pub fn tell(&self, what: Heard) {
        let _gone = self.tell.send(what);
    }

    /// What the app has said since the last time.
    pub fn said(&self) -> Vec<Said> {
        self.asked.try_iter().collect()
    }

    /// The app has let go of it, and all it said was taken.
    pub fn is_left(&self) -> bool {
        matches!(self.asked.try_recv(), Err(TryRecvError::Disconnected))
    }
}

/// The other ends of a fake client's channels, until somebody takes them.
pub(crate) type Peers = Mutex<Vec<Peer>>;

/// Gets the ticket, and one for the hub's relay when the host isn't the hub itself, and opens the socket.
fn connect(caller: &Caller, host: &str, door: Door) -> Result<Ws, String> {
    let ticket = |answer: Value| answer.get("ticket").and_then(Value::as_str).map(str::to_owned).ok_or("the host gave no ticket");
    let given = match door.payload {
        Value::String(given) if door.method.is_empty() => given,
        payload => ticket(caller.call(Some(host), door.method, payload, None).wait().map_err(|e| e.text)?)?,
    };
    let path = format!("{}{given}", door.path);
    let local = caller.local_host();
    if local.is_none_or(|local| local == host) {
        return websocket(caller.url(), &format!("{path}{}", door.search), OPEN);
    }
    let relay = ticket(caller.call(None, "hub.hosts.openRelay", json!({ "host_id": host, "path": path }), None).wait().map_err(|e| e.text)?)?;
    websocket(caller.url(), &format!("/api/relay/{relay}"), OPEN)
}

/// Carries what is said both ways until one side ends it. Answers how it ended.
fn carry(mut ws: Ws, asked: &Receiver<Said>, hear: &UnixStream, tell: &impl Fn(Heard) -> bool) -> (Option<u16>, String) {
    if let Err(e) = ws.get_ref().tcp().set_nonblocking(true) {
        return (None, e.to_string());
    }
    loop {
        let mut more = false;
        for turn in 0..AT_ONCE {
            let heard = match ws.read() {
                Ok(Message::Text(text)) => Heard::Text(text.as_str().to_owned()),
                Ok(Message::Binary(bytes)) => Heard::Bytes(bytes.to_vec()),
                Ok(Message::Close(end)) => {
                    // Its own goodbye is waiting to be written.
                    let _gone = ws.flush();
                    return end.map_or((None, String::new()), |end| (Some(end.code.into()), end.reason.as_str().to_owned()));
                }
                Ok(_) => continue,
                Err(e) if waits(&e) => break,
                Err(e) => return (None, said(&e)),
            };
            if !tell(heard) {
                let _gone = ws.close(None).and_then(|()| ws.flush());
                return (None, String::new());
            }
            more = turn + 1 == AT_ONCE;
        }
        let mut written = Ok(());
        loop {
            match asked.try_recv() {
                Ok(Said::Text(text)) => written = ws.write(Message::text(text)),
                Ok(Said::Bytes(bytes)) => written = ws.write(Message::binary(bytes)),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    let _gone = ws.close(None).and_then(|()| ws.flush());
                    return (None, String::new());
                }
            }
            match &written {
                Err(e) if !waits(e) => break,
                _ => {}
            }
        }
        let blocked = match written.and_then(|()| ws.flush()) {
            Ok(()) => false,
            Err(e) if waits(&e) => true,
            Err(e) => return (None, said(&e)),
        };
        if more {
            continue;
        }
        let ready = if blocked { PollFlags::IN | PollFlags::OUT } else { PollFlags::IN };
        let mut fds = [PollFd::new(hear, PollFlags::IN), PollFd::new(ws.get_ref().tcp(), ready)];
        if let Err(e) = poll(&mut fds, None)
            && e != rustix::io::Errno::INTR
        {
            return (None, e.to_string());
        }
        let mut rung = [0; 64];
        while (&*hear).read(&mut rung).is_ok_and(|n| n == rung.len()) {}
    }
}
