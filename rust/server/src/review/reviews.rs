//! Reviewing a task's changes: asking its reviewers, taking their verdicts, and sending what they found back to the
//! task's agent for as many rounds as its project gives it.

use rusqlite::Connection;
use serde_json::{Value, json};

use super::model::{self, Issues, Submitted, decide_extend, decide_issues, end_part, found, in_progress, listed, part, refused, unfit};
use super::{
    Asked, Ready, change, left_behind, new_thread, preflight, prepare, recovered_outcome, reset, run_after, say, skip, stop_threads, who, worked_since,
};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git::base::project_of;
use crate::git::run::git;
use crate::platform::changes::ReviewOutcome;
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::row::{Cols, Rows};
use crate::platform::text::{head, some};
use crate::platform::time;
use crate::prompts::project_defaults::DEFAULT_REVIEW;
use crate::prompts::review::{REPLIES, ReviewFacts, ReviewWork, UserReplies, review as review_prompt, review_skills};
use crate::prompts::review_fixes::review_fixes;
use crate::runs::{self, queue::Outgoing, run};
use crate::tasks::repo::{self, Edit, put};
use crate::threads::readers;
use crate::{tasks, warn};

const ASKED: Asked = Asked {
    verb: "review",
    no_project: "only tasks in a project can be reviewed",
    working: "the agent is still working; its changes are reviewed when it finishes",
    no_worktree: "the task has no worktree branch to review",
    already: "a review is already running",
    skips: |_, p| !p.auto_review || p.use_workflows,
    is_running: |t| t.review.as_ref().is_some_and(|r| r.state == ReviewState::Running),
};

/// Whether the agent changed something, though its branch has nothing of its own.
async fn changed_elsewhere(app: &App, task: &Task, dir: &str) -> Res<bool> {
    let settled = |r: &&Review| matches!(r.state, ReviewState::Passed | ReviewState::Issues);
    let since = task.review.as_ref().filter(settled).map(|r| r.updated_at.clone());
    if app.read(|t| readers::tool_calls_since(t, &task.id, since.as_deref()))?.iter().any(model::changes_code) {
        return Ok(true);
    }
    if since.is_none() && task.pr_url.as_deref().and_then(some).is_some() {
        return Ok(true);
    }
    Ok(git(app, dir).out(&["status", "--porcelain"]).await.is_ok_and(|o| !o.trim().is_empty()))
}

/// Ends a reviewer's part, and the review with it when it was the last.
async fn end(
    app: &App,
    parent: &str,
    thread: &str,
    run: Option<&str>,
    how: impl Fn(&ReviewerRun) -> (ReviewState, Option<String>),
) -> Res<Option<(Task, Review)>> {
    let ended = change(app, parent, |t, task| {
        let Some(review) = in_progress(task.review.as_ref(), thread) else { return Ok(None) };
        let after = part(&review, thread).and_then(|p| p.after_run.as_deref());
        if let Some(run) = run
            && !run_after(t, thread, run, after)?
        {
            return Ok(None);
        }
        Ok(end_part(Some(&review), thread, &how, &time::now()).map(|next| {
            let mut edit = Edit::of(task);
            put!(edit.review = Some(next.clone()));
            (edit, next)
        }))
    });
    Ok(ended.await?.filter(|(_, r)| r.state != ReviewState::Running))
}

/// Leaves a task whose agent and reviewers are done for the user, in In review.
async fn leave(app: &App, id: &str) -> Res<()> {
    let decide = |t: &Tx<'_>, task: &Task| {
        let held = task.running || task.waiting || task.merging || (ASKED.is_running)(task);
        if task.kind != TaskKind::Task || task.status != Status::InProgress || held || run::has_active(t, id)? {
            return Ok(None);
        }
        let mut edit = Edit::of(task);
        put!(edit.status = Status::InReview);
        put!(edit.attention_reason = None);
        Ok(Some((edit, ())))
    };
    change(app, id, decide).await.map(drop)
}

fn fixes_of(r: &Review) -> Outgoing {
    let reviewers = i64::try_from(r.reviewers.len()).unwrap_or(1);
    Outgoing { review_round: Some(r.fixes), ..Outgoing::board(review_fixes(&r.issues, reviewers)) }
}

