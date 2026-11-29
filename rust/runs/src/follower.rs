//! Following a run (`RunFollower`, apps/server/src/runs/RunFollower.ts; docs/plan/07-agents.md, Following; inventory
//! 01, section 5): its output read from the saved offset, each whole line handed to [`RunOutput`] with the offset after
//! it (a chunk's lines together where the handler takes them so), and once it has exited and everything is read,
//! `Change::RunExited` offered to the reactor. One task per live run, keyed by run id. Stopping one never signals the
//! agent: agents outlive the server, and stopping one is `Runs.stop`'s.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_platform::changes::{Change, Changes, RunExitStatus};
use huntaway_store::datadir::run::{OUTPUT_CHUNK, RunExit};
use tokio::task::AbortHandle;

use crate::Run;
use crate::dir::RunDir;
use crate::output::RunOutput;
use crate::repo::RunRepo;
use crate::shim::Shim;

/// How long the follower waits when there is nothing new.
pub const FOLLOW_POLL: Duration = Duration::from_millis(200);
/// Every this many idle passes, the follower checks that the run's shim is alive on this boot.
pub const SHIM_CHECK_EVERY: u64 = 10;

pub const FOLDER_REMOVED: &str = "the run's folder was removed";
pub const SHIM_VANISHED: &str = "the run's supervisor (ia-shim) disappeared";

type Following = Arc<Mutex<HashMap<String, (u64, AbortHandle)>>>;

/// What a follower task needs; shared by them all.
struct Parts {
    dir: Arc<RunDir>,
    repo: Arc<RunRepo>,
    shim: Arc<Shim>,
    changes: Arc<Changes<Change>>,
    output: Arc<dyn RunOutput>,
}

pub struct RunFollower {
    parts: Arc<Parts>,
    following: Following,
    next: AtomicU64,
}

impl RunFollower {
    pub fn new(
        dir: Arc<RunDir>,
        repo: Arc<RunRepo>,
        shim: Arc<Shim>,
        changes: Arc<Changes<Change>>,
        output: Arc<dyn RunOutput>,
    ) -> RunFollower {
        RunFollower {
            parts: Arc::new(Parts {
                dir,
                repo,
                shim,
                changes,
                output,
            }),
            following: Arc::default(),
            next: AtomicU64::new(0),
        }
    }

    /// Follows a run from its saved offset until it exits, in the background. Following it again replaces the first.
    pub fn follow(&self, run: Run) {
        let generation = self.next.fetch_add(1, Ordering::Relaxed);
        let id = run.id.clone();
        let parts = self.parts.clone();
        let following = self.following.clone();
        let mut map = self.following.lock().unwrap_or_else(|e| e.into_inner());
        let task = tokio::spawn(async move {
            let released = Released {
                output: parts.output.clone(),
                run: run.clone(),
            };
            let ended = match follow_loop(&parts, &run).await {
                Ok(ended) => ended,
                Err(e) => {
                    tracing::error!(
                        module = "runs",
                        "run={} following its output failed: {e}",
                        run.id
                    );
                    None
                }
            };
            drop(released);
            {
                let mut map = following.lock().unwrap_or_else(|e| e.into_inner());
                if map.get(&run.id).is_some_and(|(g, _)| *g == generation) {
                    map.remove(&run.id);
                }
            }
            // Told once it is no longer followed.
            if let Some((exit, error_tail)) = ended {
                parts.changes.offer(Change::RunExited {
                    run: run.id.clone(),
                    task: run.task_id.clone(),
                    exit,
                    error_tail,
                });
            }
        });
        if let Some((_, old)) = map.insert(id, (generation, task.abort_handle())) {
            old.abort();
        }
    }

    /// Stops following a run (its task only; the agent isn't signalled).
    pub fn stop(&self, run: &str) {
        let removed = self
            .following
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(run);
        if let Some((_, task)) = removed {
            task.abort();
        }
    }

    pub fn is_following(&self, run: &str) -> bool {
        self.following
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(run)
    }
}

impl Drop for RunFollower {
    fn drop(&mut self) {
        for (_, (_, task)) in self
            .following
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
        {
            task.abort();
        }
    }
}

/// However the task ends, a stop included (the future dropped), what the line handler kept for the run goes with it.
struct Released {
    output: Arc<dyn RunOutput>,
    run: Run,
}

impl Drop for Released {
    fn drop(&mut self) {
        self.output.released(&self.run);
    }
}

fn status(exit: RunExit) -> RunExitStatus {
    RunExitStatus {
        code: exit.code.and_then(|c| i32::try_from(c).ok()),
        signal: exit.signal.and_then(|s| i32::try_from(s).ok()),
        error: exit.error,
    }
}

/// Follows until the run has exited and everything is read: how it exited and the end of its `err.log`.
async fn follow_loop(
    parts: &Parts,
    run: &Run,
) -> huntaway_store::Result<Option<(RunExitStatus, String)>> {
    let folder = parts.dir.folder(&run.id);
    let mut offset = u64::try_from(run.out_offset).unwrap_or(0);
    let mut idle: u64 = 0;
    loop {
        let chunk = folder.read_output(offset, OUTPUT_CHUNK);
        let lines: Vec<(String, u64)> = chunk
            .lines
            .iter()
            .cloned()
            .zip(chunk.ends.iter().copied())
            .collect();
        let as_chunk = if lines.len() > 1 {
            parts.output.handle_chunk(run, &lines)
        } else {
            None
        };
        match as_chunk {
            Some(handling) => {
                if let Err(e) = handling.await {
                    tracing::error!(
                        module = "runs",
                        "run={} handling its output failed: {e}",
                        run.id
                    );
                }
            }
            None => {
                for (line, end) in &lines {
                    // The handler saves the offset with what the line says; one that failed is skipped.
                    if let Err(e) = parts.output.handle(run, line, *end).await {
                        tracing::error!(
                            module = "runs",
                            "run={} handling a line of output failed: {e}",
                            run.id
                        );
                        parts.repo.save_offset(&run.id, *end, None)?;
                    }
                }
            }
        }
        // Past the end of what was read (a file cut short), or nothing at all applied: as far as was read.
        if chunk.end > offset {
            offset = parts.repo.save_offset(&run.id, chunk.end, None)?;
        }
        if let (Some(exit), true) = (&chunk.exit, chunk.drained) {
            return Ok(Some((status(exit.clone()), folder.error_tail())));
        }
        if !chunk.lines.is_empty() {
            continue;
        }
        // Its folder was removed with its task, maybe before its exit was seen here, so nothing will write one now.
        if !folder.exists() {
            let exit = RunExitStatus {
                code: None,
                signal: None,
                error: Some(FOLDER_REMOVED.into()),
            };
            return Ok(Some((exit, String::new())));
        }
        idle += 1;
        // A shim that vanished without recording an exit (killed, or the machine rebooted). Its agent may have outlived
        // it, and would go on working for a run the board is about to end.
        if idle.is_multiple_of(SHIM_CHECK_EVERY) && parts.shim.vanished(&run.id) {
            parts.shim.stop_orphan_in_background(&run.id);
            let written = folder.write_exit(&RunExit {
                code: None,
                signal: None,
                error: Some(SHIM_VANISHED.into()),
            });
            match written {
                Ok(()) => continue,
                Err(e) => {
                    tracing::error!(
                        module = "runs",
                        "run={} recording its vanished shim: {e}",
                        run.id
                    )
                }
            }
        }
        tokio::time::sleep(FOLLOW_POLL).await;
    }
}
