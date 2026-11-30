//! `TaskDeletion` (apps/server/src/runs/TaskDeletion.ts): where a task's deletion is put together, the one place the
//! user's `tasks.delete`, an agent's approved `delete_task`, a suggestion's Delete, a learning subject's removal, a
//! routine thread's pruning and the reactor's stack threads all reach (through [`huntaway_board::Areas::delete_task`],
//! which [`register`] points here).
//!
//! In order (docs/plan/06-server.md, Tasks): its agent and its reviewers' stop and their queues go; its stack's thread
//! and the levels on it are read; its worktree is torn down forced, once a setup under way is done (its branch deleted
//! with `delete_branch`), and the tasks stacked on it keep going where it went (`Worktrees::for_deletion`); the stack's
//! thread goes where its stack will have a home (its run stopped when it has none and goes with the row); then
//! `Areas::tasks_delete` puts right what pointed at it and drops the row. What follows the row's going (prompts
//! expiring, its temp folder, its terminals, its skills folders) is the reactor's and the folder cleanup's.

use std::sync::{Arc, Weak};

use futures_util::future::BoxFuture;
use huntaway_board::Fail;
use huntaway_board::areas::TaskDeletion;
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{TaskKind, TaskType};

use crate::rpc::Server;

/// Deletes task `id` as `TaskDeletion.delete` does (see the module's documentation).
pub async fn delete(
    server: &Server,
    id: &str,
    delete_branch: bool,
    by: &Actor,
) -> Result<(), Fail> {
    let areas = &server.areas;
    let task = areas.tasks_get_by_id(id)?;
    // The profile's assistant lasts (`tasks_delete` refuses it): its agent isn't stopped for nothing.
    if task.kind == TaskKind::Task && task.task_type == Some(TaskType::Assistant) {
        return areas.tasks_delete(id, delete_branch, by).await;
    }
    // Its run is stopped at once and its queue dropped, and its reviewers', who work in its worktree.
    let reviews = server
        .db
        .read(|c| huntaway_board::tasks::repo::review_threads(c, id))
        .unwrap_or_default();
    if let Some(runs) = server.runs() {
        let _ = runs.runs.abort(id).await;
        for r in &reviews {
            let _ = runs.runs.abort(&r.id).await;
        }
    }
    // HE-105: its stack's thread, and the levels on it, read before `for_deletion` (which unstacks the levels on a
    // merged task).
    let stack = server
        .flow()
        .and_then(|f| match f.stack_threads.before_delete(&task) {
            Ok(facts) => Some(facts),
            Err(e) => {
                tracing::warn!(
                    module = "tasks",
                    "task={id} reading its stack's thread: {e:?}"
                );
                None
            }
        });
    let row = server
        .db
        .read(|c| huntaway_store::rows::task::get(c, id))
        .ok()
        .flatten();
    if let Some(row) = row {
        server
            .git()
            .worktrees
            .for_deletion(&row, delete_branch)
            .await;
    }
    // Then, on the rows as they'll be without it, the thread goes where its stack will have a home. With none, under
    // the task, it goes with the row, its run stopped first.
    if let (Some(flow), Some(stack)) = (server.flow(), &stack) {
        match flow.stack_threads.rehome(&task, stack).await {
            Ok(Some(homeless)) => {
                if let Some(runs) = server.runs() {
                    let _ = runs.runs.abort(&homeless).await;
                }
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(
                module = "tasks",
                "task={id} rehoming its stack's thread: {e:?}"
            ),
        }
    }
    areas.tasks_delete(id, delete_branch, by).await
}

/// The server's `TaskDeletion`, as the board's areas reach it.
struct ServerDeletion(Weak<Server>);

impl TaskDeletion for ServerDeletion {
    fn delete<'a>(
        &'a self,
        id: &'a str,
        delete_branch: bool,
        by: &'a Actor,
    ) -> BoxFuture<'a, Result<(), Fail>> {
        Box::pin(async move {
            match self.0.upgrade() {
                Some(server) => delete(&server, id, delete_branch, by).await,
                // The server is going.
                None => Err(Fail::Defect("the server is shutting down".into())),
            }
        })
    }
}

/// Points the board's `Areas::delete_task` at this server's `TaskDeletion`. Each composition root calls it once the
/// server is built.
pub fn register(server: &Arc<Server>) {
    server
        .areas
        .register_task_deletion(Arc::new(ServerDeletion(Arc::downgrade(server))));
}
