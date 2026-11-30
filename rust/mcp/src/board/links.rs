//! What the board's tools need of the areas that aren't in this crate's reach, or aren't ported on its base yet
//! (docs/plan/rust/04-milestones.md, R4.3 and R4.4): the runs (`Runs.send`, `isRunning`, `TaskDeletion`; R3.4,
//! R3.5), the prompts (`Permissions.approve`, `asked`, `ask`; `Questions.ask`; R4.2), reviews (`Reviews.submit`,
//! R5.4), pull requests (`PrWatch`, `Gh`; R5.3), workflows (R7.4) and the run's background work (`BackgroundWork`,
//! R3.4). The composition root implements [`Links`] over those services; [`NoLinks`] is what the Rust host does until
//! each comes, as the TypeScript's `layerNone`s do, or as a server started with `--no-agents` answers.

use futures_util::future::BoxFuture;
use huntaway_board::{Areas, Fail};
use huntaway_platform::changes::Actor;
use huntaway_protocol::contracts::{Task, TaskKind, TaskType};
use serde_json::Value;

use crate::Run;
use crate::tool::{Caller, ToolError};

/// Why `Runs.send` didn't send (`SendRefused`), or another failure.
#[derive(Debug, Clone, PartialEq)]
pub enum SendFail {
    /// `reason` is the contract's (`no_agents`, `archived`…), `detail` what the agent is told.
    Refused {
        reason: String,
        detail: String,
    },
    Failed(ToolError),
}

/// What asking the user about a wait's command came to (`CommandAnswer`).
#[derive(Debug, Clone, PartialEq)]
pub enum CommandAnswer {
    Allowed,
    Denied(Option<String>),
}

/// The approval kind of the board's own approvals (`PromptKind`'s `project` and `delete_task`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalKind {
    Project,
    DeleteTask,
}

