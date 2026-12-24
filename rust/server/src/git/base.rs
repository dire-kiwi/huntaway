//! What a task's work is compared with and lands on.

use std::path::Path;

use super::changes::{forget_start, keep_start, of_branch, of_dir, start_ref};
use super::run::{Git, git};
use super::stacks::{self, stacked_base};
use super::start::set_merge_base;
use super::uncommitted::uncommitted;
use super::upstream::upstream;
use crate::app::{App, Inner};
use crate::contract::types::*;
use crate::error::{Res, not_found};
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::text::some;
use crate::profiles::{self, checks::blank};
use crate::tasks::kind::is_scratch;
use crate::tasks::lanes::is_merged;
use crate::tasks::repo::{self, Edit, put};
use crate::{projects, tasks, threads};

pub fn project_of(t: &Tx<'_>, task: &Task) -> Res<Option<Project>> {
    task.project_id.as_deref().map_or(Ok(None), |p| projects::repo::get(t, p))
}

/// The GitHub account a task's git and `gh` act as.
pub fn account(app: &Inner, task: &Task) -> Res<Option<String>> {
    app.read(|t| {
        let own = blank(project_of(t, task)?.and_then(|p| p.github_account).as_ref());
        Ok(own.or(blank(profiles::get(t, &task.profile_id)?.and_then(|p| p.github_account).as_ref())))
    })
}

/// The branch on the remote that the task's pull request goes to: a branch below it that isn't pushed is passed over.
pub async fn remote_base(app: &Inner, task: &Task, project: &Project) -> Res<Option<String>> {
    let dir = app.config.expand(&project.repo_path);
    let mut t = task.clone();
    for _ in 0..16 {
        let (base, on) = app.read(|c| Ok((stacks::base(c, &t, Some(project))?, stacked_base(c, &t)?)))?;
        let (Some(name), Some(on)) = (&base, on) else { return Ok(base) };
        if git(app, &dir).says(&["config", &format!("branch.{name}.remote")]).await.is_some() {
            return Ok(base);
        }
        t = on;
    }
    Ok(None)
}

fn starting_from(t: &Tx<'_>, task: &Task) -> Res<Vec<Task>> {
    let Some(project) = &task.project_id else { return Ok(vec![]) };
    let all = repo::project_tasks(t, project)?;
    Ok(all.into_iter().filter(|x| matches!(&x.start_from, Some(StartFrom::Task { task_id }) if *task_id == task.id)).collect())
}

/// Keeps the commits that the tasks after this one start from, before its branch goes.
pub async fn keep_starts(app: &Inner, id: &str) {
    let found = app.read(|t| {
        let Some(task) = repo::get(t, id)? else { return Ok(vec![]) };
        let mut all = starting_from(t, &task)?;
        all.push(task);
        all.into_iter().map(|x| Ok((project_of(t, &x)?, x))).collect()
    });
    for (project, task) in found.unwrap_or_default() {
        let (Some(project), Some(_), Some(branch)) = (project, &task.start_from, task.branch.as_deref().and_then(some)) else { continue };
        let dir = app.config.expand(&project.repo_path);
        keep_start(git(app, &dir), &task, &format!("refs/heads/{branch}")).await;
    }
}

/// Finds the tasks that land after one that is being deleted somewhere else to go, when that one is merged.
pub async fn unstack(app: &App, gone: &Task) -> Res<()> {
    if !is_merged(gone) {
        return Ok(());
    }
    keep_starts(app, &gone.id).await;
    let (stacked, heir) = app.read(|t| Ok((starting_from(t, gone)?, stacked_base(t, gone)?)))?;
    for task in stacked {
        let (project, base) = app.read(|t| {
            let project = project_of(t, &task)?;
            let base = stacks::base(t, &task, project.as_ref())?;
            Ok((project, base))
        })?;
        let has_branch = task.branch.is_some();
        let kept = match &project {
            Some(p) if has_branch && heir.is_none() => git(app, &app.config.expand(&p.repo_path)).commit(&start_ref(&task.id)).await,
            _ => None,
        };
        let text = match &heir {
            Some(heir) => {
                format!("{}, which this task landed after, was deleted: it's merged into {}, so this task lands after that now", gone.key, heir.key)
            }
            None => {
                let to = base.as_deref().unwrap_or("the base branch");
                format!("{}, which this task landed after, was deleted: it's merged, so this task goes to {to}", gone.key)
            }
        };
        let decide = |t: &Task| {
            let mut edit = Edit::of(t);
            if let Some(heir) = &heir {
                put!(edit.start_from = Some(StartFrom::Task { task_id: heir.id.clone() }));
                put!(edit.base_branch = base.clone().filter(|_| has_branch));
            } else {
                put!(edit.base_branch = base.clone());
                let commit = kept.clone().map(|commit| StartFrom::Commit { commit });
                put!(edit.start_from = commit.or_else(|| task.start_from.clone().filter(|_| has_branch)));
            }
            Some(edit)
        };
        if tasks::unless_gone(tasks::change(app, &task.id, Actor::Board, decide).await)?.is_some() {
            app.tx(|t| threads::notice(t, &task.id, "info", &text))?;
        }
    }
    Ok(())
}

pub struct ChangesDir {
    pub dir: String,
    pub task: Task,
    pub project: Project,
}
/// Where a task's changes are: its worktree, or else the project's folder.
pub fn changes_dir(app: &Inner, id: &str) -> Res<ChangesDir> {
    let found = app.read(|t| {
        let task = repo::get(t, id)?;
        let project = task.as_ref().map(|task| project_of(t, task)).transpose()?.flatten();
        Ok(task.zip(project))
    })?;
    let (task, project) = found.ok_or_else(|| not_found("task", id))?;
    let own = task.worktree_path.clone().filter(|_| task.worktree_state == WorktreeState::Ready);
    Ok(ChangesDir { dir: own.unwrap_or_else(|| app.config.expand(&project.repo_path)), task, project })
}

