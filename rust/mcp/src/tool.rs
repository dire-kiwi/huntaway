//! The frame every tool of the board's MCP servers is defined in (mcp/tool.ts; docs/plan/07-agents.md, Board tools):
//! the servers' names, who is calling, how a call comes out, and the argument check every call goes through first.

use huntaway_store::datadir::run::McpRunSettings;
use huntaway_store::rows::task::TaskRow;
use serde_json::{Map, Value};

use crate::Run;

/// The board's own MCP servers: its own tools, GitHub through `gh`, the host's desktop, its Spaces, the task's browser.
pub const BUILT_IN_SERVERS: [&str; 5] = ["huntaway", "gh", "desktop", "spaces", "browser"];

/// The board's own server.
pub const BOARD_SERVER: &str = "huntaway";

pub fn is_built_in(server: &str) -> bool {
    BUILT_IN_SERVERS.contains(&server)
}

/// A name a server may have (`ServerName`): `^[a-z][a-z0-9_]{0,31}$`.
pub fn is_server_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b[1..]
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Which of the board's tools a run is offered (packages/shared `ToolAudience`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// A review thread's run: the reviewers' tools.
    Review,
    /// A learning thread's: all but the reviewers' only, the learning ones too.
    Learning,
    /// Any other: all but the reviewers' only and the learning ones.
    Thread,
}

impl Audience {
    /// A task's runs' (`audienceOf`).
    pub fn of(task: &TaskRow) -> Audience {
        use huntaway_store::rows::json::{TaskKind, TaskType};
        if task.kind == TaskKind::Review {
            Audience::Review
        } else if task.task_type == Some(TaskType::Learning) {
            Audience::Learning
        } else {
            Audience::Thread
        }
    }

    /// A run's, as its launch recorded it (`recordedAudience`: `mcp-run.json`'s `review` and `learning`).
    pub fn recorded(settings: &McpRunSettings) -> Audience {
        if settings.review {
            Audience::Review
        } else if settings.learning {
            Audience::Learning
        } else {
            Audience::Thread
        }
    }
}

/// The caller's profile as the tools read it: its id here (None: this host has none of that name) and its name.
#[derive(Debug, Clone, PartialEq)]
pub struct CallerProfile {
    pub id: Option<String>,
    pub name: String,
}

/// Who is calling (`McpCaller`; docs/plan/07-agents.md, Who the caller is): the run the call came from, its task, and
/// the task's profile, with the call's id. An agent on another host (7.4) has no run or task here.
#[derive(Debug, Clone)]
pub struct Caller {
    pub call_id: String,
    pub server: String,
    pub run: Option<Run>,
    pub task: Option<TaskRow>,
    pub profile: CallerProfile,
    /// The thread's permission mode at the call (`default`, `plan`, `acceptEdits`…): its own, else its project's,
    /// else the host's default.
    pub mode: String,
    /// The hops of the caller's turn: a message it sends another task's agent goes one further.
    pub hops: i64,
}

impl Caller {
    /// The caller's run and task, if its agent runs on this host.
    pub fn local(&self) -> Option<(&Run, &TaskRow)> {
        Some((self.run.as_ref()?, self.task.as_ref()?))
    }
}

/// The tools that act for the calling agent's own thread, which only its own host can run (`THREAD_TOOLS`).
pub const THREAD_TOOLS: &[&str] = &[
    "permission_prompt",
    "request_user_input",
    "finish_work",
    "request_connection",
    "suggest_task_actions",
    "submit_review",
    "wait",
    "background_wait",
    "track_work",
    "untrack_work",
    "list_tracked_work",
    "html_preview",
    "html_render",
    "learning_get",
    "learning_set",
    "quiz_ask",
    "quiz_prepare",
    "quiz_hint",
    "quiz_mark",
    "learning_finish",
];

/// What a thread tool tells an agent on another host.
pub fn only_on_its_host(tool: &str) -> String {
    format!("{tool} only works on the host the agent runs on")
}

/// The caller as one on this host, or the refusal a thread tool gives an agent on another (`ownThread`).
pub fn own_thread<'a>(caller: &'a Caller, tool: &str) -> Result<(&'a Run, &'a TaskRow), ToolError> {
    caller
        .local()
        .ok_or_else(|| ToolError::other(only_on_its_host(tool)))
}

/// Why a tool failed, as the agent is told. `not_found`: what it names is not on this host (so linked hosts may be
/// asked, M7); anything else is a refusal or a failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    pub message: String,
    pub not_found: bool,
    /// The tool failed in a way it doesn't name (an Effect defect): logged, and the agent told "The board failed
    /// running <tool>: <message>".
    pub defect: bool,
}

impl ToolError {
    pub fn other(message: impl Into<String>) -> ToolError {
        ToolError {
            message: message.into(),
            not_found: false,
            defect: false,
        }
    }

    pub fn not_found(message: impl Into<String>) -> ToolError {
        ToolError {
            message: message.into(),
            not_found: true,
            defect: false,
        }
    }

