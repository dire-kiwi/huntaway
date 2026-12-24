//! Sending a message to a thread's agent (docs/plan/07-runs.md): a run starts on it, one at work takes it in, or it
//! waits. With what else begins, holds back or ends a run.

use crate::agents::titles;
use crate::agents::{context, tools};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, invalid, unavailable};
use crate::platform::changes::{Actor, Change, RunExit};
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::row::Cols;
use crate::platform::text::uuid;
use crate::platform::time;
use crate::profiles::{self, configs, limits, usage};
use crate::runs::dir::{Support, support};
use crate::runs::queue::{self, Combined, Facts, LiveRun, Outgoing, Refusal, Take, combine};
use crate::runs::run::{self, Kind, Phase, Run, Stop};
use crate::runs::{input, launch, shim};
use crate::tasks::lanes::{self, is_merged};
use crate::tasks::repo::{self, Edit, Steered, put};
use crate::tasks::{self, decide, kind, sets};
use crate::threads::{self, store::Meta};
use crate::{agents::prompt::start as prompts, projects};

fn refused(r: &Refusal) -> Error {
    match r {
        Refusal::Archived(project) => {
            conflict(ConflictReason::Archived, format!("the project \"{project}\" is archived; unarchive it in the board's settings to run its agents"))
        }
        Refusal::MergeQueued(after) => conflict(
            ConflictReason::Merging,
            format!("this task is queued to merge after \"{after}\"; move it out of Ready for merge to talk to its agent now"),
        ),
        Refusal::NoAgents => unavailable("agents", "This host doesn't run agents (it was started with --no-agents)"),
        Refusal::AlreadyRunning => conflict(ConflictReason::AlreadyRunning, "an agent is already running on this thread"),
        Refusal::NoConversation => invalid("text", "There's no conversation to compact yet"),
    }
}
fn nothing_queued() -> Error {
    conflict(ConflictReason::ChangedMeanwhile, "nothing is queued to send")
}
fn actor(message: Option<&Outgoing>) -> Actor {
    if message.is_some_and(|m| m.source == "user") { Actor::User } else { Actor::Board }
}

/// Writes a change of a task's here, with what follows from it, without handing it on.
fn write(t: &Tx<'_>, before: &Task, mut edit: Edit, now: &str) -> Res<Task> {
    decide::derive(before, &mut edit, now, None);
    repo::commit(t, &before.id, &edit, now)
}
fn publish(t: &Tx<'_>, id: &str) -> Res<Task> {
    let task = repo::need(t, id)?;
    repo::told(t, &task);
    Ok(task)
}
fn is_blank(queued: &[repo::Queued]) -> bool {
    queued.iter().all(|q| q.text.trim().is_empty())
}

/// Ends a run that never started, or that can't be followed.
fn give_up(app: &App, run: &Run, why: &str) {
    let dir = app.run_dir(&run.id);
    dir.keep_killed();
    shim::reap(&dir);
    let exit = RunExit { error: Some(why.to_owned()), ..RunExit::default() };
    app.changes.offer(Change::RunExited { run: run.id.clone(), task: run.task_id.clone(), exit, error_tail: String::new() });
}

