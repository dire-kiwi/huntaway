//! `tasks.*` (apps/server/src/rpc/tasks.ts): the reads so far. Those that reach unported areas answer `Unavailable`
//! from the catalog: `tasks.unmerged` (GitHub's pull requests), `tasks.skills` (the agents' tools).

use huntaway_protocol::domain::{Context, TasksGet, TasksList};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::tasks;
use huntaway_protocol::session::Scope;
use huntaway_store::rows::task;
use serde_json::Value;

use super::{Registry, answer};
use crate::board::Fail;

pub fn register(r: &mut Registry) {
    r.unary(
        "tasks.list",
        Some(Scope::Read),
        |call, p: TasksList| async move { answer(call.server.board.tasks_list(&p.filter)) },
    );
    r.unary(
        "tasks.get",
        Some(Scope::Read),
        |call, p: TasksGet| async move { answer(call.server.board.tasks_get(&p.id)) },
    );
    r.method::<tasks::Context, _, _>(|call, p| async move {
        answer(call.server.db.read(|c| context(c, &p.id)))
    });
}

/// `tasks.context` (`ContextMeter.get`): the task's context window as last measured, and the breakdown of what is in
/// it (its `context_detail`, JSON kept as text; null when there is none or it doesn't read). By id.
fn context(c: &rusqlite::Connection, id: &str) -> Result<tasks::ContextSuccess, Fail> {
    let row = task::get(c, id)?.ok_or_else(|| Fail::Error(RpcError::not_found("task", id)))?;
    let context: Option<Context> = match row.context {
        Some(ctx) => serde_json::to_value(ctx)
            .and_then(serde_json::from_value)
            .map_err(|e| Fail::Defect(format!("a task's context doesn't fit the contract: {e}")))?,
        None => None,
    };
    let detail = row
        .context_detail
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(js_numbers)
        .unwrap_or(Value::Null);
    Ok(tasks::ContextSuccess { context, detail })
}

/// Numbers as JavaScript writes them back: a whole number read as `1.0` is written `1`.
fn js_numbers(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 => {
                Value::from(f as i64)
            }
            _ => Value::Number(n),
        },
        Value::Array(a) => Value::Array(a.into_iter().map(js_numbers).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, js_numbers(v))).collect()),
        other => other,
    }
}
