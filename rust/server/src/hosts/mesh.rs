//! The hosts behind those linked to this one: each tells which it knows, and passes on what is asked of them.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use super::connections::{self, shared_with};
use super::{has, repo};
use crate::app::App;
use crate::contract::types::{Host, HostMode, LinkStatus};
use crate::debug;
use crate::error::Res;
use crate::platform::lock::held;

const MAX_HOPS: usize = 8;

/// The hosts that are reached through others, each by its shortest way: `lists` is what each linked host told.
fn known(me: &str, linked: &HashMap<String, String>, lists: &BTreeMap<String, Vec<Host>>) -> Vec<Host> {
    let mut best: BTreeMap<String, Host> = BTreeMap::new();
    for (via, hosts) in lists {
        for h in hosts {
            if h.local || !h.connected || h.id == me || linked.contains_key(&h.id) || h.id == *via {
                continue;
            }
            let route: Vec<String> = std::iter::once(via.clone()).chain(h.route.iter().flatten().cloned()).collect();
            let longer = best.get(&h.id).is_some_and(|had| had.route.as_ref().map_or(0, Vec::len) <= route.len());
            if longer || route.len() > MAX_HOPS || route.iter().any(|r| r == me || *r == h.id) {
                continue;
            }
            let host = Host {
                mode: HostMode::Mesh,
                last_seen: None,
                uplink: false,
                mesh: None,
                through: Some(via.clone()),
                route: Some(route),
                status: Some(LinkStatus::Connected),
                status_reason: linked.get(via).map(|name| format!("through {name}")),
                ..h.clone()
            };
            best.insert(h.id.clone(), host);
        }
    }
    let mut all: Vec<Host> = best.into_values().collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

pub fn entries(app: &App) -> Res<Vec<Host>> {
    let linked = app.read(|t| repo::list(t))?.into_iter().map(|l| (l.id, l.name)).collect();
    Ok(known(&app.identity.host_id, &linked, &held(&app.hosts.directories)))
}
/// The linked host that this one is reached through.
pub fn through(app: &App, host: &str) -> Res<Option<String>> {
    Ok(entries(app)?.into_iter().find(|h| h.id == host).and_then(|h| h.through))
}

fn forget(app: &App, id: &str) {
    if held(&app.hosts.directories).remove(id).is_some() {
        connections::touch(app);
    }
}

/// Keeps what each host that takes part says of those it knows.
pub async fn following(app: App) -> Res<()> {
    let pick = |app: &App| {
        let links: HashMap<String, _> = app.read(|t| repo::list(t))?.into_iter().map(|l| (l.id.clone(), l)).collect();
        Ok(connections::connected(app).into_iter().filter(|l| has(&l.hello, "mesh") && shared_with(l, links.get(&l.id))).collect())
    };
    let run = |app: App, live: std::sync::Arc<connections::Live>| async move {
        loop {
            let told = async {
                let mut lists = live.peer(&app).await?.stream("hub.hosts.watch", ())?;
                while let Some(hosts) = lists.next::<Vec<Host>>().await? {
                    let had = held(&app.hosts.directories).insert(live.id.clone(), hosts.clone());
                    if had.as_ref() != Some(&hosts) {
                        connections::touch(&app);
                    }
                }
                Res::Ok(())
            };
            if let Err(e) = told.await {
                debug!("mesh", "{}'s directory: {e}", live.hello.name);
            }
            forget(&app, &live.id);
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    connections::each(&app, pick, run, forget).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str, route: &[&str]) -> Host {
        let route = (!route.is_empty()).then(|| route.iter().map(|r| (*r).to_owned()).collect());
        Host { id: id.into(), name: format!("{id} name"), connected: true, mode: HostMode::Outbound, route, uplink: true, ..Host::default() }
    }

    #[test]
    fn the_shortest_way_to_each_is_known() {
        let linked = HashMap::from([("a".to_owned(), "A".to_owned()), ("b".into(), "B".into())]);
        let off = Host { connected: false, ..host("off", &[]) };
        let own = Host { local: true, ..host("a", &[]) };
        let long: Vec<String> = (0..8).map(|n| format!("h{n}")).collect();
        let lists = BTreeMap::from([
            ("a".to_owned(), vec![own, off, host("me", &[]), host("b", &[]), host("x", &["c"]), host("loop", &["me"]), host("self", &["self"])]),
            ("b".into(), vec![host("x", &[]), host("c", &[]), host("far", &long.iter().map(String::as_str).collect::<Vec<_>>())]),
        ]);
        let all = known("me", &linked, &lists);
        assert_eq!(all.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), ["c", "x"]);
        assert_eq!((all[1].through.as_deref(), all[1].route.as_deref()), (Some("b"), Some(&["b".to_owned()][..])));
        assert_eq!((all[1].mode, all[1].uplink, all[1].status_reason.as_deref()), (HostMode::Mesh, false, Some("through B")));
    }
}
