//! The branch a base branch follows, fetching it, and where a new task branch starts from it
//! (apps/server/src/git/worktree/upstream.ts; inventory 04, section 2.3).

use std::time::Duration;

use crate::git::{Git, GitOptions};
use crate::github_access::GitHubAccess;
use crate::paths::{lines, plural};
use crate::worktree::failed::{WorktreeFailed, fail};

/// The branch a base branch follows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub remote: String,
    /// Its ref on the remote (`refs/heads/master`).
    pub merge: String,
    /// Where it's fetched to (`refs/remotes/origin/master`), or a local branch for an upstream in the repository
    /// itself (remote `.`).
    pub tracking: String,
}

impl Upstream {
    /// Its short name, e.g. `origin/master`.
    pub fn name(&self) -> String {
        let t = &self.tracking;
        t.strip_prefix("refs/remotes/")
            .or_else(|| t.strip_prefix("refs/heads/"))
            .unwrap_or(t)
            .to_owned()
    }
}

/// The repository's remotes.
pub(crate) async fn remotes(g: &Git, repo: &str) -> Vec<String> {
    match g.ok(repo, &["remote"]).await {
        Ok(out) => lines(&out)
            .into_iter()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_owned)
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The remote and branch `name` stands for when it's a remote's name, a slash and a branch.
pub async fn remote_branch(g: &Git, repo: &str, name: &str) -> Option<(String, String)> {
    let i = name.find('/')?;
    if i == 0 || i == name.len() - 1 {
        return None;
    }
    let (remote, rest) = (&name[..i], &name[i + 1..]);
    remotes(g, repo)
        .await
        .iter()
        .any(|r| r == remote)
        .then(|| (remote.to_owned(), rest.to_owned()))
}

/// `git config <key>`, trimmed; "" when unset or git fails.
pub(crate) async fn config(g: &Git, repo: &str, key: &str) -> String {
    g.run(repo, &["config", key])
        .await
        .map(|o| o.stdout.trim().to_owned())
        .unwrap_or_default()
}

/// The branch base branch `base` follows: its upstream or, for one without (pushed without `-u`, say, or only on the
/// remote), the branch of the same name on `origin` (or the only remote), if that was fetched before or there's no
/// local branch. A remote's branch named with it (`upstream/feature`, with no local branch of that name) is that branch
/// on that remote, fetched or not. None for a tag, a commit or `HEAD`.
pub async fn upstream(g: &Git, repo: &str, base: &str) -> Option<Upstream> {
    let local = format!("refs/heads/{base}");
    let has_local = g.commit(repo, &local).await.is_some();
    if !has_local && let Some((remote, rest)) = remote_branch(g, repo, base).await {
        return Some(Upstream {
            tracking: format!("refs/remotes/{base}"),
            remote,
            merge: format!("refs/heads/{rest}"),
        });
    }
    if has_local {
        let remote = config(g, repo, &format!("branch.{base}.remote")).await;
        let merge = config(g, repo, &format!("branch.{base}.merge")).await;
        if !remote.is_empty() && !merge.is_empty() {
            let tracking = g
                .ok(repo, &["for-each-ref", "--format=%(upstream)", &local])
                .await
                .map(|s| s.trim().to_owned())
                .unwrap_or_default();
            if tracking.is_empty() {
                return None;
            }
            return Some(Upstream {
                remote,
                merge,
                tracking,
            });
        }
    } else if base == "HEAD" || g.commit(repo, base).await.is_some() {
        return None;
    }
    let all = remotes(g, repo).await;
    let remote = if all.iter().any(|r| r == "origin") {
        "origin".to_owned()
    } else if all.len() == 1 {
        all[0].clone()
    } else {
        return None;
    };
    let tracking = format!("refs/remotes/{remote}/{base}");
    if has_local && g.commit(repo, &tracking).await.is_none() {
        return None;
    }
    Some(Upstream {
        remote,
        merge: local,
        tracking,
    })
}

/// How long a fetch may take, authenticating included.
const FETCH_LIMIT: Duration = Duration::from_secs(60);

/// `git fetch --quiet --no-tags <options…> <remote> <what…>`, authenticated as `account` for an HTTPS GitHub remote
/// (`GitHubAccess::fetch_env`), stopped after a minute.
#[allow(clippy::too_many_arguments)]
async fn fetch_from(
    g: &Git,
    gh: &dyn GitHubAccess,
    repo: &str,
    remote: &str,
    what: &[&str],
    account: Option<&str>,
    failed: &str,
    options: &[&str],
) -> Result<(), WorktreeFailed> {
    let body = async {
        let url = g
            .run(repo, &["remote", "get-url", remote])
            .await
            .map(|o| {
                if o.ok {
                    o.stdout.trim().to_owned()
                } else {
                    String::new()
                }
            })
            .unwrap_or_default();
        let env = if url.is_empty() {
            Vec::new()
        } else {
            gh.fetch_env(repo, account, &url).await
        };
        let mut args = vec!["fetch", "--quiet", "--no-tags"];
        args.extend_from_slice(options);
        args.push(remote);
        args.extend_from_slice(what);
        let out = g
            .run_with(
                repo,
                &args,
                GitOptions {
                    env,
                    timeout: Some(FETCH_LIMIT),
                    ..Default::default()
                },
            )
            .await;
        match out {
            Ok(o) if o.ok => Ok(()),
            Ok(o) => fail(format!("{failed} failed: {}", o.stderr.trim())),
            Err(e) if e.code.is_none() && e.reason.starts_with("timed out") => {
                fail(format!("git fetch {remote} timed out"))
            }
            Err(e) => fail(format!("{failed} failed: {}", e.reason)),
        }
    };
    match tokio::time::timeout(FETCH_LIMIT, body).await {
        Ok(r) => r,
        Err(_) => fail(format!("git fetch {remote} timed out")),
    }
}

/// Fetch `up` (unless it's in the repository itself).
pub async fn fetch_upstream(
    g: &Git,
    gh: &dyn GitHubAccess,
    repo: &str,
    up: &Upstream,
    account: Option<&str>,
) -> Result<(), WorktreeFailed> {
    if up.remote == "." {
        return Ok(());
    }
    let spec = format!("+{}:{}", up.merge, up.tracking);
    fetch_from(
        g,
        gh,
        repo,
        &up.remote,
        &[&spec],
        account,
        &format!("git fetch {}", up.remote),
        &[],
    )
    .await
}

/// Fetch base branch `base`'s upstream (see [`upstream`]), returning its name (e.g. `origin/master`), or None when it
/// has none.
pub async fn fetch_base(
    g: &Git,
    gh: &dyn GitHubAccess,
    repo: &str,
    base: &str,
    account: Option<&str>,
) -> Result<Option<String>, WorktreeFailed> {
    let Some(up) = upstream(g, repo, base).await else {
        return Ok(None);
    };
    fetch_upstream(g, gh, repo, &up, account).await?;
    Ok(Some(up.name()))
}

/// Fetch commit `sha` (in full) from `remote`, as a pull request's head or a commit a task starts from, so it's in the
/// repository; the branch made from it keeps it.
pub async fn fetch_commit(
    g: &Git,
    gh: &dyn GitHubAccess,
    repo: &str,
    remote: &str,
    sha: &str,
    account: Option<&str>,
) -> Result<(), WorktreeFailed> {
    if g.commit(repo, sha).await.is_some() {
        return Ok(());
    }
    fetch_from(
        g,
        gh,
        repo,
        remote,
        &[sha],
        account,
        &format!("git fetch {remote} {sha}"),
        &["--no-write-fetch-head"],
    )
    .await
}

/// What a task branched from base branch `base` is compared with to find its own work: the newer of the local branch
/// and its upstream as last fetched, as [`start_point`] picks (the upstream when they've diverged), without fetching.
/// The upstream when there's no local branch, and `base` as is when it has no upstream or that was never fetched.
pub async fn compare_ref(g: &Git, repo: &str, base: &str) -> String {
    let Some(up) = upstream(g, repo, base).await else {
        return base.to_owned();
    };
    let Some(theirs) = g.commit(repo, &up.tracking).await else {
        return base.to_owned();
    };
    if let Some(ours) = g.commit(repo, &format!("refs/heads/{base}")).await
        && g.is_ancestor(repo, &theirs, &ours).await
    {
        return base.to_owned();
    }
    up.name()
}

/// A thread note's level (`info`, `warn`, `error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteLevel {
    Info,
    Warn,
    Error,
}

