//! What the board's stream carries (packages/contracts/src/events.ts; docs/plan/05-protocol.md, The board): `hello`
//! first, then a `snapshot` or a replay, then every event, each numbered (`seq`, the last field of every event).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::domain::BoardSnapshot;

/// First on every subscription: which host, which boot of it, and the number the stream continues from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    #[serde(rename = "type")]
    pub kind: HelloTag,
    pub host_id: String,
    pub boot: String,
    pub seq: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HelloTag {
    Hello,
}

impl Hello {
    pub fn new(host_id: &str, boot: &str, seq: i64) -> Hello {
        Hello {
            kind: HelloTag::Hello,
            host_id: host_id.to_owned(),
            boot: boot.to_owned(),
            seq,
        }
    }
}

/// A board event (`BoardEvent` but `hello`): its `type`, its fields in its schema's order, and `seq` last. Kept as JSON
/// so that the bus carries every kind; the services that emit them build them from the domain types.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BoardEvent(pub Map<String, Value>);

impl BoardEvent {
    /// An event of `kind` with `fields` (in their schema's order), numbered `seq`.
    pub fn new(
        kind: &str,
        fields: impl IntoIterator<Item = (String, Value)>,
        seq: i64,
    ) -> BoardEvent {
        let mut map = Map::new();
        map.insert("type".into(), Value::String(kind.to_owned()));
        map.extend(fields);
        map.insert("seq".into(), Value::from(seq));
        BoardEvent(map)
    }

    /// The bus's form of a typed event ([`crate::contracts::BoardEvent`], whose `seq` it keeps): what a service that
    /// builds an event from the domain types puts on the bus.
    pub fn from_typed(event: &crate::contracts::BoardEvent) -> BoardEvent {
        match serde_json::to_value(event) {
            Ok(Value::Object(map)) => BoardEvent(map),
            _ => unreachable!("a board event encodes as an object"),
        }
    }

    /// The typed event, if this is one the contract has (a newer host's kind is not).
    pub fn typed(&self) -> Option<crate::contracts::BoardEvent> {
        serde_json::from_value(Value::Object(self.0.clone())).ok()
    }

    /// `resync`: the subscriber fell too far behind; it subscribes again without `since`.
    pub fn resync(seq: i64) -> BoardEvent {
        BoardEvent::new("resync", [], seq)
    }

    pub fn kind(&self) -> &str {
        self.0.get("type").and_then(Value::as_str).unwrap_or("")
    }

    pub fn seq(&self) -> i64 {
        self.0.get("seq").and_then(Value::as_i64).unwrap_or(0)
    }

    /// What the event says all of, so that a later one with the same key replaces it in a replay (`replacedBy` in
    /// apps/server/src/platform/Events.ts): a task's whole row or its deletion, an agent config's whole usage.
    pub fn replaced_by(&self) -> Option<String> {
        let str_at = |path: &[&str]| {
            let mut v = Value::Object(self.0.clone());
            for p in path {
                v = v.get(*p)?.clone();
            }
            v.as_str().map(str::to_owned)
        };
        match self.kind() {
            "task" => str_at(&["task", "id"]).map(|id| format!("task {id}")),
            "task_deleted" => str_at(&["id"]).map(|id| format!("task {id}")),
            "usage" => str_at(&["usage", "config_id"]).map(|id| format!("usage {id}")),
            _ => None,
        }
    }
}

/// A message of `board.watch`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum BoardMessage {
    Hello(Hello),
    Snapshot(Box<BoardSnapshot>),
    Event(BoardEvent),
}

/// `board.watch`'s payload: where a client that saw the stream before left off, or `events_only`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardWatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Since>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_only: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Since {
    pub boot: String,
    pub seq: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_and_events_as_the_ts_server_writes_them() {
        let hello = BoardMessage::Hello(Hello::new("79e2", "1168", 0));
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"type":"hello","host_id":"79e2","boot":"1168","seq":0}"#
        );
        let deleted = BoardEvent::new(
            "task_deleted",
            [
                ("id".to_owned(), Value::from("t1")),
                ("project_id".to_owned(), Value::Null),
            ],
            7,
        );
        assert_eq!(
            serde_json::to_string(&deleted).unwrap(),
            r#"{"type":"task_deleted","id":"t1","project_id":null,"seq":7}"#
        );
        assert_eq!(deleted.replaced_by().as_deref(), Some("task t1"));
        assert_eq!(
            serde_json::to_string(&BoardEvent::resync(9)).unwrap(),
            r#"{"type":"resync","seq":9}"#
        );
        // The typed event and the bus's are the same JSON.
        let typed = deleted.typed().unwrap();
        assert!(matches!(
            typed,
            crate::contracts::BoardEvent::TaskDeleted(_)
        ));
        assert_eq!(BoardEvent::from_typed(&typed), deleted);
        assert_eq!(BoardEvent::new("from_a_newer_host", [], 8).typed(), None);
    }
}
