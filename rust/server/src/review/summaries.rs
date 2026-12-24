//! Summaries of a task's changes for the user, each written by a summarizer in a thread of its own.

use super::model::{self, stop_summaries, summary_end, variant_key};
use super::{Asked, Who, change, left_behind, new_thread, preflight, prepare, recovered_outcome, reset, run_after, say, skip, stop_threads, who, worked_since};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::platform::changes::ReviewOutcome;
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::text::{head, some};
use crate::platform::time;
use crate::prompts::summary::{SummaryFacts, summary as summary_prompt};
use crate::runs::{self, queue::Outgoing};
use crate::tasks::repo::{self, Edit, put};
use crate::threads::readers;
use crate::warn;

const ASKED: Asked = Asked {
    verb: "summarise",
    no_project: "only tasks in a project have their changes summarised",
    working: "the agent is still working",
    no_worktree: "the task has no worktree branch to summarise",
    already: "a summary is already being written",
    skips: |t, p| {
        let passed = t.review.as_ref().is_some_and(|r| r.state == ReviewState::Passed);
        !p.auto_summary || p.use_workflows || !passed || t.status != Status::InReview
    },
    is_running: |t| t.summaries.iter().any(|s| s.state == ChangeSummaryState::Running),
};

struct Plan {
    spec: Reviewer,
    who: Who,
    variant: String,
}
struct Writing {
    thread: String,
    prompt: Option<String>,
    skills: Vec<String>,
    codex: bool,
}

/// Writes a task's summaries: what `decide` makes of the ones there are.
async fn write(app: &App, id: &str, decide: impl FnOnce(&[ChangeSummary]) -> Vec<ChangeSummary>) -> Res<()> {
    let all = |_: &Tx<'_>, task: &Task| {
        let mut edit = Edit::of(task);
        put!(edit.summaries = decide(&task.summaries));
        Ok(Some((edit, ())))
    };
    change(app, id, all).await.map(drop)
}

/// Has a task's changes summarised. Nothing when they needn't be, unless the user asked for it (`manual`).
pub async fn start(app: &App, id: &str, manual: bool) -> Res<Option<Task>> {
    let _held = app.lock(Lock::Summary, id).await;
    let Some(ready) = preflight(app, id, manual, &ASKED).await? else { return Ok(None) };
    let (task, project, work) = (&ready.task, &ready.project, &ready.work);
    let (summaries, writing) = app.tx(|t| {
        let mut plans: Vec<Plan> = vec![];
        for spec in model::chosen(&project.summarizers, ready.profile.as_ref().map(|p| p.summarizers.as_slice())) {
            let (who, variant) = (who(t, &spec, ready.config.as_ref())?, variant_key(&spec));
            let same = |p: &Plan| (&p.who.config_id, &p.who.model, &p.who.effort, &p.variant) == (&who.config_id, &who.model, &who.effort, &variant);
            if !plans.iter().any(same) {
                plans.push(Plan { spec, who, variant });
            }
        }
        let existing = repo::review_threads(t, id)?;
        let (mut summaries, mut writing) = (vec![], vec![]);
        for Plan { spec, who, variant } in plans {
            let name = spec.name.as_deref().and_then(some);
            let title = name.as_ref().map_or_else(|| format!("Summary of {}", task.key), |n| format!("Summary of {} · {n}", task.key));
            let is = |x: &&Task| x.task_type == Some(TaskType::Summary) && who.has(x) && x.description == variant;
            let thread = match existing.iter().find(is) {
                Some(thread) => thread.clone(),
                None => new_thread(t, task, &who, Some(TaskType::Summary), &title, &variant)?,
            };
            let done = |s: &&ChangeSummary| s.thread_id == thread.id && s.state == ChangeSummaryState::Done && s.head.as_ref() == Some(&ready.head);
            if let Some(done) = task.summaries.iter().find(done).filter(|_| !manual) {
                summaries.push(done.clone());
                continue;
            }
            if thread.title != title {
                let mut edit = Edit::of(&thread);
                put!(edit.title = title);
                repo::commit(t, &thread.id, &edit, &time::now())?;
            }
            let skills = spec.skills.clone().unwrap_or_default();
            let after = prepare(t, &thread.id, &who.label, "summary", &skills)?;
            summaries.push(ChangeSummary {
                thread_id: thread.id.clone(),
                label: who.label,
                name: model::filled(spec.name.as_ref()),
                skills: Some(skills.clone()).filter(|s| !s.is_empty()),
                custom_prompt: spec.prompt.as_ref().map(|_| true),
                head: Some(ready.head.clone()),
                after_run: Some(after),
                updated_at: time::now(),
                ..ChangeSummary::default()
            });
            writing.push(Writing { thread: thread.id, prompt: spec.prompt, skills, codex: !who.claude });
        }
        Ok((summaries, writing))
    })?;
    if writing.is_empty() {
        let ids = |all: &[ChangeSummary]| all.iter().map(|s| s.thread_id.clone()).collect::<Vec<_>>();
        if ids(&summaries) != ids(&task.summaries) {
            write(app, id, |_| summaries).await?;
        }
        return Ok(None);
    }
    let commit = head(&ready.head, 10);
    let last_message = if work.elsewhere { app.read(|t| readers::last_assistant_text(t, id))? } else { None };
    let facts = SummaryFacts {
        key: task.key.clone(),
        title: task.title.clone(),
        description: task.description.clone(),
        pr_url: task.pr_url.clone(),
        review: task.review.as_ref().and_then(|r| r.summary.clone()),
        branch: ready.branch.clone(),
        base: work.base.clone(),
        commit: commit.to_owned(),
        elsewhere: work.elsewhere,
        own_start: work.own_start,
        last_message,
        ..SummaryFacts::default()
    };
    for w in &writing {
        reset(app, &w.thread).await?;
    }
    let record = |t: &Tx<'_>, task: &Task| {
        if worked_since(t, id, ready.last_run.as_deref())? {
            return Ok(None);
        }
        let mut edit = Edit::of(task);
        put!(edit.summaries = summaries);
        Ok(Some((edit, ())))
    };
    if change(app, id, record).await?.is_none() {
        return skip("summarise", manual, "the agent is working again");
    }
    let mut failed = vec![];
    for w in &writing {
        say(app, &w.thread, "info", &format!("Summarising commit {commit}"), None);
        let text = summary_prompt(&SummaryFacts { prompt: w.prompt.clone(), skills: w.skills.clone(), codex: w.codex, ..facts.clone() });
        if let Err(why) = runs::send(app, &w.thread, Outgoing { review: true, ..Outgoing::board(text) }).await {
            failed.push((w.thread.clone(), why));
        }
    }
    if !failed.is_empty() {
        let end = |s: &ChangeSummary| match failed.iter().find(|(thread, _)| *thread == s.thread_id) {
            Some((_, why)) if s.state == ChangeSummaryState::Running => ChangeSummary {
                state: ChangeSummaryState::Failed,
                text: Some(format!("Couldn't start the summary: {}", why.text())),
                updated_at: time::now(),
                ..s.clone()
            },
            _ => s.clone(),
        };
        write(app, id, |all| all.iter().map(end).collect()).await?;
    }
    if failed.len() == writing.len() {
        return Err(failed.swap_remove(0).1);
    }
    say(app, id, "info", &format!("Summarising the changes (commit {commit})"), None);
    app.read(|t| repo::get(t, id))
}

