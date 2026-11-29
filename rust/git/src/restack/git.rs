//! The git a restack runs (apps/server/src/git/restack/git.ts; huntaway's git/worktree/restack.ts `rebase`,
//! `move_branch`, `push`, `merge_base`): a rebase of a level's own commits in a throwaway worktree of its own, with the
//! repository's hooks off; its branch moved with an old-value check; and a push with a lease on the remote head the
//! restack read.

use std::time::Duration;

use crate::git::{Git, GitOptions};
use crate::github_access::GitHubAccess;

/// Git without the repository's hooks, which are the agent's checks of its own work, not the board's to run.
pub const NO_HOOKS: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];

/// How long a rebase may take.
const REBASE_LIMIT: Duration = Duration::from_secs(5 * 60);
/// How long a push may take.
const PUSH_LIMIT: Duration = Duration::from_secs(120);

/// Why a restack can't be done by the board: its agent is asked to (or the user, after it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflicted {
    pub conflict: String,
    pub detail: Option<String>,
}

impl Conflicted {
    pub fn new(conflict: impl Into<String>) -> Conflicted {
        Conflicted {
            conflict: conflict.into(),
            detail: None,
        }
    }

    pub fn with(conflict: impl Into<String>, detail: impl Into<String>) -> Conflicted {
        Conflicted {
            conflict: conflict.into(),
            detail: Some(detail.into()),
        }
    }
}

fn with_hooks_off<'a>(args: &[&'a str]) -> Vec<&'a str> {
    NO_HOOKS
        .iter()
        .copied()
        .chain(args.iter().copied())
        .collect()
}

/// The output of `git merge-base a b` in `repo`, if it has one.
pub async fn merge_base(g: &Git, repo: &str, a: &str, b: &str) -> Option<String> {
    match g.run(repo, &["merge-base", a, b]).await {
        Ok(o) if o.ok => Some(o.stdout.trim().to_owned()),
        _ => None,
    }
}

/// Rebase the commits `start..head` of `repo` onto `tip` in a detached worktree of its own under a temp folder
/// (`huntaway-restack-`), which goes again after: the new head, or why it couldn't. The task's own worktree isn't
/// touched.
pub async fn rebase(
    g: &Git,
    repo: &str,
    start: &str,
    head: &str,
    tip: &str,
) -> Result<String, Conflicted> {
    let dir = std::env::temp_dir().join(format!("huntaway-restack-{}", uuid::Uuid::new_v4()));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Err(Conflicted::with("git rebase failed", e.to_string()));
    }
    let wt = dir.join("wt").to_string_lossy().into_owned();
    let out = rebase_in(g, repo, &wt, start, head, tip).await;
    let _ = g.run(repo, &["worktree", "remove", "--force", &wt]).await;
    let _ = g.run(repo, &["worktree", "prune"]).await;
    let _ = std::fs::remove_dir_all(&dir);
    out
}

