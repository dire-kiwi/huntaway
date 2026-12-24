//! The scripts a project runs when a task moves to another column: one after another for each task.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use super::base::project_of;
use super::scripts;
use super::upstream::Note;
use super::worktrees::note;
use crate::app::App;
use crate::contract::types::{Project, Status, Task, TaskKind, WorktreeState};
use crate::error::Res;
use crate::platform::text::{cut, secs};

/// The changes that wait for the scripts of the task's earlier ones: a task is here while its scripts run.
#[derive(Default)]
pub struct Waiting(Mutex<HashMap<String, VecDeque<(Task, Status)>>>);

fn label(status: Status) -> &'static str {
    match status {
        Status::Backlog => "Backlog",
        Status::Todo => "To do",
        Status::InProgress => "In progress",
        Status::NeedsAttention => "Needs attention",
        Status::InReview => "In review",
        Status::ReadyForMerge => "Ready for merge",
        Status::Done => "Done",
    }
}

fn scripts_of(project: &Project, status: Status) -> Vec<(String, String)> {
    let all = serde_json::to_value(&project.status_scripts).unwrap_or_default();
    let own = all[status.as_str()].as_str().unwrap_or_default().to_owned();
    let mut out = vec![("Status script".to_owned(), project.status_script.clone()), (format!("{} script", label(status)), own)];
    out.retain(|(_, script)| !script.trim().is_empty());
    out
}

async fn run(app: &App, task: &Task, old: Status) -> Res<()> {
    let Some(project) = app.read(|t| project_of(t, task))? else { return Ok(()) };
    let own = task.worktree_path.as_deref().filter(|p| task.worktree_state == WorktreeState::Ready && Path::new(p).is_dir());
    let dir = own.map_or_else(|| app.config.expand(&project.repo_path), str::to_owned);
    let mut env = scripts::env(&project, task, own.unwrap_or_default(), task.branch.as_deref().unwrap_or_default()).to_vec();
    env.extend([
        ("IA_TASK_KEY", format!("{}-{}", project.key, task.number)),
        ("IA_TASK_TITLE", task.title.clone()),
        ("IA_OLD_STATUS", old.to_string()),
        ("IA_NEW_STATUS", task.status.to_string()),
        ("IA_RESOLUTION", task.resolution.map(|r| r.to_string()).unwrap_or_default()),
        ("IA_PR_URL", task.pr_url.clone().unwrap_or_default()),
    ]);
    let change = format!("{} → {}", label(old), label(task.status));
    for (name, script) in scripts_of(&project, task.status) {
        let said = match scripts::run(app, &script, &dir, &env, secs(300)).await {
            Ok(log) => Note::new("info", format!("{name} ran ({change})")).with(cut(log.trim(), 20_000)),
            Err(why) => Note::new("warning", format!("{name} failed ({change})")).with(why),
        };
        note(app, &task.id, &said);
    }
    Ok(())
}

/// A task moved: runs its project's scripts for that, after those of its earlier moves.
pub fn changed(app: &App, task: &Task, old: Status) -> Res<()> {
    if task.kind != TaskKind::Task || task.status == old {
        return Ok(());
    }
    if app.read(|t| project_of(t, task))?.is_none_or(|p| scripts_of(&p, task.status).is_empty()) {
        return Ok(());
    }
    {
        let mut all = app.status_scripts.0.lock().unwrap_or_else(PoisonError::into_inner);
        let is_running = all.contains_key(&task.id);
        all.entry(task.id.clone()).or_default().push_back((task.clone(), old));
        if is_running {
            return Ok(());
        }
    }
    let (app, id) = (app.clone(), task.id.clone());
    crate::app::spawn("status-scripts", async move {
        loop {
            let next = {
                let mut all = app.status_scripts.0.lock().unwrap_or_else(PoisonError::into_inner);
                let next = all.get_mut(&id).and_then(VecDeque::pop_front);
                if next.is_none() {
                    all.remove(&id);
                }
                next
            };
            let Some((task, old)) = next else { return Ok(()) };
            if let Err(e) = run(&app, &task, old).await {
                crate::error!("status-scripts", "task={id} its status script: {e}");
            }
        }
    });
    Ok(())
}
