//! `desktop.*` (apps/server/src/rpc/desktop.ts), on `huntaway_machine::desktop::Desktop` (the server's `desktop`):
//! computer use as the host's page sees it (status, on and off, installing Cua Driver, stopping and checking it) and a
//! task's viewer (`frame`, `ops`). No events: the page and the viewer poll.

use huntaway_protocol::rpc::desktop::{
    Check, Frame, Install, Ops, SetEnabled, Status, Stop, Uninstall,
};

use super::{Registry, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<Status, _, _>(|call, ()| async move { success(call.server.desktop.status().await) });
    r.method::<SetEnabled, _, _>(|call, p| async move {
        success(call.server.desktop.set_enabled(p.enabled).await)
    });
    r.method::<Install, _, _>(|call, ()| async move {
        match call.server.desktop.install().await {
            Ok(s) => success(s),
            Err(e) => fail(e),
        }
    });
    r.method::<Uninstall, _, _>(|call, ()| async move {
        match call.server.desktop.uninstall().await {
            Ok(s) => success(s),
            Err(e) => fail(e),
        }
    });
    r.method::<Stop, _, _>(|call, ()| async move { success(call.server.desktop.stop().await) });
    r.method::<Check, _, _>(|call, ()| async move { success(call.server.desktop.check().await) });
    r.method::<Frame, _, _>(|call, p| async move {
        success(
            call.server
                .desktop
                .frame(p.task_id.as_deref(), p.pid, p.window_id)
                .await,
        )
    });
    r.method::<Ops, _, _>(|call, p| async move {
        match call.server.desktop.ops(&p.task_id) {
            Ok(o) => success(o),
            Err(e) => fail(e),
        }
    });
}
