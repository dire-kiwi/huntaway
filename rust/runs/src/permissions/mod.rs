//! Permission prompts, questions and approval rules (apps/server/src/permissions, agents/ApprovalRules.ts;
//! docs/plan/07-agents.md, Permissions, questions, approvals; HE-141, R4.2 and R4.5).
//!
//! - [`Permissions`] (service.rs): what an agent asks to do, decided by the user's approval rules, the thread's
//!   always-allowed tools and own folder, its mode, or the user. A prompt is a row of `permission_requests`, the one
//!   source of truth: the thread's request is opened from it in the same transaction, and rewritten from it as it
//!   settles. Claude's `can_use_tool` control requests come in through [`Permissions::on_control`] (the runs area's
//!   `AgentRequests` hands them on) and are answered on the run's input through the [`RunLink`] the runs area
//!   registers; the board's tools ask through [`Permissions::ask_rule`] (huntaway-mcp's hooks), and the board's own
//!   approvals (R4.4) through [`Permissions::approve`].
//! - [`questions::Questions`]: the board's `request_user_input` cards, answered from the thread.
//! - [`user_messages::UserMessages`]: a message from the user, which answers questions and skips prompts.
//! - [`rules::ApprovalRules`]: a profile's approval rules and its action log.
//! - [`prompts`]: the plain part: reasons, answers, modes.
//!
//! What this needs of the runs area (send, steer, stop: R3.4), which is built over it, is the [`RunLink`] it
//! registers with [`Permissions::register`]: writing a control response on a run's input, and sending the user's
//! message to a task's agent. Until one is registered, a decision isn't written anywhere (the prompt stays
//! unanswered on the input, and a re-attached run takes it up again) and a late answer's message is refused
//! `Unavailable`.

pub mod codex;
pub mod js;
mod own_folder;
pub mod prompts;
pub mod questions;
pub mod rules;
mod service;
pub mod user_messages;

pub use huntaway_store::rows::permission::{ExpireScope, PromptRow, PromptStatus};
pub use prompts::{DONT_ASK_DENIAL, Decision, EXPIRED, EXPIRED_UNANSWERED, PromptKind, SKIPPED};
pub use service::{AnswerError, Asker, Permissions, ToolUse, prompt_call_id};

use huntaway_agents::acp::spec::AcpSpec;
use huntaway_board::Fail;
use huntaway_protocol::contracts::Task;
use serde_json::Value;

use crate::Run;
use crate::output::BoxFuture;

/// What permissions need of the runs area (`AgentRequests.respond`, `respondCodex`, `Runs.send`, `RunDir.isAcp`,
/// `RunDir.acpSpec`),
/// which the runs area implements and registers ([`Permissions::register`]).
pub trait RunLink: Send + Sync {
    /// Writes Claude's control response to `run`'s input: `response` is `{subtype: "success", request_id, response:
    /// <the decision>}`, which goes on the input as `{type: "control_response", response}`. Whether it was written
    /// (false: the run no longer takes input).
    fn respond<'a>(&'a self, run: &'a Run, response: Value) -> BoxFuture<'a, bool>;

    /// Answers a Codex approval or question on `run`'s input (R6.1): `ask` is the request's `{id, method,
    /// permissions?}` as the thread's request keeps it, `decision` the board's. Whether it was written.
    fn respond_codex<'a>(
        &'a self,
        _run: &'a Run,
        _ask: &'a Value,
        _decision: &'a Decision,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    /// Sends `text` to `task`'s agent as the user's message (`Runs.send(task, {text, source: "user", queue})`): the task
    /// as it is after, or why not (a `SendRefused`, as the RPC answers it).
    fn send<'a>(
        &'a self,
        task: &'a str,
        text: &'a str,
        queue: bool,
    ) -> BoxFuture<'a, Result<Task, Fail>>;

    /// Whether `run` is an ACP agent's (its prompts come as Codex's, but the card names the agent).
    fn is_acp(&self, _run: &Run) -> bool {
        false
    }

    /// An ACP agent's run's `acp.json` as it was launched; None for another's, or one that doesn't read.
    fn acp_spec(&self, _run: &Run) -> Option<AcpSpec> {
        None
    }
}

/// What the Rust host has until the runs area registers its own: nothing is written on a run's input, and a message
/// can't be sent.
pub struct NoRuns;

impl RunLink for NoRuns {
    fn respond<'a>(&'a self, _run: &'a Run, _response: Value) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn send<'a>(
        &'a self,
        _task: &'a str,
        _text: &'a str,
        _queue: bool,
    ) -> BoxFuture<'a, Result<Task, Fail>> {
        Box::pin(async {
            Err(Fail::Error(
                huntaway_protocol::errors::RpcError::Unavailable {
                    what: "agents".to_owned(),
                    reason: "this host can't send a task's agent a message yet".to_owned(),
                },
            ))
        })
    }
}
