//! What a thread shows, row by row. Ported from apps/mobile/src/logic/thread.ts and the parts of
//! packages/client/src/logic.ts a task's screen uses. A row keeps the item it draws rather than a copy of its text, so
//! the rows of a long thread cost little to make again.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;

use super::pages::{DocRef, published_doc};
use super::rows::Drawn;
use crate::model::{Host, Item, Profile, Request, Status, Task, Todo};

#[derive(Clone, Debug)]
pub enum Row {
    User(Arc<Item>),
    Text(Arc<Item>),
    /// A run that failed.
    Failed(Arc<Item>),
    Notice(Arc<Item>),
    /// What a routine reported.
    Report(Arc<Item>),
    /// Tool calls with nothing shown between them.
    Tools(Vec<Arc<Item>>),
    Doc(Arc<Item>, DocRef),
    Request(Arc<Request>),
}

impl Row {
    pub fn key(&self) -> Cow<'_, str> {
        match self {
            Self::User(it) | Self::Text(it) | Self::Failed(it) | Self::Notice(it) | Self::Report(it) | Self::Doc(it, _) => Cow::Borrowed(&it.id),
            Self::Tools(calls) => Cow::Owned(format!("tools:{}", calls.first().map_or("", |c| &c.id))),
            Self::Request(r) => Cow::Borrowed(&r.id),
        }
    }
}

impl Drawn for Row {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::User(a), Self::User(b))
            | (Self::Text(a), Self::Text(b))
            | (Self::Failed(a), Self::Failed(b))
            | (Self::Notice(a), Self::Notice(b))
            | (Self::Report(a), Self::Report(b))
            | (Self::Doc(a, _), Self::Doc(b, _)) => Arc::ptr_eq(a, b),
            (Self::Tools(a), Self::Tools(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b)),
            (Self::Request(a), Self::Request(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// A text field of an item's metadata.
pub fn meta<'a>(it: &'a Item, key: &str) -> Option<&'a str> {
    it.metadata.get(key)?.as_str()
}

pub fn meta_of<'a>(r: &'a Request, key: &str) -> Option<&'a str> {
    r.metadata.get(key)?.as_str()
}

/// A tool's whole name, with the server it is on.
fn whole_name(kind: &str, server: Option<&str>, name: &str) -> String {
    match (kind, server) {
        ("mcp", Some(server)) => format!("mcp__{server}__{name}"),
        ("app", _) => format!("mcp__app__{name}"),
        _ => name.to_owned(),
    }
}

pub fn tool_name(it: &Item) -> String {
    whole_name(&it.kind, it.server.as_deref(), &it.name)
}

/// The tool a permission is asked for. Whose it is matters to the answer, so an MCP server's tool
/// never goes by its own name only.
pub fn asked_tool(r: &Request) -> String {
    if let Some(whole) = meta_of(r, "tool_name").filter(|n| !n.is_empty()) {
        return whole.to_owned();
    }
    if r.kind == "app" {
        return r.name.clone();
    }
    whole_name(&r.kind, r.server.as_deref(), &r.name)
}

pub fn short_tool_name(name: &str) -> &str {
    if name.starts_with("mcp__") { name.rsplit("__").next().unwrap_or(name) } else { name }
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max { text.to_owned() } else { text.chars().take(max - 1).chain(['…']).collect() }
}

pub fn tool_summary(it: &Item) -> String {
    let changed = it.changes.first().map(|c| &c.path);
    let said = it.command.as_ref().or(it.path.as_ref()).or(changed).or(it.query.as_ref()).or(it.url.as_ref()).or(it.title.as_ref());
    cut(said.map_or("", |s| s.trim().lines().next().unwrap_or("")), 90)
}

/// The part of a tool's input that says what it would do.
pub fn input_text(input: &Value) -> String {
    ["command", "file_path", "path", "url", "query", "description", "prompt"]
        .iter()
        .find_map(|f| input.get(f)?.as_str().filter(|v| !v.trim().is_empty()))
        .map_or_else(String::new, |v| cut(v, 400))
}

pub fn is_open(r: &Request) -> bool {
    r.resolution.is_none()
}

/// A question asked with the board's own tool, which `threads.answerQuestion` answers.
pub fn is_board_question(r: &Request) -> bool {
    r.kind_of == "question" && r.id.starts_with("legacy:") && meta_of(r, "tool_name").is_none()
}

