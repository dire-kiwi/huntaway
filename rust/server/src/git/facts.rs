//! What git says of a task and of a repository, for a change that depends on it.

use std::path::Path;
use std::time::Duration;

use super::base::{has_work_to_merge, project_of};
use super::changes::start_ref;
use super::run::git;
use crate::app::App;
use crate::contract::types::{Project, Status, Task, TaskKind, TaskPatch, WorktreeState};
use crate::error::{Res, invalid};
use crate::github::pulls;
use crate::platform::proc::proc;
use crate::tasks::decide::GitFacts;

pub async fn of_task(app: &App, task: &Task, patch: &TaskPatch) -> Res<GitFacts> {
    let to_merge = patch.status == Some(Status::ReadyForMerge) && task.status != Status::ReadyForMerge && task.kind == TaskKind::Task;
    let mut facts = GitFacts::default();
    if to_merge {
        facts.git_work = has_work_to_merge(app, task).await?;
        if patch.remerge != Some(true) {
            let url = patch.pr_url.as_ref().unwrap_or(&task.pr_url);
            facts.pr_approval = pulls::approval(app, task, url.as_deref()).await?;
        }
    }
    if patch.merges_into.is_some()
        && task.branch.is_some()
        && let Some(project) = app.read(|t| project_of(t, task))?
    {
        facts.start_commit = git(app, &app.config.expand(&project.repo_path)).commit(&start_ref(&task.id)).await;
    }
    facts.worktree_folder_exists = task.worktree_state == WorktreeState::Error && task.worktree_path.as_ref().is_some_and(|p| Path::new(p).exists());
    Ok(facts)
}

pub struct RepositoryFacts {
    /// Where the repository is, however many worktrees of it there are.
    pub repository: String,
    pub branches: Vec<String>,
}

pub async fn of_repository(_app: &App, project: &Project) -> Res<RepositoryFacts> {
    let git = async |args: &[&str]| {
        let out = proc("git").args(["-C", &project.repo_path]).args(args.iter().copied()).limit(Duration::from_secs(20)).run().await;
        let why = match out {
            Ok(out) if out.ok() => return Ok(out.stdout),
            Ok(out) => out.why(),
            Err(why) => why,
        };
        Err(invalid("also_in", format!("can't read {}'s branches: {why}", project.name)))
    };
    let repository = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]).await?;
    let refs = git(&["for-each-ref", "--format=%(refname)", "refs/heads", "refs/remotes"]).await?;
    let name = |r: &str| r.strip_prefix("refs/heads/").or_else(|| r.strip_prefix("refs/remotes/")?.split_once('/').map(|(_, b)| b)).map(str::to_owned);
    Ok(RepositoryFacts { repository: crate::projects::canonical(repository.trim()), branches: refs.lines().filter_map(name).collect() })
}
