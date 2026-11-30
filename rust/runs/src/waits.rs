//! What a run's output tells the wait its agent is in (apps/server/src/runs/RunWaits.ts; the board's `wait` tool is
//! huntaway-mcp's `board::waits`; docs/plan/inventory/03-mcp.md 2.8). The stored wait (`tasks.agent_wait`) is what the
//! wait's call watches: it reads it again on every `task` event of its task, so these write it and the caller publishes
//! the task (each returns whether it wrote), and the wait ends. The runs area is below `mcp`, so it reaches the wait
//! through the column, as the TypeScript does.
//!
//! - The agent's own thread calling a tool other than `wait` (a Claude `assistant` line with no `parent_tool_use_id`, a
//!   Codex `Working`) is the run carrying on with other work: its wait ends ([`over`]). A subagent's calls don't count,
//!   so an agent can wait for its subagents; nor do permission prompts.
//! - A subagent (an `Agent` or `Task` call) completing, failing or stopping is recorded on the wait, the first only,
//!   kept until the call returns (a retried wait after a restart returns it): `subagent_finished`.
//! - A turn that ended isn't waiting any more, even if the agent gave up on the call; nor is a run that ended (`over`,
//!   which the end of a run calls).
//!
//! All of it in the caller's transaction (the line's, for a line): what a subagent's end is about is read through it.

use huntaway_agents::claude::lines::{AssistantBlock, ClaudeLine, TaskLine};
use huntaway_agents::json::flat;
use huntaway_platform::db::Tx;
use huntaway_protocol::thread::Item;
use huntaway_shared::approval_rules::BOARD_SERVER_NAMES;
use huntaway_store::rows::json::AgentWait;
use huntaway_store::rows::task as task_rows;
use huntaway_threads::readers::{call_id_of, tool_name};
use huntaway_threads::store::{self as thread_store, Scan};
use rusqlite::Connection;
use serde_json::json;

use crate::Run;

type R<T> = Result<T, huntaway_store::Error>;

/// Whether a tool, as an agent's tool calls name it, is the board's `wait` (under any of the board server's names).
pub fn is_wait_tool(tool: &str) -> bool {
    BOARD_SERVER_NAMES
        .iter()
        .any(|name| tool == format!("mcp__{name}__wait"))
}

/// Whether a line is the agent's own thread (not a subagent) calling a tool other than `wait`.
pub fn is_activity(line: &ClaudeLine) -> bool {
    let ClaudeLine::Assistant(a) = line else {
        return false;
    };
    flat(&a.parent_tool_use_id).is_none()
        && a.message
            .content
            .iter()
            .any(|b| matches!(b, AssistantBlock::ToolUse(t) if !is_wait_tool(&t.name)))
}

/// How a subagent's lifecycle line says it ended (`completed`, `failed` or `stopped`): a `task_notification`'s status
/// or a `task_updated`'s new one, when it is terminal. Progress, a start and anything else is None.
pub fn subagent_end(line: &TaskLine) -> Option<&'static str> {
    let raw = match line.subtype.as_str() {
        "task_notification" => flat(&line.status).map(String::as_str),
        "task_updated" => flat(&line.patch)
            .and_then(|p| flat(&p.status))
            .map(String::as_str),
        _ => None,
    };
    huntaway_agents::claude::subagents::subagent_end(raw)
}

/// The task's stored wait changed by `change` (None: left as it is), written with `updated_at` now.
fn write_wait(
    c: &Connection,
    task: &str,
    change: impl FnOnce(&AgentWait) -> Option<Option<AgentWait>>,
) -> R<bool> {
    let Some(mut row) = task_rows::get(c, task)? else {
        return Ok(false);
    };
    let Some(wait) = &row.agent_wait else {
        return Ok(false);
    };
    let Some(next) = change(wait) else {
        return Ok(false);
    };
    row.agent_wait = next;
    row.updated_at = thread_store::now();
    task_rows::update(c, &row)?;
    Ok(true)
}

/// Run `run` of `task` carried on with other work, or its turn or the run ended: its wait is over (a later run's
/// isn't).
pub fn over(c: &Connection, task: &str, run: &str) -> R<bool> {
    write_wait(c, task, |w| (w.run_id == run).then_some(None))
}

