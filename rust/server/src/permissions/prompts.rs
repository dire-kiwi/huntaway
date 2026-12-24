//! What an agent asks before it does something, as text and as its CLI takes it back: nothing here reads the board.

use serde_json::{Map, Value, json};

use crate::agents::claude::requests::{ASK_USER, CODEX_QUESTIONS, EXIT_PLAN};
use crate::contract::types::{PermissionAnswerAutomation, PermissionMode};
use crate::platform::text::some;
use crate::prompts::plan_answer::{LateAnswersFactsOne, late_answers as late_answers_text};

pub const EXPIRED: &str = "Request expired";
pub const EXPIRED_UNANSWERED: &str =
    "Nobody answered this in time, so it was denied. Carry on without this action, and say in your report what you couldn't do and why.";
pub const SKIPPED: &str = "Skipped: the user did not approve this. They sent you a new message instead of answering, so read it now, and don't retry this unless their message asks you to.";
pub const DONT_ASK: &str = "Denied automatically: this thread is in \"Don't ask\" mode.";
pub const EDIT_REFUSED: &str = "only a tool call of a Claude Code run, allowed, takes an edited input";
pub const DENIED: &str = "The user denied this action.";
/// Tools that only the user can allow, however permissive the thread is.
const USER_ONLY: &str = "mcp__spaces__space_request_sign_ins";
/// What a prompt is about when it isn't a tool of the agent's: these are the board's own.
pub const TOOL: &str = "tool";
const EFFORTS: [&str; 7] = ["minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

pub fn allow(input: &Value) -> Value {
    json!({"behavior": "allow", "updatedInput": input})
}
pub fn deny(why: impl Into<String>) -> Value {
    json!({"behavior": "deny", "message": why.into()})
}

pub fn is_question(tool: &str) -> bool {
    tool == ASK_USER || tool == CODEX_QUESTIONS
}
pub fn only_the_user(tool: &str, rule: Option<&str>) -> bool {
    is_question(tool) || rule.is_some() || tool == USER_ONLY
}
/// Whether a message to the agent stands for a no.
pub fn skipped_by_message(kind: &str, tool: &str) -> bool {
    kind != TOOL || !(is_question(tool) || tool == EXIT_PLAN)
}
/// What a mode decides by itself.
pub fn decision_in(mode: PermissionMode) -> Option<bool> {
    match mode {
        PermissionMode::BypassPermissions => Some(true),
        PermissionMode::DontAsk => Some(false),
        _ => None,
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn questions(input: &Value) -> &[Value] {
    input["questions"].as_array().map_or(&[], Vec::as_slice)
}

/// Why the task needs attention while this waits.
pub fn reason(tool: &str, input: &Value) -> String {
    if is_question(tool) {
        let asked = questions(input);
        let first = asked.iter().find_map(|q| q["question"].as_str()).map(one_line).unwrap_or_default();
        return match (first.as_str(), asked.len()) {
            ("", _) => "The agent has questions for you".into(),
            (_, 0 | 1) => first,
            (_, n) => format!("{first} (and {} more question{})", n - 1, if n == 2 { "" } else { "s" }),
        };
    }
    if tool == EXIT_PLAN {
        let line = input["plan"].as_str().and_then(|p| p.lines().map(str::trim).find(|l| !l.is_empty()));
        let title = line.filter(|l| l.starts_with('#')).map(|l| one_line(l.trim_start_matches('#')));
        let title = title.map(|t| t.strip_prefix("Plan:").map_or(t.clone(), |t| t.trim().to_owned())).filter(|t| !t.is_empty());
        return title.map_or_else(|| "Plan ready for approval".into(), |t| format!("Plan ready for approval: {t}"));
    }
    format!("Approve {tool}?")
}

fn is_workflow(input: &Value) -> bool {
    !input["workflow"].is_null()
}
/// Why the task needs attention while one of the board's own approvals waits.
pub fn approval_question(kind: &str, tool: &str, input: &Value) -> &'static str {
    let remove = input["op"] == "delete";
    match kind {
        "delete_task" => "Delete a task?",
        "automation" if is_workflow(input) => ["Approve a workflow?", "Delete a workflow?"][usize::from(remove)],
        "automation" => ["Approve an automation?", "Delete an automation?"][usize::from(remove)],
        "project" if tool == "create_project" => "Add a project?",
        _ => "Approve a project change?",
    }
}
pub fn shown_kind<'a>(kind: &'a str, input: &Value) -> &'a str {
    if kind == "automation" && is_workflow(input) { "workflow" } else { kind }
}