impl NoteLevel {
    /// As a thread notice's level: `warn` is `warning`.
    pub fn level(self) -> crate::board::Level {
        match self {
            NoteLevel::Info => crate::board::Level::Info,
            NoteLevel::Warn => crate::board::Level::Warning,
            NoteLevel::Error => crate::board::Level::Error,
        }
    }
}

/// A thread event: level, text and detail.
pub type Note = (NoteLevel, String, Option<String>);

/// Where a new task branch starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    /// The commit, or `base` as given when it has no upstream.
    pub rev: String,
    /// What it is, for the task log: `master` or `origin/master`.
    pub from: String,
    pub notes: Vec<Note>,
}

/// Where a task branch from base branch `base` starts: the newer of the local branch and its upstream (fetched first),
/// so it starts from the latest commit even when the local branch is behind and can't be fast-forwarded (it's checked
/// out with changes in the way, say). The local branch is fast-forwarded when it can be. When the two have diverged
/// it's the upstream, which is where the task's pull request goes; when the local branch is ahead (with commits that
/// aren't pushed), it's the local branch. If the fetch fails, it goes by the last one.
pub async fn start_point(
    g: &Git,
    gh: &dyn GitHubAccess,
    repo: &str,
    base: &str,
    account: Option<&str>,
) -> Start {
    let mut notes: Vec<Note> = Vec::new();
    let start = |rev: &str, from: &str, notes: Vec<Note>| Start {
        rev: rev.to_owned(),
        from: from.to_owned(),
        notes,
    };
    let Some(up) = upstream(g, repo, base).await else {
        return start(base, base, notes);
    };
    let name = up.name();
    if let Err(e) = fetch_upstream(g, gh, repo, &up, account).await {
        notes.push((
            NoteLevel::Warn,
            format!("Could not fetch {name}; branching from the copy fetched before"),
            Some(e.reason),
        ));
    }
    let Some(theirs) = g.commit(repo, &up.tracking).await else {
        return start(base, base, notes);
    };
    let local = format!("refs/heads/{base}");
    let Some(ours) = g.commit(repo, &local).await else {
        return start(&theirs, &name, notes);
    };
    if g.is_ancestor(repo, &theirs, &ours).await {
        return start(&ours, base, notes);
    }
    let count = |range: String| async move {
        g.ok(repo, &["rev-list", "--count", &range])
            .await
            .map(|s| s.trim().to_owned())
            .unwrap_or_else(|_| "?".into())
    };
    if !g.is_ancestor(repo, &ours, &theirs).await {
        let n = count(format!("{theirs}..{ours}")).await;
        notes.push((
            NoteLevel::Warn,
            format!(
                "{base} has diverged from {name}; branching from {name}, without the {n} commit{} only {base} has",
                plural(&n)
            ),
            None,
        ));
        return start(&theirs, &name, notes);
    }
    let n = count(format!("{ours}..{theirs}")).await;
    let pulled = match g.checked_out_in(repo, &local).await {
        Some(dir) => {
            g.ok(&dir, &["merge", "--ff-only", "--quiet", &theirs])
                .await
        }
        None => {
            g.ok(
                repo,
                &[
                    "update-ref",
                    "-m",
                    "huntaway: pull before worktree",
                    &local,
                    &theirs,
                    &ours,
                ],
            )
            .await
        }
    };
    match pulled {
        Ok(_) => {
            notes.push((
                NoteLevel::Info,
                format!("Pulled {base} from {name} ({n} new commit{})", plural(&n)),
                None,
            ));
            start(&theirs, base, notes)
        }
        Err(e) => {
            notes.push((
                NoteLevel::Info,
                format!(
                    "Branching from {name}, {n} commit{} ahead of {base}, which couldn't be fast-forwarded",
                    plural(&n)
                ),
                Some(format!("{} failed: {}", e.command, e.reason)),
            ));
            start(&theirs, &name, notes)
        }
    }
}
