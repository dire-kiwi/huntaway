use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use serde_json::Value;

use crate::model::{Host, Item, Profile, Project, Prompt, Request, Session, Task};

/// Called from the client's threads when something the UI shows may have changed.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A board and the token it gave this phone. `url` is its origin, with no path: `http://192.168.1.20:7879`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardLink {
    pub url: String,
    pub token: String,
}

/// Every host's board merged, as `Board` in packages/client/src/board/board.ts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    /// Goes up with every change, so a view can key a memo on it.
    pub revision: u64,
    /// The hub has sent its hosts and its own board at least once.
    pub loaded: bool,
    pub local_host_id: Option<String>,
    pub hosts: Vec<Host>,
    pub sessions: HashMap<String, Session>,
    pub profiles: Vec<Profile>,
    pub projects: Vec<Project>,
    /// By `(host id, task id)`.
    pub tasks: HashMap<(String, String), Arc<Task>>,
    pub prompts: Vec<Prompt>,
}

/// A watched thread as it is now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadView {
    pub revision: u64,
    /// False until its first snapshot.
    pub loaded: bool,
    pub failed: Option<String>,
    /// The window's items without the context items a snapshot puts before them.
    pub items: Vec<Arc<Item>>,
    pub requests: Vec<Arc<Request>>,
    /// The reply being written, not yet an item.
    pub preview: Option<String>,
    /// There are older items to load.
    pub older: bool,
    pub loading_older: bool,
}

/// A failed call, already in words for the person (`errorText` in apps/mobile/src/state/core.ts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallError {
    /// The error's `_tag`: `NotFound`, `Invalid`, `Unavailable`…, or `Offline` when it never reached the host.
    pub tag: String,
    pub text: String,
}

/// The answer to a call, taken once from the UI's poll.
#[derive(Debug)]
pub struct Pending<T>(pub(crate) Receiver<Result<T, CallError>>);

impl<T> Pending<T> {
    pub fn take(&mut self) -> Option<Result<T, CallError>> {
        match self.0.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(CallError { tag: "Offline".into(), text: "The board went away.".into() })),
        }
    }

    /// An answer that is already here, for tests and scenes.
    pub fn ready(answer: Result<T, CallError>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let _sent = tx.send(answer);
        Self(rx)
    }
}

/// What a call answers with before its caller reads it.
pub type Answer = Pending<Value>;

/// A board's client: cheap to clone, its sockets closed when the last clone goes.
#[derive(Clone)]
pub struct Client(());

/// Keeps one thread streaming until dropped.
pub struct Watch(());

impl Client {
    /// Connects to `link` and keeps reconnecting. The hub's socket carries its own calls and `board.watch`; every other
    /// connected host gets a relayed one.
    pub fn connect(_link: BoardLink, _wake: Wake) -> Self {
        todo!("client agent")
    }

    pub fn board(&self) -> Arc<Board> {
        todo!("client agent")
    }

    pub fn watch(&self, _host: &str, _task: &str) -> Watch {
        todo!("client agent")
    }

    /// Calls `method` on a host. Waits for a reconnecting socket, at most 20 seconds.
    pub fn call(&self, _host: &str, _method: &str, _payload: Value) -> Answer {
        todo!("client agent")
    }

    /// The same on the hub, whose host id need not be known yet.
    pub fn call_hub(&self, _method: &str, _payload: Value) -> Answer {
        todo!("client agent")
    }

    /// `tasks.update`, shown on the board at once and put back if the host refuses it.
    pub fn update_task(&self, _host: &str, _task: &str, _patch: Value) -> Answer {
        todo!("client agent")
    }
}

impl Watch {
    pub fn view(&self) -> Arc<ThreadView> {
        todo!("client agent")
    }

    pub fn load_older(&self) {
        todo!("client agent")
    }
}

/// A board that answered on the network (`FoundBoard` in apps/mobile/src/logic/connect.ts).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundBoard {
    pub url: String,
    pub host_id: String,
    pub version: String,
    /// Every address it answered at; `url` is the one to use.
    pub addresses: Vec<String>,
}

/// Checks that a board answers at `link` and gets this phone a token: `link.token`'s own, one paired with `pin`, or an
/// open board's. Answers the link to keep.
pub fn connect(_link: BoardLink, _pin: Option<String>, _device_name: String) -> Pending<BoardLink> {
    todo!("client agent")
}

/// A search of the phone's own /24 for boards on `port`; `extra` hosts are asked too. Dropping it ends the search.
pub struct Search(());

impl Search {
    pub fn start(_port: u16, _extra: Vec<String>, _wake: Wake) -> Self {
        todo!("client agent")
    }

    /// The boards found so far, and whether it is still looking.
    pub fn found(&self) -> (Vec<FoundBoard>, bool) {
        todo!("client agent")
    }
}
