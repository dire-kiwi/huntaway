//! The board's database as the services use it (apps/server/src/platform/Db.ts): one writer connection, which every
//! transaction takes in turn, and read-only connections beside it for reads, over the file `huntaway-store` opens and
//! migrates.
//!
//! [`Db::tx`] is one `BEGIN IMMEDIATE` transaction: a closure over a [`Tx`], run on the calling thread, with no
//! `await` inside (the plan's rule: database statements and pure code only, no process, network, file system or
//! sleep). Events it emits ([`Tx::emit`]) are published after it commits, in commit order, and none if it rolls back;
//! [`Tx::after_commit`] runs anything else then (offering a `Change`, say). A nested transaction is a savepoint
//! ([`Tx::savepoint`]): its rollback undoes its own statements and drops its own events. Calling [`Db::tx`] inside a
//! transaction is a bug and panics, rather than waiting for itself.
//!
//! An SQL error from our own database is a defect in the TypeScript: here it is a `rusqlite::Error` the caller's error
//! type takes (`E: From<rusqlite::Error>`).

use std::cell::Cell;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use huntaway_store::datadir::DataDir;
use huntaway_store::{MIGRATIONS, MigrateOptions, StartupStep};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::Value;

use crate::StartupError;
use crate::events::{Events, Fields};

/// How many idle read connections are kept.
const READERS: usize = 4;

thread_local! {
    /// Whether this thread is inside `Db::tx`, which would wait for itself if it began another.
    static IN_TX: Cell<bool> = const { Cell::new(false) };
}

pub struct Db {
    writer: Mutex<Connection>,
    /// The file, for read connections; None for a database in memory, whose reads use the writer.
    path: Option<PathBuf>,
    readers: Mutex<Vec<Connection>>,
    events: Arc<Events>,
    /// R7.11: the host's telemetry, once the composition root has made it (none in tests that don't): every area
    /// holds the database, so this is how an area sends its rows (`db.telemetry()`), outside its transactions.
    telemetry: std::sync::OnceLock<Arc<crate::telemetry::Telemetry>>,
}

/// Whether this thread is inside `Db::tx` (telemetry's rows, written in transactions of their own, are dropped there
/// rather than waiting for it).
pub fn in_tx() -> bool {
    IN_TX.with(Cell::get)
}

/// What runs after a commit.
enum After {
    Event(String, Fields),
    Run(Box<dyn FnOnce() + Send>),
}

/// A transaction in progress: the connection (it derefs to one), and what is published once it commits.
pub struct Tx<'c> {
    conn: &'c Connection,
    depth: usize,
    after: Vec<After>,
}

impl Deref for Tx<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl Tx<'_> {
    /// Publishes an event of `kind` with `fields` after the commit (`Events.emit` inside `Db.tx`).
    pub fn emit(&mut self, kind: &str, fields: impl IntoIterator<Item = (String, Value)>) {
        self.after
            .push(After::Event(kind.to_owned(), fields.into_iter().collect()));
    }

    /// Runs `f` after the commit, after the transaction's events are published; never if it rolls back.
    pub fn after_commit(&mut self, f: impl FnOnce() + Send + 'static) {
        self.after.push(After::Run(Box::new(f)));
    }

    /// A nested transaction (a savepoint): what `f` does is undone, its events and hooks dropped, if it fails; the
    /// outer transaction goes on either way.
    pub fn savepoint<A, E: From<rusqlite::Error>>(
        &mut self,
        f: impl FnOnce(&mut Tx<'_>) -> Result<A, E>,
    ) -> Result<A, E> {
        let name = format!("huntaway_{}", self.depth);
        let mark = self.after.len();
        self.conn.execute_batch(&format!("SAVEPOINT {name}"))?;
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        match result {
            Ok(a) => {
                self.conn.execute_batch(&format!("RELEASE {name}"))?;
                Ok(a)
            }
            Err(e) => {
                self.conn
                    .execute_batch(&format!("ROLLBACK TO {name}; RELEASE {name}"))?;
                self.after.truncate(mark);
                Err(e)
            }
        }
    }
}

/// Clears the thread's mark when the transaction ends, a panic included.
struct InTx;

impl InTx {
    fn enter() -> InTx {
        if IN_TX.with(|t| t.replace(true)) {
            panic!("Db::tx inside a transaction: use Tx::savepoint for a nested one");
        }
        InTx
    }
}

impl Drop for InTx {
    fn drop(&mut self) {
        IN_TX.with(|t| t.set(false));
    }
}

impl Db {
    /// Over an open connection (the writer). `path` is the database's file, for read connections beside it; None for
    /// one in memory.
    pub fn new(writer: Connection, path: Option<PathBuf>, events: Arc<Events>) -> Db {
        Db {
            writer: Mutex::new(writer),
            path,
            readers: Mutex::new(Vec::new()),
            events,
            telemetry: std::sync::OnceLock::new(),
        }
    }

