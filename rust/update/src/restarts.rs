//! The one restart (or update) job of this server (apps/server/src/update/Restarts.ts), which every way of restarting
//! goes through, and its `restart` and `restart_log` events. A job only ends by failing (it restarts the server
//! otherwise), and its failure is shown in its `failed` phase.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::events::Events;
use huntaway_protocol::contracts::errors::ConflictReason;
use huntaway_protocol::contracts::update::{RestartJob, RestartPhase};
use huntaway_protocol::errors::RpcError;
use serde_json::Value;

use crate::supervisor::{Supervisor, restart_args};

/// The log's tail is kept: a build's output can be long.
const LOG_MAX: usize = 200_000;
const LOG_KEEP: usize = 150_000;

/// How long a restart waits before it execs, so the websocket delivers the last events.
pub const LAST_EVENTS: Duration = Duration::from_millis(300);

/// A job that stopped short: why, for its `failed` phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobFailed(pub String);

pub struct Restarts {
    events: Arc<Events>,
    pub supervisor: Supervisor,
    /// This server's arguments, which a restart gives the next one.
    args: Vec<String>,
    job: Mutex<Option<RestartJob>>,
}

fn phase_str(p: RestartPhase) -> Value {
    serde_json::to_value(p).unwrap_or(Value::Null)
}

impl Restarts {
    pub fn new(events: Arc<Events>, supervisor: Supervisor, args: Vec<String>) -> Arc<Restarts> {
        Arc::new(Restarts {
            events,
            supervisor,
            args,
            job: Mutex::new(None),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<RestartJob>> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The job running, or the last one that failed.
    pub fn current(&self) -> Option<RestartJob> {
        self.lock().clone()
    }

    pub fn phase(&self, to: RestartPhase, error: Option<String>) {
        if let Some(j) = self.lock().as_mut() {
            j.phase = to;
            j.error = error.clone();
        }
        self.events.emit(
            "restart",
            [
                ("phase".to_owned(), phase_str(to)),
                ("error".to_owned(), error.map_or(Value::Null, Value::String)),
            ],
        );
    }

    pub fn log(&self, line: &str) {
        if let Some(j) = self.lock().as_mut() {
            let mut all = std::mem::take(&mut j.log);
            all.push_str(line);
            all.push('\n');
            if all.len() > LOG_MAX {
                let mut cut = all.len() - LOG_KEEP;
                while !all.is_char_boundary(cut) {
                    cut += 1;
                }
                all = all[cut..].to_owned();
            }
            j.log = all;
        }
        self.events.emit(
            "restart_log",
            [("line".to_owned(), Value::String(line.to_owned()))],
        );
    }

    /// Starts `job` in the background, unless one is running (`Conflict`, `restart_in_progress`).
    pub fn begin<F>(self: &Arc<Self>, job: F) -> Result<(), RpcError>
    where
        F: Future<Output = Result<(), JobFailed>> + Send + 'static,
    {
        {
            let mut current = self.lock();
            if current
                .as_ref()
                .is_some_and(|j| j.phase != RestartPhase::Failed)
            {
                return Err(RpcError::Conflict {
                    reason: ConflictReason::RestartInProgress,
                    detail: "a restart is already in progress".into(),
                });
            }
            *current = Some(RestartJob {
                phase: RestartPhase::Starting,
                log: String::new(),
                error: None,
            });
        }
        let me = self.clone();
        tokio::spawn(async move {
            if let Err(JobFailed(why)) = job.await {
                tracing::error!(module = "update", "restart failed: {why}");
                me.phase(RestartPhase::Failed, Some(why));
            }
        });
        Ok(())
    }

    /// Execs `exe` with this server's arguments (and `env` on top of its environment), in the `restarting` phase.
    pub async fn restart_into(&self, exe: &str, env: &[(String, String)]) -> JobFailed {
        // Agents keep running under ia-shim; the new process follows them on.
        self.phase(RestartPhase::Restarting, None);
        tokio::time::sleep(LAST_EVENTS).await;
        JobFailed(
            self.supervisor
                .exec(exe, &restart_args(&self.args), env)
                .to_string(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn one_job_at_a_time_and_its_failure_is_its_phase() {
        let events = Arc::new(Events::new());
        let mut watch = events.watch(None);
        let (supervisor, calls) = Supervisor::recording();
        let r = Restarts::new(events.clone(), supervisor, vec!["serve".into()]);
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let me = r.clone();
        r.begin(async move {
            me.log("$ build");
            let _ = rx.await;
            Err(me.restart_into("/bin/true", &[]).await)
        })
        .unwrap();
        // A second while the first runs.
        let again = r.begin(async { Ok(()) }).unwrap_err();
        assert!(matches!(
            again,
            RpcError::Conflict {
                reason: ConflictReason::RestartInProgress,
                ..
            }
        ));
        tx.send(()).unwrap();
        // Its events: the log line, `restarting`, then `failed` with why.
        let mut seen = vec![];
        while seen.len() < 3 {
            let e = watch.live.recv().await.unwrap();
            seen.push(serde_json::to_value(&e).unwrap());
        }
        assert_eq!(seen[0]["type"], "restart_log");
        assert_eq!(seen[1]["phase"], "restarting");
        assert_eq!(seen[2]["phase"], "failed");
        let job = r.current().unwrap();
        assert_eq!(job.phase, RestartPhase::Failed);
        assert_eq!(job.log, "$ build\n");
        assert!(
            job.error
                .unwrap()
                .ends_with(crate::supervisor::NOT_SUPERVISED)
        );
        assert_eq!(calls.lock().unwrap()[0].args, vec!["serve".to_owned()]);
        // A failed job doesn't hold the next.
        r.begin(async { Err(JobFailed("x".into())) }).unwrap();
    }
}
