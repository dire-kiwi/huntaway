//! `hub.devices.*` (apps/server/src/rpc/devices.ts; HE-91): the board's paired devices, over [`crate::devices`].
//! `public.pair` is in `public.rs`.

use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::devices as d;
use huntaway_protocol::session::{SessionKind, bearer};

use super::{Call, Registry, Reply, fail, success};

/// The device asking, if a paired device is.
fn current(call: &Call) -> Option<String> {
    let session = call.session.as_ref()?;
    if session.kind != SessionKind::Device {
        return None;
    }
    let authorization = call.header("authorization");
    call.server
        .devices
        .by_token(bearer(authorization.as_deref())?)
}

fn done(r: Result<(), RpcError>) -> Reply {
    match r {
        Ok(()) => success(()),
        Err(e) => fail(e),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<d::DevicesList, _, _>(|call, ()| async move {
        let me = current(&call);
        match call.server.devices.list(me) {
            Ok(list) => success(list),
            Err(e) => fail(e),
        }
    });
    r.method::<d::DevicesStartPairing, _, _>(|call, ()| async move {
        success(call.server.devices.start_pairing())
    });
    r.method::<d::DevicesStopPairing, _, _>(|call, ()| async move {
        call.server.devices.stop_pairing();
        success(())
    });
    r.method::<d::DevicesRevoke, _, _>(
        |call, p| async move { done(call.server.devices.revoke(&p.id)) },
    );
    r.method::<d::DevicesUnpair, _, _>(|call, ()| async move {
        match current(&call) {
            Some(id) => done(call.server.devices.revoke(&id)),
            None => fail(RpcError::invalid(
                "session",
                "only a device paired with this board unpairs itself",
            )),
        }
    });
}
