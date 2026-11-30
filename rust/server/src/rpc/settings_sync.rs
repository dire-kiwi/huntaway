//! `settingsSync.*` (apps/server/src/rpc/settingsSync.ts): this host's synced entries, merging another host's, and
//! settling a field changed on two hosts apart (`huntaway_hosts::settings_sync`, over `crate::settings_sync`'s fields).

use huntaway_hosts::settings_sync::SyncError;
use huntaway_protocol::rpc::settings_sync::{Get, Merge, MergeSuccess, Resolve};

use super::{Registry, Reply, die, fail, success};

fn reply<A: serde::Serialize>(result: Result<A, SyncError>) -> Reply {
    match result {
        Ok(a) => success(a),
        Err(SyncError::Error(e)) => fail(e),
        Err(SyncError::Defect(d)) => die(d),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<Get, _, _>(|call, ()| async move { reply(call.server.settings_sync().status()) });
    r.method::<Merge, _, _>(|call, p| async move {
        reply(
            call.server
                .settings_sync()
                .merge(&p.entries)
                .map(|merged| MergeSuccess { merged }),
        )
    });
    // No value (JSON has no undefined): the value that won stays.
    r.method::<Resolve, _, _>(|call, p| async move {
        reply(call.server.settings_sync().resolve(&p.name, p.value))
    });
}