async fn send_issues(app: &App, id: &str, review: &Review) -> Res<()> {
    let Some((task, running, rounds)) = app.read(|t| {
        let Some(task) = repo::get(t, id)? else { return Ok(None) };
        let (running, project) = (task.running || run::has_active(t, id)?, project_of(t, &task)?);
        Ok(Some((task, running, project.map_or(0, |p| p.review_rounds))))
    })?
    else {
        return Ok(());
    };
    let decision = decide_issues(task.status, running, review, rounds);
    let Issues::SendFixes(next) = decision else {
        say(app, id, "warning", &found(review), Some(&listed(review)));
        if let Issues::OutOfRounds(why) = decision {
            let ask = |_: &Tx<'_>, task: &Task| {
                let mut edit = Edit::of(task);
                put!(edit.status = Status::NeedsAttention);
                put!(edit.attention_reason = Some(why));
                Ok(Some((edit, ())))
            };
            change(app, id, ask).await?;
        }
        return Ok(());
    };
    set(app, id, &next).await?;
    if let Err(why) = runs::send(app, id, fixes_of(&next)).await {
        say(app, id, "error", "Couldn't send the review's issues to the agent", Some(&why.text()));
        leave(app, id).await?;
    }
    Ok(())
}
async fn set(app: &App, id: &str, review: &Review) -> Res<()> {
    let decide = |_: &Tx<'_>, task: &Task| {
        let mut edit = Edit::of(task);
        put!(edit.review = Some(review.clone()));
        Ok(Some((edit, ())))
    };
    change(app, id, decide).await.map(drop)
}

/// Goes on from a review that ended.
async fn act(app: &App, task: &Task, review: &Review) -> Res<()> {
    let id = &task.id;
    match review.state {
        ReviewState::Issues => return send_issues(app, id, review).await,
        ReviewState::Passed => {
            leave(app, id).await?;
            say(app, id, "info", "Review passed", review.summary.as_deref());
            super::summaries::review_passed(app, id).await;
        }
        _ => {
            leave(app, id).await?;
            say(app, id, "warning", "Review didn't finish", review.summary.as_deref());
        }
    }
    Ok(())
}

/// A reviewer to ask, in its thread.
struct Asking {
    part: ReviewerRun,
    instructions: String,
}
/// The threads the reviewers work in: the ones there are for the same agents, and new ones.
fn threads(t: &Tx<'_>, ready: &Ready) -> Res<Vec<Asking>> {
    let Ready { task, project, profile, config, .. } = ready;
    let specs = model::chosen(&project.reviewers, profile.as_ref().map(|p| p.reviewers.as_slice()));
    let mut existing: Vec<Task> = repo::review_threads(t, &task.id)?.into_iter().filter(|x| x.task_type.is_none()).collect();
    let mut asking = vec![];
    for spec in &specs {
        let who = who(t, spec, config.as_ref())?;
        let thread = match existing.iter().position(|x| who.has(x)) {
            Some(at) => existing.remove(at),
            None => {
                let which = if specs.len() > 1 { format!(" ({})", who.label) } else { String::new() };
                new_thread(t, task, &who, None, &format!("Review of {}{which}", task.key), "")?
            }
        };
        let skills = spec.skills.clone().unwrap_or_default();
        let after = prepare(t, &thread.id, &who.label, "review", &skills)?;
        let own = spec.prompt.as_deref().and_then(some).or_else(|| project.review_prompt.as_deref().and_then(some));
        let instructions = own.unwrap_or_else(|| DEFAULT_REVIEW.to_owned()) + &review_skills(&skills, !who.claude);
        let part = ReviewerRun { thread_id: thread.id, label: who.label, after_run: Some(after), ..ReviewerRun::default() };
        asking.push(Asking { part, instructions });
    }
    Ok(asking)
}

fn has_part(app: &App, id: &str, thread: &str) -> Res<bool> {
    app.read(|t| Ok(in_progress(repo::get(t, id)?.and_then(|t| t.review).as_ref(), thread).is_some()))
}

