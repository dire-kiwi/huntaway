//! `link.*` (apps/server/src/rpc/link.ts): hosts talking to each other, on the hosts area. Every method needs `link`: a
//! hub's own connection to a host it dials (a sealed session of kind `link`), or a host that dialled in (the hub token).
//! The board tool calls up a link are `link.upcalls` (the hub holds it open on its connection, `Uplink::offer`) and
//! `link.upcallResult` (its answers, `Uplink::answer`).

use huntaway_protocol::envelope::{Cause, Exit};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::link::{Attach, Hello, Ticket, TicketSuccess, UpcallResult, Upcalls};
use tokio::sync::{mpsc, oneshot};

use super::{Registry, Reply, fail, success};

pub fn register(r: &mut Registry) {
    r.method::<Hello, _, _>(|call, theirs| async move {
        match call.server.hosts.links.hello(&theirs) {
            Ok(mine) => success(mine),
            Err(e) => fail(e),
        }
    });
    r.method::<Attach, _, _>(|call, hello| async move {
        let Some(session) = call.session.as_ref() else {
            return fail(RpcError::Unauthorized {});
        };
        let attached = match call
            .server
            .hosts
            .conns
            .attach(hello, session, Some(call.connection))
        {
            Ok(a) => a,
            Err(e) => return fail(e),
        };
        let (tx, rx) = mpsc::channel(16);
        let (end_tx, end) = oneshot::channel();
        tokio::spawn(async move {
            let huntaway_hosts::connections::Attached {
                mut requests,
                mut dropped,
                registration,
            } = attached;
            let reason = loop {
                tokio::select! {
                    request = requests.recv() => match request {
                        Some(r) => {
                            let value = serde_json::to_value(r).expect("a request encodes");
                            if tx.send(vec![value]).await.is_err() {
                                break None;
                            }
                        }
                        None => break None,
                    },
                    changed = dropped.changed() => {
                        if changed.is_err() {
                            break None;
                        }
                        let why = dropped.borrow_and_update().clone();
                        if why.is_some() {
                            break why;
                        }
                    }
                    _ = tx.closed() => break None,
                }
            };
            // The host's registration ends with its stream, before the stream's exit is sent.
            drop(registration);
            if let Some(reason) = reason {
                let error = serde_json::to_value(RpcError::LinkRefused { reason })
                    .expect("an error encodes");
                let _ = end_tx.send(Exit::Failure {
                    cause: vec![Cause::Fail { error }],
                });
            }
            drop(tx);
        });
        Reply::StreamThen(rx, end)
    });
    r.method::<Upcalls, _, _>(|call, hello| async move {
        let Some(session) = call.session.as_ref() else {
            return fail(RpcError::Unauthorized {});
        };
        let offered = match call.server.hosts.uplink.offer(hello, session) {
            Ok(o) => o,
            Err(e) => return fail(e),
        };
        let (tx, rx) = mpsc::channel(16);
        tokio::spawn(async move {
            let huntaway_hosts::uplink::Offered { mut calls, guard } = offered;
            loop {
                tokio::select! {
                    up = calls.recv() => match up {
                        Some(up) => {
                            let value = serde_json::to_value(up).expect("a call encodes");
                            if tx.send(vec![value]).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    },
                    _ = tx.closed() => break,
                }
            }
            drop(guard);
        });
        Reply::Stream(rx)
    });
    r.method::<UpcallResult, _, _>(|call, result| async move {
        if let Some(session) = call.session.as_ref() {
            call.server.hosts.uplink.answer(session, result);
        }
        success(())
    });
    r.method::<Ticket, _, _>(|call, p| async move {
        match call
            .server
            .hosts
            .relay
            .for_dial_in(call.connection, &p.path, &p.session)
        {
            Ok(ticket) => success(TicketSuccess { ticket }),
            Err(e) => fail(e),
        }
    });
}
