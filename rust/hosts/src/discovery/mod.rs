//! Finding other hosts, for Settings → Hosts to offer linking them (apps/server/src/hosts/Discovery.ts;
//! docs/plan/08-hosts.md; inventory 05 §2.4): this host advertises itself over mDNS ([`spawn_responder`]), and a hub
//! browses the LAN, asks its Tailscale peers directly (and on their HTTP port), and asks the hosts it links for the
//! hosts they link (a mesh, one hop). `--no-discovery` (test servers) neither answers nor sends mDNS queries, nor asks
//! Tailscale: only the mesh, which goes through links.
//!
//! The links are the server's ([`Neighbours`]): this module asks them for the `links` rows and each connected
//! neighbour's `hub.hosts.list`.

pub mod dns;
pub mod mdns;
pub mod tailscale;
pub mod udp;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use huntaway_protocol::contracts::Host;
use huntaway_protocol::rpc::hub::{FoundHost, FoundHostVia, HostsDiscoverSuccess};
use huntaway_store::rows::link::LinkRow;

use dns::{Ad, Found};
use mdns::{BrowseOptions, Probe, Probed, RespondOptions, Responder};
use tailscale::Tailscale;
use udp::{Boxed, Udp};

/// How long a linked host has to list its hosts (`Neighbours::lists` applies it to each), and a host found that way to
/// answer on its health.
pub const MESH_TIMEOUT: Duration = Duration::from_secs(4);
/// The port Tailscale peers are tried on when this host took a free one: the default.
const DEFAULT_PORT: u16 = 7879;

/// The links, as discovery needs them.
pub trait Neighbours: Send + Sync + 'static {
    /// The `links` rows.
    fn links(&self) -> Vec<LinkRow>;
    /// Each connected link that speaks this host's protocol: its name for `through` (its link row's, else its hello's),
    /// and its `hub.hosts.list` (none on an error, or after [`MESH_TIMEOUT`], which the implementation applies to each).
    fn lists(&self) -> Boxed<'_, Vec<(String, Vec<Host>)>>;
}

/// A URL without its trailing slashes.
fn bare(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// `hosts` without this host, each marked `linked` if it is linked here already (by its id, or by its URL).
pub fn mark_discovered(me: &str, links: &[LinkRow], hosts: Vec<Found>) -> Vec<FoundHost> {
    let ids: HashSet<&str> = links.iter().map(|l| l.id.as_str()).collect();
    let urls: HashSet<&str> = links
        .iter()
        .filter_map(|l| l.url.as_deref().map(bare))
        .collect();
    hosts
        .into_iter()
        .filter(|h| h.host_id.as_deref() != Some(me))
        .map(|h| {
            let linked = h.host_id.as_deref().is_some_and(|id| ids.contains(id))
                || urls.contains(h.url.as_str());
            FoundHost {
                host_id: h.host_id,
                name: h.name,
                url: h.url,
                via: h.via,
                through: h.through,
                version: h.version,
                protocol: h.protocol,
                capabilities: h.capabilities,
                linked,
            }
        })
        .collect()
}

/// A host a linked host links, as a candidate: who links it, the host as listed, and its URL.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub through: String,
    pub host: Host,
    pub url: String,
}

fn http_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty() && !r.starts_with('/'))
}

/// The hosts a linked host links by an http(s) URL, as candidates: not this host, not linked here, each once. An SSH
/// link's target (`ssh://…`) isn't a URL to link by.
pub fn mesh_candidates(
    me: &str,
    linked: &HashSet<String>,
    lists: &[(String, Vec<Host>)],
) -> Vec<Candidate> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (through, hosts) in lists {
        for host in hosts {
            let Some(url) = host.url.as_deref() else {
                continue;
            };
            if host.local || host.id == me || linked.contains(&host.id) || seen.contains(&host.id) {
                continue;
            }
            if !http_url(url) {
                continue;
            }
            seen.insert(host.id.clone());
            out.push(Candidate {
                through: through.clone(),
                host: host.clone(),
                url: bare(url).to_owned(),
            });
        }
    }
    out
}

