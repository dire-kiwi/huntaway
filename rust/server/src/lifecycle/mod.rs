//! The server's lifecycle (apps/server/src/lifecycle): the reactor that acts on what the areas' commits changed, and the
//! recovery that calls every reconciler once at startup (docs/plan/06-server.md, How an area reaches upward; Startup).
//! Skeletons (R2.3): each holds the reconcilers of the areas this host has, and the rest join with their areas.

pub mod reactor;
pub mod recovery;