/// Has a task's changes reviewed. Nothing when they needn't be, unless the user asked for it (`manual`).
pub async fn start(app: &App, id: &str, manual: bool) -> Res<Option<Task>> {
    let _held = app.lock(Lock::Review, id).await;
    let Some(ready) = preflight(app, id, manual, &ASKED).await? else { return Ok(None) };
    let previous = ready.task.review.clone();
    if !manual {
        let seen = |r: &Review| match r.state {
            ReviewState::Passed => true,
            ReviewState::Issues => !ready.work.elsewhere,
            _ => false,
        };
        if previous.as_ref().is_some_and(|r| r.head.as_ref() == Some(&ready.head) && seen(r)) {
            return Ok(None);
        }
        if ready.work.elsewhere && !changed_elsewhere(app, &ready.task, &ready.dir).await? {
            let why = "The branch has no commits of its own, and the agent didn't edit files, commit, push or open a pull request. Use Review now to review it anyway.";
            say(app, id, "info", "Not reviewed: no code changes", Some(why));
            return Ok(None);
        }
    }
    let asking = app.tx(|t| threads(t, &ready))?;
    let at = time::now();
    let cycle = previous.as_ref().filter(|_| !manual).map_or((0, 0), |r| (r.fixes, r.extra_rounds));
    let review = Review {
        thread_id: asking[0].part.thread_id.clone(),
        head: Some(ready.head.clone()),
        fixes: cycle.0,
        extra_rounds: cycle.1,
        updated_at: at.clone(),
        started_at: Some(at),
        reviewers: asking.iter().map(|a| a.part.clone()).collect(),
        ..Review::default()
    };
    let record = |t: &Tx<'_>, task: &Task| {
        if worked_since(t, id, ready.last_run.as_deref())? {
            return Ok(None);
        }
        let mut edit = Edit::of(task);
        put!(edit.review = Some(review));
        Ok(Some((edit, ())))
    };
    if change(app, id, record).await?.is_none() {
        return skip("review", manual, "the agent is working again; its changes are reviewed when it finishes");
    }
    ask(app, &ready, &asking, previous.as_ref()).await
}

/// Sends each reviewer what to review.
async fn ask(app: &App, ready: &Ready, asking: &[Asking], previous: Option<&Review>) -> Res<Option<Task>> {
    let Ready { task, last_run, work, head: at, branch, .. } = ready;
    let id = task.id.as_str();
    let commit = head(at, 10);
    let (last_message, replies) = app.read(|t| {
        let last = if work.elsewhere { readers::last_assistant_text(t, id)? } else { None };
        Ok((last, readers::user_replies(t, id, usize::try_from(REPLIES).ok())?))
    })?;
    let facts = ReviewFacts {
        key: task.key.clone(),
        title: task.title.clone(),
        description: task.description.clone(),
        pr_url: task.pr_url.clone(),
        branch: branch.clone(),
        base: work.base.clone(),
        commit: commit.to_owned(),
        work: ReviewWork {
            kind: if work.elsewhere { "elsewhere" } else { "branch" }.into(),
            own_start: (!work.elsewhere).then_some(work.own_start),
            last_message,
        },
        fixed: previous.filter(|r| r.state == ReviewState::Issues).map(|r| r.issues.clone()).unwrap_or_default(),
        replies: UserReplies { replies: replies.replies, earlier: i64::try_from(replies.earlier).unwrap_or(i64::MAX) },
        instructions: String::new(),
    };
    let (mut started, mut failed) = (0, None);
    for Asking { part, instructions } in asking {
        let thread = part.thread_id.as_str();
        let text = review_prompt(&ReviewFacts { instructions: instructions.clone(), ..facts.clone() });
        reset(app, thread).await?;
        if !has_part(app, id, thread)? {
            return app.read(|t| repo::get(t, id));
        }
        say(app, thread, "info", &format!("Reviewing commit {commit}"), None);
        let Err(why) = runs::send(app, thread, Outgoing { review: true, ..Outgoing::board(text) }).await else {
            started += 1;
            if !has_part(app, id, thread)? {
                runs::stop(app, thread).await?;
            }
            continue;
        };
        let ended = end(app, id, thread, None, |_| (ReviewState::Failed, Some(format!("Couldn't start the review: {}", why.text())))).await?;
        if let Some((task, review)) = ended.filter(|_| started > 0) {
            act(app, &task, &review).await?;
        }
        failed.get_or_insert(why);
    }
    if let Some(why) = failed.filter(|_| started == 0) {
        return Err(why);
    }
    let with = if asking.len() > 1 { format!(" with {} reviewers", asking.len()) } else { String::new() };
    say(app, id, "info", &format!("Reviewing the changes (commit {commit}){with}"), None);
    let take_up = |t: &Tx<'_>, now: &Task| {
        let left = matches!(now.status, Status::InReview | Status::NeedsAttention) && !now.merging;
        if !left || !(ASKED.is_running)(now) || run::latest(t, id)?.map(|r| r.id) != *last_run {
            return Ok(None);
        }
        let mut edit = Edit::of(now);
        put!(edit.status = Status::InProgress);
        put!(edit.attention_reason = None);
        Ok(Some((edit, ())))
    };
    change(app, id, take_up).await?;
    app.read(|t| repo::get(t, id))
}

