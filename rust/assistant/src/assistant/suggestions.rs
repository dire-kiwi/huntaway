//! The assistant's suggestions cards, picked on (HE-61; apps/server/src/assistant/Suggestions.ts `act`): a row of a
//! card `suggest_task_actions` put in the thread (huntaway-mcp posts it) is settled from its own buttons, whenever the
//! user gets to it. Picking one does what the board's own button does, as the user, and marks the row; the agent isn't
//! told. One pick on a thread's cards at a time.

use std::sync::Arc;

use huntaway_board::Fail;
use huntaway_platform::changes::Actor;
use huntaway_platform::keyed_lock::LockKey;
use huntaway_protocol::contracts::{
    SUGGESTIONS_CODE, SuggestionAction, SuggestionChoice, SuggestionOutcome, TaskPatch,
    TaskSuggestion, TaskSuggestions,
};
use huntaway_protocol::errors::{ConflictReason, RpcError};
use huntaway_protocol::thread::Item;
use serde_json::{Value, json};

use super::Assistant;

fn not_found(item: &str, index: i64) -> Fail {
    Fail::Error(RpcError::not_found("suggestion", format!("{item}#{index}")))
}

fn choice_str(c: &SuggestionChoice) -> String {
    serde_json::to_value(c)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Why a row can't take `choice`, if it can't: it's settled already (`Conflict`), or the row doesn't offer it.
pub fn refusal(row: &TaskSuggestion, choice: &SuggestionChoice) -> Option<Fail> {
    if row.outcome.is_some() {
        return Some(Fail::Error(RpcError::Conflict {
            reason: ConflictReason::NotPending,
            detail: format!("the suggestion for {} has been settled already", row.key),
        }));
    }
    match choice {
        SuggestionChoice::SuggestionAction(a) if !row.actions.contains(a) => {
            Some(Fail::Error(RpcError::invalid(
                "choice",
                format!(
                    "the suggestion for {} doesn't offer {}",
                    row.key,
                    choice_str(choice)
                ),
            )))
        }
        _ => None,
    }
}

/// Told a task's id and the column a pick is about to move it to.
pub type BeforeMove = Box<dyn Fn(&str, &str) + Send + Sync>;

pub struct Suggestions {
    pub assistant: Arc<Assistant>,
    pub threads: Arc<huntaway_threads::threads::Threads>,
    /// Told of a move first, to note it as the user's own (push doesn't tell them of it).
    pub before_move: BeforeMove,
}

impl Suggestions {
    fn card_of(&self, thread: &str, item: &str, index: i64) -> Result<TaskSuggestions, Fail> {
        let entry = self
            .assistant
            .db
            .read(|c| huntaway_threads::store::item(c, thread, item))
            .map_err(|e| Fail::Defect(e.to_string()))?;
        let card = match entry.map(|e| e.item) {
            Some(Item::Notice(n)) if n.code.as_deref() == Some(SUGGESTIONS_CODE) => n
                .metadata
                .and_then(|m| serde_json::to_value(m).ok())
                .and_then(|v| serde_json::from_value::<TaskSuggestions>(v).ok()),
            _ => None,
        };
        card.ok_or_else(|| not_found(item, index))
    }

    /// Does `choice` with the row's task, as `by`; the outcome to mark it with.
    async fn apply(
        &self,
        row: &TaskSuggestion,
        choice: &SuggestionChoice,
        by: &Actor,
        todos_override: bool,
    ) -> Result<SuggestionOutcome, Fail> {
        let areas = &self.assistant.areas;
        let mut outcome = SuggestionOutcome {
            choice: choice.clone(),
            at: huntaway_board::now(),
            remind_at: None,
        };
        let SuggestionChoice::SuggestionAction(action) = choice else {
            return Ok(outcome);
        };
        let moved = |status: &str, resolution: Option<&str>| -> Result<TaskPatch, Fail> {
            let mut p = json!({ "status": status });
            if let Some(r) = resolution {
                p["resolution"] = json!(r);
            }
            if todos_override {
                p["todos_override"] = Value::Bool(true);
            }
            let patch = serde_json::from_value(p).map_err(|e| Fail::Defect(e.to_string()))?;
            (self.before_move)(&row.task_id, status);
            Ok(patch)
        };
        match action {
            SuggestionAction::Done => {
                areas
                    .tasks_update(&row.task_id, &moved("done", Some("done"))?, by)
                    .await?;
            }
            SuggestionAction::WontFix => {
                areas
                    .tasks_update(&row.task_id, &moved("done", Some("wont_fix"))?, by)
                    .await?;
            }
            SuggestionAction::Merge => {
                areas
                    .tasks_update(&row.task_id, &moved("ready_for_merge", None)?, by)
                    .await?;
            }
            SuggestionAction::Backlog => {
                areas
                    .tasks_update(&row.task_id, &moved("backlog", None)?, by)
                    .await?;
            }
            SuggestionAction::Remind => {
                // A delay counts from now, when the user picked it.
                let given = row.remind_at.clone().unwrap_or_default();
                let when = huntaway_board::tasks::reminders::reminder_time(
                    &given,
                    chrono::Utc::now(),
                    &chrono::Local,
                )
                .filter(|w| !w.is_empty());
                let Some(when) = when else {
                    return Err(Fail::Error(RpcError::invalid(
                        "remind_at",
                        format!("can't read the reminder's time \"{given}\""),
                    )));
                };
                let patch: TaskPatch =
                    serde_json::from_value(json!({ "remind_at": when, "reminder": row.reason }))
                        .map_err(|e| Fail::Defect(e.to_string()))?;
                areas.tasks_update(&row.task_id, &patch, by).await?;
                outcome.remind_at = Some(when);
            }
            SuggestionAction::Start => {
                self.assistant.sender()?.user(&row.task_id, "").await?;
            }
            SuggestionAction::Message => {
                let text = row.message.clone().unwrap_or_default();
                self.assistant.sender()?.user(&row.task_id, &text).await?;
            }
            SuggestionAction::Delete => {
                // `TaskDeletion`: its agent stopped and its worktree removed first.
                areas.delete_task(&row.task_id, false, by).await?;
            }
        }
        Ok(outcome)
    }

    /// Row `index` of card `item` in `thread`: does `choice` with its task, as `by`, and marks the row settled. Only the
    /// first pick counts; one that fails leaves the row as it was.
    pub async fn act(
        &self,
        thread: &str,
        item: &str,
        index: i64,
        choice: &SuggestionChoice,
        by: &Actor,
        todos_override: bool,
    ) -> Result<(), Fail> {
        // A thread that isn't there has no card either.
        let _held = self
            .assistant
            .areas
            .locks
            .lock(LockKey::Suggestions(thread.to_owned()))
            .await;
        let mut card = self.card_of(thread, item, index)?;
        let Some(row) = usize::try_from(index)
            .ok()
            .and_then(|i| card.suggestions.get(i))
            .cloned()
        else {
            return Err(not_found(item, index));
        };
        if let Some(refused) = refusal(&row, choice) {
            return Err(refused);
        }
        let outcome = self.apply(&row, choice, by, todos_override).await?;
        card.suggestions[index as usize].outcome = Some(outcome);
        let mut patch = indexmap::IndexMap::new();
        patch.insert(
            "metadata".to_owned(),
            serde_json::to_value(&card).map_err(|e| Fail::Defect(e.to_string()))?,
        );
        self.threads
            .update_item(thread, item, patch)
            .map_err(|e| Fail::Defect(e.to_string()))
    }
}
