//! The directory of hosts and the links it keeps (apps/server/src/hosts/Links.ts; docs/plan/08-hosts.md; inventory 05
//! §2.2): this host and every linked one with its live state, linking by URL and token, renaming, the uplink and Mesh
//! switches, forgetting, linking over SSH, and what a host needs to dial in, with the hosts the neighbours' directories
//! reach (`Mesh`) after the links. Nothing about a linked host is stored but its `links` row.

use std::sync::Arc;
use std::time::Duration;

use huntaway_protocol::contracts::{LinkHello, LinkStatus};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::host::{Host, HostInfo};
use huntaway_protocol::rpc::hub::JoinInfo;
use huntaway_store::columns::now_timestamp;
use huntaway_store::rows::link::{self as repo, LinkMode, LinkRow, NewLink};
use tokio::sync::mpsc;

use crate::connections::{Connections, LinkView, Task, Via};
use crate::mesh::{Listed, Mesh};
use crate::ssh::check_target;

/// A link made over SSH (`hub.hosts.addSsh`'s answer).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SshAdded {
    pub id: String,
    pub name: String,
    pub started: Option<bool>,
}

/// How long this host waits for a host it is asked to link to say who it is.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// A link as the directory shows it: its row, and what the live connection says (never its token or SSH details).
pub fn link_entry(row: &LinkRow, view: Option<&LinkView>) -> Host {
    let hello = view.and_then(|v| v.hello.as_ref());
    let live =
        view.is_some_and(|v| matches!(v.status, LinkStatus::Connected | LinkStatus::NeedsUpdate));
    let via = view.and_then(|v| v.via);
    let mode = match (live, via) {
        (true, Some(Via::DialIn)) => "inbound".to_owned(),
        (true, Some(Via::Reverse)) => "reverse".to_owned(),
        _ => row.mode.as_str().to_owned(),
    };
    let status = match view {
        Some(v) => v.status,
        None if row.dials() => LinkStatus::Connecting,
        None => LinkStatus::Offline,
    };
    Host {
        id: row.id.clone(),
        name: row.name.clone(),
        local: false,
        connected: view.is_some_and(|v| v.status == LinkStatus::Connected),
        mode,
        agents: if live { hello.map(|h| h.agents) } else { None },
        url: match &row.ssh {
            Some(ssh) => Some(format!("ssh://{}", ssh.target)),
            None => row.url.clone(),
        },
        version: if live {
            hello.map(|h| h.version.clone())
        } else {
            None
        },
        protocol: if live {
            hello.map(|h| h.protocol)
        } else {
            None
        },
        capabilities: if live {
            hello.map(|h| h.capabilities.clone()).unwrap_or_default()
        } else {
            vec![]
        },
        commit: if live {
            hello.and_then(|h| h.commit.clone())
        } else {
            None
        },
        updates_from: if live {
            hello.and_then(|h| h.updates_from.map(|u| u.as_str().to_owned()))
        } else {
            None
        },
        last_seen: row.last_seen.clone(),
        last_message_at: if live {
            view.and_then(|v| v.last_message_at.clone())
        } else {
            None
        },
        uplink: row.uplink,
        // The switch is for links whose other end this host lets in: one it dials, or one that dials in.
        mesh: matches!(
            row.mode,
            LinkMode::Outbound | LinkMode::Ssh | LinkMode::Inbound
        )
        .then_some(row.mesh),
        through: None,
        route: None,
        role: if live {
            hello.and_then(|h| h.role.map(|r| r.as_str().to_owned()))
        } else {
            None
        },
        status: Some(status.as_str().to_owned()),
        status_reason: Some(view.and_then(|v| v.reason.clone())),
    }
}

/// What this host says of itself in `link.hello`.
pub fn hello_of(info: &HostInfo) -> LinkHello {
    LinkHello {
        host_id: info.host_id.clone(),
        name: info.host_name.clone(),
        protocol: info.protocol,
        version: info.version.clone(),
        capabilities: info.capabilities.clone(),
        commit: info.commit.clone(),
        agents: info.agents,
        updates_from: info
            .updates_from
            .as_deref()
            .and_then(|u| serde_json::from_value(serde_json::Value::String(u.into())).ok()),
        role: info
            .role
            .as_deref()
            .and_then(|r| serde_json::from_value(serde_json::Value::String(r.into())).ok()),
    }
}

