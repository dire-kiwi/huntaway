//! What else goes on when an agent used a tool or ended its turn: an assistant's brief and memory are kept.

use serde_json::json;

use crate::app::App;
use crate::assistant::{brief, memory, whose_workspace};
use crate::contract::types::{Task, TaskType};
use crate::error::Res;
use crate::tasks::repo;
use crate::warn;

fn of_assistants(app: &App, id: &str) -> Res<Option<Task>> {
    let task = app.read(|t| repo::get(t, id))?;
    Ok(task.filter(|t| matches!(t.task_type, Some(TaskType::Assistant | TaskType::Routine))))
}

pub fn tool_done(app: &App, id: &str) {
    let kept = of_assistants(app, id).and_then(|t| t.map_or(Ok(()), |t| brief::keep(app, &t, false)));
    if let Err(e) = kept {
        warn!("assistant", "task={id} keeping the brief: {e}");
    }
}

pub fn turn_ended(app: &App, id: &str, compact: bool) {
    let ended = || -> Res<()> {
        let Some(task) = of_assistants(app, id)? else { return Ok(()) };
        let Some(owner) = app.read(|t| whose_workspace(t, &task))? else { return Ok(()) };
        if let Err(e) = brief::keep(app, &task, true) {
            warn!("assistant", "task={id} keeping the brief: {e}");
        }
        memory::turn_ended(app, &owner);
        if !compact && task.task_type == Some(TaskType::Assistant) {
            app.tx(|t| {
                t.emit(json!({"type": "assistant_reply", "task_id": task.id, "profile_id": task.profile_id}));
                Ok(())
            })?;
        }
        Ok(())
    };
    if let Err(e) = ended() {
        warn!("assistant", "task={id} after its turn: {e}");
    }
}
