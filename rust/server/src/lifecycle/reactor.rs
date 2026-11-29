//! The reactor (apps/server/src/lifecycle/Reactor.ts): the one consumer of `Changes`. Changes are handled one at a
//! time, in the order they were committed; a failure is logged and doesn't stop the loop; `Changes::idle` is what
//! tests wait on.
//!
//! What it does so far, of the TypeScript's: a run's end (`RunEnds`, then what its agent took in of the branch it's
//! stacked on, `TaskBase::keep_starts`); a change's notes in its thread; and a task that moved, was deleted or changed
//! what it waits for may unblock the tasks waiting on its project (`Runs.startUnblocked`; with no runs area,
//! `Dependencies.reconcile`, which only finds them); a task that is done or deleted has its terminals ended (R7.1,
//! `Terminals::kill_all`); after a run's end, its automations' step (R7.3, `Routines.runEnded`); stack titles (`StackTitles.changed`), what a done or deleted task's agents left running
//! (`DevServers.stopLeft`), an unpinned title's refresh (R3.6, R3.7). The rest joins with its area: reviews, merges,
//! restacks, stack threads, workflows, status scripts, temp folders (`TaskTmp`), telemetry, previews following a
//! project's template (the `match` below names each).

use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_machine::terminal::Terminals;
use huntaway_platform::changes::{Change, NoteLevel};
use huntaway_protocol::contracts::TaskKind;
use huntaway_protocol::domain::Status;
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::ends::RunExited;
use huntaway_threads::threads::Threads;
use tokio::task::JoinHandle;

use crate::git_area::GitArea;
use crate::runs_area::RunsArea;

/// What the reactor acts through: the board's areas, and the areas the composition root built.
#[derive(Clone)]
pub struct Reactor {
    pub areas: Arc<Areas>,
    pub threads: Option<Arc<Threads>>,
    pub runs: Option<Arc<RunsArea>>,
    pub git: Option<Arc<GitArea>>,
    /// 6.1: the terminals a task done or deleted ends.
    pub terminals: Option<Arc<Terminals>>,
    /// R4.2: the permission prompts a change settles.
    pub permissions: Option<Arc<huntaway_runs::permissions::Permissions>>,
    /// R7.3: the automations a run's end charges, and the routine threads that report.
    pub automations: Option<Arc<huntaway_flow::automations::Automations>>,
}

impl Reactor {
    /// Over the board's areas alone (tests).
    pub fn bare(areas: Arc<Areas>) -> Reactor {
        Reactor {
            areas,
            threads: None,
            runs: None,
            git: None,
            terminals: None,
            permissions: None,
            automations: None,
        }
    }
}

/// Starts the reactor's loop on `areas`' changes. It runs until the handle is aborted (the server's end).
pub fn spawn(reactor: Reactor) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let change = reactor.areas.changes.take().await;
            let ends = terminals_end(&change);
            if let Some(p) = &reactor.permissions {
                permissions_changed(p, &change);
            }
            handle(&reactor, change).await;
            // 6.1: its terminals end with it.
            if let (Some(task), Some(terminals)) = (ends, &reactor.terminals) {
                terminals.kill_all(&task).await;
            }
            reactor.areas.changes.done();
        }
    })
}

/// The task whose terminals a change ends: one deleted, or one that moved to Done.
pub fn terminals_end(change: &Change) -> Option<String> {
    let Change::TaskChanged { before, after, .. } = change else {
        return None;
    };
    match (before, after) {
        (Some(b), None) => Some(b.id.clone()),
        (b, Some(a))
            if a.status == Status::Done && b.as_ref().map(|b| b.status) != Some(a.status) =>
        {
            Some(a.id.clone())
        }
        _ => None,
    }
}

/// What a change does to the permission prompts (R4.2; Reactor.ts's `permissions.expireFor` and `applyMode`): a
/// deleted task's prompts expire, with the requests to delete it; a thread whose mode changed has what its new mode
/// decides settled (in the background, as an answer may wait on its run).
pub fn permissions_changed(
    permissions: &Arc<huntaway_runs::permissions::Permissions>,
    change: &Change,
) {
    use huntaway_runs::permissions::ExpireScope;
    let Change::TaskChanged { before, after, .. } = change else {
        return;
    };
    match (before.as_deref(), after.as_deref()) {
        (Some(gone), None) => {
            for scope in [
                ExpireScope::Task(gone.id.clone()),
                ExpireScope::DeletionsOf(gone.id.clone()),
            ] {
                if let Err(e) = permissions.expire_for(&scope) {
                    tracing::error!(
                        module = "reactor",
                        "expiring a deleted task's prompts failed: {e:?}"
                    );
                }
            }
        }
        (Some(b), Some(a)) if b.permission_mode != a.permission_mode => {
            let (permissions, id) = (permissions.clone(), a.id.clone());
            tokio::spawn(async move {
                if let Err(e) = permissions.apply_mode(&id).await {
                    tracing::error!(module = "reactor", "applying a thread's mode failed: {e:?}");
                }
            });
        }
        _ => {}
    }
}

