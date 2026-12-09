//! What a board call needs of the services built over the dispatcher (mcp/McpHooks.ts; docs/plan/07-agents.md,
//! Dispatch): the run's wait (`Wait`: `call_made`, and its part of `cancelled`, R4.4), the user's answer to an approval
//! rule that asks (`Permissions`: `ask_rule`, and its part of `cancelled`, R4.2), and the user's approval rules for the
//! board's own tools (`ApprovalRules.decideBoardTool`, R4.5). `ToolCalls` calls these at its gates and when the agent
//! gives up on a call. [`PermissionHooks`] and [`ApprovalRulesOf`] are the server's (R4.2, R4.5); [`NoHooks`] and
//! [`NoRules`] are for tests that want neither.

use futures_util::future::BoxFuture;
use huntaway_shared::approval_rules::Rule;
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
    /// The agent gave up on call `call` of `run`: the prompt it raised expires (it raises none from now on) and its
    /// wait ends.
    fn cancelled<'a>(&'a self, run: &'a Run, call: &'a str) -> BoxFuture<'a, ()>;
    /// A call given up on is over.
    fn cancelled_call_ended(&self, _call: &str) {}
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

/// `McpHooks.layerPermissions`: an ask rule asks the user (Don't ask denies it), through `Permissions.askRule`, and a
/// call the agent gave up on has its prompt expire. `call_made` ends nothing yet: `Wait` (R4.4) joins its own.
pub struct PermissionHooks {
    pub permissions: std::sync::Arc<huntaway_runs::permissions::Permissions>,
}

impl McpHooks for PermissionHooks {
    fn call_made<'a>(&'a self, _caller: &'a Caller) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    fn ask_rule<'a>(
        &'a self,
        caller: &'a Caller,
        name: &'a str,
        input: &'a Value,
        rule: Option<&'a Rule>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async move {
            let Some(run) = caller.run.clone() else {
                return Err(refuse_ask(name, rule));
            };
            let asker = huntaway_runs::permissions::Asker::new(run, caller.call_id.clone());
            match self.permissions.ask_rule(&asker, name, input, rule).await {
                Ok(huntaway_runs::permissions::Decision::Allow { updated_input, .. }) => {
                    Ok(updated_input)
                }
                Ok(huntaway_runs::permissions::Decision::Deny { message }) => {
                    Err(ToolError::other(message))
                }
                Err(e) => Err(ToolError::defect(format!("{e:?}"))),
            }
        })
    }

    fn cancelled<'a>(&'a self, _run: &'a Run, call: &'a str) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            if let Err(e) = self.permissions.give_up(call) {
                tracing::error!(
                    module = "mcp",
                    "expiring call {call}'s prompt failed: {e:?}"
                );
            }
        })
    }

    fn cancelled_call_ended(&self, call: &str) {
        self.permissions.call_ended(call);
    }
}

/// The user's approval rules for the board's own tools (`ApprovalRules.decideBoardTool`, `record`).
pub struct ApprovalRulesOf {
    pub rules: std::sync::Arc<huntaway_runs::permissions::rules::ApprovalRules>,
}

impl Rules for ApprovalRulesOf {
    fn decide_board_tool(
        &self,
        task: &TaskRow,
        tool: &str,
    ) -> Result<Option<(String, Rule)>, ToolError> {
        self.rules
            .decide_board_tool(task.into(), tool)
            .map_err(|e| ToolError::defect(format!("{e:?}")))
    }

    fn record_blocked(&self, task: &TaskRow, name: &str, input: &Value, rule: &Rule) {
        use huntaway_runs::permissions::rules::{Entry, Recorded};
        let entry = Entry {
            task: task.into(),
            tool: name,
            input,
            rule: &rule.tool,
            decision: rule.decision,
            result: Recorded::Decided {
                outcome: "blocked",
                by: "rule",
            },
        };
        if let Err(e) = self.rules.record(&entry) {
            tracing::error!(module = "mcp", "logging a blocked call failed: {e:?}");
        }
    }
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
