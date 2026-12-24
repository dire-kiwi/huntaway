//! Running git: never asking for a password, and never in the repository of whoever started the server.

use std::path::Path;

use crate::app::Inner;
use crate::error::{Error, Res, unavailable};
use crate::platform::proc::{Out, Proc, proc};
use crate::platform::text::{head, some};

pub const MAX_OUTPUT: usize = 64 * 1024 * 1024;
/// What points git at a repository, which a program it runs may have been given for another.
pub const LOCATION_VARS: [&str; 6] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR", "GIT_NAMESPACE"];

#[derive(Clone, Copy)]
pub struct Git<'a> {
    app: &'a Inner,
    dir: &'a str,
}
/// Git in a folder.
pub fn git<'a>(app: &'a Inner, dir: &'a str) -> Git<'a> {
    Git { app, dir }
}

pub fn failed(why: impl Into<String>) -> Error {
    unavailable("git", why)
}

impl Git<'_> {
    /// The command, to give more to before it runs.
    pub fn command(&self, args: &[&str]) -> Proc {
        self.bare().args(["-C", self.dir]).args(args.iter().copied())
    }
    fn bare(&self) -> Proc {
        proc("git").envs(self.app.config.agent_env()).env("GIT_TERMINAL_PROMPT", "0")
    }
    pub async fn run(&self, args: &[&str]) -> Res<Out> {
        self.command(args).run().await.map_err(failed)
    }
    /// What it wrote, when it went well.
    pub async fn ok(&self, args: &[&str]) -> Res<String> {
        let out = self.run(args).await?;
        if out.ok() { Ok(out.stdout) } else { Err(failed(format!("git {}: {}", head(&args.join(" "), 200), out.stderr.trim()))) }
    }
    /// Without the lines' last break and the spaces around it; none when it failed or wrote nothing.
    pub async fn says(&self, args: &[&str]) -> Option<String> {
        self.ok(args).await.ok().and_then(|s| some(&s))
    }
    /// Whether it went well.
    pub async fn holds(&self, args: &[&str]) -> bool {
        self.run(args).await.is_ok_and(|o| o.ok())
    }

    pub async fn is_repo(&self) -> bool {
        self.holds(&["rev-parse", "--git-dir"]).await
    }
    pub async fn current_branch(&self) -> Option<String> {
        self.says(&["symbolic-ref", "--short", "HEAD"]).await
    }
    pub async fn commit(&self, rev: &str) -> Option<String> {
        self.says(&["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).await
    }
    pub async fn is_ancestor(&self, a: &str, b: &str) -> bool {
        self.holds(&["merge-base", "--is-ancestor", a, b]).await
    }

    /// Its worktrees, each with the branch (as a ref) it is on.
    pub async fn worktrees(&self) -> Option<Vec<(String, Option<String>)>> {
        let listed = self.ok(&["worktree", "list", "--porcelain"]).await.ok()?;
        let mut all: Vec<(String, Option<String>)> = vec![];
        for line in listed.lines() {
            if let Some(dir) = line.strip_prefix("worktree ") {
                all.push((dir.into(), None));
            } else if let (Some(branch), Some(last)) = (line.strip_prefix("branch "), all.last_mut()) {
                last.1 = Some(branch.into());
            }
        }
        Some(all)
    }
    pub async fn checked_out_in(&self, branch_ref: &str) -> Option<String> {
        self.worktrees().await?.into_iter().find(|(_, on)| on.as_deref() == Some(branch_ref)).map(|(dir, _)| dir)
    }
    pub async fn has_worktree(&self, dir: &str) -> bool {
        let real = |p: &str| canonical(p).unwrap_or_else(|| p.to_owned());
        let dir = real(dir);
        self.worktrees().await.is_some_and(|all| all.iter().any(|(d, _)| canonical(d).as_deref() == Some(&dir)))
    }

    pub async fn valid_branch_name(&self, name: &str) -> bool {
        !name.contains("@{")
            && self.bare().args(["check-ref-format", "--branch", name]).cwd("/").without("GIT_DIR").without("GIT_WORK_TREE").run().await.is_ok_and(|o| o.ok())
    }
}

pub fn canonical(path: &str) -> Option<String> {
    Path::new(path).canonicalize().ok().map(|p| p.to_string_lossy().into_owned())
}
