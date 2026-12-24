//! Threads that haven't begun go by their profile's settings: when those change, they do too.

use super::{launch, run};
use crate::app::App;
use crate::contract::types::TaskType;
use crate::error::Res;
use crate::platform::changes::Actor;
use crate::platform::lock::Lock;
use crate::platform::time;
use crate::profiles::Moves;
use crate::tasks::{self, decide, repo};

async fn repick(app: &App, id: &str) -> Res<()> {
    let _held = app.lock(Lock::Task, id).await;
    app.tx(|t| {
        let Some(task) = repo::get(t, id)?.filter(|t| t.session_id.is_none() && !t.running) else { return Ok(()) };
        if run::has_active(t, id)? {
            return Ok(());
        }
        let Some(mut edit) = launch::thread_start(t, &task)?.filter(|e| e.task != task) else { return Ok(()) };
        let now = time::now();
        decide::derive(&task, &mut edit, &now, None);
        let after = repo::commit(t, id, &edit, &now)?;
        tasks::moved(t, &task, &after, &Actor::Board);
        Ok(())
    })
}

pub async fn run(app: &App, profile: &str, which: Moves) {
    let is_moved = |kind: Option<TaskType>| match kind {
        Some(TaskType::Assistant | TaskType::Routine) => which.assistant,
        Some(TaskType::Pens | TaskType::Pen) => which.threads,
        _ => false,
    };
    let found = app.read(|t| {
        let mut q = t.prepare_cached("SELECT id FROM tasks WHERE profile_id = ? AND project_id IS NULL AND kind = 'task' AND session_id IS NULL")?;
        let ids = q.query_map([profile], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        repo::many(t, &ids)
    });
    for task in found.unwrap_or_default().into_iter().filter(|t| is_moved(t.task_type)) {
        if let Err(e) = repick(app, &task.id).await {
            crate::warn!("runs", "task={} re-picking its config: {e}", task.id);
        }
    }
}
