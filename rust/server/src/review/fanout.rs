//! The tasks made from one prompt: what each has done, and picking one over the others.

use std::path::Path;
use std::time::Duration;

use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::{Value, json};

use super::say;
use crate::app::App;
use crate::contract::types::*;
use crate::error::{Error, Res, conflict, invalid};
use crate::git::base::{account, project_of};
use crate::git::run::git;
use crate::git::uncommitted::{strays, uncommitted};
use crate::git::worktrees::{agent_in, teardown};
use crate::github::gh::{Call, gh};
use crate::github::watch::gh_error;
use crate::permissions::{self, repo::Scope};
use crate::platform::changes::Actor;
use crate::platform::row::Rows;
use crate::platform::text::{plural, secs};
use crate::platform::time;
use crate::runs::{self, run};
use crate::tasks;
use crate::tasks::repo::{self, Edit, put};

const LISTED: usize = 20;
const REMOTE: Duration = secs(60);
/// How long an agent that was told to stop is waited for.
const STOP_FOR: Duration = secs(20);
const STOP_POLL: Duration = Duration::from_millis(200);

/// One at a time, so that two of a set can't both be picked.
static PICKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn refused(why: &str) -> Error {
    invalid("fanout_id", why)
}

fn siblings(app: &App, task: &Task) -> Res<Vec<Task>> {
    let set = task.fanout_id.as_ref().filter(|_| task.kind == TaskKind::Task);
    let set = set.ok_or_else(|| refused("the task wasn't made from one prompt with others"))?;
    app.read(|t| repo::wanted(t, "t.profile_id = ?1 AND t.fanout_id = ?2 AND t.kind = 'task' ORDER BY t.created_at, t.number", [&task.profile_id, set]))
}

/// The repository of the task's project.
fn repo_of(app: &App, task: &Task) -> Res<Option<String>> {
    Ok(app.read(|t| project_of(t, task))?.map(|p| app.config.expand(&p.repo_path)))
}
/// The task's branch, if it is there.
async fn branch_of(app: &App, repo: Option<&str>, task: &Task) -> Option<String> {
    let branch = task.branch.clone().filter(|b| !b.is_empty())?;
    git(app, repo?).commit(&format!("refs/heads/{branch}")).await.map(|_| branch)
}

/// The branch on a remote that a branch is pushed to under its own name.
struct Pushed {
    remote: String,
    remote_ref: String,
    short: String,
}
async fn pushed(app: &App, repo: &str, branch: &str) -> Option<Pushed> {
    let g = git(app, repo);
    let own = format!("refs/heads/{branch}");
    let format = "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)%00%(upstream:short)";
    let said = g.out(&["for-each-ref", format, &own]).await.ok()?;
    let [remote, remote_ref, tracking, short] = said.lines().next()?.split('\0').collect::<Vec<_>>()[..] else { return None };
    if remote.is_empty() || remote_ref != own || tracking.is_empty() || short.is_empty() {
        return None;
    }
    g.commit(tracking).await?;
    Some(Pushed { remote: remote.into(), remote_ref: own, short: short.into() })
}

async fn facts_of(app: &App, t: &Task) -> Res<FanoutFacts> {
    let sql = "SELECT COALESCE(SUM(MAX(0, julianday(COALESCE(ended_at, ?2)) - julianday(created_at))), 0) * 86400.0 FROM runs WHERE task_id = ?1";
    let (run_secs, runs) = app.read(|c| {
        let secs: Option<f64> = c.one(sql, [&t.id, &time::now()])?;
        Ok((secs.unwrap_or_default(), c.count("SELECT count(*) FROM runs WHERE task_id = ?", [&t.id])?))
    })?;
    let repo = repo_of(app, t)?;
    let branch = branch_of(app, repo.as_deref(), t).await;
    let up = match (&repo, &branch) {
        (Some(repo), Some(branch)) => pushed(app, repo, branch).await,
        _ => None,
    };
    let (mut changes, mut error, mut lost) = (vec![], None, 0);
    if let Some(dir) = t.worktree_path.as_deref().filter(|d| t.worktree_state == WorktreeState::Ready && Path::new(d).exists()) {
        match uncommitted(git(app, dir)).await {
            Ok(found) => changes = found,
            Err(why) => error = Some(why),
        }
        lost = strays(git(app, dir)).await.unwrap_or_default();
    }
    let count = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
    Ok(FanoutFacts {
        id: t.id.clone(),
        run_secs,
        runs,
        working: agent_in(app, &t.id)?,
        uncommitted_count: count(changes.len()),
        uncommitted: changes.into_iter().take(LISTED).collect(),
        uncommitted_error: error,
        stray_commits: count(lost),
        branch,
        pushed: up.map(|u| u.short),
    })
}

