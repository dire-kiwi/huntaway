//! `host.*` (apps/server/src/rpc/host.ts): what the host says of itself and its settings.

use huntaway_protocol::session::Scope;

use super::{Registry, answer};

/// `host.usage`'s payload.
#[derive(serde::Deserialize)]
struct HostUsage {
    #[serde(rename = "refresh")]
    _refresh: Option<bool>,
}

pub fn register(r: &mut Registry) {
    r.void("host.info", Some(Scope::Read), |call| async move {
        let server = &call.server;
        answer(
            server
                .board
                .host_settings()
                .map(|s| server.about.info(s.role.map(|r| r.as_str()))),
        )
    });
    r.void("host.settings", Some(Scope::Read), |call| async move {
        answer(call.server.board.host_settings())
    });
    r.unary(
        "host.usage",
        Some(Scope::Read),
        |call, _: HostUsage| async move { answer(call.server.board.usage()) },
    );
}
