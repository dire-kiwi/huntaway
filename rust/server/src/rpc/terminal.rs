//! `terminal.*` (apps/server/src/rpc/terminal.ts), on `huntaway_machine::terminal::Terminals` (the server's
//! `terminals`): a task's terminal's status, a ticket for its socket (`GET /api/terminal/<ticket>`, `http.rs`), ending
//! it, and a board's keepalive of a tool's session. All need the `terminal` scope.

use huntaway_machine::terminal::TerminalError;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::terminal::{
    Keepalive, KeepalivePayload, Kill, KillPayload, Open, OpenPayload, Status, StatusPayload,
    TerminalTicket,
};
use serde::Serialize;

use super::{Registry, Reply, die, fail, success};

/// The payload's `tool`: absent and null alike are the task's shell.
fn tool(t: &Option<Option<String>>) -> Option<&str> {
    t.as_ref().and_then(|t| t.as_deref())
}

fn reply<A: Serialize>(r: Result<A, TerminalError>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(TerminalError::TaskNotFound(id)) => fail(RpcError::NotFound {
            what: "task".into(),
            id,
        }),
        Err(TerminalError::ToolNotFound(id)) => fail(RpcError::NotFound {
            what: "terminal tool".into(),
            id,
        }),
        Err(TerminalError::Unavailable(reason)) => fail(RpcError::Unavailable {
            what: "terminal".into(),
            reason,
        }),
        Err(TerminalError::TicketInvalid) => die("TicketInvalid"),
        Err(TerminalError::Defect(d)) => die(d),
    }
}

pub fn register(r: &mut Registry) {
    r.unary(
        Status::TAG,
        Status::SCOPE,
        |call, p: StatusPayload| async move {
            reply(
                call.server
                    .terminals
                    .status(&p.task_id, tool(&p.tool))
                    .await,
            )
        },
    );
    r.unary(Open::TAG, Open::SCOPE, |call, p: OpenPayload| async move {
        reply(
            call.server
                .terminals
                .open(&p.task_id, tool(&p.tool))
                .await
                .map(|ticket| TerminalTicket { ticket }),
        )
    });
    r.unary(Kill::TAG, Kill::SCOPE, |call, p: KillPayload| async move {
        reply(call.server.terminals.kill(&p.task_id, tool(&p.tool)).await)
    });
    r.unary(
        Keepalive::TAG,
        Keepalive::SCOPE,
        |call, p: KeepalivePayload| async move {
            reply(call.server.terminals.keepalive(&p.task_id, &p.tool))
        },
    );
}
