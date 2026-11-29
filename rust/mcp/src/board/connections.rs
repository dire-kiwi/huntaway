//! `request_connection` (mcp/tools/connections.ts; HE-28): the assistant, or a thread under it, asks the user to
//! connect what it needs. Its checks are here (only the assistant's threads, a reason); the connections themselves
//! (Google's OAuth, `assistant/Connections.ts`) aren't on the Rust host yet, so past them it answers so.

use std::sync::Arc;

use super::common::str_arg;
use super::links::not_yet;
use super::tracking::owner;
use super::{Board, tool};
use crate::servers::RegisteredTool;
use crate::tool::ToolError;

pub const NOT_THE_ASSISTANT: &str = "request_connection is the profile's assistant's: only it and its routines' threads can use it.";

pub fn tools(board: &Arc<Board>) -> Vec<RegisteredTool> {
    vec![tool(
        board,
        "request_connection",
        false,
        |b, args, caller| async move {
            let (_, t) = b.own_thread(&caller, "request_connection")?;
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
            if huntaway_prompts::js::trim(str_arg(&args, "reason").unwrap_or("")).is_empty() {
                return Err(ToolError::other("request_connection needs a reason"));
            }
            Err(not_yet("request_connection"))
        },
    )]
}
