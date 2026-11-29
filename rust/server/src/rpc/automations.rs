//! `automations.*` (apps/server/src/rpc/automations.ts), on `huntaway-flow`'s automations (`Server::automations`).

use huntaway_flow::automations::Owner;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::automations as a;

use super::pens::board_fail;
use super::{Registry, answer, success};

/// The owner a request names: a project (its automations) or a profile (its routines).
fn owner_of(
    project: Option<String>,
    profile: Option<String>,
) -> Result<Owner, huntaway_board::Fail> {
    match (project, profile) {
        (Some(p), _) => Ok(Owner::Project(p)),
        (None, Some(p)) => Ok(Owner::Profile(p)),
        (None, None) => Err(huntaway_board::Fail::Error(RpcError::invalid(
            "project_id",
            "give project_id (a project's automations) or profile_id (a profile's routines)",
        ))),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<a::List, _, _>(|call, p| async move {
        let auto = call.server.automations();
        answer(
            owner_of(p.project_id, p.profile_id)
                .and_then(|o| auto.list(&o))
                .map_err(board_fail),
        )
    });
    r.method::<a::Get, _, _>(|call, p| async move {
        answer(call.server.automations().get(&p.id).map_err(board_fail))
    });
    r.method::<a::Create, _, _>(|call, p| async move {
        let auto = call.server.automations();
        answer(
            owner_of(p.project_id, p.profile_id)
                .and_then(|o| auto.create(&o, &p.automation))
                .and_then(|s| auto.wire(&s))
                .map_err(board_fail),
        )
    });
    r.method::<a::Update, _, _>(|call, p| async move {
        let auto = call.server.automations();
        answer(
            auto.update(&p.id, &p.patch)
                .and_then(|s| auto.wire(&s))
                .map_err(board_fail),
        )
    });
    r.method::<a::Delete, _, _>(|call, p| async move {
        match call.server.automations().delete(&p.id) {
            // Effect encodes a `void` success as null.
            Ok(_) => success(()),
            Err(e) => answer::<()>(Err(board_fail(e))),
        }
    });
    r.method::<a::Run, _, _>(|call, p| async move {
        let auto = call.server.automations().clone();
        answer(
            auto.run_now(&p.id, p.payload, p.event.flatten())
                .await
                .map_err(board_fail),
        )
    });
    r.method::<a::Runs, _, _>(|call, p| async move {
        answer(call.server.automations().runs(&p.id).map_err(board_fail))
    });
}