/// Summarises what a review passed, when the project has that done by itself.
pub async fn review_passed(app: &App, id: &str) {
    if let Err(why) = start(app, id, false).await {
        warn!("review", "task {id}: couldn't start a summary: {why}");
        say(app, id, "warning", "Couldn't summarise the changes", Some(&why.text()));
    }
}

/// A summarizer's run ended.
pub async fn finished(app: &App, thread: &Task, run: &str, outcome: &ReviewOutcome, attention: Option<&str>) -> Res<()> {
    let Some(parent) = thread.parent_id.as_deref() else { return Ok(()) };
    let ended = change(app, parent, |t, task| {
        let is = |s: &ChangeSummary| s.thread_id == thread.id;
        let Some(own) = task.summaries.iter().find(|s| is(s) && s.state == ChangeSummaryState::Running) else { return Ok(None) };
        if !run_after(t, &thread.id, run, own.after_run.as_deref())? {
            return Ok(None);
        }
        let written = if *outcome == ReviewOutcome::Ok && attention.is_none() { readers::said_since_asked(t, &thread.id)? } else { None };
        let (state, text) = summary_end(outcome, attention, written.as_deref());
        let done = ChangeSummary { state, text: Some(text), updated_at: time::now(), ..own.clone() };
        let mut edit = Edit::of(task);
        put!(edit.summaries = task.summaries.iter().map(|s| if is(s) { done.clone() } else { s.clone() }).collect());
        Ok(Some((edit, done)))
    });
    let Some((task, done)) = ended.await? else { return Ok(()) };
    let which = if task.summaries.len() > 1 { format!(" ({})", done.label) } else { String::new() };
    match done.state {
        ChangeSummaryState::Done => say(app, parent, "info", &format!("Changes summarised{which}"), None),
        ChangeSummaryState::Stopped => {}
        _ => say(app, parent, "warning", &format!("Couldn't summarise the changes{which}"), done.text.as_deref()),
    }
    Ok(())
}

/// Stops the summaries being written: because the agent works again, or the user said so. Whether there were any.
pub async fn stop(app: &App, id: &str, superseded: bool) -> Res<bool> {
    let why = if superseded { "Stopped because the agent started working on the task again." } else { "Stopped by the user." };
    let decide = |task: &Task, at: &str| {
        let (summaries, running) = stop_summaries(&task.summaries, why, at)?;
        let mut edit = Edit::of(task);
        put!(edit.summaries = summaries);
        Some((edit, running))
    };
    stop_threads(app, id, decide).await
}

/// Ends the summaries whose summarizers ended, or never started, while the server was down.
pub async fn recover(app: &App, id: &str) -> Res<()> {
    let Some(task) = app.read(|t| repo::get(t, id))? else { return Ok(()) };
    for s in task.summaries.iter().filter(|s| s.state == ChangeSummaryState::Running) {
        let Some((thread, left)) = app.read(|t| {
            let Some(thread) = repo::get(t, &s.thread_id)? else { return Ok(None) };
            Ok(left_behind(t, &s.thread_id, s.after_run.as_deref())?.map(|left| (thread, left)))
        })?
        else {
            continue;
        };
        if let Ok(run) = left {
            finished(app, &thread, &run.id, &recovered_outcome(&run), run.attention.as_deref()).await?;
            continue;
        }
        let end = |x: &ChangeSummary| {
            if x.thread_id != s.thread_id || x.state != ChangeSummaryState::Running {
                return x.clone();
            }
            let text = Some("Couldn't start the summary: the server stopped first".to_owned());
            ChangeSummary { state: ChangeSummaryState::Failed, text, updated_at: time::now(), ..x.clone() }
        };
        write(app, id, |all| all.iter().map(end).collect()).await?;
    }
    Ok(())
}
