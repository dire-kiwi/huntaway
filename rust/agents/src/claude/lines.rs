//! The lines Claude Code writes to a run's `out.jsonl` that the server reads (apps/server/src/agents/claude/lines.ts;
//! docs/plan/inventory/01-run-lifecycle.md, section 5), a type each. Each has the fields the server reads and no more:
//! decoding drops the rest, as Effect's schemas do. What Claude Code passes through from a tool or a model stays a
//! [`Value`], kept as given (a present `null` too). [`decode_line`] never panics: a line that is not JSON, not one of
//! these, or one of these with a field of the wrong type is a [`LineProblem`], which the caller logs and skips.
//!
//! The types serialize as Effect's decoding gives the line back: fields in the schema's order, the absent ones left
//! out, so the golden fixtures compare them with the TypeScript's as JSON text.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::json::{nullable, some, unknown};

/// `system`/`init`: a session started or resumed, and a turn starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitLine {
    pub r#type: String,
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub model: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub tools: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub mcp_servers: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub skills: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub slash_commands: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub agents: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub plugins: Option<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CompactMetadata {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub trigger: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub pre_tokens: Option<Option<f64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub post_tokens: Option<Option<f64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub duration_ms: Option<Option<f64>>,
}

/// `system`/`compact_boundary`: the conversation (a subagent's, with its parent) was compacted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactBoundaryLine {
    pub r#type: String,
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub parent_tool_use_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub compact_metadata: Option<Option<CompactMetadata>>,
}

/// `system`/`background_tasks_changed`: every background task Claude Code has going.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundTasksLine {
    pub r#type: String,
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub tasks: Option<Option<Vec<Value>>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskUsage {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub total_tokens: Option<Option<f64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub tool_uses: Option<Option<f64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub duration_ms: Option<Option<f64>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub status: Option<Option<String>>,
}

/// `system`/`task_*`: a subagent (`local_agent`) or a background command (`local_bash`) started, got on, changed or
/// ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskLine {
    pub r#type: String,
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub task_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub tool_use_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub task_type: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub description: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub prompt: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub subagent_type: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub model: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub is_backgrounded: Option<Option<bool>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub status: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub summary: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub usage: Option<Option<TaskUsage>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub patch: Option<Option<TaskPatch>>,
}

/// `system`/`model_refusal_fallback` and `model_fallback`: Claude Code moved to another model (HE-59).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFallbackLine {
    pub r#type: String,
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub scope: Option<Option<String>>,
    pub original_model: String,
    pub fallback_model: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub content: Option<Option<String>>,
}

/// `system`/`notification`: a notice Claude Code shows the user (`key` names which).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotificationLine {
    pub r#type: String,
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub key: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub text: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub color: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamDelta {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub r#type: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamEvent {
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<StreamDelta>,
}

/// `stream_event`: the API's own stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamEventLine {
    pub r#type: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub parent_tool_use_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    pub event: StreamEvent,
}

/// A block of an assistant message: Effect's union of text, thinking, tool_use and any other, tried in that order.
#[derive(Debug, Clone, PartialEq)]
pub enum AssistantBlock {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
    },
    ToolUse(ToolUseBlock),
    /// A block of a type the server does not read (`redacted_thinking`, a newer one), or one of the others that
    /// doesn't read as it.
    Other {
        r#type: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolUseBlock {
    pub id: String,
    pub name: String,
    pub input: Value,
}

impl AssistantBlock {
    pub fn kind(&self) -> &str {
        match self {
            AssistantBlock::Text { .. } => "text",
            AssistantBlock::Thinking { .. } => "thinking",
            AssistantBlock::ToolUse(_) => "tool_use",
            AssistantBlock::Other { r#type } => r#type,
        }
    }
}

fn string_of<'a>(o: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    o.get(key).and_then(Value::as_str)
}

