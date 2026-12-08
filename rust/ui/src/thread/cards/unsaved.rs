//! What the thread's cards hold that closing the task's side panel would lose, as the React page marks it with
//! `data-draft` (TaskView.tsx's `TaskPanel` leaves the panel open for it): a mail or event shown as one, edited or not
//! (draftCards.tsx marks the card), and a quiz question's answer, typed and not sent (QuizCard.tsx).

use gpui::App;
use serde_json::Value;

use super::super::model::{PromptData, Row, field, str_of};
use super::super::{Entry, ThreadView};
use super::drafts::{Draft, draft_of};
use super::questions::meta;

/// Whether prompt `data`, drawn as the mail or event it is, has the draft in the page: while it waits, and settled once
/// it's opened.
fn shows_draft(data: &PromptData, opened: bool) -> bool {
    if data.kind.is_some() || !(data.status == "pending" || opened) {
        return false;
    }
    match draft_of(&data.tool_name, &data.input) {
        Some(Draft::Mail(_)) => true,
        Some(Draft::Event(e)) => e.shown(),
        None => false,
    }
}

impl ThreadView {
    /// Whether a card of the thread shown holds something unsaved.
    pub fn has_unsaved(&self, cx: &App) -> bool {
        let drafts = self
            .client
            .board()
            .with(|b| b.experiments().iter().any(|e| e == "draft_cards"));
        self.entries.iter().any(|e| {
            let Entry::Row(key, row) = e else {
                return false;
            };
            match &**row {
                Row::Permission { data, .. } => {
                    let opened = self.cards.opened.contains(&format!("{key}/draft-open"));
                    drafts && shows_draft(data, opened)
                }
                Row::Quiz { request, .. } => {
                    let starter = field(meta(request), "quiz")
                        .and_then(|c: &Value| str_of(c, "starter"))
                        .unwrap_or("");
                    self.cards
                        .inputs
                        .get(&format!("{key}/quiz"))
                        .is_some_and(|i| i.read(cx).text() != starter)
                }
                _ => false,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_draft_waiting_or_opened_is_unsaved() {
        let prompt = |tool: &str, input: Value, status: &str| PromptData {
            tool_name: tool.into(),
            input,
            status: status.into(),
            ..PromptData::default()
        };
        let mail = json!({ "to": "kim@example.com", "subject": "Hi", "body": "Hello" });
        let send = "mcp__google__send_gmail_message";
        assert!(shows_draft(&prompt(send, mail.clone(), "pending"), false));
        assert!(!shows_draft(&prompt(send, mail.clone(), "allowed"), false));
        assert!(shows_draft(&prompt(send, mail, "allowed"), true));
        // A change to an event that changes nothing shows no event.
        let event = "mcp__google__manage_event";
        let update = json!({ "action": "update", "event_id": "e1" });
        assert!(!shows_draft(&prompt(event, update, "pending"), false));
        let create = json!({ "action": "create", "summary": "1:1" });
        assert!(shows_draft(&prompt(event, create, "pending"), false));
        assert!(!shows_draft(
            &prompt("Bash", json!({ "command": "ls" }), "pending"),
            true
        ));
    }
}
