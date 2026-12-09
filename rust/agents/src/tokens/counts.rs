//! What a model used, as totals or as what they went up by (agents/tokens/counts.ts, huntaway's agent/tokens.ts
//! `Counts`): the arithmetic the token counting ([`super::Tokens`]) and the side calls' records
//! ([`super::side_calls::SideCalls`]) share. Every count is a JavaScript number (an `f64`), as the TypeScript's, so
//! what is written back (a snapshot's JSON, a row) is the same.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::json::js_value;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counts {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    /// The part of `cache_write` written to the 1-hour cache, and to the 5-minute one (HA-304); not known where they
    /// don't add up to it (see [`write_split`]).
    pub cache_write_1h: f64,
    pub cache_write_5m: f64,
    pub reasoning: f64,
    pub cost: f64,
}

/// By model (or, for a Codex run's snapshot, by thread), in a `BTreeMap`'s order, which is the TypeScript's `sorted`.
pub type ByModel = BTreeMap<String, Counts>;

/// A whole number, else 0 (serde's default for a missing or mistyped count).
pub fn int(v: Option<&Value>) -> f64 {
    match v.and_then(Value::as_f64) {
        Some(n) if n.is_finite() && n.fract() == 0.0 => n,
        _ => 0.0,
    }
}

/// `v[key]`, if `v` is an object that has it.
pub fn field<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v?.as_object()?.get(key)
}

fn num(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}

impl Counts {
    /// Counts read back from a saved snapshot (serde's defaults for missing fields).
    pub fn from_json(v: &Value) -> Counts {
        let n = |k: &str| num(field(Some(v), k));
        Counts {
            input: n("input"),
            output: n("output"),
            cache_read: n("cache_read"),
            cache_write: n("cache_write"),
            cache_write_1h: n("cache_write_1h"),
            cache_write_5m: n("cache_write_5m"),
            reasoning: n("reasoning"),
            cost: n("cost"),
        }
    }

    /// As a snapshot keeps it: every field, in the TypeScript's order, numbers as JavaScript writes them.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        for (k, v) in [
            ("input", self.input),
            ("output", self.output),
            ("cache_read", self.cache_read),
            ("cache_write", self.cache_write),
            ("cache_write_1h", self.cache_write_1h),
            ("cache_write_5m", self.cache_write_5m),
            ("reasoning", self.reasoning),
            ("cost", self.cost),
        ] {
            m.insert(k.into(), js_value(v));
        }
        Value::Object(m)
    }

    /// One model's part of a Claude Code `modelUsage`.
    pub fn from_claude(m: &Value) -> Counts {
        let m = Some(m);
        Counts {
            input: int(field(m, "inputTokens")),
            output: int(field(m, "outputTokens")),
            cache_read: int(field(m, "cacheReadInputTokens")),
            cache_write: int(field(m, "cacheCreationInputTokens")),
            cache_write_1h: int(field(m, "cacheCreationEphemeral1hInputTokens")),
            cache_write_5m: int(field(m, "cacheCreationEphemeral5mInputTokens")),
            reasoning: int(field(m, "thinkingTokens")),
            cost: field(m, "costUSD").and_then(Value::as_f64).unwrap_or(0.0),
        }
    }

    /// A Codex `tokenUsage`'s `total` or `last`.
    pub fn from_codex(u: Option<&Value>) -> Counts {
        Counts {
            input: (int(field(u, "inputTokens")) - int(field(u, "cachedInputTokens"))).max(0.0),
            output: int(field(u, "outputTokens")),
            cache_read: int(field(u, "cachedInputTokens")),
            cache_write: int(field(u, "cacheWriteInputTokens")),
            // Codex doesn't say which cache.
            cache_write_1h: 0.0,
            cache_write_5m: 0.0,
            reasoning: int(field(u, "reasoningOutputTokens")),
            cost: 0.0,
        }
    }

    pub fn total(&self) -> f64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    /// The tokens fed in, which a Claude Code request's message has in full (its output count can be short).
    pub fn fed(&self) -> f64 {
        self.input + self.cache_read + self.cache_write
    }

    /// Whether every count is at least `o`'s: the same totals, gone on from there.
    pub fn covers(&self, o: &Counts) -> bool {
        self.input >= o.input
            && self.output >= o.output
            && self.cache_read >= o.cache_read
            && self.cache_write >= o.cache_write
    }

    pub fn minus(&self, o: &Counts) -> Counts {
        Counts {
            input: self.input - o.input,
            output: self.output - o.output,
            cache_read: self.cache_read - o.cache_read,
            cache_write: self.cache_write - o.cache_write,
            cache_write_1h: self.cache_write_1h - o.cache_write_1h,
            cache_write_5m: self.cache_write_5m - o.cache_write_5m,
            reasoning: (self.reasoning - o.reasoning).max(0.0),
            cost: (self.cost - o.cost).max(0.0),
        }
    }

    pub fn add(&mut self, o: &Counts) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
        self.cache_write_5m += o.cache_write_5m;
        self.reasoning += o.reasoning;
        self.cost += o.cost;
    }

    /// Scales by `f`, keeping the cache writes' split adding up if it did. Rounds half away from zero (Rust's
    /// `f64::round`, which the TypeScript copies).
    pub fn scale(&mut self, f: f64) {
        let split = write_split(self).is_some();
        self.input = (self.input * f).round();
        self.output = (self.output * f).round();
        self.cache_read = (self.cache_read * f).round();
        self.cache_write = (self.cache_write * f).round();
        self.cache_write_1h = (self.cache_write_1h * f).round();
        self.cache_write_5m = if split {
            self.cache_write - self.cache_write_1h
        } else {
            (self.cache_write_5m * f).round()
        };
        self.reasoning = (self.reasoning * f).round();
        self.cost *= f;
    }

    /// `countsEqual`: all but the cache writes' split.
    pub fn same(&self, o: &Counts) -> bool {
        self.input == o.input
            && self.output == o.output
            && self.cache_read == o.cache_read
            && self.cache_write == o.cache_write
            && self.reasoning == o.reasoning
            && self.cost == o.cost
    }
}

/// The 1-hour and 5-minute cache writes in `c`, if they're known: they add up to its writes.
pub fn write_split(c: &Counts) -> Option<(f64, f64)> {
    if c.cache_write_1h < 0.0
        || c.cache_write_5m < 0.0
        || c.cache_write_1h + c.cache_write_5m != c.cache_write
    {
        return None;
    }
    Some((c.cache_write_1h, c.cache_write_5m))
}

/// The `cache_write_1h_tokens` and `cache_write_5m_tokens` of a row: None where they aren't known (always for Codex).
pub fn split_columns(runtime: &str, n: &Counts) -> (Option<f64>, Option<f64>) {
    match (runtime == "claude").then(|| write_split(n)).flatten() {
        Some((h, m)) => (Some(h), Some(m)),
        None => (None, None),
    }
}

/// A by-model map as a snapshot's JSON object.
pub fn by_model_json(m: &ByModel) -> Value {
    Value::Object(m.iter().map(|(k, c)| (k.clone(), c.to_json())).collect())
}

/// A saved snapshot's models (it must be an object of them), or None.
pub fn by_model_of(text: &str) -> Option<ByModel> {
    let v: Value = huntaway_store::json_text::from_str(text).ok()?;
    let o = v.as_object()?;
    Some(
        o.iter()
            .map(|(k, c)| (k.clone(), Counts::from_json(c)))
            .collect(),
    )
}