/// Answers, one list for each question, as they are kept.
pub fn check_answers(input: &Value, answers: &[Vec<String>]) -> Result<Vec<Vec<String>>, String> {
    let asked = questions(input);
    if answers.len() != asked.len() {
        return Err(format!("answers must have one list for each of the {} questions", asked.len()));
    }
    let one = |(q, given): (&Value, &Vec<String>)| {
        let a: Vec<String> = given.iter().filter_map(|x| some(x)).collect();
        if a.len() > 1 && q["multiSelect"] != true {
            return Err(format!("\"{}\" takes one answer", q["question"].as_str().unwrap_or("?")));
        }
        Ok(a)
    };
    asked.iter().zip(answers).map(one).collect()
}
/// Answers as the agent's CLI takes them.
pub fn tool_answers(tool: &str, input: &Value, answers: &[Vec<String>]) -> Value {
    let mut out = Map::new();
    for (q, a) in questions(input).iter().zip(answers).filter(|(_, a)| !a.is_empty()) {
        let text = |key: &str| q[key].as_str().unwrap_or_default().to_owned();
        if tool == CODEX_QUESTIONS {
            out.insert(text("id"), json!({"answers": a}));
        } else {
            out.insert(text("question"), json!(a.join(", ")));
        }
    }
    Value::Object(out)
}
/// Answers as they are shown: a secret isn't.
pub fn shown_answers(input: &Value, answers: &[Vec<String>]) -> Vec<Vec<String>> {
    let shown = |(q, a): (&Value, &Vec<String>)| if q["isSecret"] == true && !a.is_empty() { vec!["(hidden)".into()] } else { a.clone() };
    questions(input).iter().zip(answers).map(shown).collect()
}
/// Answers given once the run that asked is over, as a message.
pub fn late_answers(input: &Value, answers: &[Vec<String>]) -> String {
    let said = |(q, answers): (&Value, Vec<String>)| LateAnswersFactsOne { question: q["question"].as_str().unwrap_or("?").into(), answers };
    late_answers_text(&questions(input).iter().zip(shown_answers(input, answers)).map(said).collect())
}

/// The mode a thread goes on in once its plan is approved: nothing when it stays, and none to follow its project again.
#[allow(clippy::option_option, reason = "no change, or a change to none")]
pub fn mode_after_plan(own: Option<PermissionMode>, inherited: PermissionMode, picked: Option<PermissionMode>) -> Option<Option<PermissionMode>> {
    let current = own.unwrap_or(inherited);
    let plan = PermissionMode::Plan;
    match picked {
        Some(p) if p == current && current != plan => None,
        Some(p) => Some((p != inherited).then_some(p)),
        None if current != plan => None,
        None => Some((inherited == plan).then_some(PermissionMode::Default)),
    }
}

