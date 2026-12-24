//! What happens once a run ended: its task's column, what was queued meanwhile, the tasks whose work it did.

use super::finish::{self, Decision, Facts};
use super::queue::Outgoing;
use super::run::{self, Kind, Outcome, Phase, Run};
use super::{background, sets, waits};
use crate::app::App;
use crate::contract::types::{Resolution, Status, Task, TaskKind, Todo};
use crate::error::Res;
use crate::git::{base, checkpoints};
use crate::platform::changes::{Actor, Change, ReviewOutcome, RunExit, WorkflowDue};
use crate::platform::lock::Lock;
use crate::platform::time::{self, is_ahead};
use crate::runs::output::TurnEnd;
use crate::tasks::repo::{self, Edit, Queued, put};
use crate::tasks::{self, decide::derive, lanes, sets as lead, unless_gone};
use crate::workflows::facts::{self, FinishDue};
use crate::{agents, permissions, threads, warn};

const NO_CHANGES: &str = "no changes in its repository";

struct Ended {
    run: Run,
    decision: Decision,
    /// Whether the task was given another run since.
    later: bool,
    queued: Option<String>,
    due: Option<FinishDue>,
}

fn record(app: &App, id: &str, exit: &RunExit, tail: &str, plan_only: bool, detached: bool) -> Res<Option<Ended>> {
    app.tx(|t| {
        let Some(run) = run::get(t, id)? else { return Ok(None) };
        let now = time::now();
        if !run::end(t, id, &now)? {
            return Ok(None);
        }
        let Some(task) = repo::get(t, &run.task_id)? else { return Ok(None) };
        let steers = repo::take_steers(t, &task.id, Some(id))?;
        let ahead: Vec<Queued> =
            steers.into_iter().map(|s| Queued { text: s.text, source: s.source, automation_run_id: s.automation_run_id, hops: s.hops }).collect();
        repo::queue_ahead(t, &task.id, &ahead, &now)?;
        let later = run::later_than(t, &run)?;
        let is_task = task.kind == TaskKind::Task;
        let due = if is_task && !task.merging { facts::finish_due(t, &task)? } else { None };
        let config = super::launch::config_of(t, &task)?;
        let project = match &task.project_id {
            Some(p) if is_task => crate::projects::repo::get(t, p)?,
            _ => None,
        };
        let siblings = task.project_id.as_deref().filter(|_| is_task).map_or(Ok(vec![]), |p| repo::project_tasks(t, p))?;
        let last = threads::readers::last_user_message(t, &task.id)?;
        let decision = finish::decide(&Facts {
            outcome: finish::outcome_of(&run, exit, tail, detached),
            run: &run,
            task: &task,
            limit_ahead: is_ahead(task.limit_reset_at.as_deref(), &now),
            limit_wait: crate::profiles::get(t, &task.profile_id)?.is_some_and(|p| p.limit_wait),
            config_name: config.as_ref().map_or("Its config", |c| &c.name),
            merge_held: if siblings.is_empty() { None } else { lanes::held_reason_of(&siblings, &task) },
            merges_to_done: is_task && task.merging && facts::merge_finish(t, &task)?.is_some(),
            finish_due: due.as_ref().map(|d| (d.status, d.asks_finish)),
            plan_only,
            nudged: last.is_some_and(|m| finish::nudged(m.meta.auto, &m.text)),
            end_of_merge_queue: repo::end_position(t, task.project_id.as_deref(), Status::ReadyForMerge)?,
            review_due: finish::review_due(&task, project.as_ref(), app.config.no_agents),
        });
        for n in &decision.notices {
            say(t, &task.id, n)?;
        }
        let queued: Vec<String> = repo::queued(t, &task.id)?.into_iter().map(|q| q.text).filter(|q| !q.trim().is_empty()).collect();
        let queued = (!queued.is_empty()).then(|| queued.join("\n\n"));
        Ok(Some(Ended { run, decision, later, queued, due }))
    })
}
fn say(t: &crate::platform::db::Tx<'_>, task: &str, n: &finish::Note) -> Res<()> {
    match &n.detail {
        Some(detail) => threads::notice_with(t, task, n.level, &n.text, detail),
        None => threads::notice(t, task, n.level, &n.text),
    }
    .map(drop)
}
fn tell(app: &App, task: &str, level: &'static str, text: String, detail: Option<String>) {
    if let Err(e) = app.tx(|t| say(t, task, &finish::Note { level, text, detail })) {
        warn!("runs", "task {task}: {e}");
    }
}

