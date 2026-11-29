//! `pens.*` (apps/server/src/rpc/pens.ts), on `huntaway-board`'s pens (`huntaway_board::pens`).

use huntaway_platform::changes::Actor;
use huntaway_protocol::rpc::Method;
use huntaway_protocol::rpc::pens::{
    Create, CreatePayload, Delete, DeletePayload, List, ListPayload, PenThread, PenThreadPayload,
    Thread, ThreadPayload, Update, UpdatePayload,
};

use super::{Registry, Reply, answer, die, success};
use crate::board::Fail;

/// A board change's failure as the RPC answers it.
pub(crate) fn board_fail(f: huntaway_board::Fail) -> Fail {
    match f {
        huntaway_board::Fail::Error(e) => Fail::Error(e),
        huntaway_board::Fail::Defect(d) => Fail::Defect(d),
    }
}

fn board<A: serde::Serialize>(r: Result<A, huntaway_board::Fail>) -> Reply {
    answer(r.map_err(board_fail))
}

pub fn register(r: &mut Registry) {
    r.unary(List::TAG, List::SCOPE, |call, p: ListPayload| async move {
        board(call.server.areas.pens_list(&p.profile_id))
    });
    r.unary(
        Create::TAG,
        Create::SCOPE,
        |call, p: CreatePayload| async move { board(call.server.areas.pens_create(&p.pen)) },
    );
    r.unary(
        Update::TAG,
        Update::SCOPE,
        |call, p: UpdatePayload| async move {
            board(call.server.areas.pens_update(&p.id, &p.patch).await)
        },
    );
    // Only a pen's own thread is refused (`Conflict`), and a session is never one.
    r.unary(
        Delete::TAG,
        Delete::SCOPE,
        |call, p: DeletePayload| async move {
            match call.server.areas.pens_delete(&p.id, &Actor::User).await {
                // Effect encodes a `void` success as null.
                Ok(_) => success(()),
                Err(huntaway_board::Fail::Error(e)) if e.tag() == "Conflict" => {
                    die(format!("{e:?}"))
                }
                Err(e) => answer::<()>(Err(board_fail(e))),
            }
        },
    );
    r.unary(
        Thread::TAG,
        Thread::SCOPE,
        |call, p: ThreadPayload| async move { board(call.server.areas.pens_thread(&p.profile_id)) },
    );
    r.unary(
        PenThread::TAG,
        PenThread::SCOPE,
        |call, p: PenThreadPayload| async move { board(call.server.areas.pen_thread(&p.id)) },
    );
}
