//! Exchanging the entries with the hosts linked to this one: what each has is merged here, and each is sent what it lacks.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::merge::{checked, merged};
use crate::app::App;
use crate::contract::types::{SettingsSyncStatus, SyncEntry};
use crate::error::Res;
use crate::hosts::connections::{self, Live, shared_with};
use crate::hosts::{has, repo};
use crate::{debug, warn};

/// Changes come in handfuls.
const DELAY: Duration = Duration::from_millis(200);

pub fn is_synced(event: &Value) -> bool {
    ["settings_changed", "profiles_changed", "approval_rules", "agent_tools_changed"].iter().any(|t| event["type"] == *t)
}

pub enum Peer {
    Linked(Arc<Live>),
    /// A board of the same test.
    #[cfg(test)]
    Board(App),
}
impl Peer {
    fn name(&self) -> &str {
        match self {
            Self::Linked(live) => &live.hello.name,
            #[cfg(test)]
            Self::Board(app) => &app.identity.host_name,
        }
    }
    async fn get(&self, app: &App) -> Res<SettingsSyncStatus> {
        match self {
            Self::Linked(live) => live.call(app, "settingsSync.get", ()).await,
            #[cfg(test)]
            Self::Board(there) => super::status(there).await,
        }
    }
    async fn merge(&self, app: &App, entries: Vec<SyncEntry>) -> Res<()> {
        match self {
            Self::Linked(live) => live.call::<Value>(app, "settingsSync.merge", json!({"entries": entries})).await.map(drop),
            #[cfg(test)]
            Self::Board(there) => super::merge(there, entries).await.map(drop),
        }
    }
}

pub async fn exchange_with(app: &App, peers: &[Peer]) -> Res<()> {
    if !app.read(|t| super::is_on(t))? {
        return Ok(());
    }
    let mut theirs = vec![];
    for peer in peers {
        let entries = match peer.get(app).await {
            Ok(status) if status.enabled => checked(status.entries),
            Ok(_) => continue,
            Err(e) => Err(e),
        };
        let entries = match entries {
            Ok(entries) => entries,
            Err(e) => {
                warn!("settings sync", "reading {}'s settings: {e}", peer.name());
                continue;
            }
        };
        theirs.push((peer, entries.iter().map(|e| (e.name.clone(), e.clone())).collect::<HashMap<_, _>>()));
        if let Err(e) = super::merge(app, entries).await {
            warn!("settings sync", "merging {}'s settings: {e}", peer.name());
        }
    }
    if theirs.is_empty() {
        return Ok(());
    }
    let mine = super::entries(app).await?;
    for (peer, have) in theirs {
        let news: Vec<SyncEntry> = mine.iter().filter(|e| merged(have.get(&e.name), e).is_some()).cloned().collect();
        if news.is_empty() {
            continue;
        }
        if let Err(e) = peer.merge(app, news).await {
            warn!("settings sync", "sending settings to {}: {e}", peer.name());
        }
    }
    Ok(())
}

/// The hosts that take part.
fn taking(app: &App) -> Res<Vec<Arc<Live>>> {
    let links: HashMap<String, _> = app.read(|t| repo::list(t))?.into_iter().map(|l| (l.id.clone(), l)).collect();
    let all = connections::connected(app).into_iter();
    Ok(all.filter(|l| has(&l.hello, "settings_sync") && shared_with(l, links.get(&l.id))).collect())
}
fn schedule(app: &App) {
    app.hosts.exchange.send_modify(|n| *n += 1);
}

/// Exchanges soon after anything changes here or on a host that takes part.
pub async fn exchanging(app: App) -> Res<()> {
    let due = async {
        let mut due = app.hosts.exchange.subscribe();
        while due.changed().await.is_ok() {
            tokio::time::sleep(DELAY).await;
            due.borrow_and_update();
            let peers: Vec<Peer> = taking(&app)?.into_iter().map(Peer::Linked).collect();
            if let Err(e) = exchange_with(&app, &peers).await {
                warn!("settings sync", "exchanging: {e}");
            }
        }
        Res::Ok(())
    };
    let here = async {
        loop {
            let mut events = app.events.watch(None).live;
            while let Some(event) = events.recv().await {
                if is_synced(&event) {
                    schedule(&app);
                }
            }
        }
    };
    let watch = |app: App, live: Arc<Live>| async move {
        schedule(&app);
        loop {
            let watching = async {
                let mut events = live.peer(&app).await?.stream("board.watch", json!({"events_only": true}))?;
                while let Some(event) = events.next::<Value>().await? {
                    if is_synced(&event) {
                        schedule(&app);
                    }
                }
                Res::Ok(())
            };
            if let Err(e) = watching.await {
                debug!("settings sync", "watching {}: {e}", live.hello.name);
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    tokio::select! {
        done = due => done,
        done = connections::each(&app, taking, watch, |_, _| ()) => done,
        () = here => Ok(()),
    }
}
