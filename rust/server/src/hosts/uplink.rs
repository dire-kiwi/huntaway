//! Calls of the board's tools between hosts: down a link to a host, and up it to a hub, which takes them only from hosts
//! the user lets use its board.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::{mpsc, oneshot};

use super::connections::{self, Live, Via, attached_over};
use super::peer::{self, Peer};
use super::{link_refused, repo};
use crate::app::App;
use crate::contract::types::{HostMode, LinkHello, PROTOCOL, RemoteToolCall, ToolOutcome, ToolsCallPayload, UpCall, UpCallResult};
use crate::error::Res;
use crate::mcp::calls::{self, From};
use crate::platform::lock::held;
use crate::rpc::session::Kind;
use crate::rpc::{Answer, Session, stream};
use crate::{debug, info, profiles};

const CALL_LIMIT: Duration = Duration::from_secs(300);

/// Another host, linked to this one or its hub.
#[derive(Clone)]
pub struct Other {
    pub id: String,
    pub name: String,
    way: Way,
}
#[derive(Clone)]
enum Way {
    Down(Arc<Live>),
    /// A hub this host dialled in to.
    Up(Peer),
    /// A hub that links this host, and takes calls over that connection.
    Held(Holder),
}

/// A hub that takes this host's calls.
#[derive(Clone)]
pub struct Holder {
    hello: LinkHello,
    calls: mpsc::UnboundedSender<UpCall>,
    waiting: Arc<Mutex<HashMap<i64, oneshot::Sender<ToolOutcome>>>>,
}

fn err(message: String) -> ToolOutcome {
    ToolOutcome::Err { message, not_found: false }
}
fn off(why: Option<String>) -> ToolOutcome {
    ToolOutcome::Off { why }
}
/// A call that changes something may have, though nobody heard.
fn maybe(what: &str, tool: &str) -> ToolOutcome {
    err(format!("{what}: this {tool} call may or may not have taken effect there. Check (with get_task or list_tasks, say) before you call it again."))
}

/// The hosts linked to this one.
pub fn links(app: &App) -> Vec<Other> {
    let names: HashMap<String, String> = app.read(|t| repo::list(t)).unwrap_or_default().into_iter().map(|l| (l.id, l.name)).collect();
    let other = |live: Arc<Live>| Other { id: live.id.clone(), name: names.get(&live.id).unwrap_or(&live.hello.name).clone(), way: Way::Down(live) };
    reached(app).filter(|l| l.hello.protocol == PROTOCOL).map(other).collect()
}
fn reached(app: &App) -> impl Iterator<Item = Arc<Live>> + use<> {
    connections::connected(app).into_iter().filter(|l| matches!(l.via, Via::Dialled | Via::DialIn))
}
/// Those this one is linked to.
pub fn hubs(app: &App) -> Vec<Other> {
    let mut all: BTreeMap<String, Other> = BTreeMap::new();
    let dialled = held(&app.hosts.hubs).values().map(|h| (h.hello.clone(), Way::Up(h.peer.clone()))).collect::<Vec<_>>();
    let holding = held(&app.hosts.holders).values().map(|h| (h.hello.clone(), Way::Held(h.clone()))).collect::<Vec<_>>();
    for (hello, way) in dialled.into_iter().chain(holding) {
        all.entry(hello.host_id.clone()).or_insert(Other { id: hello.host_id, name: hello.name, way });
    }
    for live in reached(app) {
        all.remove(&live.id);
    }
    let mut all: Vec<Other> = all.into_values().collect();
    all.sort_by(|a, b| a.name.cmp(&b.name));
    all
}

