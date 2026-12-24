//! Other hosts and devices: the hosts linked to this one, what goes between them, and the phones paired with it.

pub mod assistant;
pub mod connections;
pub mod copy_config;
pub mod devices;
pub mod discovery;
pub mod hubs;
pub mod links;
pub mod mesh;
pub mod peer;
pub mod relay;
pub mod repo;
pub mod seal;
pub mod ssh;
pub mod sync;
#[cfg(test)]
mod tests;
pub mod uplink;

pub use uplink::{Other, call_tool, hubs, links};

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::AtomicI64;
use std::time::Duration;

use serde_json::json;
use tokio::task::AbortHandle;

use crate::app::App;
use crate::contract::types::{Host, HostInfo, LinkHello, PROTOCOL};
use crate::error::Error;

/// How long a session between hosts lasts, and one for a client that is passed on.
pub const LINKED_MS: i64 = 7 * 24 * 3600 * 1000;
pub const RELAYED_MS: i64 = 12 * 3600 * 1000;

#[derive(Default)]
pub struct State {
    pub connections: connections::State,
    pub tickets: Mutex<HashMap<String, relay::Ticket>>,
    /// What each host linked to this one says of those it knows, by its id.
    pub directories: Mutex<BTreeMap<String, Vec<Host>>>,
    /// The hubs this host dialled in to, by their URL.
    pub hubs: Mutex<BTreeMap<String, hubs::Hub>>,
    /// The hubs that take this host's board tool calls, by their id.
    pub holders: Mutex<BTreeMap<String, uplink::Holder>>,
    pub up_calls: AtomicI64,
    /// Goes up whenever the settings are to be exchanged with the other hosts.
    pub exchange: tokio::sync::watch::Sender<u64>,
}

/// Work that ends when what holds it does.
pub struct Task(AbortHandle);
impl Task {
    pub fn spawn(work: impl Future<Output = ()> + Send + 'static) -> Self {
        Self(tokio::spawn(work).abort_handle())
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How long to wait before the next try: longer each time, up to half a minute, and a second again once one went well.
pub struct Backoff(Duration);
impl Backoff {
    pub fn new() -> Self {
        Self(Duration::from_secs(1))
    }
    pub async fn after(&mut self, went_well: bool) {
        self.0 = if went_well { Duration::from_secs(1) } else { (self.0 * 2).min(Duration::from_secs(30)) };
        tokio::time::sleep(self.0).await;
    }
}

/// How a host presents itself to another.
pub fn hello_of(info: HostInfo) -> LinkHello {
    LinkHello {
        host_id: info.host_id,
        name: info.host_name,
        protocol: info.protocol,
        version: info.version,
        capabilities: info.capabilities,
        commit: info.commit,
        agents: info.agents,
        updates_from: info.updates_from,
        role: info.role,
    }
}
pub fn hello(app: &App) -> crate::error::Res<LinkHello> {
    app.read(|t| crate::settings::about::info(app, t)).map(hello_of)
}
/// Whether a host speaks this one's protocol and has something.
pub fn has(hello: &LinkHello, capability: &str) -> bool {
    hello.protocol == PROTOCOL && hello.capabilities.iter().any(|c| c == capability)
}
pub fn link_refused(reason: impl Into<String>) -> Error {
    Error::Tagged(json!({"_tag": "LinkRefused", "reason": reason.into()}))
}
