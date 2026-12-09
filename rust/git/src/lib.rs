//! Huntaway's git area (HE-141, R5.1): apps/server/src/git's `Git`, `Worktrees`, `worktree/`, `TaskBase`,
//! `StatusScripts`, `branchNames`, `paths` and `GitHubAccess`. Git is the CLI, as in the TypeScript (the same commands,
//! arguments, environment, timeouts and texts), run with tokio.
//!
//! - [`git::Git`]: running git (`run`, `bytes`, `ok` and the small reads). [`paths`]: path and text helpers.
//! - [`task_base::TaskBase`]: where a task's branch starts (upstreams, start points, `start_from`, stacks) and what its
//!   own work is (start refs, diffs, `has_work_to_merge`, `merge_work`).
//! - [`worktrees::Worktrees`]: a task's worktree set up, torn down, removed once merged, under its worktree lock;
//!   deleting projects and profiles; recovery at startup.
//! - [`status_scripts::StatusScripts`]: a project's scripts on a task's column moves.
//! - [`branch_names`]: a repository's branch names, for a set of tasks across repositories.
//! - [`github_access::GitHubAccess`]: what the git area needs of GitHub (the github area implements it).
//! - [`board`]: what it reads of the board (the store's rows) and asks of the areas around it ([`board::Board`]).
//! - [`wire`]: the values that go on the wire (`DiffResult`, `MergeWork`, `Branch`, `MergedWorktreeResult`).
//! - [`changes_tab::ChangesTab`] (R5.2): the Changes tab's status, diffs and what is done from there;
//!   [`files_tab::FilesTab`] the Code tab's files, reads and symbols; [`changes`] what they share.
//! - [`checkpoints::Checkpoints`] (R5.2): checkpoints of a task's worktree, its turns' diffs, rewinding.
//! - [`restack::Restack`] (R5.5): stack levels restacked onto where the level below went once it merged.
//! - [`relocation::Relocation`] (R7.14): a project's folder moved or found again, its worktrees with it.

pub mod board;
pub mod branch_names;
pub mod changes;
pub mod changes_tab;
pub mod checkpoints;
pub mod fanout;
pub mod files_tab;
pub mod git;
pub mod github;
pub mod github_access;
pub mod paths;
pub mod relocation;
pub mod restack;
pub mod status_scripts;
pub mod task_base;
pub mod wire;
pub mod worktree;
pub mod worktrees;

pub use git::{Git, GitFailed, GitOptions};
pub use task_base::TaskBase;
pub use worktree::failed::WorktreeFailed;
pub use worktrees::{Removal, WorktreeError, Worktrees};
