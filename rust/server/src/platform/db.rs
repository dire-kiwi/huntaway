//! The database (docs/plan/04-database.md): one connection in WAL, used by one piece of work at a time. What a piece of
//! work changes, it also says: its events and changes go out once it is committed, in the order the commits were made.

use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use rusqlite::{Connection, TransactionBehavior};
use serde_json::Value;

use super::changes::{Change, Changes};
use super::events::Events;
use crate::error::Res;
use crate::telemetry;
use crate::threads::live::Live;

pub struct Db {
    connection: Mutex<Connection>,
}

/// A piece of work on the database: a connection inside a transaction, and what to tell when it is committed.
pub struct Tx<'a> {
    connection: &'a Connection,
    events: RefCell<Vec<Value>>,
    changes: RefCell<Vec<Change>>,
    said: RefCell<Vec<(String, Vec<Value>)>>,
    /// Where telemetry goes from here: nowhere when this only reads.
    telemetry: Option<&'a telemetry::State>,
}

/// Who is told of what was committed.
pub struct Told<'a> {
    pub events: &'a Events,
    pub changes: &'a Changes,
    pub live: &'a Live,
    pub telemetry: &'a telemetry::State,
}

impl Deref for Tx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.connection
    }
}

impl Tx<'_> {
    /// Sends an event of the board (`BoardEvent`, without its `seq`) to everyone watching, once this is committed.
    pub fn emit(&self, event: Value) {
        self.events.borrow_mut().push(event);
    }

    /// Hands a change to the board's reactions (`lifecycle`), once this is committed.
    pub fn change(&self, change: Change) {
        self.changes.borrow_mut().push(change);
    }

    /// Tells who watches this thread of its new events, once they are committed.
    pub fn say(&self, task: &str, events: &[Value]) {
        self.said.borrow_mut().push((task.to_owned(), events.to_vec()));
    }

    pub fn telemetry(&self) -> Option<&telemetry::State> {
        self.telemetry
    }

    fn over<'a>(connection: &'a Connection, telemetry: Option<&'a telemetry::State>) -> Tx<'a> {
        Tx { connection, events: RefCell::default(), changes: RefCell::default(), said: RefCell::default(), telemetry }
    }
}

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Says so when work on the database is started inside other work on it, which would wait for itself.
struct Alone;
impl Alone {
    fn enter() -> Self {
        assert!(!BUSY.replace(true), "work on the database inside other work on it");
        Self
    }
}
impl Drop for Alone {
    fn drop(&mut self) {
        BUSY.set(false);
    }
}

impl Db {
    pub fn open(file: &Path) -> rusqlite::Result<Self> {
        Self::over(Connection::open(file)?)
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::over(Connection::open_in_memory()?)
    }

    fn over(connection: Connection) -> rusqlite::Result<Self> {
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "journal_size_limit", 33_554_432)?;
        connection.set_prepared_statement_cache_capacity(256);
        Ok(Self { connection: Mutex::new(connection) })
    }

    /// The connection itself, outside a transaction: for the migrations and the backup.
    pub fn raw<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        let _alone = Alone::enter();
        f(&self.connection.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn tx<T>(&self, told: &Told<'_>, f: impl FnOnce(&Tx<'_>) -> Res<T>) -> Res<T> {
        let _alone = Alone::enter();
        let mut connection = self.connection.lock().unwrap_or_else(PoisonError::into_inner);
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let tx = Tx::over(&transaction, Some(told.telemetry));
        let done = f(&tx)?;
        let Tx { events, changes, said, .. } = tx;
        transaction.commit()?;
        // Still holding the connection, so that no later commit is told first.
        for event in events.into_inner() {
            told.events.publish(event);
        }
        for (task, events) in said.into_inner() {
            told.live.saved(&task, &events);
        }
        for change in changes.into_inner() {
            told.changes.offer(change);
        }
        Ok(done)
    }

    pub fn read<T>(&self, f: impl FnOnce(&Tx<'_>) -> Res<T>) -> Res<T> {
        let _alone = Alone::enter();
        let mut connection = self.connection.lock().unwrap_or_else(PoisonError::into_inner);
        let transaction = connection.transaction()?;
        f(&Tx::over(&transaction, None))
    }
}