/// The Agent or Task call a subagent's lifecycle line is about (`ThreadReaders.subagentCall`, read through `c`): the
/// call it names (`tool_use_id`), or the one whose subagent is its `task_id`. None for none, or for a call that is no
/// Agent or Task (a forked skill, a background shell).
fn subagent_call(
    c: &Connection,
    task: &str,
    tool_use_id: Option<&str>,
    task_id: Option<&str>,
) -> R<Option<String>> {
    let id = match tool_use_id {
        Some(id) => id.to_owned(),
        None => {
            let Some(task_id) = task_id else {
                return Ok(None);
            };
            let scan = Scan {
                types: &["tool_call"],
                subagent_task: Some(task_id),
                limit: 1,
                ..Scan::default()
            };
            let Some(started) = thread_store::newest(c, task, &scan)?.into_iter().next() else {
                return Ok(None);
            };
            call_id_of(&started).to_owned()
        }
    };
    let scan = Scan {
        types: &["tool_call"],
        id: Some(&id),
        limit: i64::MAX,
        ..Scan::default()
    };
    let found = thread_store::newest(c, task, &scan)?.into_iter().any(|e| {
        call_id_of(&e) == id
            && matches!(&e.item, Item::ToolCall(t) if ["Agent", "Task"].contains(&tool_name(t).as_str()))
    });
    Ok(found.then_some(id))
}

/// A subagent of `run` ended with `status`: recorded on the run's wait, the first only. One read and one write with
/// nothing in between: another call can end the wait or start a new one meanwhile.
pub fn subagent_finished(
    c: &Connection,
    run: &Run,
    tool_use_id: Option<&str>,
    task_id: Option<&str>,
    summary: Option<&str>,
    status: &str,
) -> R<bool> {
    let Some(row) = task_rows::get(c, &run.task_id)? else {
        return Ok(false);
    };
    let Some(wait) = &row.agent_wait else {
        return Ok(false);
    };
    if wait.run_id != run.id || wait.subagent_finished.is_some() {
        return Ok(false);
    }
    // A background shell's or an internal agent's end isn't a subagent's.
    let Some(call) = subagent_call(c, &run.task_id, tool_use_id, task_id)? else {
        return Ok(false);
    };
    let finished = json!({
        "status": status,
        "summary": summary,
        "task_id": task_id,
        "tool_use_id": call,
    });
    write_wait(c, &run.task_id, |w| {
        Some(Some(AgentWait {
            subagent_finished: Some(finished),
            ..w.clone()
        }))
    })
}

/// What a line of a Claude run's output says about its wait: activity of its own thread ends it, a subagent's end is
/// recorded on it, a turn's end (`result`) ends it. Whether the task was written (to publish).
pub fn line(tx: &mut Tx<'_>, run: &Run, line: &ClaudeLine) -> R<bool> {
    if matches!(line, ClaudeLine::Result(_)) || is_activity(line) {
        return over(tx, &run.task_id, &run.id);
    }
    if let ClaudeLine::Task(t) = line
        && (t.subtype == "task_notification" || t.subtype == "task_updated")
        && let Some(status) = subagent_end(t)
    {
        return subagent_finished(
            tx,
            run,
            flat(&t.tool_use_id).map(String::as_str),
            flat(&t.task_id).map(String::as_str),
            flat(&t.summary).map(String::as_str),
            status,
        );
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_agents::claude::lines::decode_line;

    fn line_of(v: serde_json::Value) -> ClaudeLine {
        decode_line(&v.to_string()).expect("a line")
    }

    fn end_of(v: serde_json::Value) -> Option<&'static str> {
        let mut v = v;
        v["type"] = json!("system");
        match line_of(v) {
            ClaudeLine::Task(t) => subagent_end(&t),
            other => panic!("not a task line: {other:?}"),
        }
    }

    fn tool_call(id: &str, name: &str, parent: Option<&str>) -> ClaudeLine {
        line_of(json!({
            "type": "assistant",
            "parent_tool_use_id": parent,
            "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": {}}]},
        }))
    }

    /// Wait.test.ts: its own thread's other tool calls are activity; a subagent's end is a terminal status.
    #[test]
    fn its_own_threads_other_tool_calls_are_activity_a_subagents_end_is_a_terminal_status() {
        assert!(is_activity(&tool_call("x", "Bash", None)));
        assert!(!is_activity(&tool_call("x", "mcp__huntaway__wait", None)));
        // A subagent working doesn't: its agent may be waiting for it.
        assert!(!is_activity(&tool_call("x", "Bash", Some("toolu_1"))));
        assert!(!is_activity(&line_of(json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "message": {"content": [{"type": "text", "text": "hi"}]},
        }))));
        assert!(
            is_wait_tool("mcp__huntaway__wait")
                && !is_wait_tool("mcp__huntaway__wait_for")
                && !is_wait_tool("mcp__other__wait")
        );
        assert!(
            is_wait_tool("mcp__issue_agent__wait"),
            "runs from before the rename"
        );
        assert_eq!(
            end_of(json!({"subtype": "task_notification", "status": "completed"})),
            Some("completed")
        );
        assert_eq!(
            end_of(json!({"subtype": "task_notification", "status": "error"})),
            Some("failed")
        );
        assert_eq!(
            end_of(json!({"subtype": "task_updated", "patch": {"status": "killed"}})),
            Some("stopped")
        );
        assert_eq!(
            end_of(json!({"subtype": "task_updated", "patch": {"status": "running"}})),
            None
        );
    }
}