/// What `hub.hosts.update` changes.
#[derive(Debug, Default, Clone)]
pub struct Change {
    pub name: Option<String>,
    pub uplink: Option<bool>,
    pub mesh: Option<bool>,
}

pub struct Links {
    pub conns: Arc<Connections>,
    pub mesh: Arc<Mesh>,
    /// This host's own entry now.
    local: Arc<dyn Fn() -> Host + Send + Sync>,
    /// `profiles_changed` after forgetting a link some profile's assistant ran on (`AgentConfigs.emitChanged`), in
    /// the transaction that forgot it.
    profiles_changed: Arc<dyn Fn(&mut huntaway_platform::db::Tx<'_>) + Send + Sync>,
}

impl Links {
    pub fn new(
        conns: Arc<Connections>,
        mesh: Arc<Mesh>,
        local: Arc<dyn Fn() -> Host + Send + Sync>,
        profiles_changed: Arc<dyn Fn(&mut huntaway_platform::db::Tx<'_>) + Send + Sync>,
    ) -> Links {
        Links {
            conns,
            mesh,
            local,
            profiles_changed,
        }
    }

    /// This host and every link, with their live state, then the hosts the mesh reaches.
    pub fn list(&self) -> Vec<Listed> {
        let views = self.conns.views();
        let mut out = vec![Listed::Host((self.local)())];
        out.extend(
            self.conns
                .rows()
                .iter()
                .map(|row| Listed::Host(link_entry(row, views.get(&row.id)))),
        );
        out.extend(self.mesh.entries().into_iter().map(Listed::Mesh));
        out
    }

    /// The list now, then again on every change that makes it differ from the one before (the neighbours watching it
    /// would otherwise take each as news). Ends when the receiver goes.
    pub fn watch(self: &Arc<Self>) -> (mpsc::Receiver<Vec<Listed>>, Task) {
        let (tx, rx) = mpsc::channel(1);
        let me = self.clone();
        let task = tokio::spawn(async move {
            let mut changes = me.conns.changes();
            let mut meshed = me.mesh.changes();
            let mut last = me.list();
            if tx.send(last.clone()).await.is_err() {
                return;
            }
            loop {
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return },
                    changed = meshed.changed() => if changed.is_err() { return },
                    _ = tx.closed() => return,
                }
                let now = me.list();
                if now != last {
                    last = now.clone();
                    if tx.send(now).await.is_err() {
                        return;
                    }
                }
            }
        });
        (rx, Task(task.abort_handle()))
    }

    /// Links a host this one can reach at `url` with its board token: it must say who it is first.
    pub async fn add(&self, given: &str, token_given: &str) -> Result<Host, RpcError> {
        let url = given.trim().trim_end_matches('/').to_owned();
        let token = token_given.trim();
        let scheme = url
            .strip_prefix("http://")
            .or_else(|| url.strip_prefix("https://"));
        if !scheme.is_some_and(|rest| {
            rest.chars()
                .next()
                .is_some_and(|c| c != '/' && !c.is_whitespace())
        }) {
            return Err(RpcError::invalid(
                "url",
                "enter the host's URL, as http(s)://host:port",
            ));
        }
        if token.is_empty() {
            return Err(RpcError::invalid("token", "enter the host's board token"));
        }
        let info = probe(&url, token).await?;
        if info.host_id == self.conns.parts.host_id {
            return Err(RpcError::invalid("url", "that's this host"));
        }
        let now = now_timestamp();
        let id = info.host_id.clone();
        let _ = self.conns.parts.db.tx(|tx| {
            repo::upsert(
                tx,
                &NewLink {
                    id: &id,
                    name: &info.host_name,
                    mode: LinkMode::Outbound,
                    url: Some(&url),
                    token: Some(token),
                    ssh: None,
                    now: &now,
                },
            )
        });
        let row = self.conns.row(&id);
        if let Some(row) = &row {
            self.conns.start(row.clone());
        }
        self.conns.touch();
        let row = row.unwrap_or(LinkRow {
            id: id.clone(),
            name: info.host_name.clone(),
            mode: LinkMode::Outbound,
            url: Some(url.clone()),
            token: Some(token.to_owned()),
            ssh: None,
            uplink: false,
            mesh: true,
            last_seen: None,
            created_at: now,
        });
        Ok(link_entry(&row, None))
    }

