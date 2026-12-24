//! The thread that gets a project's folder ready for worktrees: a git repository with a commit.

use serde_json::json;

use super::queue::Outgoing;
use crate::app::App;
use crate::contract::types::{ConflictReason, NewTask, Task};
use crate::error::{Res, conflict};
use crate::platform::changes::Actor;
use crate::platform::lock::Lock;
use crate::platform::row::{Cols, Rows};
use crate::projects::repo as projects;
use crate::prompts::setup_thread::{SetupThreadFacts, setup_thread};
use crate::tasks::{self, repo};

pub async fn start(app: &App, id: &str, message: &str) -> Res<Task> {
    let made = {
        let _held = app.lock(Lock::Project, id).await;
        let (project, existing) = app.read(|t| {
            let project = projects::need(t, id)?;
            let existing = project.setup_task_id.as_deref().map_or(Ok(None), |s| repo::get(t, s))?;
            Ok((project, existing))
        })?;
        if let Some(existing) = existing {
            return Ok(existing);
        }
        if project.is_git && project.has_commits {
            return Err(conflict(ConflictReason::WorktreeMade, format!("{} is ready for worktrees already", project.repo_path)));
        }
        let input = NewTask {
            project_id: Some(id.into()),
            title: Some("Get the folder ready for worktrees".into()),
            description: Some(setup_thread(&SetupThreadFacts { repo_path: project.repo_path.clone(), is_git: project.is_git })),
            use_worktree: Some(Some(false)),
            ..NewTask::default()
        };
        let task = tasks::create(app, &input, &Actor::User).await?;
        app.tx(|t| {
            t.update("projects", id, &Cols::new().set("setup_task_id", &task.id))?;
            t.emit(json!({"type": "project", "project": projects::need(t, id)?}));
            Ok(())
        })?;
        task
    };
    super::send(app, &made.id, Outgoing::user(message.trim())).await
}
