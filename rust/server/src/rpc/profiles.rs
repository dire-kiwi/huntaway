//! `profiles.*` and `configs.list` (apps/server/src/rpc/profiles.ts): the reads so far.

use huntaway_protocol::session::Scope;

use super::{Registry, answer};

pub fn register(r: &mut Registry) {
    r.void("profiles.list", Some(Scope::Read), |call| async move {
        answer(call.server.board.profiles_list())
    });
    r.void("configs.list", Some(Scope::Read), |call| async move {
        answer(call.server.board.configs_list())
    });
}
