//! `images.*` (apps/server/src/rpc/images.ts; HE-148, docs/plan/07-agents.md, Generated images): the projects' galleries,
//! on `huntaway-mcp`'s images area.

use huntaway_protocol::rpc::images as i;

use super::pens::board_fail;
use super::{Registry, Reply, answer, success};

fn board<A: serde::Serialize>(r: Result<A, huntaway_board::Fail>) -> Reply {
    answer(r.map_err(board_fail))
}

pub fn register(r: &mut Registry) {
    r.method::<i::List, _, _>(
        |call, p| async move { board(call.server.images.list(&p.project_id)) },
    );
    r.method::<i::OfTask, _, _>(
        |call, p| async move { board(call.server.images.of_task(&p.task_id)) },
    );
    r.method::<i::Attach, _, _>(|call, p| async move {
        board(call.server.images.attach(&p.id, p.attached))
    });
    r.method::<i::Remove, _, _>(|call, p| async move {
        match call.server.images.remove(&p.id) {
            // Effect encodes a `void` success as null.
            Ok(()) => success(()),
            Err(e) => answer::<()>(Err(board_fail(e))),
        }
    });
}
