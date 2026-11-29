//! The hosts area as the composition root builds it (apps/server/src/Main.ts's `HostLinksLive` and the rest of the
//! hosts area; huntaway-hosts): the links' connections, the relay, the hubs this host dials in to, the directory and
//! discovery, the mesh's directory, SSH links, the board tool calls up a link (`Uplink`) and the paired devices, over
//! this server's database, events and what it says of itself.

use std::sync::Arc;
use std::time::Duration;

use huntaway_hosts::connections::{Connections, HostsParts, Task};
use huntaway_hosts::devices::Devices;
use huntaway_hosts::discovery::{Discovery, DiscoveryParts, Neighbours};
use huntaway_hosts::hubs::Hubs;
use huntaway_hosts::links::{Links, hello_of};
use huntaway_hosts::mesh::Mesh;
use huntaway_hosts::relay::Relay;
use huntaway_hosts::ssh::Ssh;
use huntaway_hosts::uplink::Uplink;
use huntaway_platform::config::ServerConfig;
use huntaway_platform::db::{Db, Tx};
use huntaway_platform::events::Events;
use huntaway_platform::identity::Identity;
use huntaway_protocol::host::PROTOCOL;

use crate::about::About;

pub struct HostsArea {
    pub conns: Arc<Connections>,
    pub relay: Relay,
    pub hubs: Arc<Hubs>,
    pub links: Arc<Links>,
    pub discovery: Discovery,
    /// R8.2: the hosts the neighbours' directories reach, the hubs holding `link.upcalls` open, the paired devices.
    pub mesh: Arc<Mesh>,
    pub uplink: Arc<Uplink>,
    pub devices: Arc<Devices>,
    hub_urls: Vec<String>,
    hub_token: Option<String>,
}

/// The host's role as its settings have it (`host_role`).
fn role(db: &Db) -> Option<String> {
    db.read(huntaway_store::rows::settings::host_settings)
        .ok()
        .map(|s| s.role.as_str().to_owned())
}

/// The links' neighbours, for discovery's mesh: each connected link on this protocol's `hub.hosts.list`.
struct LinkNeighbours(Arc<Connections>);

/// How long a linked host has to list its hosts (`MESH_TIMEOUT`).
const MESH_TIMEOUT: Duration = Duration::from_secs(4);

impl Neighbours for LinkNeighbours {
    fn links(&self) -> Vec<huntaway_store::rows::link::LinkRow> {
        self.0.rows()
    }

    fn lists(
        &self,
    ) -> huntaway_hosts::discovery::udp::Boxed<
        '_,
        Vec<(String, Vec<huntaway_protocol::contracts::Host>)>,
    > {
        Box::pin(async move {
            let rows = self.0.rows();
            let lives: Vec<_> = self
                .0
                .connected()
                .into_iter()
                .filter(|l| l.hello.protocol == PROTOCOL)
                .collect();
            let asks = lives.into_iter().map(|live| {
                let through = rows
                    .iter()
                    .find(|r| r.id == live.id)
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| live.hello.name.clone());
                async move {
                    let hosts = tokio::time::timeout(
                        MESH_TIMEOUT,
                        live.client
                            .call::<_, Vec<huntaway_protocol::contracts::Host>>(
                                "hub.hosts.list",
                                &serde_json::Value::Null,
                            ),
                    )
                    .await;
                    (through, hosts.ok().and_then(Result::ok).unwrap_or_default())
                }
            });
            futures_util::future::join_all(asks).await
        })
    }
}