/// Gets a run ready, and starts its agent.
async fn launch(app: &App, run: &Run, text: &str) -> Res<()> {
    let ready = launch::prepare(app, run, text).await?;
    app.runs.set_writes_documents(&run.id, ready.writes_documents);
    let dir = app.run_dir(&run.id);
    dir.prepare(&app.config.version, &ready.spec)?;
    if app.read(|t| run::get(t, &run.id))?.is_none_or(|r| r.stop != Stop::None) || !app.runs.comes_up(&run.id) {
        return Err(unavailable("agents", "it was stopped while it was being prepared"));
    }
    shim::spawn(app, &dir, &ready.spec).await.map_err(|why| unavailable("agents", why))?;
    app.tx(|t| {
        crate::telemetry::of_task(t, &run.task_id, ready.told);
        run::set_phase(t, &run.id, Phase::Running)
    })?;
    if let Some(started) = ready.started {
        started.remember(app, &run.task_id)?;
    }
    rewound(app, &run.task_id, ready.rewind.as_ref()).await;
    input::write_steers(app, &run.task_id).await?;
    Ok(())
}
/// The conversation went back to where it was asked to.
async fn rewound(app: &App, task: &str, used: Option<&Rewind>) {
    let clear = |t: &Task| {
        t.rewind.as_ref()?;
        let mut edit = Edit::of(t);
        put!(edit.rewind = None);
        Some(edit)
    };
    let done = tasks::change(app, task, Actor::Board, clear).await;
    let said = used.map(|r| format!("The conversation goes on from before turn {}", r.turn));
    let noted = said.map_or(Ok(0), |said| app.tx(|t| threads::notice(t, task, "info", &said)));
    for e in [done.err(), noted.err()].into_iter().flatten() {
        crate::warn!("runs", "task={task} clearing the conversation's rollback: {e}");
    }
}
/// Starts a run's agent on its own, and follows it; a launch that fails or is given up on ends the run.
fn launch_later(app: &App, run: Run, text: String) {
    let (work, own) = (app.clone(), run.clone());
    let (go, noted) = tokio::sync::oneshot::channel::<()>();
    let made = tokio::spawn(async move {
        let _ = noted.await;
        launch(&work, &own, &text).await
    });
    app.runs.launching(&run.id, made.abort_handle());
    let _ = go.send(());
    let app = app.clone();
    tokio::spawn(async move {
        let done = made.await;
        let now = app.read(|t| run::get(t, &run.id)).ok().flatten();
        let stopped = now.as_ref().is_none_or(|r| r.stop != Stop::None && r.phase != Phase::Running);
        match done {
            Ok(Ok(())) => follow_later(&app, now.unwrap_or(run)),
            Ok(Err(e)) if !stopped => {
                crate::error!("runs", "task={} run={} launching the agent failed: {e}", run.task_id, run.id);
                give_up(&app, &run, e.text().lines().next().unwrap_or_default());
            }
            Err(e) if e.is_panic() => {
                crate::error!("runs", "task={} run={} launching the agent failed: {e}", run.task_id, run.id);
                give_up(&app, &run, "the board failed to prepare it");
            }
            _ => give_up(&app, &run, "it was stopped while it was being prepared"),
        }
    });
}
fn follow_later(app: &App, run: Run) {
    tokio::spawn(shim::follow(app.clone(), run));
}

/// What a run that starts says in the thread.
enum Says<'a> {
    Message(Option<&'a Outgoing>),
    /// Why the board starts it by itself.
    Why(&'a str),
}
fn say(t: &Tx<'_>, task: &Task, kind: Kind, c: &Combined, says: &Says<'_>) -> Res<Option<i64>> {
    let message = match says {
        Says::Why(why) => return threads::notice(t, &task.id, "info", why).map(Some),
        Says::Message(message) => *message,
    };
    if !c.text.trim().is_empty() {
        let meta = Meta {
            auto: message.is_some_and(|m| m.auto),
            review_round: message.and_then(|m| m.review_round),
            from_agent: c.from_agent,
            user_text: c.user_text.clone().filter(|u| !c.from_agent && *u != c.text),
            routine: c.routine,
            ..Meta::default()
        };
        return threads::user_message(t, &task.id, &c.text, meta, false).map(Some);
    }
    if task.session_id.is_none() && task.kind == TaskKind::Task && kind != Kind::Compact {
        let project = task.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p))?;
        let said = prompts::instructions(kind::of(task), project.as_ref(), None);
        let meta = Meta { auto: true, start: true, routine: c.routine, ..Meta::default() };
        return threads::user_message(t, &task.id, &said, meta, false).map(Some);
    }
    Ok(None)
}

fn start(app: &App, id: &str, message: Option<&Outgoing>, kind: Kind, take: Take, says: &Says<'_>) -> Res<Task> {
    let (run_id, at) = (uuid(), time::now());
    let (run, text, after) = app.tx(|t| {
        let before = repo::need(t, id)?;
        if run::has_active(t, id)? {
            return Err(refused(&Refusal::AlreadyRunning));
        }
        let mut taken = if take == Take::No { vec![] } else { repo::take_queued(t, id)? };
        for left in taken.split_off(queue::taken_at_start(&taken, take)) {
            repo::enqueue(t, id, &left, &at)?;
        }
        if take == Take::Only && is_blank(&taken) {
            return Err(nothing_queued());
        }
        taken.extend(message.map(Outgoing::row));
        let combined = combine(&taken);
        let run = run::insert(t, &run_id, id, kind, combined.hops, &at)?;
        run::charge_automation_runs(t, &run.id, &combined.automation_runs)?;
        if let Some(n) = say(t, &before, kind, &combined, says)? {
            run::update(t, &run.id, &Cols::new().set("write_no", n))?;
        }
        let compact = kind == Kind::Compact;
        let mut edit = Edit::of(&before);
        put!(edit.running = true);
        put!(edit.steerable = !compact);
        if !before.running {
            put!(edit.run_started_at = Some(at.clone()));
        }
        if compact {
            if let Some(settled) = &before.settled_at {
                put!(edit.settled_at = Some(settled.clone()));
            }
        } else {
            put!(edit.attention_reason = None);
            put!(edit.waiting = false);
            put!(edit.limit_reset_at = None);
            if before.kind == TaskKind::Task {
                put!(edit.status = if before.merging { Status::ReadyForMerge } else { Status::InProgress });
            }
        }
        let after = write(t, &before, edit, &at)?;
        tasks::moved(t, &before, &after, &actor(message));
        if kind == Kind::Prompt && after.kind == TaskKind::Task {
            t.change(Change::PromptStarted { task: id.to_owned(), run: run.id.clone() });
        }
        Ok((run, combined.text, after))
    })?;
    launch_later(app, run, text);
    Ok(after)
}