/// What each task made from the same prompt has done.
pub async fn facts(app: &App, id: &str) -> Res<Vec<FanoutFacts>> {
    let all = siblings(app, &tasks::get(app, id)?)?;
    let each: Vec<_> = all.iter().map(|t| facts_of(app, t)).collect();
    stream::iter(each).buffered(4).try_collect().await
}

/// The task and the threads that look at it.
fn agents_of(app: &App, id: &str) -> Res<Vec<String>> {
    let reviews = app.read(|t| repo::review_threads(t, id))?;
    Ok(std::iter::once(id.to_owned()).chain(reviews.into_iter().map(|r| r.id)).collect())
}
/// Until none of them works any more: whether that came in time.
async fn stopped(app: &App, id: &str) -> Res<bool> {
    let quiet = async {
        loop {
            let agents = agents_of(app, id)?;
            let busy = app.read(|t| {
                for id in &agents {
                    if run::has_active(t, id)? || repo::get(t, id)?.is_some_and(|x| x.running) {
                        return Ok(true);
                    }
                }
                Ok(false)
            })?;
            if !busy {
                return Ok(true);
            }
            tokio::time::sleep(STOP_POLL).await;
        }
    };
    tokio::time::timeout(STOP_FOR, quiet).await.unwrap_or(Ok(false))
}

async fn close_pr(app: &App, t: &Task, repo: Option<&str>, url: &str) -> Result<(), String> {
    let account = account(app, t).map_err(|e| e.text())?;
    let out = gh(app, &["pr", "close", url], Call { cwd: repo, account: account.as_deref(), limit: Some(REMOTE), ..Call::default() }).await?;
    let failed = || gh_error(&out).trim_start_matches("gh failed: ").to_owned();
    if out.ok() { Ok(()) } else { Err(failed()) }
}

