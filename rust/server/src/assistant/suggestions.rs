//! What an assistant suggests doing with tasks: a card in its thread, whose buttons the board does.

use std::collections::HashSet;

use jiff::tz::TimeZone;
use serde_json::json;

use crate::app::App;
use crate::contract::types::*;
use crate::error::{Res, conflict, invalid, not_found};
use crate::permissions::questions;
use crate::platform::changes::Actor;
use crate::platform::db::Tx;
use crate::platform::lock::Lock;
use crate::platform::text::some;
use crate::platform::time;
use crate::tasks::reminders;
use crate::threads::{self, store};
use crate::{push, runs, tasks};

pub const CODE: &str = "task_suggestions";
const MAX_ACTIONS: usize = 4;
const MAX_REASON: usize = 500;
const MAX_MESSAGE: usize = 4000;
const MAX_TITLE: usize = 200;
const DEFAULT_REMIND: &str = "1d";

fn too_long(text: &str, max: usize) -> bool {
    text.encode_utf16().count() > max
}

/// A suggestion as the card has it, from how the assistant gives it.
pub fn row(given: TaskSuggestion, now: i64) -> Result<TaskSuggestion, String> {
    let at = format!("the suggestion for {}", given.key);
    let reason = some(&given.reason).ok_or_else(|| format!("{at} needs a reason"))?;
    if too_long(&reason, MAX_REASON) {
        return Err(format!("{at}: its reason is longer than {MAX_REASON} characters"));
    }
    let offers = |a: SuggestionAction| given.actions.contains(&a);
    let different: HashSet<&str> = given.actions.iter().map(|a| a.as_str()).collect();
    match given.actions.len() {
        0 => return Err(format!("{at} needs at least one action")),
        n if n > MAX_ACTIONS => return Err(format!("{at} offers more than {MAX_ACTIONS} actions")),
        n if different.len() < n => return Err(format!("{at} offers an action twice")),
        _ => {}
    }
    let message = given.message.as_deref().and_then(some);
    if offers(SuggestionAction::Message) && message.is_none() {
        return Err(format!("{at} offers message: give the message to send"));
    }
    if message.as_ref().is_some_and(|m| too_long(m, MAX_MESSAGE)) {
        return Err(format!("{at}: its message is longer than {MAX_MESSAGE} characters"));
    }
    let remind = given.remind_at.as_deref().and_then(some);
    if offers(SuggestionAction::Remind) && remind.as_ref().is_some_and(|r| reminders::time_of(r, now, &TimeZone::system()).is_none()) {
        return Err(format!("{at}: remind_at must be a delay like 2h, 3d or 1w, or a date like 2026-05-01 (09:00 in the host's time zone)"));
    }
    let remind_at = offers(SuggestionAction::Remind).then(|| remind.unwrap_or_else(|| DEFAULT_REMIND.into()));
    let message = message.filter(|_| offers(SuggestionAction::Message));
    Ok(TaskSuggestion { reason, remind_at, message, outcome: None, ..given })
}
pub fn title(given: Option<&str>) -> String {
    given.and_then(some).map_or_else(|| "Tasks to tidy up".into(), |t| crate::platform::text::head(&t, MAX_TITLE).to_owned())
}

pub fn post(t: &Tx<'_>, thread: &str, card: &TaskSuggestions) -> Res<String> {
    let n = card.suggestions.len();
    let (tasks, keys) = (if n == 1 { "1 task".into() } else { format!("{n} tasks") }, card.suggestions.iter().map(|s| s.key.as_str()));
    let said = format!("{}: the assistant suggests what to do with {tasks} ({}). Open the board to pick.", card.title, keys.collect::<Vec<_>>().join(", "));
    threads::card(t, thread, CODE, &said, json!(card))
}

async fn apply(app: &App, row: &TaskSuggestion, choice: SuggestionChoice, by: Actor, todos_override: bool) -> Res<SuggestionOutcome> {
    let id = &row.task_id;
    let mut outcome = SuggestionOutcome { choice, at: time::now(), remind_at: None };
    let to = |status: Status, resolution: Option<Resolution>| TaskPatch {
        status: Some(status),
        resolution: resolution.map(Some),
        todos_override: todos_override.then_some(true),
        ..TaskPatch::default()
    };
    let patch = match choice {
        SuggestionChoice::Done => to(Status::Done, Some(Resolution::Done)),
        SuggestionChoice::WontFix => to(Status::Done, Some(Resolution::WontFix)),
        SuggestionChoice::Merge => to(Status::ReadyForMerge, None),
        SuggestionChoice::Backlog => to(Status::Backlog, None),
        SuggestionChoice::Remind => {
            let given = row.remind_at.as_deref().unwrap_or_default();
            let at = reminders::time_of(given, time::now_ms(), &TimeZone::system()).filter(|at| !at.is_empty());
            let at = at.ok_or_else(|| invalid("remind_at", format!("can't read the reminder's time \"{given}\"")))?;
            outcome.remind_at = Some(at.clone());
            TaskPatch { remind_at: Some(Some(at)), reminder: Some(Some(row.reason.clone())), ..TaskPatch::default() }
        }
        SuggestionChoice::Start | SuggestionChoice::Message => {
            let message = row.message.as_deref().filter(|_| choice == SuggestionChoice::Message).unwrap_or_default();
            questions::send(app, id, message, false).await?;
            return Ok(outcome);
        }
        SuggestionChoice::Delete => {
            runs::deletion::delete(app, id, false, by).await?;
            return Ok(outcome);
        }
        SuggestionChoice::Keep => return Ok(outcome),
    };
    if let Some(status) = patch.status {
        push::note_move(app, id, status);
    }
    tasks::update(app, id, &patch, &by).await?;
    Ok(outcome)
}

