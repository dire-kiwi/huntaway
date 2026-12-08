//! `suggest_task_actions` (mcp/tools/suggestions.ts, with assistant/suggestionText.ts and `Suggestions.post`; HE-61):
//! the assistant, or a routine's thread under it, puts a list of tasks and what it suggests doing with each as a card
//! in the assistant's thread. Picking on a row (`Suggestions.act`) is the assistant area's (huntaway-assistant's
//! `assistant::suggestions`).

use std::sync::Arc;

use huntaway_board::tasks::reminders::reminder_time;
use huntaway_protocol::contracts::ThreadMetadata;
use serde_json::{Value, json};

use super::common::str_arg;
use super::tracking::owner;
use super::{Board, tool};
use crate::servers::RegisteredTool;
use crate::tool::ToolError;

pub const NOT_THE_ASSISTANT: &str = "suggest_task_actions is the profile's assistant's: only it and its routines' threads can use it.";
pub const MAX_REASON: usize = 500;
pub const MAX_MESSAGE: usize = 4000;
pub const MAX_TITLE: usize = 200;
pub const DEFAULT_TITLE: &str = "Tasks to tidy up";
pub const DEFAULT_REMIND: &str = "1d";
pub const SUGGESTIONS_CODE: &str = "task_suggestions";

pub const POSTED: &str = "The board shows your suggestions as a card in the assistant's thread; the user picks on each task when they're ready, and the board does it. You aren't told what they pick. End your turn now with a short summary of what you suggested.";

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn trim(s: &str) -> &str {
    huntaway_prompts::js::trim(s)
}

/// A row as the assistant gave it, its task found.
pub struct NewSuggestion<'a> {
    pub task_id: &'a str,
    pub key: &'a str,
    pub title: &'a str,
    pub reason: &'a str,
    pub actions: Vec<String>,
    pub remind_at: Option<&'a str>,
    pub message: Option<&'a str>,
}

/// The row for what the assistant gave, or why it's wrong (`suggestionRow`).
pub fn suggestion_row(s: &NewSuggestion<'_>) -> Result<Value, String> {
    let at = format!("the suggestion for {}", s.key);
    let reason = trim(s.reason);
    if reason.is_empty() {
        return Err(format!("{at} needs a reason"));
    }
    if js_len(reason) > MAX_REASON {
        return Err(format!(
            "{at}: its reason is longer than {MAX_REASON} characters"
        ));
    }
    if s.actions.is_empty() {
        return Err(format!("{at} needs at least one action"));
    }
    if s.actions.len() > 4 {
        return Err(format!("{at} offers more than 4 actions"));
    }
    let mut seen: Vec<&str> = vec![];
    for a in &s.actions {
        if seen.contains(&a.as_str()) {
            return Err(format!("{at} offers an action twice"));
        }
        seen.push(a);
    }
    let has = |a: &str| s.actions.iter().any(|x| x == a);
    let message = trim(s.message.unwrap_or(""));
    if has("message") && message.is_empty() {
        return Err(format!("{at} offers message: give the message to send"));
    }
    if js_len(message) > MAX_MESSAGE {
        return Err(format!(
            "{at}: its message is longer than {MAX_MESSAGE} characters"
        ));
    }
    let remind = trim(s.remind_at.unwrap_or(""));
    if has("remind")
        && !remind.is_empty()
        && reminder_time(remind, chrono::Utc::now(), &chrono::Local).is_none()
    {
        return Err(format!(
            "{at}: remind_at must be a delay like 2h, 3d or 1w, or a date like 2026-05-01 (09:00 in the host's time zone)"
        ));
    }
    Ok(json!({
        "task_id": s.task_id,
        "key": s.key,
        "title": s.title,
        "reason": reason,
        "actions": s.actions,
        "remind_at": if has("remind") { json!(if remind.is_empty() { DEFAULT_REMIND } else { remind }) } else { Value::Null },
        "message": if has("message") { json!(message) } else { Value::Null },
        "outcome": null,
    }))
}

/// The card's heading (`cardTitle`).
pub fn card_title(title: Option<&str>) -> String {
    let t = trim(title.unwrap_or(""));
    if t.is_empty() {
        return DEFAULT_TITLE.into();
    }
    // `slice(0, MAX_TITLE)`: UTF-16 units.
    let units: Vec<u16> = t.encode_utf16().take(MAX_TITLE).collect();
    String::from_utf16_lossy(&units)
}

