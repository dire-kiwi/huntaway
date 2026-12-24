//! What an agent asks of the user: whether it may use a tool, whether its plan is right, or a question.

use serde_json::{Value, json};

use super::state::{Call, Draft, State, WaitingPrompt, same_session};
use super::tools::{fields, give, question, str_of, string, title};

pub const EXIT_PLAN: &str = "ExitPlanMode";
pub const ASK_USER: &str = "AskUserQuestion";
pub const CODEX_QUESTIONS: &str = "request_user_input";

#[derive(Clone, Debug, Default)]
pub struct Prompt {
    pub id: String,
    pub tool_name: String,
    pub input: Value,
    pub tool_use_id: Option<String>,
    /// An app's own, when it isn't a tool's.
    pub kind: Option<String>,
    pub created_at: Option<String>,
    pub metadata: Option<Value>,
}

pub type Warnings = Vec<(&'static str, String)>;

/// The call a prompt is about, and what that is inside of.
fn link(d: &mut Draft<'_>, request: &str, id: &str, input: &Value) -> (Option<String>, Option<String>) {
    let all = d.calls_with(id);
    if all.is_empty() {
        return (Some(id.to_owned()), None);
    }
    let session = d.s.session.clone();
    let found: Vec<&Call> = all.iter().filter(|c| !c.has_result && same_session(c.session.as_deref(), session.as_deref()) && c.input == *input).collect();
    let only = if all.len() == 1 { all.first() } else { None };
    let call = match found[..] {
        [one] => Some(one),
        [] => match only.filter(|c| c.input == *input) {
            Some(only) => Some(only),
            None => {
                let kept = WaitingPrompt { request: request.to_owned(), input: input.clone() };
                d.s.waiting_prompts.entry(id.to_owned()).or_default().push(kept);
                only.filter(|c| !c.has_result)
            }
        },
        _ => {
            d.warn("ambiguous_call", format!("a prompt for call {id}, which {} calls with the id and its input could have asked", found.len()));
            None
        }
    };
    call.map_or((None, None), |c| (Some(c.item.clone()), d.s.parent_of(c)))
}

/// A prompt as a thread's request; nothing for a question that asks nothing.
pub fn request_for(state: &mut State, prompt: &Prompt) -> (Option<Value>, Warnings) {
    let mut d = Draft::new(state);
    let input = if prompt.input.is_null() { json!({}) } else { prompt.input.clone() };
    let mut request = json!({"id": prompt.id});
    if let Some(call) = &prompt.tool_use_id {
        let (item, parent) = link(&mut d, &prompt.id, call, &input);
        give(&mut request, "tool_call_id", item);
        give(&mut request, "parent_id", parent);
    }
    give(&mut request, "created_at", prompt.created_at.clone());
    give(&mut request, "metadata", prompt.metadata.clone());
    let mut warnings = d.warnings;
    if prompt.tool_name == EXIT_PLAN {
        request["type"] = json!("plan");
        request["plan"] = json!(str_of(&input, "plan").unwrap_or_default());
        return (Some(request), warnings);
    }
    if prompt.tool_name == ASK_USER || prompt.tool_name == CODEX_QUESTIONS {
        let claude = prompt.tool_name == ASK_USER;
        let asked = input["questions"].as_array().cloned().unwrap_or_default();
        let texts: Vec<&str> = asked.iter().map(|q| q["question"].as_str().unwrap_or_default()).collect();
        let by_text = claude && texts.iter().enumerate().all(|(i, t)| !t.is_empty() && texts.iter().position(|x| x == t) == Some(i));
        let id = |i: usize, q: &Value| string(q, "id").unwrap_or_else(|| if by_text { texts[i].to_owned() } else { i.to_string() });
        let questions: Vec<Value> = asked.iter().enumerate().map(|(i, q)| question(q, &id(i, q), claude)).collect();
        if questions.is_empty() {
            warnings.push(("empty_question", "a question prompt with no questions".into()));
            return (None, warnings);
        }
        request["type"] = json!("question");
        request["questions"] = json!(questions);
        return (Some(request), warnings);
    }
    let of = fields(&prompt.tool_name, &input);
    let kind = if prompt.kind.as_deref().is_some_and(|k| k != "tool") { "app" } else { of["kind"].as_str().unwrap_or("other") };
    request["type"] = json!("permission");
    request["kind"] = json!(kind);
    request["name"] = of["name"].clone();
    request["title"] = json!(title(&of));
    request["input"] = input;
    give(&mut request, "server", of["server"].as_str().filter(|_| kind == "mcp"));
    (Some(request), warnings)
}