impl<'de> Deserialize<'de> for AssistantBlock {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let Value::Object(o) = &v else {
            return Err(D::Error::custom("Expected object"));
        };
        let Some(t) = string_of(o, "type") else {
            return Err(D::Error::custom("Expected string at [\"type\"]"));
        };
        match t {
            "text" => {
                if let Some(text) = string_of(o, "text") {
                    return Ok(AssistantBlock::Text { text: text.into() });
                }
            }
            "thinking" => {
                if let Some(thinking) = string_of(o, "thinking") {
                    return Ok(AssistantBlock::Thinking {
                        thinking: thinking.into(),
                    });
                }
            }
            "tool_use" => {
                if let (Some(id), Some(name), Some(input)) =
                    (string_of(o, "id"), string_of(o, "name"), o.get("input"))
                {
                    return Ok(AssistantBlock::ToolUse(ToolUseBlock {
                        id: id.into(),
                        name: name.into(),
                        input: input.clone(),
                    }));
                }
            }
            _ => {}
        }
        Ok(AssistantBlock::Other { r#type: t.into() })
    }
}

impl Serialize for AssistantBlock {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut o = Map::new();
        o.insert("type".into(), Value::String(self.kind().into()));
        match self {
            AssistantBlock::Text { text } => {
                o.insert("text".into(), Value::String(text.clone()));
            }
            AssistantBlock::Thinking { thinking } => {
                o.insert("thinking".into(), Value::String(thinking.clone()));
            }
            AssistantBlock::ToolUse(b) => {
                o.insert("id".into(), Value::String(b.id.clone()));
                o.insert("name".into(), Value::String(b.name.clone()));
                o.insert("input".into(), b.input.clone());
            }
            AssistantBlock::Other { .. } => {}
        }
        Value::Object(o).serialize(s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantMessage {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub model: Option<String>,
    pub content: Vec<AssistantBlock>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub usage: Option<Value>,
}

/// `assistant`: one message of the model's (or Claude Code's own, for an API error), each block an item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssistantLine {
    pub r#type: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub parent_tool_use_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub uuid: Option<String>,
    pub message: AssistantMessage,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub is_api_error_message: Option<Option<bool>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub api_error: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub api_error_params: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub error: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResultBlock {
    pub tool_use_id: Option<String>,
    /// A string, or a list of text and image parts.
    pub content: Option<Value>,
    pub is_error: Option<Option<bool>>,
}

/// A block of a user message: tool_result, text, or any other, tried in that order.
#[derive(Debug, Clone, PartialEq)]
pub enum UserBlock {
    ToolResult(ToolResultBlock),
    Text { text: String },
    Other { r#type: String },
}

impl UserBlock {
    pub fn kind(&self) -> &str {
        match self {
            UserBlock::ToolResult(_) => "tool_result",
            UserBlock::Text { .. } => "text",
            UserBlock::Other { r#type } => r#type,
        }
    }
}

impl<'de> Deserialize<'de> for UserBlock {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let Value::Object(o) = &v else {
            return Err(D::Error::custom("Expected object"));
        };
        let Some(t) = string_of(o, "type") else {
            return Err(D::Error::custom("Expected string at [\"type\"]"));
        };
        if t == "tool_result" {
            let id = match o.get("tool_use_id") {
                None => Some(None),
                Some(Value::String(s)) => Some(Some(s.clone())),
                Some(_) => None,
            };
            let is_error = match o.get("is_error") {
                None => Some(None),
                Some(Value::Null) => Some(Some(None)),
                Some(Value::Bool(b)) => Some(Some(Some(*b))),
                Some(_) => None,
            };
            if let (Some(tool_use_id), Some(is_error)) = (id, is_error) {
                return Ok(UserBlock::ToolResult(ToolResultBlock {
                    tool_use_id,
                    content: o.get("content").cloned(),
                    is_error,
                }));
            }
        }
        if t == "text"
            && let Some(text) = string_of(o, "text")
        {
            return Ok(UserBlock::Text { text: text.into() });
        }
        Ok(UserBlock::Other { r#type: t.into() })
    }
}

impl Serialize for UserBlock {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut o = Map::new();
        o.insert("type".into(), Value::String(self.kind().into()));
        match self {
            UserBlock::ToolResult(b) => {
                if let Some(id) = &b.tool_use_id {
                    o.insert("tool_use_id".into(), Value::String(id.clone()));
                }
                if let Some(c) = &b.content {
                    o.insert("content".into(), c.clone());
                }
                if let Some(e) = &b.is_error {
                    o.insert("is_error".into(), e.map_or(Value::Null, Value::Bool));
                }
            }
            UserBlock::Text { text } => {
                o.insert("text".into(), Value::String(text.clone()));
            }
            UserBlock::Other { .. } => {}
        }
        Value::Object(o).serialize(s)
    }
}

/// A user message's content: a string, or blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Blocks(Vec<UserBlock>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserMessage {
    pub content: UserContent,
}

/// `user`: tool results, a compaction's summary (`isSynthetic`), "[Request interrupted…]", and the echo of a message
/// the run sent (`isReplay`, with its `uuid`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserLine {
    pub r#type: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub parent_tool_use_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub uuid: Option<String>,
    pub message: UserMessage,
    #[serde(
        default,
        rename = "isSynthetic",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub is_synthetic: Option<Option<bool>>,
    #[serde(
        default,
        rename = "isReplay",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub is_replay: Option<Option<bool>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub tool_use_result: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub origin: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub api_error: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub api_error_params: Option<Value>,
}

/// `result`: a turn ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResultLine {
    pub r#type: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub uuid: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub subtype: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub is_error: Option<Option<bool>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub result: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub errors: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub duration_ms: Option<Option<f64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub duration_api_ms: Option<Option<f64>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub num_turns: Option<Option<f64>>,
    /// The session's running total, which a resumed session goes on from.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize",
        serialize_with = "huntaway_protocol::json::js_number::nullable::serialize"
    )]
    pub total_cost_usd: Option<Option<f64>>,
    #[serde(
        default,
        rename = "modelUsage",
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub model_usage: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub usage: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub origin: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub user_message_uuids: Option<Option<Vec<Value>>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub api_error: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub api_error_params: Option<Value>,
}