    /// Renames a link, switches its uplink or (for one it dials or one that dials in) its Mesh switch.
    pub fn update(&self, id: &str, change: &Change) -> Result<(), RpcError> {
        let Some(row) = self.conns.row(id) else {
            return Err(RpcError::not_found("host", id));
        };
        let name = change.name.as_deref().map(str::trim).unwrap_or("");
        let db = &self.conns.parts.db;
        if !name.is_empty() {
            let _ = db.tx(|tx| repo::rename(tx, id, name));
        }
        if let Some(uplink) = change.uplink {
            let _ = db.tx(|tx| repo::set_uplink(tx, id, uplink));
        }
        if let Some(mesh) = change.mesh
            && mesh != row.mesh
            && matches!(
                row.mode,
                LinkMode::Outbound | LinkMode::Ssh | LinkMode::Inbound
            )
        {
            let _ = db.tx(|tx| repo::set_mesh(tx, id, mesh));
            // Taken as the link connects: one this host dials is dialled again, one that dials in is dropped and dials
            // again.
            if row.mode == LinkMode::Inbound {
                if self.conns.live(id).is_ok() {
                    self.conns.stop(id);
                }
            } else if let Some(now) = self.conns.row(id) {
                self.conns.start(now);
            }
        }
        self.conns.touch();
        Ok(())
    }

    /// Forgets a link; profiles whose assistant ran there have it here again. Its data stays on that host.
    pub fn remove(&self, id: &str) {
        // A host that dials in has no loop of this host's: its connection is ended here too, or it would go on.
        self.conns.stop(id);
        let changed = self.profiles_changed.clone();
        let _ = self.conns.parts.db.tx(|tx| -> huntaway_store::Result<()> {
            if repo::delete(tx, id)? > 0 {
                changed(tx);
            }
            Ok(())
        });
        self.conns.touch();
    }

    /// The hub's SSH public key, for the target's `authorized_keys`.
    pub async fn ssh_key(&self) -> Result<String, RpcError> {
        match &self.conns.parts.ssh {
            Some(ssh) => ssh.public_key().await,
            None => Err(RpcError::Unavailable {
                what: "ssh".into(),
                reason: "this host doesn't reach hosts over SSH".into(),
            }),
        }
    }

    /// Links a host over SSH: its forced command says who it is and gives its token.
    pub async fn add_ssh(
        &self,
        given: &str,
        ssh_port: i64,
        remote_port: i64,
    ) -> Result<SshAdded, RpcError> {
        let target = check_target(given)?;
        let valid = |p: i64| (1..=65535).contains(&p);
        if !valid(ssh_port) || !valid(remote_port) {
            return Err(RpcError::invalid("ssh_port", "ports are 1 to 65535"));
        }
        let Some(ssh) = &self.conns.parts.ssh else {
            return Err(RpcError::Unavailable {
                what: "ssh".into(),
                reason: "this host doesn't reach hosts over SSH".into(),
            });
        };
        let t = huntaway_store::rows::link::SshTarget {
            target,
            ssh_port,
            remote_port,
        };
        let details = ssh.details(&t, true).await?;
        if details.info.host_id == self.conns.parts.host_id {
            return Err(RpcError::invalid("target", "that's this host"));
        }
        let id = details.info.host_id.clone();
        let now = now_timestamp();
        let _ = self.conns.parts.db.tx(|tx| {
            repo::upsert(
                tx,
                &NewLink {
                    id: &id,
                    name: &details.info.host_name,
                    mode: LinkMode::Ssh,
                    url: None,
                    token: Some(&details.token),
                    ssh: Some(&t),
                    now: &now,
                },
            )
        });
        if let Some(row) = self.conns.row(&id) {
            self.conns.start(row);
        }
        self.conns.touch();
        Ok(SshAdded {
            id,
            name: details.info.host_name,
            started: details.started,
        })
    }

    /// What a host needs to dial in to this hub, which the browser reaches at `url`.
    pub fn join(&self, url: &str) -> JoinInfo {
        let hub = &self.conns.parts.hub_token;
        JoinInfo {
            hub_token: hub.clone(),
            host_token: self.conns.parts.token.clone(),
            command: format!(
                "huntaway serve --hub {} --hub-token {hub}",
                url.trim().trim_end_matches('/')
            ),
        }
    }

