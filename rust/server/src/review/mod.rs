//! A task's changes looked at by other agents: reviewers and summarizers, each in a thread of its own beside the task's
//! (docs/plan/07-git-merge-review.md, Review). Also the tasks made from one prompt, of which the user picks one, and
//! the pull requests of tasks in review.

pub mod fanout;
pub mod model;
pub mod reviews;
pub mod summaries;
#[cfg(test)]
mod tests;
pub mod watching;

use rusqlite::Connection;

use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git::base::project_of;
use crate::git::changes;
use crate::git::run::{Git, git};
use crate::platform::changes::{Actor, ReviewOutcome};
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::row::{Cols, Rows};
use crate::platform::{text::uuid, time};
use crate::runs::run::{self, Run};
use crate::tasks::repo::{self, Edit, put};
use crate::{agents, runs, tasks, threads, warn};
use model::{refused, unfit};

/// Changes a task when `decide` says to, with what else it says. `None` when it doesn't, or the task is gone.
pub async fn change<A>(app: &App, id: &str, decide: impl FnOnce(&Tx<'_>, &Task) -> Res<Option<(Edit, A)>>) -> Res<Option<(Task, A)>> {
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| {
        let Some(task) = repo::get(t, id)? else { return Ok(None) };
        let Some((edit, value)) = decide(t, &task)? else { return Ok(None) };
        Ok(Some((tasks::change_in(t, id, &Actor::Board, |_| Some(edit))?, value)))
    })
}

/// Says something in a thread, which may be gone.
pub fn say(app: &App, id: &str, level: &str, text: &str, detail: Option<&str>) {
    let said = app.tx(|t| match detail {
        Some(detail) => threads::notice_with(t, id, level, text, detail),
        None => threads::notice(t, id, level, text),
    });
    if let Err(e) = said {
        warn!("review", "task {id}: {e}");
    }
}

/// What isn't done: an error when the user asked for it, and nothing otherwise.
fn skip<A>(verb: &str, manual: bool, why: &str) -> Res<Option<A>> {
    if manual { Err(refused(format!("Can't {verb}: {why}"))) } else { Ok(None) }
}

/// Where a task's work is.
pub struct Work {
    pub base: Option<String>,
    pub own_start: bool,
    /// Its branch has no commits of its own.
    pub elsewhere: bool,
}
pub async fn work_of(g: Git<'_>, task: &Task, project: &Project, head: &str) -> Res<Work> {
    let scope = changes::work_scope(g, task, Some(project)).await?;
    let elsewhere = match &scope.from {
        Some(from) => g.merge_base(from, "HEAD").await.as_deref() == Some(head),
        None => false,
    };
    Ok(Work { base: scope.from, own_start: scope.own_start, elsewhere })
}

/// What asks for a task's changes to be looked at, in words, and when it isn't done by itself.
struct Asked {
    verb: &'static str,
    no_project: &'static str,
    working: &'static str,
    no_worktree: &'static str,
    already: &'static str,
    skips: fn(&Task, &Project) -> bool,
    is_running: fn(&Task) -> bool,
}
struct Ready {
    task: Task,
    project: Project,
    profile: Option<Profile>,
    /// The config of the task's own agent.
    config: Option<AgentConfig>,
    last_run: Option<String>,
    dir: String,
    branch: String,
    head: String,
    work: Work,
}
async fn preflight(app: &App, id: &str, manual: bool, asked: &Asked) -> Res<Option<Ready>> {
    let (task, project, last_run, working) = app.read(|t| {
        let task = repo::need(t, id)?;
        let project = if task.kind == TaskKind::Task { project_of(t, &task)? } else { None };
        Ok((task, project, run::latest(t, id)?.map(|r| r.id), run::has_active(t, id)?))
    })?;
    let no = |why| skip(asked.verb, manual, why);
    let Some(project) = project else { return no(asked.no_project) };
    if !manual && (asked.skips)(&task, &project) {
        return Ok(None);
    }
    if working {
        return no(asked.working);
    }
    if app.config.no_agents {
        return no("this host can't run agents");
    }
    let ready = task.worktree_path.clone().filter(|_| task.worktree_state == WorktreeState::Ready).zip(task.branch.clone());
    let Some((dir, branch)) = ready else { return no(asked.no_worktree) };
    if (asked.is_running)(&task) {
        return no(asked.already);
    }
    let g = git(app, &dir);
    let head = g.commit("HEAD").await.ok_or_else(|| unfit("couldn't read the worktree's HEAD commit"))?;
    let work = work_of(g, &task, &project, &head).await?;
    let (profile, config) = app.read(|t| Ok((crate::profiles::get(t, &task.profile_id)?, runs::launch::config_of(t, &task)?)))?;
    Ok(Some(Ready { task, project, profile, config, last_run, dir, branch, head, work }))
}