async fn over(peer: Res<Peer>, name: &str, call: RemoteToolCall, up: bool) -> ToolOutcome {
    let tool = call.tool.clone();
    let RemoteToolCall { profile, tool: name_of_it, args, call_id, hops, unlimited_hops } = call;
    let asked = ToolsCallPayload { profile, tool: name_of_it, args, call_id, hops, unlimited_hops, up };
    let answer = async { peer?.call::<ToolOutcome>("tools.call", asked).await };
    match tokio::time::timeout(CALL_LIMIT, answer).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) if up => maybe(&format!("lost the link to {name} before it answered"), &tool),
        Ok(Err(e)) => err(format!("couldn't reach {name} ({}), so this {tool} call wasn't run there", peer::tag(&e))),
        Err(_) if up => maybe(&format!("{name} didn't answer in time"), &tool),
        Err(_) => err(format!("{name} didn't answer in time")),
    }
}
impl Holder {
    async fn call(&self, app: &App, call: RemoteToolCall) -> ToolOutcome {
        let (name, tool) = (&self.hello.name, call.tool.clone());
        let id = app.hosts.up_calls.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, answer) = oneshot::channel();
        held(&self.waiting).insert(id, sender);
        let RemoteToolCall { profile, tool: name_of_it, args, call_id, hops, unlimited_hops } = call;
        let call_id = call_id.unwrap_or_else(|| id.to_string());
        let sent = self.calls.send(UpCall { id, profile, tool: name_of_it, args, call_id, hops, unlimited_hops }).is_ok();
        let answer = if sent { Some(tokio::time::timeout(CALL_LIMIT, answer).await) } else { None };
        held(&self.waiting).remove(&id);
        match answer {
            None => err(format!("lost the link to {name}, so this {tool} call wasn't sent there")),
            Some(Err(_)) => maybe(&format!("{name} didn't answer in time"), &tool),
            Some(Ok(Err(_))) => maybe(&format!("lost the link to {name} before it answered"), &tool),
            Some(Ok(Ok(outcome))) => outcome,
        }
    }
}
/// Runs a call of a board tool on another host.
pub async fn call_tool(app: &App, other: &Other, call: RemoteToolCall) -> ToolOutcome {
    match &other.way {
        Way::Down(live) => over(live.peer(app).await, &other.name, call, false).await,
        Way::Up(peer) => over(Ok(peer.clone()), &other.name, call, true).await,
        Way::Held(holder) => holder.call(app, call).await,
    }
}

/// `link.upcalls`: a hub that takes this host's calls, over its own connection.
pub fn offer(app: &App, hello: LinkHello, session: &Session) -> Res<Answer> {
    if session.kind != Kind::Link || session.via_link.as_ref() != Some(&hello.host_id) {
        return Err(link_refused("board tool calls go up only to a hub on its own connection"));
    }
    if hello.host_id == app.identity.host_id {
        return Err(link_refused("that's this host"));
    }
    let (calls, mut asked) = mpsc::unbounded_channel();
    let holder = Holder { hello, calls, waiting: Arc::default() };
    let id = holder.hello.host_id.clone();
    if let Some(before) = held(&app.hosts.holders).insert(id, holder.clone()) {
        held(&before.waiting).clear();
    }
    info!("links", "hub {} takes this host's board tool calls", holder.hello.name);
    let here = Holding { app: app.clone(), holder };
    Ok(stream(move |sender| async move {
        let _here = here;
        while let Some(call) = asked.recv().await {
            if sender.send(Ok(json!(call))).await.is_err() {
                return;
            }
        }
    }))
}
struct Holding {
    app: App,
    holder: Holder,
}
impl Drop for Holding {
    fn drop(&mut self) {
        let mut all = held(&self.app.hosts.holders);
        if all.get(&self.holder.hello.host_id).is_some_and(|h| Arc::ptr_eq(&h.waiting, &self.holder.waiting)) {
            all.remove(&self.holder.hello.host_id);
        }
        held(&self.holder.waiting).clear();
    }
}
/// `link.upcallResult`: what a hub answered to one.
pub fn answered(app: &App, session: &Session, result: UpCallResult) {
    let Some(id) = session.via_link.as_ref().filter(|_| session.kind == Kind::Link) else { return };
    let holder = held(&app.hosts.holders).get(id).cloned();
    if let Some(sender) = holder.and_then(|h| held(&h.waiting).remove(&result.id)) {
        let _ = sender.send(result.outcome);
    }
}

