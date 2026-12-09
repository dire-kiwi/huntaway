//! Running a project's scripts with bash (apps/server/src/git/worktree/scripts.ts; inventory 04, section 2.5): setup
//! and teardown scripts in a worktree, status scripts in a worktree or the repository.

use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::proc::format_duration;
use huntaway_store::rows::project::ProjectRow;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::git::{Env, text};
use crate::paths::truncate;
use crate::worktree::failed::WorktreeFailed;

/// How long a setup or teardown script may run (an install or a build, say): it holds the task's worktree lock
/// meanwhile, so one that hangs is stopped.
pub const SCRIPT_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Kills a process group when dropped, unless disarmed: a script whose caller stopped waiting goes with what it
/// started.
struct Group(Option<i32>);

impl Group {
    fn kill(&mut self) {
        if let Some(pgid) = self.0.take() {
            // SAFETY: kill(2) with a negative pid signals the group; a group that is gone gives ESRCH, ignored.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.kill();
    }
}

async fn keep(mut stream: impl AsyncRead + Unpin, into: Arc<Mutex<Vec<u8>>>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match stream.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => into
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend_from_slice(&buf[..n]),
        }
    }
}

/// Run `script` with `bash -c` in `cwd`, in a process group of its own, with `env` over the agents' environment
/// `agent_env`, and return what it printed (stdout, then stderr). One that runs over `limit` is stopped with
/// everything it started (`SIGKILL` to its group); one that fails fails with its status and the first 8,000 bytes of
/// its output. What a script that succeeded left running was started to outlive it, and is left alone.
pub async fn run_script(
    agent_env: &Env,
    script: &str,
    cwd: &str,
    env: &[(String, String)],
    limit: Duration,
) -> Result<String, WorktreeFailed> {
    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(script)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    for (k, v) in agent_env {
        match v {
            Some(v) => cmd.env(k, v),
            None => cmd.env_remove(k),
        };
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| WorktreeFailed::new(format!("failed to run script: {e}")))?;
    let mut group = Group(child.id().map(|id| id as i32));
    let out = Arc::new(Mutex::new(Vec::new()));
    let err = Arc::new(Mutex::new(Vec::new()));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let ran = {
        let (out, err) = (out.clone(), err.clone());
        async move {
            let o = async {
                if let Some(s) = stdout {
                    keep(s, out).await
                }
            };
            let e = async {
                if let Some(s) = stderr {
                    keep(s, err).await
                }
            };
            let ((), (), status) = tokio::join!(o, e, child.wait());
            status
        }
    };
    let ran = tokio::time::timeout(limit, ran).await;
    let log = || {
        let mut all = out.lock().unwrap_or_else(|e| e.into_inner()).clone();
        all.extend_from_slice(&err.lock().unwrap_or_else(|e| e.into_inner()));
        text(&all)
    };
    match ran {
        Err(_) => {
            group.kill();
            Err(WorktreeFailed::new(format!(
                "script still running after {}; stopped it\n{}",
                format_duration(limit),
                truncate(&log(), 8000)
            )))
        }
        Ok(Err(e)) => Err(WorktreeFailed::new(format!(
            "script exited with {e}\n{}",
            truncate(&log(), 8000)
        ))),
        Ok(Ok(status)) if !status.success() => {
            // The old server's text: Rust's `ExitStatus` ("exit status: 1", "signal: 9 (SIGKILL)").
            group.kill();
            Err(WorktreeFailed::new(format!(
                "script exited with {status}\n{}",
                truncate(&log(), 8000)
            )))
        }
        Ok(Ok(_)) => {
            // It finished: anything it left running in its group was started to outlive it.
            group.0 = None;
            Ok(log())
        }
    }
}

/// The setup and teardown scripts' variables, for the task with `id` and `number`.
pub fn script_env(
    project: &ProjectRow,
    id: &str,
    number: i64,
    wt: &str,
    branch: &str,
) -> Vec<(String, String)> {
    vec![
        ("IA_REPO_PATH".into(), project.repo_path.clone()),
        ("IA_WORKTREE_PATH".into(), wt.to_owned()),
        ("IA_BRANCH".into(), branch.to_owned()),
        ("IA_TASK_ID".into(), id.to_owned()),
        ("IA_TASK_NUMBER".into(), number.to_string()),
        ("IA_PROJECT_KEY".into(), project.key.clone()),
    ]
}