/// Writes what the run's end made of its task, unless it was given another run since.
async fn write_column(app: &App, run: &Run, edit: &Edit) -> Res<bool> {
    let _held = app.lock(Lock::Task, &run.task_id).await;
    app.tx(|t| {
        if run::later_than(t, run)? {
            return Ok(false);
        }
        let Some(before) = repo::get(t, &run.task_id)? else { return Ok(false) };
        let mut edit = edit.onto(&before)?;
        if run.kind == Kind::Compact && before.settled_at.is_some() && !edit.has("settled_at") {
            put!(edit.settled_at = before.settled_at.clone());
        }
        let now = time::now();
        derive(&before, &mut edit, &now, None);
        let after = repo::commit(t, &before.id, &edit, &now)?;
        tasks::moved(t, &before, &after, &Actor::Board);
        Ok(true)
    })
}

/// Asks the task's agent to finish its todo list.
async fn nudge(app: &App, id: &str, items: &[Todo], due: Option<&FinishDue>, hops: i64) -> Res<()> {
    let note = finish::nudge_note(items);
    tell(app, id, note.level, note.text, note.detail);
    let text = app.read(|t| match repo::get(t, id)? {
        Some(task) => facts::with_due_finish(t, &task, due, finish::nudge(items)),
        None => Ok(finish::nudge(items)),
    })?;
    let Err(why) = super::send(app, id, Outgoing { auto: true, hops, ..Outgoing::board(text) }).await else { return Ok(()) };
    warn!("runs", "task {id}: asking its agent to finish its todo list failed: {why}");
    unless_gone(
        tasks::change(app, id, Actor::Board, |t| {
            if t.status != Status::InProgress || t.running {
                return None;
            }
            let mut edit = Edit::of(t);
            put!(edit.status = Status::NeedsAttention);
            put!(edit.attention_reason = Some(finish::todo_reason(items)));
            Some(edit)
        })
        .await,
    )
    .map(drop)
}

/// The files as the run left them; whether it only wrote its task's plan.
async fn checkpoint(app: &App, id: &str, exit: &RunExit, tail: &str) -> Res<bool> {
    let Some(run) = app.read(|t| run::get(t, id))?.filter(Run::is_live) else { return Ok(false) };
    if run.phase == Phase::Running && !run.between_turns && run.kind != Kind::Compact {
        let failed = matches!(finish::outcome_of(&run, exit, tail, false), Outcome::Failed(_));
        checkpoints::after_turn(app, &run, if failed { TurnEnd::Failed } else { TurnEnd::Stopped }).await;
    }
    match app.read(|t| repo::get(t, &run.task_id))? {
        Some(task) => checkpoints::plan_only(app, &task, &run).await,
        None => Ok(false),
    }
}

/// Starts the tasks this run worked for too that something was said to meanwhile.
async fn release_followers(app: &App, run: &Run) -> Res<()> {
    for id in app.read(|t| run::granted(t, &run.id))? {
        let (task, queued) = app.read(|t| Ok((repo::get(t, &id)?, repo::queued(t, &id)?)))?;
        if queued.is_empty() || task.is_none_or(|t| t.status != Status::Todo || t.running) {
            continue;
        }
        let blank = queued.iter().all(|q| q.text.trim().is_empty());
        let sent = if blank { super::send(app, &id, Outgoing::board("")).await } else { super::send_queued(app, &id).await };
        if let Err(why) = sent {
            warn!("runs", "task {id}: sending what was queued while its lead worked failed: {why}");
            tell(app, &id, "error", format!("Couldn't send the queued message: {}", first_line(&why.text())), None);
        }
    }
    Ok(())
}
fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("it failed")
}

