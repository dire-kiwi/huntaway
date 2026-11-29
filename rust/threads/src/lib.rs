//! A task's thread (apps/server/src/threads; docs/plan/07-agents.md, Threads; HE-141, R3.2): the thread tables, the
//! board's writes and the agents', watching a thread and paging back through it, and the board's readers of it.
//!
//! - [`model`]: write numbers, `legacy:<n>` ids, [`model::ItemMeta`] (what the board knows of an item beside it).
//! - [`store`]: the thread tables as items, requests and a day's log (`ThreadStore.ts`), on a caller's connection or
//!   transaction; the statements are `huntaway_store::rows::thread`'s.
//! - [`threads::Threads`]: each write one transaction that numbers its events after the thread's last and publishes
//!   them after the commit to the thread's watchers; the reply being written (previews); `watch` and `page`
//!   (`Threads.ts`).
//! - [`readers`]: what the rest of the board reads of a thread (`ThreadReaders.ts`).
//!
//! The TypeScript plan puts threads in `huntaway-board` (docs/plan/rust/01-crates.md); that crate isn't made yet, so
//! they are a crate of their own until it is, in the same place in the dependency order (above store and platform,
//! below agents and runs).

pub mod model;
pub mod readers;
pub mod store;
pub mod threads;

use huntaway_protocol::thread::{
    Item, ItemAdded, ItemUpdated, RequestOpened, RequestResolution, RequestResolved, SavedEvent,
    ThreadRequest,
};
use indexmap::IndexMap;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

/// An event before it is numbered: what the store is given to save (`NewEvent`, a `SavedEvent` without its
/// `thread_id` and `seq`). It reads and writes as the TypeScript's object: `{"type": "item.added", "item": …}`.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // Most events add an item: boxing it would cost each an allocation.
pub enum NewEvent {
    ItemAdded {
        item: Item,
    },
    ItemUpdated {
        item_id: String,
        patch: IndexMap<String, Value>,
    },
    RequestOpened {
        request: ThreadRequest,
    },
    RequestResolved {
        request_id: String,
        resolution: RequestResolution,
    },
}

impl NewEvent {
    pub fn added(item: Item) -> NewEvent {
        NewEvent::ItemAdded { item }
    }

    pub fn updated(item_id: impl Into<String>, patch: IndexMap<String, Value>) -> NewEvent {
        NewEvent::ItemUpdated {
            item_id: item_id.into(),
            patch,
        }
    }

    pub fn opened(request: ThreadRequest) -> NewEvent {
        NewEvent::RequestOpened { request }
    }

    /// Its `type`.
    pub fn kind(&self) -> &'static str {
        match self {
            NewEvent::ItemAdded { .. } => "item.added",
            NewEvent::ItemUpdated { .. } => "item.updated",
            NewEvent::RequestOpened { .. } => "request.opened",
            NewEvent::RequestResolved { .. } => "request.resolved",
        }
    }

    /// Numbered: event `seq` of thread `thread_id`.
    pub fn saved(self, thread_id: &str, seq: i64) -> SavedEvent {
        let thread_id = thread_id.to_owned();
        match self {
            NewEvent::ItemAdded { item } => SavedEvent::ItemAdded(ItemAdded {
                r#type: Default::default(),
                thread_id,
                seq,
                item,
            }),
            NewEvent::ItemUpdated { item_id, patch } => SavedEvent::ItemUpdated(ItemUpdated {
                r#type: Default::default(),
                thread_id,
                seq,
                item_id,
                patch,
            }),
            NewEvent::RequestOpened { request } => SavedEvent::RequestOpened(RequestOpened {
                r#type: Default::default(),
                thread_id,
                seq,
                request,
            }),
            NewEvent::RequestResolved {
                request_id,
                resolution,
            } => SavedEvent::RequestResolved(RequestResolved {
                r#type: Default::default(),
                thread_id,
                seq,
                request_id,
                resolution,
            }),
        }
    }

    /// A saved event without its number and thread.
    pub fn of(saved: &SavedEvent) -> NewEvent {
        match saved {
            SavedEvent::ItemAdded(e) => NewEvent::ItemAdded {
                item: e.item.clone(),
            },
            SavedEvent::ItemUpdated(e) => NewEvent::ItemUpdated {
                item_id: e.item_id.clone(),
                patch: e.patch.clone(),
            },
            SavedEvent::RequestOpened(e) => NewEvent::RequestOpened {
                request: e.request.clone(),
            },
            SavedEvent::RequestResolved(e) => NewEvent::RequestResolved {
                request_id: e.request_id.clone(),
                resolution: e.resolution.clone(),
            },
        }
    }
}

impl Serialize for NewEvent {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut out = Map::new();
        out.insert("type".into(), Value::String(self.kind().into()));
        fn value<T: Serialize, E: serde::ser::Error>(v: &T) -> Result<Value, E> {
            serde_json::to_value(v).map_err(E::custom)
        }
        match self {
            NewEvent::ItemAdded { item } => {
                out.insert("item".into(), value(item)?);
            }
            NewEvent::ItemUpdated { item_id, patch } => {
                out.insert("item_id".into(), Value::String(item_id.clone()));
                out.insert("patch".into(), value(patch)?);
            }
            NewEvent::RequestOpened { request } => {
                out.insert("request".into(), value(request)?);
            }
            NewEvent::RequestResolved {
                request_id,
                resolution,
            } => {
                out.insert("request_id".into(), Value::String(request_id.clone()));
                out.insert("resolution".into(), value(resolution)?);
            }
        }
        Value::Object(out).serialize(s)
    }
}

impl<'de> Deserialize<'de> for NewEvent {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(d)?;
        if let Value::Object(o) = &mut value {
            o.insert("thread_id".into(), Value::String(String::new()));
            o.insert("seq".into(), Value::from(0));
        }
        let saved: SavedEvent = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(NewEvent::of(&saved))
    }
}

/// `{type: "task", task}` and the like: what a write that changes a task besides its thread tells the board. The
/// threads crate writes the task's row; the server, which has the task's wire form, publishes it.
pub trait TaskChanged: Send + Sync + 'static {
    /// Task `task`'s row was written in `tx`: publish it as the board does after a task write.
    fn changed(&self, tx: &mut huntaway_platform::db::Tx<'_>, task: &str) -> rusqlite::Result<()>;
}

/// Publishes nothing: for tests, and a server that doesn't follow tasks' cards.
pub struct NoTaskEvents;

impl TaskChanged for NoTaskEvents {
    fn changed(
        &self,
        _tx: &mut huntaway_platform::db::Tx<'_>,
        _task: &str,
    ) -> rusqlite::Result<()> {
        Ok(())
    }
}

/// A task that isn't there (`TaskNotFound`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskNotFound {
    pub id: String,
}

impl std::fmt::Display for TaskNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no task {}", self.id)
    }
}

impl std::error::Error for TaskNotFound {}
