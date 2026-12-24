//! How full a thread's context is: what its agent says of it, what each turn used, and when it was compacted.

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use super::claude::tools::uint;
use crate::app::Inner;
use crate::contract::types::Context;
use crate::error::Res;
use crate::platform::db::Tx;
use crate::platform::json;
use crate::platform::row::Rows;
use crate::platform::text::uuid;
use crate::platform::time;
use crate::runs::run::{Kind, Run};
use crate::tasks::repo::{self, Edit, put};
use crate::threads::store::messaged_since;

const PREFIX: &str = "context-";

fn number(value: &Value) -> Option<i64> {
    uint(value).and_then(|n| i64::try_from(n).ok())
}
fn of(t: &Tx<'_>, task: &str) -> Res<Option<Context>> {
    Ok(repo::get(t, task)?.and_then(|x| x.context))
}
fn save(t: &Tx<'_>, task: &str, context: Option<Context>) -> Res<()> {
    let Some(before) = repo::get(t, task)? else { return Ok(()) };
    let mut edit = Edit::of(&before);
    put!(edit.context = context);
    repo::commit(t, task, &edit, &time::now()).map(drop)
}
fn set_tokens(t: &Tx<'_>, task: &str, tokens: i64, max: Option<i64>) -> Res<()> {
    let old = of(t, task)?;
    let max_tokens = max.or_else(|| old.as_ref()?.max_tokens);
    if old.as_ref().is_some_and(|c| (c.tokens, c.max_tokens) == (tokens, max_tokens)) {
        return Ok(());
    }
    save(t, task, Some(Context { tokens, max_tokens, updated_at: time::now(), ..old.unwrap_or_default() }))
}
fn turn_usage(c: &Connection, run: &str, tokens: i64) -> Res<()> {
    c.run("UPDATE runs SET turn_start_tokens = COALESCE(turn_start_tokens, ?1), turn_tokens = ?1 WHERE id = ?2", params![tokens, run]).map(drop)
}

/// The tokens Claude Code sent the model with this line, unless it is a subagent's.
pub fn tokens_of(line: &Value) -> Option<i64> {
    let (message, usage) = (&line["message"], &line["message"]["usage"]);
    if !line["parent_tool_use_id"].is_null() || !usage.is_object() || message["model"].as_str().is_some_and(|m| m.starts_with('<')) {
        return None;
    }
    let sum = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"].iter().filter_map(|k| number(&usage[k])).sum();
    (sum > 0).then_some(sum)
}
pub fn on_tokens(t: &Tx<'_>, run: &Run, tokens: i64, max: Option<i64>) -> Res<()> {
    turn_usage(t, &run.id, tokens)?;
    set_tokens(t, &run.task_id, tokens, max)
}
/// Codex's `thread/tokenUsage/updated`.
pub fn on_codex_usage(t: &Tx<'_>, run: &Run, params: &Value) -> Res<()> {
    let session = repo::get(t, &run.task_id)?.and_then(|x| x.session_id);
    if let (Some(session), Some(thread)) = (session, params["threadId"].as_str())
        && session != thread
    {
        return Ok(());
    }
    let usage = &params["tokenUsage"];
    match number(&usage["last"]["totalTokens"]) {
        Some(tokens) => on_tokens(t, run, tokens, number(&usage["modelContextWindow"])),
        None => Ok(()),
    }
}

pub fn on_compacted(t: &Tx<'_>, run: &Run, about: &Value) -> Res<()> {
    let before = of(t, &run.task_id)?;
    let source = if about["trigger"] == "auto" {
        "auto"
    } else if run.kind == Kind::Compact && !messaged_since(t, &run.task_id, &run.created_at)? {
        "idle"
    } else {
        "user"
    };
    let whole = |key: &str| about[key].as_i64();
    t.run(
        "INSERT INTO context_stats (task_id, run_id, kind, at, tokens, post_tokens, max_tokens, model, source, duration_ms)
          VALUES (?, ?, 'compact', ?, ?, ?, ?, ?, ?, ?)",
        params![
            run.task_id,
            run.id,
            time::now(),
            whole("pre_tokens").or(before.as_ref().map(|c| c.tokens)),
            whole("post_tokens"),
            before.as_ref().and_then(|c| c.max_tokens),
            before.as_ref().and_then(|c| c.model.clone()),
            source,
            whole("duration_ms")
        ],
    )?;
    let Some(tokens) = number(&about["post_tokens"]) else { return Ok(()) };
    t.run("UPDATE runs SET turn_tokens = ? WHERE id = ? AND turn_tokens IS NOT NULL", params![tokens, run.id])?;
    set_tokens(t, &run.task_id, tokens, None)
}

