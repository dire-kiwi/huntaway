//! The hosts a plugin's frame may call the plugin on (HE-139; packages/client/src/logic/plugins.ts' `pluginPeers` and
//! board/plugins.ts' `pluginPeersAtom`): a plugin's page can list what the plugin holds on every host (the docs plugin's
//! documents, from each host the board shows). Its frame is told the hosts the plugin runs on (`huntaway.hosts()`), with
//! their profiles, and may call the plugin on any of them (`huntaway.call(method, payload, { host })`), and on no other.

use std::collections::HashMap;
use std::rc::Rc;

use futures::StreamExt;
use futures::stream::{LocalBoxStream, select_all};
use huntaway_protocol::contracts::PluginInfo;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::board::Board;
use crate::client::Client;
use crate::observable::Observable;
use crate::query::{Query, QueryOptions};
use crate::runtime::{TaskGuard, spawn};

/// A host a plugin's frame may call the plugin on, as the frame is told of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginPeer {
    pub id: String,
    pub name: String,
    /// The frame's own host (the one its page came from).
    #[serde(rename = "self")]
    pub own: bool,
    /// Its profiles: a plugin keys its data by profile id, and hosts match profiles by name.
    pub profiles: Vec<PeerProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PeerProfile {
    pub id: String,
    pub name: String,
}

/// The hosts a frame of a plugin on `own` may call it on (pure): `own` first, then the board's other connected hosts
/// the plugin runs on (`runs`, asked only of those), in the board's order.
pub fn plugin_peers(b: &Board, own: &str, mut runs: impl FnMut(&str) -> bool) -> Vec<PluginPeer> {
    let peer = |id: &str, name: &str| PluginPeer {
        id: id.to_owned(),
        name: name.to_owned(),
        own: id == own,
        profiles: b
            .profiles
            .iter()
            .filter(|p| &*p.host_id == id)
            .map(|p| PeerProfile {
                id: p.id.clone(),
                name: p.name.clone(),
            })
            .collect(),
    };
    let name = b.hosts.iter().find(|h| h.id == own).map(|h| &*h.name);
    let mut peers = vec![peer(own, name.unwrap_or(own))];
    for h in b.hosts.iter() {
        if h.id != own && h.connected && runs(&h.id) {
            peers.push(peer(&h.id, &h.name));
        }
    }
    peers
}

/// Another host's `plugins.list`, held while it is connected.
struct List {
    query: Query,
    /// Whether the plugin ran there when the list was last read: a read that fails leaves what the one before it said.
    runs: bool,
}

/// What the peers of a plugin's frame are read from.
struct Reads {
    client: Client,
    own: String,
    plugin: String,
    lists: HashMap<String, List>,
}

impl Reads {
    /// The peers now, reading the plugins of the other connected hosts.
    fn peers(&mut self) -> Vec<PluginPeer> {
        let board = self.client.board().get();
        let mut asked: HashMap<String, List> = HashMap::new();
        let peers = plugin_peers(&board, &self.own, |host| {
            let mut list = self.lists.remove(host).unwrap_or_else(|| List {
                query: self.client.query(
                    host,
                    "plugins.list",
                    Value::Null,
                    QueryOptions::default(),
                ),
                runs: false,
            });
            if let Some(Ok(all)) = list.query.state.get().value
                && let Ok(all) = Vec::<PluginInfo>::deserialize(&all)
            {
                list.runs = all.iter().any(|p| p.id == self.plugin && p.error.is_none());
            }
            let runs = list.runs;
            asked.insert(host.to_owned(), list);
            runs
        });
        self.lists = asked;
        peers
    }

    /// Yields once the board or a list changes.
    fn changes(&self) -> impl futures::Stream<Item = ()> + use<> {
        let mut all: Vec<LocalBoxStream<'static, ()>> =
            vec![self.client.board().changes().boxed_local()];
        for l in self.lists.values() {
            all.push(l.query.state.changes().boxed_local());
        }
        select_all(all)
    }
}