/// A permission prompt: the agent wants to call a tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CanUseTool {
    pub subtype: String,
    pub tool_name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub input: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "nullable::deserialize"
    )]
    pub tool_use_id: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub permission_suggestions: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub blocked_path: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub decision_reason: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub agent_id: Option<Value>,
}

/// A call to one of the board's MCP servers, over the run's files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpMessage {
    pub subtype: String,
    pub server_name: String,
    pub message: Value,
}

/// What a control request asks: Effect's union of a permission prompt, an MCP message and any other, in that order.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
#[allow(clippy::large_enum_variant)] // Nearly every request is a prompt: boxing it would cost each an allocation.
pub enum ControlRequest {
    CanUseTool(CanUseTool),
    McpMessage(McpMessage),
    /// Any other request, which the server answers with an error.
    Other {
        subtype: String,
    },
}

impl<'de> Deserialize<'de> for ControlRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let Some(subtype) = v.get("subtype").and_then(Value::as_str).map(str::to_owned) else {
            return Err(D::Error::custom("Expected string at [\"subtype\"]"));
        };
        if subtype == "can_use_tool"
            && let Ok(c) = serde_json::from_value::<CanUseTool>(v.clone())
        {
            return Ok(ControlRequest::CanUseTool(c));
        }
        if subtype == "mcp_message"
            && v.get("message").is_some()
            && let Ok(m) = serde_json::from_value::<McpMessage>(v.clone())
        {
            return Ok(ControlRequest::McpMessage(m));
        }
        Ok(ControlRequest::Other { subtype })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlRequestLine {
    pub r#type: String,
    pub request_id: String,
    pub request: ControlRequest,
}

/// Claude Code no longer wants the answer to a request (its turn was interrupted).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlCancelLine {
    pub r#type: String,
    pub request_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlResponse {
    pub subtype: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub request_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub response: Option<Value>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub error: Option<Value>,
}

/// Claude Code's answer to a request of the server's (`huntaway-init-…`, `bgstop-…`, `context-…`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlResponseLine {
    pub r#type: String,
    pub response: ControlResponse,
}

/// How much of a usage window is left, for the config's usage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateLimitLine {
    pub r#type: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "some::deserialize"
    )]
    pub session_id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "unknown::deserialize"
    )]
    pub rate_limit_info: Option<Value>,
}

/// A line the server reads.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum ClaudeLine {
    Init(InitLine),
    CompactBoundary(CompactBoundaryLine),
    BackgroundTasks(BackgroundTasksLine),
    Task(TaskLine),
    ModelFallback(ModelFallbackLine),
    Notification(NotificationLine),
    StreamEvent(StreamEventLine),
    Assistant(AssistantLine),
    User(UserLine),
    Result(ResultLine),
    ControlRequest(ControlRequestLine),
    ControlCancel(ControlCancelLine),
    ControlResponse(ControlResponseLine),
    RateLimit(RateLimitLine),
}

