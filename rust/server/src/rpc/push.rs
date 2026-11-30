//! `hub.push.*` (apps/server/src/rpc/push.ts): the board's key and its devices, a browser's subscription, a device's
//! name and events, removing one, and a test push; `huntaway-hosts`' `Push`.

use huntaway_hosts::push::Fail;
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::rpc::push as p;
use serde::Serialize;

use super::{Registry, Reply, die, fail, success};

fn answer<A: Serialize>(r: Result<A, Fail>) -> Reply {
    match r {
        Ok(v) => success(v),
        Err(Fail::Invalid(field, reason)) => fail(RpcError::invalid(field, reason)),
        Err(Fail::SubscriptionNotFound(id)) => fail(RpcError::not_found("subscription", id)),
        Err(Fail::PushFailed(reason)) => fail(RpcError::External {
            service: "push".into(),
            reason,
        }),
        Err(Fail::Defect(d)) => die(d),
    }
}

pub fn register(r: &mut Registry) {
    r.method::<p::PushInfo, _, _>(|call, ()| async move { answer(call.server.push.info()) });
    r.method::<p::PushSubscribe, _, _>(|call, q| async move {
        answer(call.server.push.subscribe(
            &q.endpoint,
            &q.keys.p256dh,
            &q.keys.auth,
            q.name.as_deref(),
            q.events.as_ref(),
        ))
    });
    r.method::<p::PushUpdate, _, _>(|call, q| async move {
        answer(
            call.server
                .push
                .update(&q.id, q.name.as_deref(), q.events.as_ref()),
        )
    });
    r.method::<p::PushUnsubscribe, _, _>(|call, q| async move {
        answer(call.server.push.unsubscribe(&q.id))
    });
    r.method::<p::PushTest, _, _>(
        |call, q| async move { answer(call.server.push.test(&q.id).await) },
    );
}
