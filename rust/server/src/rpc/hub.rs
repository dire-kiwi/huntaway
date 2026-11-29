//! `hub.hosts.*` (apps/server/src/rpc/hub.ts): the hosts this one reaches. No links yet: only itself.

use huntaway_protocol::session::Scope;
use tokio::sync::mpsc;

use super::{Registry, Reply, answer, die, fail};
use crate::board::Fail;

pub fn register(r: &mut Registry) {
    r.void("hub.hosts.watch", Some(Scope::Read), |call| async move {
        let server = &call.server;
        let hosts = match server.board.host_settings() {
            Ok(s) => vec![server.about.host_entry(s.role.map(|r| r.as_str()))],
            Err(Fail::Error(e)) => return fail(e),
            Err(Fail::Defect(d)) => return die(d),
        };
        let (tx, rx) = mpsc::channel(1);
        tokio::spawn(async move {
            let value = serde_json::to_value(hosts).expect("hosts always encode");
            if tx.send(vec![value]).await.is_ok() {
                // No links yet: the list never changes, and the stream lasts until the client stops it.
                tx.closed().await;
            }
        });
        Reply::Stream(rx)
    });
    r.void("hub.hosts.list", Some(Scope::Read), |call| async move {
        let server = &call.server;
        answer(
            server
                .board
                .host_settings()
                .map(|s| vec![server.about.host_entry(s.role.map(|r| r.as_str()))]),
        )
    });
}