/// What a host's `/api/health` says, if it answers as a host does (`Health`: `ok: true`, the rest optional).
fn read_health(text: &str) -> Option<Probed> {
    let v: serde_json::Value = huntaway_protocol::json_text::from_str(text).ok()?;
    let o = v.as_object()?;
    if o.get("ok") != Some(&serde_json::Value::Bool(true)) {
        return None;
    }
    // A field absent or null is none; one of the wrong type is no health at all.
    fn field<T>(
        o: &serde_json::Map<String, serde_json::Value>,
        k: &str,
        read: impl Fn(&serde_json::Value) -> Option<T>,
    ) -> Option<Option<T>> {
        match o.get(k) {
            None | Some(serde_json::Value::Null) => Some(None),
            Some(v) => read(v).map(Some),
        }
    }
    let string = |v: &serde_json::Value| v.as_str().map(str::to_owned);
    let host_id = field(o, "host_id", string)?;
    let version = field(o, "version", string)?;
    let protocol = field(o, "protocol", |v| {
        v.as_i64()
            .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
    })?;
    let capabilities = field(o, "capabilities", |v| {
        v.as_array()?
            .iter()
            .map(|c| c.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
    })?;
    Some(Probed {
        host_id,
        version,
        protocol,
        capabilities: capabilities.unwrap_or_default(),
    })
}

/// What `url` says on `/api/health` within `timeout`, if it answers as a host does.
pub async fn probe(http: &reqwest::Client, url: &str, timeout: Duration) -> Option<Probed> {
    let go = async {
        let res = http
            .get(format!("{}/api/health", bare(url)))
            .send()
            .await
            .ok()?;
        let text = if res.status() == reqwest::StatusCode::OK {
            res.text().await.ok()?
        } else {
            String::new()
        };
        read_health(&text)
    };
    tokio::time::timeout(timeout, go).await.ok().flatten()
}

/// What a [`Discovery`] is made of.
pub struct DiscoveryParts {
    /// This host's id.
    pub host_id: String,
    /// The HTTP port it was asked to listen on (`--port`; 0 for a free one).
    pub port: u16,
    pub no_discovery: bool,
    pub neighbours: Arc<dyn Neighbours>,
    pub udp: Arc<dyn Udp>,
    pub tailscale: Arc<dyn Tailscale>,
    /// What a URL's health says; reqwest's when none (tests give their own).
    pub probe: Option<Probe>,
}

/// Finding hosts (`Discovery`): `discover` for `hub.hosts.discover`, `probe` for a URL's health.
pub struct Discovery {
    me: String,
    port: u16,
    no_discovery: bool,
    neighbours: Arc<dyn Neighbours>,
    udp: Arc<dyn Udp>,
    tailscale: Arc<dyn Tailscale>,
    probe: Probe,
}

impl Discovery {
    pub fn new(parts: DiscoveryParts) -> Discovery {
        let probe = parts.probe.unwrap_or_else(|| {
            let http = huntaway_platform::http::client();
            Arc::new(move |url: String, timeout: Duration| {
                let http = http.clone();
                Box::pin(async move { probe(&http, &url, timeout).await })
                    as Boxed<'static, Option<Probed>>
            })
        });
        Discovery {
            me: parts.host_id,
            port: parts.port,
            no_discovery: parts.no_discovery,
            neighbours: parts.neighbours,
            udp: parts.udp,
            tailscale: parts.tailscale,
            probe,
        }
    }

    /// What `url` says on `/api/health`, if it answers as a host does.
    pub async fn probe(&self, url: &str, timeout: Duration) -> Option<Probed> {
        (self.probe)(url.to_owned(), timeout).await
    }

    /// The hosts that the connected linked hosts link by URL (their `hub.hosts.list`), that aren't linked here, and
    /// that answer here at that URL as that host: one hop. Their tokens stay with them.
    async fn through_links(&self) -> Vec<Found> {
        let linked: HashSet<String> = self.neighbours.links().into_iter().map(|r| r.id).collect();
        let lists = self.neighbours.lists().await;
        let candidates = mesh_candidates(&self.me, &linked, &lists);
        let probes = candidates.into_iter().map(|c| async move {
            let p = self.probe(&c.url, MESH_TIMEOUT).await;
            // Not reachable from here, or another host at that address here (on a private network with the same
            // addresses, or on loopback, which is each machine's own).
            match p {
                Some(p) if p.host_id.as_deref() == Some(c.host.id.as_str()) => Some(Found {
                    host_id: Some(c.host.id.clone()),
                    name: c.host.name.clone(),
                    url: c.url,
                    via: FoundHostVia::Mesh,
                    through: Some(c.through),
                    version: c.host.version.clone(),
                    protocol: p.protocol,
                    capabilities: Some(p.capabilities),
                }),
                _ => None,
            }
        });
        futures_util::future::join_all(probes)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    /// Nearby hosts over mDNS and Tailscale: none on a test server.
    async fn nearby(&self) -> mdns::Browsed {
        if self.no_discovery {
            return mdns::Browsed {
                hosts: vec![],
                tailscale: false,
            };
        }
        let peers = self.tailscale.peers().await;
        mdns::browse(
            BrowseOptions {
                port: None,
                http_port: if self.port == 0 {
                    DEFAULT_PORT
                } else {
                    self.port
                },
                wait: None,
                targets: None,
                peers,
                probe: self.probe.clone(),
            },
            self.udp.clone(),
        )
        .await
    }

    /// Hosts on the LAN and Tailscale, and those the linked hosts link, but not this one: each with `linked` if it's
    /// linked already. `tailscale` is whether Tailscale is up here.
    pub async fn discover(&self) -> HostsDiscoverSuccess {
        let (near, meshed) = tokio::join!(self.nearby(), self.through_links());
        // One found nearby is listed as such, not again as one a linked host links.
        let ids: HashSet<String> = near
            .hosts
            .iter()
            .filter_map(|h| h.host_id.clone())
            .collect();
        let urls: HashSet<String> = near.hosts.iter().map(|h| h.url.clone()).collect();
        let mut all = near.hosts;
        all.extend(meshed.into_iter().filter(|h| {
            !h.host_id.as_ref().is_some_and(|id| ids.contains(id)) && !urls.contains(&h.url)
        }));
        HostsDiscoverSuccess {
            tailscale: near.tailscale,
            hosts: mark_discovered(&self.me, &self.neighbours.links(), all),
        }
    }
}

/// What the responder advertises, from the server's configuration once it listens.
#[derive(Debug, Clone)]
pub struct ResponderConfig {
    /// The address it was asked to listen on (`--host`).
    pub host: String,
    /// The port it listens on.
    pub port: u16,
    pub host_id: String,
    pub host_name: String,
    pub version: String,
    pub protocol: i64,
    pub no_discovery: bool,
}

/// Whether `host` (`--host`) is reachable from this machine only.
pub fn loopback_only(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "localhost") || host.starts_with("127.")
}

fn dotted_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Advertises this host on mDNS for as long as the returned responder is kept, once the server listens
/// (`Discovery.responder`): not with `--no-discovery` (test servers), nor on a host only this machine can reach, which
/// has nothing to tell the network. None then, or when UDP 5353 can't be had (logged).
pub fn spawn_responder(udp: Arc<dyn Udp>, config: &ResponderConfig) -> Option<Responder> {
    if config.no_discovery || loopback_only(&config.host) {
        return None;
    }
    // One IPv4 address it listens on only (the advertisement is IPv4), rather than all of them.
    let address =
        (dotted_ipv4(&config.host) && config.host != "0.0.0.0").then(|| config.host.clone());
    let ad = Ad {
        host_id: config.host_id.clone(),
        host_name: config.host_name.clone(),
        port: config.port,
        address,
        version: config.version.clone(),
        protocol: config.protocol,
    };
    let started = mdns::respond(ad, udp, RespondOptions::default());
    if started.is_none() {
        tracing::warn!("discovery: can't answer on UDP 5353; other hosts won't find this one");
    }
    started
}

#[cfg(test)]
mod tests {
    use super::*;
    use huntaway_store::rows::link::LinkMode;
    use serde_json::json;
    use std::sync::Mutex;

    // The hub's side of finding hosts (Discovery.test.ts, the old `mark_discovered` and `through_links`): what is left
    // out and what is marked linked.

    fn link(id: &str, url: Option<&str>) -> LinkRow {
        LinkRow {
            id: id.into(),
            name: id.into(),
            mode: LinkMode::Outbound,
            url: url.map(str::to_owned),
            token: Some("tok".into()),
            ssh: None,
            uplink: false,
            mesh: true,
            last_seen: None,
            created_at: "2026-11-12T00:00:00.000Z".into(),
        }
    }

    fn found(host_id: Option<&str>, url: &str, via: FoundHostVia) -> Found {
        Found {
            host_id: host_id.map(str::to_owned),
            name: host_id.unwrap_or("old").into(),
            url: url.into(),
            via,
            through: None,
            version: None,
            protocol: Some(1),
            capabilities: None,
        }
    }

    fn host(id: &str, url: Option<&str>, local: bool) -> Host {
        serde_json::from_value(json!({
            "id": id, "name": id, "local": local, "connected": true, "mode": if local { "local" } else { "outbound" },
            "agents": true, "url": url, "version": "1.0.0", "protocol": 1, "capabilities": [], "commit": null,
            "updates_from": null, "last_seen": null, "last_message_at": null, "uplink": false
        }))
        .unwrap()
    }

    #[test]
    fn leaves_out_this_host_and_marks_linked_ones_by_id_or_by_url() {
        let got = mark_discovered(
            "me",
            &[link("linked-id", Some("http://10.0.0.9:7878/"))],
            vec![
                found(Some("me"), "http://10.0.0.1:7878", FoundHostVia::Lan),
                found(Some("linked-id"), "http://10.0.0.2:7878", FoundHostVia::Lan),
                found(None, "http://10.0.0.9:7878", FoundHostVia::Tailscale),
                found(Some("new-id"), "http://10.0.0.3:7878", FoundHostVia::Lan),
            ],
        );
        let got: Vec<_> = got
            .iter()
            .map(|h| (h.host_id.as_deref(), h.linked))
            .collect();
        assert_eq!(
            got,
            vec![
                (Some("linked-id"), true),
                (None, true),
                (Some("new-id"), false)
            ]
        );
    }

    #[test]
    fn the_hosts_a_linked_host_links_are_candidates_once_each_if_linked_by_url_and_not_here_already()
     {
        let linked: HashSet<String> = ["linked-id".to_owned()].into();
        let got = mesh_candidates(
            "me",
            &linked,
            &[
                (
                    "b".into(),
                    vec![
                        host("B", None, true),
                        host("C", Some("http://10.0.0.5:7879/"), false),
                        host("C", Some("http://10.0.0.5:7879"), false),
                        host("S", Some("ssh://box"), false),
                        host("me", Some("http://10.0.0.1:7879"), false),
                        host("linked-id", Some("http://10.0.0.6:7879"), false),
                        host("D", None, false),
                    ],
                ),
                (
                    "q".into(),
                    vec![
                        host("C", Some("http://10.0.0.7:7879"), false),
                        host("E", Some("https://e.example.com"), false),
                    ],
                ),
            ],
        );
        let got: Vec<_> = got
            .iter()
            .map(|c| (c.through.as_str(), c.host.id.as_str(), c.url.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("b", "C", "http://10.0.0.5:7879"),
                ("q", "E", "https://e.example.com")
            ]
        );
    }

    #[test]
    fn a_health_is_a_hosts_only_with_ok_true_and_fields_of_their_types() {
        assert_eq!(
            read_health(
                r#"{"ok":true,"host_id":"h","version":"1","protocol":3,"capabilities":["mesh"]}"#
            ),
            Some(Probed {
                host_id: Some("h".into()),
                version: Some("1".into()),
                protocol: Some(3),
                capabilities: vec!["mesh".into()],
            })
        );
        assert_eq!(
            read_health(r#"{"ok":true}"#),
            Some(Probed {
                host_id: None,
                version: None,
                protocol: None,
                capabilities: vec![],
            })
        );
        for bad in [
            r#"{"ok":false}"#,
            r#"{"ok":true,"protocol":"3"}"#,
            r#"{"ok":true,"protocol":1.5}"#,
            "",
            "[]",
        ] {
            assert_eq!(read_health(bad), None, "{bad}");
        }
    }

    struct FakeNeighbours {
        links: Vec<LinkRow>,
        lists: Vec<(String, Vec<Host>)>,
    }

    impl Neighbours for FakeNeighbours {
        fn links(&self) -> Vec<LinkRow> {
            self.links.clone()
        }
        fn lists(&self) -> Boxed<'_, Vec<(String, Vec<Host>)>> {
            let lists = self.lists.clone();
            Box::pin(async move { lists })
        }
    }

    /// A Udp a test must never use: discovery is off.
    struct NoUdp;

    impl Udp for NoUdp {
        fn bind(&self, port: u16, _: Option<&str>) -> Result<udp::Bound, String> {
            panic!("a test tried to bind UDP port {port}")
        }
        fn interfaces(&self) -> dns::Interfaces {
            panic!("a test asked for the interfaces")
        }
    }

    #[tokio::test]
    async fn with_discovery_off_only_the_hosts_linked_hosts_link_and_answer_as_themselves_are_found()
     {
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let probe: Probe = {
            let asked = asked.clone();
            Arc::new(move |url: String, _| {
                asked.lock().unwrap().push(url.clone());
                Box::pin(async move {
                    // C answers as itself; F's address is another host's here.
                    let id = if url.contains("10.0.0.5") {
                        "C"
                    } else {
                        "someone-else"
                    };
                    Some(Probed {
                        host_id: Some(id.into()),
                        version: Some("9".into()),
                        protocol: Some(1),
                        capabilities: vec!["mesh".into()],
                    })
                })
            })
        };
        let discovery = Discovery::new(DiscoveryParts {
            host_id: "me".into(),
            port: 0,
            no_discovery: true,
            neighbours: Arc::new(FakeNeighbours {
                links: vec![
                    link("b", Some("http://10.0.0.2:7879")),
                    link("C2", Some("http://10.0.0.6:7879")),
                ],
                lists: vec![(
                    "b".into(),
                    vec![
                        host("C", Some("http://10.0.0.5:7879/"), false),
                        host("F", Some("http://10.0.0.8:7879"), false),
                    ],
                )],
            }),
            udp: Arc::new(NoUdp),
            tailscale: Arc::new(tailscale::FixedTailscale(Some(vec![]))),
            probe: Some(probe),
        });
        let got = discovery.discover().await;
        assert_eq!(
            serde_json::to_value(&got).unwrap(),
            json!({"tailscale": false, "hosts": [{
                "host_id": "C", "name": "C", "url": "http://10.0.0.5:7879", "via": "mesh", "through": "b",
                "version": "1.0.0", "protocol": 1, "capabilities": ["mesh"], "linked": false
            }]})
        );
        let mut asked = asked.lock().unwrap().clone();
        asked.sort();
        assert_eq!(asked, vec!["http://10.0.0.5:7879", "http://10.0.0.8:7879"]);
    }

    #[test]
    fn the_responder_stays_off_on_a_test_server_and_on_loopback() {
        let config = |host: &str, no_discovery: bool| ResponderConfig {
            host: host.into(),
            port: 7879,
            host_id: "h".into(),
            host_name: "n".into(),
            version: "1".into(),
            protocol: 1,
            no_discovery,
        };
        // `NoUdp` panics if it is asked for a socket.
        for host in ["127.0.0.1", "127.1.2.3", "::1", "localhost"] {
            assert!(
                spawn_responder(Arc::new(NoUdp), &config(host, false)).is_none(),
                "{host}"
            );
        }
        assert!(spawn_responder(Arc::new(NoUdp), &config("0.0.0.0", true)).is_none());
    }

    #[tokio::test]
    async fn a_health_is_read_over_http() {
        // A one-shot HTTP server on loopback answering `/api/health`.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let body =
                r#"{"ok":true,"host_id":"h7","version":"0.1.0","protocol":1,"capabilities":[]}"#;
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(answer.as_bytes()).await.unwrap();
            request
        });
        let got = probe(
            &huntaway_platform::http::client(),
            &format!("http://127.0.0.1:{port}//"),
            MESH_TIMEOUT,
        )
        .await;
        assert_eq!(got.and_then(|p| p.host_id).as_deref(), Some("h7"));
        assert!(
            server
                .await
                .unwrap()
                .starts_with("GET /api/health HTTP/1.1")
        );
    }
}
