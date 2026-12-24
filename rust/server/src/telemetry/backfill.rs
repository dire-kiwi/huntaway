//! What a board did before its telemetry was turned on, as the events it would have sent then.

use std::collections::{BTreeMap, HashMap};

use rusqlite::Connection;
use serde_json::{Map, Value, json};

use super::{between, joined};
use crate::error::Res;
use crate::platform::json;
use crate::platform::row::Rows;

const BATCH: usize = 1000;

/// Rows of `events` that go together, under a name that is the same each time.
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub key: String,
    pub rows: Vec<Value>,
}
type Row = Map<String, Value>;

fn text<'a>(row: &'a Row, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}
fn or<'a>(row: &'a Row, keys: &[&str]) -> &'a str {
    keys.iter().map(|k| text(row, k)).find(|s| !s.is_empty()).unwrap_or_default()
}
fn number(row: &Row, key: &str) -> i64 {
    row.get(key).and_then(Value::as_i64).unwrap_or_default()
}
fn cost(row: &Row) -> f64 {
    row.get("cost_usd").and_then(Value::as_f64).unwrap_or_default()
}
fn tokens(row: &Row) -> Value {
    let keys = ["input_tokens", "output_tokens", "cache_read_tokens", "cache_write_tokens", "reasoning_tokens"];
    let mut out: Row = keys.iter().map(|k| ((*k).to_owned(), json!(number(row, k)))).collect();
    out.extend([("cost_usd".into(), json!(cost(row))), ("runtime".into(), json!(text(row, "runtime"))), ("model".into(), json!(text(row, "model")))]);
    Value::Object(out)
}
fn batches(kind: &str, rows: &[(i64, Value)]) -> Vec<Batch> {
    let batch = |part: &[(i64, Value)]| {
        let (first, last) = (part.first()?.0, part.last()?.0);
        Some(Batch { key: format!("{kind}:{first}-{last}:{}", part.len()), rows: part.iter().map(|(_, row)| row.clone()).collect() })
    };
    rows.chunks(BATCH).filter_map(batch).collect()
}

