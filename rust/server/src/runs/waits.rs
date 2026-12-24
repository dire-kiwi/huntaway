//! An agent that waits (the board's `wait` tool), as its task shows it: until its turn goes on, and with the subagent of its
//! own that ended meanwhile.

use serde_json::{Value, json};

use super::run::Run;
use crate::error::Res;
use crate::platform::db::Tx;
use crate::platform::time;
use crate::tasks::repo::{self, Edit, put};
use crate::threads::readers;
use crate::threads::store::text;

pub fn is_wait_tool(tool: &str) -> bool {
    crate::agents::BOARD_SERVERS.iter().any(|name| tool == format!("mcp__{name}__wait"))
}

/// Whether the agent does something else than wait.
fn is_activity(line: &Value) -> bool {
    let blocks = || line["message"]["content"].as_array().into_iter().flatten();
    line["type"] == "assistant" && line["parent_tool_use_id"].is_null() && blocks().any(|b| b["type"] == "tool_use" && !is_wait_tool(text(b, "name")))
}

fn end_of(line: &Value) -> Option<&'static str> {
    let status = match text(line, "subtype") {
        "task_notification" => text(line, "status"),
        "task_updated" => text(&line["patch"], "status"),
        _ => return None,
    };
    match status {
        "completed" | "success" => Some("completed"),
        "failed" | "error" => Some("failed"),
        "killed" | "stopped" | "cancelled" | "interrupted" => Some("stopped"),
        _ => None,
    }
}

pub fn over(t: &Tx<'_>, task: &str, run: &str) -> Res<()> {
    let Some(task) = repo::get(t, task)?.filter(|x| x.agent_wait.as_ref().is_some_and(|w| w.run_id == run)) else { return Ok(()) };
    let mut edit = Edit::of(&task);
    put!(edit.agent_wait = None);
    repo::commit(t, &task.id, &edit, &time::now()).map(drop)
}

/// Notes that a subagent of the one who waits ended: which, by its call or its task.
pub fn subagent_ended(t: &Tx<'_>, run: &Run, call: Option<&str>, subagent: Option<&str>, status: &str, summary: Option<&str>) -> Res<()> {
    let Some(task) = repo::get(t, &run.task_id)? else { return Ok(()) };
    let Some(mut wait) = task.agent_wait.clone().filter(|w| w.run_id == run.id && w.subagent_finished.is_none()) else { return Ok(()) };
    let Some(call) = readers::subagent_call(t, &run.task_id, call, subagent)? else { return Ok(()) };
    wait.subagent_finished = Some(json!({"status": status, "summary": summary, "task_id": subagent, "tool_use_id": call}));
    let mut edit = Edit::of(&task);
    put!(edit.agent_wait = Some(wait));
    repo::commit(t, &task.id, &edit, &time::now()).map(drop)
}

pub fn line(t: &Tx<'_>, run: &Run, line: &Value) -> Res<()> {
    if line["type"] == "result" || is_activity(line) {
        return over(t, &run.task_id, &run.id);
    }
    match end_of(line).filter(|_| line["type"] == "system") {
        Some(status) => subagent_ended(t, run, line["tool_use_id"].as_str(), line["task_id"].as_str(), status, line["summary"].as_str()),
        None => Ok(()),
    }
}
