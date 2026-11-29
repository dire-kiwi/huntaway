//! What notifies, and what it says (apps/server/src/push/rules.ts, which mirrors the web client's notifications.ts):
//! plain functions over a task as the wire has it (a `task` event's JSON), tested without a service.

use huntaway_protocol::contracts::{PushEvents, PushEventsPatch, PushPrompts};
use serde_json::Value;

/// What a device can be pushed: the board's four (`NOTIFY_EVENTS`), a permission prompt, an assistant's reply, a
/// routine's report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushEvent {
    Attention,
    Review,
    Merge,
    Done,
    Prompt,
    Reply,
    Report,
}

impl PushEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            PushEvent::Attention => "attention",
            PushEvent::Review => "review",
            PushEvent::Merge => "merge",
            PushEvent::Done => "done",
            PushEvent::Prompt => "prompt",
            PushEvent::Reply => "reply",
            PushEvent::Report => "report",
        }
    }
}

/// A new subscription's events.
pub const DEFAULT_EVENTS: PushEvents = PushEvents {
    attention: true,
    review: true,
    merge: false,
    done: false,
    prompts: PushPrompts::Assistant,
    replies: false,
    reports: true,
};

/// What a stored value leaves out reads as: as a new one's, but no reports (a device subscribed before it could
/// choose them isn't suddenly sent them).
pub const MISSING_EVENTS: PushEvents = PushEvents {
    reports: false,
    ..DEFAULT_EVENTS
};

/// Events `patch` over `old`: what it leaves out stays as it was.
pub fn merged_events(old: &PushEvents, patch: &PushEventsPatch) -> PushEvents {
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

/// Stored events read leniently: a field left out is `MISSING_EVENTS`' (no reports), and a value that doesn't read is
/// the defaults (`storedEvents`).
pub fn stored_events(text: &str) -> PushEvents {
    match serde_json::from_str::<PushEventsPatch>(text) {
        Ok(patch) => merged_events(&MISSING_EVENTS, &patch),
        Err(_) => DEFAULT_EVENTS,
    }
}

/// The column an event is about, where a move the user made doesn't notify. None for a reply or a report.
pub fn event_status(e: PushEvent) -> Option<&'static str> {
    match e {
        PushEvent::Attention | PushEvent::Prompt => Some("needs_attention"),
        PushEvent::Review => Some("in_review"),
        PushEvent::Merge => Some("ready_for_merge"),
        PushEvent::Done => Some("done"),
        PushEvent::Reply | PushEvent::Report => None,
    }
}

/// What the server says when the user stopped the run: their own doing, so it doesn't notify.
pub const STOPPED: &str = "Stopped by user";

/// What of a task its notifications depend on: what Push keeps of every task (`seenOf`).
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub kind: String,
    pub status: String,
    pub running: bool,
    pub attention_reason: Option<String>,
    /// Its review's state, if it has a review.
    pub review: Option<String>,
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

impl Seen {
    /// A wire task's `Seen`.
    pub fn of(t: &Value) -> Seen {
        Seen {
            kind: text(t, "kind"),
            status: text(t, "status"),
            running: t["running"].as_bool().unwrap_or(false),
            attention_reason: t["attention_reason"].as_str().map(str::to_string),
            review: t["review"].as_object().map(|r| {
                r.get("state")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            }),
        }
    }
}

/// In review, with its agent stopped and its review passed or none (`readyToCheck`).
pub fn ready_to_check(t: &Seen) -> bool {
    t.status == "in_review" && !t.running && t.review.as_deref().is_none_or(|s| s == "passed")
}

/// What a change of task `prev` to `next` notifies of, if anything (`taskEvent`). Only tasks: not review threads.
pub fn task_event(prev: &Seen, next: &Seen) -> Option<PushEvent> {
    if next.kind != "task" {
        return None;
    }
    if next.status == "needs_attention" && prev.status != "needs_attention" {
        return (next.attention_reason.as_deref() != Some(STOPPED)).then_some(PushEvent::Attention);
    }
    if ready_to_check(next) && !ready_to_check(prev) {
        return Some(PushEvent::Review);
    }
    if next.status == "ready_for_merge" && prev.status != "ready_for_merge" {
        return Some(PushEvent::Merge);
    }
    if next.status == "done" && prev.status != "done" {
        return Some(PushEvent::Done);
    }
    None
}

