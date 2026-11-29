//! Opening the board's database (docs/plan/04-database.md, The file) as the TypeScript server does: `platform/Db.ts`
//! over `@effect/sql-sqlite-node`'s `SqliteClient` (Node's `node:sqlite`).
//!
//! In the order the TypeScript runs them: `busy_timeout = 5000`, `journal_mode = WAL` (retried while SQLite says busy,
//! up to the busy timeout; not for a read-only connection), then `foreign_keys = ON`, `synchronous = NORMAL` and
//! `journal_size_limit = 33554432`. As `node:sqlite` does, double-quoted string literals are refused and extensions
//! can't be loaded. The database's files are made private (0600).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::{Connection, ErrorCode, OpenFlags};

use crate::Result;

/// How long SQLite waits on a busy database (`busyTimeout: "5 seconds"`).
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// `journal_size_limit`: the WAL file is cut back to 32 MiB after a checkpoint.
pub const JOURNAL_SIZE_LIMIT: i64 = 33_554_432;

/// The data folder's `board.db` (or any database file), opened for reading and writing, made if it isn't there.
pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    base(&conn)?;
    enable_wal(&conn)?;
    pragmas(&conn)?;
    // The database files are private, as the data folder is (0600). Errors are ignored, as the TypeScript's are.
    let name = path.as_os_str().to_owned();
    for suffix in ["", "-wal", "-shm"] {
        let mut file = name.clone();
        file.push(suffix);
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    }
    Ok(conn)
}

/// A read-only connection to a database file, for slow reads beside the main connection (the old worker's).
pub fn open_read_only(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    base(&conn)?;
    pragmas(&conn)?;
    Ok(conn)
}

/// A fresh database in memory, for tests (`Db.layerMemory`).
pub fn open_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    base(&conn)?;
    enable_wal(&conn)?;
    pragmas(&conn)?;
    Ok(conn)
}

/// What `node:sqlite`'s `DatabaseSync` sets up by default, and the busy timeout.
fn base(conn: &Connection) -> Result<()> {
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, false)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, true)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(())
}

/// `PRAGMA journal_mode = WAL`, retried every 10 ms while it fails with SQLITE_BUSY (which doesn't call the busy
/// handler), each try waiting at most what is left of the busy timeout.
fn enable_wal(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + BUSY_TIMEOUT;
    loop {
        conn.busy_timeout(deadline.saturating_duration_since(Instant::now()))?;
        match conn.query_row("PRAGMA journal_mode = WAL", [], |row| {
            row.get::<_, String>(0)
        }) {
            Ok(_) => break,
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == ErrorCode::DatabaseBusy && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e.into()),
        }
    }
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(())
}

/// `Db.layerOver`'s pragmas, which every connection gets.
fn pragmas(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL; PRAGMA journal_size_limit = {JOURNAL_SIZE_LIMIT};"
    ))?;
    Ok(())
}