fn plan_label(t: &Tx<'_>, task: &Task, at: &str) -> Res<Task> {
    if task.labels.contains(&DocumentLabel::Plan) {
        return Ok(task.clone());
    }
    let mut labels = task.labels.clone();
    labels.push(DocumentLabel::Plan);
    let mut edit = Edit::of(task);
    put!(edit.labels = tasks::checks::labels(&labels));
    write(t, task, edit, at)
}

/// The title of the task that merges now, which this one waits for.
fn active_merge(t: &Tx<'_>, task: &Task) -> Res<Option<String>> {
    let Some(project) = task.project_id.as_deref().filter(|_| task.merging && task.merge_approval != Some(AssistantTaskMergeApproval::Pending)) else {
        return Ok(None);
    };
    let rows = repo::project_tasks(t, project)?;
    let other = lanes::active_merge(&rows, lanes::merge_lane(&rows, task), &repo::finished_last(t, project)?);
    Ok(other.filter(|o| o.id != task.id).map(|o| o.title.clone()))
}

/// Takes a task that waits to land out of the queue, for its agent to work on it again.
fn out_of_stack_wait(app: &App, task: Task, live: bool) -> Res<Task> {
    let waits =
        task.merging && task.status == Status::ReadyForMerge && !task.running && !live && task.merge_approval != Some(AssistantTaskMergeApproval::Pending);
    let Some(project) = task.project_id.clone().filter(|_| waits) else { return Ok(task) };
    let at = time::now();
    app.tx(|t| {
        let stacked = lanes::stack_waits(&repo::project_tasks(t, &project)?, &task);
        if !stacked {
            let set = repo::in_set(t, sets::lead_of(&task))?;
            if sets::waits_for(&set.iter().collect::<Vec<_>>(), &task).is_empty() {
                return Ok(task.clone());
            }
        }
        let for_what = if stacked { "the task it lands after" } else { "the rest of its set" };
        threads::notice(t, &task.id, "info", &format!("Out of Ready for merge while its agent works: it goes back to waiting for {for_what} when it's done"))?;
        let mut edit = Edit::of(&task);
        put!(edit.status = Status::InProgress);
        put!(edit.merging = false);
        put!(edit.remerge = true);
        let after = write(t, &task, edit, &at)?;
        tasks::moved(t, &task, &after, &Actor::Board);
        Ok(after)
    })
}

/// A task that waits isn't running, however it was left.
fn idle(t: &Tx<'_>, task: &Task, edit: &mut Edit) -> Res<()> {
    if task.running && !run::has_active(t, &task.id)? {
        edit.task.running = false;
        edit.mark("running");
    }
    Ok(())
}
fn wait_for_limit(app: &App, task: &Task, config: &str, until: &str, message: Option<&Outgoing>) -> Res<Task> {
    let at = time::now();
    app.tx(|t| {
        if let Some(message) = message {
            repo::enqueue(t, &task.id, &message.row(), &at)?;
        }
        if !(task.waiting && task.limit_reset_at.as_deref() == Some(until)) {
            threads::notice_with(t, &task.id, "info", &format!("Waiting for {config}'s usage limit to reset"), &format!("It resets at {until}"))?;
        }
        let mut edit = Edit::of(task);
        put!(edit.waiting = true);
        put!(edit.limit_reset_at = Some(until.to_owned()));
        put!(edit.status = Status::InProgress);
        put!(edit.attention_reason = None);
        idle(t, task, &mut edit)?;
        let after = write(t, task, edit, &at)?;
        tasks::moved(t, task, &after, &actor(message));
        Ok(after)
    })
}
/// Holds a run back while its login is out of usage, or starts it with another; the task as it waits then.
fn usage_gate(app: &App, task: &Task, message: Option<&Outgoing>) -> Res<Option<Task>> {
    let (own, profile) = app.read(|t| Ok((launch::config_of(t, task)?, profiles::get(t, &task.profile_id)?)))?;
    if let Some(until) = task.limit_reset_at.as_ref().filter(|at| task.waiting && !limits::is_reset_due(at, time::now_ms())) {
        let name = own.as_ref().map_or("its config", |c| c.name.as_str());
        return wait_for_limit(app, task, name, until, message).map(Some);
    }
    let (Some(own), Some(profile)) = (own, profile) else { return Ok(None) };
    if !profile.limit_wait && !profile.limit_switch {
        return Ok(None);
    }
    let Some(until) = usage::out_until(app, &own.id) else { return Ok(None) };
    if profile.limit_switch && task.session_id.is_none() {
        let others = app.read(|t| {
            let ids = repo::configs(t, &task.profile_id, task.project_id.as_deref())?;
            ids.iter().filter(|id| **id != own.id).map(|id| configs::get(t, id)).collect::<Res<Vec<_>>>()
        })?;
        let other = others.into_iter().flatten().find(|c| c.agent == own.agent && usage::out_until(app, &c.id).is_none());
        if let Some(other) = other {
            app.tx(|t| {
                let mut edit = Edit::of(task);
                put!(edit.claude_config_id = Some(other.id.clone()));
                write(t, task, edit, &time::now())?;
                let said = format!("Starting on {} instead: {} is out of usage", other.name, own.name);
                threads::notice_with(t, &task.id, "info", &said, &format!("{} resets at {until}", own.name))
            })?;
            return Ok(None);
        }
    }
    if profile.limit_wait { wait_for_limit(app, task, &own.name, &until, message).map(Some) } else { Ok(None) }
}

