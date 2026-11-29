//! The mesh (apps/server/src/hosts/Mesh.ts; HE-46; docs/plan/08-hosts.md, The mesh): every host a neighbour reaches is
//! on this host's directory too, and reached through that neighbour. Each connected neighbour in the mesh has its
//! directory watched (`hub.hosts.watch`); a host it lists that this one doesn't link itself is taken with the route to
//! it, the neighbour first. A path vector: an entry whose route already passes through this host is left out, so no
//! route loops back, and a host that goes away leaves every directory as its neighbours' do, with no counting up. Of two
//! routes to one host the shorter is taken.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use huntaway_protocol::host::Host;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::connections::{Connections, Live, Task, meshes, shared_with};

/// Hosts further than this are left out: a mesh of a few machines never needs them.
pub const MAX_HOPS: usize = 8;

/// How long a neighbour's directory waits before it is watched again after its stream ended.
const REWATCH: Duration = Duration::from_secs(1);

/// A host the mesh reaches, as the directory shows it: the TypeScript's `meshEntries` object, in its order (`role`
/// last).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeshHost {
    pub id: String,
    pub name: String,
    pub local: bool,
    pub connected: bool,
    pub mode: String,
    pub agents: Option<bool>,
    pub url: Option<String>,
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub capabilities: Vec<String>,
    pub commit: Option<String>,
    pub updates_from: Option<String>,
    pub last_seen: Option<String>,
    pub last_message_at: Option<String>,
    pub uplink: bool,
    pub through: Option<String>,
    pub route: Vec<String>,
    pub status: String,
    pub status_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

/// An entry of the directory: this host or a link (`Host`), or a host the mesh reaches.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Listed {
    Host(Host),
    Mesh(MeshHost),
}

impl Listed {
    pub fn id(&self) -> &str {
        match self {
            Listed::Host(h) => &h.id,
            Listed::Mesh(m) => &m.id,
        }
    }

    pub fn connected(&self) -> bool {
        match self {
            Listed::Host(h) => h.connected,
            Listed::Mesh(m) => m.connected,
        }
    }
}

/// The hosts the neighbours' directories reach that this host (`me`) doesn't link itself (`linked`), each with its
/// route (the neighbour first), by name: connected ones only, and none whose route comes back through this host.
pub fn mesh_entries(
    me: &str,
    linked: &HashSet<String>,
    lists: &[(String, Vec<Host>)],
    names: &HashMap<String, String>,
) -> Vec<MeshHost> {
    let mut best: Vec<MeshHost> = vec![];
    for (via, hosts) in lists {
        for h in hosts {
            if h.local || !h.connected || h.id == me || linked.contains(&h.id) || h.id == *via {
                continue;
            }
            let mut route = vec![via.clone()];
            route.extend(h.route.clone().unwrap_or_default());
            if route.iter().any(|r| r == me || *r == h.id) || route.len() > MAX_HOPS {
                continue;
            }
            let had = best.iter().position(|b| b.id == h.id);
            if let Some(i) = had
                && best[i].route.len() <= route.len()
            {
                continue;
            }
            let entry = MeshHost {
                id: h.id.clone(),
                name: h.name.clone(),
                local: false,
                connected: true,
                mode: "mesh".into(),
                agents: h.agents,
                url: h.url.clone(),
                version: h.version.clone(),
                protocol: h.protocol,
                capabilities: h.capabilities.clone(),
                commit: h.commit.clone(),
                updates_from: h.updates_from.clone(),
                last_seen: None,
                last_message_at: h.last_message_at.clone(),
                uplink: false,
                through: Some(via.clone()),
                route,
                status: "connected".into(),
                status_reason: names.get(via).map(|n| format!("through {n}")),
                role: h.role.clone(),
            };
            match had {
                Some(i) => best[i] = entry,
                None => best.push(entry),
            }
        }
    }
    // By name, as the TypeScript's `toSorted` with `<` (UTF-16 order; equal names keep their order).
    best.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
    best
}

pub struct Mesh {
    conns: Arc<Connections>,
    /// Each neighbour's directory, by its link id.
    lists: watch::Sender<HashMap<String, Vec<Host>>>,
    watching: Mutex<HashMap<String, (Arc<Live>, Task)>>,
    me: Weak<Mesh>,
}

