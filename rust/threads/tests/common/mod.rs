//! What the threads tests share: a board in memory, tasks on it, and events written as the TypeScript tests write
//! them (JSON).

#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use huntaway_platform::db::Db;
use huntaway_platform::events::Events;
use huntaway_protocol::thread::{Item, SavedEvent, ThreadRequest};
use huntaway_threads::NewEvent;
use huntaway_threads::model::{ItemMetas, WriteNo};
use huntaway_threads::store;
use serde_json::{Value, json};

pub const AT: &str = "2026-11-12T00:00:00.000Z";

static TASKS: AtomicU64 = AtomicU64::new(0);

pub fn db() -> Arc<Db> {
    Arc::new(Db::memory(Arc::new(Events::new())))
}

/// A task in profile `p` (made the first time).
pub fn new_task(db: &Db) -> String {
    let id = format!("task-{}", TASKS.fetch_add(1, Ordering::Relaxed));
    db.tx(|tx| -> rusqlite::Result<()> {
        tx.execute(
            "INSERT OR IGNORE INTO profiles (id, name, created_at) VALUES ('p', 'p', ?1)",
            [AT],
        )?;
        tx.execute(
            "INSERT INTO tasks (id, profile_id, title, status, running, last_activity_at, created_at, updated_at)
             VALUES (?1, 'p', 'A task', 'in_progress', 0, ?2, ?2, ?2)",
            [&id, AT],
        )?;
        Ok(())
    })
    .unwrap();
    id
}

pub fn item(v: Value) -> Item {
    serde_json::from_value(v).unwrap()
}

pub fn request(v: Value) -> ThreadRequest {
    serde_json::from_value(v).unwrap()
}

pub fn event(v: Value) -> NewEvent {
    serde_json::from_value(v).unwrap()
}

pub fn added(v: Value) -> NewEvent {
    NewEvent::added(item(v))
}

pub fn note(id: &str) -> NewEvent {
    added(json!({"id": id, "type": "notice", "level": "info", "text": id}))
}

pub fn notices(n: usize, from: usize) -> Vec<NewEvent> {
    (from..from + n)
        .map(|i| added(json!({"id": format!("n{i}"), "type": "notice", "level": "info", "text": i.to_string()})))
        .collect()
}

/// Appends in a transaction of its own.
pub fn append_at(
    db: &Db,
    task: &str,
    events: Vec<NewEvent>,
    at: &str,
    write_no: Option<WriteNo>,
    metas: ItemMetas,
) -> Vec<SavedEvent> {
    db.tx(|tx| store::append(tx, task, events, at, write_no, &metas))
        .unwrap()
}

pub fn append(db: &Db, task: &str, events: Vec<NewEvent>) -> Vec<SavedEvent> {
    append_at(db, task, events, AT, None, ItemMetas::new())
}

pub fn rows(db: &Db, table: &str, task: &str) -> i64 {
    db.read(|c| {
        c.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE task_id = ?1"),
            [task],
            |r| r.get(0),
        )
    })
    .unwrap()
}

pub fn ids<T>(list: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
    list.iter().map(|x| id(x).to_owned()).collect()
}

pub fn to_json(v: &impl serde::Serialize) -> Value {
    serde_json::to_value(v).unwrap()
}
