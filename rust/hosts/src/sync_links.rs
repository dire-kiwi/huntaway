//! Settings sync's exchange over the live links (apps/server/src/hosts/SettingsSyncExchange.ts's layer): the peers are
//! the connected links that take part (this protocol, the `settings_sync` capability) and that this host shares with
//! (a host that dialled in only once its link's Mesh switch is on); an exchange runs when one connects (or connects
//! again), when a synced setting changes here, and when one changes on a connected link (its `board.watch` with
//! `events_only`, opened again a second after it ends, replaced when the link's connection is).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use huntaway_platform::events::Events;
use huntaway_protocol::contracts::SyncEntry;
use serde_json::{Value, json};

use crate::connections::{Connections, Live, Task, shared_with};
use crate::settings_sync::SettingsSync;
use crate::settings_sync::exchange::{DELAY, Exchange, SyncPeer, synced, takes_part};

/// How long a linked host's event stream waits before it is opened again after it ended.
const REWATCH: Duration = Duration::from_secs(1);

/// A connected link as a peer of the exchange.
struct LinkPeer(Arc<Live>);

impl SyncPeer for LinkPeer {
    fn id(&self) -> &str {
        &self.0.id
    }

    fn name(&self) -> &str {
        &self.0.hello.name
    }

    fn get(&self) -> BoxFuture<'_, Result<Value, String>> {
        Box::pin(async move {
            self.0
                .client
                .call_value("settingsSync.get", Value::Null)
                .await
                .map_err(|e| e.reason())
        })
    }

    fn merge(&self, entries: Vec<SyncEntry>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            self.0
                .client
                .call_value("settingsSync.merge", json!({ "entries": entries }))
                .await
                .map(|_| ())
                .map_err(|e| e.reason())
        })
    }
}

/// The connected links that take part.
fn taking(conns: &Connections) -> Vec<Arc<Live>> {
    let rows = conns.rows();
    conns
        .connected()
        .into_iter()
        .filter(|live| {
            takes_part(&live.hello) && shared_with(live.via, rows.iter().find(|r| r.id == live.id))
        })
        .collect()
}

/// Watches `live`'s board for synced settings' events, scheduling an exchange on each, for as long as the task runs.
async fn watch_link(live: Arc<Live>, exchange: Arc<Exchange>) {
    loop {
        // Only the events: a peer's whole board was read, sent and decoded for nothing (HE-104).
        match live
            .client
            .stream("board.watch", &json!({ "events_only": true }))
            .await
        {
            Ok(mut events) => {
                while let Some(Ok(message)) = events.next().await {
                    if message
                        .get("type")
                        .and_then(Value::as_str)
                        .is_some_and(synced)
                    {
                        exchange.schedule();
                    }
                }
            }
            Err(e) => tracing::debug!(
                module = "hosts",
                "settings sync: watching {}: {e}",
                live.hello.name
            ),
        }
        tokio::time::sleep(REWATCH).await;
    }
}

/// Runs the exchange of `sync` over `conns`' links, following this host's events too; it stops when the handles go.
pub fn spawn(
    conns: Arc<Connections>,
    sync: Arc<SettingsSync>,
    events: &Events,
) -> (Arc<Exchange>, Vec<Task>) {
    let peers = {
        let conns = conns.clone();
        Arc::new(move || {
            taking(&conns)
                .into_iter()
                .map(|l| Arc::new(LinkPeer(l)) as Arc<dyn SyncPeer>)
                .collect()
        })
    };
    let exchange = Exchange::new(sync, peers, DELAY);
    let own = exchange.follow(events);
    let reconcile = {
        let (conns, exchange) = (conns.clone(), exchange.clone());
        tokio::spawn(async move {
            let mut changes = conns.changes();
            let mut watched: HashMap<String, (Arc<Live>, Task)> = HashMap::new();
            loop {
                let lives = taking(&conns);
                for live in &lives {
                    if watched
                        .get(&live.id)
                        .is_some_and(|(w, _)| Arc::ptr_eq(w, live))
                    {
                        continue;
                    }
                    let task = Task(
                        tokio::spawn(watch_link(live.clone(), exchange.clone())).abort_handle(),
                    );
                    watched.insert(live.id.clone(), (live.clone(), task));
                    exchange.schedule();
                }
                watched.retain(|id, _| lives.iter().any(|l| &l.id == id));
                if changes.changed().await.is_err() {
                    return;
                }
            }
        })
    };
    (
        exchange,
        vec![Task(own.abort_handle()), Task(reconcile.abort_handle())],
    )
}
