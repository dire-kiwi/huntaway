//! A project's setup thread (apps/server/src/runs/SetupThread.ts, HE-141): the task whose agent helps make the
//! project's folder a git repository with a commit, so its tasks can have worktrees. This makes the task (one, under
//! the project's lock) and records it as the project's `setup_task_id`; the server sends it the user's message.

use huntaway_platform::changes::Actor;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{ConflictReason, NewTask, Task};
use huntaway_protocol::errors::RpcError;
use huntaway_store::rows::project;

use super::{row, to_value};
use crate::{Areas, Fail, wire};

/// What the setup thread's agent is asked to do (prompts/setupThread.ts): its task's description.
pub fn setup_instructions(repo_path: &str, is_git: bool) -> String {
    let now = if !is_git {
        "It isn't a git repository yet."
    } else {
        "It's a git repository, but it has no commits yet (or the branch checked out has none)."
    };
    format!(
        "Huntaway runs each of this project's tasks in a git worktree of its own, on a branch of its own, so several agents can \
work on the project at once without getting in each other's way. For that, the project's folder `{repo_path}` has to be the top \
folder of a git repository, with a commit checked out for the tasks' branches to start from. {now} Until it is, the \
board shows this thread in place of the project's tasks.\n\n\
Help me get it ready:\n\n\
1. Look at what's in the folder and tell me briefly what you find. If it's inside another git repository (such as a \
home folder kept in git), say so, and ask me before making a repository of its own in it.\n\
2. If it isn't a repository yet, run `git init` there (with `main` as the branch, unless I say otherwise).\n\
3. Before the first commit, add a `.gitignore` for what shouldn't be committed, such as dependencies, build output, \
local environment files and secrets. Ask me when you're unsure whether something belongs in the repository.\n\
4. Make the first commit.\n\
5. Ask me whether to put the repository on GitHub (or another remote), and if I want to, set that up and push.\n\n\
Ask me before anything that's hard to undo, such as deleting or moving files, rewriting history or pushing. Once the \
repository has a commit, the board shows the project's tasks again, and new tasks get their own worktrees. End with \
a short summary of what you set up."
    )
}

impl Areas {
    /// The project's setup thread's task (`SetupThread.start` before its message): the one it has, as it is (`false`),
    /// or a new one with no worktree recorded as its `setup_task_id` (`true`, the `project` event emitted).
    /// `Conflict` (`worktree_made`) when the folder is ready for worktrees already.
    pub async fn projects_setup_task(&self, id: &str) -> Result<(Task, bool), Fail> {
        let _held = self.locks.lock(LockKey::Project(id.to_owned())).await;
        let p = self.db.read(|c| row(c, id))?;
        if let Some(t) = &p.setup_task_id
            && let Ok(task) = self.tasks_get_by_id(t)
        {
            return Ok((task, false));
        }
        if p.is_git && p.has_commits {
            return Err(Fail::Error(RpcError::Conflict {
                reason: ConflictReason::WorktreeMade,
                detail: format!("{} is ready for worktrees already", p.repo_path),
            }));
        }
        let input: NewTask = serde_json::from_value(serde_json::json!({
            "project_id": id,
            "title": "Get the folder ready for worktrees",
            "description": setup_instructions(&p.repo_path, p.is_git),
            "use_worktree": false,
        }))
        .map_err(|e| Fail::Defect(format!("a setup thread's task that doesn't decode: {e}")))?;
        let task = self.tasks_create(&input, &Actor::User).await?;
        self.db.tx(|tx| {
            let mut now = row(tx, id)?;
            now.setup_task_id = Some(task.id.clone());
            project::update(tx, &now)?;
            let after = wire::wire_project(&row(tx, id)?)?;
            tx.emit("project", [("project".into(), to_value(&after)?)]);
            Ok::<_, Fail>(())
        })?;
        Ok((task, true))
    }
}
