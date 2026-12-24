//! What a run's agent is given while it works (docs/plan/07-runs.md): messages, and being asked to stop. It also ends the
//! agent's input once there is nothing left for it to do.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::background::{self, Ended, Job};
use super::finish::lasting;
use super::queue::plain_ahead;
use super::run::{self, Kind, Run, Stop};
use super::state::{Later, Timer, later};
use super::{listen, shim};
use crate::app::App;
use crate::contract::types::{BackgroundItemKind, ConflictReason, TaskKind};
use crate::error::{Res, conflict};
use crate::platform::changes::{Change, RunExit};
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::row::Cols;
use crate::platform::text::uuid;
use crate::platform::time;
use crate::tasks::repo::{self, Steered, from_agent};
use crate::threads::{self, store::Meta};

const STOP_GRACE: Duration = Duration::from_secs(10);
const STEER_GRACE: Duration = Duration::from_secs(30);
const BACKGROUND_GRACE: Duration = Duration::from_secs(120);
const FOLLOW_UP_GRACE: Duration = Duration::from_secs(15);
const SHELLS_GRACE: Duration = Duration::from_secs(10);
const DETACH_AFTER: Duration = Duration::from_millis(1500);
const DETACH_RETRY: Duration = Duration::from_secs(5);
const DETACH_FOR: Duration = Duration::from_secs(120);
const BACKGROUND_STOP: &str = "bgstop-";

/// A message, as an agent's input has it.
pub fn message_line(id: &str, text: &str) -> String {
    json!({"type": "user", "uuid": id, "message": {"role": "user", "content": text}}).to_string()
}
fn control_line(id: &str, request: &Value) -> String {
    json!({"type": "control_request", "request_id": id, "request": request}).to_string()
}

pub fn close_and_kill(app: &App, run: &str) -> bool {
    let dir = app.run_dir(run);
    dir.keep_killed();
    dir.close_input();
    shim::kill(&dir)
}
/// Whether the agent takes a turn on what becomes of its background work.
fn follows_up(app: &App, run: &Run) -> bool {
    run.kind != Kind::Compact && app.run_dir(&run.id).accepts_input()
}
fn is_stopping(app: &App, run: &str) -> Res<bool> {
    Ok(app.read(|t| run::get(t, run))?.is_some_and(|r| r.stop != Stop::None))
}
fn publish(t: &Tx<'_>, task: &str) -> Res<()> {
    if let Some(task) = repo::get(t, task)? {
        repo::told(t, &task);
    }
    Ok(())
}
fn waiting(app: &App, run: &Run) -> Res<Vec<Steered>> {
    app.read(|t| repo::steers(t, &run.task_id, Some(&run.id)))
}

/// Gives the agent the messages that were sent to it and that it hasn't been given yet.
pub async fn write_steers(app: &App, task: &str) -> Res<bool> {
    let mut wrote = false;
    for steer in app.read(|t| repo::steers(t, task, None))? {
        if steer.written {
            continue;
        }
        let text = crate::agents::prompt::steer(app, task, &steer.text).unwrap_or_else(|_| steer.text.clone());
        if !app.run_dir(&steer.run_id).append_input(&message_line(&steer.id, &text)) {
            break;
        }
        app.tx(|t| repo::steer_written(t, &steer.id))?;
        wrote = true;
    }
    if wrote {
        app.tx(|t| publish(t, task))?;
    }
    Ok(wrote)
}

/// The agent took a message in: it is part of the thread from here. Whether it was one of the board's.
pub fn steered(t: &Tx<'_>, run: &Run, id: &str) -> Res<bool> {
    let Some(steer) = repo::take_steer(t, &run.task_id, id)? else { return Ok(false) };
    let now = run::get(t, &run.id)?;
    let by_agent = from_agent(&steer.source, &steer.text);
    let meta = Meta { from_agent: by_agent, routine: steer.source == "routine", ..Meta::default() };
    let write_no = threads::user_message(t, &run.task_id, &steer.text, meta, true)?;
    let mut cols = Cols::new().set("between_turns", false).set("hops", steer.hops);
    if now.as_ref().is_some_and(|r| r.stop == Stop::Interrupted) {
        cols.put("stop", Stop::None);
    }
    if !by_agent {
        cols.put("attention", None::<String>);
        cols.put("finished", false);
    }
    if now.is_some_and(|r| r.between_turns) {
        cols.put("write_no", write_no);
    }
    run::update(t, &run.id, &cols)?;
    run::charge_automation_runs(t, &run.id, steer.automation_run_id.as_slice())?;
    publish(t, &run.task_id)?;
    Ok(true)
}

