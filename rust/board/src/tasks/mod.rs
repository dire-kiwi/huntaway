//! Tasks (apps/server/src/tasks; docs/plan/06-server.md, Tasks): every change takes the task's lock, loads it, decides
//! (the pure rules), commits in one transaction with its events, and hands the change to the reactor after the commit.
//!
//! - `columns`: `TaskColumns`, what a change writes. `facts`: what the rules are given besides the rows.
//! - The rules, pure: `checks` (the field checks), `lanes` (merge lanes, stacks), `decide` (update, create, delete,
//!   derived columns), `sets` (sets across repositories), `reminders` (an agent's reminder times).
//! - `repo`: the rows (`TaskRepo.ts`).

pub mod checks;
pub mod columns;
pub mod decide;
pub mod facts;
pub mod lanes;
pub mod pen_checks;
pub mod reminders;
pub mod repo;
pub mod sets;

#[cfg(test)]
pub(crate) mod testing;

pub use columns::TaskColumns;
