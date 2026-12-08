//! An Antigravity account's plan limits (apps/server/src/agents/acp/usage.ts; HE-150), as `agy usage --json` (1.5.22 and
//! later) prints them: groups of models metered apart (Gemini; Claude and GPT), each with a 5-hour and a weekly limit.

use huntaway_board::usage::limits::parse_time;
use huntaway_protocol::contracts::usage::UsageLimit;
use serde_json::{Map, Value};

use crate::json::{is_js_space, js_trim};

/// An optional field: absent (`Some(None)`), read by `read`, or of another type, null included (None).
fn optional<'a, T>(
    o: &'a Map<String, Value>,
    key: &str,
    read: impl Fn(&'a Value) -> Option<T>,
) -> Option<Option<T>> {
    o.get(key).map_or(Some(None), |v| read(v).map(Some))
}

struct Bucket<'a> {
    id: &'a str,
    name: Option<&'a str>,
    window: Option<&'a str>,
    remaining_fraction: Option<f64>,
    reset_time: Option<&'a str>,
}

fn bucket(v: &Value) -> Option<Bucket<'_>> {
    let o = v.as_object()?;
    Some(Bucket {
        id: o.get("id")?.as_str()?,
        name: optional(o, "name", Value::as_str)?,
        window: optional(o, "window", Value::as_str)?,
        remaining_fraction: optional(o, "remaining_fraction", Value::as_f64)?,
        reset_time: optional(o, "reset_time", Value::as_str)?,
    })
}

fn buckets(v: &Value) -> Option<Vec<Bucket<'_>>> {
    v.as_array()?.iter().map(bucket).collect()
}

/// A group's models: "Gemini Models", "Claude and GPT models" without the last word.
fn group_name(name: &str) -> &str {
    let models = "models".len();
    let cut = name.len().checked_sub(models).filter(|at| {
        name.is_char_boundary(*at)
            && name[*at..].eq_ignore_ascii_case("models")
            && name[..*at].ends_with(is_js_space)
    });
    match js_trim(&name[..cut.unwrap_or(name.len())]) {
        "" => "Antigravity",
        group => group,
    }
}

/// The limits in `agy usage --json`'s output, each group's 5-hour one first; None if it doesn't read or has none.
pub fn antigravity_limits(stdout: &str) -> Option<Vec<UsageLimit>> {
    let output: Value = huntaway_store::json_text::from_str(js_trim(stdout)).ok()?;
    (output.get("status")?.as_str()? == "SUCCESS").then_some(())?;
    let groups = output.pointer("/command/data/groups")?.as_array()?;
    let mut limits = vec![];
    for g in groups {
        let g = g.as_object()?;
        let group = group_name(optional(g, "name", Value::as_str)?.unwrap_or_default());
        let mut buckets = optional(g, "buckets", buckets)?.unwrap_or_default();
        buckets.sort_by_key(|b| b.window != Some("5h"));
        for b in buckets {
            let Some(remaining) = b.remaining_fraction else {
                continue;
            };
            let used = (1.0 - remaining).clamp(0.0, 1.0);
            let window = match b.window {
                Some("5h") => "5-hour",
                Some("weekly") => "Weekly",
                _ => b.name.unwrap_or(b.id),
            };
            limits.push(UsageLimit {
                id: b.id.to_owned(),
                label: format!("{group} · {window}"),
                group: Some(group.to_owned()),
                percent: (used * 1000.0).round() / 10.0,
                // A limit nothing has been used of resets at the epoch: its window hasn't begun.
                resets_at: b
                    .reset_time
                    .filter(|t| parse_time(t).is_some_and(|at| at > 0))
                    .map(str::to_owned),
            });
        }
    }
    (!limits.is_empty()).then_some(limits)
}
