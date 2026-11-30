//! Board tool calls across hosts, as the composition root wires them (apps/server/src/hosts/HostTools.ts and
//! Uplink.ts's `otherHosts`; docs/plan/08-hosts.md, Board tools across hosts; inventory 03 §2.3, 05 §9).
//!
//! - [`LinkedHosts`]: the other hosts this host's agents' calls go to (`huntaway_mcp::calls::OtherHosts`): the links
//!   connected now that it dialled or that dialled in, down by `tools.call`; then, up, the hubs it dialled in to
//!   (`tools.call` with `up`) and those holding `link.upcalls` open on it, each once, by name, leaving out a hub it links
//!   itself.
//! - [`call`] (`tools.call`) and [`take_up`]: calls from other hosts' agents, run here. Down (`up: false`): from a hub on
//!   its own connection, here only. Up: from a linked host's agent, for this board, taken only if the user lets that
//!   host's agents use it (the link's `uplink` switch), only if it came the way that host is linked, and only for a
//!   profile whose assistant runs on that host; `Off` with the reason otherwise.
//! - [`spawn_served`]: the calls the hosts this host dials pass up: `link.upcalls` held open on each dialled connection,
//!   each call taken and answered by `link.upcallResult`.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use huntaway_hosts::connections::{Connections, Task, Via};
use huntaway_hosts::hubs::Hubs;
use huntaway_hosts::uplink::{Uplink, via_client};
use huntaway_mcp::calls::{OtherHost, OtherHosts, UpCallInput};
use huntaway_protocol::host::PROTOCOL;
use huntaway_protocol::rpc::link::UpCall;
use huntaway_protocol::rpc::tools::{CallPayload, RemoteToolCall, ToolOutcome};
use huntaway_protocol::session::Session;
use huntaway_store::rows::link::LinkMode;

use crate::rpc::Server;

fn off(why: Option<String>) -> ToolOutcome {
    ToolOutcome::Off { why }
}

/// The other hosts a board tool call can go to, over the hosts area.
pub struct LinkedHosts {
    pub conns: Arc<Connections>,
    pub hubs: Arc<Hubs>,
    pub uplink: Arc<Uplink>,
}

impl LinkedHosts {
    /// The links a call goes down: one this host dialled, or one that dialled in. A link that lets this host reach it
    /// back (`reverse`, `hub`) isn't one: calls go up to a hub as before, where its `uplink` switch says whether they
    /// are taken (HE-46).
    fn tool_links(&self) -> Vec<Arc<huntaway_hosts::connections::Live>> {
        let rows = self.conns.rows();
        let order: HashMap<&str, usize> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.as_str(), i))
            .collect();
        let mut lives: Vec<_> = self
            .conns
            .connected()
            .into_iter()
            .filter(|l| matches!(l.via, Via::Dialled | Via::DialIn))
            .collect();
        lives.sort_by_key(|l| order.get(l.id.as_str()).copied().unwrap_or(usize::MAX));
        lives
    }
}

impl OtherHosts for LinkedHosts {
    fn links(&self) -> Vec<OtherHost> {
        let names: HashMap<String, String> = self
            .conns
            .rows()
            .into_iter()
            .map(|r| (r.id, r.name))
            .collect();
        self.tool_links()
            .into_iter()
            .filter(|l| l.hello.protocol == PROTOCOL)
            .map(|live| {
                let name = names
                    .get(&live.id)
                    .cloned()
                    .unwrap_or_else(|| live.hello.name.clone());
                let (client, n) = (live.client.clone(), name.clone());
                OtherHost {
                    id: live.id.clone(),
                    name,
                    call: Arc::new(move |call: RemoteToolCall| {
                        let (client, n) = (client.clone(), n.clone());
                        Box::pin(async move { via_client(&client, &n, false, call).await })
                    }),
                }
            })
            .collect()
    }

    fn hubs(&self) -> Vec<OtherHost> {
        let linked: Vec<String> = self.tool_links().iter().map(|l| l.id.clone()).collect();
        let mut out: Vec<OtherHost> = vec![];
        for hub in self.hubs.connected() {
            let id = hub.hello.host_id.clone();
            if linked.contains(&id) || out.iter().any(|o| o.id == id) {
                continue;
            }
            let (client, n) = (hub.client.clone(), hub.hello.name.clone());
            out.push(OtherHost {
                id,
                name: hub.hello.name.clone(),
                call: Arc::new(move |call: RemoteToolCall| {
                    let (client, n) = (client.clone(), n.clone());
                    Box::pin(async move { via_client(&client, &n, true, call).await })
                }),
            });
        }
        for holder in self.uplink.holders() {
            let id = holder.hello.host_id.clone();
            if linked.contains(&id) || out.iter().any(|o| o.id == id) {
                continue;
            }
            let uplink = self.uplink.clone();
            out.push(OtherHost {
                id,
                name: holder.hello.name.clone(),
                call: Arc::new(move |call: RemoteToolCall| {
                    let (uplink, holder) = (uplink.clone(), holder.clone());
                    Box::pin(async move { uplink.call_on(&holder, call).await })
                }),
            });
        }
        out.sort_by(|a, b| a.name.encode_utf16().cmp(b.name.encode_utf16()));
        out
    }
}