pub async fn diff(app: &Inner, id: &str) -> Res<DiffResult> {
    let ChangesDir { dir, task, project } = changes_dir(app, id)?;
    let repo = app.config.expand(&project.repo_path);
    let gone = || task.use_worktree && (task.worktree_state != WorktreeState::Ready || !Path::new(&dir).exists());
    let (tree, whole) = (git(app, &dir), git(app, &repo));
    if !(if gone() { whole } else { tree }).is_repo().await {
        return Ok(DiffResult { reason: Some("not a git repository".into()), ..DiffResult::default() });
    }
    if gone() {
        return of_branch(whole, &task, Some(&project)).await;
    }
    match of_dir(tree, &task, Some(&project)).await {
        Err(_) if gone() => of_branch(whole, &task, Some(&project)).await,
        done => done,
    }
}

/// How many commits a branch has that its base doesn't; none when that isn't known.
async fn ahead(g: Git<'_>, branch: &str, base: &str) -> Option<i64> {
    let mut not = vec![];
    let up = upstream(g, base).await.map(|up| up.tracking);
    for base in [Some(format!("refs/heads/{base}")), up].into_iter().flatten() {
        if g.commit(&base).await.is_some() {
            not.push(format!("^{base}"));
        }
    }
    if not.is_empty() {
        return None;
    }
    let branch = format!("refs/heads/{branch}");
    let args: Vec<&str> = ["rev-list", "--count", &branch].into_iter().chain(not.iter().map(String::as_str)).collect();
    g.says(&args).await?.parse().ok()
}

pub async fn has_work_to_merge(app: &Inner, task: &Task) -> Res<bool> {
    let (project, base, siblings) = app.read(|t| {
        let project = project_of(t, task)?;
        let base = stacks::base(t, task, project.as_ref())?;
        let siblings = project.as_ref().map(|p| repo::project_tasks(t, &p.id)).transpose()?;
        Ok((project, base, siblings.unwrap_or_default()))
    })?;
    let Some(project) = project else { return Ok(false) };
    let dir = app.config.expand(&project.repo_path);
    let g = git(app, &dir);
    if !g.is_repo().await {
        return Ok(false);
    }
    if siblings.iter().any(|t| t.merges_into.as_ref() == Some(&task.id) && !is_scratch(t)) {
        return Ok(true);
    }
    let dirty = async |g: Git<'_>| uncommitted(g).await.map_or(true, |files| !files.is_empty());
    let Some(branch) = &task.branch else {
        if task.use_worktree && task.worktree_state == WorktreeState::None {
            return Ok(false);
        }
        return Ok(base.is_none() || g.current_branch().await != base || dirty(g).await);
    };
    let Some(base) = base else { return Ok(true) };
    if ahead(g, branch, &base).await != Some(0) {
        return Ok(true);
    }
    Ok(match &task.worktree_path {
        Some(wt) if task.worktree_state == WorktreeState::Ready => dirty(git(app, wt)).await,
        _ => false,
    })
}

/// What a task has to merge, for the column of tasks that wait for it.
pub async fn merge_work(app: &Inner, task: &Task) -> Res<MergeWork> {
    let (project, base) = app.read(|t| {
        let project = project_of(t, task)?;
        let base = stacks::base(t, task, project.as_ref())?;
        Ok((project, base))
    })?;
    let mut work = MergeWork { branch: MergeWorkBranch::None, worktree: MergeWorkBranch::None, ..MergeWork::default() };
    let Some(project) = project else { return Ok(work) };
    let dir = app.config.expand(&project.repo_path);
    let g = git(app, &dir);
    if !g.is_repo().await {
        return Ok(work);
    }
    work.base = base;
    if let Some(wt) = task.worktree_path.as_ref().filter(|_| task.worktree_state == WorktreeState::Ready) {
        work.worktree = if Path::new(wt).exists() { MergeWorkBranch::Ok } else { MergeWorkBranch::Gone };
        if work.worktree == MergeWorkBranch::Ok {
            work.uncommitted = uncommitted(git(app, wt)).await.ok().and_then(|files| files.len().try_into().ok());
        }
    }
    if let Some(branch) = &task.branch {
        let there = g.commit(&format!("refs/heads/{branch}")).await.is_some();
        work.branch = if there { MergeWorkBranch::Ok } else { MergeWorkBranch::Gone };
        if let Some(base) = work.base.as_ref().filter(|_| there) {
            work.commits = ahead(g, branch, base).await;
        }
    }
    Ok(work)
}

/// Tells `gh` where a task's pull request goes now.
pub async fn follow_base(app: &Inner, task: &Task) -> Res<()> {
    let (project, base) = app.read(|t| {
        let project = project_of(t, task)?;
        let base = stacks::base(t, task, project.as_ref())?;
        Ok((project, base))
    })?;
    if let (Some(project), Some(branch)) = (project, &task.branch) {
        let dir = app.config.expand(&project.repo_path);
        let main = project.base_branch.as_deref().filter(|b| !b.is_empty());
        set_merge_base(git(app, &dir), branch, base.as_deref(), main).await;
    }
    Ok(())
}

/// A task's worktree went with the task.
pub async fn forget(app: &App, task: &Task) -> Res<()> {
    unstack(app, task).await?;
    if task.start_from.is_some()
        && let Some(project) = app.read(|t| project_of(t, task))?
    {
        forget_start(git(app, &app.config.expand(&project.repo_path)), &task.id).await;
    }
    Ok(())
}
