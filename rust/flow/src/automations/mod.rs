//! A project's automations and a profile's routines (apps/server/src/automations; docs/plan/06-server.md,
//! Automations; R7.3).
//!
//! - [`schedule`] and [`cron`]: when a schedule next runs, in the host's time zone (Effect's `Cron` rules, `jiff` for
//!   the zone). [`model`]: the checks, and rows read leniently. [`delivery`]: templates, filters, untrusted data.
//!   [`precheck`]: the bash command before a run.
//! - [`service::Automations`]: CRUD, what the board shows, Run now, running one (act.ts) and taking a delivery
//!   (receive.ts). [`routines`]: a profile's routines and their threads' reports. [`scheduler`]: the five-second pass,
//!   interrupted runs, pruning. [`webhooks`]: the route's checks. [`host`]: what routines need of the assistant.
//! - [`approvals`]: agents' changes to automations, asked of the user (the board tools').

pub mod approvals;
pub mod cron;
pub mod delivery;
pub mod host;
pub mod model;
pub mod precheck;
pub mod routines;
pub mod schedule;
pub mod scheduler;
pub mod service;
pub mod webhooks;

pub use service::{Automations, Owner, Parts, Stored};
