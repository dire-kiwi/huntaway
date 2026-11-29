//! A permission prompt as a thread request, and the call it is for (apps/server/src/agents/claude/requests.ts): which
//! call a prompt is for is the translator's to say, since it knows the calls; the board writes the request.

use huntaway_protocol::contracts::ThreadMetadata;
use huntaway_protocol::thread::{
    PermissionRequest, PlanRequest, Question, QuestionRequest, ThreadRequest, ToolKind,
};
use serde::Deserialize;
use serde_json::Value;

use super::state::{Draft, TranslateWarning, TranslatorState, WaitingPrompt, same_session};
use super::tools::{question, tool_fields, tool_title};
use crate::json::{field, same_json, str_field};

/// The tools whose prompts are a plan and questions.
pub const EXIT_PLAN: &str = "ExitPlanMode";
pub const ASK_USER: &str = "AskUserQuestion";
/// Codex's questions (its `item/tool/requestUserInput`), as the board asks them.
pub const CODEX_QUESTIONS: &str = "request_user_input";

/// A prompt for the user: Claude's can_use_tool, or one of the board's own approvals.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Prompt {
    /// The request's id (`permission_requests.id`).
    pub id: String,
    pub tool_name: String,
    #[serde(default)]
    pub input: Option<Value>,
    /// The call it is for, as the agent names it.
    #[serde(default)]
    pub tool_use_id: Option<String>,
    /// One of the board's own approvals (`project`, `delete_task`, `automation`, `workflow`): its kind is `app`.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub metadata: Option<ThreadMetadata>,
}

/// The call a prompt is linked to, and the subagent call asking it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PromptLink {
    pub tool_call_id: Option<String>,
    pub parent_id: Option<String>,
}

/// What linking a prompt made.
#[derive(Debug, Clone, PartialEq)]
pub struct Linked {
    pub state: TranslatorState,
    pub link: PromptLink,
    pub warnings: Vec<TranslateWarning>,
}

/// The call prompt `request_id` for tool_use id `tool_use_id` (with `input`) is for (`linkPrompt`).
pub fn link_prompt(
    state: &TranslatorState,
    request_id: &str,
    tool_use_id: &str,
    input: &Value,
) -> Linked {
    let mut d = Draft::new(state);
    let id = tool_use_id;
    let all = d.calls_with(id);
    if all.is_empty() {
        return Linked {
            state: state.clone(),
            link: PromptLink {
                tool_call_id: Some(id.to_owned()),
                parent_id: None,
            },
            warnings: vec![],
        };
    }
    let found: Vec<_> = all
        .iter()
        .filter(|c| {
            !c.has_result
                && same_session(c.session.as_deref(), state.session.as_deref())
                && same_json(&c.input, input)
        })
        .cloned()
        .collect();
    let only = (all.len() == 1).then(|| all[0].clone());
    let mut call = (found.len() == 1).then(|| found[0].clone());
    if found.len() > 1 {
        d.warn(
            "ambiguous_call",
            format!(
                "a prompt for call {id}, which {} calls with the id and its input could have asked",
                found.len()
            ),
        );
    } else if call.is_none()
        && let Some(o) = only.as_ref().filter(|o| same_json(&o.input, input))
    {
        call = Some(o.clone());
    } else if call.is_none() {
        call = only.filter(|o| !o.has_result);
        let waiting = d.s.waiting_prompts.entry(id.to_owned()).or_default();
        waiting.push(WaitingPrompt {
            request: request_id.to_owned(),
            input: input.clone(),
            linked: call.is_some(),
        });
    }
    let Some(call) = call else {
        return Linked {
            state: d.s,
            link: PromptLink::default(),
            warnings: d.warnings,
        };
    };
    let parent = d.parent_of(&call);
    Linked {
        state: d.s,
        link: PromptLink {
            tool_call_id: Some(call.item),
            parent_id: parent,
        },
        warnings: d.warnings,
    }
}