fn wait_for_dependencies(app: &App, task: &Task, message: Option<&Outgoing>, plan: bool, unmet: &[String]) -> Res<Task> {
    let at = time::now();
    app.tx(|t| {
        match message {
            Some(message) => repo::enqueue(t, &task.id, &message.row(), &at)?,
            None if is_blank(&repo::queued(t, &task.id)?) => return Err(nothing_queued()),
            None => {}
        }
        let before = if plan { plan_label(t, task, &at)? } else { task.clone() };
        if !task.waiting {
            let are = if unmet.len() == 1 { "is" } else { "are" };
            threads::notice(t, &task.id, "info", &format!("Queued until {} {are} merged", unmet.join(", ")))?;
        }
        let mut edit = Edit::of(&before);
        put!(edit.waiting = true);
        put!(edit.status = Status::InProgress);
        put!(edit.attention_reason = None);
        idle(t, task, &mut edit)?;
        let after = write(t, &before, edit, &at)?;
        tasks::moved(t, task, &after, &actor(message));
        Ok(after)
    })
}

/// Sends a message, or what is queued, to a task that the caller holds.
async fn send_held(app: &App, id: &str, message: Option<&Outgoing>) -> Res<Task> {
    let (task, live) = app.read(|t| Ok((repo::need(t, id)?, run::live(t, id)?)))?;
    let task = out_of_stack_wait(app, task, live.is_some())?;
    let text = message.map_or("", |m| m.text.trim());
    let plan = task.kind == TaskKind::Task && message.is_some_and(|m| !m.review) && prompts::plan_rest(text).is_some();
    let decision = app.read(|t| {
        let project = task.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p))?;
        let held_by = if task.lead_id.is_some() && live.is_none() { repo::held_by(t, id)?.map(|l| l.key) } else { None };
        Ok(queue::decide(Facts {
            task: &task,
            message,
            plan,
            project: project.map(|p| (p.name, p.archived_at.is_some())),
            active_merge: active_merge(t, &task)?,
            live: live.as_ref().map(|r| LiveRun {
                kind: r.kind,
                phase: r.phase,
                accepts_input: app.run_dir(&r.id).accepts_input(),
                between_turns: r.between_turns,
                writes_documents: app.runs.writes_documents(&r.id),
            }),
            agents: !app.config.no_agents,
            unmet: repo::many(t, &task.depends_on)?.into_iter().filter(|t| !is_merged(t)).map(|t| t.key).collect(),
            held_by,
        }))
    })?;
    let at = time::now();
    let unsettle = |t: &Tx<'_>| {
        if task.settled_at.is_none() {
            return Ok(());
        }
        let mut edit = Edit::of(&task);
        put!(edit.settled_at = None);
        repo::write(t, id, &edit, &at)
    };
    let label = |t: &Tx<'_>| if plan { plan_label(t, &task, &at).map(drop) } else { Ok(()) };
    match decision {
        queue::Send::Refuse(why) => Err(refused(&why)),
        queue::Send::Nothing => Ok(task),
        queue::Send::Steer => {
            let (Some(message), Some(live)) = (message, live) else { return Ok(task) };
            let steer = Steered {
                id: uuid(),
                run_id: live.id,
                text: text.to_owned(),
                source: message.source.to_owned(),
                automation_run_id: message.automation_run_id.clone(),
                hops: message.hops,
                written: false,
            };
            app.tx(|t| {
                repo::add_steer(t, id, &steer, &at)?;
                label(t)?;
                unsettle(t)
            })?;
            input::write_steers(app, id).await?;
            app.tx(|t| publish(t, id))
        }
        held @ (queue::Send::Queue | queue::Send::HoldForLead(_)) => {
            let Some(message) = message else { return Ok(task) };
            app.tx(|t| {
                let is_first = repo::queued(t, id)?.is_empty();
                repo::enqueue(t, id, &message.row(), &at)?;
                label(t)?;
                match &held {
                    queue::Send::HoldForLead(lead) if is_first => {
                        let said = format!("Queued until {lead}'s run ends: its lead is working in this task's worktree");
                        threads::notice(t, id, "info", &said)?;
                    }
                    queue::Send::HoldForLead(_) => {}
                    _ => unsettle(t)?,
                }
                publish(t, id)
            })
        }
        queue::Send::WaitForDependencies(unmet) => wait_for_dependencies(app, &task, message, plan, &unmet),
        queue::Send::Start(kind, take) => {
            if kind == Kind::Prompt
                && task.kind == TaskKind::Task
                && !task.merging
                && let Some(held) = usage_gate(app, &task, message)?
            {
                return Ok(held);
            }
            if plan {
                app.tx(label)?;
                let _ = std::fs::create_dir_all(app.dir.documents(id));
            }
            start(app, id, message, kind, take, &Says::Message(message))
        }
    }
}