/// Whether a device with `events` wants event `e` (a prompt depends on the task: `wants_prompt`).
pub fn wants(events: &PushEvents, e: PushEvent) -> bool {
    match e {
        PushEvent::Reply => events.replies,
        PushEvent::Report => events.reports,
        PushEvent::Prompt => false,
        PushEvent::Attention => events.attention,
        PushEvent::Review => events.review,
        PushEvent::Merge => events.merge,
        PushEvent::Done => events.done,
    }
}

/// Whether a device with `events` wants the permission prompts of a task of `kind` and `task_type`: the assistant's
/// (its thread, or one of its routines' runs), every task's, or none.
pub fn wants_prompt(events: &PushEvents, kind: &str, task_type: Option<&str>) -> bool {
    match events.prompts {
        PushPrompts::Assistant => {
            kind == "task" && matches!(task_type, Some("assistant") | Some("routine"))
        }
        PushPrompts::All => kind == "task",
        PushPrompts::Off => false,
    }
}

/// `text` cut to 200 characters, the last an ellipsis.
fn cut(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 200 {
        let mut out: String = chars[..199].iter().collect();
        out.push('…');
        out
    } else {
        text.to_string()
    }
}

/// A notification's title and text: the task's key and title, and what happened (`notificationText`).
pub fn notification_text(e: PushEvent, t: &Value) -> (String, String) {
    let reason = t["attention_reason"].as_str().unwrap_or_default();
    let body = match e {
        PushEvent::Attention if !reason.is_empty() => format!("Needs attention: {reason}"),
        PushEvent::Attention => "Needs attention".into(),
        PushEvent::Review if t["review"]["state"].as_str() == Some("passed") => {
            "Ready to review: its review passed".into()
        }
        PushEvent::Review => "Ready to review".into(),
        PushEvent::Merge => "Ready for merge".into(),
        PushEvent::Reply => "Replied".into(),
        PushEvent::Report => "Posted a report".into(),
        PushEvent::Prompt => "Waiting for your answer".into(),
        PushEvent::Done => match t["resolution"].as_str() {
            Some("not_done") => "Closed: not done".into(),
            Some("wont_fix") => "Closed: won't fix".into(),
            _ => "Done".into(),
        },
    };
    (
        format!("{} {}", text(t, "key"), text(t, "title")),
        cut(&body),
    )
}

/// What a prompt's notification says it asks: not what the tool would do, since pushes pass through push services and
/// carry no tool's input.
pub fn prompt_text(kind: &str, tool_name: &str, input: &Value) -> String {
    use huntaway_runs::permissions::prompts::{EXIT_PLAN, is_question, shown_kind};
    match shown_kind(kind, input).as_str() {
        "project" => return "Approve a project change?".into(),
        "delete_task" => return "Delete a task?".into(),
        "automation" => return "Approve an automation?".into(),
        "workflow" => return "Approve a workflow?".into(),
        _ => {}
    }
    if is_question(tool_name) {
        return "The agent has questions for you".into();
    }
    if tool_name == EXIT_PLAN {
        return "Plan ready for approval".into();
    }
    format!(
        "Approve {}?",
        if tool_name.is_empty() {
            "a tool"
        } else {
            tool_name
        }
    )
}

/// What a routine's report notification says: its routine, and the report's first line (or why it failed). Nothing
/// for one waiting on the user, which its attention notifies of.
pub fn report_text(automation: &str, outcome: &str, report: &str) -> Option<(String, String)> {
    let first = report
        .split('\n')
        .map(|l| l.trim().trim_start_matches(['#', '*', '-', ' ']))
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    let body = match outcome {
        "reported" if !first.is_empty() => first.to_string(),
        "reported" => "Posted a report".into(),
        "failed" => format!("Failed: {first}"),
        _ => return None,
    };
    let title = if automation.is_empty() {
        "A routine"
    } else {
        automation
    };
    Some((title.into(), cut(&body)))
}