/// What a prompt made: the state after it and its request (none for a question prompt with no questions).
#[derive(Debug, Clone, PartialEq)]
pub struct PromptRequest {
    pub state: TranslatorState,
    pub request: Option<ThreadRequest>,
    pub warnings: Vec<TranslateWarning>,
}

/// Prompt `prompt` as the request the thread shows (`requestForPrompt`): a plan for ExitPlanMode, questions for
/// AskUserQuestion, otherwise a permission for the tool, linked to its call as [`link_prompt`] says.
pub fn request_for_prompt(state: &TranslatorState, prompt: &Prompt) -> PromptRequest {
    let empty = Value::Object(Default::default());
    let input = prompt
        .input
        .clone()
        .filter(|v| !v.is_null())
        .unwrap_or(empty);
    let linked = match &prompt.tool_use_id {
        None => Linked {
            state: state.clone(),
            link: PromptLink::default(),
            warnings: vec![],
        },
        Some(t) => link_prompt(state, &prompt.id, t, &input),
    };
    let Linked {
        state,
        link,
        mut warnings,
    } = linked;
    let done = |request: Option<ThreadRequest>, warnings: Vec<TranslateWarning>| PromptRequest {
        state: state.clone(),
        request,
        warnings,
    };
    let id = prompt.id.clone();
    let created_at = prompt.created_at.clone();
    let metadata = prompt.metadata.clone();
    if prompt.tool_name == EXIT_PLAN {
        let request = ThreadRequest::Plan(PlanRequest {
            id,
            tool_call_id: link.tool_call_id,
            parent_id: link.parent_id,
            resolution: None,
            created_at,
            metadata,
            r#type: Default::default(),
            plan: str_field(&input, "plan").unwrap_or("").to_owned(),
        });
        return done(Some(request), warnings);
    }
    if prompt.tool_name == ASK_USER || prompt.tool_name == CODEX_QUESTIONS {
        let claude = prompt.tool_name == ASK_USER;
        let asked: Vec<Value> = match field(&input, "questions") {
            Some(Value::Array(a)) => a.clone(),
            _ => vec![],
        };
        let texts: Vec<String> = asked
            .iter()
            .map(|q| {
                field(q, "question")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            })
            .collect();
        let by_text = claude
            && texts
                .iter()
                .enumerate()
                .all(|(i, t)| !t.is_empty() && texts.iter().position(|x| x == t) == Some(i));
        let questions: Vec<Question> = asked
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let qid = str_field(q, "id").map(str::to_owned).unwrap_or_else(|| {
                    if by_text {
                        texts[i].clone()
                    } else {
                        i.to_string()
                    }
                });
                question(q, &qid, claude)
            })
            .collect();
        if questions.is_empty() {
            warnings.push(TranslateWarning {
                code: "empty_question".into(),
                text: "a question prompt with no questions".into(),
            });
            return done(None, warnings);
        }
        let request = ThreadRequest::Question(QuestionRequest {
            id,
            tool_call_id: link.tool_call_id,
            parent_id: link.parent_id,
            resolution: None,
            created_at,
            metadata,
            r#type: Default::default(),
            questions,
        });
        return done(Some(request), warnings);
    }
    let fields = tool_fields(&prompt.tool_name, Some(&input));
    // The board's own approvals (a project change, deleting a task, an automation) are for its tools.
    let kind = match prompt.kind.as_deref() {
        Some(k) if k != "tool" => ToolKind::App,
        _ => fields.kind,
    };
    let request = ThreadRequest::Permission(PermissionRequest {
        id,
        tool_call_id: link.tool_call_id,
        parent_id: link.parent_id,
        resolution: None,
        created_at,
        metadata,
        r#type: Default::default(),
        name: fields.name.clone(),
        kind,
        server: if kind == ToolKind::Mcp {
            fields.server.clone()
        } else {
            None
        },
        input,
        title: Some(tool_title(&fields)),
    });
    done(Some(request), warnings)
}
