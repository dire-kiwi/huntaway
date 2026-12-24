//! What a thread shows on a desktop, which has room for what a phone leaves out: thinking, every turn's end, notices
//! with their detail and compactions. Ported from apps/web/src/components/task/thread/itemModel.ts.

use std::sync::Arc;

use serde_json::Value;

use super::rows::Drawn;
use super::thread::meta;
use crate::model::{Item, Request};

#[derive(Clone, Debug)]
pub enum Line {
    User(Arc<Item>),
    Text(Arc<Item>),
    Thinking(Arc<Item>),
    /// Tool calls with nothing shown between them.
    Tools(Vec<Arc<Item>>),
    /// A picture an agent made, or a page it drew.
    Made(Arc<Item>),
    Notice(Arc<Item>),
    /// What a routine reported.
    Report(Arc<Item>),
    /// What an assistant would do with some tasks.
    Suggestions(Arc<Item>),
    /// A conversation made shorter, and the turn that did only that.
    Compact(Arc<Item>, Option<Arc<Item>>),
    TurnEnd(Arc<Item>),
    Request(Arc<Request>),
    /// A finished turn's steps in one line.
    Turn(Arc<super::fold::Turn>),
}

impl Line {
    pub fn key(&self) -> &str {
        match self {
            Self::User(it)
            | Self::Text(it)
            | Self::Thinking(it)
            | Self::Made(it)
            | Self::Notice(it)
            | Self::Report(it)
            | Self::Suggestions(it)
            | Self::Compact(it, _)
            | Self::TurnEnd(it) => &it.id,
            Self::Tools(calls) => calls.first().map_or("", |c| &c.id),
            Self::Request(r) => &r.id,
            Self::Turn(t) => &t.key,
        }
    }
}

impl Drawn for Line {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::User(a), Self::User(b))
            | (Self::Text(a), Self::Text(b))
            | (Self::Thinking(a), Self::Thinking(b))
            | (Self::Made(a), Self::Made(b))
            | (Self::Notice(a), Self::Notice(b))
            | (Self::Report(a), Self::Report(b))
            | (Self::Suggestions(a), Self::Suggestions(b))
            | (Self::Compact(a, None), Self::Compact(b, None))
            | (Self::TurnEnd(a), Self::TurnEnd(b)) => Arc::ptr_eq(a, b),
            (Self::Compact(a, Some(x)), Self::Compact(b, Some(y))) => Arc::ptr_eq(a, b) && Arc::ptr_eq(x, y),
            (Self::Tools(a), Self::Tools(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b)),
            (Self::Request(a), Self::Request(b)) => Arc::ptr_eq(a, b),
            (Self::Turn(a), Self::Turn(b)) => a.key == b.key && a.steps == b.steps && a.end.as_ref().map(Arc::as_ptr) == b.end.as_ref().map(Arc::as_ptr),
            _ => false,
        }
    }
}

/// The number of the message an id of the board's older kind (`legacy:12` or `legacy:12:0`) stands for.
pub fn message_id(id: &str) -> Option<u64> {
    id.strip_prefix("legacy:")?.split(':').next()?.parse().ok()
}

fn asked_at(r: &Request) -> Option<u64> {
    r.metadata.get("message_id").and_then(Value::as_u64).or_else(|| message_id(&r.id))
}

fn before(r: &Request, it: &Item) -> bool {
    match (asked_at(r), message_id(&it.id)) {
        (Some(r), Some(it)) => r < it,
        _ => matches!((&r.created_at, &it.created_at), (Some(r), Some(it)) if r < it),
    }
}

pub fn number(it: &Item, key: &str) -> Option<f64> {
    it.metadata.get(key)?.as_f64()
}

/// Whether a tool makes something that is shown in place of its call.
fn makes(tool: &str) -> bool {
    draws(tool) || matches!(tool, "mcp__images__generate_image" | "mcp__images__edit_image")
}

/// Whether what a tool makes is a page.
pub fn draws(tool: &str) -> bool {
    matches!(tool, "mcp__huntaway__html_render" | "mcp__issue_agent__html_render")
}

