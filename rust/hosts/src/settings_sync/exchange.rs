//! The hub's side of settings sync (apps/server/src/hosts/SettingsSyncExchange.ts; inventory 05 §2.7, §9): hosts don't
//! talk to each other, so the hub passes their entries between them. An exchange reads each connected host's entries,
//! merges them into the hub's own, and sends each host what it lacks. It runs when a host connects, and when a synced
//! setting changes on the hub or a host. Merging twice changes nothing, so a host with several hubs, or an exchange
//! that runs again for what it applied itself, settles after one more round.
//!
//! Only hosts with the `settings_sync` capability on this protocol take part (`takes_part`), and only while the hub
//! has sync on too. Which links are peers (and the per-link `board.watch` that triggers an exchange) is the links'
//! side: [`Exchange::new`] takes a function that gives the peers now.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use huntaway_protocol::contracts::{LinkHello, SyncEntry};
use huntaway_protocol::host::PROTOCOL;
use serde_json::Value;
use tokio::sync::mpsc;

use super::SettingsSync;
use super::merge::{merge_entry, parse_entries};

/// How long after a change an exchange starts: one save often sends several events.
pub const DELAY: Duration = Duration::from_millis(200);

/// The events that say a synced setting may have changed.
pub fn synced(kind: &str) -> bool {
    matches!(
        kind,
        "settings_changed" | "profiles_changed" | "approval_rules" | "agent_tools_changed"
    )
}

/// Whether a host that said `hello` can take part: it speaks this protocol and has the capability.
pub fn takes_part(hello: &LinkHello) -> bool {
    hello.protocol == PROTOCOL && hello.capabilities.iter().any(|c| c == "settings_sync")
}

/// A boxed future, for the peers' calls.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A host the hub exchanges entries with: its `settingsSync.get` and `settingsSync.merge` over its link. An error is
/// why the call failed, for the log.
pub trait SyncPeer: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    /// Its `settingsSync.get` answer, as it came (`{enabled, host_id, entries}`).
    fn get(&self) -> BoxFuture<'_, Result<Value, String>>;
    fn merge(&self, entries: Vec<SyncEntry>) -> BoxFuture<'_, Result<(), String>>;
}

/// One exchange between this host (`sync`) and `peers`.
pub async fn exchange_with(sync: &SettingsSync, peers: &[Arc<dyn SyncPeer>]) {
    match sync.enabled() {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => return tracing::warn!("settings sync: exchanging: {e:?}"),
    }
    type Heard<'a> = (
        &'a Arc<dyn SyncPeer>,
        std::collections::HashMap<String, SyncEntry>,
    );
    let mut theirs: Vec<Heard<'_>> = vec![];
    for peer in peers {
        let got = match peer.get().await {
            Ok(v) => v,
            Err(why) => {
                tracing::warn!("settings sync: reading {}'s settings: {why}", peer.name());
                continue;
            }
        };
        if got.get("enabled").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let entries = match parse_entries(got.get("entries").unwrap_or(&Value::Null)) {
            Ok(e) => e,
            Err(e) => {
                tracing::warn!("settings sync: reading {}'s settings: {}", peer.name(), e.0);
                continue;
            }
        };
        theirs.push((
            peer,
            entries
                .iter()
                .map(|e| (e.name.clone(), e.clone()))
                .collect(),
        ));
        if let Err(e) = sync.merge(&entries) {
            tracing::warn!("settings sync: merging {}'s settings: {e:?}", peer.name());
        }
    }
    if theirs.is_empty() {
        return;
    }
    let mine = match sync.entries() {
        Ok(m) => m,
        Err(e) => return tracing::warn!("settings sync: exchanging: {e:?}"),
    };
    for (peer, have) in theirs {
        let news: Vec<SyncEntry> = mine
            .iter()
            .filter(|e| merge_entry(have.get(&e.name), e).is_some())
            .cloned()
            .collect();
        if news.is_empty() {
            continue;
        }
        if let Err(why) = peer.merge(news).await {
            tracing::warn!("settings sync: sending settings to {}: {why}", peer.name());
        }
    }
}

