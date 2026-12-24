//! What an automation does each time it runs, and what may keep it from it.

use std::time::Duration;

use super::delivery::{Delivery, Place, Vars, cut, names_history, render, untrusted_note};
use super::schedule::{MINUTE, active_contains, active_text, format_local};
use super::store::{self, Ran, Stored};
use super::{Taken, changed, routines, target_task, why, zone};
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res, defect};
use crate::platform::changes::Actor;
use crate::platform::proc::proc;
use crate::platform::text::{clip, some};
use crate::platform::time;
use crate::runs::{self, queue::Outgoing};
use crate::threads::readers;
use crate::{assistant, projects, tasks, warn};

const MAX_PRECHECK_CHARS: usize = 20_000;

/// Why a run went no further.
pub enum Stopped {
    Skipped(String),
    /// With the task it had made or messaged.
    Failed(String, Option<String>),
    /// The board's own fault, which its log tells of.
    Broken(Error),
}
impl From<Error> for Stopped {
    fn from(e: Error) -> Self {
        if matches!(e, Error::Defect(_)) { Self::Broken(e) } else { failed(why(&e)) }
    }
}
pub fn failed(why: impl Into<String>) -> Stopped {
    Stopped::Failed(why.into(), None)
}
fn with_task(e: Error, task: &str, what: &str) -> Stopped {
    match e {
        Error::Defect(_) => Stopped::Broken(e),
        e => Stopped::Failed(format!("{what}{}", why(&e)), Some(task.to_owned())),
    }
}

/// How it came to run, for whoever reads what it wrote.
fn how(source: RunSource, event: Option<&str>) -> String {
    match (source, event) {
        (RunSource::Schedule, _) => "on its schedule".into(),
        (RunSource::Webhook, Some(e)) => format!("from a webhook delivery ({e})"),
        (RunSource::Webhook, None) => "from a webhook delivery".into(),
        (RunSource::Manual, Some(e)) => format!("from a test delivery ({e}) on the board"),
        (RunSource::Manual, None) => "by hand, from the board".into(),
    }
}

async fn precheck(app: &App, a: &Stored, command: &str, now: i64) -> Result<String, Stopped> {
    let cant = |why: String| failed(format!("couldn't run its precheck: {why}"));
    let mut env = app.config.agent_env();
    let dir = if let Some(project) = &a.project_id {
        let p = app.read(|t| projects::repo::get(t, project))?.ok_or_else(|| cant("the project is gone".into()))?;
        app.config.expand(&p.repo_path)
    } else {
        let (assistant, wrote) = app.read(|t| {
            let assistant = assistant::of_profile(t, &a.profile_id)?;
            let wrote = assistant.as_ref().map_or(Ok(None), |x| readers::user_last_wrote(t, &x.id))?;
            Ok((assistant, wrote))
        })?;
        let assistant = assistant.ok_or_else(|| cant(assistant::NONE_HERE.into()))?;
        let since = wrote.and_then(|at| time::parse(&at)).map(|at| ((now - at) / MINUTE).max(0).to_string());
        env.push(("HUNTAWAY_MINUTES_SINCE_USER_MESSAGE".into(), since));
        assistant::workspace(&assistant).map_err(cant)?
    };
    let ran = proc("bash").args(["-c", command]).cwd(dir).envs(env).limit(Duration::from_secs(120)).run().await;
    let out = ran.map_err(|e| failed(format!("its precheck failed: {e}")))?;
    let (stdout, stderr) = (out.stdout.trim(), out.stderr.trim());
    let first = |a: &str, b: &str| some(a).or_else(|| some(b)).map(|s| format!(": {}", clip(&s, 2000))).unwrap_or_default();
    match out.code {
        0 => Ok(cut(stdout, MAX_PRECHECK_CHARS)),
        1 => Err(Stopped::Skipped(format!("Skipped: its precheck found nothing to do (exit 1){}", first(stdout, stderr)))),
        code => Err(failed(format!("its precheck failed (exit status: {code}){}", first(stderr, stdout)))),
    }
}

