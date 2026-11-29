//! Huntaway's update and analytics areas (apps/server/src/update, apps/server/src/analytics;
//! docs/plan/rust/01-crates.md): a profile's analytics and its disk usage ([`analytics`]); and (R9.1) the launcher's
//! side of a restart ([`supervisor`]), the one restart job and its events ([`restarts`]), rebuilding, following a
//! deployment and a hub's push ([`updater`]), release updates ([`releases`]) and the systemd user service
//! ([`service`]).

pub mod analytics;
pub mod releases;
pub mod restarts;
pub mod service;
pub mod supervisor;
pub mod updater;

/// Now as JavaScript's `toISOString` writes it.
pub(crate) fn now_iso() -> String {
    chrono::Utc::now()
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}
