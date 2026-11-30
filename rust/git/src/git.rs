//! Running git (apps/server/src/git/Git.ts; docs/plan/06-server.md, Git; inventory 04, section 2.1): `git -C <dir> …`
//! in the agents' environment with `GIT_TERMINAL_PROMPT=0`, so git never waits for credentials; `GIT_OPTIONAL_LOCKS=0`
//! for what polls a worktree (the Changes tab, checkpoints, the board's merge mark), so a read never takes the index
//! lock an agent's git may want. A non-zero exit is a result ([`Git::run`], [`Git::bytes`]); [`Git::ok`] turns it into
//! [`GitFailed`] with git's own message, as the old `git_ok`.
//!
//! Hooks are not switched off: the old server ran them for `worktree add` too.
//!
//! Git that is stopped before it ends (its request interrupted, its time up) is sent SIGTERM, then SIGKILL a few seconds
//! on ([`STOP_GRACE`]): on SIGTERM git removes its lock files, which SIGKILL would leave behind.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use huntaway_platform::proc::format_duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::paths::lines;

/// What is kept of a command's output by default: a patch is cut at 2,000,000 characters, a file diff refused past
/// 4 MiB.
pub const MAX_GIT_OUTPUT: usize = 64 * 1024 * 1024;

/// What is kept of git's stderr.
const MAX_STDERR: usize = 1024 * 1024;

/// How long a git command may run unless told otherwise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// The variables that point git at another repository, index or object store: cleared where the board's own git must
/// not follow them.
pub const GIT_LOCATION_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
];

/// A set of variables over the environment: a value sets one, None removes it. Later entries win.
pub type Env = Vec<(String, Option<String>)>;

/// The location variables, unset: for [`GitOptions::env`].
pub fn clear_location() -> Env {
    GIT_LOCATION_VARS
        .iter()
        .map(|n| ((*n).to_owned(), None))
        .collect()
}

/// Git could not be run, did not end in time, or ([`Git::ok`]) exited non-zero: `reason` is git's own message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{command}: {reason}")]
pub struct GitFailed {
    /// `git <args>`, cut to 200 characters.
    pub command: String,
    pub reason: String,
    /// The exit code; None when it did not start or was stopped.
    pub code: Option<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct GitOptions {
    /// Written to git's stdin (else it is empty).
    pub stdin: Option<Vec<u8>>,
    /// Default [`DEFAULT_TIMEOUT`].
    pub timeout: Option<Duration>,
    /// Set (or, None, removed) over the agents' environment.
    pub env: Env,
    /// `GIT_OPTIONAL_LOCKS=0`: for reads that poll a worktree, which must not take its index lock.
    pub no_locks: bool,
    /// Run in this folder instead of `-C <dir>` (`dir` is then left out of the arguments).
    pub bare: bool,
    /// Bytes kept of stdout (default [`MAX_GIT_OUTPUT`]); `truncated` says more was printed.
    pub max_bytes: Option<usize>,
}

impl GitOptions {
    /// With `text` on stdin.
    pub fn stdin(text: impl Into<Vec<u8>>) -> GitOptions {
        GitOptions {
            stdin: Some(text.into()),
            ..Default::default()
        }
    }

    /// `GIT_OPTIONAL_LOCKS=0` when `no_locks`.
    pub fn no_locks(no_locks: bool) -> GitOptions {
        GitOptions {
            no_locks,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOutput {
    pub code: i32,
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBytes {
    pub code: i32,
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
    /// stdout was longer than `max_bytes`.
    pub truncated: bool,
}

/// Bytes as text, as the TypeScript's `TextDecoder` reads them: invalid sequences replaced, a leading BOM dropped.
pub fn text(bytes: &[u8]) -> String {
    let s = String::from_utf8_lossy(bytes);
    match s.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => s.into_owned(),
    }
}

/// Reads a stream to its end, keeping its first `max` bytes; whether more came.
async fn collect(mut stream: impl AsyncRead + Unpin, max: usize) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return (kept, truncated),
            Ok(n) => {
                let room = max.saturating_sub(kept.len());
                if n > room {
                    truncated = true;
                }
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
    }
}

/// How long git has after SIGTERM to end before it's killed.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

/// A git process not yet waited for to its end. Dropped before that (its caller stopped waiting, a client's request
/// interrupted or its socket closed, or its time was up), it's sent SIGTERM, as the TypeScript's are, so git removes
/// its lock files (`.git/index.lock`) rather than leaving them to fail every later command in the worktree; then,
/// still there after [`STOP_GRACE`], SIGKILL. Waited for in the background, so its pid isn't reused meanwhile.
struct Running(Option<tokio::process::Child>);

impl Drop for Running {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        if let Some(pid) = child.id().and_then(|p| i32::try_from(p).ok()) {
            // SAFETY: kill(2) on the child's pid, which can't be reused until it is waited for; a failure is ignored.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => {
                rt.spawn(async move {
                    if tokio::time::timeout(STOP_GRACE, child.wait())
                        .await
                        .is_err()
                    {
                        let _ = child.kill().await;
                    }
                });
            }
            // No runtime to wait in (it is shutting down): killed now.
            Err(_) => {
                let _ = child.start_kill();
            }
        }
    }
}

/// Runs git. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Git {
    /// The agents' environment over the server's ([`huntaway_platform::config::ServerConfig::agent_env`]), and what a
    /// test adds (`GIT_CONFIG_GLOBAL=/dev/null`).
    env: Arc<Env>,
}

