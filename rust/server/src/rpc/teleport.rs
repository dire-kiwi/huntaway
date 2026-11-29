//! `teleport.*` (apps/server/src/rpc/teleport.ts), on `huntaway_machine::spaces::teleport::Teleport` (the server's
//! `teleport`): the host's browsers and their profiles (`sources`), a profile's sites (`sites`), sending the chosen ones
//! into a Space (`bring`), and what landed there (`imports`, `remove`).

use futures_util::future::BoxFuture;
use huntaway_machine::spaces::teleport::Fail;
use huntaway_machine::spaces::{BashOutput, Endpoint, SpaceAccess};
use huntaway_protocol::contracts::Space;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::teleport::{Bring, Imports, Remove, Sites, Sources};

use super::{Registry, Reply, die, fail, success};

fn reply<A: serde::Serialize>(r: Result<A, Fail>) -> Reply {
    match r {
        Ok(a) => success(a),
        Err(Fail::Error(e)) => fail(e),
        Err(Fail::Defect(d)) => die(d),
    }
}

/// The Spaces teleport goes into, until `Spaces` is ported (R7.9): there are none, so every Space is `NotFound`.
pub struct NoSpaces;

fn none(id: &str) -> RpcError {
    RpcError::NotFound {
        what: "space".into(),
        id: id.trim().into(),
    }
}

impl SpaceAccess for NoSpaces {
    fn find<'a>(&'a self, space: &'a str) -> BoxFuture<'a, Result<Space, RpcError>> {
        Box::pin(async move { Err(none(space)) })
    }
    fn endpoint<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<Endpoint, RpcError>> {
        Box::pin(async move { Err(none(id)) })
    }
    fn bash<'a>(
        &'a self,
        id: &'a str,
        _: &'a str,
        _: u64,
    ) -> BoxFuture<'a, Result<BashOutput, RpcError>> {
        Box::pin(async move { Err(none(id)) })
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