/// What the card's notice says, for a client that doesn't draw the card (`cardText`).
pub fn card_text(title: &str, keys: &[String]) -> String {
    let n = keys.len();
    format!(
        "{title}: the assistant suggests what to do with {} ({}). Open the board to pick.",
        if n == 1 {
            "1 task".to_owned()
        } else {
            format!("{n} tasks")
        },
        keys.join(", ")
    )
}

pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![tool(
        board,
        "suggest_task_actions",
        false,
        |b, args, caller| async move {
            let (_, t) = b.own_thread(&caller, "suggest_task_actions")?;
            let parent = match &t.parent_id {
                Some(p) => {
                    b.db.read(|c| huntaway_board::tasks::repo::get(c, p))
                        .map_err(super::common::told)?
                }
                None => None,
            };
            let Some(assistant) = owner(&t, parent.as_ref()) else {
                return Err(ToolError::other(NOT_THE_ASSISTANT));
            };
            let mut rows: Vec<Value> = vec![];
            let mut keys: Vec<String> = vec![];
            let empty = vec![];
            for s in args
                .get("suggestions")
                .and_then(Value::as_array)
                .unwrap_or(&empty)
            {
                let given = s.get("task").and_then(Value::as_str).unwrap_or("");
                let found = b.reach.task(&caller, trim(given), None).map_err(|e| {
                    ToolError::other(if e.not_found {
                        format!("task {given}: not on a board on this host you can use (suggestions are for this host's tasks)")
                    } else {
                        format!("task {given}: {}", e.message)
                    })
                })?;
                if rows.iter().any(|r| r["task_id"] == json!(found.id)) {
                    return Err(ToolError::other(format!(
                        "task {given} is suggested twice: give it one row"
                    )));
                }
                let board = b.reach.profile(&found.profile_id)?;
                let key = match board {
                    Some(p) if caller.profile.id.as_deref() != Some(p.id.as_str()) => {
                        format!("{}:{}", p.name, found.key)
                    }
                    _ => found.key.clone(),
                };
                let actions: Vec<String> = s
                    .get("actions")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let row = suggestion_row(&NewSuggestion {
                    task_id: &found.id,
                    key: &key,
                    title: &found.title,
                    reason: s.get("reason").and_then(Value::as_str).unwrap_or(""),
                    actions,
                    remind_at: s.get("remind_at").and_then(Value::as_str),
                    message: s.get("message").and_then(Value::as_str),
                })
                .map_err(ToolError::other)?;
                keys.push(key);
                rows.push(row);
            }
            let title = card_title(str_arg(&args, "title"));
            let text = card_text(&title, &keys);
            let mut card = ThreadMetadata::new();
            card.insert("title".into(), json!(title));
            card.insert("suggestions".into(), Value::Array(rows.clone()));
            b.threads
                .card(&assistant, SUGGESTIONS_CODE, &text, card)
                .map_err(|_| ToolError::other("unknown task"))?;
            Ok(json!({ "ok": true, "count": rows.len(), "note": POSTED }))
        },
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row<'a>(actions: &[&str], message: Option<&'a str>) -> NewSuggestion<'a> {
        NewSuggestion {
            task_id: "t",
            key: "K-1",
            title: "T",
            reason: " r ",
            actions: actions.iter().map(|a| a.to_string()).collect(),
            remind_at: None,
            message,
        }
    }

    #[test]
    fn rows_are_checked() {
        assert_eq!(
            suggestion_row(&row(&["done", "done"], None)).unwrap_err(),
            "the suggestion for K-1 offers an action twice"
        );
        assert_eq!(
            suggestion_row(&row(&["message"], None)).unwrap_err(),
            "the suggestion for K-1 offers message: give the message to send"
        );
        let ok = suggestion_row(&row(&["remind", "done"], None)).unwrap();
        assert_eq!(ok["reason"], json!("r"));
        assert_eq!(ok["remind_at"], json!("1d"));
        assert_eq!(ok["message"], Value::Null);
        assert_eq!(card_title(Some("  ")), DEFAULT_TITLE);
        assert_eq!(
            card_text("T", &["A-1".into()]),
            "T: the assistant suggests what to do with 1 task (A-1). Open the board to pick."
        );
    }
}
