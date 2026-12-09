//! What the assistant area registers with the areas whose crates sit below it but which can't call it
//! (apps/server/src/assistant/AssistantHooks.ts; docs/plan/06-server.md, Assistant):
//!
//! - [`Access`] for `RoutineHost` (automations): a routine's assistant (made if need be), its checked workspace, and
//!   `{{google}}`.
//! - [`Launcher`] for `AssistantLaunch` (runs): the assistant and its routine threads work in its workspace and are
//!   told its memory (and, before a later run's message, what changed in it since their conversation was told); the
//!   assistant's prompt run starts with its routines' unread reports, read once its agent has started.
//! - [`Turns`] for `TurnHooks` (runs): after a tool call or a turn of the assistant or a routine thread, the brief
//!   follows its files; a turn's end commits what changed in the workspace and, for the assistant's own turn (not a
//!   compaction's), publishes `assistant_reply`.

use std::sync::Arc;

use huntaway_flow::automations::Automations;
use huntaway_flow::automations::host::AssistantAccess;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::{Task, TaskType};
use huntaway_runs::hooks::TurnHook;
use huntaway_runs::launch::{AssistantLauncher, ReportsRun, WorkspaceRun};
use serde_json::json;

use super::brief::Brief;
use super::google::Google;
use super::memory::{MemoryRun, reason_of};
use super::{Assistant, is_assistant};

/// For routines.
pub struct Access {
    pub assistant: Arc<Assistant>,
    pub google: Arc<Google>,
}

impl AssistantAccess for Access {
    fn assistant(&self, profile: &str) -> Result<Task, String> {
        self.assistant.get_now(profile).map_err(|e| match &e {
            huntaway_board::Fail::Error(huntaway_protocol::errors::RpcError::Unavailable {
                reason,
                ..
            }) => reason.clone(),
            huntaway_board::Fail::Error(huntaway_protocol::errors::RpcError::NotFound {
                what,
                id,
            }) => format!("no {what} {id}"),
            other => reason_of(other),
        })
    }

    fn workspace(&self, assistant: &Task) -> Result<String, String> {
        self.assistant
            .memory
            .checked(assistant)
            .map_err(|e| format!("the assistant's workspace: {}", reason_of(&e)))
    }

    fn google(&self, profile: &str) -> Option<String> {
        Some(self.google.line(profile))
    }
}

/// For a launch.
pub struct Launcher {
    pub assistant: Arc<Assistant>,
    pub automations: Arc<Automations>,
}

impl AssistantLauncher for Launcher {
    fn workspace<'a>(
        &'a self,
        task: &'a Task,
        compact: bool,
        message: Option<&'a str>,
    ) -> huntaway_runs::output::BoxFuture<'a, Result<Option<WorkspaceRun>, String>> {
        Box::pin(async move {
            let refused =
                |e: huntaway_board::Fail| format!("the assistant's workspace: {}", reason_of(&e));
            let Some(owner) = self.assistant.whose_workspace(task).map_err(refused)? else {
                return Ok(None);
            };
            // Only in a workspace of its own: not one that's become a symlink, which could be another's.
            let dir = self.assistant.memory.checked(&owner).map_err(refused)?;
            let told = self
                .assistant
                .memory
                .for_run(
                    &owner,
                    Some(MemoryRun {
                        thread: task,
                        compact,
                        message,
                    }),
                )
                .await;
            let memory = self.assistant.memory.clone();
            let mark: Option<Box<dyn FnOnce() + Send>> = told.told.map(|(thread, t)| {
                Box::new(move || memory.mark_told(thread, t)) as Box<dyn FnOnce() + Send>
            });
            Ok(Some(WorkspaceRun {
                cwd: dir,
                memory: told.system,
                update: told.update,
                told: mark,
            }))
        })
    }

    fn reports(&self, task: &Task) -> Option<ReportsRun> {
        if !is_assistant(task) {
            return None;
        }
        let (preface, reports) = self.automations.unread_reports(&task.id)?;
        let automations = self.automations.clone();
        let id = task.id.clone();
        Some(ReportsRun {
            preface,
            started: Box::new(move || automations.mark_read(&id, &reports)),
        })
    }
}

/// After a tool call or a turn of the assistant or one of its routine threads.
pub struct Turns {
    pub brief: Arc<Brief>,
    pub events: Arc<Events>,
}

impl TurnHook for Turns {
    fn tool_done(&self, task: String) -> huntaway_runs::requests::BoxFuture {
        let brief = self.brief.clone();
        Box::pin(async move { brief.keep(&task, false) })
    }

    fn turn_ended(
        &self,
        task: String,
        compact: Option<bool>,
    ) -> huntaway_runs::requests::BoxFuture {
        let brief = self.brief.clone();
        let events = self.events.clone();
        Box::pin(async move {
            let assistant = &brief.assistant;
            let Ok(Some(t)) = assistant.task(&task) else {
                return;
            };
            let Ok(Some(owner)) = assistant.whose_workspace(&t) else {
                return;
            };
            brief.keep(&task, true);
            assistant.memory.turn_ended(&owner);
            if compact == Some(false) && t.task_type == Some(TaskType::Assistant) {
                events.emit(
                    "assistant_reply",
                    [
                        ("task_id".to_owned(), json!(t.id)),
                        ("profile_id".to_owned(), json!(t.profile_id)),
                    ],
                );
            }
        })
    }
}
