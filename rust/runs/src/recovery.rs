//! What a starting server does with the runs it finds (the run half of `Runs.reattach`, apps/server/src/runs/Runs.ts,
//! which `lifecycle/Recovery.ts` calls; docs/plan/07-agents.md, When a run ends, As built in 2.6). Agents outlive the
//! server, so a restart finds runs that went on while it was down:
//!
//! 1. Every folder marked `orphan` or `reap` carries on its kill ([`Shim::resume_marked`]).
//! 2. Every run that hadn't exited is adopted ([`Recovery::adopt`]): one started by a newer build, or never started
//!    (no `out.jsonl` nor `exit`), is reaped and offered as `RunExited` with the TypeScript's error texts; any other is
//!    set `running` and followed again from its saved offset ([`RunFollower::follow`]), which also sees an exit that
//!    came while the server was down.
//!
//! Left to the tasks that port the rest of `Runs` (R3.4, R3.5): the run's open requests taken up again before it is
//! followed (`AgentRequests.resume`; call [`Recovery::adopt`] and follow it yourself to put it in between), the task's
//! `steerable`, `RunInput.rearm`, the background work a given-up run had (`BackgroundWork.keepKilled`), and the tasks
//! marked running with no live run ([`crate::repo::RunRepo::idle_running`]: a notice and Needs attention, "Interrupted
//! by server restart").

use std::sync::Arc;

use huntaway_platform::changes::{Change, Changes, RunExitStatus};
use huntaway_store::datadir::run::{FormatSupport, format_support};

use crate::dir::RunDir;
use crate::follower::RunFollower;
use crate::repo::RunRepo;
use crate::shim::Shim;
use crate::{Run, RunPhase};

pub const STARTED_BY_NEWER: &str =
    "This run was started by a newer huntaway; update this host to follow it";
pub const NEVER_STARTED: &str = "Interrupted by a server restart before the agent started";

/// What became of a run that hadn't exited.
#[derive(Debug, Clone, PartialEq)]
pub enum Adopted {
    /// It goes on: `running`, its row as it is now, to be followed from its offset.
    Resumed(Run),
    /// It can't be followed: reaped, and `RunExited` offered with `error`.
    GivenUp { run: Run, error: &'static str },
}

pub struct Recovery {
    dir: Arc<RunDir>,
    repo: Arc<RunRepo>,
    shim: Arc<Shim>,
    follower: Arc<RunFollower>,
    changes: Arc<Changes<Change>>,
}

impl Recovery {
    pub fn new(
        dir: Arc<RunDir>,
        repo: Arc<RunRepo>,
        shim: Arc<Shim>,
        follower: Arc<RunFollower>,
        changes: Arc<Changes<Change>>,
    ) -> Recovery {
        Recovery {
            dir,
            repo,
            shim,
            follower,
            changes,
        }
    }

    /// Carries on the kills every run folder is marked for.
    pub fn resume_marked(&self) {
        for name in self.dir.list() {
            self.shim.resume_marked(&name);
        }
    }

    /// A run that can't be followed ends here: what it may start is stopped, and the reactor hears of its end.
    fn give_up(&self, run: &Run, error: &'static str) {
        self.shim.reap(&run.id);
        self.changes.offer(Change::RunExited {
            run: run.id.clone(),
            task: run.task_id.clone(),
            exit: RunExitStatus {
                code: None,
                signal: None,
                error: Some(error.into()),
            },
            error_tail: String::new(),
        });
    }

    /// Adopts a run that hadn't exited, without following it. None when its row has gone meanwhile.
    pub fn adopt(&self, run: &Run) -> huntaway_store::Result<Option<Adopted>> {
        let folder = self.dir.folder(&run.id);
        // Written by a newer build (a downgrade): it can't be followed safely, so its agent is stopped rather than left
        // working (and calling the board's tools) unfollowed.
        if folder.started() && format_support(folder.header().as_ref()) == FormatSupport::Newer {
            self.give_up(run, STARTED_BY_NEWER);
            return Ok(Some(Adopted::GivenUp {
                run: run.clone(),
                error: STARTED_BY_NEWER,
            }));
        }
        // Stopped while it was prepared, before the agent started (or before ia-shim wrote its output): an agent the
        // shim starts now is stopped.
        if !folder.started() {
            self.give_up(run, NEVER_STARTED);
            return Ok(Some(Adopted::GivenUp {
                run: run.clone(),
                error: NEVER_STARTED,
            }));
        }
        if run.phase == RunPhase::Preparing {
            self.repo.set_phase(&run.id, RunPhase::Running)?;
        }
        tracing::info!(
            module = "runs",
            "run={} resuming at offset {}",
            run.id,
            run.out_offset
        );
        Ok(self.repo.get(&run.id)?.map(Adopted::Resumed))
    }

    /// Steps 1 and 2: the marked kills carried on, and every run that hadn't exited adopted and followed. Returns what
    /// became of each; one that failed is logged and left out.
    pub fn reattach(&self) -> Vec<Adopted> {
        self.resume_marked();
        let active = match self.repo.active() {
            Ok(runs) => runs,
            Err(e) => {
                tracing::error!(module = "runs", "re-attaching runs: {e}");
                return vec![];
            }
        };
        let mut out = Vec::new();
        for run in active {
            match self.adopt(&run) {
                Ok(Some(adopted)) => {
                    if let Adopted::Resumed(now) = &adopted {
                        self.follower.follow(now.clone());
                    }
                    out.push(adopted);
                }
                Ok(None) => {}
                Err(e) => tracing::error!(module = "runs", "run={} re-attaching: {e}", run.id),
            }
        }
        out
    }
}
