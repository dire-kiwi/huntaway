//! Huntaway's server platform (HE-141, R1.1): apps/server/src/platform but what `huntaway-store` has (the database
//! file, migrations, backups, the data folder's files). Every service of the server is built over these, in the order
//! the composition root (`huntaway-server`'s `main.rs`) builds them:
//!
//! - [`config`]: `serve`'s flags and the environment (`ServerConfig`). [`identity`]: the host's ids and tokens.
//!   [`import_guard`]: the check that two servers never act as one host.
//! - [`db`]: the board's database for the services: one writer, `tx` (publishing its events after the commit,
//!   savepoints nested in it), reads beside it. [`events`]: the board's numbered event bus. [`changes`]: what a service
//!   tells the reactor after its commit.
//! - [`keyed_lock`]: per-entity locks held across awaits. [`proc`]: running commands with timeouts, output caps and
//!   their process trees killed. [`secrets`]: values made once and never shown.
//! - [`logging`]: `server.log`'s line format. [`progress`]: the `HUNTAWAY_PROGRESS` lines. [`lag`]: how late the
//!   runtime is.
//!
//! [`files`]: whether a program is on `PATH` (`onPath.ts`), and a file system's error as Effect words it. [`lines`]: the
//! lines another process writes, whatever bytes are in them.
//!
//! [`http`]: the HTTP clients, which use none of the environment's proxies. [`open_files`]: how many files the server
//! may have open.
//!
//! [`socks`]: what the host's SOCKS proxy setting may be (`socks.ts`; its client comes with the preview checks).
//!
//! [`telemetry`]: rows for the user's ClickHouse (`Telemetry.ts`, `telemetry/`), the agents' OTLP mapping, backfill.
//!
//! Not ported here: the SOCKS
//! client of `socks.ts` (with the preview checks), `ReadOnly.ts` (the read-only server, R9.4), `slug.ts` (with the
//! tasks that use it).

pub mod changes;
pub mod config;
pub mod db;
pub mod events;
pub mod files;
pub mod http;
pub mod identity;
pub mod import_guard;
pub mod keyed_lock;
pub mod lag;
pub mod lines;
pub mod logging;
pub mod open_files;
pub mod proc;
pub mod progress;
pub mod secrets;
pub mod socks;
pub mod telemetry;

pub use huntaway_store::datadir::DataDir;

/// The server cannot start (`StartupError`): shown on stderr, and the process exits 1. A sentence for a person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct StartupError(pub String);

impl From<huntaway_store::Error> for StartupError {
    fn from(e: huntaway_store::Error) -> Self {
        match e {
            huntaway_store::Error::Startup(reason) => StartupError(reason),
            other => StartupError(other.to_string()),
        }
    }
}
