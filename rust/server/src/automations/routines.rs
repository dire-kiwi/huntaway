//! A profile's routines: they wake its assistant, in its own thread or in one under it whose report the assistant's
//! thread gets.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::act::{Stopped, failed};
use super::delivery::{Place, Vars, cut, render, untrusted_note};
use super::schedule::{DAY, day_start, day_time_text, when_text};
use super::store::{self, Stored};
use super::{changed, why, zone};
use crate::app::{App, Inner};
use crate::assistant::Owner;
use crate::contract::types::*;
use crate::error::{Error, Res};
use crate::platform::changes::{Actor, RunExit};
use crate::platform::db::Tx;
use crate::platform::row::Rows;
use crate::platform::text::uuid;
use crate::platform::time;
use crate::runs::run::{self, Kind, Outcome};
use crate::runs::{self, finish, launch, queue::Outgoing};
use crate::tasks::repo::{self, Edit, Family, NewRow, put};
use crate::threads::store::Entry;
use crate::threads::{self, readers};
use crate::{assistant, profiles, warn};

/// What the assistant says when there is nothing to tell.
const NO_REPLY: &str = "NO_REPLY";
const KEEP_THREADS: i64 = 14 * DAY;
const MAX_REPORT_CHARS: usize = 20_000;

/// Why its assistant isn't woken here, when it moved to another host.
pub fn elsewhere(app: &Inner, c: &Connection, profile: &str) -> Res<Option<String>> {
    let Some(p) = profiles::get(c, profile)? else { return Ok(None) };
    let Some(host) = p.assistant_host.filter(|h| *h != app.identity.host_id) else { return Ok(None) };
    let on = c.one::<String>("SELECT name FROM links WHERE id = ?", [&host])?.unwrap_or(host);
    let (name, here) = (p.name, &app.identity.host_name);
    let why = format!("{name}'s assistant runs on {on}, so routines on {here} don't wake it: make this one on {on}, in its assistant's Routines tab there");
    Ok(Some(why))
}
pub fn spent_today(app: &Inner, c: &Connection, automation: &str, now: i64) -> Res<f64> {
    store::spent(c, automation, Some(&time::iso(day_start(&zone(app), now))))
}

fn new_thread(t: &Tx<'_>, assistant: &Task, run: &str, title: String) -> Res<Task> {
    // The agent, model and effort the profile's settings have for its assistant now.
    let mut edit = Edit::of(&launch::thread_start(t, assistant)?.map_or_else(|| assistant.clone(), |e| e.task));
    let picked = edit.task.clone();
    edit.task = Task { profile_id: assistant.profile_id.clone(), ..Task::default() };
    put!(edit.title = title);
    put!(edit.status = Status::Todo);
    put!(edit.use_worktree = false);
    put!(edit.task_type = Some(TaskType::Routine));
    put!(edit.parent_id = Some(assistant.id.clone()));
    put!(edit.work_dir = assistant.work_dir.clone());
    put!(edit.permission_mode = assistant.permission_mode);
    put!(edit.title_pinned = true);
    put!(edit.model = picked.model);
    put!(edit.effort = picked.effort);
    put!(edit.claude_config_id = picked.claude_config_id);
    let thread = repo::insert(t, &uuid(), &NewRow { family: Family::Assistant, edit, generate_title: false }, &time::now())?;
    store::set_run_task(t, run, Some(&thread.id))?;
    repo::told(t, &thread);
    Ok(thread)
}
/// Forgets a thread whose agent couldn't start.
fn drop_thread(t: &Tx<'_>, thread: &str, run: &str) -> Res<()> {
    store::set_run_task(t, run, None)?;
    if repo::get(t, thread)?.is_some_and(|t| !t.running) {
        repo::delete(t, thread)?;
        t.emit(json!({"type": "task_deleted", "id": thread, "project_id": null}));
    }
    Ok(())
}

/// Wakes the assistant for a run; the thread it works in.
pub async fn message(app: &App, a: &Stored, run: &str, vars: &Vars<'_>, how: &str, text: &str, mode: AssistantMode) -> Result<String, Stopped> {
    let assistant = assistant::get(app, &Owner::profile(&a.profile_id), false).await.map_err(|e| failed(why(&e)))?;
    let (body, outside) = render(text, vars, Place::Text);
    let note = if outside { untrusted_note(vars, false) } else { String::new() };
    let (name, body) = (&a.name, body.trim());
    let cant = |e: Error| match e {
        Error::NotFound { .. } => failed("the assistant is gone"),
        e => Stopped::from(e),
    };
    if mode == AssistantMode::Thread {
        app.tx(|t| store::set_run_task(t, run, Some(&assistant.id)))?;
        let text = format!("From your routine \"{name}\", {how}:\n\n{note}{body}");
        let said = Outgoing { text, source: "routine", automation_run_id: Some(run.to_owned()), ..Outgoing::default() };
        if let Err(e) = runs::send(app, &assistant.id, said).await {
            app.tx(|t| store::set_run_task(t, run, None))?;
            return Err(cant(e));
        }
        return Ok(assistant.id);
    }
    let when = when_text(vars.zone, vars.now);
    let thread = app.tx(|t| new_thread(t, &assistant, run, format!("{name} · {when}")))?;
    let text = format!(
        "This is a run of your routine \"{name}\", {how} ({when}), in a thread of its own (A-{}).\n\n{note}{body}\n\nWhen you're done, reply with a short \
         report for the user: it's posted to your main thread. If there's nothing new or worth telling them, reply with just {NO_REPLY}, and nothing is posted.",
        thread.number
    );
    if let Err(e) = runs::send(app, &thread.id, Outgoing { text, source: "routine", ..Outgoing::default() }).await {
        app.tx(|t| drop_thread(t, &thread.id, run))?;
        return Err(cant(e));
    }
    Ok(thread.id)
}

