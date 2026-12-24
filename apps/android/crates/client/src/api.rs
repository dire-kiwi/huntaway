use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use crate::channel::{Channel, Door, Peer, Peers};
use crate::engine::{Engine, Slot};
use crate::find;
use crate::model::{Config, Host, Item, Pen, Profile, Project, Prompt, Request, Session, Task, Usage};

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
    /// The projects that were taken off the board; none of their tasks are on it.
    pub archived: Vec<Project>,
    pub configs: Vec<Config>,
    pub pens: Vec<Pen>,
    /// By `(host id, task id)`.
    pub tasks: HashMap<(String, String), Arc<Task>>,
    pub prompts: Vec<Prompt>,
    pub usage: Vec<Usage>,
    /// When something that a call answers with last changed, by the host and what it is of (`learning/<subject>`).
    pub news: HashMap<(String, String), u64>,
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
    /// Those: the calls before the window that something in it belongs to.
    pub context: Vec<Arc<Item>>,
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
pub struct Pending<T>(Receiver<Result<T, CallError>>);

impl<T> Pending<T> {
    /// An answer and where to send it.
    pub fn channel() -> (Sender<Result<T, CallError>>, Self) {
        let (tx, rx) = std::sync::mpsc::channel();
        (tx, Self(rx))
    }

    pub fn take(&mut self) -> Option<Result<T, CallError>> {
        match self.0.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(CallError::offline("The board went away."))),
        }
    }

    /// The answer, waited for: for a thread that isn't the UI's.
    pub(crate) fn wait(&self) -> Result<T, CallError> {
        self.0.recv().unwrap_or_else(|_| Err(CallError::offline("The board went away.")))
    }

    /// An answer that is already here, for tests and scenes.
    pub fn ready(answer: Result<T, CallError>) -> Self {
        let (tx, pending) = Self::channel();
        let _sent = tx.send(answer);
        pending
    }
}

impl CallError {
    pub(crate) fn offline(text: impl Into<String>) -> Self {
        Self { tag: "Offline".into(), text: text.into() }
    }
}

/// What a call answers with before its caller reads it.
pub type Answer = Pending<Value>;

/// What a plugin has said on its host's board (`PluginEventState` in packages/client/src/board/hostBoard.ts).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginEvents {
    /// Its last event as the host sent it.
    pub last: Option<Arc<Value>>,
    /// The number of that event, and of the last that asked its pages to reload.
    pub seq: u64,
    pub reload: u64,
}

type OnCall = dyn Fn(&str, &str, &Value) -> Answer + Send + Sync;

/// A board's client: cheap to clone, its sockets closed when the last clone and [`Watch`] go.
#[derive(Clone)]
pub struct Client(Arc<Kind>);

enum Kind {
    Live(Engine),
    Fake { board: Arc<Board>, on_call: Box<OnCall>, threads: Mutex<HashMap<(String, String), Slot>>, peers: Peers },
}

/// Keeps one thread streaming until dropped.
pub struct Watch {
    client: Client,
    host: String,
    task: String,
    slot: Slot,
}

impl Client {
    /// Connects to `link` and keeps reconnecting. The hub's socket carries its own calls and `board.watch`; every other
    /// connected host gets a relayed one.
    pub fn connect(link: BoardLink, wake: Wake) -> Self {
        Self(Arc::new(Kind::Live(Engine::start(link, wake))))
    }

    /// A client with no server behind it, for tests and scenes: `board` never changes and `on_call` answers every call. It
    /// is given the host (`""` for the hub), the method and the payload; `update_task` reaches it as `tasks.update`.
    pub fn fake(board: Board, on_call: impl Fn(&str, &str, &Value) -> Answer + Send + Sync + 'static) -> Self {
        Self(Arc::new(Kind::Fake { board: Arc::new(board), on_call: Box::new(on_call), threads: Mutex::default(), peers: Peers::default() }))
    }

    /// What [`Client::watch`] shows of a fake client's thread from now on, its revision set here.
    pub fn set_thread(&self, host: &str, task: &str, view: ThreadView) {
        if let Kind::Fake { threads, .. } = &*self.0 {
            let slot = fake_slot(threads, host, task);
            let revision = slot.get().revision + 1;
            slot.set(ThreadView { revision, ..view });
        }
    }

    pub fn board(&self) -> Arc<Board> {
        match &*self.0 {
            Kind::Live(engine) => engine.board(),
            Kind::Fake { board, .. } => board.clone(),
        }
    }

