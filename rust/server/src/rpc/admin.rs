//! `admin.*` (apps/server/src/rpc/admin.ts): the host's status so far.

use huntaway_protocol::session::Scope;

use super::{Registry, success};

pub fn register(r: &mut Registry) {
    r.void("admin.status", Some(Scope::Admin), |call| async move {
        success(call.server.about.status().await)
    });
}