async fn rebase_in(
    g: &Git,
    repo: &str,
    wt: &str,
    start: &str,
    head: &str,
    tip: &str,
) -> Result<String, Conflicted> {
    let failed = |e: crate::git::GitFailed| Conflicted::with("git rebase failed", e.reason);
    let added = g
        .run(
            repo,
            &with_hooks_off(&["worktree", "add", "--detach", "--quiet", wt, head]),
        )
        .await
        .map_err(failed)?;
    if !added.ok {
        return Err(Conflicted::with(
            "its commits couldn't be checked out to rebase them",
            added.stderr.trim(),
        ));
    }
    // Commits are made as the repository's user, or else as their author.
    let mut env: crate::git::Env = vec![
        ("GIT_EDITOR".into(), Some("true".into())),
        ("GIT_SEQUENCE_EDITOR".into(), Some("true".into())),
    ];
    if !g
        .run(repo, &["var", "GIT_COMMITTER_IDENT"])
        .await
        .map_err(failed)?
        .ok
    {
        let who = g
            .run(repo, &["log", "-1", "--format=%an%n%ae", head])
            .await
            .map_err(failed)?
            .stdout;
        let mut parts = who.split('\n');
        let name = parts.next().filter(|n| !n.is_empty()).unwrap_or("Huntaway");
        let email = parts
            .next()
            .filter(|e| !e.is_empty())
            .unwrap_or("huntaway@localhost");
        env.push(("GIT_COMMITTER_NAME".into(), Some(name.to_owned())));
        env.push(("GIT_COMMITTER_EMAIL".into(), Some(email.to_owned())));
    }
    let out = g
        .run_with(
            wt,
            &with_hooks_off(&[
                "rebase",
                "--no-autosquash",
                "--no-update-refs",
                "--quiet",
                "--onto",
                tip,
                start,
            ]),
            GitOptions {
                env,
                timeout: Some(REBASE_LIMIT),
                ..Default::default()
            },
        )
        .await
        .map_err(failed)?;
    if !out.ok {
        let _ = g.run(wt, &["rebase", "--abort"]).await;
        let detail = format!("{}{}", out.stdout, out.stderr).trim().to_owned();
        let conflict = if detail.to_lowercase().contains("conflict") {
            "its commits conflict with it"
        } else {
            "git rebase failed"
        };
        return Err(Conflicted::with(conflict, detail));
    }
    Ok(g.ok(wt, &["rev-parse", "HEAD"])
        .await
        .map_err(failed)?
        .trim()
        .to_owned())
}

/// Move branch `local` (`refs/heads/…`) from `from` to `to`: in the worktree it's checked out in, if any (`wt`),
/// keeping what's there (`reset --keep`), else only if it's still at `from`. Why not, if it couldn't.
pub async fn move_branch(
    g: &Git,
    repo: &str,
    wt: Option<&str>,
    local: &str,
    to: &str,
    from: &str,
) -> Option<String> {
    let out = match wt {
        Some(wt) => {
            if g.commit(wt, "HEAD").await.as_deref() != Some(from) {
                return Some(format!("{wt} isn't at {from}"));
            }
            g.run(wt, &with_hooks_off(&["reset", "--keep", "--quiet", to]))
                .await
        }
        None => {
            g.run(
                repo,
                &["update-ref", "-m", "huntaway: restack", local, to, from],
            )
            .await
        }
    };
    match out {
        Ok(o) if o.ok => None,
        Ok(o) => Some(o.stderr.trim().to_owned()),
        Err(e) => Some(e.reason),
    }
}

/// Push `head` to `merge` (`refs/heads/…`) on `remote`, with a lease on `expected` (what it was when read), hooks
/// off, authenticated as `account` as fetches are: None if it went, else why not.
#[allow(clippy::too_many_arguments)]
pub async fn push(
    g: &Git,
    gh: &dyn GitHubAccess,
    repo: &str,
    remote: &str,
    merge: &str,
    head: &str,
    expected: &str,
    account: Option<&str>,
) -> Option<String> {
    let url = match g.run(repo, &["remote", "get-url", remote]).await {
        Ok(o) if o.ok => o.stdout.trim().to_owned(),
        _ => String::new(),
    };
    let env = if url.is_empty() {
        vec![]
    } else {
        gh.fetch_env(repo, account, &url).await
    };
    let lease = format!("--force-with-lease={merge}:{expected}");
    let spec = format!("{head}:{merge}");
    let out = g
        .run_with(
            repo,
            &["push", "--quiet", "--no-verify", &lease, remote, &spec],
            GitOptions {
                env,
                timeout: Some(PUSH_LIMIT),
                ..Default::default()
            },
        )
        .await;
    match out {
        Ok(o) if o.ok => None,
        Ok(o) => {
            let e = o.stderr.trim();
            Some(if e.is_empty() {
                "git push failed".to_owned()
            } else {
                e.to_owned()
            })
        }
        Err(e) if e.code.is_none() && e.reason.starts_with("timed out") => {
            Some("git push timed out".to_owned())
        }
        Err(e) => Some(e.reason),
    }
}