    /// A plugin's last events on a host; nothing if there was none since the client connected.
    pub fn plugin_events(&self, host: &str, plugin: &str) -> PluginEvents {
        match &*self.0 {
            Kind::Live(engine) => engine.plugin_events(host, plugin),
            Kind::Fake { .. } => PluginEvents::default(),
        }
    }

    pub fn watch(&self, host: &str, task: &str) -> Watch {
        let slot = match &*self.0 {
            Kind::Live(engine) => engine.watch(host, task),
            Kind::Fake { threads, .. } => fake_slot(threads, host, task),
        };
        Watch { client: self.clone(), host: host.into(), task: task.into(), slot }
    }

    /// Calls `method` on a host. Waits for a reconnecting socket, at most 20 seconds. A method without a payload takes
    /// [`Value::Null`].
    pub fn call(&self, host: &str, method: &str, payload: Value) -> Answer {
        match &*self.0 {
            Kind::Live(engine) => engine.caller().call(Some(host), method, payload, None),
            Kind::Fake { on_call, .. } => on_call(host, method, &payload),
        }
    }

    /// The same on the hub, whose host id need not be known yet.
    pub fn call_hub(&self, method: &str, payload: Value) -> Answer {
        match &*self.0 {
            Kind::Live(engine) => engine.caller().call(None, method, payload, None),
            Kind::Fake { on_call, .. } => on_call("", method, &payload),
        }
    }

    /// Opens a socket of its own to `host`, which tells `wake` whenever it brought something.
    pub fn channel(&self, host: &str, door: Door, wake: Wake) -> Channel {
        match &*self.0 {
            Kind::Live(engine) => Channel::open(engine.caller().clone(), host, door, wake),
            Kind::Fake { peers, .. } => {
                let (channel, peer) = Channel::fake(host, door);
                peers.lock().unwrap_or_else(PoisonError::into_inner).push(peer);
                channel
            }
        }
    }

    /// The other ends of the channels a fake client has opened since the last time.
    pub fn peers(&self) -> Vec<Peer> {
        match &*self.0 {
            Kind::Live(_) => Vec::new(),
            Kind::Fake { peers, .. } => std::mem::take(&mut *peers.lock().unwrap_or_else(PoisonError::into_inner)),
        }
    }

    /// `tasks.update`, shown on the board at once and put back if the host refuses it.
    pub fn update_task(&self, host: &str, task: &str, patch: Value) -> Answer {
        let payload = json!({ "id": task, "patch": patch });
        match &*self.0 {
            Kind::Live(engine) => engine.caller().call(Some(host), "tasks.update", payload, Some((task.into(), patch))),
            Kind::Fake { on_call, .. } => on_call(host, "tasks.update", &payload),
        }
    }
}

fn fake_slot(threads: &Mutex<HashMap<(String, String), Slot>>, host: &str, task: &str) -> Slot {
    threads.lock().unwrap_or_else(PoisonError::into_inner).entry((host.into(), task.into())).or_default().clone()
}

impl Watch {
    pub fn view(&self) -> Arc<ThreadView> {
        self.slot.get()
    }

    /// Loads a page of older items into the view. A fake client is told of it as a `threads.page` call.
    pub fn load_older(&self) {
        match &*self.client.0 {
            Kind::Live(engine) => engine.load_older(&self.host, &self.task),
            Kind::Fake { on_call, .. } => drop(on_call(&self.host, "threads.page", &json!({ "task_id": self.task }))),
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Kind::Live(engine) = &*self.client.0 {
            engine.unwatch(&self.host, &self.task);
        }
    }
}

/// A board that answered on the network (`FoundBoard` in apps/mobile/src/logic/connect.ts).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundBoard {
    pub url: String,
    pub name: String,
    pub host_id: String,
    /// It pairs phones by PIN.
    pub pairs: bool,
}

/// Checks that a board answers at `link` and gets this phone a token: `link.token`'s own, one paired with `pin`, or an
/// open board's. Answers the link to keep; an error's text is the whole sentence to show.
pub fn connect(link: BoardLink, pin: Option<String>, device_name: String) -> Pending<BoardLink> {
    find::connect(link, pin, device_name)
}

/// A search of the phone's own /24 for boards on `port`; `extra` hosts are asked too. Dropping it ends the search.
pub struct Search(Arc<find::Finding>);

impl Search {
    pub fn start(port: u16, extra: Vec<String>, wake: Wake) -> Self {
        Self(find::search(port, &extra, wake))
    }

    /// The boards found so far, and whether it is still looking.
    pub fn found(&self) -> (Vec<FoundBoard>, bool) {
        self.0.found()
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.0.stop();
    }
}