impl Mesh {
    pub fn new(conns: Arc<Connections>) -> Arc<Mesh> {
        Arc::new_cyclic(|me| Mesh {
            conns,
            lists: watch::channel(HashMap::new()).0,
            watching: Mutex::default(),
            me: me.clone(),
        })
    }

    /// The hosts reached through a neighbour, as the directory shows them.
    pub fn entries(&self) -> Vec<MeshHost> {
        let rows = self.conns.rows();
        let linked: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
        let names: HashMap<String, String> = rows
            .iter()
            .map(|r| (r.id.clone(), r.name.clone()))
            .collect();
        let mut lists: Vec<(String, Vec<Host>)> = self
            .lists
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // The neighbours in the order they came, as the TypeScript's map keeps them: by id here, so it is stable.
        lists.sort_by(|a, b| a.0.cmp(&b.0));
        mesh_entries(&self.conns.parts.host_id, &linked, &lists, &names)
    }

    /// The neighbours' directories changed.
    pub fn changes(&self) -> watch::Receiver<HashMap<String, Vec<Host>>> {
        self.lists.subscribe()
    }

    /// The neighbour `host` is reached through, if the mesh reaches it.
    pub fn through(&self, host: &str) -> Option<String> {
        self.entries()
            .into_iter()
            .find(|h| h.id == host)
            .and_then(|h| h.through)
    }

    fn forget(&self, id: &str) {
        self.lists.send_if_modified(|all| all.remove(id).is_some());
    }

    /// `live`'s directory, kept until its connection goes; watched again a second after its stream ends.
    async fn watch(me: Weak<Mesh>, live: Arc<Live>) {
        loop {
            match live
                .client
                .stream("hub.hosts.watch", &serde_json::Value::Null)
                .await
            {
                Ok(mut lists) => {
                    while let Some(Ok(value)) = lists.next().await {
                        let Ok(hosts) = serde_json::from_value::<Vec<Host>>(value) else {
                            continue;
                        };
                        // A list like the one held changes nothing: the neighbour sends its list again whenever this
                        // host's changes, so a list taken as new every time would have the two send theirs back and
                        // forth for ever.
                        let Some(mesh) = me.upgrade() else { return };
                        mesh.lists.send_if_modified(|all| {
                            if all.get(&live.id) == Some(&hosts) {
                                return false;
                            }
                            all.insert(live.id.clone(), hosts);
                            true
                        });
                    }
                }
                Err(e) => tracing::debug!(
                    module = "hosts",
                    "mesh: {}'s directory: {e}",
                    live.hello.name
                ),
            }
            let Some(mesh) = me.upgrade() else { return };
            mesh.forget(&live.id);
            drop(mesh);
            tokio::time::sleep(REWATCH).await;
        }
    }

    /// The neighbours watched now: the connected ones in the mesh this host shares with.
    fn sync(&self) {
        let rows: HashMap<String, _> = self
            .conns
            .rows()
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let now: Vec<Arc<Live>> = self
            .conns
            .connected()
            .into_iter()
            .filter(|l| meshes(&l.hello) && shared_with(l.via, rows.get(&l.id)))
            .collect();
        let gone: Vec<String> = {
            let mut watching = self.watching.lock().unwrap_or_else(|e| e.into_inner());
            for live in &now {
                if watching
                    .get(&live.id)
                    .is_some_and(|(w, _)| Arc::ptr_eq(w, live))
                {
                    continue;
                }
                let task =
                    Task(tokio::spawn(Mesh::watch(self.me.clone(), live.clone())).abort_handle());
                watching.insert(live.id.clone(), (live.clone(), task));
            }
            let gone: Vec<String> = watching
                .keys()
                .filter(|id| !now.iter().any(|l| l.id == **id))
                .cloned()
                .collect();
            for id in &gone {
                watching.remove(id);
            }
            gone
        };
        for id in gone {
            self.forget(&id);
        }
    }