/// What keeps a run from starting; what its precheck printed when nothing does.
async fn guards(app: &App, a: &Stored, source: RunSource, now: i64) -> Result<Option<String>, Stopped> {
    let zone = zone(app);
    if a.project_id.is_none()
        && let Some(elsewhere) = app.read(|t| routines::elsewhere(app, t, &a.profile_id))?
    {
        return Err(failed(elsewhere));
    }
    if source != RunSource::Manual {
        if let Some(hours) = a.active_hours.as_ref().filter(|h| !matches!(a.trigger, Trigger::At { .. }) && !active_contains(h, now, &zone)) {
            return Err(Stopped::Skipped(format!("Skipped: outside its active hours ({})", active_text(hours))));
        }
        let (spent, running) = app.read(|t| {
            let spent = a.budget_usd.map_or(Ok(0.0), |_| routines::spent_today(app, t, &a.id, now))?;
            Ok((spent, if a.is_fresh() { store::still_running(t, &a.id)? } else { None }))
        })?;
        if let Some(budget) = a.budget_usd.filter(|b| spent >= *b) {
            let what = format!("Skipped: over budget (its runs today cost ${spent:.2}, and its budget is ${budget:.2} a day)");
            return Err(Stopped::Skipped(what));
        }
        if let Some(number) = running {
            return Err(Stopped::Skipped(format!("Skipped: its last run (A-{number}) is still going")));
        }
    }
    match &a.precheck {
        Some(command) => precheck(app, a, command, now).await.map(Some),
        None => Ok(None),
    }
}

/// When its last run that went ahead was, and how many of its latest were quiet.
fn history(app: &App, a: &Stored, run: &str) -> Res<(Option<i64>, i64)> {
    let mut ahead = app.read(|t| store::runs(t, &a.id, store::KEEP_RECENT))?;
    ahead.retain(|r| r.id != run && r.status == AutomationRunStatus::Ok);
    let quiet = ahead.iter().filter_map(|r| r.outcome).take_while(|o| *o == RunOutcome::Quiet).count();
    Ok((ahead.first().and_then(|r| time::parse(&r.created_at)), i64::try_from(quiet).unwrap_or_default()))
}

async fn create_task(app: &App, a: &Stored, project: &Project, run: &Ran, vars: &Vars<'_>, how: &str) -> Result<String, Stopped> {
    let Action::CreateTask { title, description, task_type, labels, claude_config_id, model, effort, status, start } = &a.action else {
        return Err(Stopped::Broken(defect("not a task to create")));
    };
    let (title, title_outside) = render(title, vars, Place::Title);
    let (body, outside) = render(description, vars, Place::Text);
    let mut text = if title_outside || outside { untrusted_note(vars, title_outside) } else { String::new() };
    if !body.trim().is_empty() {
        text.push_str(body.trim_end());
        text.push_str("\n\n");
    }
    text.push_str(&format!("*Created by the automation \"{}\" {how}.*", a.name));
    let new = NewTask {
        project_id: Some(project.id.clone()),
        title: Some(some(&title).unwrap_or_else(|| format!("{} ({})", a.name, format_local(vars.zone, vars.now)))),
        description: Some(text),
        status: Status::read(status.as_str()),
        task_type: Some(task_type.clone()),
        labels: Some(labels.clone().unwrap_or_default()),
        claude_config_id: Some(claude_config_id.clone()),
        model: Some(model.clone()),
        effort: Some(effort.as_deref().and_then(Effort::read)),
        ..NewTask::default()
    };
    let task = tasks::create(app, &new, &Actor::Automation(a.id.clone())).await?;
    if *start {
        let begin = Outgoing { source: "automation", automation_run_id: Some(run.id.clone()), ..Outgoing::default() };
        runs::send(app, &task.id, begin).await.map_err(|e| with_task(e, &task.id, "created the task, but couldn't start its agent: "))?;
    }
    Ok(task.id)
}