    /// The data folder's `board.db`, made if it isn't there, brought up to this build's schema (startup step 2: the
    /// backup before migrating, then each migration, each step told to `progress`). Returns the migrations recorded.
    pub fn open(
        data: &DataDir,
        events: Arc<Events>,
        skip_db_backup: bool,
        progress: &mut dyn FnMut(StartupStep),
    ) -> Result<(Db, Vec<String>), StartupError> {
        let path = data.database();
        let mut conn = huntaway_store::open(&path)?;
        let backups = data.backups();
        let applied = huntaway_store::run_migrations(
            &mut conn,
            MIGRATIONS,
            MigrateOptions {
                backups: Some(&backups),
                skip_db_backup,
                progress: Some(progress),
            },
        )?;
        Ok((Db::new(conn, Some(path), events), applied))
    }

    /// A fresh database in memory with this build's schema, for tests.
    pub fn memory(events: Arc<Events>) -> Db {
        let mut conn = huntaway_store::open_memory().expect("a database in memory");
        huntaway_store::run_migrations(&mut conn, MIGRATIONS, MigrateOptions::default())
            .expect("the migrations run on an empty database");
        Db::new(conn, None, events)
    }

    /// The host's telemetry, if it has been set.
    pub fn telemetry(&self) -> Option<&Arc<crate::telemetry::Telemetry>> {
        self.telemetry.get()
    }

    /// Sets the host's telemetry (once).
    pub fn set_telemetry(&self, t: Arc<crate::telemetry::Telemetry>) {
        let _ = self.telemetry.set(t);
    }

    /// The bus a transaction's events are published on.
    pub fn events(&self) -> &Arc<Events> {
        &self.events
    }