    /// Follows the links: a neighbour's directory is watched while it is connected. Ends when the handle is dropped.
    pub fn spawn(self: &Arc<Self>) -> Task {
        let me = Arc::downgrade(self);
        let mut changes = self.conns.changes();
        Task(
            tokio::spawn(async move {
                loop {
                    {
                        let Some(me) = me.upgrade() else { return };
                        me.sync();
                    }
                    if changes.changed().await.is_err() {
                        return;
                    }
                }
            })
            .abort_handle(),
        )
    }
}

impl Drop for Mesh {
    fn drop(&mut self) {
        self.watching
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str) -> Host {
        Host {
            id: id.into(),
            name: id.to_uppercase(),
            local: false,
            connected: true,
            mode: "outbound".into(),
            agents: Some(true),
            url: None,
            version: Some("1.0.0".into()),
            protocol: Some(1),
            capabilities: vec![],
            commit: None,
            updates_from: None,
            last_seen: None,
            last_message_at: None,
            uplink: false,
            mesh: None,
            through: None,
            route: None,
            role: None,
            status: None,
            status_reason: None,
        }
    }

    fn mesh_host(id: &str, through: &str, route: &[&str]) -> Host {
        Host {
            mode: "mesh".into(),
            through: Some(Some(through.into())),
            route: Some(route.iter().map(|s| s.to_string()).collect()),
            ..host(id)
        }
    }

    fn ids(hosts: &[MeshHost]) -> Vec<(String, Option<String>, Vec<String>)> {
        hosts
            .iter()
            .map(|h| (h.id.clone(), h.through.clone(), h.route.clone()))
            .collect()
    }

    fn set(of: &[&str]) -> HashSet<String> {
        of.iter().map(|s| s.to_string()).collect()
    }

    // Mesh.test.ts's cases.
    #[test]
    fn takes_what_a_neighbour_reaches_through_it_but_not_itself_its_links_or_the_neighbour() {
        let names = HashMap::from([("b".to_owned(), "Bee".to_owned())]);
        let got = mesh_entries(
            "me",
            &set(&["b"]),
            &[(
                "b".into(),
                vec![
                    Host {
                        local: true,
                        ..host("b")
                    },
                    Host {
                        mode: "reverse".into(),
                        ..host("me")
                    },
                    host("c"),
                    host("x"),
                ],
            )],
            &names,
        );
        assert_eq!(
            ids(&got),
            vec![
                ("c".into(), Some("b".into()), vec!["b".into()]),
                ("x".into(), Some("b".into()), vec!["b".into()]),
            ]
        );
        let c = &got[0];
        assert_eq!(
            (
                c.mode.as_str(),
                c.status.as_str(),
                c.status_reason.as_deref(),
                c.uplink
            ),
            ("mesh", "connected", Some("through Bee"), false)
        );
        // Written in the TypeScript's order, `role` last.
        let text = serde_json::to_string(&MeshHost {
            role: Some("projects".into()),
            ..c.clone()
        })
        .unwrap();
        assert!(text.contains(r#""uplink":false,"through":"b","route":["b"],"status":"connected","status_reason":"through Bee","role":"projects"}"#));
    }

    #[test]
    fn leaves_out_a_linked_host_one_away_and_a_route_back_through_this_host() {
        let got = mesh_entries(
            "me",
            &set(&["b", "c"]),
            &[(
                "b".into(),
                vec![
                    host("c"),
                    Host {
                        connected: false,
                        ..host("d")
                    },
                    mesh_host("e", "me", &["me"]),
                ],
            )],
            &HashMap::new(),
        );
        assert!(got.is_empty());
    }

    #[test]
    fn takes_the_shorter_of_two_routes_and_none_longer_than_the_limit() {
        let far: Vec<String> = (0..MAX_HOPS).map(|i| format!("h{i}")).collect();
        let far: Vec<&str> = far.iter().map(String::as_str).collect();
        let got = mesh_entries(
            "me",
            &set(&["b", "c"]),
            &[
                (
                    "b".into(),
                    vec![mesh_host("d", "x", &["x", "y"]), mesh_host("z", "h0", &far)],
                ),
                ("c".into(), vec![mesh_host("d", "y", &["y"])]),
            ],
            &HashMap::new(),
        );
        assert_eq!(
            ids(&got),
            vec![("d".into(), Some("c".into()), vec!["c".into(), "y".into()])]
        );
    }
}