/// Everything from before then, of the profiles that send.
#[expect(clippy::too_many_lines, reason = "one kind of event after another")]
pub fn collect(c: &Connection, until: &str) -> Res<Vec<Batch>> {
    let all = |sql: &str| c.rows::<Row>(sql, [until]);
    let profiles = c.rows::<Row>("SELECT id, name, telemetry_titles, claude_config_ids FROM profiles WHERE telemetry = 1 ORDER BY created_at, rowid", [])?;
    let of_profile = |id: &str| profiles.iter().find(|p| text(p, "id") == id);
    if profiles.is_empty() {
        return Ok(vec![]);
    }
    let mut tasks: HashMap<String, Value> = HashMap::new();
    let sql = "SELECT t.id, t.profile_id, t.project_id, t.number, t.title, p.key FROM tasks t LEFT JOIN projects p ON p.id = t.project_id";
    for t in c.rows::<Row>(sql, [])? {
        let Some(p) = of_profile(text(&t, "profile_id")) else { continue };
        let key = text(&t, "key");
        let own = json!({
            "profile": text(p, "name"), "project_id": text(&t, "project_id"), "project_key": key, "task_id": text(&t, "id"),
            "task_key": if key.is_empty() { String::new() } else { format!("{key}-{}", number(&t, "number")) },
            "task_title": if number(p, "telemetry_titles") == 0 { "" } else { text(&t, "title") },
        });
        tasks.insert(text(&t, "id").to_owned(), own);
    }
    let of_task = |row: &Row| tasks.get(text(row, "task_id")).cloned();
    let mut out = vec![];

    let mut usage: BTreeMap<String, Vec<Row>> = BTreeMap::new();
    for u in all("SELECT u.* FROM token_usage u JOIN runs r ON r.id = u.run_id WHERE r.usage_at IS NOT NULL AND r.usage_at < ? ORDER BY u.rowid")? {
        usage.entry(text(&u, "run_id").to_owned()).or_default().push(u);
    }
    let mut rows = vec![];
    for r in all("SELECT * FROM runs WHERE status = 'exited' AND usage_at IS NOT NULL AND usage_at < ? ORDER BY seq")? {
        let Some(task) = of_task(&r) else { continue };
        let (id, ts, session) = (text(&r, "id"), or(&r, &["ended_at", "created_at"]), or(&r, &["usage_session", "session_id"]));
        let used = usage.remove(id).unwrap_or_default();
        let about = json!({"ts": ts, "run_id": id, "kind": text(&r, "kind"), "session_id": session});
        for u in &used {
            let own = json!({"event": "run_usage", "estimated": number(u, "estimated") != 0, "attrs": {"backfill": true}});
            rows.push((number(&r, "seq"), joined(joined(joined(task.clone(), about.clone()), tokens(u)), own)));
        }
        let main = used.iter().rev().max_by_key(|u| number(u, "output_tokens"));
        let error = text(&r, "result_error");
        let status = if !error.is_empty() {
            "error"
        } else if number(&r, "saw_result") != 0 {
            "success"
        } else {
            "no_result"
        };
        let end = json!({
            "event": "run_end", "runtime": main.map_or("", |u| text(u, "runtime")), "model": main.map_or("", |u| text(u, "model")),
            "status": status, "outcome": text(&r, "attention"), "exit_code": -1, "duration_ms": between(text(&r, "created_at"), ts),
            "cost_usd": used.iter().map(cost).sum::<f64>(), "error": error,
            "attrs": {"backfill": true, "stopped": text(&r, "stop"), "finished": number(&r, "finished") != 0},
        });
        rows.push((number(&r, "seq"), joined(joined(task, about), end)));
    }
    out.extend(batches("runs", &rows));

    let of_config = |config: &str| {
        let has = |p: &&Row| json::from_str::<Vec<String>>(text(p, "claude_config_ids")).is_ok_and(|ids| ids.iter().any(|id| id == config));
        profiles.iter().find(has).map(|p| json!({"profile": text(p, "name")}))
    };
    rows = vec![];
    for u in all("SELECT * FROM call_usage WHERE at < ? ORDER BY id")? {
        let config = text(&u, "config_id");
        let Some(who) = (if u["task_id"].is_null() { of_config(config) } else { of_task(&u) }) else { continue };
        let own = json!({"ts": text(&u, "at"), "event": "side_call", "kind": text(&u, "purpose"), "attrs": {"backfill": true, "config_id": config}});
        rows.push((number(&u, "id"), joined(joined(who, tokens(&u)), own)));
    }
    out.extend(batches("calls", &rows));

    rows = vec![];
    for a in all("SELECT rowid AS rid, * FROM approval_log WHERE outcome != 'pending' AND coalesce(decided_at, created_at) < ? ORDER BY rowid")? {
        let Some(task) = of_task(&a) else { continue };
        let own = json!({
            "ts": or(&a, &["decided_at", "created_at"]), "event": "permission", "tool": text(&a, "tool_name"), "status": text(&a, "decision"),
            "outcome": text(&a, "outcome"), "wait_ms": between(text(&a, "created_at"), text(&a, "decided_at")),
            "attrs": {"backfill": true, "rule": text(&a, "rule"), "by": text(&a, "answered_by")},
        });
        rows.push((number(&a, "rid"), joined(task, own)));
    }
    out.extend(batches("permissions", &rows));

    rows = vec![];
    for r in all("SELECT * FROM review_stats WHERE at < ? ORDER BY id")? {
        let Some(task) = of_task(&r) else { continue };
        let own = json!({
            "ts": text(&r, "at"), "event": "review", "run_id": text(&r, "run_id"), "status": text(&r, "verdict"), "effort": text(&r, "effort"),
            "attrs": {
                "backfill": true, "round": r["round"], "serious": r["serious"], "minor": r["minor"], "reviewer": text(&r, "label"),
                "thread_id": r["thread_id"],
            },
        });
        rows.push((number(&r, "id"), joined(task, own)));
    }
    out.extend(batches("reviews", &rows));

    rows = vec![];
    for m in all("SELECT rowid AS rid, run_id, task_id, tool, error, created_at FROM mcp_calls WHERE created_at < ? ORDER BY rowid")? {
        let Some(task) = of_task(&m) else { continue };
        let own = json!({
            "ts": text(&m, "created_at"), "event": "board_tool", "run_id": text(&m, "run_id"), "tool": text(&m, "tool"),
            "status": if m["error"].is_null() { "ok" } else { "error" }, "attrs": {"backfill": true},
        });
        rows.push((number(&m, "rid"), joined(task, own)));
    }
    out.extend(batches("tools", &rows));

    rows = vec![];
    let sql = "SELECT r.rowid AS rid, r.source, r.status, r.task_id, r.created_at, r.finished_at, a.profile_id, a.project_id, a.name, p.key
         FROM automation_runs r JOIN automations a ON a.id = r.automation_id LEFT JOIN projects p ON p.id = a.project_id
        WHERE r.finished_at IS NOT NULL AND r.finished_at < ? ORDER BY r.rowid";
    for r in all(sql)? {
        let Some(p) = of_profile(text(&r, "profile_id")) else { continue };
        let row = json!({
            "profile": text(p, "name"), "project_id": text(&r, "project_id"), "project_key": text(&r, "key"), "ts": text(&r, "finished_at"),
            "event": "automation_run", "kind": text(&r, "source"), "status": text(&r, "status"),
            "duration_ms": between(text(&r, "created_at"), text(&r, "finished_at")),
            "attrs": {"backfill": true, "automation": text(&r, "name"), "task": text(&r, "task_id")},
        });
        rows.push((number(&r, "rid"), row));
    }
    out.extend(batches("automations", &rows));
    Ok(out)
}