/// Stops a task that wasn't picked and completes it as not done, then removes of it what was asked.
#[allow(clippy::too_many_lines)] // Each thing removed depends on what became of the one before it.
async fn retire(app: &App, before: &Task, picked: &str, ask: &PickFanout) -> Res<PickOutcome> {
    use PickOutcomeBranch as B;
    let (id, asks) = (before.id.as_str(), |given: Option<bool>| given == Some(true));
    let kept = |there: bool| if there { B::Kept } else { B::None };
    let kept_pr = |there: bool| if there { PickOutcomePr::Kept } else { PickOutcomePr::None };
    let kept_worktree = |there: bool| if there { PickOutcomeWorktree::Kept } else { PickOutcomeWorktree::None };
    let mut out = PickOutcome {
        id: id.into(),
        key: before.key.clone(),
        stopped: false,
        completed: false,
        worktree: kept_worktree(before.worktree_path.is_some()),
        branch: kept(before.branch.is_some()),
        pushed_branch: B::None,
        pr: kept_pr(before.pr_url.is_some()),
        notes: vec![],
    };
    let note = |level: &str, text: String| say(app, id, level, &text, None);
    let why = format!("{picked}, made from the same prompt, was picked");
    for agent in agents_of(app, id)? {
        out.stopped |= app.read(|t| run::has_active(t, &agent))?;
        runs::abort(app, &agent).await?;
        permissions::expire(app, Scope::Task(&agent))?;
    }
    if out.stopped {
        note("warning", format!("Stopped: {why}"));
    }
    let repo = repo_of(app, before)?;
    let repo = repo.as_deref();
    let left = if stopped(app, id).await? { app.read(|t| repo::get(t, id))? } else { None };
    let Some(task) = left else {
        out.notes.push("Its agent didn't stop in time, so it was left as it is".into());
        return Ok(out);
    };
    if task.status != Status::Done {
        let done = TaskPatch { status: Some(Status::Done), resolution: Some(Some(Resolution::NotDone)), ..TaskPatch::default() };
        match tasks::update(app, id, &done, &Actor::Board).await {
            Ok(_) => {
                out.completed = true;
                note("info", format!("Completed as not done: {why}"));
            }
            Err(e) => out.notes.push(format!("Couldn't complete it as not done: {}", e.text())),
        }
    }
    out.pr = kept_pr(task.pr_url.is_some());
    if let Some(url) = task.pr_url.as_deref().filter(|_| asks(ask.close_prs)) {
        match close_pr(app, &task, repo, url).await {
            Ok(()) => {
                out.pr = PickOutcomePr::Closed;
                note("info", format!("Closed pull request {url}"));
            }
            Err(e) => out.notes.push(format!("Couldn't close its pull request {url}: {e}")),
        }
    }
    let branch = branch_of(app, repo, &task).await;
    let up = match (repo, &branch) {
        (Some(repo), Some(branch)) => pushed(app, repo, branch).await,
        _ => None,
    };
    (out.branch, out.pushed_branch) = (kept(branch.is_some()), kept(up.is_some()));
    out.worktree = kept_worktree(task.worktree_path.is_some());
    if let Some(dir) = &task.worktree_path {
        match if Path::new(dir).exists() { strays(git(app, dir)).await } else { Ok(0) } {
            Ok(0) => match teardown(app, id, asks(ask.discard_uncommitted), false, true).await {
                Ok(_) => out.worktree = PickOutcomeWorktree::Removed,
                Err(e) => out.notes.push(format!("Kept its worktree: {}", e.text())),
            },
            Ok(n) => out.notes.push(format!("Kept its worktree: it has {} on no branch (a detached HEAD), which would be lost", plural(n, "commit"))),
            Err(e) => out.notes.push(format!("Kept its worktree: couldn't check it for commits on no branch: {e}")),
        }
    }
    let Some((repo, branch)) = repo.zip(branch).filter(|_| asks(ask.delete_branches)) else { return Ok(out) };
    if out.worktree == PickOutcomeWorktree::Kept {
        out.notes.push("Kept its branch, as its worktree is kept".into());
        return Ok(out);
    }
    let g = git(app, repo);
    if let Some(up) = up {
        if out.pr == PickOutcomePr::Kept {
            out.notes.push(format!("Kept its branch and the pushed copy {}: its pull request is still open", up.short));
            return Ok(out);
        }
        let failed = match g.command(&["push", &up.remote, "--delete", &up.remote_ref]).limit(REMOTE).run().await {
            Ok(done) if done.ok() => None,
            Ok(done) => Some(done.stderr.trim().to_owned()),
            Err(_) => Some("git push failed or timed out".to_owned()),
        };
        if let Some(e) = failed {
            out.notes.push(format!("Kept its branch, as its pushed copy {} couldn't be deleted: {e}", up.short));
            return Ok(out);
        }
        out.pushed_branch = B::Deleted;
        note("info", format!("Deleted the pushed branch {}", up.short));
    }
    match g.out(&["branch", "-D", &branch]).await {
        Ok(_) => {
            out.branch = B::Deleted;
            note("info", format!("Deleted branch {branch}"));
            let forget = |t: &Task| {
                let mut edit = Edit::of(t);
                put!(edit.branch = None);
                Some(edit)
            };
            tasks::unless_gone(tasks::change(app, id, Actor::Board, forget).await)?;
        }
        Err(e) => out.notes.push(format!("Couldn't delete its branch {branch}: {e}")),
    }
    Ok(out)
}

/// Picks a task over the others made from the same prompt.
pub async fn pick(app: &App, id: &str, ask: &PickFanout) -> Res<Value> {
    let _one = PICKING.lock().await;
    let task = tasks::get(app, id)?;
    if task.status == Status::Done && task.resolution == Some(Resolution::NotDone) {
        return Err(conflict(ConflictReason::ChangedMeanwhile, format!("{} was completed as not done: move it out of Done to pick it", task.key)));
    }
    let others: Vec<Task> = siblings(app, &task)?.into_iter().filter(|o| o.id != task.id).collect();
    if others.is_empty() {
        return Err(refused("there are no other tasks from the same prompt"));
    }
    let mut results = vec![];
    for other in &others {
        results.push(retire(app, other, &task.key, ask).await?);
    }
    let keys: Vec<&str> = results.iter().map(|r| r.key.as_str()).collect();
    say(app, id, "info", &format!("Picked over {}, made from the same prompt", keys.join(", ")), None);
    Ok(json!({"task": tasks::get(app, id)?, "results": results}))
}