impl Git {
    pub fn new(agent_env: Env) -> Git {
        Git {
            env: Arc::new(agent_env),
        }
    }

    /// The environment git and scripts run with, over the server's.
    pub fn agent_env(&self) -> &Env {
        &self.env
    }

    /// `git -C dir args`: its output as bytes, and how it exited. Fails only when git could not run or timed out.
    pub async fn bytes(
        &self,
        dir: &str,
        args: &[&str],
        options: GitOptions,
    ) -> Result<GitBytes, GitFailed> {
        let command: String = std::iter::once("git")
            .chain(args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(200)
            .collect();
        let timeout = options.timeout.unwrap_or(DEFAULT_TIMEOUT);
        let mut cmd = Command::new("git");
        if options.bare {
            cmd.current_dir(dir);
        } else {
            cmd.arg("-C").arg(dir);
        }
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut env: Vec<(&str, Option<&str>)> = self
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_deref()))
            .collect();
        env.push(("GIT_TERMINAL_PROMPT", Some("0")));
        if options.no_locks {
            env.push(("GIT_OPTIONAL_LOCKS", Some("0")));
        }
        env.extend(options.env.iter().map(|(k, v)| (k.as_str(), v.as_deref())));
        for (k, v) in env {
            match v {
                Some(v) => cmd.env(k, v),
                None => cmd.env_remove(k),
            };
        }
        let max = options.max_bytes.unwrap_or(MAX_GIT_OUTPUT);
        let once = async {
            let mut child = Running(Some(cmd.spawn().map_err(|e| e.to_string())?));
            let running = child.0.as_mut().ok_or("git went")?;
            let stdin = running.stdin.take();
            let stdout = running.stdout.take();
            let stderr = running.stderr.take();
            let input = options.stdin.clone().unwrap_or_default();
            let write = async {
                if let Some(mut pipe) = stdin {
                    // Git closes a stdin it doesn't read: that's its business.
                    let _ = pipe.write_all(&input).await;
                }
            };
            let out = async {
                match stdout {
                    Some(s) => collect(s, max).await,
                    None => (vec![], false),
                }
            };
            let err = async {
                match stderr {
                    Some(s) => collect(s, MAX_STDERR).await.0,
                    None => vec![],
                }
            };
            let ((), out, err, status) = tokio::join!(write, out, err, running.wait());
            // Ended: nothing for `Running` to stop.
            child.0 = None;
            let status = status.map_err(|e| e.to_string())?;
            use std::os::unix::process::ExitStatusExt;
            let code = status
                .code()
                .or_else(|| status.signal().map(|s| 128 + s))
                .unwrap_or(-1);
            Ok::<_, String>(GitBytes {
                code,
                ok: code == 0,
                stdout: out.0,
                stderr: text(&err),
                truncated: out.1,
            })
        };
        match tokio::time::timeout(timeout, once).await {
            Ok(Ok(done)) => Ok(done),
            Ok(Err(e)) => Err(GitFailed {
                command,
                reason: format!("failed to run git: {e}"),
                code: None,
            }),
            Err(_) => Err(GitFailed {
                command,
                reason: format!("timed out after {}", format_duration(timeout)),
                code: None,
            }),
        }
    }

    /// `git -C dir args`: its output as text, and how it exited. Fails only when git could not run or timed out.
    pub async fn run_with(
        &self,
        dir: &str,
        args: &[&str],
        options: GitOptions,
    ) -> Result<GitOutput, GitFailed> {
        let out = self.bytes(dir, args, options).await?;
        Ok(GitOutput {
            code: out.code,
            ok: out.ok,
            stdout: text(&out.stdout),
            stderr: out.stderr,
        })
    }

    /// [`Git::run_with`] with no options.
    pub async fn run(&self, dir: &str, args: &[&str]) -> Result<GitOutput, GitFailed> {
        self.run_with(dir, args, GitOptions::default()).await
    }

    /// As `run`, failing with git's stderr on a non-zero exit: its stdout.
    pub async fn ok_with(
        &self,
        dir: &str,
        args: &[&str],
        options: GitOptions,
    ) -> Result<String, GitFailed> {
        let out = self.run_with(dir, args, options).await?;
        if !out.ok {
            return Err(GitFailed {
                command: std::iter::once("git")
                    .chain(args.iter().copied())
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(200)
                    .collect(),
                reason: out.stderr.trim().to_owned(),
                code: Some(out.code),
            });
        }
        Ok(out.stdout)
    }

    /// [`Git::ok_with`] with no options.
    pub async fn ok(&self, dir: &str, args: &[&str]) -> Result<String, GitFailed> {
        self.ok_with(dir, args, GitOptions::default()).await
    }

    /// Whether `dir` is in a git repository.
    pub async fn is_repo(&self, dir: &str) -> bool {
        self.run(dir, &["rev-parse", "--git-dir"])
            .await
            .map(|o| o.ok)
            .unwrap_or(false)
    }

    /// The branch checked out in `dir` (`symbolic-ref`), or None (detached, not a repository).
    pub async fn current_branch(&self, dir: &str) -> Option<String> {
        let o = self
            .run(dir, &["symbolic-ref", "--short", "HEAD"])
            .await
            .ok()?;
        let b = o.stdout.trim();
        (o.ok && !b.is_empty()).then(|| b.to_owned())
    }

    /// The commit `rev` names, if it names one.
    pub async fn commit(&self, repo: &str, rev: &str) -> Option<String> {
        let spec = format!("{rev}^{{commit}}");
        self.ok(repo, &["rev-parse", "--verify", "--quiet", &spec])
            .await
            .ok()
            .map(|s| s.trim().to_owned())
    }

    /// Whether commit `a` is in `b`'s history (or is `b`).
    pub async fn is_ancestor(&self, repo: &str, a: &str, b: &str) -> bool {
        self.run(repo, &["merge-base", "--is-ancestor", a, b])
            .await
            .map(|o| o.ok)
            .unwrap_or(false)
    }

    async fn worktree_list(&self, repo: &str) -> Option<Vec<String>> {
        let out = self
            .ok(repo, &["worktree", "list", "--porcelain"])
            .await
            .ok()?;
        Some(lines(&out).into_iter().map(str::to_owned).collect())
    }

    /// The worktree (main checkout included) that has `branch_ref` (`refs/heads/x`) checked out, if any.
    pub async fn checked_out_in(&self, repo: &str, branch_ref: &str) -> Option<String> {
        let list = self.worktree_list(repo).await?;
        let mut dir: Option<&str> = None;
        for line in &list {
            if let Some(d) = line.strip_prefix("worktree ") {
                dir = Some(d);
            } else if line.strip_prefix("branch ") == Some(branch_ref) {
                return dir.map(str::to_owned);
            }
        }
        None
    }

    /// Whether `dir` is one of `repo`'s worktrees (the main checkout included), by git's own list.
    pub async fn is_worktree_of(&self, repo: &str, dir: &str) -> bool {
        let Some(list) = self.worktree_list(repo).await else {
            return false;
        };
        let d = canonicalize(dir).unwrap_or_else(|| dir.to_owned());
        list.iter()
            .filter_map(|l| l.strip_prefix("worktree "))
            .any(|w| canonicalize(w).as_deref() == Some(d.as_str()))
    }

    /// Whether git takes `name` for a branch name (`git check-ref-format --branch`), run outside any repository so
    /// that `@{-1}` (the branch checked out before) isn't taken for the one it names.
    pub async fn valid_branch_name(&self, name: &str) -> bool {
        if name.contains("@{") {
            return false;
        }
        self.run_with(
            "/",
            &["check-ref-format", "--branch", name],
            GitOptions {
                bare: true,
                env: vec![("GIT_DIR".into(), None), ("GIT_WORK_TREE".into(), None)],
                ..Default::default()
            },
        )
        .await
        .map(|o| o.ok)
        .unwrap_or(false)
    }
}

/// The real path (`realpath`), or None when it can't be resolved (the old `canonicalize`).
pub fn canonicalize(path: &str) -> Option<String> {
    std::fs::canonicalize(path)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// [`canonicalize`], or the path as it is.
pub fn real(path: &str) -> String {
    canonicalize(path).unwrap_or_else(|| path.to_owned())
}