/// Keeps what a turn that ended used.
pub fn record_turn(t: &Tx<'_>, run: &Run, cost: Option<f64>) -> Res<()> {
    if run.kind == Kind::Compact {
        return Ok(());
    }
    let used = "FROM runs WHERE id = ?";
    let (start, end): (Option<i64>, Option<i64>) =
        (t.one(&format!("SELECT turn_start_tokens {used}"), [&run.id])?, t.one(&format!("SELECT turn_tokens {used}"), [&run.id])?);
    t.run("UPDATE runs SET turn_start_tokens = NULL, turn_tokens = NULL WHERE id = ?", [&run.id])?;
    let Some(tokens) = end else { return Ok(()) };
    let now = of(t, &run.task_id)?.unwrap_or_default();
    t.run(
        "INSERT INTO context_stats (task_id, run_id, kind, at, tokens, start_tokens, max_tokens, model, cost_usd) VALUES (?, ?, 'turn', ?, ?, ?, ?, ?, ?)",
        params![run.task_id, run.id, time::now(), tokens, start, now.max_tokens, now.model, cost],
    )?;
    Ok(())
}

/// Learns the model's window from a turn's result, until the agent says it.
pub fn on_result(t: &Tx<'_>, task: &str, line: &Value) -> Res<()> {
    let Some(models) = line["modelUsage"].as_object() else { return Ok(()) };
    let Some(now) = of(t, task)?.filter(|c| c.max_tokens.is_none()) else { return Ok(()) };
    let max_tokens = match now.model.as_ref().and_then(|m| models.get(m)) {
        Some(own) => number(&own["contextWindow"]),
        None => models.values().filter_map(|m| number(&m["contextWindow"])).max(),
    };
    if max_tokens.is_some() { save(t, task, Some(Context { max_tokens, ..now })) } else { Ok(()) }
}

/// Asks the agent how full its context is.
pub fn request_line() -> String {
    let request = json!({"subtype": "get_context_usage", "detail": "summary"});
    json!({"type": "control_request", "request_id": format!("{PREFIX}{}", uuid()), "request": request}).to_string()
}
pub fn on_response(t: &Tx<'_>, task: &str, response: &Value) -> Res<()> {
    let ours = response["request_id"].as_str().is_some_and(|id| id.starts_with(PREFIX)) && response["subtype"] == "success";
    let Some(mut detail) = response["response"].as_object().filter(|_| ours).cloned() else { return Ok(()) };
    detail.remove("gridRows");
    let get = |key: &str| detail.get(key).unwrap_or(&Value::Null);
    let old = of(t, task)?.unwrap_or_default();
    let at = time::now();
    let context = Context {
        tokens: number(get("totalTokens")).unwrap_or(old.tokens),
        max_tokens: number(get("maxTokens")).or(old.max_tokens),
        compact_at: if *get("isAutoCompactEnabled") == false { None } else { number(get("autoCompactThreshold")) },
        model: get("model").as_str().map(str::to_owned).or(old.model),
        updated_at: at.clone(),
        detail_at: Some(at),
    };
    save(t, task, Some(context))?;
    set_detail(t, task, Some(json!(detail).to_string()))
}
fn set_detail(t: &Tx<'_>, task: &str, detail: Option<String>) -> Res<()> {
    t.run("UPDATE tasks SET context_detail = ? WHERE id = ?", params![detail, task]).map(drop)
}
pub fn clear(t: &Tx<'_>, task: &str) -> Res<()> {
    save(t, task, None)?;
    set_detail(t, task, None)
}

/// What the task's context view shows.
pub fn view(app: &Inner, task: &str) -> Res<Value> {
    app.read(|t| {
        let context = repo::need(t, task)?.context;
        let detail: Option<String> = t.one("SELECT context_detail FROM tasks WHERE id = ?", [task])?;
        Ok(json!({"context": context, "detail": detail.and_then(|d| json::from_str::<Value>(&d).ok())}))
    })
}
pub fn last_compaction(c: &Connection, task: &str) -> Res<Option<String>> {
    c.one("SELECT MAX(at) FROM context_stats WHERE task_id = ? AND kind = 'compact'", [task])
}