fn row_of(it: &Arc<Item>) -> Option<Row> {
    let row = |of: fn(Arc<Item>) -> Row| Some(of(it.clone()));
    let said = !it.text.trim().is_empty();
    match it.kind_of.as_str() {
        "user_message" if said => row(Row::User),
        "assistant_message" if said && it.metadata.get("from_result") != Some(&Value::Bool(true)) => row(Row::Text),
        "notice" => match it.code.as_deref() {
            Some("interrupted") => None,
            Some("routine_report") => row(Row::Report),
            Some(_) if it.level == "error" => row(Row::Text),
            _ => row(Row::Notice),
        },
        "turn_result" if !it.ok && !it.interrupted => row(Row::Failed),
        "tool_call" => {
            let published = it.kind == "mcp" && it.server.as_deref() == Some("docs") && it.name == "publish_document" && it.status == "completed";
            let doc = it.result.as_ref().filter(|_| published).and_then(|r| published_doc(&r.content));
            Some(doc.map_or_else(|| Row::Tools(vec![it.clone()]), |doc| Row::Doc(it.clone(), doc)))
        }
        _ => None,
    }
}

/// What the agent said last, whole: one kept from an earlier board can be in several parts.
pub fn last_reply(items: &[Arc<Item>]) -> Option<String> {
    let said = || items.iter().filter(|it| it.kind_of == "assistant_message" && it.parent_id.is_none());
    let message = |id: &str| id.strip_prefix("legacy:").map(|n| n.split(':').next().unwrap_or_default().to_owned());
    let last = said().next_back()?;
    let text = match message(&last.id) {
        None => last.text.clone(),
        Some(of) => said().filter(|it| message(&it.id).as_ref() == Some(&of)).map(|it| it.text.as_str()).collect::<Vec<_>>().join("\n"),
    };
    Some(text).filter(|text| !text.trim().is_empty())
}

/// The thread's rows, oldest first: a request after the tool call that asked it, or where it came in time, and tool
/// calls next to each other in one row.
pub fn thread_rows(items: &[Arc<Item>], requests: &[Arc<Request>]) -> Vec<Row> {
    let shown = || items.iter().filter(|it| it.parent_id.is_none());
    let calls: HashSet<&str> = shown().filter(|it| it.kind_of == "tool_call").map(|it| it.id.as_str()).collect();
    let (by_call, loose): (Vec<_>, Vec<_>) =
        requests.iter().filter(|r| r.parent_id.is_none()).partition(|r| r.tool_call_id.as_deref().is_some_and(|id| calls.contains(id)));
    let mut loose = loose.into_iter().peekable();
    let mut out: Vec<Row> = Vec::with_capacity(items.len());
    for it in shown() {
        let earlier = |r: &&Arc<Request>| matches!((&r.created_at, &it.created_at), (Some(r), Some(it)) if r < it);
        while let Some(r) = loose.next_if(earlier) {
            out.push(Row::Request(r.clone()));
        }
        match (row_of(it), out.last_mut()) {
            (Some(Row::Tools(call)), Some(Row::Tools(run))) => run.extend(call),
            (Some(row), _) => out.push(row),
            (None, _) => {}
        }
        if it.kind_of == "tool_call" {
            out.extend(by_call.iter().filter(|r| r.tool_call_id.as_ref() == Some(&it.id)).map(|r| Row::Request(Arc::clone(r))));
        }
    }
    out.extend(loose.map(|r| Row::Request(r.clone())));
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolsSummary {
    pub label: String,
    pub running: bool,
    pub failed: usize,
}

pub fn tools_summary(calls: &[Arc<Item>]) -> ToolsSummary {
    let failed = calls.iter().filter(|c| matches!(c.status.as_str(), "failed" | "denied")).count();
    let steps = if calls.len() == 1 { "1 step".to_owned() } else { format!("{} steps", calls.len()) };
    ToolsSummary {
        label: if failed == 0 { steps } else { format!("{steps}, {failed} failed") },
        running: calls.iter().any(|c| matches!(c.status.as_str(), "running" | "pending")),
        failed,
    }
}

/// What is left in a field after `sent` went from it, with what was typed meanwhile kept.
pub fn after_send<'a>(typed: &'a str, sent: &str) -> &'a str {
    if sent.is_empty() { typed } else { typed.strip_prefix(sent).map_or(typed, str::trim_start) }
}

/// The unfinished todos that hold a task in progress when it is moved to `to`.
pub fn held_todos(t: &Task, to: Status) -> Vec<Todo> {
    if t.status != Status::InProgress || matches!(to, Status::InProgress | Status::NeedsAttention) {
        return Vec::new();
    }
    t.todos.iter().filter(|x| x.status != "completed").cloned().collect()
}

