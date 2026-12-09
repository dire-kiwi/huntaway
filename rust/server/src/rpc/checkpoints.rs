//! `checkpoints.*` (apps/server/src/rpc/checkpoints.ts): a task's turns with checkpoints, a turn's (or several turns')
//! changes, rewinding to before a turn and keeping the conversation instead. The service is
//! [`crate::git_area::GitArea`]'s `checkpoints`.

use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::checkpoints::{
    self, CancelRewindPayload, RewindPayload, TurnDiff2Payload, Turns2Payload,
};

use super::{Registry, Reply, answer, fail, success};
use crate::board::Fail;

fn failed(e: huntaway_git::checkpoints::model::CheckpointError) -> Reply {
    fail(e.to_rpc())
}

pub fn register(r: &mut Registry) {
    r.unary(
        checkpoints::Turns2::TAG,
        checkpoints::Turns2::SCOPE,
        |call, p: Turns2Payload| async move {
            match call.server.git().checkpoints.turns(&p.task_id).await {
                Ok(t) => success(t),
                Err(e) => failed(e),
            }
        },
    );
    r.unary(
        checkpoints::TurnDiff2::TAG,
        checkpoints::TurnDiff2::SCOPE,
        |call, p: TurnDiff2Payload| async move {
            match call
                .server
                .git()
                .checkpoints
                .turn_diff(&p.task_id, p.from, p.to)
                .await
            {
                Ok(d) => success(d),
                Err(e) => failed(e),
            }
        },
    );
    r.unary(
        checkpoints::Rewind::TAG,
        checkpoints::Rewind::SCOPE,
        |call, p: RewindPayload| async move {
            let done = call
                .server
                .git()
                .checkpoints
                .rewind(
                    &p.task_id,
                    p.message_id,
                    p.conversation.unwrap_or(false),
                    p.branch.unwrap_or(false),
                )
                .await;
            match done {
                Ok(rewound) => {
                    let mut result = rewound.result;
                    match call.server.board.tasks_get(&rewound.task.id) {
                        Ok(task) => {
                            result.task = Some(task);
                            success(result)
                        }
                        Err(e) => answer::<()>(Err(e)),
                    }
                }
                Err(e) => failed(e),
            }
        },
    );
    r.unary(
        checkpoints::CancelRewind::TAG,
        checkpoints::CancelRewind::SCOPE,
        |call, p: CancelRewindPayload| async move {
            match call
                .server
                .git()
                .checkpoints
                .cancel_rewind(&p.task_id)
                .await
            {
                Ok(t) => answer(call.server.board.tasks_get(&t.id)),
                Err(e) => answer::<()>(Err(Fail::Error(RpcError::not_found("task", e.id)))),
            }
        },
    );
}
