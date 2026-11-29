//! `huntaway telemetry backfill`'s rows (apps/server/src/platform/telemetry/backfill.ts): a host's history from before
//! it sent telemetry, for the profiles that send now, from the tables the board's analytics read. Each row is picked by
//! when the server would have sent it, and only if that's before `telemetry_since`; each batch's deduplication token is
//! made from its rows' ids, so running it again sends nothing ClickHouse doesn't drop.

use std::collections::HashMap;

use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value, json};

use super::{Row, elapsed_ms, js_num, row};

const BATCH: usize = 1000;

/// A batch for one insert into `events`: `key` says what its rows are (their kind and first and last ids).
#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub table: &'static str,
    pub key: String,
    pub rows: Vec<Row>,
}

type Any = Map<String, Value>;

/// A query's rows as JSON objects, column by column (SQLite's integers as numbers, reals as numbers).
fn q(conn: &Connection, sql: &str, params: &[&dyn rusqlite::ToSql]) -> rusqlite::Result<Vec<Any>> {
    let mut s = conn.prepare(sql)?;
    let names: Vec<String> = s.column_names().map(|n| n.to_string()).collect();
    let rows = s.query_map(params, |r| {
        let mut out = Map::new();
        for (i, name) in names.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => js_num(f),
                ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                ValueRef::Blob(_) => Value::Null,
            };
            out.insert(name.clone(), v);
        }
        Ok(out)
    })?;
    rows.collect()
}

fn s(v: Option<&Value>) -> String {
    v.and_then(Value::as_str).unwrap_or_default().to_string()
}
fn n(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}
fn sn(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}
fn get(v: &Any, k: &str) -> Value {
    v.get(k).cloned().unwrap_or(Value::Null)
}

/// `{...base, ...more}`.
fn spread(base: &Row, more: Value) -> Row {
    let mut out = base.clone();
    for (k, v) in row(more) {
        out.insert(k, v);
    }
    out
}

fn id_text(v: f64) -> String {
    super::js_string(v)
}

