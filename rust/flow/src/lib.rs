//! Huntaway's flow (docs/plan/rust/01-crates.md, `huntaway-flow`): what happens to a task's work once its agent is done
//! with it, as apps/server/src/review and apps/server/src/merge have it.
//!
//! - `review`: automatic reviews (`Reviews`), the summaries of a passed review's changes (`Summaries`), the
//!   statistics of what reviewers report (`ReviewStats`), the rows beside them (`repo`), the pure rules (`model`), and
//!   the pull requests of tasks waiting in In review (`in_review`).
//! - `merge`: the merge queue (`Merges`, with `decide`'s lane rules and `request`'s texts), its gate (`MergeGate`),
//!   where held tasks go and whole-stack merges (`MergeTargets`), the git facts a task's move reads (`facts`), and the
//!   stack threads and titles.
//!
//! Inside the crate the TypeScript order holds: `review` is below `merge`. How an area reaches upward is unchanged: it
//! puts a record on `Changes`, and the server's reactor acts on it.

pub mod merge;
pub mod review;
pub mod writes;
