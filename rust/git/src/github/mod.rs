//! The github area (apps/server/src/github; docs/plan/06-server.md, GitHub; HE-141, R5.3): running gh as one account
//! and no other, the gh tools' commands, a task's pull requests, and reading them for waits and the board.
//!
//! - [`gh::Gh`]: gh for the gh tools (`run`), the board's own calls (`gh`), a wait's command (`shell_env`) and an
//!   authenticated fetch (`fetch_env`). [`commands`]: the tools' commands, pure.
//! - [`access::GitHubAccessLive`]: [`crate::github_access::GitHubAccess`] over [`gh::Gh`].
//! - [`pr_watch`]: a pull request read with GraphQL, what's news to an agent, the board's checks (`PrWatch`).
//! - [`pull_requests::PullRequests`]: finding a task's pull request, `unmerged`, approval, previews.
//! - [`merged_watcher::MergedWatcher`]: tasks whose pull requests were merged or closed on GitHub.
//! - [`merge_gate`]: `MergeGate.blocked`, the gh tools' say on merging, until the merge area (R5.5) has the gate.
//! - [`stacks::GhStacks`] (R5.5): GitHub's stacked pull requests, linked, waited for, retargeted; [`stacks::GitHubAccessStacked`].

pub mod access;
pub mod clone;
pub mod commands;
pub mod fix_checks;
pub mod gh;
pub mod js;
pub mod merge_gate;
pub mod merged_watcher;
pub mod pr_watch;
pub mod preview;
pub mod pull_requests;
pub mod repos;
pub mod stacks;
