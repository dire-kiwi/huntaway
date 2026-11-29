//! `admin.*` (apps/server/src/rpc/admin.ts; R9.1): the host's status, restarts, a hub's Update, release updates and
//! the user service, over `huntaway_update`'s updater. A server built without one (a test's) answers what it can.

use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::admin as a;

use super::{Registry, Reply, fail, success};

fn no_updater() -> Reply {
    fail(RpcError::Unavailable {
        what: "update".into(),
        reason: "this server has no updater".into(),
    })
}

fn done(r: Result<(), RpcError>) -> Reply {
    match r {
        Ok(()) => success(()),
        Err(e) => fail(e),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<a::Status, _, _>(|call, ()| async move {
        match call.server.updater() {
            Some(u) => success(u.status().await),
            None => no_updater(),
        }
    });
    r.method::<a::Restart, _, _>(|call, p| async move {
        match call.server.updater() {
            Some(u) => done(u.restart(p.rebuild.unwrap_or(false))),
            None => no_updater(),
        }
    });
    r.method::<a::Update, _, _>(|call, request| async move {
        match call.server.updater() {
            Some(u) => match u.update(request).await {
                Ok(v) => success(v),
                Err(e) => fail(e),
            },
            None => no_updater(),
        }
    });
    r.method::<a::CheckRelease, _, _>(|call, ()| async move {
        let Some(u) = call.server.updater().cloned() else {
            return no_updater();
        };
        match u.releases().check().await {
            Ok(()) => success(u.status().await),
            Err(e) => fail(e),
        }
    });
    r.method::<a::UpdateRelease, _, _>(|call, p| async move {
        match call.server.updater() {
            Some(u) => done(u.releases().update(&p.version)),
            None => no_updater(),
        }
    });
    r.method::<a::Rollback, _, _>(|call, ()| async move {
        match call.server.updater() {
            Some(u) => done(u.releases().rollback()),
            None => no_updater(),
        }
    });
    r.method::<a::InstallService, _, _>(|call, ()| async move {
        match call.server.updater() {
            Some(u) => done(u.service().install_and_switch()),
            None => no_updater(),
        }
    });
}
