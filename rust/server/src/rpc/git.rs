//! What the methods about git and GitHub do.

use serde_json::{Value, json};

use super::session::Session;
use super::{Answer, arg, one};
use crate::app::App;
use crate::contract::types::*;
use crate::error::Res;
use crate::git::run::git;
use crate::git::{base, checkpoints, start, tree, view, worktrees};
use crate::github::{pulls, repos};
use crate::merge::targets;
use crate::review::{fanout, reviews, summaries, watching};
use crate::{profiles, projects, tasks};

/// The methods here, or a defect: the last place a name is looked for in.
#[allow(clippy::too_many_lines, clippy::wildcard_imports)] // A table of the methods, each with its own payload.
pub async fn call(app: &App, session: &Session, name: &str, payload: Value) -> Res<Answer> {
    let word = |key: &str| payload[key].as_str().unwrap_or_default().to_owned();
    let is = |key: &str| payload[key] == true;
    let (id, task) = (word("id"), word("task_id"));
    match name {
        "board.previewStatus" => one(&pulls::preview_status(app, &word("url")).await?),
        "profiles.githubAccounts" => one(&repos::accounts(app).await),
        "profiles.githubRepos" => {
            let p: ProfilesGithubReposPayload = arg(payload)?;
            let account = profiles::checks::github_account(p.account.flatten().as_ref())?;
            one(&repos::list(app, account, p.q.flatten().as_deref()).await)
        }
        "projects.clone" => one(&repos::clone_project(app, arg(payload["clone"].clone())?).await?),
        "projects.createOnGithub" => one(&repos::create_project(app, arg(payload["project"].clone())?).await?),
        "projects.branches" => {
            let project = projects::get(app, &id)?;
            one(&start::branches(git(app, &app.config.expand(&project.repo_path))).await)
        }
        "projects.removeMergedWorktrees" => one(&worktrees::remove_merged(app, &id).await?),
        "tasks.unmerged" => one(&json!({"unmerged": pulls::unmerged(app, &tasks::get(app, &id)?).await?})),

        "tasks.review" => match reviews::start(app, &id, true).await? {
            Some(task) => one(&task),
            None => one(&tasks::get(app, &id)?),
        },
        "tasks.extendReview" => one(&reviews::extend(app, &id).await?),
        "tasks.summarize" => match summaries::start(app, &id, true).await? {
            Some(task) => one(&task),
            None => one(&tasks::get(app, &id)?),
        },
        "tasks.mergeTarget" => one(&targets::set_target(app, &id, &word("to")).await?),
        "tasks.mergeStack" => one(&targets::merge_stack(app, &id).await?),
        "tasks.fixChecks" => one(&watching::fix_checks(app, &id).await?),
        "tasks.fanout" => one(&fanout::facts(app, &id).await?),
        "tasks.pickFanout" => {
            let p: TasksPickFanoutPayload = arg(payload)?;
            one(&fanout::pick(app, &p.id, &p.pick).await?)
        }

        "git.setupWorktree" => one(&worktrees::setup(app, &id, true).await?),
        "git.teardownWorktree" => one(&worktrees::teardown(app, &id, is("force"), is("delete_branch"), true).await?),
        "git.taskDiff" => one(&base::diff(app, &id).await?),
        "git.mergeWork" => one(&base::merge_work(app, &tasks::get(app, &id)?).await?),
        "git.status" => one(&view::status(app, &id).await?),
        "git.diff" => one(&view::diff(app, &arg(payload)?).await?),
        "git.show" => one(&view::show(app, &arg(payload)?).await?),
        "git.files" => one(&tree::files(app, &arg(payload)?).await?),
        "git.readFile" => one(&tree::read(app, &id, &word("path")).await?),
        "git.symbol" => one(&tree::symbol(app, &arg(payload)?).await?),
        "git.stage" => {
            let p: GitStagePayload = arg(payload)?;
            one(&view::stage(app, &p.id, &p.paths).await?)
        }
        "git.unstage" => {
            let p: GitStagePayload = arg(payload)?;
            one(&view::unstage(app, &p.id, &p.paths).await?)
        }
        "git.discard" => one(&view::discard(app, &arg(payload)?).await?),
        "git.apply" => one(&view::apply(app, &arg(payload)?).await?),
        "git.commit" => one(&json!({"head": view::commit(app, &arg(payload)?).await?})),
        "git.stash" => one(&json!({"output": view::stash(app, &arg(payload)?).await?})),
        "git.reset" => one(&view::reset(app, &arg(payload)?).await?),

        "checkpoints.turns" => one(&checkpoints::turns(app, &task).await?),
        "checkpoints.turnDiff" => one(&checkpoints::turn_diff(app, &arg(payload)?).await?),
        "checkpoints.rewind" => {
            let message = payload["message_id"].as_i64().unwrap_or(0);
            one(&checkpoints::rewind(app, &task, message, is("conversation"), is("branch")).await?)
        }
        "checkpoints.cancelRewind" => one(&checkpoints::cancel_rewind(app, &task).await?),

        _ => Box::pin(super::host::call(app, session, name, payload)).await,
    }
}
