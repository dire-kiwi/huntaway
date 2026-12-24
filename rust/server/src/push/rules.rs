//! What is worth a push, for whom, and what it says.

use serde_json::Value;

use crate::agents::claude::requests::EXIT_PLAN;
use crate::contract::types::*;
use crate::permissions::prompts::{is_question, shown_kind};
use crate::platform::text::clip;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Attention,
    Review,
    Merge,
    Done,
    Prompt,
    Reply,
    Report,
}
impl Event {
    pub fn name(self) -> &'static str {
        match self {
            Self::Attention => "attention",
            Self::Review => "review",
            Self::Merge => "merge",
            Self::Done => "done",
            Self::Prompt => "prompt",
            Self::Reply => "reply",
            Self::Report => "report",
        }
    }
    /// The status a task has once this has happened.
    pub fn status(self) -> Option<Status> {
        match self {
            Self::Attention | Self::Prompt => Some(Status::NeedsAttention),
            Self::Review => Some(Status::InReview),
            Self::Merge => Some(Status::ReadyForMerge),
            Self::Done => Some(Status::Done),
            Self::Reply | Self::Report => None,
        }
    }
    pub fn is_wanted(self, by: &PushEvents) -> bool {
        match self {
            Self::Attention => by.attention,
            Self::Review => by.review,
            Self::Merge => by.merge,
            Self::Done => by.done,
            Self::Reply => by.replies,
            Self::Report => by.reports,
            Self::Prompt => false,
        }
    }
}

/// What a device that says nothing of it is told.
pub fn usual() -> PushEvents {
    PushEvents { attention: true, review: true, merge: false, done: false, prompts: PushPrompts::Assistant, replies: false, reports: true }
}
pub fn merged(old: &PushEvents, patch: &PushEventsPatch) -> PushEvents {
    PushEvents {
        attention: patch.attention.unwrap_or(old.attention),
        review: patch.review.unwrap_or(old.review),
        merge: patch.merge.unwrap_or(old.merge),
        done: patch.done.unwrap_or(old.done),
        prompts: patch.prompts.unwrap_or(old.prompts),
        replies: patch.replies.unwrap_or(old.replies),
        reports: patch.reports.unwrap_or(old.reports),
    }
}
/// As they are kept: a device from before there were reports has none.
pub fn kept(events: Value) -> PushEvents {
    serde_json::from_value(events).map_or_else(|_| usual(), |patch| merged(&PushEvents { reports: false, ..usual() }, &patch))
}

/// What was last seen of a task.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    kind: TaskKind,
    status: Status,
    running: bool,
    review: Option<ReviewState>,
}
impl Seen {
    pub fn of(t: &Task) -> Self {
        Self { kind: t.kind, status: t.status, running: t.running, review: t.review.as_ref().map(|r| r.state) }
    }
    pub fn is_ready_to_check(&self) -> bool {
        self.status == Status::InReview && !self.running && self.review.is_none_or(|r| r == ReviewState::Passed)
    }
}
pub fn event(before: &Seen, now: &Task) -> Option<Event> {
    if now.kind != TaskKind::Task {
        return None;
    }
    let seen = Seen::of(now);
    let to = |status: Status| now.status == status && before.status != status;
    if to(Status::NeedsAttention) {
        return (now.attention_reason.as_deref() != Some("Stopped by user")).then_some(Event::Attention);
    }
    if seen.is_ready_to_check() && !before.is_ready_to_check() {
        return Some(Event::Review);
    }
    [Event::Merge, Event::Done].into_iter().find(|e| e.status().is_some_and(to))
}
pub fn wants_prompts(events: &PushEvents, t: &Task) -> bool {
    let is_assistants = matches!(t.task_type, Some(TaskType::Assistant | TaskType::Routine));
    t.kind == TaskKind::Task && (events.prompts == PushPrompts::All || (events.prompts == PushPrompts::Assistant && is_assistants))
}

pub fn text(e: Event, t: &Task) -> String {
    let said = match e {
        Event::Merge => "Ready for merge".into(),
        Event::Reply => "Replied".into(),
        Event::Report => "Posted a report".into(),
        Event::Prompt => "Waiting for your answer".into(),
        Event::Attention => match t.attention_reason.as_ref().filter(|r| !r.is_empty()) {
            Some(why) => format!("Needs attention: {why}"),
            None => "Needs attention".into(),
        },
        Event::Review if t.review.as_ref().is_some_and(|r| r.state == ReviewState::Passed) => "Ready to review: its review passed".into(),
        Event::Review => "Ready to review".into(),
        Event::Done => match t.resolution {
            Some(Resolution::NotDone) => "Closed: not done".into(),
            Some(Resolution::WontFix) => "Closed: won't fix".into(),
            _ => "Done".into(),
        },
    };
    clip(&said, 200)
}
/// What an approval is about, without what it would do: that may be private.
pub fn prompt_text(kind: &str, tool: &str, input: &Value) -> String {
    match shown_kind(kind, input) {
        "project" => "Approve a project change?".into(),
        "delete_task" => "Delete a task?".into(),
        "automation" => "Approve an automation?".into(),
        "workflow" => "Approve a workflow?".into(),
        _ if is_question(tool) => "The agent has questions for you".into(),
        _ if tool == EXIT_PLAN => "Plan ready for approval".into(),
        _ => format!("Approve {}?", if tool.is_empty() { "a tool" } else { tool }),
    }
}
/// A routine's report as a title and a text.
pub fn report_text(automation: &str, outcome: &str, text: &str) -> Option<(String, String)> {
    let first = text.lines().map(|l| l.trim().trim_start_matches(['#', '*', '-', ' '])).find(|l| !l.is_empty()).unwrap_or_default();
    let body = match outcome {
        "reported" if first.is_empty() => "Posted a report".to_owned(),
        "reported" => first.to_owned(),
        "failed" => format!("Failed: {first}"),
        _ => return None,
    };
    let title = if automation.is_empty() { "A routine" } else { automation };
    Some((title.to_owned(), clip(&body, 200)))
}

pub fn endpoint_problem(endpoint: &str) -> Option<&'static str> {
    let Ok(url) = reqwest::Url::parse(endpoint) else { return Some("endpoint must be a URL") };
    let is_local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    (url.scheme() != "https" && !(url.scheme() == "http" && is_local)).then_some("endpoint must be an https: URL")
}
