//! Huntaway's review, merge, workflows and automations (apps/server/src/{review,merge,workflows,automations}; HE-141,
//! docs/plan/rust/01-crates.md): what happens to a task's work once its agent is done with it. Inside the crate the
//! TypeScript order holds: review below merge, merge below workflows, workflows below automations. How an area reaches
//! upward is unchanged: it puts a record on `Changes`, and the server's reactor acts on it.
//!
//! - [`review`]: automatic reviews (`Reviews`), the summaries of a passed review's changes (`Summaries`), the
//!   statistics of what reviewers report (`ReviewStats`), the rows beside them (`repo`), the pure rules (`model`), and
//!   the pull requests of tasks waiting in In review (`in_review`) (R5.4).
//! - [`merge`]: the merge queue (`Merges`, with `decide`'s lane rules and `request`'s texts), its gate (`MergeGate`),
//!   where held tasks go and whole-stack merges (`MergeTargets`), the git facts a task's move reads (`facts`), and the
//!   stack threads and titles (R5.5).
//! - [`writes`]: how they write a task (review/taskWrites.ts), and their errors.
//! - [`automations`]: a project's automations and a profile's routines (R7.3).
//! - [`workflows`]: a project's workflows, their runs and their changes (R7.4).

pub mod automations;
pub mod merge;
pub mod review;
pub mod workflows;
pub mod writes;