fn renew(app: &App, id: &str) -> Res<Task> {
    let at = time::now();
    app.tx(|t| {
        let task = repo::need(t, id)?;
        if run::live(t, id)?.is_some() {
            return Err(conflict(ConflictReason::AgentRunning, "The agent is running: stop it before starting a new conversation"));
        }
        let picked = launch::thread_start(t, &task)?;
        if task.session_id.is_none() && picked.is_none() {
            return Ok(task);
        }
        let mut edit = picked.unwrap_or_else(|| Edit::of(&task));
        put!(edit.session_id = None);
        put!(edit.rewind = None);
        put!(edit.context = None);
        let after = write(t, &task, edit, &at)?;
        threads::notice(t, id, "info", "The next message starts a new conversation with the agent")?;
        context::clear(t, id)?;
        tasks::moved(t, &task, &after, &Actor::User);
        Ok(after)
    })
}

/// Picks the output style a task's agent answers in, or says which there are.
async fn output_style(app: &App, id: &str, name: &str) -> Res<Task> {
    let (task, config) = app.read(|t| {
        let task = repo::need(t, id)?;
        let config = launch::config_of(t, &task)?;
        Ok((task, config))
    })?;
    let note = |level: &str, said: &str, detail: &str| app.tx(|t| threads::notice_with(t, id, level, said, detail));
    if let Some(config) = config.filter(|c| c.agent != Agent::Claude) {
        let why = format!("{} isn't a Claude Code config, so /output-style does nothing here", config.name);
        note("warning", "Output styles are Claude Code's", &why)?;
        return Ok(task);
    }
    let listing = tools::of_task(app, id).await?;
    let styles = listing.output_styles.unwrap_or_default();
    let names = styles.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ");
    let reported = listing.output_style;
    if name.is_empty() {
        let (project, profile) = app.read(|t| {
            let project = task.project_id.as_ref().map_or(Ok(None), |p| projects::repo::get(t, p))?;
            Ok((project, profiles::get(t, &task.profile_id)?))
        })?;
        let given = |project: Option<&Project>, profile: Option<&Profile>| tools::style_of(&task, project, profile);
        let from = match (given(None, None), given(project.as_ref(), None)) {
            (Some(_), _) => "",
            (None, Some(_)) => " (the project's)",
            (None, None) => " (the profile's)",
        };
        let said = match (given(project.as_ref(), profile.as_ref()), reported) {
            (Some(own), _) => format!("Output style: {own}{from}"),
            (None, Some(now)) => format!("Output style: {now}"),
            (None, None) => "Output style: as Claude Code's settings say".to_owned(),
        };
        note("info", &said, &format!("The styles: {names}. /output-style <name> picks one for this task."))?;
        return Ok(task);
    }
    let Some(picked) = tools::style_named(&styles, name).or_else(|| reported.is_none().then(|| name.to_owned())) else {
        note("warning", &format!("No output style is called {name}"), &format!("The styles: {names}"))?;
        return Ok(task);
    };
    let at = time::now();
    let (after, live) = app.tx(|t| {
        let mut edit = Edit::of(&task);
        put!(edit.output_style = Some(picked.clone()));
        let after = write(t, &task, edit, &at)?;
        threads::notice_with(t, id, "info", &format!("Output style: {picked}"), "The agent's replies are in this style from its next turn")?;
        tasks::moved(t, &task, &after, &Actor::User);
        Ok((after, run::live(t, id)?))
    })?;
    if let Some(run) = live.filter(|r| r.kind != Kind::Compact) {
        let request = serde_json::json!({"subtype": "apply_flag_settings", "settings": {"outputStyle": picked}});
        let line = serde_json::json!({"type": "control_request", "request_id": format!("output-style-{}", uuid()), "request": request});
        app.run_dir(&run.id).append_input(&line.to_string());
    }
    Ok(after)
}

