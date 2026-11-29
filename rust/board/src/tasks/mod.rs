//! Tasks (apps/server/src/tasks; docs/plan/06-server.md, Tasks): every change takes the task's lock, loads it, decides
//! (the pure rules), commits in one transaction with its events, and hands the change to the reactor after the commit.
//!
//! - `columns`: `TaskColumns`, what a change writes. `facts`: what the rules are given besides the rows.
//! - `repo`: the rows (`TaskRepo.ts`).

pub mod columns;
pub mod facts;
pub mod pen_checks;
pub mod repo;

pub use columns::TaskColumns;