/// `run` soon after a trigger, once for every trigger that came before it started, never two at a time: a trigger
/// while it runs runs it again after (a dropping queue of one, cleared once the delay is over). The loop lasts as long
/// as the returned trigger (or until the runtime ends).
pub fn coalesced<F, Fut>(run: F, delay: Duration) -> Trigger
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<()>(1);
    let task = tokio::spawn(async move {
        while rx.recv().await.is_some() {
            tokio::time::sleep(delay).await;
            while rx.try_recv().is_ok() {}
            run().await;
        }
    });
    Trigger {
        tx,
        task: Arc::new(Abort(task)),
    }
}

struct Abort(tokio::task::JoinHandle<()>);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What starts a coalesced run (`coalesced`). Clones trigger the same loop, which stops when the last goes.
#[derive(Clone)]
pub struct Trigger {
    tx: mpsc::Sender<()>,
    task: Arc<Abort>,
}

impl Trigger {
    pub fn fire(&self) {
        let _ = self.tx.try_send(());
        let _ = &self.task;
    }
}

/// The peers to exchange with now.
pub type Peers = Arc<dyn Fn() -> Vec<Arc<dyn SyncPeer>> + Send + Sync>;

/// The exchange, run soon after `schedule`: with whatever `peers` gives when it runs.
pub struct Exchange {
    sync: Arc<SettingsSync>,
    peers: Peers,
    trigger: Trigger,
}

impl Exchange {
    /// The exchange over `sync` and `peers`, scheduled `delay` after a trigger (`DELAY`). Needs a tokio runtime.
    pub fn new(sync: Arc<SettingsSync>, peers: Peers, delay: Duration) -> Arc<Exchange> {
        let trigger = coalesced(
            {
                let (sync, peers) = (sync.clone(), peers.clone());
                move || {
                    let (sync, peers) = (sync.clone(), peers.clone());
                    async move { exchange_with(&sync, &peers()).await }
                }
            },
            delay,
        );
        Arc::new(Exchange {
            sync,
            peers,
            trigger,
        })
    }

    /// One exchange with every peer, now.
    pub async fn exchange(&self) {
        exchange_with(&self.sync, &(self.peers)()).await
    }

    /// An exchange soon, once, after the one running if one is.
    pub fn schedule(&self) {
        self.trigger.fire();
    }

    /// Schedules an exchange on each of this host's own changes to a synced setting, for as long as the runtime runs
    /// (or the handle is aborted).
    pub fn follow(
        self: &Arc<Self>,
        events: &huntaway_platform::events::Events,
    ) -> tokio::task::JoinHandle<()> {
        let mut watch = events.watch(None);
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            while let Some(e) = watch.live.recv().await {
                if synced(e.kind()) {
                    match me.upgrade() {
                        Some(x) => x.schedule(),
                        None => return,
                    }
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Semaphore;

    #[tokio::test(start_paused = true)]
    async fn triggers_close_together_run_once_after_the_delay_and_one_while_running_runs_again() {
        let runs = Arc::new(AtomicUsize::new(0));
        let (started_tx, mut started) = mpsc::unbounded_channel::<usize>();
        let release = Arc::new(Semaphore::new(0));
        let trigger = coalesced(
            {
                let (runs, release) = (runs.clone(), release.clone());
                move || {
                    let (runs, release, started_tx) =
                        (runs.clone(), release.clone(), started_tx.clone());
                    async move {
                        let n = runs.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ = started_tx.send(n);
                        release.acquire().await.unwrap().forget();
                    }
                }
            },
            DELAY,
        );
        for _ in 0..3 {
            trigger.fire();
        }
        tokio::time::advance(Duration::from_millis(199)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 0);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(started.recv().await, Some(1));

        // Two more while it runs: one more run, after it, and after the delay.
        trigger.fire();
        trigger.fire();
        release.add_permits(1);
        tokio::time::advance(DELAY).await;
        assert_eq!(started.recv().await, Some(2));
        release.add_permits(1);
        tokio::time::advance(Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }
}
