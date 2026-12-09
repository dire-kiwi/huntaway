//! What the adapter reads of the Agent Client Protocol (apps/server/src/agents/acp/protocol.ts; schema v1): the agent's
//! answers to `initialize`, `session/new` (`session/resume`, `session/load`), `session/set_config_option` and
//! `session/prompt`, its `session/update` notifications and its `session/request_permission` requests. Lenient, as the
//! TypeScript's schemas are: unknown fields are ignored, a field the adapter doesn't need is a [`Value`], and a message
//! that doesn't decode is None for the caller to skip (and say so). Effect's `optionalKey(NullOr(T))` is an `Option<T>`
//! here: everything that reads one takes null for absent.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// `value` decoded as `T`, or None (`Schema.decodeUnknownOption`).
pub fn decode<T: DeserializeOwned>(value: &Value) -> Option<T> {
    T::deserialize(value).ok()
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResponse {
    #[serde(default)]
    pub protocol_version: Option<f64>,
    #[serde(default)]
    pub agent_capabilities: Option<AgentCapabilities>,
    #[serde(default)]
    pub agent_info: Option<AgentInfo>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCapabilities {
    #[serde(default)]
    pub load_session: Option<bool>,
    #[serde(default)]
    pub session_capabilities: Option<SessionCapabilities>,
    #[serde(default)]
    pub mcp_capabilities: Option<McpCapabilities>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct SessionCapabilities {
    /// Any value but null says the agent resumes sessions.
    #[serde(default)]
    pub resume: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct McpCapabilities {
    #[serde(default)]
    pub http: Option<bool>,
    #[serde(default)]
    pub sse: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct AgentInfo {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

/// One choice of a select config option.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SelectValue {
    pub value: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// A session config option, as the adapter reads it: a select's id, category, current value and choices.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigOption {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub current_value: Option<Value>,
    #[serde(default)]
    pub options: Option<Vec<Value>>,
}

/// `session/new`'s (and `session/resume`'s, `session/load`'s) answer.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionResponse {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub modes: Option<Modes>,
    /// As the agent gave them (those that don't decode are skipped where they're read).
    #[serde(default)]
    pub config_options: Option<Vec<Value>>,
    #[serde(default)]
    pub models: Option<Models>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Modes {
    #[serde(default)]
    pub current_mode_id: Option<String>,
    #[serde(default)]
    pub available_modes: Option<Vec<Mode>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Mode {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Models {
    #[serde(default)]
    pub current_model_id: Option<String>,
    #[serde(default)]
    pub available_models: Option<Vec<ModelInfo>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub model_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

/// A turn's token use (`session/prompt`'s `usage`, unstable in the protocol).
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptUsage {
    #[serde(default)]
    pub total_tokens: Option<f64>,
    #[serde(default)]
    pub input_tokens: Option<f64>,
    #[serde(default)]
    pub output_tokens: Option<f64>,
    #[serde(default)]
    pub thought_tokens: Option<f64>,
    #[serde(default)]
    pub cached_read_tokens: Option<f64>,
    #[serde(default)]
    pub cached_write_tokens: Option<f64>,
}

/// `session/prompt`'s answer: why the turn ended.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptResponse {
    #[serde(default)]
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub usage: Option<PromptUsage>,
}

/// A tool call's fields, in `tool_call`, `tool_call_update` and a permission request's `toolCall` (all but the id
/// optional; null is absent).
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCallFields {
    pub tool_call_id: String,
    /// The call's own name (HE-147: Antigravity's `mcp_<server>_<tool>`).
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub content: Option<Vec<Value>>,
    #[serde(default)]
    pub locations: Option<Vec<Value>>,
    #[serde(default)]
    pub raw_input: Option<Value>,
    #[serde(default)]
    pub raw_output: Option<Value>,
    #[serde(default, rename = "_meta")]
    pub meta: Option<Value>,
}

#[derive(Deserialize)]
struct ContentChunk {
    #[serde(default)]
    content: Option<Value>,
}

#[derive(Deserialize)]
struct PlanUpdate {
    #[serde(default)]
    entries: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct UsageUpdate {
    used: f64,
    size: f64,
}

/// A `session/update`'s update, by `sessionUpdate`; `Other` for the ones the adapter has no use for.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUpdate {
    AgentMessage(String),
    AgentThought(String),
    UserMessage(String),
    ToolCall(ToolCallFields),
    ToolCallUpdate(ToolCallFields),
    Plan(Vec<Value>),
    Usage { used: f64, size: f64 },
    Other(String),
}

/// A content block's text (a `text` block; the others, images and resources, have none the board shows).
pub fn block_text(block: Option<&Value>) -> String {
    match block {
        Some(Value::Object(o)) if o.get("type").and_then(Value::as_str) == Some("text") => o
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        _ => String::new(),
    }
}

/// A `session/update`'s `update`, or None for one that doesn't decode.
pub fn session_update(update: &Value) -> Option<SessionUpdate> {
    let kind = update.as_object()?.get("sessionUpdate")?.as_str()?;
    let chunk = || decode::<ContentChunk>(update).map(|c| block_text(c.content.as_ref()));
    Some(match kind {
        "agent_message_chunk" => SessionUpdate::AgentMessage(chunk()?),
        "agent_thought_chunk" => SessionUpdate::AgentThought(chunk()?),
        "user_message_chunk" => SessionUpdate::UserMessage(chunk()?),
        "tool_call" => SessionUpdate::ToolCall(decode(update)?),
        "tool_call_update" => SessionUpdate::ToolCallUpdate(decode(update)?),
        "plan" => SessionUpdate::Plan(decode::<PlanUpdate>(update)?.entries.unwrap_or_default()),
        "usage_update" => {
            let u = decode::<UsageUpdate>(update)?;
            SessionUpdate::Usage {
                used: u.used,
                size: u.size,
            }
        }
        other => SessionUpdate::Other(other.to_owned()),
    })
}

/// A permission option the agent offers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOption {
    pub option_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
}

/// `session/request_permission`'s params.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    #[serde(default)]
    pub session_id: Option<String>,
    pub tool_call: ToolCallFields,
    pub options: Vec<PermissionOption>,
}

/// `initialize`'s answer, or None.
pub fn decode_initialize(v: &Value) -> Option<InitializeResponse> {
    decode(v)
}

pub fn decode_session(v: &Value) -> Option<SessionResponse> {
    decode(v)
}

pub fn decode_prompt(v: &Value) -> Option<PromptResponse> {
    decode(v)
}

pub fn decode_permission(v: &Value) -> Option<PermissionRequest> {
    decode(v)
}

/// The config options of an answer (`configOptions`), those that decode.
pub fn config_options(list: Option<&[Value]>) -> Vec<ConfigOption> {
    list.unwrap_or_default().iter().filter_map(decode).collect()
}

/// A select option's choices, its groups' flattened.
pub fn select_values(option: &ConfigOption) -> Vec<SelectValue> {
    let mut out = vec![];
    for o in option.options.as_deref().unwrap_or_default() {
        match o.as_object() {
            Some(g)
                if !g.contains_key("value") && g.get("options").is_some_and(Value::is_array) =>
            {
                out.extend(
                    g["options"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(decode),
                )
            }
            _ => out.extend(decode::<SelectValue>(o)),
        }
    }
    out
}

/// The JSON-RPC error code an agent signed out answers `session/new` with (Antigravity: "Authentication required").
pub const AUTH_REQUIRED: i64 = -32000;
