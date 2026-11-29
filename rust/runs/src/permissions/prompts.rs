//! The plain part of permission prompts (apps/server/src/permissions/prompts.ts): what a prompt waits for, what its
//! mode decides, and how a question's answers are checked and given to the agent. No I/O; [`super::Permissions`] uses
//! them.

use huntaway_protocol::contracts::{Effort, PermissionMode};
use huntaway_protocol::thread::ThreadMetadata;
use huntaway_store::rows::permission::PromptRow;
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::js::object;

/// Why a request wasn't answered: its run ended or its thread was deleted first.
pub const EXPIRED: &str = "Request expired";

/// Why a request from a routine run wasn't answered: nobody did in time (the sweeper).
pub const EXPIRED_UNANSWERED: &str = "Nobody answered this in time, so it was denied. Carry on without this action, and say in your report what you couldn't do and why.";

/// What the agent is told of a prompt the user skipped: they sent the thread a message instead of answering it, which
/// it reads next.
pub const SKIPPED: &str = "Skipped: the user did not approve this. They sent you a new message instead of answering, so read it now, and don't retry this unless their message asks you to.";

pub const DONT_ASK_DENIAL: &str = "Denied automatically: this thread is in \"Don't ask\" mode.";

/// Why `permissions.answer`'s `input` is refused (HE-23).
pub const EDIT_REFUSED: &str =
    "only a tool call of a Claude Code run, allowed, takes an edited input";

/// What the agent is told of a denial without a message.
pub const DENIED: &str = "The user denied this action.";

/// Claude Code's tool for asking the user multiple-choice questions.
pub const ASK_USER: &str = "AskUserQuestion";
/// What Codex's questions are asked as: AskUserQuestion's input with each question's `id`, answered by id.
pub const CODEX_QUESTIONS: &str = "request_user_input";
/// Claude Code's tool for presenting a plan in plan mode.
pub const EXIT_PLAN: &str = "ExitPlanMode";

/// A prompt's kind (`permission_requests.kind`): a tool call, or one of the board's own approvals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Tool,
    Project,
    DeleteTask,
    Automation,
}

impl PromptKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PromptKind::Tool => "tool",
            PromptKind::Project => "project",
            PromptKind::DeleteTask => "delete_task",
            PromptKind::Automation => "automation",
        }
    }
}

/// Claude Code's `setMode` permission update, which a plan approved into a mode carries.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SetMode {
    pub r#type: &'static str,
    pub mode: PermissionMode,
    pub destination: &'static str,
}

/// What the agent is told: Claude Code's `can_use_tool` answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Allow {
        updated_input: Value,
        updated_permissions: Option<Vec<SetMode>>,
    },
    Deny {
        message: String,
    },
}

impl Decision {
    pub fn is_allow(&self) -> bool {
        matches!(self, Decision::Allow { .. })
    }

    /// As Claude Code takes it: `{behavior, updatedInput[, updatedPermissions]}` or `{behavior, message}`.
    pub fn json(&self) -> Value {
        match self {
            Decision::Allow {
                updated_input,
                updated_permissions,
            } => {
                let mut out = json!({ "behavior": "allow", "updatedInput": updated_input });
                if let Some(p) = updated_permissions {
                    out["updatedPermissions"] = serde_json::to_value(p).unwrap_or(Value::Null);
                }
                out
            }
            Decision::Deny { message } => json!({ "behavior": "deny", "message": message }),
        }
    }
}

pub fn allow(input: Value) -> Decision {
    Decision::Allow {
        updated_input: input,
        updated_permissions: None,
    }
}

pub fn deny(message: impl Into<String>) -> Decision {
    Decision::Deny {
        message: message.into(),
    }
}

/// Whether prompts for `tool` ask the user questions: only the user answers them, whatever the mode but Don't ask.
pub fn is_question(tool: &str) -> bool {
    tool == ASK_USER || tool == CODEX_QUESTIONS
}

/// Tool prompts only the user answers: Bypass doesn't allow them, and they can't be always allowed (HE-49).
pub const USER_ONLY: &[&str] = &["mcp__spaces__space_request_sign_ins"];