impl ClaudeLine {
    /// Its `type`.
    pub fn kind(&self) -> &'static str {
        match self {
            ClaudeLine::Init(_)
            | ClaudeLine::CompactBoundary(_)
            | ClaudeLine::BackgroundTasks(_)
            | ClaudeLine::Task(_)
            | ClaudeLine::ModelFallback(_)
            | ClaudeLine::Notification(_) => "system",
            ClaudeLine::StreamEvent(_) => "stream_event",
            ClaudeLine::Assistant(_) => "assistant",
            ClaudeLine::User(_) => "user",
            ClaudeLine::Result(_) => "result",
            ClaudeLine::ControlRequest(_) => "control_request",
            ClaudeLine::ControlCancel(_) => "control_cancel_request",
            ClaudeLine::ControlResponse(_) => "control_response",
            ClaudeLine::RateLimit(_) => "rate_limit_event",
        }
    }
}

/// Why a line is skipped.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "_tag")]
pub enum LineProblem {
    /// Not a JSON object.
    NotJson,
    /// A Codex app-server notification (it has a `method`): the Codex driver's.
    Codex,
    /// A line the server has no use for: Claude Code's status, hook, retry and thinking lines.
    Ignored {
        r#type: String,
        subtype: Option<String>,
    },
    /// A type (or system subtype) the server does not know: a newer Claude Code's.
    Unknown {
        r#type: String,
        subtype: Option<String>,
    },
    /// One of the lines above with a field the server reads of the wrong type.
    Malformed {
        r#type: String,
        subtype: Option<String>,
        issue: String,
    },
}

/// System lines the old server read nothing from.
const IGNORED_SYSTEM: [&str; 5] = [
    "status",
    "hook_started",
    "hook_response",
    "api_retry",
    "thinking_tokens",
];

/// One line of `out.jsonl` (without its newline), decoded; a problem for one to log and skip. The read, the typed
/// conversion and the drop of the read `Value` are on a stack grown for a deep line
/// ([`json_text::from_str_then`](huntaway_store::json_text::from_str_then)): a tool's input 1,000 levels deep is
/// converted by code that recurses several frames a level.
pub fn decode_line(line: &str) -> Result<ClaudeLine, LineProblem> {
    huntaway_store::json_text::from_str_then(line, decode_value)
        .unwrap_or(Err(LineProblem::NotJson))
}

fn decode_value(value: Value) -> Result<ClaudeLine, LineProblem> {
    let Value::Object(o) = &value else {
        return Err(LineProblem::NotJson);
    };
    if o.get("method").is_some() {
        return Err(LineProblem::Codex);
    }
    let t = o
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let subtype = o.get("subtype").and_then(Value::as_str).map(str::to_owned);
    if t == "system"
        && let Some(s) = &subtype
        && IGNORED_SYSTEM.contains(&s.as_str())
    {
        return Err(LineProblem::Ignored { r#type: t, subtype });
    }
    let key = if t == "system" {
        format!("system/{}", subtype.as_deref().unwrap_or(""))
    } else {
        t.clone()
    };
    fn read<T: serde::de::DeserializeOwned>(
        v: Value,
        f: impl FnOnce(T) -> ClaudeLine,
    ) -> Result<ClaudeLine, String> {
        serde_json::from_value(v).map(f).map_err(|e| e.to_string())
    }
    let decoded = match key.as_str() {
        "system/init" => read(value, ClaudeLine::Init),
        "system/compact_boundary" => read(value, ClaudeLine::CompactBoundary),
        "system/background_tasks_changed" => read(value, ClaudeLine::BackgroundTasks),
        "system/task_started"
        | "system/task_progress"
        | "system/task_updated"
        | "system/task_notification" => read(value, ClaudeLine::Task),
        "system/model_refusal_fallback" | "system/model_fallback" => {
            read(value, ClaudeLine::ModelFallback)
        }
        "system/notification" => read(value, ClaudeLine::Notification),
        "stream_event" => read(value, ClaudeLine::StreamEvent),
        "assistant" => read(value, ClaudeLine::Assistant),
        "user" => read(value, ClaudeLine::User),
        "result" => read(value, ClaudeLine::Result),
        "control_request" => read(value, ClaudeLine::ControlRequest),
        "control_cancel_request" => read(value, ClaudeLine::ControlCancel),
        "control_response" => read(value, ClaudeLine::ControlResponse),
        "rate_limit_event" => read(value, ClaudeLine::RateLimit),
        _ => return Err(LineProblem::Unknown { r#type: t, subtype }),
    };
    decoded.map_err(|issue| LineProblem::Malformed {
        r#type: t,
        subtype,
        issue,
    })
}