/// How many of the queued messages the agent takes when its turn ends.
pub fn queued_for_turn_end(app: &App, run: &Run, queued: &[repo::Queued]) -> usize {
    if run.is_live() && follows_up(app, run) { plain_ahead(queued) } else { 0 }
}
async fn steer_queued(app: &App, run: &Run) -> Res<bool> {
    let at = time::now();
    let moved = app.tx(|t| {
        let Some(now) = run::get(t, &run.id)?.filter(|r| r.stop == Stop::None && r.result_error.is_none()) else { return Ok(false) };
        let queued = repo::queued(t, &run.task_id)?;
        let n = queued_for_turn_end(app, &now, &queued);
        if queued[..n].iter().all(|q| q.text.trim().is_empty()) {
            return Ok(false);
        }
        let all = repo::take_queued(t, &run.task_id)?;
        for q in all[..n].iter().filter(|q| !q.text.trim().is_empty()) {
            let steer = Steered {
                id: uuid(),
                run_id: run.id.clone(),
                text: q.text.clone(),
                source: q.source.clone(),
                automation_run_id: q.automation_run_id.clone(),
                hops: q.hops,
                written: false,
            };
            repo::add_steer(t, &run.task_id, &steer, &at)?;
        }
        all[n..].iter().try_for_each(|q| repo::enqueue(t, &run.task_id, q, &at))?;
        Ok(true)
    })?;
    if moved && !write_steers(app, &run.task_id).await? {
        app.tx(|t| publish(t, &run.task_id))?;
    }
    Ok(moved)
}
fn close_unless_taken_in(app: &App, run: &Run, waits: Vec<String>) {
    let run = run.clone();
    later(app, Timer::Steer, &run.id.clone(), STEER_GRACE, move |app| {
        Box::pin(async move {
            if waiting(&app, &run)?.iter().any(|s| waits.contains(&s.id)) {
                crate::warn!("runs", "run={} the agent didn't take in the messages sent to it; ending its run", run.id);
                app.run_dir(&run.id).close_input();
            }
            Ok(())
        })
    });
}

/// Whether the run rests with nothing but servers of its agent's going.
fn only_servers(app: &App, run: &str) -> Res<bool> {
    let Some(now) = app.read(|t| run::get(t, run))? else { return Ok(false) };
    if !now.is_live() || !now.between_turns || now.stop != Stop::None || now.kind == Kind::Compact || !waiting(app, &now)?.is_empty() {
        return Ok(false);
    }
    let dir = app.run_dir(run);
    Ok(background::detachable(&dir.jobs(), &dir.waited()))
}
fn detach_later(app: &App, run: &Run) -> Res<()> {
    let task = app.read(|t| repo::get(t, &run.task_id))?;
    let works = task.is_some_and(|t| t.kind == TaskKind::Task && lasting(&t).is_none());
    if !listen::SUPPORTED || run.kind == Kind::Compact || !works || !only_servers(app, &run.id)? || app.runs.is_set(Timer::Detach, &run.id) {
        return Ok(());
    }
    let id = run.id.clone();
    later(app, Timer::Detach, &run.id, DETACH_AFTER, move |app| Box::pin(async move { detach(&app, &id).await }));
    Ok(())
}
async fn detach(app: &App, run: &str) -> Res<()> {
    let dir = app.run_dir(run);
    let until = Instant::now() + DETACH_FOR;
    loop {
        if !only_servers(app, run)? {
            return Ok(());
        }
        if dir.agent_pid().is_some_and(listen::shells_listen) {
            break;
        }
        if Instant::now() >= until {
            return Ok(());
        }
        tokio::time::sleep(DETACH_RETRY).await;
    }
    let left = dir.jobs();
    dir.set_detached(&left);
    if shim::kill_agent_only(&dir) {
        let ids: Vec<_> = left.iter().filter_map(|j| j.id.as_deref()).collect();
        crate::info!("runs", "run={run} its turn ended with only servers left in the background; ending it, and leaving {} running", ids.join(", "));
    } else {
        dir.set_detached(&[]);
    }
    Ok(())
}

