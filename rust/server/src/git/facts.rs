//! What git says of a task and of a repository, for a change that depends on it.

use std::time::Duration;

use crate::app::App;
use crate::contract::types::{Project, Task, TaskPatch};
use crate::error::{Res, invalid};
use crate::platform::proc::proc;
use crate::tasks::decide::GitFacts;

pub async fn of_task(_app: &App, _task: &Task, _patch: &TaskPatch) -> GitFacts {
    GitFacts::default()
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
