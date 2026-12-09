//! A project's status scripts (apps/server/src/git/StatusScripts.ts; inventory 04, section 2.5): its status script runs
//! with bash whenever one of its tasks moves to another column, and each column's script whenever a task moves into
//! that column, whatever moved it (the user, its agent, a review, a merge). They run in the background in the task's
//! worktree (the repository when the task has none), and a task's scripts run one at a time in the order its status
//! changed, the status script before the column's. Their output goes in the task's thread.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_protocol::contracts::{Status, Task, TaskKind, WorktreeState};
use huntaway_store::rows::project::ProjectRow;
use tokio::sync::watch;

use crate::board::{Board, Level, Reads};
use crate::git::Env;
use crate::paths::{expand_home, truncate};
use crate::worktree::scripts::{run_script, script_env};

/// How long a status script may run before it's stopped.
const LIMIT: Duration = Duration::from_secs(5 * 60);

/// A status's column name on the board.
pub fn label(status: Status) -> &'static str {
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

/// The scripts to run when a task moves to `status`, each with its name for the thread: the project's status script,
/// then the column's.
pub fn status_scripts(project: &ProjectRow, status: Status) -> Vec<(String, String)> {
    let mut out = vec![("Status script".to_owned(), project.status_script.clone())];
    if let Some(serde_json::Value::String(column)) = project.status_scripts.get(status.as_str()) {
        out.push((format!("{} script", label(status)), column.clone()));
    }
    out.retain(|(_, s)| !s.trim().is_empty());
    out
}

/// A status change whose scripts haven't run yet: the task right after it, and the status it left.
struct Change {
    task: Task,
    old: Status,
}

pub struct StatusScripts {
    reads: Reads,
    board: Arc<dyn Board>,
    home: String,
    agent_env: Env,
    /// Each task's queue of changes whose scripts haven't run yet, while it has any (its runner is going).
    queues: Mutex<HashMap<String, VecDeque<Change>>>,
    /// How many runners are going.
    runners: watch::Sender<usize>,
}

impl StatusScripts {
    pub fn new(
        reads: Reads,
        board: Arc<dyn Board>,
        home: impl Into<String>,
        agent_env: Env,
    ) -> Arc<StatusScripts> {
        Arc::new(StatusScripts {
            reads,
            board,
            home: home.into(),
            agent_env,
            queues: Mutex::new(HashMap::new()),
            runners: watch::Sender::new(0),
        })
    }

    fn project_of(&self, task: &Task) -> Option<ProjectRow> {
        self.reads.project(task.project_id.as_deref()?)
    }

    async fn run(&self, Change { task, old }: Change) {
        // The scripts as they are now, in case they changed since.
        let Some(project) = self.project_of(&task) else {
            return;
        };
        let list = status_scripts(&project, task.status);
        if list.is_empty() {
            return;
        }
        let wt = match (&task.worktree_path, task.worktree_state) {
            (Some(p), WorktreeState::Ready) if Path::new(p).is_dir() => Some(p.clone()),
            _ => None,
        };
        let dir = wt
            .clone()
            .unwrap_or_else(|| expand_home(&project.repo_path, &self.home));
        // The setup script's variables (with an empty IA_WORKTREE_PATH when the task has no worktree), and the change.
        let mut env = script_env(
            &project,
            &task.id,
            task.number,
            wt.as_deref().unwrap_or(""),
            task.branch.as_deref().unwrap_or(""),
        );
        env.extend([
            (
                "IA_TASK_KEY".into(),
                format!("{}-{}", project.key, task.number),
            ),
            ("IA_TASK_TITLE".into(), task.title.clone()),
            ("IA_OLD_STATUS".into(), old.as_str().into()),
            ("IA_NEW_STATUS".into(), task.status.as_str().into()),
            (
                "IA_RESOLUTION".into(),
                task.resolution.map(|r| r.as_str()).unwrap_or("").into(),
            ),
            ("IA_PR_URL".into(), task.pr_url.clone().unwrap_or_default()),
        ]);
        let change = format!("{} → {}", label(old), label(task.status));
        for (name, script) in list {
            match run_script(&self.agent_env, &script, &dir, &env, LIMIT).await {
                Ok(log) => {
                    let log = log.trim();
                    let detail = (!log.is_empty()).then(|| truncate(log, 20000));
                    self.board.notice(
                        &task.id,
                        Level::Info,
                        &format!("{name} ran ({change})"),
                        detail.as_deref(),
                    );
                }
                Err(e) => self.board.notice(
                    &task.id,
                    Level::Warning,
                    &format!("{name} failed ({change})"),
                    Some(&e.reason),
                ),
            }
        }
    }

    /// Run a task's queued scripts until there are none left.
    async fn drain(self: Arc<Self>, id: String) {
        loop {
            let next = {
                let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
                let next = queues.get_mut(&id).and_then(VecDeque::pop_front);
                if next.is_none() {
                    queues.remove(&id);
                }
                next
            };
            let Some(next) = next else { break };
            self.run(next).await;
        }
        self.runners.send_modify(|n| *n -= 1);
    }

    /// Task `task` (as it is right after the change) moved from `old`: queue its project's scripts for it. Returns at
    /// once; the scripts run in the background, a task's in the order its changes were queued. Only for a `kind=task`.
    pub fn changed(self: &Arc<Self>, task: Task, old: Status) {
        if task.kind != TaskKind::Task || task.status == old {
            return;
        }
        let Some(project) = self.project_of(&task) else {
            return;
        };
        if status_scripts(&project, task.status).is_empty() {
            return;
        }
        let id = task.id.clone();
        let start = {
            let mut queues = self.queues.lock().unwrap_or_else(|e| e.into_inner());
            let start = !queues.contains_key(&id);
            queues
                .entry(id.clone())
                .or_default()
                .push_back(Change { task, old });
            start
        };
        if start {
            self.runners.send_modify(|n| *n += 1);
            tokio::spawn(self.clone().drain(id));
        }
    }

    /// Waits until every queued script has run: what tests wait on.
    pub async fn idle(&self) {
        let mut rx = self.runners.subscribe();
        let _ = rx.wait_for(|n| *n == 0).await;
    }
}
