//! `teleport.*` (apps/server/src/rpc/teleport.ts), on `huntaway_machine::spaces::teleport::Teleport` (the server's
//! `teleport`): the host's browsers and their profiles (`sources`), a profile's sites (`sites`), sending the chosen ones
//! into a Space (`bring`, over the server's `spaces`), and what landed there (`imports`, `remove`).

use huntaway_machine::spaces::teleport::Fail;
use huntaway_protocol::rpc::teleport::{Bring, Imports, Remove, Sites, Sources};

use super::{Registry, Reply, die, fail, success};

fn reply<A: serde::Serialize>(r: Result<A, Fail>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<Sources, _, _>(
        |call, ()| async move { success(call.server.teleport.sources().await) },
    );
    r.method::<Sites, _, _>(|call, p| async move {
        reply(call.server.teleport.sites(&p.browser, &p.profile).await)
    });
    r.method::<Bring, _, _>(|call, p| async move { reply(call.server.teleport.bring(&p).await) });
    r.method::<Imports, _, _>(|call, p| async move { reply(call.server.teleport.imports(&p.id)) });
    r.method::<Remove, _, _>(|call, p| async move {
        reply(call.server.teleport.remove(&p.import_id).await)
    });
}
