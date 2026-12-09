//! Tasks that start from something other than their project's base branch (`start_from`): where they start
//! ([`pick_start`]) and the branches to pick from (apps/server/src/git/worktree/start.ts; inventory 04, section 2.3).

use huntaway_store::rows::json::StartFrom;
use huntaway_store::rows::project::ProjectRow;
use huntaway_store::rows::task::TaskRow;

use crate::board::{Reads, is_merged};
use crate::git::Git;
use crate::github_access::{BoxFut, GitHubAccess};
use crate::paths::lines;
use crate::wire::Branch;
use crate::worktree::failed::{WorktreeFailed, fail};
use crate::worktree::remote::{github, push_remote};
use crate::worktree::stacks::task_base;
use crate::worktree::upstream::{NoteLevel, fetch_commit, fetch_upstream, remote_branch, upstream};

/// Where a task asked to start from something other than its project's base branch starts, worked out as its worktree
/// is first made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    /// Its base branch, which its pull request targets and its changes are compared with; None for the project's.
    pub base: Option<String>,
    /// The commit its branch starts at, and what it is for the log, when that isn't its base branch's latest (a
    /// commit; a pull request from a fork).
    pub commit: Option<(String, String)>,
    /// Thread notes, as level and text.
    pub notes: Vec<(NoteLevel, String)>,
}

/// Sets up another task's worktree first (`Worktrees::setup`, within the setups already under way).
pub type SetUp<'a> =
    &'a (dyn Fn(TaskRow) -> BoxFut<'static, Result<TaskRow, WorktreeFailed>> + Send + Sync);

/// What [`pick_start`] reaches beyond git.
pub struct PickDeps<'a> {
    pub git: &'a Git,
    pub gh: &'a dyn GitHubAccess,
    pub get: &'a Reads,
    pub ssh_config: Option<&'a str>,
    /// The GitHub account the task's fetches and gh calls go as.
    pub account: Option<&'a str>,
    /// A note in the task's thread.
    pub note: &'a (dyn Fn(&str) + Send + Sync),
    pub set_up: SetUp<'a>,
}

/// The base branch a task in `project` gets when it doesn't say: the project's, or the branch checked out in its
/// repository.
pub async fn project_base(g: &Git, repo: &str, project: &ProjectRow) -> Option<String> {
    match project.base_branch.as_deref() {
        Some(b) if !b.is_empty() => Some(b.to_owned()),
        _ => g.current_branch(repo).await,
    }
}