/// Whether only the user answers a tool prompt: questions, what an approval rule asks, and `USER_ONLY`'s.
pub fn only_the_user(tool: &str, rule: Option<&str>) -> bool {
    is_question(tool) || rule.is_some() || USER_ONLY.contains(&tool)
}

/// Whether a prompt is skipped when the user sends the thread a message: not a question or a plan.
pub fn skipped_by_message(kind: &str, tool: &str) -> bool {
    kind != "tool" || !(is_question(tool) || tool == EXIT_PLAN)
}

/// What a thread's mode decides for any prompt without asking: allow (Bypass), deny (Don't ask), or ask (None).
pub fn decision_in(mode: PermissionMode) -> Option<bool> {
    match mode {
        PermissionMode::BypassPermissions => Some(true),
        PermissionMode::DontAsk => Some(false),
        _ => None,
    }
}

/// `s` split on JavaScript's whitespace and joined by single spaces.
fn one_line(s: &str) -> String {
    s.split(is_js_space)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// A question prompt's questions.
pub fn questions_of(input: &Value) -> &[Value] {
    object(input)
        .and_then(|o| o.get("questions"))
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn text_of<'a>(q: &'a Value, key: &str) -> Option<&'a str> {
    object(q).and_then(|o| o.get(key)).and_then(Value::as_str)
}

/// What a task waiting on a prompt for `tool` says it is waiting for (its attention reason).
pub fn reason(tool: &str, input: &Value) -> String {
    if is_question(tool) {
        let questions = questions_of(input);
        let first = questions
            .iter()
            .find_map(|q| text_of(q, "question"))
            .map(one_line)
            .unwrap_or_default();
        if first.is_empty() {
            return "The agent has questions for you".to_owned();
        }
        let n = questions.len();
        if n <= 1 {
            return first;
        }
        return format!(
            "{first} (and {} more question{})",
            n - 1,
            if n == 2 { "" } else { "s" }
        );
    }
    if tool == EXIT_PLAN {
        // The plan's title, if it starts with one ("# Plan: add a cache").
        let mut title: Option<String> = None;
        if let Some(plan) = text_of(input, "plan")
            && let Some(line) = plan.split('\n').map(js_trim).find(|l| !l.is_empty())
            && let Some(rest) = line.strip_prefix('#')
        {
            let t = one_line(rest.trim_start_matches('#'));
            title = Some(match t.strip_prefix("Plan:") {
                Some(after) => js_trim(after).to_owned(),
                None => t,
            });
        }
        return match title {
            Some(t) if !t.is_empty() => format!("Plan ready for approval: {t}"),
            _ => "Plan ready for approval".to_owned(),
        };
    }
    format!("Approve {tool}?")
}

/// The question an approval of the board's own asks (its attention reason).
pub fn approval_question(kind: PromptKind, tool: &str, input: &Value) -> &'static str {
    let o = object(input);
    let workflow = o
        .and_then(|o| o.get("workflow"))
        .is_some_and(|w| !w.is_null());
    let remove = o.and_then(|o| o.get("op")).and_then(Value::as_str) == Some("delete");
    match kind {
        PromptKind::DeleteTask => "Delete a task?",
        PromptKind::Automation if workflow => {
            if remove {
                "Delete a workflow?"
            } else {
                "Approve a workflow?"
            }
        }
        PromptKind::Automation => {
            if remove {
                "Delete an automation?"
            } else {
                "Approve an automation?"
            }
        }
        PromptKind::Project if tool == "create_project" => "Add a project?",
        _ => "Approve a project change?",
    }
}

/// The kind an approval shows: `workflow` for a workflow's (asked as an automation's, with `workflow` in its input).
pub fn shown_kind(kind: &str, input: &Value) -> String {
    if kind == "automation"
        && object(input)
            .and_then(|o| o.get("workflow"))
            .is_some_and(|w| !w.is_null())
    {
        "workflow".to_owned()
    } else {
        kind.to_owned()
    }
}

