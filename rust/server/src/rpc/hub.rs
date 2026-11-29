//! `hub.hosts.*` (apps/server/src/rpc/hub.ts): the directory of hosts, linking, and the relay to the others, on the
//! hosts area (`huntaway-hosts`, `crate::hosts_area`); copying a config is `crate::copy_config`. Pushing an update
//! (`hub.hosts.pushUpdate`) is `admin.rs`'s, over the updater (R9.1).

use huntaway_hosts::links::Change;
use huntaway_hosts::relay::RelayedFor;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::hub::{
    HostsAdd, HostsAddSsh, HostsCopyConfig, HostsDiscover, HostsJoin, HostsList, HostsOpenRelay,
    HostsOpenRelayPayloadAsKind, HostsOpenRelaySuccess, HostsRemove, HostsSshKey,
    HostsSshKeySuccess, HostsUpdate, HostsWatch,
};
use huntaway_protocol::session::SessionKind;
use tokio::sync::mpsc;

use super::{Registry, Reply, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<HostsWatch, _, _>(|call, ()| async move {
        let (mut lists, task) = call.server.hosts.links.watch();
        let (tx, rx) = mpsc::channel(1);
        tokio::spawn(async move {
            let _task = task;
            while let Some(hosts) = lists.recv().await {
                let value = serde_json::to_value(hosts).expect("hosts always encode");
                if tx.send(vec![value]).await.is_err() {
                    return;
                }
            }
        });
        Reply::Stream(rx)
    });
    r.method::<HostsList, _, _>(|call, ()| async move { success(call.server.hosts.links.list()) });
    r.method::<HostsCopyConfig, _, _>(|call, p| async move {
        match crate::copy_config::copy(&call.server, p).await {
            Ok(done) => success(done),
            Err(e) => fail(e),
        }
    });
    r.method::<HostsAdd, _, _>(|call, p| async move {
        match call.server.hosts.links.add(&p.url, &p.token).await {
            Ok(host) => success(host),
            Err(e) => fail(e),
        }
    });
    r.method::<HostsAddSsh, _, _>(|call, p| async move {
        match call
            .server
            .hosts
            .links
            .add_ssh(
                &p.target,
                p.ssh_port.unwrap_or(22),
                p.remote_port.unwrap_or(7879),
            )
            .await
        {
            Ok(added) => success(added),
            Err(e) => fail(e),
        }
    });
    r.method::<HostsSshKey, _, _>(|call, ()| async move {
        match call.server.hosts.links.ssh_key().await {
            Ok(public_key) => success(HostsSshKeySuccess { public_key }),
            Err(e) => fail(e),
        }
    });
    r.method::<HostsJoin, _, _>(
        |call, p| async move { success(call.server.hosts.links.join(&p.url)) },
    );
    r.method::<HostsDiscover, _, _>(|call, ()| async move {
        success(call.server.hosts.discovery.discover().await)
    });
    r.method::<HostsUpdate, _, _>(|call, p| async move {
        let change = Change {
            name: p.name,
            uplink: p.uplink,
            mesh: p.mesh,
        };
        match call.server.hosts.links.update(&p.id, &change) {
            Ok(()) => success(()),
            Err(e) => fail(e),
        }
    });
    r.method::<HostsRemove, _, _>(|call, p| async move {
        call.server.hosts.links.remove(&p.id);
        success(())
    });
    r.method::<HostsOpenRelay, _, _>(|call, p| async move {
        let Some(session) = call.session.as_ref() else {
            return fail(RpcError::Unauthorized {});
        };
        let relayed = p.r#as.map(|a| RelayedFor {
            kind: match a.kind {
                HostsOpenRelayPayloadAsKind::Board => SessionKind::Board,
                HostsOpenRelayPayloadAsKind::Device => SessionKind::Device,
            },
            scopes: a
                .scopes
                .into_iter()
                .map(huntaway_hosts::seal::scope_of)
                .collect(),
            device_id: a.device_id,
        });
        let path = p.path.as_deref().unwrap_or("/api/rpc");
        match call
            .server
            .hosts
            .relay
            .open(session, &p.host_id, path, relayed.as_ref())
        {
            Ok(ticket) => success(HostsOpenRelaySuccess { ticket }),
            Err(e) => fail(e),
        }
    });
}
