//! `hub.devices.*` (apps/server/src/rpc/devices.ts): the board's paired devices (HE-91), on the hosts area's `Devices`.
//! `public.pair` is in `public.rs`.

use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::devices as d;
use huntaway_protocol::session::SessionKind;

use super::{Registry, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<d::DevicesList, _, _>(|call, ()| async move {
        let current = call.session.as_ref().and_then(|s| s.device_id.clone());
        success(call.server.hosts.devices.list(current))
    });
    r.method::<d::DevicesStartPairing, _, _>(|call, ()| async move {
        success(call.server.hosts.devices.start_pairing())
    });
    r.method::<d::DevicesStopPairing, _, _>(|call, ()| async move {
        call.server.hosts.devices.stop_pairing();
        success(())
    });
    r.method::<d::DevicesRevoke, _, _>(|call, p| async move {
        match call.server.hosts.devices.revoke(&p.id) {
            Ok(()) => success(()),
            Err(e) => fail(e),
        }
    });
    r.method::<d::DevicesUnpair, _, _>(|call, ()| async move {
        let device = call.session.as_ref().and_then(|s| {
            (s.kind == SessionKind::Device && s.via_link.is_none())
                .then(|| s.device_id.clone())
                .flatten()
        });
        let Some(id) = device else {
            return fail(RpcError::invalid(
                "session",
                "only a device paired with this board unpairs itself",
            ));
        };
        match call.server.hosts.devices.revoke(&id) {
            Ok(()) => success(()),
            Err(e) => fail(e),
        }
    });
}