async fn stop_review(app: &App, id: &str, why: &str) -> Res<bool> {
    let decide = |task: &Task, at: &str| {
        let (review, running) = model::stop_review(task.review.as_ref(), why, at)?;
        let mut edit = Edit::of(task);
        put!(edit.review = Some(review));
        Some((edit, running))
    };
    stop_threads(app, id, decide).await
}

/// A review thread's run ended.
pub async fn finished(app: &App, thread: &str, run: &str, outcome: &ReviewOutcome, attention: Option<&str>) -> Res<()> {
    let Some(thread) = app.read(|t| repo::get(t, thread))?.filter(|t| t.kind == TaskKind::Review) else { return Ok(()) };
    let Some(parent) = thread.parent_id.clone() else { return Ok(()) };
    match thread.task_type {
        Some(TaskType::Summary) => super::summaries::finished(app, &thread, run, outcome, attention).await,
        Some(_) => Ok(()),
        None => match end(app, &parent, &thread.id, Some(run), |p| model::reviewer_end(outcome, attention, p)).await? {
            Some((task, review)) => act(app, &task, &review).await,
            None => Ok(()),
        },
    }
}

/// The effort a task's work was done at.
fn work_effort(c: &Connection, task: &str, at: &str) -> Res<Option<String>> {
    let ran: Option<String> = c.one(
        "SELECT effort FROM runs WHERE task_id = ?1 AND kind = 'prompt' AND effort IS NOT NULL AND created_at < ?2 ORDER BY created_at DESC, seq DESC LIMIT 1",
        [task, at],
    )?;
    if let Some(ran) = ran {
        return Ok(some(&ran));
    }
    let own: Option<String> = c.one("SELECT COALESCE(effort, '') FROM tasks WHERE id = ?", [task])?;
    if let Some(own) = own.as_deref().and_then(some) {
        return Ok(Some(own));
    }
    let default: Option<String> = c.one("SELECT value FROM settings WHERE key = 'default_effort'", [])?;
    Ok(default.as_deref().and_then(some))
}

/// Takes a reviewer's verdict, which counts once its run ends.
pub async fn submit(app: &App, thread: &Task, run: &str, given: &Submitted) -> Res<Value> {
    if thread.kind != TaskKind::Review {
        return Err(unfit("submit_review is only for review threads"));
    }
    let none = || refused("no review is in progress, so there's nothing to submit");
    let parent = thread.parent_id.as_deref().ok_or_else(none)?;
    let recorded = change(app, parent, |t, task| {
        let review = in_progress(task.review.as_ref(), &thread.id).ok_or_else(none)?;
        let own = part(&review, &thread.id).ok_or_else(none)?;
        if !run_after(t, &thread.id, run, own.after_run.as_deref())? {
            return Err(refused("the review this run was asked for has ended, so there's nothing to submit"));
        }
        let (s, at) = (model::submission(given), time::now());
        let minor = s.minor.as_ref().map_or(0, Vec::len);
        let noted = minor > 0 || s.summary.as_deref().is_some_and(model::mentions_minor);
        t.run("DELETE FROM review_stats WHERE thread_id = ?1 AND run_id = ?2", [thread.id.as_str(), run])?;
        let row = Cols::new()
            .set("task_id", &task.id)
            .set("thread_id", &thread.id)
            .set("round", review.started_at.as_ref().unwrap_or(&review.updated_at))
            .set("run_id", run)
            .set("at", &at)
            .set("verdict", s.verdict)
            .set("serious", i64::try_from(s.issues.len()).unwrap_or(i64::MAX))
            .set("minor", i64::try_from(minor).unwrap_or(i64::MAX))
            .set("minor_noted", noted)
            .set("label", some(&own.label))
            .set("effort", work_effort(t, &task.id, &at)?);
        t.insert("review_stats", &row)?;
        let own = json!({
            "ts": at, "event": "review", "run_id": run, "status": s.verdict, "effort": work_effort(t, &task.id, &at)?.unwrap_or_default(),
            "attrs": {"round": review.started_at, "serious": s.issues.len(), "minor": minor, "reviewer": own.label, "thread_id": thread.id},
        });
        crate::telemetry::of_task(t, &task.id, own);
        let mut edit = Edit::of(task);
        put!(edit.review = Some(model::submitted(review, &thread.id, &s, &at)));
        Ok(Some((edit, ())))
    });
    recorded.await?.ok_or_else(none)?;
    Ok(json!({"ok": true, "note": "Recorded. End your turn now with a short summary of the review."}))
}

