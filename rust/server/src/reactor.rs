//! What the board does about each change of a task, a run or a project, one after the other (docs/plan/01-architecture.md).

use serde_json::json;

use crate::app::App;
use crate::contract::types::{Status, Task, TaskKind};
use crate::error::Res;
use crate::git::{base, restack, status_scripts};
use crate::merge::{self, targets};
use crate::permissions::repo::Scope;
use crate::platform::changes::{Actor, Change};
use crate::review::reviews;
use crate::tasks::{lanes::is_merged, stack_threads, tmp};
use crate::workflows::{self, engine};
use crate::{agents, automations, error, github, permissions, runs, servers, telemetry, terminal, threads, warn};

/// Goes on with the rest when one of several things a change asks for fails.
fn log(what: &str, done: Res<()>) {
    if let Err(e) = done {
        warn!("reactor", "{what} failed: {e}");
    }
}

async fn task_changed(app: &App, before: Option<&Task>, after: Option<&Task>, cause: &Actor, notes: &[(bool, String)]) -> Res<()> {
    let Some(task) = after.or(before) else { return Ok(()) };
    let id = task.id.as_str();
    if after.is_some() && !notes.is_empty() {
        let say = |(warns, text): &(bool, String)| app.tx(|t| threads::notice(t, id, if *warns { "warning" } else { "info" }, text)).map(drop);
        notes.iter().for_each(|n| log("a note", say(n)));
    }
    let moved = before.map(|t| t.status) != after.map(|t| t.status);
    let was_running = before.is_some_and(|t| t.running);
    if moved || after.is_none() || before.map(|t| &t.depends_on) != after.map(|t| &t.depends_on) {
        log("starting what waited", runs::start_unblocked(app, task.project_id.as_deref()).await);
    }
    if let Some(merged) = after.filter(|t| is_merged(t) && before.is_none_or(|b| !is_merged(b))) {
        log("restacking what lands after it", restack::dependants(app, merged).await);
    }
    if let Some(after) = after {
        log("what merges into it", targets::task_changed(app, before, after).await);
    }
    log("the merge queue", merge::task_changed(app, before, after).await);
    log("a stack's title", agents::stack_titles::changed(app, before, after));
    for thread in stack_threads::settle(app, before, after).await? {
        log("deleting a stack's thread", crate::tasks::unless_gone(runs::deletion::delete(app, &thread, false, Actor::Board).await).map(drop));
    }
    let Some(now) = after else {
        tmp::deleted(app, id);
        terminal::kill_all(app, id).await;
        if task.kind == TaskKind::Task {
            servers::stop_left(app, id, "it's being deleted");
        }
        permissions::expire(app, Scope::Task(id))?;
        return permissions::expire(app, Scope::DeletionsOf(id));
    };
    if before.is_some_and(|b| b.permission_mode != now.permission_mode) {
        log("the new permission mode", permissions::apply_mode(app, id));
    }
    if moved && now.status == Status::Done {
        terminal::kill_all(app, id).await;
        base::keep_starts(app, id).await;
    }
    if now.pr_url.is_some() && before.and_then(|b| b.pr_url.as_ref()) != now.pr_url.as_ref() {
        log("its pull request's stack", github::stacks::link(app, id));
    }
    if let Some(before) = before.filter(|_| moved) {
        log("the scripts of its status", status_scripts::changed(app, now, before.status));
        let row = json!({"event": "task_status", "kind": now.kind, "status": now.status, "outcome": now.resolution, "attrs": {"from": before.status}});
        app.tx(|t| {
            telemetry::of_task(t, id, row);
            Ok(())
        })?;
    }
    if moved || was_running != now.running {
        tmp::changed(app, now);
    }
    if now.kind == TaskKind::Task && now.status == Status::Done && !now.running && (moved || was_running) {
        servers::stop_left(app, id, "it's done");
    }
    if before.is_some_and(|b| b.title_pinned) && !now.title_pinned {
        agents::titles::refresh_later(app, id);
    }
    let reviewed = *cause == Actor::Board && before.is_some_and(|b| b.status == Status::InProgress && !b.running);
    if now.kind == TaskKind::Task && now.status == Status::InReview && ((moved && !reviewed) || (was_running && !now.running)) {
        reviews::reconcile(app, id).await;
    }
    if moved {
        log("its workflows", workflows::start::moved(app, now, cause).await);
    }
    Ok(())
}

pub async fn react(app: &App, change: Change) -> Res<()> {
    match change {
        Change::RunExited { run, task, exit, error_tail } => {
            let ended = runs::ends::ended(app, &run, &task, &exit, &error_tail).await;
            base::keep_starts(app, &task).await;
            log("its restack", restack::after_run(app, &task));
            log("the routine it ran for", automations::routines::run_ended(app, &run, &exit, &error_tail));
            ended
        }
        Change::Task { before, after, cause, notes } => task_changed(app, before.as_deref(), after.as_deref(), &cause, &notes).await,
        Change::Project { before, after } => {
            log("the previews of its pull requests", github::pulls::follow_previews(app, &before, &after));
            if after.use_workflows && !before.use_workflows { workflows::move_review_settings(app, &after) } else { Ok(()) }
        }
        Change::ReviewFinished { thread, run, outcome, attention } => {
            log("its review", reviews::finished(app, &thread, &run, &outcome, attention.as_deref()).await);
            engine::step_ended(app, &thread, &run, &outcome, attention.as_deref()).await
        }
        Change::ReviewDue(task) => reviews::held(app, &task).await,
        Change::PromptStarted { task, .. } => {
            log("stopping its reviews", reviews::supersede(app, &task).await);
            engine::supersede(app, &task).await
        }
        Change::RestackAsk { task, text, reason } => targets::ask_to_restack(app, &task, text, reason).await,
        Change::WorkflowWorkDone { task, due, merge_finished } => engine::work_done(app, &task, due.as_ref(), merge_finished).await,
        Change::WorkflowRunSettled { run, why, .. } => workflows::stop::release(app, &run, why.as_deref()).await,
    }
}

/// Reacts to each change, in the order they were made.
pub async fn reacting(app: App) -> Res<()> {
    let mut changes = app.changes.take().ok_or_else(|| error::defect("somebody else reacts to the changes"))?;
    while let Some(change) = changes.recv().await {
        // In a task of its own, so that a panic isn't the end of them all.
        let own = app.clone();
        match tokio::spawn(async move { react(&own, change).await }).await {
            Ok(Err(e)) => warn!("reactor", "handling a change failed: {e}"),
            Err(e) => warn!("reactor", "handling a change failed: {e}"),
            Ok(Ok(())) => {}
        }
        app.changes.done();
    }
    Ok(())
}
