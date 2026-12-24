//! Tokens counted by model, from what each CLI says of them.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contract::types::Agent;
use crate::platform::json;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub input: i64,
    pub output: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub cache_write_1h: i64,
    pub cache_write_5m: i64,
    pub reasoning: i64,
    pub cost: f64,
}
pub type ByModel = BTreeMap<String, Counts>;

pub fn int(value: &Value) -> i64 {
    value.as_i64().unwrap_or(0)
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "tokens are far below 2^52")]
fn scaled(n: i64, by: f64) -> i64 {
    (n as f64 * by).round() as i64
}

impl Counts {
    pub fn total(&self) -> i64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
    /// What the model was sent.
    pub fn fed(&self) -> i64 {
        self.input + self.cache_read + self.cache_write
    }
    pub fn covers(&self, o: &Self) -> bool {
        self.input >= o.input && self.output >= o.output && self.cache_read >= o.cache_read && self.cache_write >= o.cache_write
    }
    pub fn minus(&self, o: &Self) -> Self {
        Self {
            input: self.input - o.input,
            output: self.output - o.output,
            cache_read: self.cache_read - o.cache_read,
            cache_write: self.cache_write - o.cache_write,
            cache_write_1h: self.cache_write_1h - o.cache_write_1h,
            cache_write_5m: self.cache_write_5m - o.cache_write_5m,
            reasoning: (self.reasoning - o.reasoning).max(0),
            cost: (self.cost - o.cost).max(0.0),
        }
    }
    pub fn add(&mut self, o: &Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
        self.cache_write_5m += o.cache_write_5m;
        self.reasoning += o.reasoning;
        self.cost += o.cost;
    }
    /// How long what was cached is kept, where the CLI says it of all of it.
    pub fn split(&self) -> Option<(i64, i64)> {
        let (hour, minutes) = (self.cache_write_1h, self.cache_write_5m);
        (hour >= 0 && minutes >= 0 && hour + minutes == self.cache_write).then_some((hour, minutes))
    }
    pub fn scale(&mut self, by: f64) {
        let is_split = self.split().is_some();
        for n in [&mut self.input, &mut self.output, &mut self.cache_read, &mut self.cache_write, &mut self.cache_write_1h, &mut self.reasoning] {
            *n = scaled(*n, by);
        }
        self.cache_write_5m = if is_split { self.cache_write - self.cache_write_1h } else { scaled(self.cache_write_5m, by) };
        self.cost *= by;
    }
    /// The same, whatever is known of how long it is cached.
    pub fn same(&self, o: &Self) -> bool {
        Self { cache_write_1h: 0, cache_write_5m: 0, ..*self } == Self { cache_write_1h: 0, cache_write_5m: 0, ..*o }
    }
    pub fn is_any(&self) -> bool {
        self.total() > 0 || self.cost > 0.0
    }

    /// From a model's part of Claude Code's `modelUsage`.
    pub fn claude(m: &Value) -> Self {
        Self {
            input: int(&m["inputTokens"]),
            output: int(&m["outputTokens"]),
            cache_read: int(&m["cacheReadInputTokens"]),
            cache_write: int(&m["cacheCreationInputTokens"]),
            cache_write_1h: int(&m["cacheCreationEphemeral1hInputTokens"]),
            cache_write_5m: int(&m["cacheCreationEphemeral5mInputTokens"]),
            reasoning: int(&m["thinkingTokens"]),
            cost: m["costUSD"].as_f64().unwrap_or(0.0),
        }
    }
    pub fn codex(u: &Value) -> Self {
        let cached = int(&u["cachedInputTokens"]);
        Self {
            input: (int(&u["inputTokens"]) - cached).max(0),
            output: int(&u["outputTokens"]),
            cache_read: cached,
            cache_write: int(&u["cacheWriteInputTokens"]),
            reasoning: int(&u["reasoningOutputTokens"]),
            ..Self::default()
        }
    }
}

/// What a call of a model's that isn't a run's used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spent {
    pub agent: Agent,
    pub models: ByModel,
}
impl Spent {
    pub fn claude(result: &Value) -> Self {
        let usage = result["modelUsage"].as_object().into_iter().flatten();
        Self { agent: Agent::Claude, models: usage.map(|(m, u)| (m.clone(), Counts::claude(u))).collect() }
    }
    /// From Codex's or an ACP agent's `tokenUsage`.
    pub fn total(agent: Agent, model: &str, usage: &Value) -> Self {
        Self { agent, models: BTreeMap::from([(model.to_owned(), Counts::codex(&usage["total"]))]) }
    }
    pub fn claude_stream(stdout: &str) -> Option<Self> {
        let results = stdout.lines().rev().filter(|l| l.contains("\"result\"")).filter_map(|l| json::from_str::<Value>(l).ok());
        results.into_iter().find(|v| v["type"] == "result").map(|v| Self::claude(&v))
    }
}