/// Who looks at the changes: the agent a project's settings name, or as the task's own is.
pub struct Who {
    pub config_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub label: String,
    pub claude: bool,
}
pub fn who(c: &Connection, spec: &Reviewer, own: Option<&AgentConfig>) -> Res<Who> {
    let named = match &spec.claude_config_id {
        Some(id) => crate::profiles::configs::get(c, id)?,
        None => None,
    };
    let config = named.as_ref().or(own);
    let (model, effort) = (model::filled(spec.model.as_ref()), model::filled(spec.effort.as_ref()));
    Ok(Who {
        config_id: config.map(|c| c.id.clone()),
        label: model::label(config.map(|c| c.name.as_str()), model.as_deref(), effort.as_deref()),
        claude: config.is_none_or(|c| c.agent == Agent::Claude),
        model,
        effort,
    })
}
impl Who {
    pub fn has(&self, thread: &Task) -> bool {
        thread.claude_config_id == self.config_id && thread.model == self.model && thread.effort.map(Effort::as_str) == self.effort.as_deref()
    }
}

pub fn new_thread(t: &Tx<'_>, task: &Task, who: &Who, kind: Option<TaskType>, title: &str, variant: &str) -> Res<Task> {
    let (id, now) = (uuid(), time::now());
    let cols = Cols::new()
        .set("id", &id)
        .set("profile_id", &task.profile_id)
        .set("project_id", &task.project_id)
        .set("parent_id", &task.id)
        .set("task_type", kind)
        .set("title", title)
        .set("description", variant)
        .set("model", &who.model)
        .set("effort", &who.effort)
        .set("claude_config_id", &who.config_id)
        .set("kind", TaskKind::Review)
        .set("status", Status::Todo)
        .set("use_worktree", 0)
        .set("number", 0)
        .set("last_activity_at", &now)
        .set("created_at", &now)
        .set("updated_at", &now);
    t.insert("tasks", &cols)?;
    let thread = repo::need(t, &id)?;
    repo::told(t, &thread);
    Ok(thread)
}

/// Gives a thread its skills. The run its next one comes after: empty when it has had none.
pub fn prepare(t: &Tx<'_>, thread: &str, label: &str, kind: &str, skills: &[String]) -> Res<String> {
    if run::has_active(t, thread)? {
        return Err(refused(format!("the {kind} thread's agent ({label}) is busy; wait for it to finish or stop it")));
    }
    agents::tools::repo::set_thread_skills(t, thread, skills)?;
    Ok(run::latest(t, thread)?.map(|r| r.id).unwrap_or_default())
}

/// Has a thread start a conversation of its own.
pub async fn reset(app: &App, thread: &str) -> Res<()> {
    let forget = |_: &Tx<'_>, x: &Task| {
        let mut edit = Edit::of(x);
        put!(edit.session_id = None);
        Ok(Some((edit, ())))
    };
    change(app, thread, forget).await?;
    app.tx(|t| agents::context::clear(t, thread))
}

pub fn run_after(c: &Connection, thread: &str, run: &str, after: Option<&str>) -> Res<bool> {
    let Some(after) = after else { return Ok(true) };
    let sql = "SELECT count(*) FROM runs WHERE id = ?1 AND task_id = ?2 AND seq > COALESCE((SELECT seq FROM runs WHERE id = ?3), -1)";
    Ok(c.count(sql, [run, thread, after])? > 0)
}
/// Whether the task's agent worked again since a run, or is at it.
pub fn worked_since(c: &Connection, task: &str, last: Option<&str>) -> Res<bool> {
    Ok(run::latest(c, task)?.is_some_and(|r| Some(r.id.as_str()) != last) || run::has_active(c, task)?)
}

/// Records that threads were stopped, then stops them. Whether there were any.
async fn stop_threads(app: &App, id: &str, decide: impl FnOnce(&Task, &str) -> Option<(Edit, Vec<String>)>) -> Res<bool> {
    let stopped = change(app, id, |_, task| Ok(decide(task, &time::now()))).await?;
    let running = stopped.map(|(_, running)| running).unwrap_or_default();
    for thread in &running {
        runs::stop(app, thread).await?;
    }
    Ok(!running.is_empty())
}

/// The run a part was asked for in, when it ended without its end being taken up here. `Err` when it never started;
/// nothing while it still runs.
fn left_behind(c: &Connection, thread: &str, after: Option<&str>) -> Res<Option<Result<Run, ()>>> {
    if run::has_active(c, thread)? {
        return Ok(None);
    }
    let Some(run) = run::latest(c, thread)? else { return Ok(Some(Err(()))) };
    Ok(Some(if run_after(c, thread, &run.id, after)? { Ok(run) } else { Err(()) }))
}
fn recovered_outcome(run: &Run) -> ReviewOutcome {
    let exit = crate::platform::changes::RunExit {
        code: run.saw_result.then_some(0),
        signal: None,
        error: Some("the server stopped before the run's end was handled".into()),
    };
    runs::finish::outcome_of(run, &exit, "", false).into()
}

/// Settles the reviews and summaries that were under way when the server stopped.
pub async fn recover(app: &App) -> Res<()> {
    let sql = "SELECT id FROM tasks WHERE json_extract(review, '$.state') = 'running'
        OR EXISTS (SELECT 1 FROM json_each(tasks.summaries) WHERE json_extract(value, '$.state') = 'running') ORDER BY created_at";
    let unsettled: Vec<String> = app.read(|t| t.list(sql, []))?;
    for id in unsettled {
        for done in [reviews::recover(app, &id).await, summaries::recover(app, &id).await] {
            if let Err(e) = done {
                crate::error!("review", "task {id}: settling a review the server stopped during failed: {e}");
            }
        }
    }
    Ok(())
}
