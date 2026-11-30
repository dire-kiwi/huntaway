//! What one of the board's own model calls used (agents/tokens/calls.ts; huntaway's agent/tokens/calls.ts): a title
//! ([`crate::titles`]) or a window's restart, read from what its reply says. [`super::side_calls::SideCalls`] keeps it.

use serde_json::Value;

use super::counts::{ByModel, Counts, field};

/// What a call used, by model.
#[derive(Debug, Clone, PartialEq)]
pub struct Spent {
    /// The agent: `claude`, `codex`.
    pub runtime: String,
    pub models: ByModel,
}

/// From a Claude Code `result` (`--output-format json`'s output, or stream-json's last line).
pub fn spent_from_claude(result: &Value) -> Spent {
    let mut models = ByModel::new();
    if let Some(usage) = field(Some(result), "modelUsage").and_then(Value::as_object) {
        for (m, u) in usage {
            models.insert(m.clone(), Counts::from_claude(u));
        }
    }
    Spent {
        runtime: "claude".into(),
        models,
    }
}

/// From the latest `tokenUsage` of a Codex thread started with `model`.
pub fn spent_from_codex(model: &str, usage: &Value) -> Spent {
    Spent {
        runtime: "codex".into(),
        models: ByModel::from([(
            model.to_owned(),
            Counts::from_codex(field(Some(usage), "total")),
        )]),
    }
}

/// From the last `result` in Claude Code's stream-json output, if it has one.
pub fn spent_from_claude_stream(stdout: &str) -> Option<Spent> {
    for l in stdout.split('\n').rev() {
        if !l.contains("\"result\"") {
            continue;
        }
        if let Ok(v) = huntaway_store::json_text::from_str::<Value>(l)
            && field(Some(&v), "type").and_then(Value::as_str) == Some("result")
        {
            return Some(spent_from_claude(&v));
        }
    }
    None
}