async fn action(app: &App, a: &Stored, run: &Ran, vars: &Vars<'_>, how: &str) -> Result<String, Stopped> {
    let Some(project) = &a.project_id else {
        let Action::MessageAssistant { message, mode } = &a.action else { return Err(failed("a routine can only message the assistant")) };
        return routines::message(app, a, &run.id, vars, how, message, *mode).await;
    };
    let project = app.read(|t| projects::repo::get(t, project))?.ok_or_else(|| failed("the project is gone"))?;
    if project.archived_at.is_some() {
        return Err(failed("the project is archived"));
    }
    match &a.action {
        Action::MessageAssistant { .. } => Err(failed("message_assistant is for a profile's routines")),
        Action::CreateTask { .. } => create_task(app, a, &project, run, vars, how).await,
        Action::SendToTask { task_id, message } => {
            let task = app.read(|t| target_task(t, &project.id, task_id))?.id;
            let (body, outside) = render(message, vars, Place::Text);
            let note = if outside { untrusted_note(vars, false) } else { String::new() };
            let text = format!("From the automation \"{}\", {how}:\n\n{note}{}", a.name, body.trim());
            let said = Outgoing { text, source: "automation", automation_run_id: Some(run.id.clone()), ..Outgoing::default() };
            runs::send(app, &task, said).await.map_err(|e| with_task(e, &task, ""))?;
            Ok(task)
        }
    }
}

async fn attempt(app: &App, a: &Stored, run: &Ran, delivery: Option<&Delivery>, now: i64) -> Result<String, Stopped> {
    let waits = run.source != RunSource::Manual && a.is_fresh();
    let taken = waits.then(|| Taken::take(app, |s| &s.starting, &a.id));
    if matches!(taken, Some(None)) {
        return Err(Stopped::Skipped("Skipped: its last run is still starting".into()));
    }
    let precheck = guards(app, a, run.source, now).await?;
    let template = match &a.action {
        Action::CreateTask { title, description, .. } => format!("{title}\n{description}"),
        Action::SendToTask { message, .. } | Action::MessageAssistant { message, .. } => message.clone(),
    };
    let google = a.project_id.is_none() && template.contains("{{google}}");
    let (zone, event) = (zone(app), delivery.and_then(Delivery::label));
    let vars = Vars {
        automation: &a.name,
        source: run.source.as_str(),
        delivery,
        count: run.count,
        now,
        zone: &zone,
        precheck,
        google: if google { assistant::google_line(app, &a.profile_id).await } else { None },
        history: if names_history(&template) { Some(history(app, a, &run.id)?) } else { None },
    };
    action(app, a, run, &vars, &how(run.source, event.as_deref())).await
}

/// Runs it, and keeps what came of it.
pub async fn act(app: &App, a: &Stored, run: &Ran, delivery: Option<&Delivery>, now: i64) -> Res<Ran> {
    use AutomationRunStatus::{Failed, Ok as Done, Skipped};
    let (status, task, detail) = match attempt(app, a, run, delivery, now).await {
        Ok(task) => (Done, Some(task), None),
        Err(Stopped::Skipped(why)) => (Skipped, None, Some(why)),
        Err(Stopped::Failed(why, task)) => {
            warn!("automations", "automation {}: automation \"{}\" failed: {why}", a.id, a.name);
            (Failed, task, Some(why))
        }
        Err(Stopped::Broken(e)) => {
            crate::error!("automations", "automation {}: running it: {e}", a.id);
            (Failed, None, Some("it failed: see the server's log".into()))
        }
    };
    let at = time::now();
    app.tx(|t| {
        store::finish_run(t, &run.id, status, task.as_deref(), detail.as_deref(), &at)?;
        store::set_last_run(t, &a.id, &at)?;
        changed(t, a);
        Ok(store::run(t, &run.id)?.unwrap_or_else(|| run.clone()))
    })
}