/// One change, as `Reactor.handle` does what this host has of it.
pub async fn handle(r: &Reactor, change: Change) {
    // 4.8: the stacks it's in (or was in, or deleted from) keep their title on their bottom, written after a pause.
    if let (Some(runs), Change::TaskChanged { .. }) = (&r.runs, &change) {
        runs.stack_titles.changed(&change).await;
    }
    match change {
        // A run's end (docs/plan/07-agents.md, When a run ends): its task's column, under its lock, then what follows
        // as for any change of the task (the `TaskChanged` it offers).
        Change::RunExited {
            run,
            task,
            exit,
            error_tail,
        } => {
            if let Some(runs) = &r.runs {
                runs.ends
                    .ended(&RunExited {
                        run: run.clone(),
                        task: task.clone(),
                        exit: exit.clone(),
                        error_tail: error_tail.clone(),
                    })
                    .await;
            }
            // 6.5 (R7.3): after `RunEnds`, the automation runs it took the messages of record its cost, and a routine
            // thread's run reports (`Routines.runEnded`). 4.8's restack after a run comes with R5.5.
            if let Some(automations) = &r.automations
                && let Err(e) = automations.run_ended(&run, &exit, &error_tail)
            {
                tracing::error!(
                    module = "reactor",
                    "run={run} its automations' step failed: {e:?}"
                );
            }
            // What its agent took in of the branch it's stacked on, and the tasks stacked on it of its own (4.1).
            if let Some(git) = &r.git {
                git.base.keep_starts(&task).await;
                // 4.5: the pull request its agent may have opened, looked up in the background (a task with a branch
                // and none; `PullRequests.find` skips the rest).
                git.github.pull_requests.find_later(&task);
            }
        }
        Change::TaskChanged {
            before,
            after,
            cause: _,
            notes,
        } => {
            let Some(task) = after.as_deref().or(before.as_deref()) else {
                return;
            };
            // What the change tells its thread ("Nothing to merge…", "Stepped out of the merge queue…"), first.
            if let (Some(after), Some(threads)) = (&after, &r.threads) {
                for n in &notes {
                    let level = match n.level {
                        NoteLevel::Info => NoticeLevel::Info,
                        NoteLevel::Warning => NoticeLevel::Warning,
                    };
                    let _ = threads.notice(&after.id, level, &n.text, None);
                }
            }
            let moved = before.as_ref().map(|t| t.status) != after.as_ref().map(|t| t.status);
            let deps_changed =
                before.as_ref().map(|t| &t.depends_on) != after.as_ref().map(|t| &t.depends_on);
            if moved || deps_changed || after.is_none() {
                match &r.runs {
                    Some(runs) => runs.runs.start_unblocked(task.project_id.as_deref()).await,
                    None => {
                        if let Err(e) = r.areas.dependencies_reconcile(task.project_id.as_deref()) {
                            tracing::error!(module = "reactor", "handling a change failed: {e:?}");
                        }
                    }
                }
            }
            // Done: the tasks stacked on it keep where they took its branch up to (4.1).
            if let (Some(after), Some(git)) = (&after, &r.git)
                && moved
                && after.status == Status::Done
            {
                git.base.keep_starts(&after.id).await;
            }
            if let Some(runs) = &r.runs {
                match (&before, &after) {
                    // What a deleted task's agents left running, such as a dev server its run's end left (HA-409).
                    (Some(gone), None) if gone.kind == TaskKind::Task => {
                        runs.dev_servers.stop_left(&gone.id, "it's being deleted");
                    }
                    (_, Some(a)) => {
                        // Done with no agent left in it, what its agents left running stops (HA-409).
                        let done_now =
                            a.kind == TaskKind::Task && a.status == Status::Done && !a.running;
                        if done_now && (moved || before.as_ref().is_some_and(|b| b.running)) {
                            runs.dev_servers.stop_left(&a.id, "it's done");
                        }
                        // An unpinned title catches up with what was said since.
                        if before.as_ref().is_some_and(|b| b.title_pinned) && !a.title_pinned {
                            runs.titles.refresh_later(&a.id);
                        }
                    }
                    _ => {}
                }
            }
            // 6.9: telemetry's `task_status`.
            if let (Some(before), Some(after), Some(t)) = (&before, &after, r.areas.db.telemetry())
                && moved
            {
                use erased::Wire;
                t.task_event(
                    &after.id,
                    huntaway_platform::telemetry::row(serde_json::json!({
                        "event": "task_status",
                        "kind": after.kind.wire(),
                        "status": after.status.wire(),
                        "outcome": after.resolution.as_ref().map(Wire::wire).unwrap_or_default(),
                        "attrs": {"from": before.status.wire()},
                    })),
                );
            }
        }
        // Restacks (R5), reviews (R4), workflows (R7), workflow settings (R7).
        Change::RestackAsk { .. }
        | Change::ReviewFinished { .. }
        | Change::ReviewDue { .. }
        | Change::WorkflowWorkDone { .. }
        | Change::WorkflowRunSettled { .. }
        | Change::PromptStarted { .. } => {}
        // R5.3: a project's preview template changed: its tasks' previews of their pull requests follow it.
        Change::ProjectChanged { before, after } => {
            if let Some(git) = &r.git
                && before.pr_preview_url != after.pr_preview_url
            {
                git.github
                    .pull_requests
                    .follow_previews(
                        before.pr_preview_url.as_deref(),
                        after.pr_preview_url.as_deref(),
                        &after.id,
                    )
                    .await;
            }
        }
    }
}

/// A contract value as its wire text (`"in_progress"`).
mod erased {
    pub trait Wire {
        fn wire(&self) -> String;
    }
    impl<T: serde::Serialize> Wire for T {
        fn wire(&self) -> String {
            match serde_json::to_value(self) {
                Ok(serde_json::Value::String(s)) => s,
                _ => String::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_platform::changes::Actor;

    #[tokio::test]
    async fn handles_every_change_offered_and_idle_waits_for_them() {
        let areas = Arc::new(Areas::test(
            std::env::temp_dir().join("huntaway-reactor-tests"),
        ));
        let reactor = spawn(Reactor::bare(areas.clone()));
        areas.changes.idle().await;
        for _ in 0..3 {
            areas.changes.offer(Change::TaskChanged {
                before: None,
                after: None,
                cause: Actor::User,
                notes: vec![],
            });
        }
        areas.changes.idle().await;
        reactor.abort();
    }
}