fn put(out: &mut Vec<Line>, it: &Arc<Item>) {
    let said = !it.text.trim().is_empty();
    let line: fn(Arc<Item>) -> Line = match it.kind_of.as_str() {
        "user_message" => Line::User,
        "assistant_message" if said && it.metadata.get("from_result") != Some(&Value::Bool(true)) => Line::Text,
        "reasoning" if said => Line::Thinking,
        "tool_call" if makes(&super::thread::tool_name(it)) => Line::Made,
        "tool_call" => {
            if let Some(Line::Tools(run)) = out.last_mut() {
                run.push(it.clone());
            } else {
                out.push(Line::Tools(vec![it.clone()]));
            }
            return;
        }
        "notice" => match it.code.as_deref() {
            Some("interrupted") => return,
            Some("routine_report") => Line::Report,
            Some("task_suggestions") if super::asked::suggestions(it).is_some() => Line::Suggestions,
            Some("task_suggestions") | None => Line::Notice,
            Some(_) => Line::Text,
        },
        "compaction" => |it| Line::Compact(it, None),
        "turn_result" => {
            let quiet = number(it, "num_turns") == Some(0.0) && it.ok && meta(it, "subtype").is_none_or(|s| s == "success");
            if let Some(Line::Compact(_, end)) = out.last_mut().filter(|_| quiet) {
                *end = Some(it.clone());
                return;
            }
            Line::TurnEnd
        }
        _ => return,
    };
    out.push(line(it.clone()));
}

/// The thread's lines, oldest first, with each request where it was asked.
pub fn timeline(items: &[Arc<Item>], requests: &[Arc<Request>]) -> Vec<Line> {
    lines_of(items, requests, None)
}

/// The lines of the thread, or of the subagent that the call `parent` started. The thread has all that is asked in it.
pub fn lines_of(items: &[Arc<Item>], requests: &[Arc<Request>], parent: Option<&str>) -> Vec<Line> {
    let mut asked: Vec<&Arc<Request>> = requests.iter().filter(|r| parent.is_none() || r.parent_id.as_deref() == parent).collect();
    asked.sort_by(|a, b| match (asked_at(a), asked_at(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        _ => a.created_at.as_deref().unwrap_or("").cmp(b.created_at.as_deref().unwrap_or("")),
    });
    let mut asked = asked.into_iter().peekable();
    let mut out = Vec::with_capacity(items.len());
    for it in items.iter().filter(|it| it.parent_id.as_deref() == parent) {
        while let Some(r) = asked.next_if(|r| before(r, it)) {
            out.push(Line::Request(r.clone()));
        }
        put(&mut out, it);
    }
    out.extend(asked.map(|r| Line::Request(r.clone())));
    out
}

/// How a request stands: `pending`, `allowed`, `denied`, `answered`, `expired`, `replaced` or `replied`.
pub fn request_status(r: &Request) -> &str {
    if let Some(said) = r.metadata.get("status").and_then(Value::as_str).filter(|s| *s != "pending" || r.resolution.is_none()) {
        return said;
    }
    let Some(end) = &r.resolution else { return "pending" };
    let why = end.message.as_deref().unwrap_or("");
    match end.outcome.as_str() {
        "allow" => "allowed",
        "answer" => "answered",
        "deny" => "denied",
        _ if why.starts_with("Replaced") => "replaced",
        _ if r.kind_of != "question" || why.starts_with("Expired") => "expired",
        _ => "replied",
    }
}

/// What a person answered to the question of `r` that is `nth`, with their own words last.
pub fn answer_of(r: &Request, nth: usize) -> Vec<String> {
    let texts = |v: &Value| v.as_array().map(|l| l.iter().filter_map(|x| x.as_str().filter(|s| !s.is_empty()).map(str::to_owned)).collect::<Vec<_>>());
    if let Some(answer) = r.metadata.get("answers").and_then(|a| a.get(nth)).and_then(texts) {
        return answer;
    }
    if let Some(answer) = r.metadata.get("answer") {
        let own = answer.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()).map(str::to_owned);
        return answer.get("choices").and_then(texts).unwrap_or_default().into_iter().chain(own).collect();
    }
    let given = r.resolution.as_ref().map(|end| &end.answers);
    let asked = r.questions.get(nth).map(|q| q.id.as_str()).unwrap_or_default();
    given.and_then(|g| g.get(asked)).cloned().unwrap_or_default()
}