/// Moves the tasks whose work their lead did: to review with what it changed there, or closed when it changed nothing.
async fn settle_followers(app: &App, id: &str, decision: &Decision) -> Res<()> {
    if !sets::lead_finished(decision) {
        return Ok(());
    }
    let (lead, waiting): (Option<Task>, Vec<Task>) = app.read(|t| Ok((repo::get(t, id)?, repo::in_set(t, id)?)))?;
    let Some(lead) = lead.filter(|l| l.lead_id.is_none()) else { return Ok(()) };
    for task in waiting.into_iter().filter(|t| t.id != lead.id && lead::lead_of(t) == lead.id && sets::awaits_lead(t)) {
        let has_work = base::has_work_to_merge(app, &task).await?;
        let decide = |t: &Task| {
            if !sets::awaits_lead(t) {
                return None;
            }
            let mut edit = Edit::of(t);
            if has_work {
                put!(edit.status = Status::InReview);
            } else {
                put!(edit.status = Status::Done);
                put!(edit.resolution = Some(Resolution::NotDone));
            }
            Some(edit)
        };
        let after = unless_gone(tasks::change(app, &task.id, Actor::Board, decide).await)?;
        if after.is_none_or(|t| t.status == Status::Todo) {
            continue;
        }
        let key = &task.key;
        if has_work {
            tell(app, id, "info", format!("Moved {key} to In review: it has changes in its repository, reviewed and merged as its own task"), None);
            crate::github::pulls::find_later(app, &task.id);
        } else {
            tell(app, id, "info", format!("Closed {key} as not done: {NO_CHANGES}"), None);
            tell(app, &task.id, "info", format!("Closed as not done when {}'s run ended: {NO_CHANGES}", lead.key), None);
        }
    }
    Ok(())
}

pub async fn ended(app: &App, id: &str, task: &str, exit: &RunExit, tail: &str) -> Res<()> {
    let plan_only = checkpoint(app, id, exit, tail).await?;
    let detached = !app.run_dir(id).detached().is_empty();
    let first = {
        let _held = app.lock(Lock::Task, task).await;
        record(app, id, exit, tail, plan_only, detached)?
    };
    let Some(Ended { run, decision, later, queued, due }) = first else { return Ok(()) };
    app.tx(|t| waits::over(t, task, id))?;
    agents::tokens::run_ended(app, task);
    background::run_ended(app, &run)?;
    crate::servers::run_ended(app, task).await;
    permissions::requests::ended(app, &run, !later)?;
    crate::mcp::ended(app, &run);
    app.live.end_preview(task);
    if run.kind == Kind::Review {
        let outcome = match finish::outcome_of(&run, exit, tail, false) {
            Outcome::Ok => ReviewOutcome::Ok,
            Outcome::Cancelled => ReviewOutcome::Cancelled,
            Outcome::Failed(why) => ReviewOutcome::Failed(why),
        };
        app.changes.offer(Change::ReviewFinished { thread: task.into(), run: id.into(), outcome, attention: run.attention.clone() });
    }
    release_followers(app, &run).await?;
    if later {
        return Ok(());
    }
    crate::github::pulls::find_later(app, task);
    if let Some(queued) = queued.filter(|_| decision.send_queued) {
        match super::send_queued(app, task).await {
            Ok(t) if t.running || t.waiting => return Ok(()),
            Err(why) if app.read(|t| run::live(t, task))?.is_none() => {
                tell(app, task, "error", format!("Couldn't send the queued message: {}", first_line(&why.text())), Some(queued));
            }
            _ => {}
        }
    }
    if !write_column(app, &run, &decision.edit).await? {
        return Ok(());
    }
    if let Some(items) = &decision.nudge {
        nudge(app, task, items, due.as_ref(), run.hops).await?;
    }
    if decision.review {
        app.changes.offer(Change::ReviewDue(task.into()));
    }
    let due = due.filter(|_| decision.work_done).map(|d| WorkflowDue { workflow_id: d.workflow_id, node: d.node, run_id: d.run_id });
    if due.is_some() || decision.merge_finished {
        app.changes.offer(Change::WorkflowWorkDone { task: task.into(), due, merge_finished: decision.merge_finished });
    }
    settle_followers(app, task, &decision).await
}