/// Sends a message to a thread's agent, or does what a command in it says.
pub async fn send(app: &App, id: &str, given: Outgoing) -> Res<Task> {
    let mut message = given;
    if message.source == "user" {
        if let Some((name, rest)) = queue::output_style_command(&message.text) {
            let styled = {
                let _held = app.lock(Lock::Task, id).await;
                output_style(app, id, name).await?
            };
            if rest.is_empty() {
                return Ok(styled);
            }
            message.text = rest.to_owned();
        }
        if let Some(rest) = queue::new_command(&message.text) {
            let _held = app.lock(Lock::Task, id).await;
            let renewed = renew(app, id)?;
            if rest.is_empty() {
                return Ok(renewed);
            }
            message.text = rest.to_owned();
            return send_held(app, id, Some(&message)).await;
        }
    }
    let sent = {
        let _held = app.lock(Lock::Task, id).await;
        send_held(app, id, Some(&message)).await?
    };
    if message.source == "user" && !message.auto && !queue::is_compact(&message.text) && titles::worth_asking(&message.text) {
        titles::refresh_later(app, id);
    }
    Ok(sent)
}
/// Sends what is queued.
pub async fn send_queued(app: &App, id: &str) -> Res<Task> {
    let _held = app.lock(Lock::Task, id).await;
    send_held(app, id, None).await
}

fn stop_held(app: &App, id: &str, kill: bool) -> Res<bool> {
    let Some(run) = app.read(|t| run::live(t, id))? else { return Ok(false) };
    if let Some(launch) = app.runs.take_launch(&run.id, kill) {
        let cols = Cols::new().set("stop", Stop::Requested).set("stop_id", format!("stop-{}", uuid()));
        app.tx(|t| run::update(t, &run.id, &cols))?;
        launch.abort();
    } else {
        input::stop(app, &run, kill)?;
    }
    Ok(true)
}
/// Asks a thread's agent to stop; whether there was one.
pub async fn stop(app: &App, id: &str) -> Res<bool> {
    let _held = app.lock(Lock::Task, id).await;
    stop_held(app, id, false)
}
/// Ends a thread's agent, with all that was sent to it: the thread goes away.
pub async fn abort(app: &App, id: &str) -> Res<()> {
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| {
        repo::take_queued(t, id)?;
        repo::take_steers(t, id, None).map(drop)
    })?;
    stop_held(app, id, true).map(drop)
}
/// Takes back what is queued; the task as it was with it.
pub async fn drop_queued(app: &App, id: &str) -> Res<Task> {
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| {
        let before = repo::need(t, id)?;
        if !repo::take_queued(t, id)?.is_empty() {
            publish(t, id)?;
        }
        Ok(before)
    })
}

/// Starts a new task's agent if it was asked for, once the task has a title.
pub async fn created(app: &App, task: Task, input: &NewTask) -> Res<Task> {
    let starting = match &input.start {
        Some(serde_json::Value::Bool(true)) => Some(String::new()),
        Some(serde_json::Value::String(text)) => Some(text.clone()),
        _ => None,
    };
    let blank = |s: Option<&String>| s.is_none_or(|s| s.trim().is_empty());
    if blank(input.title.as_ref()) && !blank(input.description.as_ref()) {
        let (app, id) = (app.clone(), task.id.clone());
        tokio::spawn(async move {
            titles::generate(&app, &id).await;
            let Some(text) = starting else { return };
            if app.read(|t| run::has_active(t, &id)).unwrap_or(true) {
                return;
            }
            if let Err(e) = send(&app, &id, Outgoing::user(text)).await {
                let _ = app.tx(|t| threads::notice_with(t, &id, "error", "Failed to start agent", &e.text()));
            }
        });
        return Ok(task);
    }
    match starting {
        Some(text) => send(app, &task.id, Outgoing::user(text)).await,
        None => Ok(task),
    }
}