/// Where a profile's assistant runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AssistantHome {
    At {
        host: String,
        profile: String,
    },
    /// Its host isn't connected.
    Offline,
    /// Its host has no profile of this name.
    NoProfile,
}

pub fn assistant_home(profiles: &[Profile], hosts: &[Host], name: &str) -> Option<AssistantHome> {
    let local = hosts.iter().find(|h| h.local).map(|h| h.id.as_str());
    let on = |host: &str| profiles.iter().find(|p| p.name == name && p.host_id == host);
    let at = |p: &Profile| AssistantHome::At { host: p.host_id.clone(), profile: p.id.clone() };
    let connected = |id: &str| hosts.iter().any(|h| h.id == id && h.connected);
    let picked = local.and_then(on).and_then(|p| p.assistant_host.as_deref()).filter(|h| !h.is_empty() && Some(*h) != local);
    if let Some(host) = picked {
        return Some(if connected(host) { on(host).map_or(AssistantHome::NoProfile, at) } else { AssistantHome::Offline });
    }
    let homes = || profiles.iter().filter(|p| p.name == name && connected(&p.host_id));
    homes().find(|p| Some(p.host_id.as_str()) == local).or_else(|| homes().next()).map(at)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn item(value: Value) -> Arc<Item> {
        Arc::new(serde_json::from_value(value).expect("an item"))
    }

    fn at(n: u32) -> String {
        format!("2026-11-15T10:00:{n:02}.000Z")
    }

    fn user(id: &str, text: &str, n: u32) -> Arc<Item> {
        item(json!({ "id": id, "type": "user_message", "text": text, "created_at": at(n) }))
    }

    fn said(id: &str, text: &str, n: u32) -> Arc<Item> {
        item(json!({ "id": id, "type": "assistant_message", "text": text, "created_at": at(n) }))
    }

    fn call(id: &str, n: u32, status: &str) -> Arc<Item> {
        item(json!({
            "id": id, "type": "tool_call", "name": "Bash", "kind": "shell", "input": {}, "status": status,
            "command": "ls -la\nmore", "created_at": at(n)
        }))
    }

    fn prompt(id: &str, call: Option<&str>, n: u32) -> Arc<Request> {
        let value = json!({ "id": id, "type": "permission", "name": "Bash", "input": {}, "created_at": at(n), "tool_call_id": call });
        Arc::new(serde_json::from_value(value).expect("a request"))
    }

    fn keys(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| r.key().into_owned()).collect()
    }

    #[test]
    fn orders_prompts_and_filters_noise() {
        let items = [
            user("u1", "hello", 1),
            said("a1", "Looking", 3),
            call("c1", 4, "running"),
            item(json!({ "id": "sub", "type": "assistant_message", "text": "a subagent's", "parent_id": "c1" })),
            user("u2", "  ", 6),
            item(json!({ "id": "r", "type": "turn_result", "ok": false, "error": "boom", "created_at": at(7) })),
            item(json!({ "id": "i", "type": "turn_result", "ok": false, "interrupted": true })),
        ];
        let rows = thread_rows(&items, &[prompt("p-loose", None, 2), prompt("p-call", Some("c1"), 5), prompt("p-late", None, 9)]);
        assert_eq!(keys(&rows), ["u1", "p-loose", "a1", "tools:c1", "p-call", "r", "p-late"]);
        assert_eq!((tool_name(&items[2]).as_str(), tool_summary(&items[2]).as_str()), ("Bash", "ls -la"));
        assert_eq!((short_tool_name("mcp__huntaway__list_tasks"), short_tool_name("Bash")), ("list_tasks", "Bash"));
    }

    #[test]
    fn folds_tool_runs() {
        let items = [user("u1", "go", 1), call("c1", 2, "completed"), call("c2", 3, "failed"), said("a1", "Half way", 4), call("c3", 5, "running")];
        let rows = thread_rows(&items, &[]);
        assert_eq!(keys(&rows), ["u1", "tools:c1", "a1", "tools:c3"]);
        let (Row::Tools(run), Row::Tools(last)) = (&rows[1], &rows[3]) else { panic!("{rows:?}") };
        assert_eq!(tools_summary(run), ToolsSummary { label: "2 steps, 1 failed".into(), running: false, failed: 1 });
        assert_eq!(tools_summary(last), ToolsSummary { label: "1 step".into(), running: true, failed: 0 });
    }

    #[test]
    fn the_last_reply_is_whole() {
        let said = |id: &str, text: &str, parent: Option<&str>| -> Arc<Item> {
            Arc::new(serde_json::from_value(serde_json::json!({ "id": id, "type": "assistant_message", "text": text, "parent_id": parent })).unwrap())
        };
        assert_eq!(last_reply(&[]), None);
        assert_eq!(last_reply(&[said("a", "one", None), said("b", "two", None), said("c", "a subagent's", Some("x"))]).as_deref(), Some("two"));
        let old = [said("legacy:4", "one", None), said("legacy:41:0", "two", None), said("legacy:41:2", "three", None)];
        assert_eq!(last_reply(&old).as_deref(), Some("two\nthree"));
    }

    #[test]
    fn a_published_document_is_a_row_of_its_own() {
        let publish = |id: &str, status: &str, content: &str| {
            item(json!({
                "id": id, "type": "tool_call", "name": "publish_document", "kind": "mcp", "server": "docs", "input": {}, "status": status,
                "result": { "content": content }, "created_at": at(1)
            }))
        };
        let done = publish("c1", "completed", r#"{"slug":"plan","version":2,"url":"http://127.0.0.1:7879/docs/p1/d/plan/"}"#);
        let rows = thread_rows(&[done, publish("c2", "failed", "no")], &[]);
        assert_eq!(keys(&rows), ["c1", "tools:c2"]);
        let Row::Doc(_, doc) = &rows[0] else { panic!("{rows:?}") };
        assert_eq!((doc.page.plugin.as_str(), doc.page.path.as_str(), doc.slug.as_str()), ("docs", "p1/d/plan/", "plan"));
        assert_eq!(doc.version, Some(2));
    }

    #[test]
    fn notices_are_told_apart() {
        let notice = |id: &str, level: &str, code: Option<&str>| item(json!({ "id": id, "type": "notice", "level": level, "code": code, "text": "x" }));
        let given = [notice("n", "info", None), notice("i", "info", Some("interrupted")), notice("e", "error", Some("overloaded"))];
        let rows = thread_rows(&given, &[]);
        assert!(matches!(&rows[..], [Row::Notice(_), Row::Text(_)]), "{rows:?}");
        let rows = thread_rows(&[notice("r", "info", Some("routine_report"))], &[]);
        assert!(matches!(&rows[..], [Row::Report(_)]));
    }

    #[test]
    fn says_what_a_tool_would_do() {
        assert_eq!(input_text(&json!({ "command": " ", "path": "/tmp/a" })), "/tmp/a");
        assert_eq!(input_text(&json!({ "prompt": "é".repeat(500) })).chars().count(), 400);
        assert_eq!(input_text(&Value::Null), "");
    }

    #[test]
    fn keeps_what_was_typed_while_sending() {
        assert_eq!(after_send("hello there", "hello"), "there");
        assert_eq!(after_send("hello", "hello"), "");
        assert_eq!(after_send("other", "hello"), "other");
    }

    #[test]
    fn todos_hold_a_task_in_progress() {
        let todo = |text: &str, status: &str| Todo { text: text.into(), status: status.into() };
        let t = Task { status: Status::InProgress, todos: vec![todo("a", "completed"), todo("b", "pending")], ..Task::default() };
        assert_eq!(held_todos(&t, Status::InReview), [todo("b", "pending")]);
        assert!(held_todos(&t, Status::NeedsAttention).is_empty());
        assert!(held_todos(&Task { status: Status::Todo, ..t }, Status::Done).is_empty());
    }

    #[test]
    fn finds_the_assistants_host() {
        let host = |id: &str, local: bool, connected: bool| Host { id: id.into(), local, connected, ..Host::default() };
        let profile = |host: &str, id: &str, assistant: Option<&str>| Profile {
            host_id: host.into(),
            id: id.into(),
            name: "Work".into(),
            assistant_host: assistant.map(Into::into),
            ..Profile::default()
        };
        let home = |host: &str, profile: &str| Some(AssistantHome::At { host: host.into(), profile: profile.into() });
        let hosts = [host("b", false, true), host("a", true, true), host("c", false, false)];
        assert_eq!(assistant_home(&[profile("b", "2", None), profile("a", "1", None)], &hosts, "Work"), home("a", "1"));
        assert_eq!(assistant_home(&[profile("a", "1", Some("b")), profile("b", "2", None)], &hosts, "Work"), home("b", "2"));
        assert_eq!(assistant_home(&[profile("a", "1", Some("b"))], &hosts, "Work"), Some(AssistantHome::NoProfile));
        assert_eq!(assistant_home(&[profile("a", "1", Some("c"))], &hosts, "Work"), Some(AssistantHome::Offline));
        assert_eq!(assistant_home(&[profile("c", "3", None)], &hosts, "Work"), None);
    }
}