    /// A failure the tool doesn't name: `message` is the first line of what went wrong (`Error: the test tool died`).
    pub fn defect(message: impl Into<String>) -> ToolError {
        ToolError {
            message: message.into(),
            not_found: false,
            defect: true,
        }
    }
}

/// A database that can't be read is the board failing.
impl From<rusqlite::Error> for ToolError {
    fn from(e: rusqlite::Error) -> ToolError {
        ToolError::defect(format!("Error: database: {e}"))
    }
}

/// How a call came out: the tool's result as JSON, or the message of its error. What `mcp_calls` records.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolResult {
    Ok(Value),
    /// `not_found`: what it names isn't on this host; not recorded, so unset on a call answered again.
    Err {
        message: String,
        not_found: bool,
    },
}

impl ToolResult {
    pub fn err(message: impl Into<String>) -> ToolResult {
        ToolResult::Err {
            message: message.into(),
            not_found: false,
        }
    }

    pub fn is_ok(&self) -> bool {
        matches!(self, ToolResult::Ok(_))
    }
}

/// A tool's argument names (sorted as JavaScript sorts them) and the required ones, from its JSON Schema
/// (`toolArguments`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolArguments {
    pub names: Vec<String>,
    pub required: Vec<String>,
}

/// JavaScript's default sort: by UTF-16 code units.
pub fn js_sort(names: &mut [String]) {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

impl ToolArguments {
    pub fn of(input_schema: &Value) -> ToolArguments {
        let mut names: Vec<String> = input_schema
            .get("properties")
            .and_then(Value::as_object)
            .map(|p| crate::js::keys(p).into_iter().cloned().collect())
            .unwrap_or_default();
        js_sort(&mut names);
        let required = input_schema
            .get("required")
            .and_then(Value::as_array)
            .map(|r| {
                r.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        ToolArguments { names, required }
    }
}

const HINT: &str =
    "If you haven't loaded this tool's schema (e.g. with ToolSearch), load it first.";

/// Checks an agent's arguments for `tool` (`checkArgs`; docs/plan/inventory/03-mcp.md 2.3): an argument the tool
/// doesn't have, or a missing or blank required one, is an error that names the tool's arguments. `host` is always
/// allowed (it picks a linked host). Gives the arguments as an object (none: `{}`).
pub fn check_args(
    tool: &str,
    shape: &ToolArguments,
    args: &Value,
) -> Result<Map<String, Value>, ToolError> {
    let names = shape.names.join(", ");
    let given = match args {
        Value::Null => Map::new(),
        Value::Object(o) => o.clone(),
        _ => {
            return Err(ToolError::other(format!(
                "{tool}'s arguments must be an object"
            )));
        }
    };
    let mut keys: Vec<String> = given.keys().cloned().collect();
    js_sort(&mut keys);
    if let Some(extra) = keys
        .iter()
        .find(|k| !shape.names.contains(k) && *k != "host")
    {
        let quoted = serde_json::to_string(extra).unwrap_or_default();
        return Err(ToolError::other(format!(
            "{tool} has no argument {quoted}; its arguments are {names}. {HINT}"
        )));
    }
    for name in &shape.required {
        let blank = match given.get(name) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty(),
            Some(_) => false,
        };
        if blank {
            return Err(ToolError::other(format!(
                "{tool} needs {name} (its arguments are {names}). {HINT}"
            )));
        }
    }
    Ok(given)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn echo() -> ToolArguments {
        ToolArguments::of(
            &json!({"type": "object", "properties": {"text": {}, "n": {}}, "required": ["text"]}),
        )
    }

    #[test]
    fn a_guessed_argument_name_says_what_the_tool_takes() {
        let e = |args: Value| check_args("test_echo", &echo(), &args).unwrap_err().message;
        assert_eq!(
            e(json!({"txt": "a"})),
            format!("test_echo has no argument \"txt\"; its arguments are n, text. {HINT}")
        );
        assert_eq!(
            e(json!({})),
            format!("test_echo needs text (its arguments are n, text). {HINT}")
        );
        assert_eq!(
            e(json!({"text": ""})),
            format!("test_echo needs text (its arguments are n, text). {HINT}")
        );
        assert_eq!(
            e(Value::Null),
            format!("test_echo needs text (its arguments are n, text). {HINT}")
        );
        assert_eq!(e(json!(["a"])), "test_echo's arguments must be an object");
        assert_eq!(e(json!("a")), "test_echo's arguments must be an object");
        // `host` is anyone's; the given arguments come back as they were.
        assert_eq!(
            check_args("test_echo", &echo(), &json!({"text": "a", "host": "h"})).unwrap(),
            json!({"text": "a", "host": "h"})
                .as_object()
                .unwrap()
                .clone()
        );
        assert!(
            check_args("finish_work", &ToolArguments::default(), &Value::Null)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn server_names() {
        assert!(
            is_server_name("huntaway") && is_server_name("a_1") && is_server_name(&"a".repeat(32))
        );
        for bad in ["", "Gh", "1a", "a-b", &"a".repeat(33)] {
            assert!(!is_server_name(bad), "{bad}");
        }
        assert!(is_built_in("browser") && !is_built_in("docs"));
    }
}
