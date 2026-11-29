//! The thread protocol (packages/contracts/src/thread; docs/plan/05-protocol.md, A thread): a thread's items,
//! requests, events and snapshots (generated, in [`crate::contracts::thread`], and re-exported here), the reducer the
//! server and the clients fold its events with (`reducer.ts`), and windows and pages of its items (`window.ts`).
//!
//! The TypeScript reducer never changes the state it is given, and returns the same object when nothing changed, so
//! a row need not redraw. Here the state is changed in place, and each function says whether it changed anything
//! (`apply_event` returns `true` when the state is not what it was); a client that wants shared items wraps them.
//!
//! Text offsets are UTF-16 code units, as JavaScript counts them: a delta's and a preview's `offset` say where in the
//! item's text their text goes. An offset inside a character that takes two units (outside the Basic Multilingual
//! Plane) is moved past that character, since a Rust string can't hold half of one.

mod reducer;
mod window;

pub use crate::contracts::thread::*;
pub use reducer::*;
pub use window::*;

use serde::{Deserialize, Serialize};

/// What the reducer takes: an event of this build's types, or one of a newer host's (counted, otherwise ignored).
/// An event of a known type that doesn't read (an item of a newer type) reads as [`AnyThreadEvent::Unknown`], as
/// Effect's union does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)] // Nearly every event is a known one: boxing it would cost each an allocation.
pub enum AnyThreadEvent {
    Known(ThreadEvent),
    Unknown(UnknownEvent),
}

impl AnyThreadEvent {
    pub fn thread_id(&self) -> &str {
        match self {
            AnyThreadEvent::Known(e) => e.thread_id(),
            AnyThreadEvent::Unknown(e) => &e.thread_id,
        }
    }

    pub fn seq(&self) -> i64 {
        match self {
            AnyThreadEvent::Known(e) => e.seq(),
            AnyThreadEvent::Unknown(e) => e.seq,
        }
    }

    /// Its `type`.
    pub fn kind(&self) -> &str {
        match self {
            AnyThreadEvent::Known(e) => e.kind(),
            AnyThreadEvent::Unknown(e) => &e.r#type,
        }
    }
}

impl From<ThreadEvent> for AnyThreadEvent {
    fn from(e: ThreadEvent) -> Self {
        AnyThreadEvent::Known(e)
    }
}

impl From<UnknownEvent> for AnyThreadEvent {
    fn from(e: UnknownEvent) -> Self {
        AnyThreadEvent::Unknown(e)
    }
}

impl ThreadEvent {
    pub fn thread_id(&self) -> &str {
        match self {
            ThreadEvent::ItemAdded(e) => &e.thread_id,
            ThreadEvent::ItemUpdated(e) => &e.thread_id,
            ThreadEvent::RequestOpened(e) => &e.thread_id,
            ThreadEvent::RequestResolved(e) => &e.thread_id,
            ThreadEvent::Delta(e) => &e.thread_id,
        }
    }

    pub fn seq(&self) -> i64 {
        match self {
            ThreadEvent::ItemAdded(e) => e.seq,
            ThreadEvent::ItemUpdated(e) => e.seq,
            ThreadEvent::RequestOpened(e) => e.seq,
            ThreadEvent::RequestResolved(e) => e.seq,
            ThreadEvent::Delta(e) => e.seq,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            ThreadEvent::ItemAdded(_) => "item.added",
            ThreadEvent::ItemUpdated(_) => "item.updated",
            ThreadEvent::RequestOpened(_) => "request.opened",
            ThreadEvent::RequestResolved(_) => "request.resolved",
            ThreadEvent::Delta(_) => "delta",
        }
    }
}

/// What every item has.
macro_rules! each_item {
    ($item:expr, $i:ident => $e:expr) => {
        match $item {
            Item::UserMessage($i) => $e,
            Item::AssistantMessage($i) => $e,
            Item::Reasoning($i) => $e,
            Item::ToolCall($i) => $e,
            Item::Compaction($i) => $e,
            Item::Notice($i) => $e,
            Item::TurnResult($i) => $e,
        }
    };
}

impl Item {
    pub fn id(&self) -> &str {
        each_item!(self, i => &i.id)
    }

    /// The subagent tool call it belongs to; none for the main conversation.
    pub fn parent_id(&self) -> Option<&str> {
        each_item!(self, i => i.parent_id.as_deref())
    }

    /// Its `type`.
    pub fn kind(&self) -> &'static str {
        match self {
            Item::UserMessage(_) => "user_message",
            Item::AssistantMessage(_) => "assistant_message",
            Item::Reasoning(_) => "reasoning",
            Item::ToolCall(_) => "tool_call",
            Item::Compaction(_) => "compaction",
            Item::Notice(_) => "notice",
            Item::TurnResult(_) => "turn_result",
        }
    }
}

macro_rules! each_request {
    ($r:expr, $i:ident => $e:expr) => {
        match $r {
            ThreadRequest::Permission($i) => $e,
            ThreadRequest::Question($i) => $e,
            ThreadRequest::Plan($i) => $e,
        }
    };
}

impl ThreadRequest {
    pub fn id(&self) -> &str {
        each_request!(self, r => &r.id)
    }

    /// The tool call it is about, which anchors it in the items.
    pub fn tool_call_id(&self) -> Option<&str> {
        each_request!(self, r => r.tool_call_id.as_deref())
    }

    /// The subagent call it comes from.
    pub fn parent_id(&self) -> Option<&str> {
        each_request!(self, r => r.parent_id.as_deref())
    }

    /// How it was answered; none while it is open.
    pub fn resolution(&self) -> Option<&RequestResolution> {
        each_request!(self, r => r.resolution.as_ref())
    }

    pub fn set_resolution(&mut self, resolution: Option<RequestResolution>) {
        each_request!(self, r => r.resolution = resolution)
    }
}

/// The length of `s` in UTF-16 code units, as JavaScript's `length`.
pub fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// `s` from its `units`th UTF-16 code unit on, as JavaScript's `slice(units)`; an offset inside a two-unit character
/// starts after it.
pub fn utf16_from(s: &str, units: usize) -> &str {
    let mut seen = 0;
    for (at, c) in s.char_indices() {
        if seen >= units {
            return &s[at..];
        }
        seen += c.len_utf16();
    }
    ""
}

#[cfg(test)]
mod tests;