/// An automation's approval with another model or effort for the tasks it makes; none when it is what it was.
pub fn with_model_effort(input: &Value, edit: &PermissionAnswerAutomation) -> Result<Option<Value>, String> {
    let action = &input["automation"]["action"];
    if input["op"] == "delete" || is_workflow(input) || action["kind"] != "create_task" || !input["apply"].is_object() {
        return Err("automation (a model and effort) is only for approving an automation that creates tasks".into());
    }
    let mut next = action.clone();
    if let Some(model) = &edit.model {
        next["model"] = json!(some(model));
    }
    if let Some(effort) = &edit.effort {
        if !effort.is_empty() && !EFFORTS.contains(&effort.as_str()) {
            return Err(format!("effort must be one of {}", EFFORTS.join(", ")));
        }
        next["effort"] = if effort.is_empty() { Value::Null } else { json!(effort) };
    }
    if next["model"] == action["model"] && next["effort"] == action["effort"] {
        return Ok(None);
    }
    let mut out = input.clone();
    out["automation"]["action"] = next.clone();
    out["apply"]["action"] = next;
    if input["op"] == "update"
        && let Some(changes) = out["changes"].as_array_mut().filter(|c| !c.iter().any(|x| x == "action"))
    {
        changes.retain(Value::is_string);
        changes.push(json!("action"));
        changes.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_says_what_it_waits_for() {
        let ask = |list: &[&str]| json!({"questions": list.iter().map(|q| json!({"question": q})).collect::<Vec<_>>()});
        assert_eq!(reason(ASK_USER, &ask(&["Which  one?"])), "Which one?");
        assert_eq!(reason(ASK_USER, &ask(&["A?", "B?"])), "A? (and 1 more question)");
        assert_eq!(reason(ASK_USER, &ask(&["A?", "B?", "C?"])), "A? (and 2 more questions)");
        assert_eq!(reason(ASK_USER, &json!({})), "The agent has questions for you");
        assert_eq!(reason(EXIT_PLAN, &json!({"plan": "\n## Plan: Move  it\nx"})), "Plan ready for approval: Move it");
        assert_eq!(reason(EXIT_PLAN, &json!({"plan": "Move it"})), "Plan ready for approval");
        assert_eq!(reason("Bash", &json!({})), "Approve Bash?");
        assert_eq!(approval_question("automation", "x", &json!({"workflow": {}, "op": "delete"})), "Delete a workflow?");
    }

    #[test]
    fn answers_are_one_list_for_each_question() {
        let input = json!({"questions": [{"id": "a", "question": "A?"}, {"id": "b", "question": "B?", "multiSelect": true, "isSecret": true}]});
        let given = vec![vec![" x ".to_owned()], vec!["1".into(), " ".into(), "2".into()]];
        let kept = check_answers(&input, &given).unwrap();
        assert_eq!(kept, [vec!["x"], vec!["1", "2"]]);
        assert_eq!(tool_answers(ASK_USER, &input, &kept), json!({"A?": "x", "B?": "1, 2"}));
        assert_eq!(tool_answers(CODEX_QUESTIONS, &input, &kept), json!({"a": {"answers": ["x"]}, "b": {"answers": ["1", "2"]}}));
        assert_eq!(shown_answers(&input, &kept), [vec!["x"], vec!["(hidden)"]]);
        assert!(check_answers(&input, &given[..1]).is_err());
        assert!(check_answers(&input, &[vec!["x".into(), "y".into()], vec![]]).unwrap_err().contains("takes one answer"));
    }

    #[test]
    fn a_thread_leaves_plan_mode_with_its_plan_approved() {
        use PermissionMode::{AcceptEdits, Auto, Default, Plan};
        assert_eq!(mode_after_plan(Some(Plan), Auto, None), Some(None));
        assert_eq!(mode_after_plan(None, Plan, None), Some(Some(Default)));
        assert_eq!(mode_after_plan(Some(Auto), Default, None), None);
        assert_eq!(mode_after_plan(Some(Plan), Default, Some(AcceptEdits)), Some(Some(AcceptEdits)));
        assert_eq!(mode_after_plan(Some(Plan), Auto, Some(Auto)), Some(None));
    }

    #[test]
    fn an_automation_takes_another_model() {
        let input = json!({"op": "update", "changes": ["name"], "automation": {"action": {"kind": "create_task", "model": "a", "effort": null}}, "apply": {}});
        let edit = |model: Option<&str>, effort: Option<&str>| PermissionAnswerAutomation { model: model.map(Into::into), effort: effort.map(Into::into) };
        let made = with_model_effort(&input, &edit(Some("b "), Some("high"))).unwrap().unwrap();
        assert_eq!(made["apply"]["action"], json!({"kind": "create_task", "model": "b", "effort": "high"}));
        assert_eq!(made["changes"], json!(["action", "name"]));
        assert_eq!(with_model_effort(&input, &edit(Some("a"), None)), Ok(None));
        assert!(with_model_effort(&input, &edit(None, Some("most"))).is_err() && with_model_effort(&json!({}), &edit(None, None)).is_err());
    }
}
