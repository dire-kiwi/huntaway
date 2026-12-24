//! Rebasing a task's own commits out of sight, moving its branch to them and pushing it.

use super::run::{Git, Tried, canonical};
use crate::github::gh;
use crate::platform::text::{secs, some};

/// So that a restack runs nothing of the repository's own.
const NO_HOOKS: [&str; 2] = ["-c", "core.hooksPath=/dev/null"];

/// What keeps a branch from being restacked, and what git said of it.
#[derive(Debug, Default, PartialEq)]
pub struct Conflicted {
    pub conflict: String,
    pub detail: String,
}
pub fn conflict(why: impl Into<String>) -> Conflicted {
    Conflicted { conflict: why.into(), detail: String::new() }
}
impl Conflicted {
    pub fn with(self, detail: impl Into<String>) -> Self {
        Self { detail: detail.into(), ..self }
    }
}

/// The commits `start..head` on top of `tip`, made in a worktree of their own: the last one's id.
pub async fn rebase(g: Git<'_>, start: &str, head: &str, tip: &str) -> Result<String, Conflicted> {
    let made = tempdir(g).map_err(|e| conflict("git rebase failed").with(e))?;
    let wt = format!("{made}/wt");
    let done = rebase_in(g, &wt, start, head, tip).await;
    g.holds(&["worktree", "remove", "--force", &wt]).await;
    let _ = tokio::fs::remove_dir_all(&made).await;
    g.holds(&["worktree", "prune"]).await;
    done
}
fn tempdir(g: Git<'_>) -> Tried<String> {
    let dir = std::env::temp_dir().join(format!("huntaway-restack-{}", crate::platform::text::random_hex(8)));
    std::fs::create_dir(&dir).map_err(|e| format!("can't make a folder to rebase in for {}: {e}", g.dir))?;
    let dir = dir.to_string_lossy().into_owned();
    Ok(canonical(&dir).unwrap_or(dir))
}
async fn rebase_in(g: Git<'_>, wt: &str, start: &str, head: &str, tip: &str) -> Result<String, Conflicted> {
    let failed = |e: String| conflict("git rebase failed").with(e);
    let added = g.command(&[&NO_HOOKS[..], &["worktree", "add", "--detach", "--quiet", wt, head]].concat()).run().await.map_err(failed)?;
    if !added.ok() {
        return Err(conflict("its commits couldn't be checked out to rebase them").with(added.stderr.trim()));
    }
    let there = Git { dir: wt, ..g };
    let mut run = there
        .command(&[&NO_HOOKS[..], &["rebase", "--no-autosquash", "--no-update-refs", "--quiet", "--onto", tip, start]].concat())
        .env("GIT_EDITOR", "true")
        .env("GIT_SEQUENCE_EDITOR", "true")
        .limit(secs(300));
    if !g.holds(&["var", "GIT_COMMITTER_IDENT"]).await {
        let author = g.ok(&["log", "-1", "--format=%an%n%ae", head]).await.unwrap_or_default();
        let mut lines = author.lines().map(some);
        let mut next = |otherwise: &str| lines.next().flatten().unwrap_or_else(|| otherwise.to_owned());
        run = run.env("GIT_COMMITTER_NAME", next("Huntaway"));
        run = run.env("GIT_COMMITTER_EMAIL", next("huntaway@localhost"));
    }
    let out = run.run().await.map_err(failed)?;
    if !out.ok() {
        there.holds(&["rebase", "--abort"]).await;
        let detail = format!("{}{}", out.stdout, out.stderr).trim().to_owned();
        let of_commits = detail.to_lowercase().contains("conflict");
        return Err(conflict(if of_commits { "its commits conflict with it" } else { "git rebase failed" }).with(detail));
    }
    there.out(&["rev-parse", "HEAD"]).await.map(|s| s.trim().to_owned()).map_err(failed)
}

/// Moves a branch, and the worktree it is checked out in.
pub async fn move_branch(g: Git<'_>, wt: Option<&str>, local: &str, to: &str, from: &str) -> Tried<()> {
    let out = match wt {
        Some(wt) => {
            let there = Git { dir: wt, ..g };
            if there.commit("HEAD").await.as_deref() != Some(from) {
                return Err(format!("{wt} isn't at {from}"));
            }
            there.command(&[&NO_HOOKS[..], &["reset", "--keep", "--quiet", to]].concat()).run().await?
        }
        None => g.command(&["update-ref", "-m", "huntaway: restack", local, to, from]).run().await?,
    };
    if out.ok() { Ok(()) } else { Err(out.stderr.trim().to_owned()) }
}

/// Where a branch is pushed, and what is there now.
pub struct Remote<'a> {
    pub name: &'a str,
    pub merge: &'a str,
    pub head: &'a str,
}
pub async fn push(g: Git<'_>, to: &Remote<'_>, head: &str, account: Option<&str>) -> Tried<()> {
    let env = match g.says(&["remote", "get-url", to.name]).await {
        Some(url) => gh::fetch_env(g.app, g.dir, account, &url).await,
        None => vec![],
    };
    let (lease, what) = (format!("--force-with-lease={}:{}", to.merge, to.head), format!("{head}:{}", to.merge));
    let out = g.command(&["push", "--quiet", "--no-verify", &lease, to.name, &what]).envs(env).limit(secs(120)).run().await;
    match out {
        Ok(out) if out.ok() => Ok(()),
        Ok(out) => Err(some(&out.stderr).unwrap_or_else(|| "git push failed".into())),
        Err(why) if why.contains("timed out") => Err("git push timed out".into()),
        Err(why) => Err(why),
    }
}