/// The hosts a plugin's frame may call it on, kept as the board and the hosts' plugins change while this is held. The
/// same list (the same `Rc`) while nothing in it changes, so a frame isn't told of hosts again for every change on the
/// board.
pub struct PluginPeers {
    pub peers: Observable<Rc<Vec<PluginPeer>>>,
    _follow: TaskGuard,
}

impl Client {
    /// The hosts a frame of `plugin` on `own` may call it on (`pluginPeersAtom`): `own`, then the other connected hosts
    /// whose `plugins.list` has it running, each with its profiles.
    pub fn plugin_peers(&self, own: &str, plugin: &str) -> PluginPeers {
        let mut reads = Reads {
            client: self.clone(),
            own: own.to_owned(),
            plugin: plugin.to_owned(),
            lists: HashMap::new(),
        };
        let peers = Observable::new(Rc::new(reads.peers()));
        let mut changes = reads.changes();
        let shown = peers.clone();
        let follow = spawn(&**self.rt(), async move {
            while changes.next().await.is_some() {
                let now = reads.peers();
                changes = reads.changes();
                if shown.with(|was| **was != now) {
                    shown.set(Rc::new(now));
                }
            }
        });
        PluginPeers {
            peers,
            _follow: follow,
        }
    }
}

#[cfg(test)]
mod tests {
    // The cases of apps/web/tests/unit/pluginPeers.test.ts, and `pluginPeersAtom` over fake hosts.
    use std::cell::Cell;
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::board::HostItem;
    use crate::client::ClientOptions;
    use crate::testing::fixtures::{host_entry, profile, snapshot};
    use crate::testing::{FakeHost, FakeNetwork, TestRuntime};

    fn host(id: &str, connected: bool) -> Arc<huntaway_protocol::host::Host> {
        let h = host_entry(
            id,
            json!({ "name": format!("{id} host"), "connected": connected }),
        );
        Arc::new(serde_json::from_value(h).unwrap())
    }

    fn of(id: &str, name: &str, host: &str) -> HostItem<huntaway_protocol::domain::Profile> {
        HostItem {
            host_id: host.into(),
            item: Arc::new(
                serde_json::from_value(profile(json!({ "id": id, "name": name }))).unwrap(),
            ),
        }
    }

    fn board() -> Board {
        Board {
            hosts: Arc::new(vec![
                host("hub", true),
                host("laptop", true),
                host("vm", true),
                host("old", false),
            ]),
            profiles: Arc::new(vec![
                of("p1", "personal", "hub"),
                of("p2", "personal", "laptop"),
                of("w1", "work", "laptop"),
                of("p3", "personal", "old"),
            ]),
            ..Board::default()
        }
    }

    fn ids(peers: &[PluginPeer]) -> Vec<(&str, bool)> {
        peers.iter().map(|p| (p.id.as_str(), p.own)).collect()
    }

    #[test]
    fn are_the_frames_host_first_then_the_connected_hosts_the_plugin_runs_on_with_their_profiles() {
        let peers = plugin_peers(&board(), "hub", |h| h != "vm");
        assert_eq!(
            serde_json::to_value(peers).unwrap(),
            json!([
                { "id": "hub", "name": "hub host", "self": true, "profiles": [{ "id": "p1", "name": "personal" }] },
                { "id": "laptop", "name": "laptop host", "self": false, "profiles": [
                    { "id": "p2", "name": "personal" },
                    { "id": "w1", "name": "work" },
                ] },
            ])
        );
    }

    #[test]
    fn start_with_the_frames_own_host_wherever_the_board_lists_it_and_whether_or_not_its_list_is_read()
     {
        let peers = plugin_peers(&board(), "laptop", |h| h == "hub");
        assert_eq!(ids(&peers), [("laptop", true), ("hub", false)]);
        // One the board doesn't list yet goes by its id.
        let peers = plugin_peers(&Board::default(), "hub", |_| true);
        assert_eq!(
            (ids(&peers), peers[0].name.as_str()),
            (vec![("hub", true)], "hub")
        );
    }