/// What the thread's request carries of the row (its card's data, inventory 08 3.3), in the TypeScript's key order.
pub fn metadata_of(row: &PromptRow, permission: bool, input: &Value) -> ThreadMetadata {
    let mut m = ThreadMetadata::new();
    m.insert("tool_name".into(), json!(row.tool_name));
    if !permission {
        m.insert("input".into(), input.clone());
    }
    m.insert("request_id".into(), json!(row.id));
    m.insert("status".into(), json!(row.status.as_str()));
    if row.kind != "tool" {
        m.insert("kind".into(), json!(shown_kind(&row.kind, input)));
    }
    if let Some(at) = &row.expires_at {
        m.insert("expires_at".into(), json!(at));
    }
    if let Some(rule) = &row.rule {
        m.insert("rule".into(), json!({ "tool": rule, "decision": "ask" }));
    }
    if let Some(note) = &row.note {
        m.insert("note".into(), json!(note));
    }
    m.insert("message_id".into(), json!(row.write_no));
    m
}

/// The answers to a question prompt's questions, trimmed, checked against them: one list per question, and a question
/// that takes one answer gets at most one. Fails with why.
pub fn check_answers(input: &Value, answers: &[Vec<String>]) -> Result<Vec<Vec<String>>, String> {
    let qs = questions_of(input);
    if answers.len() != qs.len() {
        return Err(format!(
            "answers must have one list for each of the {} questions",
            qs.len()
        ));
    }
    let mut out = vec![];
    for (i, q) in qs.iter().enumerate() {
        let a: Vec<String> = answers
            .get(i)
            .map(|l| {
                l.iter()
                    .map(|x| js_trim(x).to_owned())
                    .filter(|x| !x.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let multi = object(q).and_then(|o| o.get("multiSelect")) == Some(&Value::Bool(true));
        if a.len() > 1 && !multi {
            return Err(format!(
                "\"{}\" takes one answer",
                text_of(q, "question").unwrap_or("?")
            ));
        }
        out.push(a);
    }
    Ok(out)
}

/// The answers as the agent's tool takes them: Claude Code's by question text, joined by commas; Codex's by id.
pub fn tool_answers(tool: &str, input: &Value, answers: &[Vec<String>]) -> Map<String, Value> {
    let mut out = Map::new();
    for (i, q) in questions_of(input).iter().enumerate() {
        let Some(a) = answers.get(i) else { continue };
        if a.is_empty() {
            continue;
        }
        if tool == CODEX_QUESTIONS {
            out.insert(
                text_of(q, "id").unwrap_or("").to_owned(),
                json!({ "answers": a }),
            );
        } else {
            out.insert(
                text_of(q, "question").unwrap_or("").to_owned(),
                json!(a.join(", ")),
            );
        }
    }
    out
}

/// The answers as the thread shows them: a secret's hidden.
pub fn shown_answers(input: &Value, answers: &[Vec<String>]) -> Vec<Vec<String>> {
    questions_of(input)
        .iter()
        .take(answers.len())
        .enumerate()
        .map(|(i, q)| {
            let a = answers.get(i).cloned().unwrap_or_default();
            let secret = object(q).and_then(|o| o.get("isSecret")) == Some(&Value::Bool(true));
            if secret && !a.is_empty() {
                vec!["(hidden)".to_owned()]
            } else {
                a
            }
        })
        .collect()
}

/// The user's message with the answers to questions asked in a run that ended first.
pub fn late_answers(input: &Value, answers: &[Vec<String>]) -> String {
    let shown = shown_answers(input, answers);
    let answered: Vec<huntaway_prompts::texts::common::Answered> = questions_of(input)
        .iter()
        .take(shown.len())
        .enumerate()
        .map(|(i, q)| huntaway_prompts::texts::common::Answered {
            question: text_of(q, "question").unwrap_or("?").to_owned(),
            answers: shown.get(i).cloned().unwrap_or_default(),
        })
        .collect();
    huntaway_prompts::texts::common::late_answers(&answered)
}

/// What a plan's approval does to the thread's own mode: unchanged (None), cleared (`Some(None)`, the inherited one
/// holds), or set.
pub type ModeChange = Option<Option<PermissionMode>>;

/// The permission mode a thread carries on in once its plan is approved, if it changes: the one the user picked (none
/// when that is the inherited one), or else, if it is planning, the inherited one (Ask if that is Plan too). `own` is
/// the thread's own mode, `inherited` its project's or the host's.
pub fn mode_after_plan(
    own: Option<PermissionMode>,
    inherited: PermissionMode,
    picked: Option<PermissionMode>,
) -> ModeChange {
    let current = own.unwrap_or(inherited);
    if let Some(picked) = picked {
        // The mode it's in (the agent went into plan mode by itself): a thread's own mode stays its own.
        if picked == current && current != PermissionMode::Plan {
            return None;
        }
        if picked == inherited {
            return Some(None);
        }
        return Some(Some(picked));
    }
    if current == PermissionMode::Plan {
        return Some(if inherited == PermissionMode::Plan {
            Some(PermissionMode::Default)
        } else {
            None
        });
    }
    None
}

/// The automation approval `input` with the model and effort the user picked for its create_task action, in what it
/// shows and in what it applies; None if they're as the agent asked. Fails with why for an approval it doesn't fit.
/// `model` and `effort` are the answer's (absent: None; null: `Some(None)`).
pub fn with_model_effort(
    input: &Value,
    model: Option<Option<&str>>,
    effort: Option<Option<&str>>,
) -> Result<Option<Value>, String> {
    let refused = || {
        "automation (a model and effort) is only for approving an automation that creates tasks"
            .to_owned()
    };
    let Some(o) = object(input) else {
        return Err(refused());
    };
    let Some(view) = o.get("automation").and_then(Value::as_object) else {
        return Err(refused());
    };
    let Some(action) = view.get("action").and_then(Value::as_object) else {
        return Err(refused());
    };
    if o.get("op").and_then(Value::as_str) == Some("delete")
        || o.get("workflow").is_some_and(|w| !w.is_null())
        || action.get("kind").and_then(Value::as_str) != Some("create_task")
        || !o.get("apply").is_some_and(Value::is_object)
    {
        return Err(refused());
    }
    let mut next = action.clone();
    if let Some(m) = model {
        let m = m.map(js_trim).filter(|m| !m.is_empty());
        next.insert("model".into(), m.map_or(Value::Null, |m| json!(m)));
    }
    if let Some(e) = effort {
        let e = e.filter(|e| !e.is_empty());
        if let Some(e) = e
            && !Effort::ALL.iter().any(|x| x.as_str() == e)
        {
            let all: Vec<&str> = Effort::ALL.iter().map(|x| x.as_str()).collect();
            return Err(format!("effort must be one of {}", all.join(", ")));
        }
        next.insert("effort".into(), e.map_or(Value::Null, |e| json!(e)));
    }
    // `undefined` and absent are the same to `===`.
    let same = |k: &str| next.get(k) == action.get(k);
    if same("model") && same("effort") {
        return Ok(None);
    }
    let mut out = o.clone();
    let mut shown = view.clone();
    shown.insert("action".into(), Value::Object(next.clone()));
    out.insert("automation".into(), Value::Object(shown));
    let mut apply = o["apply"].as_object().cloned().unwrap_or_default();
    apply.insert("action".into(), Value::Object(next));
    out.insert("apply".into(), Value::Object(apply));
    // A change that left the action as it was changes it now.
    if o.get("op").and_then(Value::as_str) == Some("update")
        && let Some(changes) = o.get("changes").and_then(Value::as_array)
        && !changes.iter().any(|c| c.as_str() == Some("action"))
    {
        let mut list: Vec<String> = changes
            .iter()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .chain(["action".to_owned()])
            .collect();
        list.sort_by(|a, b| js_locale_compare(a, b));
        out.insert("changes".into(), json!(list));
    }
    Ok(Some(Value::Object(out)))
}

/// `localeCompare` for the field names a change lists (ASCII, snake case): case-insensitive first, then lower first.
fn js_locale_compare(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| b.cmp(a))
}

// apps/server/src/permissions/Permissions.test.ts "says what a question or plan waits for", and prompts' own cases.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_a_question_or_plan_waits_for() {
        assert_eq!(
            reason(
                "AskUserQuestion",
                &json!({"questions": [{"question": "Which\n  one?"}]})
            ),
            "Which one?"
        );
        assert_eq!(
            reason(
                "request_user_input",
                &json!({"questions": [{"question": "A?"}, {"question": "B?"}, {"question": "C?"}]})
            ),
            "A? (and 2 more questions)"
        );
        assert_eq!(
            reason("AskUserQuestion", &json!({})),
            "The agent has questions for you"
        );
        assert_eq!(
            reason(
                "ExitPlanMode",
                &json!({"plan": "\n## Plan: Add a cache\nSteps"})
            ),
            "Plan ready for approval: Add a cache"
        );
        assert_eq!(
            reason("ExitPlanMode", &json!({"plan": "Just do it"})),
            "Plan ready for approval"
        );
        assert_eq!(reason("Bash", &json!({})), "Approve Bash?");
    }

    #[test]
    fn a_plan_approved_carries_on_in_its_mode() {
        use PermissionMode::*;
        assert_eq!(mode_after_plan(Some(Plan), Default, None), Some(None));
        assert_eq!(mode_after_plan(None, Plan, None), Some(Some(Default)));
        assert_eq!(
            mode_after_plan(Some(Plan), Default, Some(AcceptEdits)),
            Some(Some(AcceptEdits))
        );
        assert_eq!(
            mode_after_plan(Some(AcceptEdits), Default, Some(AcceptEdits)),
            None
        );
        assert_eq!(
            mode_after_plan(Some(AcceptEdits), Default, Some(Default)),
            Some(None)
        );
        assert_eq!(mode_after_plan(Some(Default), Default, Some(Default)), None);
        assert_eq!(mode_after_plan(Some(AcceptEdits), Default, None), None);
    }

    #[test]
    fn answers_are_checked_and_given_as_the_tool_takes_them() {
        let input = json!({"questions": [
            {"question": "Which season?", "multiSelect": false},
            {"question": "Which pets?", "multiSelect": true, "isSecret": true},
        ]});
        assert!(check_answers(&input, &[vec!["Summer".into()]]).is_err());
        assert_eq!(
            check_answers(&input, &[vec!["Summer".into(), "Winter".into()], vec![]]),
            Err("\"Which season?\" takes one answer".into())
        );
        let a = check_answers(
            &input,
            &[
                vec![" Summer ".into(), " ".into()],
                vec!["Cats".into(), "Dogs".into()],
            ],
        )
        .unwrap();
        assert_eq!(
            a,
            vec![
                vec!["Summer".to_owned()],
                vec!["Cats".into(), "Dogs".into()]
            ]
        );
        assert_eq!(
            Value::Object(tool_answers(ASK_USER, &input, &a)),
            json!({"Which season?": "Summer", "Which pets?": "Cats, Dogs"})
        );
        assert_eq!(
            shown_answers(&input, &a),
            vec![vec!["Summer".to_owned()], vec!["(hidden)".to_owned()]]
        );
    }

    #[test]
    fn a_model_and_effort_for_an_automation_that_creates_tasks() {
        let input = json!({
            "op": "update", "changes": ["name"],
            "automation": {"id": "a", "action": {"kind": "create_task", "model": "opus", "effort": null}},
            "apply": {"action": {"kind": "create_task"}},
        });
        assert_eq!(
            with_model_effort(&input, Some(Some(" opus ")), None),
            Ok(None)
        );
        let made = with_model_effort(&input, Some(Some("sonnet")), Some(Some("high")))
            .unwrap()
            .unwrap();
        assert_eq!(made["automation"]["action"]["model"], "sonnet");
        assert_eq!(made["apply"]["action"]["effort"], "high");
        assert_eq!(made["changes"], json!(["action", "name"]));
        assert!(with_model_effort(&input, None, Some(Some("huge"))).is_err());
        assert!(with_model_effort(&json!({"op": "delete"}), None, None).is_err());
    }
}