pub trait Links: Send + Sync {
    /// `Runs.send(task, { text, source: "agent", hops })`: the task as the message left it.
    fn send<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        text: &'a str,
        hops: i64,
    ) -> BoxFuture<'a, Result<Task, SendFail>>;

    /// `Runs.isRunning`: whether a run of the task is live here.
    fn is_running(&self, task: &str) -> bool;

    /// `TaskDeletion.delete`: its agent stopped and queue dropped, its worktree removed, then the task.
    fn delete_task<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        delete_branch: bool,
        by: &'a Actor,
    ) -> BoxFuture<'a, Result<(), Fail>>;

    /// `Permissions.approve`: one of the board's own approvals asked in the run's thread, whatever its mode; the input
    /// the user approved, or why not (`Err` inside), or the board failing.
    fn approve<'a>(
        &'a self,
        run: &'a Run,
        call_id: &'a str,
        kind: ApprovalKind,
        tool: &'a str,
        input: &'a Value,
    ) -> BoxFuture<'a, Result<Result<Value, String>, ToolError>>;

    /// `Permissions.asked`: what board approval call `call` asked, if it asked (a retried call carries on with it).
    fn asked(&self, call_id: &str) -> Result<Option<Value>, ToolError>;

    /// `Questions.card`: `request_user_input`'s arguments as a question card (`Err`: why it can't be one). The card's
    /// `question` is what the run ends in Needs attention with; `options` its options.
    fn question_card(&self, args: &Value) -> Result<Value, String>;

    /// `Questions.ask`: the card in the task's thread for MCP call `call_id`, once per call.
    fn ask_question<'a>(
        &'a self,
        task: &'a str,
        call_id: &'a str,
        card: &'a Value,
    ) -> BoxFuture<'a, Result<(), ToolError>>;

    /// `ApprovalRules.decide(task, "Bash", mode)`: whether the user's approval rules ask about or refuse Bash in the
    /// caller's thread now (R4.5): a wait's command is a command.
    fn bash_ruled(&self, caller: &Caller) -> bool;

    /// `CommandApproval.ask`: a wait's command asked about as a `Bash` permission prompt of the call.
    fn ask_command<'a>(
        &'a self,
        caller: &'a Caller,
        input: &'a Value,
    ) -> BoxFuture<'a, CommandAnswer>;

    /// `Reviews.submit` (or a workflow step's `WorkflowEngine.submit`): a reviewer's verdict on its part of the review.
    fn submit_review<'a>(
        &'a self,
        task: &'a Task,
        run: &'a Run,
        args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>>;

    /// `PrWatch.request`, then its first read for wait call `call_id` (`PrWatch.poll`, `storedPr`): a `wait`'s pull
    /// request as its stored `pull_request`, or why the wait doesn't start.
    fn pull_request<'a>(
        &'a self,
        task: &'a Task,
        call_id: &'a str,
        given: &'a Value,
        events: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Value, ToolError>>;

    /// `PrWatch.watch`: reads the stored wait's pull request until there's news, which it records on the stored wait
    /// (`read_now`: at once, for a wait carried on after a restart). Never ends otherwise.
    fn watch_pull_request<'a>(
        &'a self,
        _task: &'a Task,
        _wait: &'a huntaway_protocol::contracts::AgentWait,
        _read_now: bool,
    ) -> BoxFuture<'a, ()> {
        Box::pin(std::future::pending())
    }

    /// `PrWatch.delivered`: the agent was told the news of wait call `call`.
    fn pr_delivered(&self, _task: &str, _call: &str, _repo: &str, _number: i64) {}

    /// `PrWatch.last`: how the pull request was when last read, for a wait that ended otherwise (null: never read).
    fn pr_last(&self, _task: &str, _repo: &str, _number: i64) -> Value {
        Value::Null
    }

    /// `WorkflowEngine.latestRuns` as `get_task` shows them.
    fn workflow_runs(&self, task: &str) -> Vec<Value>;

    /// `BackgroundWork.sync`: the task's background work shown again from the run's files.
    fn background_sync(&self, run: &str);

    /// `RunInput.queuedForTurnEnd`: how many of the queued messages wait for the run's turn to end.
    fn queued_for_turn_end(&self, run: &Run, queued: &[String]) -> usize;

    /// `TaskTmp.ensure`: the task's temporary folder, a wait's command's `$TMPDIR`.
    fn task_tmp(&self, task: &Task) -> Option<String>;

    /// `Gh.shellEnv` for the task's GitHub account: what a wait's command's `gh` acts as.
    fn gh_env<'a>(
        &'a self,
        task: &'a Task,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, ToolError>>;
}

/// What `request_user_input`, `submit_review` and the like answer until their areas are ported.
pub fn not_yet(tool: &str) -> ToolError {
    ToolError::other(crate::builtin::unavailable_message(tool))
}

/// The lasting threads whose first prompt is the user's message (`CONVERSATIONS`).
fn conversation(t: &Task) -> bool {
    t.kind == TaskKind::Task
        && matches!(
            t.task_type,
            Some(
                TaskType::Assistant
                    | TaskType::Pens
                    | TaskType::Pen
                    | TaskType::Stack
                    | TaskType::Learning
            )
        )
}

/// No runs, no one to ask, no reviews, pull requests or workflows: the Rust host until those areas come.
pub struct NoLinks;

