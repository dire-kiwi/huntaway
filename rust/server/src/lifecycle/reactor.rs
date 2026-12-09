//! The reactor (apps/server/src/lifecycle/Reactor.ts): the one consumer of `Changes`. Changes are handled one at a
//! time, in the order they were committed; a failure is logged and doesn't stop the loop; `Changes::idle` is what
//! tests wait on.
//!
//! What it does, as the TypeScript's: a run's end (`RunEnds`, then what its agent took in of the branch it's
//! stacked on, `TaskBase::keep_starts`); a change's notes in its thread; and a task that moved, was deleted or changed
//! what it waits for may unblock the tasks waiting on its project (`Runs.startUnblocked`; with no runs area,
//! `Dependencies.reconcile`, which only finds them); a task that is done or deleted has its terminals ended (R7.1,
//! `Terminals::kill_all`); 4.8's restacks (a run's end, a task merged, `RestackAsk` to `MergeTargets`) and GitHub's
//! stacks (a pull request set); R5.4's reviews (`ReviewFinished`, `ReviewDue`, `PromptStarted`, a task entering In
//! review) and R5.5's merge targets, merge queue and stack threads (the flow area's, in the TypeScript's order); after
//! a run's end, its automations' step (R7.3, `Routines.runEnded`); stack titles (`StackTitles.changed`), what a done or
//! deleted task's agents left running (`DevServers.stopLeft`), an unpinned title's refresh (R3.6, R3.7); R7.4's
//! workflows (`ReviewFinished`, `WorkflowWorkDone`, `WorkflowRunSettled`, `PromptStarted`, `ProjectChanged`, a move); a
//! move's status scripts (`StatusScripts.changed`). A deleted task's temp folder goes, and a done one's once no agent
//! works in it (`TaskTmp`).

use std::sync::Arc;

use huntaway_board::Areas;
use huntaway_board::tasks::checks::merged;
use huntaway_machine::terminal::Terminals;
use huntaway_platform::changes::{Actor, Change, NoteLevel};
use huntaway_protocol::contracts::TaskKind;
use huntaway_protocol::domain::{Status, Task};
use huntaway_protocol::thread::NoticeLevel;
use huntaway_runs::ends::RunExited;
use huntaway_threads::threads::Threads;
use tokio::task::JoinHandle;

use crate::flow_area::FlowArea;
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
    /// R5.4, R5.5: reviews, summaries, merges and stacks.
    pub flow: Option<Arc<FlowArea>>,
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
            flow: None,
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

