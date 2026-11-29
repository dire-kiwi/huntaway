//! Reviews and summaries (apps/server/src/review; docs/plan/06-server.md, Review): `model` (the pure rules), `repo`
//! (the rows beside a task's `review` and `summaries`), `work` (what is read of the worktree), `stats`
//! (`ReviewStats`), `reviews` (`Reviews`), `summaries` (`Summaries`) and `in_review` (`InReview`: the pull requests of
//! tasks waiting in In review).

pub mod in_review;
pub mod model;
pub mod repo;
pub mod reviews;
pub mod stats;
pub mod summaries;
pub mod work;