/// Ends the run unless its agent takes a turn on what became of its background work. An agent that says something still
/// is given that long again.
fn close_unless_turn_starts(app: &App, run: &Run, grace: Duration) -> Res<()> {
    let at = app.read(|t| run::get(t, &run.id))?.map_or(u64::MAX, |r| r.out_offset);
    let id = run.id.clone();
    later(app, Timer::Grace, &run.id, grace, move |app| no_turn(app, id, at, grace));
    Ok(())
}
fn no_turn(app: App, id: String, at: u64, grace: Duration) -> Later {
    Box::pin(async move {
        let mut at = at;
        loop {
            let Some(now) = app.read(|t| run::get(t, &id))?.filter(|r| r.is_live() && r.between_turns) else { return Ok(()) };
            if !app.run_dir(&id).jobs().is_empty() {
                return Ok(());
            }
            if now.out_offset > at {
                at = now.out_offset;
                tokio::time::sleep(grace).await;
                continue;
            }
            crate::warn!("runs", "run={id} the agent took no turn on its background tasks' outcome; ending its run");
            app.runs.over(Timer::Grace, &id);
            return turn_ended(&app, &now).await;
        }
    })
}

/// A turn is over: the agent goes on with what is queued or in the background, or ends.
pub async fn turn_ended(app: &App, run: &Run) -> Res<()> {
    let _task = app.lock(Lock::Task, &run.task_id).await;
    steer_queued(app, run).await?;
    let waits = waiting(app, run)?;
    if !waits.is_empty() {
        close_unless_taken_in(app, run, waits.into_iter().map(|s| s.id).collect());
        return Ok(());
    }
    let dir = app.run_dir(&run.id);
    if !dir.jobs().is_empty() {
        dir.set_ended(None);
        if is_stopping(app, &run.id)? {
            close_and_kill(app, &run.id);
            return Ok(());
        }
        return detach_later(app, run);
    }
    if let Some(ended) = dir.ended() {
        dir.set_ended(None);
        if !ended.all_taken() && follows_up(app, run) && !is_stopping(app, &run.id)? {
            return close_unless_turn_starts(app, run, FOLLOW_UP_GRACE);
        }
    }
    dir.close_input();
    Ok(())
}

/// The agent said what of its work goes on in the background.
pub async fn background_changed(app: &App, run: &Run, given: &[Value]) -> Res<()> {
    let dir = app.run_dir(&run.id);
    let before = dir.jobs();
    let after = background::listed(&before, given, &time::now());
    dir.set_jobs(&after);
    background::sync(app, &run.id)?;
    let Some(now) = app.read(|t| run::get(t, &run.id))?.filter(Run::is_live) else { return Ok(()) };
    let follows = follows_up(app, run);
    if !now.between_turns {
        let mut gone: Vec<Option<String>> = before.iter().filter(|j| j.id.is_some() && !after.iter().any(|a| a.id == j.id)).map(|j| j.id.clone()).collect();
        if before.iter().any(|j| j.id.is_none()) && after.len() < before.len() {
            gone.push(None);
        }
        if follows && !gone.is_empty() {
            let mut ended = dir.ended().unwrap_or_default();
            ended.ended.extend(gone);
            dir.set_ended(Some(&ended));
        }
        return Ok(());
    }
    if !after.is_empty() {
        return Ok(());
    }
    let stopped = dir.killed();
    let by_itself = before.iter().any(|j| j.id.is_none() || !stopped.iter().any(|s| s.id == j.id));
    if follows && by_itself && !is_stopping(app, &run.id)? {
        return close_unless_turn_starts(app, &now, BACKGROUND_GRACE);
    }
    turn_ended(app, &now).await
}
/// The agent took in what became of one of its background tasks.
pub fn took_in(app: &App, run: &Run, job: &str) {
    if !follows_up(app, run) {
        return;
    }
    let dir = app.run_dir(&run.id);
    let mut ended: Ended = dir.ended().unwrap_or_default();
    if !ended.taken.iter().any(|t| t == job) {
        ended.taken.push(job.to_owned());
        dir.set_ended(Some(&ended));
    }
}