fn picked(base: &str, note: String) -> Picked {
    Picked {
        base: Some(base.to_owned()),
        commit: None,
        notes: vec![(NoteLevel::Info, note)],
    }
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

/// Work out where `task` starts from `sf`. A task it's stacked on that has no branch yet has its worktree set up
/// first; one that's merged already has its task start from where it was merged. So does a merged pull request; one
/// from a fork (or closed) starts from its head commit, fetched by its SHA, with the pull request's base as the
/// task's.
pub async fn pick_start(
    deps: &PickDeps<'_>,
    task: &TaskRow,
    project: &ProjectRow,
    repo: &str,
    sf: &StartFrom,
) -> Result<Picked, WorktreeFailed> {
    let g = deps.git;
    match sf {
        StartFrom::Branch { branch } => {
            // A remote's branch (`origin/feature`) is the branch of that name when that's the remote the name alone
            // follows (where its pull request goes).
            let rb = remote_branch(g, repo, branch).await;
            let Some((remote, name)) = rb else {
                return Ok(picked(branch, format!("Starting from branch {branch}")));
            };
            if g.commit(repo, &format!("refs/heads/{branch}"))
                .await
                .is_some()
            {
                return Ok(picked(branch, format!("Starting from branch {branch}")));
            }
            let follows = upstream(g, repo, &name).await;
            if let Some(f) = &follows
                && f.remote == remote
                && f.merge == format!("refs/heads/{name}")
            {
                return Ok(picked(&name, format!("Starting from branch {name}")));
            }
            // Another remote's (`upstream/feature`) isn't a branch the task's pull request can target, which goes to
            // the push remote's repository: like a pull request from a fork, its latest commit it is (fetched), and
            // the base branch the project's.
            let Some(up) = upstream(g, repo, branch).await else {
                return fail(format!("couldn't tell where {branch} is fetched from"));
            };
            if let Err(e) = fetch_upstream(g, deps.gh, repo, &up, deps.account).await {
                tracing::warn!(
                    module = "git",
                    "task {}: fetching {branch}: {}",
                    task.id,
                    e.reason
                );
            }
            let Some(tip) = g.commit(repo, &up.tracking).await else {
                return fail(format!(
                    "branch {branch} isn't in the repository (fetching it failed)"
                ));
            };
            let note = format!(
                "{branch} is on {remote}, which this task's pull request doesn't go to, so starting from its latest commit {}: this task's pull request targets the base branch, with its commits too",
                short(&tip)
            );
            Ok(Picked {
                base: None,
                commit: Some((tip, branch.clone())),
                notes: vec![(NoteLevel::Info, note)],
            })
        }
        StartFrom::Task { task_id } => {
            let Some(other) = deps.get.task(task_id) else {
                return fail("the task this one starts from was deleted");
            };
            let key = deps.get.key(&other);
            if is_merged(&other) {
                // Where it went: that's merged too when it was stacked on another task (see `task_base`).
                let base = task_base(deps.get, &other, project.base_branch.as_deref());
                let note = format!(
                    "{key} is merged already, so starting from {}",
                    base.as_deref().unwrap_or("the base branch")
                );
                return Ok(Picked {
                    base,
                    commit: None,
                    notes: vec![(NoteLevel::Info, note)],
                });
            }
            let branch = if let Some(b) = &other.branch {
                b.clone()
            } else if other.use_worktree {
                (deps.note)(&format!(
                    "Setting up {key}'s worktree first, to start from its branch…"
                ));
                let set_up = (deps.set_up)(other.clone()).await.map_err(|e| {
                    WorktreeFailed::new(format!("setting up {key}'s worktree: {}", e.reason))
                })?;
                match set_up.branch {
                    Some(b) => b,
                    None => return fail(format!("{key} has no branch to start from")),
                }
            } else {
                return fail(format!(
                    "{key} has no branch to start from: it doesn't use a worktree"
                ));
            };
            Ok(picked(
                &branch,
                format!(
                    "Lands after {key}: starting from its branch {branch}, which this task's pull request targets"
                ),
            ))
        }
        StartFrom::PullRequest {
            number,
            repo: named,
        } => {
            // Where the project's tasks open their pull requests: its base branch's remote's repository.
            let base_branch = project_base(g, repo, project).await;
            let Some(gh) = github(g, deps.ssh_config, repo, base_branch.as_deref()).await else {
                return fail(format!(
                    "{} isn't on GitHub, so it has no pull request #{number}",
                    project.repo_path
                ));
            };
            if let Some(named) = named
                && named.to_lowercase() != gh.repo.to_lowercase()
            {
                return fail(format!(
                    "pull request #{number} is in {named}, not in the project's repository {}",
                    gh.repo
                ));
            }
            let n = number.to_string();
            let pr = deps
                .gh
                .pull_request(repo, deps.account, &n, Some(&gh.repo))
                .await
                .map_err(|e| {
                    WorktreeFailed::new(format!(
                        "couldn't read pull request #{number} of {} with gh: {}",
                        gh.repo, e.reason
                    ))
                })?;
            let Some(pr) = pr else {
                return fail(format!(
                    "couldn't read pull request #{number} of {} with gh",
                    gh.repo
                ));
            };
            let (head, base, oid) = (&pr.head_ref_name, &pr.base_ref_name, &pr.head_ref_oid);
            if head.is_empty() || base.is_empty() || oid.is_empty() {
                return fail(format!(
                    "gh didn't say where pull request #{number} of {} is",
                    gh.repo
                ));
            }
            if pr.state == "MERGED" {
                return Ok(picked(
                    base,
                    format!(
                        "Pull request #{number} is merged already, so starting from its base {base}"
                    ),
                ));
            }
            // Its branch, if the name alone follows the remote it's on (where this task's pull request goes too).
            let up = upstream(g, repo, head).await;
            let follows = up
                .as_ref()
                .is_some_and(|u| u.remote == gh.remote && u.merge == format!("refs/heads/{head}"));
            if pr.state == "OPEN" && !pr.is_cross_repository && follows {
                return Ok(picked(
                    head,
                    format!(
                        "Starting from pull request #{number}'s branch {head}, which this task's pull request targets"
                    ),
                ));
            }
            // Its branch isn't one the task's pull request can target: its commit it is.
            fetch_commit(g, deps.gh, repo, &gh.remote, oid, deps.account)
                .await
                .map_err(|e| {
                    WorktreeFailed::new(format!(
                        "fetching pull request #{number}'s head {oid}: {}",
                        e.reason
                    ))
                })?;
            let why = if pr.state == "OPEN" {
                if !pr.is_cross_repository {
                    format!(
                        "has its branch on {}, which {head} alone doesn't follow here",
                        gh.remote
                    )
                } else {
                    "is from a fork".to_owned()
                }
            } else {
                "is closed".to_owned()
            };
            let note = format!(
                "Pull request #{number} {why}, so starting from its head commit {} on top of {base}: this task's pull request targets {base}, with its commits too",
                short(oid)
            );
            Ok(Picked {
                base: Some(base.clone()),
                commit: Some((oid.clone(), format!("pull request #{number}"))),
                notes: vec![(NoteLevel::Info, note)],
            })
        }
        StartFrom::Commit { commit: sha } => {
            let mut found = g.commit(repo, sha).await;
            if found.is_none() {
                // GitHub (like most hosts) hands out a commit that's on one of its branches by its full SHA.
                let base_branch = project_base(g, repo, project).await;
                let remote = push_remote(g, repo, base_branch.as_deref())
                    .await
                    .map(|(r, _)| r);
                let Some(remote) = remote.filter(|_| sha.len() == 40) else {
                    return fail(format!(
                        "commit {sha} isn't in the repository (give its full SHA to fetch it)"
                    ));
                };
                fetch_commit(g, deps.gh, repo, &remote, sha, deps.account)
                    .await
                    .map_err(|e| {
                        WorktreeFailed::new(format!("fetching commit {sha}: {}", e.reason))
                    })?;
                found = g.commit(repo, sha).await;
                if found.is_none() {
                    return fail(format!("commit {sha} isn't in the repository"));
                }
            }
            let found = found.unwrap_or_default();
            let short = short(&found).to_owned();
            Ok(Picked {
                base: None,
                commit: Some((found, short.clone())),
                notes: vec![(NoteLevel::Info, format!("Starting from commit {short}"))],
            })
        }
    }
}

/// The branches of `repo`, newest commits first, up to 200: `{name, remote}` for each, those only on a remote named
/// with it (`origin/feature`), as a task's `start_from` takes them.
pub async fn branches(g: &Git, repo: &str) -> Vec<Branch> {
    let Ok(list) = g
        .ok(
            repo,
            &[
                "for-each-ref",
                "--sort=-committerdate",
                "--count=400",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
            ],
        )
        .await
    else {
        return Vec::new();
    };
    let refs: Vec<&str> = lines(&list).into_iter().map(str::trim).collect();
    let local: std::collections::HashSet<&str> = refs
        .iter()
        .filter_map(|r| r.strip_prefix("refs/heads/"))
        .collect();
    let mut out = Vec::new();
    for r in refs {
        if out.len() >= 200 {
            break;
        }
        if let Some(name) = r.strip_prefix("refs/heads/") {
            out.push(Branch {
                name: name.to_owned(),
                remote: false,
            });
        } else if let Some(name) = r.strip_prefix("refs/remotes/") {
            // Not a remote's HEAD, nor a branch that's here too.
            let Some((_, b)) = name.split_once('/') else {
                continue;
            };
            if b != "HEAD" && !local.contains(b) {
                out.push(Branch {
                    name: name.to_owned(),
                    remote: true,
                });
            }
        }
    }
    out
}

/// Record the branch `branch`'s pull request goes to, when that isn't the project's base branch (another task's), as
/// `gh pr create` reads it (`branch.<b>.gh-merge-base`), so an agent's pull request targets it even without `--base`.
/// None (or the project's base branch) clears it. Best effort.
pub async fn set_merge_base(
    g: &Git,
    repo: &str,
    branch: &str,
    base: Option<&str>,
    main_base: Option<&str>,
) {
    let key = format!("branch.{branch}.gh-merge-base");
    let _ = match base {
        Some(b) if Some(b) != main_base => g.run(repo, &["config", &key, b]).await,
        _ => g.run(repo, &["config", "--unset", &key]).await,
    };
}
