//! `tools.call` (apps/server/src/rpc/tools.ts): a board tool call of another host's agent, run here
//! (`crate::host_tools::call`).

use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::tools::Call;

use super::{Registry, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<Call, _, _>(|call, payload| async move {
        let Some(session) = call.session.as_ref() else {
            return fail(RpcError::Unauthorized {});
        };
        success(crate::host_tools::call(&call.server, payload, session, call.connection).await)
    });
}