fn stop_unless_interrupted(app: &App, run: &str, stop: String) {
    let id = run.to_owned();
    later(app, Timer::Stop, run, STOP_GRACE, move |app| {
        Box::pin(async move {
            let asked = |r: &Run| r.is_live() && r.stop == Stop::Requested && r.stop_id.as_deref().unwrap_or_default() == stop;
            if app.read(|t| run::get(t, &id))?.is_some_and(|r| asked(&r)) {
                crate::warn!("runs", "run={id} the agent didn't end its turn when stopped; stopping its process");
                close_and_kill(&app, &id);
            }
            Ok(())
        })
    });
}
/// Asks the agent to end its turn, and makes it a while later. Whether it could be asked.
pub fn interrupt(app: &App, run: &str, stop: &str) -> bool {
    let sent = app.run_dir(run).append_input(&control_line(stop, &json!({"subtype": "interrupt"})));
    if sent {
        stop_unless_interrupted(app, run, stop.to_owned());
    }
    sent
}
/// Stops a run: its turn, unless `kill`, or when nothing but background work goes on.
pub fn stop(app: &App, run: &Run, kill: bool) -> Res<()> {
    let stop = format!("stop-{}", uuid());
    app.tx(|t| run::update(t, &run.id, &Cols::new().set("stop", Stop::Requested).set("stop_id", &stop)))?;
    let dir = app.run_dir(&run.id);
    let rests = || -> Res<bool> {
        let between = app.read(|t| run::get(t, &run.id))?.is_some_and(|r| r.between_turns);
        Ok(!dir.jobs().is_empty() && between && waiting(app, run)?.is_empty())
    };
    if !kill && !rests()? && interrupt(app, &run.id, &stop) {
        return Ok(());
    }
    if !close_and_kill(app, &run.id) && !dir.started() {
        let exit = RunExit { error: Some("it was stopped before its agent started".into()), ..RunExit::default() };
        app.changes.offer(Change::RunExited { run: run.id.clone(), task: run.task_id.clone(), exit, error_tail: String::new() });
    }
    Ok(())
}

/// Stops the agent's background shells, or one of them. Which it was asked to stop.
pub fn stop_background(app: &App, run: &Run, id: Option<&str>) -> Res<Vec<String>> {
    let dir = app.run_dir(&run.id);
    let shells: Vec<Job> =
        dir.jobs().into_iter().filter(|j| background::kind_of(j) == BackgroundItemKind::Shell && (id.is_none() || j.id.as_deref() == id)).collect();
    if shells.is_empty() {
        return Err(conflict(
            ConflictReason::ChangedMeanwhile,
            id.map_or_else(|| "the agent has no background shells going".to_owned(), |id| format!("the agent has no background shell {id}")),
        ));
    }
    dir.add_killed(&shells);
    let ask = |id: &String| dir.append_input(&control_line(&format!("{BACKGROUND_STOP}{}", uuid()), &json!({"subtype": "stop_task", "task_id": id})));
    let asked: Vec<String> = shells.iter().filter_map(|j| j.id.clone()).filter(ask).collect();
    if asked.len() < shells.len() {
        crate::warn!("runs", "run={} stopping the run to end its background shells", run.id);
        stop(app, run, false)?;
        return Ok(asked);
    }
    let (run, still) = (run.id.clone(), asked.clone());
    later(app, Timer::Shells, &run.clone(), SHELLS_GRACE, move |app| {
        Box::pin(async move {
            let left = app.run_dir(&run).jobs().iter().any(|j| j.id.as_ref().is_some_and(|id| still.contains(id)));
            if let (true, Some(now)) = (left, app.read(|t| run::get(t, &run))?.filter(Run::is_live)) {
                crate::warn!("runs", "run={run} the agent didn't stop its background tasks; stopping the run");
                stop(&app, &now, false)?;
            }
            Ok(())
        })
    });
    Ok(asked)
}
/// The agent's answer to having been asked that. Whether it was one.
pub fn on_stop_response(app: &App, run: &Run, response: &Value) -> Res<bool> {
    if !response["request_id"].as_str().is_some_and(|id| id.starts_with(BACKGROUND_STOP)) {
        return Ok(false);
    }
    if response["subtype"] != "success" {
        crate::warn!("runs", "run={} the agent refused to stop a background task; stopping the run", run.id);
        stop(app, run, false)?;
    }
    Ok(true)
}

/// Goes on with a run that a server before this one followed.
pub async fn rearm(app: &App, run: &Run) -> Res<()> {
    if !app.run_dir(&run.id).accepts_input() {
        return Ok(());
    }
    if run.stop == Stop::Requested {
        stop_unless_interrupted(app, &run.id, run.stop_id.clone().unwrap_or_default());
    }
    if !run.between_turns {
        return Ok(());
    }
    write_steers(app, &run.task_id).await?;
    if waiting(app, run)?.is_empty() && run.stop == Stop::None && app.run_dir(&run.id).jobs().is_empty() && follows_up(app, run) {
        return close_unless_turn_starts(app, run, BACKGROUND_GRACE);
    }
    turn_ended(app, run).await
}