/// A call up from linked host `host` that came `via` that way: run as the rules allow (`Off` with why when not).
pub async fn take_up(
    server: &Server,
    host: &str,
    via: Via,
    call: RemoteToolCall,
    call_id: String,
) -> ToolOutcome {
    let host_name = &server.identity.host_name;
    let Some(link) = server.hosts.conns.row(host).filter(|l| l.uplink) else {
        return off(None);
    };
    let linked_via = if via == Via::DialIn {
        link.mode == LinkMode::Inbound
    } else {
        link.dials()
    };
    if !linked_via {
        return off(Some(format!(
            "{host_name} links {} {}, and this call came another way, so it isn't taken",
            link.name,
            if link.mode == LinkMode::Inbound {
                "as a host that dials in"
            } else {
                "itself"
            }
        )));
    }
    let profiles = server
        .db
        .read(huntaway_store::rows::profile::list)
        .unwrap_or_default();
    let placed = profiles
        .iter()
        .any(|p| p.name == call.profile && p.assistant_host.as_deref() == Some(host));
    if !placed {
        return off(Some(format!(
            "{host_name} lets {0}'s agents use its board only in the profiles whose assistant runs on {0}, and {1} isn't one; the user can pick {0} as the profile's Assistant host in Settings → Profiles there",
            link.name, call.profile
        )));
    }
    let Some(calls) = server.tool_calls() else {
        return ToolOutcome::Err {
            message: format!("{host_name} runs no board tools"),
            not_found: false,
        };
    };
    calls
        .up_call(UpCallInput {
            host: host.to_owned(),
            call_id,
            profile: call.profile,
            tool: call.tool,
            args: call.args,
            hops: call.hops.unwrap_or(0),
        })
        .await
}

/// `tools.call` from `session` on RPC connection `over`.
pub async fn call(
    server: &Server,
    payload: CallPayload,
    session: &Session,
    over: u64,
) -> ToolOutcome {
    let host_name = &server.identity.host_name;
    let remote = RemoteToolCall {
        profile: payload.profile,
        tool: payload.tool,
        args: payload.args,
        call_id: payload.call_id,
        hops: payload.hops,
    };
    if !payload.up {
        // From a hub, on its own connection: it holds this host's token.
        if session.via_link.is_none() {
            return off(Some(
                "a call down a link comes from the hub on its own connection".into(),
            ));
        }
        return match server.tool_calls() {
            Some(calls) => calls.remote(remote).await,
            None => ToolOutcome::Err {
                message: format!("{host_name} runs no board tools"),
                not_found: false,
            },
        };
    }
    // Up, from a host that dialled in: on the connection it attached on, which says which host it is.
    let live = if session.via_link.is_none() {
        server.hosts.conns.dial_in_over(over)
    } else {
        None
    };
    let Some(live) = live else {
        return off(Some(format!(
            "{host_name} takes board tool calls up only from a host connected to it, on its own connection"
        )));
    };
    let Some(call_id) = remote.call_id.clone() else {
        return ToolOutcome::Err {
            message: "a call up a link needs its call id".into(),
            not_found: false,
        };
    };
    take_up(server, &live.id, Via::DialIn, remote, call_id).await
}

/// The calls the hosts this host dials pass up: for each dialled connection, `link.upcalls` held open on it, each call
/// taken (`take_up`, `dialled`) and answered by `link.upcallResult`. A connection that comes up again is served anew.
pub fn spawn_served(server: &Arc<Server>) -> Task {
    let weak: Weak<Server> = Arc::downgrade(server);
    let mut changes = server.hosts.conns.changes();
    Task(
        tokio::spawn(async move {
            let mut serving: HashMap<String, (Arc<huntaway_hosts::connections::Live>, Task)> =
                HashMap::new();
            loop {
                {
                    let Some(server) = weak.upgrade() else { return };
                    let now: Vec<_> = server
                        .hosts
                        .conns
                        .connected()
                        .into_iter()
                        .filter(|l| l.via == Via::Dialled)
                        .collect();
                    for live in &now {
                        if serving
                            .get(&live.id)
                            .is_some_and(|(l, _)| Arc::ptr_eq(l, live))
                        {
                            continue;
                        }
                        let task = Task(
                            tokio::spawn(serve(Arc::downgrade(&server), live.clone()))
                                .abort_handle(),
                        );
                        serving.insert(live.id.clone(), (live.clone(), task));
                    }
                    serving.retain(|id, _| now.iter().any(|l| l.id == *id));
                }
                if changes.changed().await.is_err() {
                    return;
                }
            }
        })
        .abort_handle(),
    )
}

/// Takes `live`'s calls until its connection ends.
async fn serve(server: Weak<Server>, live: Arc<huntaway_hosts::connections::Live>) {
    let mine = {
        let Some(s) = server.upgrade() else { return };
        (s.hosts.conns.parts.hello)()
    };
    let mut calls = match live.client.stream("link.upcalls", &mine).await {
        Ok(calls) => calls,
        Err(e) => {
            tracing::debug!(
                module = "hosts",
                "host {} passes no board tool calls up: {e}",
                live.hello.name
            );
            return;
        }
    };
    while let Some(next) = calls.next().await {
        let Ok(value) = next else { break };
        let Ok(up) = serde_json::from_value::<UpCall>(value) else {
            continue;
        };
        let (server, live) = (server.clone(), live.clone());
        tokio::spawn(async move {
            let Some(s) = server.upgrade() else { return };
            let id = up.id;
            let call_id = up.call_id.clone();
            let remote = RemoteToolCall {
                profile: up.profile,
                tool: up.tool,
                args: up.args,
                call_id: Some(up.call_id),
                hops: up.hops,
            };
            let outcome = take_up(&s, &live.id, Via::Dialled, remote, call_id).await;
            drop(s);
            let _: Result<serde_json::Value, _> = live
                .client
                .call(
                    "link.upcallResult",
                    &serde_json::json!({ "id": id, "outcome": outcome }),
                )
                .await;
        });
    }
    tracing::debug!(
        module = "hosts",
        "host {} passes no more board tool calls up",
        live.hello.name
    );
}