/// Stops a shell of an agent's, or all; which they were.
pub fn stop_background(app: &App, id: &str, shell: Option<&str>) -> Res<Vec<String>> {
    match app.read(|t| run::live(t, id))? {
        Some(run) => input::stop_background(app, &run, shell),
        None => Err(conflict(ConflictReason::ChangedMeanwhile, "the task's agent isn't running")),
    }
}

/// Has a task that ran into its usage limit wait for the reset.
pub async fn wait_for_reset(app: &App, id: &str) -> Res<Task> {
    let _held = app.lock(Lock::Task, id).await;
    let (task, active, config) = app.read(|t| {
        let task = repo::need(t, id)?;
        let config = launch::config_of(t, &task)?;
        Ok((task, run::has_active(t, id)?, config))
    })?;
    let refuse = |why: &str| Err(conflict(ConflictReason::ChangedMeanwhile, why));
    if task.kind != TaskKind::Task {
        return Err(invalid("id", "only tasks can wait for a usage limit to reset"));
    }
    if task.merging {
        return refuse(
            "a merge can't wait for a usage limit to reset, as it would give up its place in the merge queue; message its agent once the limit has reset",
        );
    }
    let Some(until) = task.limit_reset_at.as_ref().filter(|at| !limits::is_reset_due(at, time::now_ms())) else {
        return refuse("its agent isn't out of usage (or the limit has reset already)");
    };
    if active {
        return refuse("its agent is running");
    }
    wait_for_limit(app, &task, config.as_ref().map_or("its config", |c| &c.name), until, None)
}

/// Has the next message start a new conversation.
pub async fn new_session(app: &App, id: &str) -> Res<Task> {
    let _held = app.lock(Lock::Task, id).await;
    renew(app, id)
}
/// Has an agent sum its conversation up, by the board itself.
pub async fn compact(app: &App, id: &str, why: &str) -> Res<Task> {
    let _held = app.lock(Lock::Task, id).await;
    if app.config.no_agents {
        return Err(refused(&Refusal::NoAgents));
    }
    if app.read(|t| repo::need(t, id))?.session_id.is_none() {
        return Err(refused(&Refusal::NoConversation));
    }
    start(app, id, Some(&Outgoing::board("/compact")), Kind::Compact, Take::No, &Says::Why(why))
}

/// Takes up a run that a server before this one started.
async fn adopt(app: &App, run: Run) -> Res<()> {
    let dir = app.run_dir(&run.id);
    if !dir.started() {
        give_up(app, &run, "Interrupted by a server restart before the agent started");
        return Ok(());
    }
    if support(dir.header().as_ref()) == Support::Newer {
        give_up(app, &run, "This run was started by a newer huntaway; update this host to follow it");
        return Ok(());
    }
    if run.phase == Phase::Preparing {
        app.tx(|t| run::set_phase(t, &run.id, Phase::Running))?;
    }
    crate::info!("runs", "run={} resuming at offset {}", run.id, run.out_offset);
    let Some(now) = app.read(|t| run::get(t, &run.id))? else { return Ok(()) };
    if let Err(e) = crate::permissions::requests::resume(app, &now) {
        crate::error!("runs", "run={} taking up its requests again: {e}", run.id);
    }
    follow_later(app, now.clone());
    let steerable = run.kind != Kind::Compact && dir.accepts_input();
    app.tx(|t| {
        let Some(task) = repo::get(t, &run.task_id)?.filter(|t| t.steerable != steerable) else { return Ok(()) };
        let mut edit = Edit::of(&task);
        put!(edit.steerable = steerable);
        write(t, &task, edit, &time::now()).map(drop)
    })?;
    input::rearm(app, &now).await
}
/// A task that says it runs, without a run: what was queued for it starts, or it needs attention.
async fn idle_running(app: &App, id: &str) -> Res<()> {
    if !is_blank(&app.read(|t| repo::queued(t, id))?) && send_queued(app, id).await.is_ok_and(|t| t.running || t.waiting) {
        return Ok(());
    }
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| {
        let before = repo::need(t, id)?;
        if !before.running || run::has_active(t, id)? {
            return Ok(());
        }
        threads::notice(t, id, "warning", "Run interrupted by server restart")?;
        let mut edit = Edit::of(&before);
        put!(edit.running = false);
        if before.kind == TaskKind::Task {
            put!(edit.status = Status::NeedsAttention);
            put!(edit.attention_reason = Some("Interrupted by server restart".to_owned()));
        }
        let after = write(t, &before, edit, &time::now())?;
        tasks::moved(t, &before, &after, &Actor::Board);
        Ok(())
    })
}
/// Takes up the runs of the server before this one.
pub async fn reattach(app: &App) -> Res<()> {
    for id in app.run_dirs() {
        shim::resume_marked(&app.run_dir(&id));
    }
    for run in app.read(|t| run::active(t))? {
        let id = run.id.clone();
        if let Err(e) = adopt(app, run).await {
            crate::error!("runs", "run={id} re-attaching: {e}");
        }
    }
    for id in app.read(|t| run::idle_running(t))? {
        if let Err(e) = idle_running(app, &id).await {
            crate::error!("runs", "task={id} ending a run the restart interrupted: {e}");
        }
    }
    Ok(())
}