/// Every row to send from before `until`, in batches of 1000.
pub fn collect(conn: &Connection, until: &str) -> rusqlite::Result<Vec<Batch>> {
    let sending = q(
        conn,
        "SELECT id, name, telemetry_titles, claude_config_ids FROM profiles WHERE telemetry = 1 ORDER BY created_at, rowid",
        &[],
    )?;
    let mut profiles: HashMap<String, (String, bool)> = HashMap::new();
    for p in &sending {
        profiles.insert(
            s(p.get("id")),
            (s(p.get("name")), n(p.get("telemetry_titles")) != 0.0),
        );
    }
    if profiles.is_empty() {
        return Ok(vec![]);
    }
    let mut tasks: HashMap<String, Row> = HashMap::new();
    for t in q(
        conn,
        "SELECT t.id, t.profile_id, t.project_id, t.number, t.title, p.key FROM tasks t LEFT JOIN projects p ON p.id = t.project_id",
        &[],
    )? {
        let Some((name, titles)) = profiles.get(&s(t.get("profile_id"))) else {
            continue;
        };
        let key = s(t.get("key"));
        tasks.insert(
            s(t.get("id")),
            row(json!({
                "profile": name,
                "project_id": s(t.get("project_id")),
                "project_key": key,
                "task_id": s(t.get("id")),
                "task_key": if key.is_empty() { String::new() } else { format!("{key}-{}", id_text(n(t.get("number")))) },
                "task_title": if *titles { s(t.get("title")) } else { String::new() },
            })),
        );
    }
    let of_task = |id: Option<&Value>| id.and_then(Value::as_str).and_then(|i| tasks.get(i));
    let mut batches = vec![];
    let mut add = |kind: &str, rows: Vec<(String, Row)>| {
        for part in rows.chunks(BATCH) {
            let (Some(first), Some(last)) = (part.first(), part.last()) else {
                continue;
            };
            batches.push(Batch {
                table: "events",
                key: format!("{kind}:{}-{}:{}", first.0, last.0, part.len()),
                rows: part.iter().map(|(_, r)| r.clone()).collect(),
            });
        }
    };

    // Runs: run_usage for each model, and run_end, by when they were counted.
    let mut usage: HashMap<String, Vec<Any>> = HashMap::new();
    for u in q(
        conn,
        "SELECT u.* FROM token_usage u JOIN runs r ON r.id = u.run_id WHERE r.usage_at IS NOT NULL AND r.usage_at < ?",
        &[&until],
    )? {
        usage.entry(s(u.get("run_id"))).or_default().push(u);
    }
    let mut runs = vec![];
    for r in q(
        conn,
        "SELECT * FROM runs WHERE status = 'exited' AND usage_at IS NOT NULL AND usage_at < ? ORDER BY seq",
        &[&until],
    )? {
        let Some(t) = of_task(r.get("task_id")) else {
            continue;
        };
        let ts = sn(r.get("ended_at")).unwrap_or_else(|| s(r.get("created_at")));
        let id = id_text(n(r.get("seq")));
        let session = sn(r.get("usage_session"))
            .or_else(|| sn(r.get("session_id")))
            .unwrap_or_default();
        let mut cost = 0.0;
        let mut main: Option<&Any> = None;
        let none = vec![];
        for u in usage.get(&s(r.get("id"))).unwrap_or(&none) {
            cost += n(u.get("cost_usd"));
            if main.is_none_or(|m| n(u.get("output_tokens")) > n(m.get("output_tokens"))) {
                main = Some(u);
            }
            runs.push((
                id.clone(),
                spread(
                    t,
                    json!({
                        "ts": ts, "event": "run_usage", "run_id": get(&r, "id"), "kind": get(&r, "kind"),
                        "runtime": get(u, "runtime"), "model": get(u, "model"), "session_id": session,
                        "input_tokens": js_num(n(u.get("input_tokens"))), "output_tokens": js_num(n(u.get("output_tokens"))),
                        "cache_read_tokens": js_num(n(u.get("cache_read_tokens"))),
                        "cache_write_tokens": js_num(n(u.get("cache_write_tokens"))),
                        "reasoning_tokens": js_num(n(u.get("reasoning_tokens"))), "cost_usd": js_num(n(u.get("cost_usd"))),
                        "estimated": n(u.get("estimated")) != 0.0, "attrs": {"backfill": true},
                    }),
                ),
            ));
        }
        let status = if sn(r.get("result_error")).is_some() {
            "error"
        } else if n(r.get("saw_result")) != 0.0 {
            "success"
        } else {
            "no_result"
        };
        runs.push((
            id,
            spread(
                t,
                json!({
                    "ts": ts, "event": "run_end", "run_id": get(&r, "id"), "kind": get(&r, "kind"),
                    "runtime": main.map(|m| s(m.get("runtime"))).unwrap_or_default(),
                    "model": main.map(|m| s(m.get("model"))).unwrap_or_default(),
                    "session_id": session, "status": status, "outcome": s(r.get("attention")), "exit_code": -1,
                    "duration_ms": elapsed_ms(&s(r.get("created_at")), &ts), "cost_usd": js_num(cost),
                    "error": s(r.get("result_error")),
                    "attrs": {"backfill": true, "stopped": s(r.get("stop")), "finished": n(r.get("finished")) != 0.0},
                }),
            ),
        ));
    }
    add("runs", runs);

    // Side calls: a task's with its task, a config's with the first profile that sends and has it.
    let mut configs: HashMap<String, Row> = HashMap::new();
    for p in &sending {
        let ids: Vec<String> =
            serde_json::from_str(&s(p.get("claude_config_ids"))).unwrap_or_default();
        for id in ids {
            configs
                .entry(id)
                .or_insert_with(|| row(json!({"profile": s(p.get("name"))})));
        }
    }
    let mut calls = vec![];
    for u in q(
        conn,
        "SELECT * FROM call_usage WHERE at < ? ORDER BY id",
        &[&until],
    )? {
        let who = if !get(&u, "task_id").is_null() {
            of_task(u.get("task_id"))
        } else {
            u.get("config_id")
                .and_then(Value::as_str)
                .and_then(|c| configs.get(c))
        };
        let Some(who) = who else { continue };
        let mut attrs = row(json!({"backfill": true}));
        if let Some(c) = u.get("config_id").and_then(Value::as_str) {
            attrs.insert("config_id".into(), json!(c));
        }
        calls.push((
            id_text(n(u.get("id"))),
            spread(
                who,
                json!({
                    "ts": get(&u, "at"), "event": "side_call", "kind": get(&u, "purpose"), "runtime": get(&u, "runtime"),
                    "model": get(&u, "model"), "input_tokens": js_num(n(u.get("input_tokens"))),
                    "output_tokens": js_num(n(u.get("output_tokens"))),
                    "cache_read_tokens": js_num(n(u.get("cache_read_tokens"))),
                    "cache_write_tokens": js_num(n(u.get("cache_write_tokens"))),
                    "reasoning_tokens": js_num(n(u.get("reasoning_tokens"))), "cost_usd": js_num(n(u.get("cost_usd"))),
                    "attrs": attrs,
                }),
            ),
        ));
    }
    add("calls", calls);

    // Permission prompts and the calls rules decided, by when they were decided.
    let mut perms = vec![];
    for a in q(
        conn,
        "SELECT rowid AS rid, * FROM approval_log WHERE outcome != 'pending' AND coalesce(decided_at, created_at) < ? ORDER BY rowid",
        &[&until],
    )? {
        let Some(t) = of_task(a.get("task_id")) else {
            continue;
        };
        let decided = sn(a.get("decided_at"));
        perms.push((
            id_text(n(a.get("rid"))),
            spread(
                t,
                json!({
                    "ts": decided.clone().map(Value::String).unwrap_or_else(|| get(&a, "created_at")),
                    "event": "permission", "tool": get(&a, "tool_name"), "status": get(&a, "decision"),
                    "outcome": get(&a, "outcome"),
                    "wait_ms": decided.as_deref().map(|d| elapsed_ms(&s(a.get("created_at")), d)).unwrap_or(0),
                    "attrs": {"backfill": true, "rule": get(&a, "rule"), "by": s(a.get("answered_by"))},
                }),
            ),
        ));
    }
    add("permissions", perms);

    let mut reviews = vec![];
    for r in q(
        conn,
        "SELECT * FROM review_stats WHERE at < ? ORDER BY id",
        &[&until],
    )? {
        let Some(t) = of_task(r.get("task_id")) else {
            continue;
        };
        let minor = match get(&r, "minor") {
            Value::Null => json!(""),
            v => v,
        };
        reviews.push((
            id_text(n(r.get("id"))),
            spread(
                t,
                json!({
                    "ts": get(&r, "at"), "event": "review", "run_id": s(r.get("run_id")), "status": get(&r, "verdict"),
                    "effort": s(r.get("effort")),
                    "attrs": {"backfill": true, "round": get(&r, "round"), "serious": get(&r, "serious"), "minor": minor,
                        "reviewer": s(r.get("label")), "thread_id": get(&r, "thread_id")},
                }),
            ),
        ));
    }
    add("reviews", reviews);

    let mut tools = vec![];
    for m in q(
        conn,
        "SELECT rowid AS rid, id, run_id, task_id, tool, status, error, created_at FROM mcp_calls WHERE created_at < ? ORDER BY rowid",
        &[&until],
    )? {
        let Some(t) = of_task(m.get("task_id")) else {
            continue;
        };
        tools.push((
            id_text(n(m.get("rid"))),
            spread(
                t,
                json!({
                    "ts": get(&m, "created_at"), "event": "board_tool", "run_id": get(&m, "run_id"), "tool": get(&m, "tool"),
                    "status": if get(&m, "error").is_null() { "ok" } else { "error" }, "attrs": {"backfill": true},
                }),
            ),
        ));
    }
    add("tools", tools);

    let mut autos = vec![];
    for r in q(
        conn,
        "SELECT r.rowid AS rid, r.source, r.status, r.task_id, r.created_at, r.finished_at, a.profile_id, a.project_id, a.name, p.key
           FROM automation_runs r JOIN automations a ON a.id = r.automation_id LEFT JOIN projects p ON p.id = a.project_id
          WHERE r.finished_at IS NOT NULL AND r.finished_at < ? ORDER BY r.rowid",
        &[&until],
    )? {
        let Some((name, _)) = profiles.get(&s(r.get("profile_id"))) else {
            continue;
        };
        autos.push((
            id_text(n(r.get("rid"))),
            row(json!({
                "profile": name, "project_id": s(r.get("project_id")), "project_key": s(r.get("key")),
                "ts": get(&r, "finished_at"), "event": "automation_run", "kind": get(&r, "source"),
                "status": get(&r, "status"),
                "duration_ms": elapsed_ms(&s(r.get("created_at")), &s(r.get("finished_at"))),
                "attrs": {"backfill": true, "automation": get(&r, "name"), "task": s(r.get("task_id"))},
            })),
        ));
    }
    add("automations", autos);
    Ok(batches)
}