/// Whether a change may unblock tasks waiting in its project: the task moved, went, changed what it waits for, or, done
/// already, began or stopped counting as merged (its resolution changed).
fn may_unblock(before: Option<&Task>, after: Option<&Task>) -> bool {
    let of = |t: Option<&Task>| t.map(|t| (t.status, merged(t), t.depends_on.clone()));
    after.is_none() || of(before) != of(after)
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
            // thread's run reports (`Routines.runEnded`).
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
                // 4.8: a restack its agent (or a reviewer) held off is done now that none is in its worktree.
                git.restack.after_run(&task).await;
            }
        }
        Change::TaskChanged {
            before,
            after,
            cause,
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
            if may_unblock(before.as_deref(), after.as_deref()) {
                match &r.runs {
                    Some(runs) => runs.runs.start_unblocked(task.project_id.as_deref()).await,
                    None => {
                        if let Err(e) = r.areas.dependencies_reconcile(task.project_id.as_deref()) {
                            tracing::error!(module = "reactor", "handling a change failed: {e:?}");
                        }
                    }
                }
            }
            // 4.8: merged, the stack levels on it are marked to restack onto where it went (before the merge queue is
            // looked at, so a level waiting in Ready for merge waits for its restack) and restacked in the background.
            if let (Some(a), Some(git)) = (&after, &r.git)
                && merged(a)
                && !before.as_deref().is_some_and(merged)
            {
                git.restack.reconcile_dependants(a).await;
            }
            if let Some(flow) = &r.flow {
                // 4.8: closed without being merged, what merges into it is held; a new target's branch follows it.
                flow.targets
                    .task_changed(before.as_deref(), after.as_deref())
                    .await;
                // 4.7: a replaced approval settled, the approval card once its summary run ended, and the merge queue
                // moved on.
                flow.merges
                    .task_changed(before.as_deref(), after.as_deref())
                    .await;
            }
            // Done: the tasks stacked on it keep where they took its branch up to (4.1).
            if let (Some(after), Some(git)) = (&after, &r.git)
                && moved
                && after.status == Status::Done
            {
                git.base.keep_starts(&after.id).await;
            }
            // 4.8: a pull request set (or changed): linked into a stack on GitHub with the one below, in the background.
            if let (Some(a), Some(git)) = (&after, &r.git)
                && a.pr_url.is_some()
                && before.as_ref().map(|b| &b.pr_url) != Some(&a.pr_url)
            {
                git.github.stacks.link(&a.id);
            }
            // The project's status scripts for the move, in the background, one task's in order (4.1), on the task as the
            // change left it: it may have moved again, or gone, since.
            if let (Some(b), Some(a), Some(git)) = (&before, &after, &r.git)
                && moved
            {
                git.status_scripts.changed((**a).clone(), b.status);
            }
            // 4.6: a task that entered In review (or whose run ended there) is reviewed, if a review is due. Not one the
            // board moved on from In progress, where it was reviewed (HE-66): that review is over, passed or not, and one
            // that failed or was stopped would only start again.
            if let (Some(a), Some(flow)) = (&after, &r.flow) {
                let ended = before.as_ref().is_some_and(|b| b.running) && !a.running;
                let reviewed = cause == Actor::Board
                    && before
                        .as_ref()
                        .is_some_and(|b| b.status == Status::InProgress && !b.running);
                if a.kind == TaskKind::Task
                    && a.status == Status::InReview
                    && ((moved && !reviewed) || ended)
                {
                    flow.reviews.reconcile(&a.id).await;
                }
                // 6.6 (R7.4): the task entered a column: runs waiting at the one it left stop, and its new column's
                // workflows start.
                if moved
                    && let Err(e) = flow
                        .engine
                        .on_status(before.as_deref(), Some(a), &cause)
                        .await
                {
                    tracing::error!(
                        module = "reactor",
                        "task={} its workflows' step: {e:?}",
                        a.id
                    );
                }
            }
            if let Some(flow) = &r.flow {
                // HE-105: the stack threads stay with their stacks, under each one's bottom; one with no stack left
                // goes, its runs stopped first (`TaskDeletion.delete`, its branch kept).
                for id in flow
                    .stack_threads
                    .settle(before.as_deref(), after.as_deref())
                    .await
                {
                    if let Some(runs) = &r.runs {
                        let _ = runs.runs.abort(&id).await;
                    }
                    if let Err(e) = r.areas.delete_task(&id, false, &Actor::Board).await {
                        tracing::debug!(
                            module = "reactor",
                            "task={id} deleting a stack thread: {e:?}"
                        );
                    }
                }
            }
            // A deleted task's temp folder goes (in the background), with what it left running; done with no agent left
            // in it, its folder goes too (it may be a review thread's run ending).
            if let Some(git) = &r.git {
                match (&before, &after) {
                    (Some(gone), None) => git.task_tmp.deleted(&gone.id),
                    (_, Some(a))
                        if moved || before.as_ref().map(|b| b.running) != Some(a.running) =>
                    {
                        let review_of = match a.kind {
                            TaskKind::Review => a.parent_id.as_deref(),
                            _ => None,
                        };
                        git.task_tmp.changed(
                            &a.id,
                            a.kind == TaskKind::Task,
                            review_of,
                            a.status == Status::Done,
                        );
                    }
                    _ => {}
                }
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
        // 4.8: the board couldn't restack a level: its agent is asked to.
        Change::RestackAsk { task, text, reason } => {
            if let Some(flow) = &r.flow {
                flow.targets.ask_to_restack(&task, &text, &reason).await;
            }
        }
        // 4.6: a reviewer's (or summarizer's) run ended: its part of the review, and once every part has, the review's
        // outcome (a round of fixes, the task left for the user, or summaries); 6.6: a workflow's agent step's thread:
        // its step's output, and the run goes on.
        Change::ReviewFinished {
            thread,
            run,
            outcome,
            attention,
        } => {
            if let Some(flow) = &r.flow
                && let Err(e) = flow
                    .reviews
                    .finished(
                        &thread,
                        &run,
                        &huntaway_flow::review::reviews::outcome_of(&outcome),
                        attention.as_deref(),
                    )
                    .await
            {
                tracing::error!(
                    module = "reactor",
                    "thread={thread} a review's part ending: {e:?}"
                );
            }
            if let Some(flow) = &r.flow
                && let Err(e) = flow
                    .engine
                    .step_ended(&thread, &run, &outcome, attention.as_deref())
                    .await
            {
                tracing::error!(
                    module = "reactor",
                    "thread={thread} a workflow step's end: {e:?}"
                );
            }
        }
        // 4.6: a task's agent finished with a review due, the task left in In progress for it (HE-66).
        Change::ReviewDue { task } => {
            if let Some(flow) = &r.flow {
                flow.reviews.held(&task).await;
            }
        }
        // 4.6: the agent is changing the work under review: its review and summaries in progress stop; 6.6: so do its
        // workflows' runs, but those waiting for its work at a column.
        Change::PromptStarted { task, .. } => {
            if let Some(flow) = &r.flow {
                flow.reviews.supersede(&task).await;
                if let Err(e) = flow.engine.supersede(&task).await {
                    tracing::error!(
                        module = "reactor",
                        "task={task} its workflows' supersede: {e:?}"
                    );
                }
            }
        }
        // 6.6: the workflow column that held the task goes on from there, or its workflow moves the merged task to Done.
        Change::WorkflowWorkDone {
            task,
            due,
            merge_finished,
        } => {
            if let Some(flow) = &r.flow
                && let Err(e) = flow
                    .engine
                    .work_done(&task, due.as_ref(), merge_finished)
                    .await
            {
                tracing::error!(
                    module = "reactor",
                    "task={task} its workflow's work done: {e:?}"
                );
            }
        }
        // 6.6: a workflow run ended: a task it held in its column moves on.
        Change::WorkflowRunSettled { run, why, .. } => {
            if let Some(flow) = &r.flow
                && let Err(e) = flow.engine.release(&run, why.as_deref()).await
            {
                tracing::error!(module = "reactor", "run={run} its release: {e:?}");
            }
        }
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
            // 6.6: a project that starts using workflows has its Review tab's reviews moved into one.
            if after.use_workflows
                && !before.use_workflows
                && let Some(flow) = &r.flow
            {
                let row = r
                    .areas
                    .db
                    .read(|c| huntaway_store::rows::project::get(c, &after.id));
                match row {
                    Ok(Some(p)) => {
                        if let Err(e) = flow.workflows.move_review_settings(&p) {
                            tracing::error!(
                                module = "reactor",
                                "project={} moving its reviews: {e:?}",
                                p.id
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(e) => tracing::error!(module = "reactor", "reading a project: {e:?}"),
                }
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

    #[tokio::test]
    async fn a_done_task_that_begins_to_count_as_merged_may_unblock_those_waiting() {
        let areas = Areas::test(std::env::temp_dir().join("huntaway-reactor-tests"));
        areas
            .db
            .tx(|tx| {
                let at = huntaway_store::columns::now_timestamp();
                let row = huntaway_store::rows::profile::ProfileRow::new("p", "Test", at);
                huntaway_store::rows::profile::insert(tx, &row)
            })
            .unwrap();
        let new = serde_json::json!({ "profile_id": "p", "title": "First", "status": "done", "resolution": "wont_fix" });
        let closed = areas
            .tasks_create(&serde_json::from_value(new).unwrap(), &Actor::User)
            .await
            .unwrap_or_else(|e| panic!("{e:?}"));
        let with = |over: fn(&mut Task)| {
            let mut t = closed.clone();
            over(&mut t);
            t
        };
        let done = with(|t| t.resolution = Some(huntaway_protocol::domain::Resolution::Done));
        assert!(may_unblock(Some(&closed), Some(&done)));
        assert!(may_unblock(Some(&closed), None));
        assert!(may_unblock(None, Some(&closed)));
        let waits = with(|t| t.depends_on = vec!["x".into()]);
        assert!(may_unblock(Some(&waits), Some(&closed)));
        let renamed = with(|t| t.title = "Renamed".into());
        assert!(!may_unblock(Some(&closed), Some(&renamed)));
    }
}