    #[test]
    fn leave_out_hosts_that_are_offline() {
        let peers = plugin_peers(&board(), "hub", |_| true);
        assert_eq!(
            ids(&peers),
            [("hub", true), ("laptop", false), ("vm", false)]
        );
    }

    fn info(id: &str, error: Value) -> Value {
        json!({ "id": id, "name": id, "version": "1", "description": null, "nav": null, "settings": null,
            "task": false, "mcp": null, "error": error })
    }

    /// The hub's entries: itself, and `linked`.
    fn entries(linked: &[&str]) -> Value {
        let mut all = vec![host_entry(
            "hub",
            json!({ "name": "hub's machine", "local": true, "mode": "local", "url": null }),
        )];
        all.extend(linked.iter().map(|h| host_entry(h, json!({}))));
        json!(all)
    }

    #[test]
    fn follow_the_hosts_that_run_the_plugin_and_keep_the_list_while_nothing_in_it_changes() {
        let rt = TestRuntime::new();
        let hub = FakeHost::new(&rt, "hub");
        let laptop = FakeHost::new(&rt, "laptop");
        let vm = FakeHost::new(&rt, "vm");
        laptop.set_snapshot(snapshot(
            json!({ "profiles": [profile(json!({ "id": "p2", "name": "personal" }))] }),
        ));
        // The laptop runs it once `running` says so; the vm's failed to start.
        let running = Rc::new(Cell::new(false));
        let r = running.clone();
        laptop.answer("plugins.list", move |_| {
            Ok(if r.get() {
                json!([info("docs", Value::Null)])
            } else {
                json!([info("notes", Value::Null)])
            })
        });
        vm.answer("plugins.list", |_| {
            Ok(json!([info("docs", json!("it threw"))]))
        });
        // The relay URL ends in the ticket, which the fake network routes by: here the host's id.
        hub.answer("hub.hosts.openRelay", |p| {
            Ok(json!({ "ticket": p["host_id"] }))
        });
        hub.set_hosts(entries(&["laptop", "vm"]));
        let c = Client::new(
            rt.clone(),
            Rc::new(FakeNetwork(vec![hub.clone(), laptop.clone(), vm.clone()])),
            ClientOptions {
                server_url: "ws://hub/api/rpc".into(),
                token: Some("t".into()),
                http: None,
            },
        );
        rt.run();
        let held = c.plugin_peers("hub", "docs");
        // Its own host at once, before any list is read.
        assert_eq!(ids(&held.peers.get()), [("hub", true)]);
        rt.run();
        assert_eq!(ids(&held.peers.get()), [("hub", true)]);
        for h in [&laptop, &vm] {
            assert!(h.calls().iter().any(|(m, _)| m == "plugins.list"));
        }
        // Its own host's list isn't asked for.
        assert!(!hub.calls().iter().any(|(m, _)| m == "plugins.list"));

        running.set(true);
        c.invalidate("laptop", &["plugins"]);
        rt.run();
        let two = held.peers.get();
        assert_eq!(ids(&two), [("hub", true), ("laptop", false)]);
        assert_eq!(two[1].profiles[0].id, "p2");

        // A change on the board that isn't of the hosts or their profiles: the same list.
        let version = held.peers.version();
        laptop.emit(json!({ "type": "task", "task": crate::testing::fixtures::task(json!({ "title": "Changed", "updated_at": "2026-11-02T09:00:00.000Z" })) }));
        rt.run();
        assert_eq!(held.peers.version(), version);

        // A read that fails leaves what the last one said.
        laptop.answer("plugins.list", |_| {
            Err(json!({ "_tag": "Unavailable", "what": "plugins", "reason": "busy" }))
        });
        c.invalidate("laptop", &["plugins"]);
        rt.run();
        assert_eq!(held.peers.version(), version);

        // Offline, it's no host to call.
        laptop.drop_connection();
        rt.run();
        assert_eq!(ids(&held.peers.get()), [("hub", true)]);
    }
}
