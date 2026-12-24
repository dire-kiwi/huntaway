//! A project's setup and teardown scripts.

use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

use super::run::Tried;
use crate::app::Inner;
use crate::contract::types::{Project, Task};
use crate::platform::proc::{code, proc, signal_group};
use crate::platform::text::{cut, secs};

pub const LIMIT: Duration = secs(30 * 60);

async fn keep(pipe: Option<impl AsyncRead + Unpin>, into: &Mutex<Vec<u8>>) {
    let Some(mut pipe) = pipe else { return };
    let mut buf = vec![0; 16 * 1024];
    while let Ok(n @ 1..) = pipe.read(&mut buf).await {
        into.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(&buf[..n]);
    }
}

/// Runs a script to its end, and answers with what it wrote. What it leaves running in the background stays.
pub async fn run(app: &Inner, script: &str, cwd: &str, env: &[(&str, String)], limit: Duration) -> Tried<String> {
    let env = env.iter().map(|(k, v)| ((*k).to_owned(), Some(v.clone())));
    let mut command = proc("bash").args(["-c", script]).cwd(cwd).envs(app.config.agent_env()).envs(env).command();
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = command.spawn().map_err(|e| format!("failed to run script: {e}"))?;
    let (pid, out, err) = (child.id(), child.stdout.take(), child.stderr.take());
    let said: [Mutex<Vec<u8>>; 2] = Default::default();
    let log = || said.iter().map(|m| String::from_utf8_lossy(&m.lock().unwrap_or_else(PoisonError::into_inner)).into_owned()).collect::<String>();
    let all = async { tokio::join!(keep(out, &said[0]), keep(err, &said[1]), child.wait()).2 };
    match tokio::time::timeout(limit, all).await {
        Err(_) => {
            pid.map(|p| signal_group(p, libc::SIGKILL));
            Err(format!("script still running after {}m; stopped it\n{}", limit.as_secs() / 60, cut(&log(), 8000)))
        }
        Ok(Err(e)) => Err(format!("failed to run script: {e}")),
        Ok(Ok(status)) if status.success() => Ok(log()),
        Ok(Ok(status)) => Err(format!("script exited with exit status: {}\n{}", code(status), cut(&log(), 8000))),
    }
}

/// What a project's scripts are told in their environment.
pub fn env(project: &Project, task: &Task, wt: &str, branch: &str) -> [(&'static str, String); 6] {
    [
        ("IA_REPO_PATH", project.repo_path.clone()),
        ("IA_WORKTREE_PATH", wt.into()),
        ("IA_BRANCH", branch.into()),
        ("IA_TASK_ID", task.id.clone()),
        ("IA_TASK_NUMBER", task.number.to_string()),
        ("IA_PROJECT_KEY", project.key.clone()),
    ]
}