pub fn is_quiet(said: &str) -> bool {
    let last = said.lines().map(str::trim).rfind(|l| !l.is_empty());
    last.is_none_or(|l| l.trim_matches(|c| "`*_.\"' ".contains(c)) == NO_REPLY)
}

/// Tells the assistant what came of a routine's thread.
pub fn finished(t: &Tx<'_>, thread: &Task, outcome: &Outcome, attention: Option<&str>) -> Res<()> {
    let Some(assistant) = &thread.parent_id else { return Ok(()) };
    let run = store::run_of_task(t, &thread.id)?;
    let automation = run.as_ref().map_or(Ok(None), |r| store::get(t, &r.automation_id))?;
    let name = automation.as_ref().map_or_else(|| thread.title.split(" · ").next().unwrap_or_default(), |a| &a.name);
    let (kind, text) = match (outcome, attention) {
        (Outcome::Cancelled, _) => (RunOutcome::Stopped, None),
        (Outcome::Failed(why), _) => (RunOutcome::Failed, Some(why.lines().next().unwrap_or_default().to_owned())),
        (Outcome::Ok, Some(asked)) => (RunOutcome::Asked, Some(asked.to_owned())),
        (Outcome::Ok, None) => {
            let said = readers::said_since_asked(t, &thread.id)?.unwrap_or_default();
            if is_quiet(&said) { (RunOutcome::Quiet, None) } else { (RunOutcome::Reported, Some(cut(said.trim(), MAX_REPORT_CHARS))) }
        }
    };
    if let Some(text) = text {
        if repo::exists(t, assistant)? {
            let metadata = json!({
                "automation_id": automation.as_ref().map(|a| &a.id), "automation": name, "task_id": thread.id, "key": thread.key, "outcome": kind, "text": text,
            });
            let n = threads::report(t, assistant, if kind == RunOutcome::Failed { "error" } else { "info" }, &text, metadata)?;
            t.emit(json!({"type": "routine_report", "id": n, "task_id": thread.id, "automation": name, "outcome": kind, "text": text}));
        } else {
            warn!("automations", "task={} posting a routine's report: the assistant is gone", thread.id);
        }
    }
    if let Some(run) = run {
        let cost = repo::get(t, &thread.id)?.map_or(thread.cost_usd, |now| now.cost_usd);
        store::set_outcome(t, &run.id, kind, Some(cost))?;
        automation.iter().for_each(|a| changed(t, a));
    }
    Ok(())
}

/// A run of an agent's ended: what it cost goes to the automations it worked for, and a routine's thread reports.
pub fn run_ended(app: &App, id: &str, exit: &RunExit, error_tail: &str) -> Res<()> {
    app.tx(|t| {
        let Some(run) = run::get(t, id)?.filter(|r| r.kind != Kind::Compact) else { return Ok(()) };
        store::agent_run_ended(t, &run.id)?.iter().for_each(|a| changed(t, a));
        let thread = repo::get(t, &run.task_id)?.filter(|t| t.kind == TaskKind::Task && t.task_type == Some(TaskType::Routine));
        match thread {
            Some(thread) if !run::later_than(t, &run)? => finished(t, &thread, &finish::outcome_of(&run, exit, error_tail, false), run.attention.as_deref()),
            _ => Ok(()),
        }
    })
}

/// What the routines posted that the assistant hasn't been told of, in words for its next turn.
pub fn unread_reports(app: &Inner, c: &Connection, assistant: &str) -> Res<Option<(String, Vec<Entry>)>> {
    let reports = threads::store::unread_reports(c, assistant)?;
    if reports.is_empty() {
        return Ok(None);
    }
    let zone = zone(app);
    let mut text = String::from("Since your last turn, your routines posted these in this thread (the user has seen them):\n");
    for m in &reports {
        let of = |key: &str, or: &str| m.item["metadata"][key].as_str().unwrap_or(or).to_owned();
        let what = match of("outcome", "").as_str() {
            "failed" => "failed",
            "asked" => "is waiting for the user",
            _ => "reported",
        };
        let when = time::parse(&m.created_at).map(|t| day_time_text(&zone, t)).unwrap_or_default();
        let said = of("text", m.item["text"].as_str().unwrap_or_default());
        text.push_str(&format!("\n### \"{}\" {what} ({}, {when})\n\n{}\n", of("automation", "A routine"), of("key", ""), said.trim()));
    }
    text.push_str("\n---\n\n");
    Ok(Some((text, reports)))
}
pub fn mark_read(t: &Tx<'_>, assistant: &str, reports: &[Entry]) -> Res<()> {
    for m in reports {
        let mut metadata = m.item["metadata"].clone();
        if !metadata.is_object() {
            metadata = json!({});
        }
        metadata["read"] = Value::Bool(true);
        threads::update_item(t, assistant, m.item["id"].as_str().unwrap_or_default(), json!({"metadata": metadata}))?;
    }
    Ok(())
}

pub async fn prune_threads(app: &App, now: i64) -> Res<()> {
    for id in app.read(|t| store::old_threads(t, &time::iso(now - KEEP_THREADS)))? {
        if let Err(e) = runs::deletion::delete(app, &id, false, Actor::Board).await {
            warn!("automations", "task={id} pruning an old routine thread: {}", why(&e));
        }
    }
    Ok(())
}