impl Links for NoLinks {
    /// `Runs.send` on a host that runs no agents (`decideSend` with `agents` false and no run going): an archived
    /// project refuses it, a conversation with nothing to say does nothing, anything else is `no_agents`.
    fn send<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        text: &'a str,
        _hops: i64,
    ) -> BoxFuture<'a, Result<Task, SendFail>> {
        Box::pin(async move {
            let t = areas
                .tasks_get_by_id(task)
                .map_err(|e| SendFail::Failed(super::common::told(e)))?;
            let project = match &t.project_id {
                Some(p) => areas.projects_get(p).ok(),
                None => None,
            };
            if let Some(p) = project.filter(|p| p.archived_at.is_some()) {
                return Err(SendFail::Refused {
                    reason: "archived".into(),
                    detail: format!(
                        "the project \"{}\" is archived; unarchive it in the board's settings to run its agents",
                        p.name
                    ),
                });
            }
            if conversation(&t)
                && t.session_id.is_none()
                && text.trim().is_empty()
                && t.queued_message.as_deref().unwrap_or("").trim().is_empty()
            {
                return Ok(t);
            }
            Err(SendFail::Refused {
                reason: "no_agents".into(),
                detail: "This host doesn't run agents (it was started with --no-agents)".into(),
            })
        })
    }

    fn is_running(&self, _task: &str) -> bool {
        false
    }

    /// No run to stop and no queue but the rows: the task as `Tasks.delete` deletes it. One with a worktree is
    /// refused rather than left with its folder: removing it is the server's `TaskDeletion`'s.
    fn delete_task<'a>(
        &'a self,
        areas: &'a Areas,
        task: &'a str,
        delete_branch: bool,
        by: &'a Actor,
    ) -> BoxFuture<'a, Result<(), Fail>> {
        Box::pin(async move {
            let t = areas.tasks_get_by_id(task)?;
            if t.worktree_path.is_some() {
                return Err(Fail::Error(
                    huntaway_protocol::errors::RpcError::Unavailable {
                        what: "tasks.delete on the Rust host".into(),
                        reason: "removing a task's worktree is the server's TaskDeletion's".into(),
                    },
                ));
            }
            areas.tasks_delete(task, delete_branch, by).await
        })
    }

    fn approve<'a>(
        &'a self,
        _run: &'a Run,
        _call_id: &'a str,
        _kind: ApprovalKind,
        tool: &'a str,
        _input: &'a Value,
    ) -> BoxFuture<'a, Result<Result<Value, String>, ToolError>> {
        Box::pin(async move { Err(crate::hooks::refuse_ask(tool, None)) })
    }

    fn asked(&self, _call_id: &str) -> Result<Option<Value>, ToolError> {
        Ok(None)
    }

    fn question_card(&self, _args: &Value) -> Result<Value, String> {
        Err(crate::builtin::unavailable_message("request_user_input"))
    }

    fn ask_question<'a>(
        &'a self,
        _task: &'a str,
        _call_id: &'a str,
        _card: &'a Value,
    ) -> BoxFuture<'a, Result<(), ToolError>> {
        Box::pin(async { Err(not_yet("request_user_input")) })
    }

    fn bash_ruled(&self, _caller: &Caller) -> bool {
        false
    }

    fn ask_command<'a>(
        &'a self,
        _caller: &'a Caller,
        _input: &'a Value,
    ) -> BoxFuture<'a, CommandAnswer> {
        Box::pin(async { CommandAnswer::Denied(Some("this board can't ask the user yet".into())) })
    }

    fn submit_review<'a>(
        &'a self,
        _task: &'a Task,
        _run: &'a Run,
        _args: &'a Value,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async { Err(not_yet("submit_review")) })
    }

    fn pull_request<'a>(
        &'a self,
        _task: &'a Task,
        _call_id: &'a str,
        _given: &'a Value,
        _events: Option<&'a Value>,
    ) -> BoxFuture<'a, Result<Value, ToolError>> {
        Box::pin(async {
            Err(ToolError::other(
                "wait's pull_request isn't available on the Rust host yet",
            ))
        })
    }

    fn workflow_runs(&self, _task: &str) -> Vec<Value> {
        vec![]
    }

    fn background_sync(&self, _run: &str) {}

    fn queued_for_turn_end(&self, _run: &Run, _queued: &[String]) -> usize {
        0
    }

    fn task_tmp(&self, _task: &Task) -> Option<String> {
        None
    }

    fn gh_env<'a>(
        &'a self,
        _task: &'a Task,
    ) -> BoxFuture<'a, Result<Vec<(String, String)>, ToolError>> {
        Box::pin(async { Ok(vec![]) })
    }
}