/// Does what the user picked of a card, once.
pub async fn act(app: &App, thread: &str, item: &str, index: usize, choice: SuggestionChoice, by: Actor, todos_override: bool) -> Res<()> {
    let _held = app.lock(Lock::Suggestions, thread).await;
    let gone = || not_found("suggestion", &format!("{item}#{index}"));
    let read = app.read(|t| store::item(t, thread, item))?.map(|e| e.item).filter(|i| i["type"] == "notice" && i["code"] == CODE);
    let mut card: TaskSuggestions = read.and_then(|mut i| serde_json::from_value(i["metadata"].take()).ok()).ok_or_else(gone)?;
    let row = card.suggestions.get(index).ok_or_else(gone)?;
    if row.outcome.is_some() {
        return Err(conflict(ConflictReason::NotPending, format!("the suggestion for {} has been settled already", row.key)));
    }
    if choice != SuggestionChoice::Keep && !row.actions.iter().any(|a| a.as_str() == choice.as_str()) {
        return Err(invalid("choice", format!("the suggestion for {} doesn't offer {choice}", row.key)));
    }
    let outcome = apply(app, row, choice, by, todos_override).await?;
    card.suggestions[index].outcome = Some(outcome);
    app.tx(|t| threads::update_item(t, thread, item, json!({"metadata": card})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::testing::board;
    use serde_json::Value;

    fn given(actions: &[SuggestionAction]) -> TaskSuggestion {
        TaskSuggestion {
            task_id: "t".into(),
            key: "S-1".into(),
            title: "A task".into(),
            reason: " Old ".into(),
            actions: actions.to_vec(),
            ..TaskSuggestion::default()
        }
    }

    #[test]
    fn a_suggestion_says_what_it_needs() {
        use SuggestionAction as A;
        let made = row(TaskSuggestion { message: Some("unused".into()), ..given(&[A::Remind]) }, 0).unwrap();
        assert_eq!((made.reason.as_str(), made.remind_at.as_deref(), made.message), ("Old", Some("1d"), None));
        assert!(row(given(&[]), 0).is_err());
        assert!(row(given(&[A::Done, A::Done]), 0).unwrap_err().ends_with("offers an action twice"));
        assert!(row(given(&[A::Message]), 0).unwrap_err().contains("give the message"));
        assert!(row(TaskSuggestion { remind_at: Some("soon".into()), ..given(&[A::Remind]) }, 0).unwrap_err().contains("remind_at"));
    }

    #[tokio::test]
    async fn what_the_user_picks_is_done_once() {
        let board = board().await;
        board.thread("a");
        board.thread("t");
        let card = TaskSuggestions { title: title(None), suggestions: vec![row(given(&[SuggestionAction::Remind]), 0).unwrap()] };
        let item = board.tx(|t| post(t, "a", &card)).unwrap();
        let pick = async |choice| act(&board, "a", &item, 0, choice, Actor::User, false).await;
        assert!(matches!(pick(SuggestionChoice::Done).await, Err(Error::Invalid { .. })));
        pick(SuggestionChoice::Remind).await.unwrap();
        let task = tasks::get(&board, "t").unwrap();
        assert_eq!(task.reminder.as_deref(), Some("Old"));
        assert!(task.remind_at.is_some());
        let shown: Value = board.read(|t| Ok(store::item(t, "a", &item)?.unwrap().item)).unwrap();
        assert_eq!(shown["metadata"]["suggestions"][0]["outcome"]["choice"], "remind");
        assert!(matches!(pick(SuggestionChoice::Keep).await, Err(Error::Conflict { reason: ConflictReason::NotPending, .. })));
        assert!(matches!(act(&board, "a", "no", 0, SuggestionChoice::Keep, Actor::User, false).await, Err(Error::NotFound { .. })));
    }
}
