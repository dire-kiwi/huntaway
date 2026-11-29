//! `permissions.*` (apps/server/src/rpc/permissions.ts), on `huntaway_runs::permissions::Permissions`: the prompts
//! waiting for an answer, answering one, and the board's own approvals.

use huntaway_protocol::contracts::PermissionAnswered;
use huntaway_protocol::rpc::permissions::{Answer, Approvals, Pending};
use huntaway_protocol::session::SessionKind;

use super::pens::board_fail;
use super::{Registry, answer};

pub fn register(r: &mut Registry) {
    r.method::<Pending, _, _>(|call, p| async move {
        answer(
            call.server
                .permissions
                .pending(p.task_id.as_deref(), p.profile_id.as_deref())
                .map_err(board_fail),
        )
    });
    r.method::<Answer, _, _>(|call, p| async move {
        // Who answered: a paired device's answer is a push's, as the old `via: "push"` said.
        let by = match call.session.as_ref().map(|s| s.kind) {
            Some(SessionKind::Device) => "push",
            _ => "user",
        };
        let answered = call.server.permissions.answer(&p.id, &p.answer, by).await;
        answer(
            answered
                .map(|status| {
                    serde_json::from_value::<PermissionAnswered>(
                        serde_json::json!({ "status": status }),
                    )
                    .expect("a status")
                })
                .map_err(|e| board_fail(e.rpc())),
        )
    });
    r.method::<Approvals, _, _>(|call, ()| async move {
        answer(call.server.permissions.approvals().map_err(board_fail))
    });
}