/// A plan's own title, and the plan without it: `# Plan: x` is said by the card.
pub fn plan_parts(plan: &str) -> (Option<&str>, &str) {
    let text = plan.trim_start();
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let Some(title) = first.strip_prefix("# ") else { return (None, plan) };
    let title = title.trim();
    let bare = title.get(..5).filter(|p| p.eq_ignore_ascii_case("plan:")).map_or(title, |p| title[p.len()..].trim());
    (Some(bare).filter(|t| !t.is_empty()), rest.trim_start_matches('\n'))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn item(id: &str, kind: &str, more: Value) -> Arc<Item> {
        let mut v = json!({ "id": id, "type": kind });
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(serde_json::from_value(v).unwrap())
    }

    fn request(v: Value) -> Arc<Request> {
        Arc::new(serde_json::from_value(v).unwrap())
    }

    fn said(lines: &[Line]) -> Vec<String> {
        let kind = |l: &Line| {
            match l {
                Line::User(_) => "user",
                Line::Text(_) => "text",
                Line::Thinking(_) => "thinking",
                Line::Tools(c) => return format!("tools×{}", c.len()),
                Line::Made(_) => "made",
                Line::Notice(_) => "notice",
                Line::Report(_) => "report",
                Line::Suggestions(_) => "suggestions",
                Line::Compact(_, None) => "compact",
                Line::Compact(..) => "compact+end",
                Line::TurnEnd(_) => "end",
                Line::Request(_) => "request",
                Line::Turn(_) => "turn",
            }
            .to_owned()
        };
        lines.iter().map(kind).collect()
    }

    #[test]
    fn shows_everything_in_order_and_runs_of_tools_together() {
        let text = |t: &str| json!({ "text": t });
        let items = [
            item("legacy:1", "user_message", text("go")),
            item("legacy:2", "notice", text("Setting up worktree…")),
            item("legacy:3", "reasoning", text("hm")),
            item("t1", "tool_call", json!({ "name": "Bash" })),
            item("t2", "tool_call", json!({ "name": "Read" })),
            item("t3", "tool_call", json!({ "name": "Read", "parent_id": "t2" })),
            item("t4", "tool_call", json!({ "name": "generate_image", "kind": "mcp", "server": "images" })),
            item("t5", "tool_call", json!({ "name": "Bash" })),
            item("legacy:6", "assistant_message", text("done")),
            item("legacy:7", "assistant_message", json!({ "text": "done", "metadata": { "from_result": true } })),
            item("legacy:8", "turn_result", json!({ "ok": true, "metadata": { "num_turns": 1 } })),
            item("legacy:9", "compaction", json!({ "trigger": "auto" })),
            item("legacy:10", "turn_result", json!({ "ok": true, "metadata": { "num_turns": 0 } })),
            item("legacy:11", "notice", json!({ "code": "interrupted", "text": "x" })),
            item("legacy:12", "notice", json!({ "code": "routine_report", "text": "x" })),
        ];
        assert_eq!(said(&timeline(&items, &[])), ["user", "notice", "thinking", "tools×2", "made", "tools×1", "text", "end", "compact+end", "report"]);
    }

    #[test]
    fn a_request_stands_where_it_was_asked() {
        let items = [item("legacy:1", "user_message", json!({})), item("legacy:4", "assistant_message", json!({ "text": "x" }))];
        let asked = |id: u64| request(json!({ "id": format!("r{id}"), "type": "permission", "metadata": { "message_id": id } }));
        let lines = timeline(&items, &[asked(9), asked(3)]);
        assert_eq!(lines.iter().map(Line::key).collect::<Vec<_>>(), ["legacy:1", "r3", "legacy:4", "r9"]);
        let dated = [item("a", "user_message", json!({ "created_at": "1" })), item("b", "assistant_message", json!({ "text": "x", "created_at": "3" }))];
        let lines = timeline(&dated, &[request(json!({ "id": "r", "created_at": "2" }))]);
        assert_eq!(lines.iter().map(Line::key).collect::<Vec<_>>(), ["a", "r", "b"]);
    }

    #[test]
    fn a_request_says_how_it_ended() {
        let status = |v: Value| request_status(&request(v)).to_owned();
        assert_eq!(status(json!({ "id": "a" })), "pending");
        assert_eq!(status(json!({ "id": "a", "metadata": { "status": "expired" } })), "expired");
        assert_eq!(status(json!({ "id": "a", "metadata": { "status": "pending" }, "resolution": { "outcome": "allow" } })), "allowed");
        assert_eq!(status(json!({ "id": "a", "type": "question", "resolution": { "outcome": "cancel", "message": "Replaced by" } })), "replaced");
        let answered = json!({ "id": "a", "questions": [{ "id": "q" }], "resolution": { "outcome": "answer", "answers": { "q": ["x", "own"] } } });
        assert_eq!(answer_of(&request(answered), 0), ["x", "own"]);
        assert_eq!(answer_of(&request(json!({ "id": "a", "metadata": { "answers": [["x"], ["y", ""]] } })), 1), ["y"]);
        assert_eq!(answer_of(&request(json!({ "id": "a", "metadata": { "answer": { "choices": ["x"], "text": "z" } } })), 0), ["x", "z"]);
    }

    #[test]
    fn a_plans_title_is_told_apart_from_the_plan() {
        assert_eq!(plan_parts("# Plan: fake things\n\n1. Do it"), (Some("fake things"), "1. Do it"));
        assert_eq!(plan_parts("# Ship\nnow"), (Some("Ship"), "now"));
        assert_eq!(plan_parts("1. Do it"), (None, "1. Do it"));
    }
}
