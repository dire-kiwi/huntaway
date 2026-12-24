//! Starting this server again, perhaps as another version of itself: one such job at a time, with a log that clients
//! follow. It becomes the new program in place, so its process id stays, and the runs carry on under their shims.

use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use serde_json::json;

use crate::app::App;
use crate::contract::types::{ConflictReason, RestartJob, RestartPhase};
use crate::error::{Res, conflict};
use crate::platform::lock::held;
use crate::platform::proc::proc;
use crate::platform::text::tail;

const LOG_MOST: usize = 200_000;
const LOG_KEEP: usize = 150_000;
/// Set for a server that another one became: it has that one's children.
const TOOK_OVER: &str = "HUNTAWAY_TOOK_OVER";
/// Of its environment, what is only for the server it was given to.
const ONCE: [&str; 1] = ["HUNTAWAY_SKIP_DB_BACKUP_ONCE"];

/// A program to become.
#[derive(Clone, Debug, PartialEq)]
pub struct Next {
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

pub fn current(app: &App) -> Option<RestartJob> {
    held(&app.update.job).clone()
}
pub fn phase(app: &App, to: RestartPhase, error: Option<&str>) {
    if let Some(job) = &mut *held(&app.update.job) {
        (job.phase, job.error) = (to, error.map(str::to_owned));
    }
    app.events.publish(json!({"type": "restart", "phase": to, "error": error}));
}
pub fn log(app: &App, line: &str) {
    if let Some(job) = &mut *held(&app.update.job) {
        job.log.push_str(line);
        job.log.push('\n');
        if job.log.len() > LOG_MOST {
            job.log = tail(&job.log, LOG_KEEP).to_owned();
        }
    }
    app.events.publish(json!({"type": "restart_log", "line": line}));
}

/// Refuses while there is one.
pub fn is_free(app: &App) -> Res<()> {
    match current(app) {
        Some(job) if job.phase != RestartPhase::Failed => Err(conflict(ConflictReason::RestartInProgress, "a restart is already in progress")),
        _ => Ok(()),
    }
}

pub fn begin(app: &App, work: impl Future<Output = Result<(), String>> + Send + 'static) -> Res<()> {
    {
        let mut job = held(&app.update.job);
        if job.as_ref().is_some_and(|j| j.phase != RestartPhase::Failed) {
            return Err(conflict(ConflictReason::RestartInProgress, "a restart is already in progress"));
        }
        *job = Some(RestartJob { phase: RestartPhase::Starting, log: String::new(), error: None });
    }
    let app = app.clone();
    tokio::spawn(async move {
        if let Err(why) = work.await {
            crate::error!("update", "restart failed: {why}");
            phase(&app, RestartPhase::Failed, Some(&why));
        }
    });
    Ok(())
}

/// Becomes this program, with what this server was started with. It answers only when it couldn't, with why.
pub async fn restart_into(app: &App, exe: &str, env: Vec<(String, String)>) -> String {
    phase(app, RestartPhase::Restarting, None);
    // For the clients to hear of it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let args = std::iter::once("serve".to_owned()).chain(app.config.args.iter().cloned()).collect();
    let next = Next { exe: exe.to_owned(), args, env };
    #[cfg(test)]
    return {
        held(&app.update.became).push(next);
        "a test doesn't become another program".into()
    };
    #[cfg(not(test))]
    become_it(&next)
}

pub fn become_it(next: &Next) -> String {
    use std::os::unix::process::CommandExt;
    let failed = |why: String| format!("failed to exec {}: {why}", next.exe);
    match std::fs::metadata(&next.exe) {
        Err(e) => return failed(e.to_string()),
        Ok(info) if !info.is_file() => return failed("Permission denied (not a file)".into()),
        Ok(info) if info.permissions().mode() & 0o111 == 0 => return failed("Permission denied (not executable)".into()),
        Ok(_) => {}
    }
    crate::info!("update", "re-executing {}", next.exe);
    let mut command = std::process::Command::new(&next.exe);
    command.args(&next.args).envs(next.env.iter().cloned()).env(TOOK_OVER, "1");
    for name in ONCE {
        command.env_remove(name);
    }
    failed(command.exec().to_string())
}

/// Waits for the children of the server this one took over from, so that they don't stay as zombies once they end.
pub fn adopt() {
    if std::env::var_os(TOOK_OVER).is_none() {
        return;
    }
    let own = std::process::id();
    let list = async move {
        let all = proc("ps").args(["-A", "-o", "pid=,ppid="]).run().await?;
        let child = |line: &str| {
            let (pid, parent) = line.trim().split_once(char::is_whitespace)?;
            (parent.trim().parse() == Ok(own)).then(|| pid.parse::<libc::pid_t>().ok())?
        };
        for pid in all.stdout.lines().filter_map(child) {
            std::thread::spawn(move || {
                let mut status = 0;
                // SAFETY: `status` outlives the call. A pid that isn't a child of ours (`ps` itself) answers at once.
                unsafe { libc::waitpid(pid, &raw mut status, 0) };
            });
        }
        Ok::<(), String>(())
    };
    tokio::spawn(async move {
        if let Err(e) = list.await {
            crate::warn!("update", "looking for the children of the server before this one: {e}");
        }
    });
}
