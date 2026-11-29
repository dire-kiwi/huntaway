//! Huntaway's review, merge, workflows and automations (apps/server/src/{review,merge,workflows,automations}; HE-141,
//! docs/plan/rust/01-crates.md). Inside the crate the TypeScript order holds: review below merge, merge below
//! workflows, workflows below automations.
//!
//! - [`automations`]: a project's automations and a profile's routines (R7.3).

pub mod automations;
