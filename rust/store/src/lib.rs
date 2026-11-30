//! Huntaway's board database and data folder, in the formats the TypeScript server (apps/server) reads and writes, so
//! that either server opens the other's data folder (HE-141). See FORMATS.md for every file and table and how far this
//! crate covers it.
//!
//! - [`db`]: opening `board.db` with the TypeScript server's connection setup (`platform/Db.ts`).
//! - [`migrations`]: the schema's migrations and their runner (`apps/server/migrations`, `platform/Migrations.ts`), with
//!   the backup before migrating ([`backup`], `platform/Backup.ts`).
//! - [`rows`]: typed rows of the core tables, and their reads and writes.
//! - [`datadir`]: the data folder's layout and its files (identity, token, run folders).

pub mod backup;
pub mod columns;
pub mod datadir;
pub mod db;
pub mod migrations;
pub mod rows;
#[doc(hidden)]
pub mod sample;

pub use db::{open, open_memory, open_read_only};
/// JSON text read as `JSON.parse` reads it; it lives in huntaway-protocol, where the client reads frames with it too.
pub use huntaway_protocol::json_text;
pub use migrations::{MIGRATIONS, MigrateOptions, Migration, StartupStep, run_migrations};

/// What can go wrong here. `Startup` carries the TypeScript server's `StartupError` reasons, word for word.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    /// The server can't start on this data folder (the TypeScript `StartupError`).
    #[error("{0}")]
    Startup(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