/// Gives a task whose review still found issues more rounds of fixes.
pub async fn extend(app: &App, id: &str) -> Res<Task> {
    app.read(|t| repo::need(t, id))?;
    let extended = change(app, id, |t, task| {
        let project = if task.kind == TaskKind::Task { project_of(t, task)? } else { None };
        let project = project.ok_or_else(|| refused("only tasks in a project are reviewed"))?;
        let running = task.running || run::has_active(t, id)?;
        let (review, more) = decide_extend(task, running, project.review_rounds).map_err(refused)?;
        let mut edit = Edit::of(task);
        put!(edit.review = Some(review.clone()));
        Ok(Some((edit, (task.review.clone(), review, more))))
    });
    let Some((_, (before, given, more))) = extended.await? else { return tasks::get(app, id) };
    match runs::send(app, id, fixes_of(&given)).await {
        Ok(task) => {
            let what = if more == 1 { "another round of fixes".to_owned() } else { format!("{more} more rounds of fixes") };
            say(app, id, "info", &format!("Given {what}"), None);
            Ok(task)
        }
        Err(why) => {
            let undo = |_: &Tx<'_>, task: &Task| {
                let same = |r: &&Review| (r.fixes, r.extra_rounds, &r.updated_at) == (given.fixes, given.extra_rounds, &given.updated_at);
                Ok(task.review.as_ref().filter(same).map(|_| {
                    let mut edit = Edit::of(task);
                    put!(edit.review = before);
                    (edit, ())
                }))
            };
            change(app, id, undo).await?;
            Err(why)
        }
    }
}

/// The board's own start of a review, which says in the thread why it couldn't.
pub async fn reconcile(app: &App, id: &str) {
    if let Err(why) = start(app, id, false).await {
        warn!("review", "task {id}: couldn't start a review: {why}");
        say(app, id, "warning", "Couldn't start the review", Some(&why.text()));
    }
}
/// Reviews a task whose agent is done, which waited in In progress for that.
pub async fn held(app: &App, id: &str) -> Res<()> {
    reconcile(app, id).await;
    leave(app, id).await
}

/// The task's agent was asked something: what looks at its work before that is out of date.
pub async fn supersede(app: &App, id: &str) -> Res<()> {
    stop_review(app, id, "Stopped because the agent started working on the task again.").await?;
    super::summaries::stop(app, id, true).await.map(drop)
}

/// The user's Stop: whether anything was running.
pub async fn stop_task(app: &App, id: &str) -> Res<bool> {
    let agent = runs::stop(app, id).await?;
    let reviewing = stop_review(app, id, "Stopped by the user.").await?;
    if reviewing {
        say(app, id, "warning", "Review stopped", None);
        leave(app, id).await?;
    }
    let summarising = super::summaries::stop(app, id, false).await?;
    Ok(agent || reviewing || summarising)
}

/// Ends the parts of a review whose reviewers ended, or never started, while the server was down.
pub async fn recover(app: &App, id: &str) -> Res<()> {
    let Some(review) = app.read(|t| repo::get(t, id))?.and_then(|t| t.review).filter(|r| r.state == ReviewState::Running) else { return Ok(()) };
    for part in review.reviewers.iter().filter(|p| p.state == ReviewState::Running) {
        let thread = part.thread_id.as_str();
        match app.read(|t| left_behind(t, thread, part.after_run.as_deref()))? {
            None => {}
            Some(Ok(run)) => finished(app, thread, &run.id, &recovered_outcome(&run), run.attention.as_deref()).await?,
            Some(Err(())) => {
                let gone = |_: &ReviewerRun| (ReviewState::Failed, Some("Couldn't start the review: the server stopped first".to_owned()));
                if let Some((task, review)) = end(app, id, thread, None, gone).await? {
                    act(app, &task, &review).await?;
                }
            }
        }
    }
    Ok(())
}
