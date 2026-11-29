//! What a board call needs of the services built over the dispatcher (mcp/McpHooks.ts; docs/plan/07-agents.md,
//! Dispatch): the run's wait (`Wait`: `call_made`, and its part of `cancelled`, R4.4), the user's answer to an approval
//! rule that asks (`Permissions`: `ask_rule`, and its part of `cancelled`, R4.2), and the user's approval rules for the
//! board's own tools (`ApprovalRules.decideBoardTool`, R4.5). `ToolCalls` calls these at its gates and when the agent
//! gives up on a call. [`NoHooks`] and [`UnportedRules`] are what the Rust host has until those areas come.

use futures_util::future::BoxFuture;
use huntaway_shared::approval_rules::Rule;
use huntaway_store::rows::json::{TaskKind, TaskType};
use huntaway_store::rows::task::TaskRow;
use serde_json::Value;

use crate::Run;
use crate::tool::{Caller, ToolError};

pub trait McpHooks: Send + Sync {
    /// Any board call but `wait` means the run is working again: it ends the run's current wait.
    fn call_made<'a>(&'a self, caller: &'a Caller) -> BoxFuture<'a, ()>;
    /// An approval rule asks about the call (`name` is the tool as the rule matched it, `mcp__huntaway__<tool>`), or
    /// (`rule` None) a tool asks for itself: the input as allowed, or what the agent is told when it is denied.
    fn ask_rule<'a>(
        &'a self,
        caller: &'a Caller,
        name: &'a str,
        input: &'a Value,
        rule: Option<&'a Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>>;
    /// The agent gave up on call `call` of `run`: the prompt it raised expires and its wait ends.
    fn cancelled<'a>(&'a self, run: &'a Run, call: &'a str) -> BoxFuture<'a, ()>;
}

/// An ask rule's call refused (closed rather than open), with the reason, while the board can't ask the user
/// (`refuseAsk`).
pub fn refuse_ask(name: &str, rule: Option<&Rule>) -> ToolError {
    ToolError::other(match rule {
        None => format!(
            "{name} asks the user first, and this board can't ask the user yet, so it wasn't run."
        ),
        Some(r) => format!(
            "The user's approval rules ask about {name} (ask: {}), and this board can't ask the user yet, so it wasn't run.",
            r.tool
        ),
    })
}

/// No wait to end and no one to ask (`McpHooks.layerNone`): a call an ask rule matches is refused.
pub struct NoHooks;

impl McpHooks for NoHooks {
    fn call_made<'a>(&'a self, _caller: &'a Caller) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn ask_rule<'a>(
        &'a self,
        _caller: &'a Caller,
        name: &'a str,
        _input: &'a Value,
        rule: Option<&'a Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move { Err(refuse_ask(name, rule)) })
    }

    fn cancelled<'a>(&'a self, _run: &'a Run, _call: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }
}

/// The rule that decides a board tool for a task, and the name it matched (`decideBoardTool`), and the log of the
/// calls a never rule refused (`ApprovalRules.record`).
pub trait Rules: Send + Sync {
    fn decide_board_tool(
        &self,
        task: &TaskRow,
        tool: &str,
    ) -> Result<Option<(String, Rule)>, ToolError>;
    fn record_blocked(&self, task: &TaskRow, name: &str, input: &Value, rule: &Rule);
}

/// The assistant (`isAssistant`).
fn is_assistant(task: &TaskRow) -> bool {
    task.kind == TaskKind::Task && task.task_type == Some(TaskType::Assistant)
}

/// What the Rust host does until the approval rules are ported (R4.5): a task the rules hold (the profile's assistant
/// and the threads under it) has its board calls refused, closed rather than open; any other has no rules, as on the
/// TypeScript server.
pub struct UnportedRules {
    pub db: std::sync::Arc<huntaway_platform::db::Db>,
}

impl Rules for UnportedRules {
    fn decide_board_tool(
        &self,
        task: &TaskRow,
        tool: &str,
    ) -> Result<Option<(String, Rule)>, ToolError> {
        let held = is_assistant(task)
            || task.parent_id.as_deref().is_some_and(|p| {
                self.db
                    .read(|c| huntaway_store::rows::task::get(c, p))
                    .ok()
                    .flatten()
                    .is_some_and(|parent| is_assistant(&parent))
            });
        if held {
            return Err(ToolError::other(format!(
                "The user's approval rules hold {tool} for this thread, and this host doesn't read them yet, so it wasn't run."
            )));
        }
        Ok(None)
    }

    fn record_blocked(&self, _task: &TaskRow, _name: &str, _input: &Value, _rule: &Rule) {}
}

/// No rules for any task.
pub struct NoRules;

impl Rules for NoRules {
    fn decide_board_tool(
        &self,
        _task: &TaskRow,
        _tool: &str,
    ) -> Result<Option<(String, Rule)>, ToolError> {
        Ok(None)
    }

    fn record_blocked(&self, _task: &TaskRow, _name: &str, _input: &Value, _rule: &Rule) {}
}
