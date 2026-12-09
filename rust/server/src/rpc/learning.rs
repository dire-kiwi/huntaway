//! `learning.*` (apps/server/src/rpc/learning.ts; HE-127, docs/plan/16-learning.md): learning subjects, on
//! `huntaway-assistant`'s learning area. The area refuses while the experiment is off.

use huntaway_assistant::learning::service::Of;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::learning as l;

use super::pens::board_fail;
use super::{Registry, Reply, answer, fail, success};

fn board<A: serde::Serialize>(r: Result<A, huntaway_board::Fail>) -> Reply {
    answer(r.map_err(board_fail))
}

pub fn register(r: &mut Registry) {
    r.method::<l::Subjects, _, _>(|call, p| async move {
        match (&p.project_id, &p.profile_id) {
            (Some(project), None) => board(call.server.learning.subjects(Of::Project(project))),
            (None, Some(profile)) => board(call.server.learning.subjects(Of::Profile(profile))),
            _ => fail(RpcError::invalid(
                "project_id",
                "give a project or a profile, not both",
            )),
        }
    });
    r.method::<l::Subject, _, _>(
        |call, p| async move { board(call.server.learning.subject(&p.id)) },
    );
    r.method::<l::Create, _, _>(|call, p| async move {
        board(call.server.learning.create(&p.subject).await)
    });
    r.method::<l::Update, _, _>(|call, p| async move {
        board(call.server.learning.update(&p.id, &p.patch).await)
    });
    r.method::<l::Remove, _, _>(|call, p| async move {
        match call
            .server
            .learning
            .remove(&p.id, &super::tasks::actor(&call))
            .await
        {
            // Effect encodes a `void` success as null.
            Ok(()) => success(()),
            Err(e) => answer::<()>(Err(board_fail(e))),
        }
    });
}
