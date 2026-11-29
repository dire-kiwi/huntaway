//! `plugins.*` (apps/server/src/rpc/plugins.ts): the host's plugins (R7.13, `huntaway_mcp::plugins`), which the Node
//! plugin host runs. A call's own scope is checked by `Plugins::call`; a plugin that dies answers a defect.

use huntaway_board::Fail;
use huntaway_protocol::rpc::plugins as p;
use huntaway_protocol::session::Session;
use serde::Serialize;

use super::{Registry, Reply, die, fail, success};

fn reply<A: Serialize>(result: Result<A, Fail>) -> Reply {
    match result {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<p::List, _, _>(|call, ()| async move { success(call.server.plugins().list()) });
    r.method::<p::Page, _, _>(|call, request| async move {
        let session = call.session.clone().unwrap_or(Session::board());
        reply(call.server.plugins().page(&request, &session).await)
    });
    r.method::<p::Call, _, _>(|call, request| async move {
        let session = call.session.clone().unwrap_or(Session::board());
        let plugins = call.server.plugins();
        reply(
            plugins
                .call(&request.plugin, &request.method, request.payload, &session)
                .await,
        )
    });
}
