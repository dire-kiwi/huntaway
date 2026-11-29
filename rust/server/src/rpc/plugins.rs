//! `plugins.*` (apps/server/src/rpc/plugins.ts): the host's plugins (R7.13, `huntaway_mcp::plugins`), which the Node
//! plugin host runs. A call's own scope is checked by `Plugins::call`.

use huntaway_protocol::rpc::plugins as p;
use huntaway_protocol::session::Session;

use super::{Registry, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<p::List, _, _>(|call, ()| async move { success(call.server.plugins().list()) });
    r.method::<p::Page, _, _>(|call, request| async move {
        let session = call.session.clone().unwrap_or(Session::BOARD);
        match call.server.plugins().page(&request, &session).await {
            Ok(page) => success(page),
            Err(e) => fail(e),
        }
    });
    r.method::<p::Call, _, _>(|call, request| async move {
        let session = call.session.clone().unwrap_or(Session::BOARD);
        let plugins = call.server.plugins();
        match plugins
            .call(&request.plugin, &request.method, request.payload, &session)
            .await
        {
            Ok(value) => success(value),
            Err(e) => fail(e),
        }
    });
}
