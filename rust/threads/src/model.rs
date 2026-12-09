//! What the board keeps about a thread beside the protocol (apps/server/src/threads/model.ts; docs/plan/04-database.md,
//! Write numbers and Thread tables; inventory 08, sections 3.2 and 3.3): write numbers, item ids made from them, and
//! what the board knows about an item that the item does not say. Server-only: none of it crosses the wire.

use huntaway_protocol::thread::{Item, ThreadRequest};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::NewEvent;

/// A board-wide write number (`counters` row `thread_write`): every board-side write to a thread takes the next one in
/// its transaction. It is the `<n>` of `legacy:<n>[:<block>]` item ids and the `write_no` of the items and requests the
/// write adds, and orders writes across the whole board without a clock ("has the conversation moved on").
pub type WriteNo = i64;

/// What the board knows about an item that the item does not say (`thread_items.meta`; inventory 08, 3.3). The readers
/// go on it, and a translator rebuilds its state from it. Its fields in the TypeScript's order, which is the order a
/// meta is written in.
///
/// On a user message: `auto` (the board sent it itself), `from_agent` (other agents sent all of it, by
/// `send_to_task`), `user_text` (the user's own part of a mixed message), `start` (the board's task-start prompt),
/// `routine` (a routine's prompt), `review_round` (sent to fix a review round's issues). On a tool call: `call_id` (the
/// harness's id of a second call that reused one, whose item has a `legacy:` id), `session` (the harness session the
/// call was made in), `subagent_task` (Claude's task id or Codex's child thread id), `shown_tasks` (the background bash
/// tasks it started). On a turn result: `result_text` (the result's text or error) and `compact` (a compaction run's
/// end). On an assistant message: `from_result` (a turn result's text nobody said; not drawn).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_agent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "huntaway_protocol::json::js_number::option"
    )]
    pub review_round: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_tasks: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_result: Option<bool>,
}

impl ItemMeta {
    /// `{}`: it says nothing (`Object.keys(meta).length === 0`).
    pub fn is_empty(&self) -> bool {
        *self == ItemMeta::default()
    }
}

/// Items' metas by item id, in the order they were set: each replaces what its item had.
pub type ItemMetas = IndexMap<String, ItemMeta>;

/// An item as the store keeps it: its place in the thread, the write that made it, and what the board knows of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its order in the thread (an index, but for gaps an import may leave).
    pub pos: i64,
    pub item: Item,
    /// The stored JSON didn't read: `item` is a notice in its place, and never written back over it.
    pub unread: bool,
    /// Empty for none.
    pub meta: ItemMeta,
    /// The write that made it; None for an item an agent's output made without one.
    pub write_no: Option<WriteNo>,
    pub created_at: String,
}

/// A request as the store keeps it, with the write that opened it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRequest {
    pub request: ThreadRequest,
    pub write_no: Option<WriteNo>,
}

/// What an agent's output adds to a thread: its events, and the metas of the items they add or change.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentWrite {
    pub events: Vec<NewEvent>,
    pub metas: ItemMetas,
}

/// The id of the item a board write `n` made (`legacy:<n>`).
pub fn legacy_id(n: WriteNo) -> String {
    format!("legacy:{n}")
}

/// The id of block `block` of the item a board write `n` made (`legacy:<n>:<block>`; `result` for a turn's result
/// text).
pub fn legacy_block_id(n: WriteNo, block: impl std::fmt::Display) -> String {
    format!("legacy:{n}:{block}")
}

/// The write an item's id names (`legacy:<n>` or `legacy:<n>:<block>`); None for an id of another form.
pub fn write_no_of(id: &str) -> Option<WriteNo> {
    let rest = id.strip_prefix("legacy:")?;
    let digits = rest.split(':').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // `Number("0012")` is 12; a number past i64 isn't one a board wrote.
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_numbers_from_ids() {
        assert_eq!(write_no_of("legacy:12"), Some(12));
        assert_eq!(write_no_of("legacy:12:3"), Some(12));
        assert_eq!(write_no_of("legacy:12:result"), Some(12));
        assert_eq!(write_no_of("legacy:12x"), None);
        assert_eq!(write_no_of("legacy:"), None);
        assert_eq!(write_no_of("toolu_1"), None);
        assert_eq!(legacy_id(4), "legacy:4");
        assert_eq!(legacy_block_id(4, "result"), "legacy:4:result");
        assert_eq!(legacy_block_id(4, 2), "legacy:4:2");
    }

    #[test]
    fn a_meta_is_written_in_its_fields_order() {
        let meta = ItemMeta {
            call_id: Some("c".into()),
            session: Some("s".into()),
            review_round: Some(2.0),
            ..ItemMeta::default()
        };
        assert_eq!(
            serde_json::to_string(&meta).unwrap(),
            r#"{"review_round":2,"call_id":"c","session":"s"}"#
        );
        assert!(ItemMeta::default().is_empty());
    }
}
