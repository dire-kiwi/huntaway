//! `request_connection` (mcp/tools/connections.ts; HE-28): the assistant, or a thread under it, asks the user to
//! connect what it needs and isn't there, with a card in its thread (`huntaway_assistant`'s `Connections`), and ends
//! its turn. A routine's run, which nobody watches, gets no card: it's told to say so in its report.
//!
//! `tools` is the stub the board's server starts with (its checks, then "isn't available"); the composition root puts
//! the real one in its place with `register` once the assistant area is built.

use std::sync::Arc;

use huntaway_assistant::assistant::connections::{
    ASKED, CONNECTION_KINDS, Connections, already_connected, attention_of, tool_result, unattended,
};
use huntaway_store::rows::run::RunColumns;
use serde_json::{Map, Value};

use super::common::str_arg;
use super::links::not_yet;
use super::tracking::owner;
use super::{Board, tool};
use crate::servers::{McpServers, RegisteredTool};
use crate::tool::{BOARD_SERVER, Caller, ToolError};

pub const NOT_THE_ASSISTANT: &str = "request_connection is the profile's assistant's: only it and its routines' threads can use it.";

/// The caller's thread, if it's the assistant's or one of its routine threads', and the reason it gave.
fn checked(
    b: &Board,
    args: &Map<String, Value>,
    caller: &Caller,
) -> Result<
    (
        huntaway_runs::Run,
        huntaway_protocol::contracts::Task,
        String,
    ),
    ToolError,
> {
    let (run, t) = b.own_thread(caller, "request_connection")?;
    let parent = match &t.parent_id {
        Some(p) => {
            b.db.read(|c| huntaway_board::tasks::repo::get(c, p))
                .map_err(super::common::told)?
        }
        None => None,
    };
    if owner(&t, parent.as_ref()).is_none() {
        return Err(ToolError::other(NOT_THE_ASSISTANT));
    }
    let reason = huntaway_prompts::js::trim(str_arg(args, "reason").unwrap_or("")).to_owned();
    if reason.is_empty() {
        return Err(ToolError::other("request_connection needs a reason"));
    }
    Ok((run, t, reason))
}

pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![tool(
        board,
        "request_connection",
        false,
        |b, args, caller| async move {
            checked(&b, &args, &caller)?;
            Err(not_yet("request_connection"))
        },
    )]
}

/// The tool with the assistant's connections behind it.
pub fn register(servers: &McpServers, board: &Arc<Board>, connections: Arc<Connections>) {
    let t = tool(
        board,
        "request_connection",
        false,
        move |b, args, caller| {
            let connections = connections.clone();
            async move {
                let (run, t, reason) = checked(&b, &args, &caller)?;
                let kind = str_arg(&args, "connection").unwrap_or("");
                let Some(kind) = CONNECTION_KINDS.into_iter().find(|k| *k == kind) else {
                    return Err(ToolError::other(format!(
                        "connection must be one of: {}",
                        CONNECTION_KINDS.join(", ")
                    )));
                };
                let now = connections.state(kind, &t.profile_id).await;
                if now.connected {
                    return Ok(tool_result(
                        true,
                        true,
                        Some(now.account.as_deref()),
                        None,
                        &already_connected(kind, now.account.as_deref()),
                    ));
                }
                // A routine's turn (its message is marked so): nobody is there to answer a card.
                let routine = match run.write_no {
                    Some(n) => b
                        .readers
                        .user_message(&t.id, n)
                        .ok()
                        .flatten()
                        .is_some_and(|m| m.routine == Some(true)),
                    None => false,
                };
                if routine {
                    return Ok(tool_result(
                        false,
                        false,
                        None,
                        Some(now.problem.as_deref()),
                        &unattended(kind, now.problem.as_deref()),
                    ));
                }
                // Read when the run ends: it ends in Needs attention, waiting on the card.
                b.runs
                    .update(
                        &run.id,
                        &RunColumns {
                            attention: Some(Some(attention_of(kind))),
                            ..RunColumns::default()
                        },
                    )
                    .map_err(|e| ToolError::other(e.to_string()))?;
                connections
                    .ask(
                        &t.id,
                        &caller.call_id,
                        kind,
                        &reason,
                        now.problem.as_deref(),
                    )
                    .map_err(|_| ToolError::other("unknown task"))?;
                Ok(tool_result(
                    false,
                    true,
                    None,
                    Some(now.problem.as_deref()),
                    ASKED,
                ))
            }
        },
    );
    servers.add(BOARD_SERVER, vec![t]);
}