impl HostsArea {
    pub fn new(
        config: &ServerConfig,
        identity: &Identity,
        about: About,
        db: Arc<Db>,
        events: Arc<Events>,
    ) -> Arc<HostsArea> {
        let about = Arc::new(about);
        let hello = {
            let (about, db) = (about.clone(), db.clone());
            Arc::new(move || hello_of(&about.info(role(&db).as_deref())))
        };
        let conns = Connections::new(HostsParts {
            db: db.clone(),
            events,
            host_id: identity.host_id.clone(),
            host_name: identity.host_name.clone(),
            token: identity.token.clone(),
            hub_token: identity.hub_token.clone(),
            hello,
            ssh: Some(Ssh {
                dir: huntaway_store::datadir::DataDir::at(&config.data_dir).ssh(),
                host_name: identity.host_name.clone(),
                ssh_bin: config.ssh_bin.clone(),
                env: config.agent_env(),
            }),
        });
        let mesh = Mesh::new(conns.clone());
        let devices = Arc::new(Devices::new(
            db.clone(),
            &identity.host_id,
            &identity.host_name,
        ));
        let local = {
            let (about, db) = (about.clone(), db.clone());
            Arc::new(move || about.host_entry(role(&db).as_deref()))
        };
        let home = config.home.clone();
        let profiles_changed = Arc::new(move |tx: &mut Tx<'_>| {
            let emitted = (|| -> Result<(), crate::board::Fail> {
                let profiles = crate::board::profiles(tx)?;
                let configs = crate::board::wire_configs(
                    &huntaway_store::rows::agent_config::list(tx)?,
                    Some(&home),
                )?;
                tx.emit(
                    "profiles_changed",
                    [
                        (
                            "profiles".to_owned(),
                            serde_json::to_value(profiles).unwrap_or_default(),
                        ),
                        (
                            "configs".to_owned(),
                            serde_json::to_value(configs).unwrap_or_default(),
                        ),
                    ],
                );
                Ok(())
            })();
            if emitted.is_err() {
                tracing::warn!(
                    module = "hosts",
                    "profiles_changed after forgetting a link failed"
                );
            }
        });
        let links = Arc::new(Links::new(
            conns.clone(),
            mesh.clone(),
            local,
            profiles_changed,
        ));
        let discovery = Discovery::new(DiscoveryParts {
            host_id: identity.host_id.clone(),
            port: config.port,
            no_discovery: config.no_discovery,
            neighbours: Arc::new(LinkNeighbours(conns.clone())),
            udp: Arc::new(huntaway_hosts::discovery::udp::SystemUdp),
            tailscale: Arc::new(huntaway_hosts::discovery::tailscale::SystemTailscale::default()),
            probe: None,
        });
        Arc::new(HostsArea {
            relay: Relay::new(conns.clone(), mesh.clone(), devices.clone()),
            hubs: Hubs::new(conns.clone()),
            links,
            discovery,
            uplink: Uplink::new(&identity.host_id),
            mesh,
            devices,
            conns,
            hub_urls: config.hubs.clone(),
            hub_token: config.hub_token.clone(),
        })
    }

    /// Starts the links once the server listens on `port`: every link this host dials, the hubs it dials in to (`--hub`),
    /// and the mDNS responder. What runs ends when the handles are dropped.
    pub fn start(&self, config: &ServerConfig, identity: &Identity, port: u16) -> Vec<Task> {
        // Listening on every address: this host reaches itself on loopback.
        let host = match config.host.as_str() {
            "0.0.0.0" => "127.0.0.1".to_owned(),
            "::" => "[::1]".to_owned(),
            h if h.contains(':') && !h.starts_with('[') => format!("[{h}]"),
            h => h.to_owned(),
        };
        let local = format!("http://{host}:{port}");
        let mut tasks = vec![self.conns.start_all(), self.mesh.spawn()];
        tasks.extend(
            self.hubs
                .start(&local, &self.hub_urls, self.hub_token.as_deref()),
        );
        let responder = huntaway_hosts::discovery::spawn_responder(
            Arc::new(huntaway_hosts::discovery::udp::SystemUdp),
            &huntaway_hosts::discovery::ResponderConfig {
                host: config.host.clone(),
                port,
                host_id: identity.host_id.clone(),
                host_name: identity.host_name.clone(),
                version: huntaway_platform::config::VERSION.to_owned(),
                protocol: PROTOCOL,
                no_discovery: config.no_discovery,
            },
        );
        if let Some(responder) = responder {
            // Held for as long as the server runs.
            tasks.push(Task(
                tokio::spawn(async move {
                    let _responder = responder;
                    std::future::pending::<()>().await
                })
                .abort_handle(),
            ));
        }
        tasks
    }
}
