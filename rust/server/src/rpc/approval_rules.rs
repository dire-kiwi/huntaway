//! `approvalRules.*` (apps/server/src/rpc/approvalRules.ts), on `huntaway_runs::permissions::rules::ApprovalRules`: a
//! profile's approval rules, saving them, and its action log.

use huntaway_protocol::rpc::approval_rules::{Get, Log, Set};

use super::pens::board_fail;
use super::{Registry, answer};

pub fn register(r: &mut Registry) {
    r.method::<Get, _, _>(|call, p| async move {
        answer(
            call.server
                .approval_rules
                .get(&p.profile_id)
                .map_err(board_fail),
        )
    });
    r.method::<Set, _, _>(|call, p| async move {
        answer(
            call.server
                .approval_rules
                .set(&p.profile_id, &p.update)
                .map_err(board_fail),
        )
    });
    r.method::<Log, _, _>(|call, p| async move {
        answer(
            call.server
                .approval_rules
                .log(&p.profile_id, p.limit)
                .map_err(board_fail),
        )
    });
}