    /// The database's file, if it has one.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// One transaction (`BEGIN IMMEDIATE`): committed if `f` succeeds, rolled back if it fails or panics. Then its
    /// events are published, in commit order, and its hooks run.
    pub fn tx<A, E: From<rusqlite::Error>>(
        &self,
        f: impl FnOnce(&mut Tx<'_>) -> Result<A, E>,
    ) -> Result<A, E> {
        let mark = InTx::enter();
        let mut writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let txn = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut tx = Tx {
            conn: &txn,
            depth: 0,
            after: Vec::new(),
        };
        let result = f(&mut tx);
        let after = std::mem::take(&mut tx.after);
        drop(tx);
        let value = match result {
            Ok(a) => {
                txn.commit()?;
                a
            }
            Err(e) => {
                // The caller's error is what matters; a rollback that fails leaves nothing behind either (dropping it does).
                let _ = txn.rollback();
                return Err(e);
            }
        };
        // Published while the writer is still held, so events go out in the order their transactions committed.
        // A commit's events are one batch: a subscriber takes them together, as the TS server's does.
        let mut hooks = Vec::new();
        let mut events = Vec::new();
        for a in after {
            match a {
                After::Event(kind, fields) => events.push((kind, fields)),
                After::Run(f) => hooks.push(f),
            }
        }
        if !events.is_empty() {
            self.events.emit_all(events);
        }
        drop(writer);
        // The transaction is over: a hook may open one of its own (telemetry's rows do).
        drop(mark);
        for f in hooks {
            f();
        }
        Ok(value)
    }

    /// A read on a connection of its own, which sees what was committed before it began (not a transaction in progress
    /// on this thread). Several run at once beside the writer.
    pub fn read<A, E: From<rusqlite::Error>>(
        &self,
        f: impl FnOnce(&Connection) -> Result<A, E>,
    ) -> Result<A, E> {
        let Some(path) = &self.path else {
            if IN_TX.with(Cell::get) {
                panic!(
                    "Db::read inside a transaction on a database in memory: read through the Tx"
                );
            }
            let writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
            return f(&writer);
        };
        let idle = self.readers.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let conn = match idle {
            Some(c) => c,
            None => huntaway_store::open_read_only(path).map_err(|e| match e {
                huntaway_store::Error::Sql(e) => e,
                other => rusqlite::Error::ToSqlConversionFailure(Box::new(other)),
            })?,
        };
        let result = f(&conn);
        let mut readers = self.readers.lock().unwrap_or_else(|e| e.into_inner());
        if readers.len() < READERS {
            readers.push(conn);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn gone(id: &str) -> Fields {
        vec![("id".into(), json!(id))]
    }

    fn count(c: &Connection) -> rusqlite::Result<i64> {
        c.query_row(
            "SELECT count(*) FROM settings WHERE key LIKE 't%'",
            [],
            |r| r.get(0),
        )
    }

    fn set(c: &Connection, key: &str) -> rusqlite::Result<usize> {
        c.execute("INSERT INTO settings (key, value) VALUES (?1, 'v')", [key])
    }

    #[tokio::test]
    async fn inside_a_transaction_publishes_after_the_commit_and_nothing_on_a_rollback() {
        let events = Arc::new(Events::new());
        let db = Db::memory(events.clone());
        let mut watch = events.watch(None);
        db.tx(|tx| {
            tx.emit("project_deleted", gone("in-tx"));
            assert_eq!(events.seq(), 0, "not published before the commit");
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
        assert_eq!(events.seq(), 1);
        let failed: Result<(), rusqlite::Error> = db.tx(|tx| {
            tx.emit("project_deleted", gone("rolled-back"));
            Err(rusqlite::Error::InvalidQuery)
        });
        assert!(failed.is_err());
        events.emit("project_deleted", gone("after"));
        let first = watch.live.recv().await.unwrap();
        let second = watch.live.recv().await.unwrap();
        assert_eq!(
            [&first.0["id"], &second.0["id"]],
            [&json!("in-tx"), &json!("after")]
        );
    }

    #[test]
    fn a_rollback_undoes_the_statements_and_a_savepoint_only_its_own() {
        let events = Arc::new(Events::new());
        let db = Db::memory(events.clone());
        let failed: Result<(), rusqlite::Error> = db.tx(|tx| {
            set(tx, "t1")?;
            Err(rusqlite::Error::InvalidQuery)
        });
        assert!(failed.is_err());
        assert_eq!(db.read(count).unwrap(), 0);
        let ran = Arc::new(Mutex::new(Vec::<&str>::new()));
        let hooks = ran.clone();
        db.tx(|tx| {
            set(tx, "t1")?;
            let inner: Result<(), rusqlite::Error> = tx.savepoint(|tx| {
                set(tx, "t2")?;
                tx.emit("project_deleted", gone("inner"));
                let h = hooks.clone();
                tx.after_commit(move || h.lock().unwrap().push("inner"));
                Err(rusqlite::Error::InvalidQuery)
            });
            assert!(inner.is_err());
            tx.savepoint(|tx| {
                set(tx, "t3")?;
                tx.savepoint(|tx| set(tx, "t4").map(drop))
            })?;
            let h = hooks.clone();
            tx.after_commit(move || h.lock().unwrap().push("outer"));
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
        assert_eq!(db.read(count).unwrap(), 3);
        assert_eq!(*ran.lock().unwrap(), ["outer"]);
        assert_eq!(
            events.seq(),
            0,
            "the rolled-back savepoint's event is dropped"
        );
    }

    #[test]
    fn a_hook_runs_outside_the_transaction_and_may_open_its_own() {
        let db = Arc::new(Db::memory(Arc::new(Events::new())));
        let (hook, seen) = (db.clone(), Arc::new(Mutex::new(None)));
        let saw = seen.clone();
        db.tx(|tx| {
            set(tx, "t1")?;
            tx.after_commit(move || {
                let inside = in_tx();
                hook.tx(|tx| set(tx, "t2").map(drop)).unwrap();
                *saw.lock().unwrap() = Some((inside, hook.read(count).unwrap()));
            });
            assert!(in_tx());
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), Some((false, 2)));
        assert!(!in_tx());
    }

    #[test]
    #[should_panic(expected = "Tx::savepoint")]
    fn a_transaction_inside_a_transaction_is_refused() {
        let db = Db::memory(Arc::new(Events::new()));
        let _: Result<(), rusqlite::Error> = db.tx(|_| db.tx(|_| Ok(())));
    }

    #[test]
    fn reads_see_what_was_committed_beside_the_writer() {
        let dir = tempfile::tempdir().unwrap();
        let data = DataDir::open(dir.path()).unwrap();
        let mut steps = vec![];
        let (db, applied) = Db::open(&data, Arc::new(Events::new()), false, &mut |s| {
            steps.push(s.step)
        })
        .unwrap();
        assert_eq!(applied.len(), MIGRATIONS.len());
        assert_eq!(
            steps.len(),
            MIGRATIONS.len(),
            "a fresh database is not backed up"
        );
        db.tx(|tx| {
            set(tx, "t1")?;
            // Another connection doesn't see it yet.
            assert_eq!(db.read(count).unwrap(), 0);
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
        assert_eq!(db.read(count).unwrap(), 1);
        // A second start finds nothing to do, and so backs nothing up.
        drop(db);
        let mut again = vec![];
        Db::open(&data, Arc::new(Events::new()), false, &mut |s| {
            again.push(s)
        })
        .unwrap();
        assert!(again.is_empty());
        assert!(!data.backups().exists());
    }
}
