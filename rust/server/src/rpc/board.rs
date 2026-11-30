//! `board.*` (apps/server/src/rpc/board.ts): `board.watch`, the board's stream (apps/server/src/board/Board.ts).

use std::sync::Arc;

use huntaway_protocol::errors::RpcError;
use huntaway_protocol::events::{BoardEvent, BoardMessage, BoardWatch, Hello};
use huntaway_protocol::session::Scope;
use serde_json::Value;
use tokio::sync::mpsc;

use super::{Registry, Reply, Server, die, fail};
use crate::board::Fail;

pub fn register(r: &mut Registry) {
    r.unary(
        "board.watch",
        Some(Scope::Read),
        |call, watch: BoardWatch| async move { board_watch(&call.server, watch) },
    );
    // A preview's status is GitHub's and the page's (`PullRequests.previewStatus`), which this server doesn't reach
    // yet: a URL that isn't http(s) is refused as the TS server refuses it, and the rest are `Unavailable`.
    r.method::<huntaway_protocol::rpc::board::PreviewStatus2, _, _>(|_, p| async move {
        if p.url.starts_with("http://") || p.url.starts_with("https://") {
            fail(super::catalog::unavailable_error("board.previewStatus"))
        } else {
            fail(RpcError::invalid("url", "url must be http(s)"))
        }
    });
}

/// `hello`, then the events after `since` when this boot can replay them, else a snapshot (none with `events_only`);
/// then every event, ending with `resync` if the client falls too far behind.
fn board_watch(server: &Arc<Server>, watch: BoardWatch) -> Reply {
    let events_only = watch.events_only == Some(true);
    let mut sub = server.events.watch(if events_only {
        None
    } else {
        watch.since.as_ref()
    });
    let mut first = vec![BoardMessage::Hello(Hello::new(
        &server.identity.host_id,
        &server.events.boot,
        sub.seq,
    ))];
    if !events_only {
        match sub.replay.take() {
            Some(events) => first.extend(events.into_iter().map(BoardMessage::Event)),
            None => match server.board.snapshot(sub.seq) {
                Ok(s) => first.push(BoardMessage::Snapshot(Box::new(s))),
                Err(Fail::Error(e)) => return fail(e),
                Err(Fail::Defect(d)) => return die(d),
            },
        }
    }
    let first: Result<Vec<Value>, _> = first.iter().map(serde_json::to_value).collect();
    let first = match first {
        Ok(f) => f,
        Err(e) => {
            return die(format!(
                "Failed to encode response for RPC \"board.watch\": {e}"
            ));
        }
    };
    let (tx, rx) = mpsc::channel(1);
    let events = server.events.clone();
    let encode = |e: &BoardEvent| serde_json::to_value(e).expect("an event always encodes");
    tokio::spawn(async move {
        if tx.send(first).await.is_err() {
            return;
        }
        loop {
            tokio::select! {
                event = sub.live.recv() => {
                    // Cut off for falling behind: `resync`, and the stream ends.
                    let Some(event) = event else {
                        let _ = tx.send(vec![encode(&BoardEvent::resync(events.seq()))]).await;
                        return;
                    };
                    // Everything there is, as the TS server's stream takes all its queue holds: the rest of the
                    // event's commit at least.
                    events.sync();
                    let mut values = vec![encode(&event)];
                    while let Ok(more) = sub.live.try_recv() {
                        values.push(encode(&more));
                    }
                    if tx.send(values).await.is_err() {
                        return;
                    }
                }
                _ = tx.closed() => return,
            }
        }
    });
    Reply::Stream(rx)
}