    /// Answers a peer's `link.hello` with this host's.
    pub fn hello(&self, theirs: &LinkHello) -> Result<LinkHello, RpcError> {
        if theirs.host_id == self.conns.parts.host_id {
            return Err(RpcError::LinkRefused {
                reason: "that's this host".into(),
            });
        }
        Ok((self.conns.parts.hello)())
    }
}

/// Asks `url` who it is, with `token`: its `host.info` over HTTP, as `RpcClient.layerProtocolHttp` asks it.
pub async fn probe(url: &str, token: &str) -> Result<HostInfo, RpcError> {
    let line = serde_json::json!({
        "_tag": "Request",
        "id": "0",
        "tag": "host.info",
        "payload": null,
        "headers": [["authorization", format!("Bearer {token}")]],
    })
    .to_string()
        + "\n";
    let unreachable = |why: String| RpcError::invalid("url", format!("can't reach {url}: {why}"));
    let ask = async {
        let client = reqwest::Client::new();
        let response = client
            .post(format!("{url}/api/rpc"))
            .header("content-type", "application/ndjson")
            .body(line)
            .send()
            .await
            .map_err(|e| unreachable(format!("Transport error (POST {url}/api/rpc): {e}")))?;
        let text = response
            .text()
            .await
            .map_err(|e| unreachable(e.to_string()))?;
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(message) = serde_json::from_str::<huntaway_protocol::envelope::FromServer>(l)
            else {
                continue;
            };
            let huntaway_protocol::envelope::FromServer::Exit { exit, .. } = message else {
                continue;
            };
            return match exit {
                huntaway_protocol::envelope::Exit::Success { value } => {
                    serde_json::from_value(value.unwrap_or_default())
                        .map_err(|e| unreachable(e.to_string()))
                }
                huntaway_protocol::envelope::Exit::Failure { cause } => {
                    let tag = cause.iter().find_map(|c| match c {
                        huntaway_protocol::envelope::Cause::Fail { error } => error
                            .get("_tag")
                            .and_then(|t| t.as_str())
                            .map(str::to_owned),
                        _ => None,
                    });
                    Err(match tag.as_deref() {
                        Some("Unauthorized") | Some("Forbidden") => {
                            RpcError::invalid("token", format!("{url} refused the token"))
                        }
                        _ => unreachable("it failed".into()),
                    })
                }
            };
        }
        Err(unreachable("no answer".into()))
    };
    tokio::time::timeout(PROBE_TIMEOUT, ask)
        .await
        .unwrap_or_else(|_| {
            Err(RpcError::invalid(
                "url",
                format!("{url} didn't answer in time"),
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_protocol::contracts::LinkStatus;

    fn row(mode: LinkMode) -> LinkRow {
        LinkRow {
            id: "h1".into(),
            name: "one".into(),
            mode,
            url: Some("http://x:1".into()),
            token: Some("t".into()),
            ssh: None,
            uplink: true,
            mesh: true,
            last_seen: Some("2026-01-01T00:00:00.000Z".into()),
            created_at: "2026-01-01T00:00:00.000Z".into(),
        }
    }

    #[test]
    fn a_link_before_it_is_heard_from() {
        let dialled = link_entry(&row(LinkMode::Outbound), None);
        assert_eq!(dialled.status.as_deref(), Some("connecting"));
        assert_eq!(dialled.mesh, Some(true));
        assert!(!dialled.connected);
        assert_eq!(dialled.status_reason, Some(None));
        let reverse = link_entry(&row(LinkMode::Reverse), None);
        assert_eq!(reverse.status.as_deref(), Some("offline"));
        assert_eq!(reverse.mesh, None);
    }

    #[test]
    fn a_live_dial_in_shows_as_inbound_with_what_it_said() {
        let view = LinkView {
            status: LinkStatus::Connected,
            reason: None,
            hello: Some(LinkHello {
                host_id: "h1".into(),
                name: "one".into(),
                protocol: 1,
                version: "0.1".into(),
                capabilities: vec!["mesh".into()],
                commit: None,
                agents: true,
                updates_from: None,
                role: None,
            }),
            last_message_at: Some("now".into()),
            via: Some(Via::DialIn),
        };
        let e = link_entry(&row(LinkMode::Outbound), Some(&view));
        assert_eq!(e.mode, "inbound");
        assert!(e.connected);
        assert_eq!(e.version.as_deref(), Some("0.1"));
        assert_eq!(e.last_message_at.as_deref(), Some("now"));
        assert_eq!(e.status.as_deref(), Some("connected"));
    }
}