/// A push service's endpoint: HTTPS, or plain HTTP to this machine only (for tests). Why not, or None.
pub fn endpoint_problem(endpoint: &str) -> Option<&'static str> {
    let Ok(url) = url::Url::parse(endpoint) else {
        return Some("endpoint must be a URL");
    };
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() == "https" || (url.scheme() == "http" && local) {
        None
    } else {
        Some("endpoint must be an https: URL")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task(status: &str, fields: Value) -> Value {
        let mut t = json!({
            "kind": "task", "key": "WEB-3", "title": "Fix the login", "status": status, "running": false,
            "review": null, "attention_reason": null, "resolution": null,
        });
        for (k, v) in fields.as_object().unwrap() {
            t[k] = v.clone();
        }
        t
    }
    fn review(state: &str) -> Value {
        json!({"thread_id": "review", "state": state, "head": null, "summary": null, "issues": [], "fixes": 0})
    }
    fn ev(prev: &Value, next: &Value) -> Option<PushEvent> {
        task_event(&Seen::of(prev), &Seen::of(next))
    }

    #[test]
    fn notifies_of_task_changes_as_the_boards_notifications_do() {
        let working = task("in_progress", json!({"running": true}));
        let asks = task(
            "needs_attention",
            json!({"running": true, "attention_reason": "Approve Bash?"}),
        );
        assert_eq!(ev(&working, &asks), Some(PushEvent::Attention));
        let mut again = asks.clone();
        again["attention_reason"] = json!("Approve Write?");
        assert_eq!(ev(&asks, &again), None);
        assert_eq!(
            ev(
                &working,
                &task("needs_attention", json!({"attention_reason": STOPPED}))
            ),
            None
        );
        let mut review_thread = asks.clone();
        review_thread["kind"] = json!("review");
        assert_eq!(ev(&working, &review_thread), None);
        let reviewing = task("in_review", json!({"review": review("running")}));
        assert_eq!(ev(&working, &reviewing), None);
        assert_eq!(
            ev(
                &reviewing,
                &task("in_review", json!({"review": review("issues")}))
            ),
            None
        );
        let passed = task("in_review", json!({"review": review("passed")}));
        assert_eq!(ev(&reviewing, &passed), Some(PushEvent::Review));
        assert_eq!(
            ev(&working, &task("in_review", json!({}))),
            Some(PushEvent::Review)
        );
        assert_eq!(
            ev(&working, &task("in_review", json!({"running": true}))),
            None
        );
        assert_eq!(
            ev(&passed, &task("ready_for_merge", json!({}))),
            Some(PushEvent::Merge)
        );
        assert_eq!(
            ev(
                &task("ready_for_merge", json!({})),
                &task("done", json!({}))
            ),
            Some(PushEvent::Done)
        );
        assert_eq!(ev(&task("done", json!({})), &task("done", json!({}))), None);

        assert_eq!(
            notification_text(PushEvent::Attention, &asks),
            (
                "WEB-3 Fix the login".to_string(),
                "Needs attention: Approve Bash?".to_string()
            )
        );
        assert_eq!(
            notification_text(PushEvent::Review, &passed).1,
            "Ready to review: its review passed"
        );
        assert_eq!(
            notification_text(
                PushEvent::Done,
                &task("done", json!({"resolution": "wont_fix"}))
            )
            .1,
            "Closed: won't fix"
        );
        assert_eq!(
            notification_text(
                PushEvent::Done,
                &task("done", json!({"resolution": "done"}))
            )
            .1,
            "Done"
        );
        let mut long = asks.clone();
        long["attention_reason"] = json!("x".repeat(300));
        let body = notification_text(PushEvent::Attention, &long).1;
        assert_eq!(body.chars().count(), 200);
        assert!(body.ends_with('…'));
    }

    #[test]
    fn says_a_reports_first_line() {
        assert_eq!(
            report_text("Inbox", "reported", "\n\n- Two mails from the bank\nmore"),
            Some(("Inbox".into(), "Two mails from the bank".into()))
        );
        assert_eq!(
            report_text(
                "Inbox",
                "reported",
                "## Today\n\n**Dentist at 9:30**; two mails need you."
            )
            .unwrap()
            .1,
            "Today"
        );
        assert_eq!(
            report_text("Inbox", "reported", "").unwrap().1,
            "Posted a report"
        );
        assert_eq!(
            report_text("Inbox", "failed", "Out of usage").unwrap().1,
            "Failed: Out of usage"
        );
        assert_eq!(
            report_text("Inbox", "reported", &"x".repeat(300))
                .unwrap()
                .1
                .chars()
                .count(),
            200
        );
        assert_eq!(report_text("Inbox", "asked", "x"), None);
        assert_eq!(report_text("", "reported", "x").unwrap().0, "A routine");
    }

    #[test]
    fn names_what_a_prompt_asks_never_what_the_tool_would_do() {
        let p = |tool: &str, kind: &str, input: Value| prompt_text(kind, tool, &input);
        assert_eq!(
            p(
                "Bash",
                "tool",
                json!({"command": "rm -rf /tmp/secret-stuff"})
            ),
            "Approve Bash?"
        );
        assert_eq!(
            p("AskUserQuestion", "tool", json!({})),
            "The agent has questions for you"
        );
        assert_eq!(
            p("ExitPlanMode", "tool", json!({})),
            "Plan ready for approval"
        );
        assert_eq!(
            p("mcp__huntaway__update_project", "project", json!({})),
            "Approve a project change?"
        );
        assert_eq!(
            p("mcp__huntaway__delete_task", "delete_task", json!({})),
            "Delete a task?"
        );
        assert_eq!(
            p("x", "automation", json!({"automation": {}})),
            "Approve an automation?"
        );
        assert_eq!(
            p("x", "automation", json!({"workflow": {"id": "w"}})),
            "Approve a workflow?"
        );
    }

    #[test]
    fn keeps_the_events_a_change_leaves_out_and_reads_a_stored_value_from_before_reports_as_without_them()
     {
        let patch = |v: Value| serde_json::from_value::<PushEventsPatch>(v).unwrap();
        let merged = merged_events(&DEFAULT_EVENTS, &patch(json!({"merge": true})));
        assert_eq!(
            merged,
            PushEvents {
                merge: true,
                ..DEFAULT_EVENTS
            }
        );
        let on = merged_events(&merged, &patch(json!({"replies": true, "reports": false})));
        assert_eq!((on.replies, on.reports, on.merge), (true, false, true));
        assert_eq!(
            stored_events(r#"{"attention":true,"review":true,"merge":false,"done":false}"#),
            MISSING_EVENTS
        );
        assert_eq!(stored_events(r#"{"replies":"yes"}"#), DEFAULT_EVENTS);
        assert_eq!(stored_events("not json"), DEFAULT_EVENTS);
        assert_eq!(
            serde_json::to_string(&DEFAULT_EVENTS).unwrap(),
            r#"{"attention":true,"review":true,"merge":false,"done":false,"prompts":"assistant","replies":false,"reports":true}"#
        );
    }

    #[test]
    fn picks_the_devices_that_want_an_event_and_whose_prompts() {
        let none = PushEvents {
            attention: false,
            review: false,
            reports: false,
            ..DEFAULT_EVENTS
        };
        assert!(!wants(&none, PushEvent::Attention));
        assert!(wants(
            &PushEvents {
                replies: true,
                ..none.clone()
            },
            PushEvent::Reply
        ));
        assert!(wants(&DEFAULT_EVENTS, PushEvent::Report));
        let all = PushEvents {
            prompts: PushPrompts::All,
            ..DEFAULT_EVENTS
        };
        assert!(!wants(&all, PushEvent::Prompt));
        assert_eq!(
            [Some("assistant"), Some("routine"), None].map(|ty| wants_prompt(
                &DEFAULT_EVENTS,
                "task",
                ty
            )),
            [true, true, false]
        );
        assert!(wants_prompt(&all, "task", None));
        assert!(!wants_prompt(&all, "review", None));
        let off = PushEvents {
            prompts: PushPrompts::Off,
            ..DEFAULT_EVENTS
        };
        assert!(!wants_prompt(&off, "task", Some("assistant")));
    }

    #[test]
    fn takes_https_endpoints_and_plain_http_only_on_this_machine() {
        assert_eq!(endpoint_problem("https://push.example.com/send/abc"), None);
        assert_eq!(endpoint_problem("http://127.0.0.1:9/push"), None);
        assert_eq!(endpoint_problem("http://localhost/push"), None);
        assert_eq!(endpoint_problem("http://[::1]:9/push"), None);
        assert_eq!(
            endpoint_problem("http://push.example.com/x"),
            Some("endpoint must be an https: URL")
        );
        assert_eq!(
            endpoint_problem("not a url"),
            Some("endpoint must be a URL")
        );
    }
}