/// Runs a call a linked host hands up, when the user lets it.
async fn take_up(app: &App, host: &str, via: Via, call: UpCall) -> Res<ToolOutcome> {
    let here = &app.identity.host_name;
    let (link, profiles) = app.read(|t| Ok((repo::get(t, host)?, profiles::all(t)?)))?;
    let Some(link) = link.filter(|l| l.uplink) else { return Ok(off(None)) };
    let inbound = link.mode == HostMode::Inbound;
    if !(if via == Via::DialIn { inbound } else { link.dials() }) {
        let how = if inbound { "as a host that dials in" } else { "itself" };
        return Ok(off(Some(format!("{here} links {} {how}, and this call came another way, so it isn't taken", link.name))));
    }
    if !profiles.iter().any(|p| p.name == call.profile && p.assistant_host.as_deref() == Some(host)) {
        return Ok(off(Some(format!(
            "{here} lets {0}'s agents use its board only in the profiles whose assistant runs on {0}, and {1} isn't one; the user can pick {0} as the profile's Assistant host in Settings → Profiles there",
            link.name, call.profile
        ))));
    }
    let from = From { host: host.into(), profile: call.profile, hops: call.hops.unwrap_or(0), unlimited_hops: call.unlimited_hops.unwrap_or(false) };
    Ok(calls::up(app, &call.call_id, &call.tool, call.args, from).await)
}

/// `tools.call`: from a hub down to this host, or from a host that dialled in up to it.
pub async fn call(app: &App, session: &Session, connection: u64, asked: ToolsCallPayload) -> Res<ToolOutcome> {
    let ToolsCallPayload { profile, tool, args, call_id, hops, unlimited_hops, up } = asked;
    if !up {
        if session.via_link.is_none() {
            return Ok(off(Some("a call down a link comes from the hub on its own connection".into())));
        }
        return Ok(calls::remote(app, &RemoteToolCall { profile, tool, args, call_id, hops, unlimited_hops }).await);
    }
    let Some(live) = attached_over(app, connection).filter(|_| session.via_link.is_none()) else {
        return Ok(off(Some(format!("{} takes board tool calls up only from a host connected to it, on its own connection", app.identity.host_name))));
    };
    let Some(call_id) = call_id else { return Ok(err("a call up a link needs its call id".into())) };
    take_up(app, &live.id, Via::DialIn, UpCall { id: 0, profile, tool, args, call_id, hops, unlimited_hops }).await
}

/// Takes the calls that the hosts this one dials hand up.
pub async fn taking(app: App) -> Res<()> {
    let pick = |app: &App| Ok(connections::connected(app).into_iter().filter(|l| l.via == Via::Dialled).collect());
    let run = |app: App, live: Arc<Live>| async move {
        let taking = async {
            let peer = live.peer(&app).await?;
            let mut calls = peer.stream("link.upcalls", super::hello(&app)?)?;
            let mut running = tokio::task::JoinSet::new();
            while let Some(call) = calls.next::<UpCall>().await? {
                while running.try_join_next().is_some() {}
                let (app, peer, host) = (app.clone(), peer.clone(), live.id.clone());
                running.spawn(async move {
                    let id = call.id;
                    let outcome = take_up(&app, &host, Via::Dialled, call).await.unwrap_or_else(|e| err(e.text()));
                    let _ = peer.call::<serde_json::Value>("link.upcallResult", UpCallResult { id, outcome }).await;
                });
            }
            Res::Ok(())
        };
        if let Err(e) = taking.await {
            debug!("links", "host {} passes no board tool calls up: {e}", live.hello.name);
        }
    };
    connections::each(&app, pick, run, |_, _| ()).await
}
