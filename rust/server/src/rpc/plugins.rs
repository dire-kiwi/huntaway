//! `plugins.*` (apps/server/src/rpc/plugins.ts). The TS server's plugins are TypeScript modules it loads; this server
//! runs none yet, so it lists none.

use huntaway_protocol::session::Scope;
use serde_json::Value;

use super::{Registry, success};

pub fn register(r: &mut Registry) {
    r.void("plugins.list", Some(Scope::Read), |_| async move {
        success(Vec::<Value>::new())
    });
}