/// Starts a task that waited, now that nothing holds it back.
async fn start_waiting(app: &App, id: &str) -> Res<()> {
    let before = {
        let _held = app.lock(Lock::Task, id).await;
        app.tx(|t| {
            let Some(task) = repo::get(t, id)?.filter(|t| t.waiting) else { return Ok(None) };
            if run::has_active(t, id)? {
                return Ok(None);
            }
            let mut edit = Edit::of(&task);
            put!(edit.waiting = false);
            put!(edit.limit_reset_at = None);
            write(t, &task, edit, &time::now())?;
            let why = if task.limit_reset_at.is_some() {
                "Its usage limit has reset, so its agent is carrying on"
            } else if task.depends_on.is_empty() {
                "Its agent is starting"
            } else {
                "Nothing it depends on is left to merge, so its agent is starting"
            };
            threads::notice(t, id, "info", why)?;
            Ok(Some(task))
        })?
    };
    let Some(before) = before else { return Ok(()) };
    let sent = if !is_blank(&app.read(|t| repo::queued(t, id))?) {
        send_queued(app, id).await
    } else {
        let text = if before.session_id.is_none() {
            ""
        } else if before.limit_reset_at.is_some() {
            "The usage limit you ran into has reset, so carry on where you left off."
        } else {
            "The tasks this one was waiting for are merged (or no longer needed), so carry on with it."
        };
        send(app, id, Outgoing::board(text)).await
    };
    let Err(e) = sent else { return Ok(()) };
    let archived = matches!(&e, Error::Conflict { reason: ConflictReason::Archived, .. });
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| {
        let task = repo::need(t, id)?;
        let mut edit = Edit::of(&task);
        if archived {
            threads::notice(t, id, "info", "Its project was archived, so it waits until the project is unarchived")?;
            put!(edit.waiting = true);
            put!(edit.limit_reset_at = before.limit_reset_at.clone());
        } else {
            let why = format!("Couldn't start the agent: {}", e.text().lines().next().unwrap_or_default());
            threads::notice(t, id, "error", &why)?;
            put!(edit.status = Status::NeedsAttention);
            put!(edit.attention_reason = Some(why));
        }
        let after = write(t, &task, edit, &time::now())?;
        tasks::moved(t, &task, &after, &Actor::Board);
        Ok(())
    })
}
fn ready(t: &Tx<'_>, project: Option<&str>) -> Res<Vec<String>> {
    let mut q = t.prepare_cached(
        "SELECT id FROM tasks WHERE waiting = 1 AND kind = 'task' AND (?1 IS NULL OR project_id = ?1)
             AND (project_id IS NULL OR project_id NOT IN (SELECT id FROM projects WHERE archived_at IS NOT NULL)) ORDER BY position, created_at",
    )?;
    let ids = q.query_map([project], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
    let now = time::now_ms();
    let mut out = vec![];
    for task in repo::many(t, &ids)? {
        let due = task.limit_reset_at.as_ref().is_none_or(|at| limits::is_reset_due(at, now));
        if due && repo::many(t, &task.depends_on)?.iter().all(is_merged) {
            out.push(task.id);
        }
    }
    out.sort_by_key(|id| ids.iter().position(|x| x == id));
    Ok(out)
}
/// Starts the tasks that waited for what they depend on, or for their limit to reset.
pub async fn start_unblocked(app: &App, project: Option<&str>) -> Res<()> {
    if app.config.no_agents {
        return Ok(());
    }
    for id in app.read(|t| ready(t, project))? {
        if let Err(e) = start_waiting(app, &id).await {
            crate::error!("runs", "task={id} starting a waiting task failed: {e}");
        }
    }
    Ok(())
}
pub async fn starting_unblocked(app: App) -> Res<()> {
    loop {
        if let Err(e) = start_unblocked(&app, None).await {
            crate::error!("runs", "starting the tasks whose usage limit reset failed: {e}");
        }
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
    }
}
