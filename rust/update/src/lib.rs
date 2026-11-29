//! Huntaway's update and analytics areas (apps/server/src/update, apps/server/src/analytics;
//! docs/plan/rust/01-crates.md). So far analytics: a profile's prompts and runs, contexts, tokens and reviews
//! ([`analytics::Analytics`]), and what its projects take up on disk ([`analytics::disk::Disk`]). The updater comes
//! with R8.

pub mod analytics;
