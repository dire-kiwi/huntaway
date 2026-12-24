//! Finding other hosts: on this network, on the user's Tailscale, and through the hosts linked already.

pub mod dns;
pub mod mdns;

use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use super::{connections, repo};
use crate::app::App;
use crate::contract::types::{FoundHost, FoundHostVia, Host, HubHostsDiscoverAnswer, PROTOCOL};
use crate::error::Res;
use crate::platform::config::DEFAULT_PORT;
use crate::platform::json;
use crate::platform::proc::proc;
use crate::platform::text::some;
use crate::warn;

const MESH_LIMIT: Duration = Duration::from_secs(4);

/// What a host says of itself to anyone.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Probed {
    #[serde(default)]
    pub host_id: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub protocol: Option<i64>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

fn bare(url: &str) -> &str {
    url.trim_end_matches('/')
}

pub async fn probe(app: &App, url: &str, limit: Duration) -> Option<Probed> {
    let answer = app.http.get(format!("{}/api/health", bare(url))).timeout(limit).send().await.ok().filter(|a| a.status() == 200)?;
    let mut said: Value = json::from_str(&answer.text().await.ok()?).ok()?;
    if said["ok"] != true {
        return None;
    }
    if said["capabilities"].is_null() {
        said["capabilities"] = Value::Array(vec![]);
    }
    serde_json::from_value(said).ok()
}

/// The machines of the user's Tailscale that are on; none when there is no Tailscale here.
fn tailscale_peers(status: &str) -> Option<Vec<mdns::Peer>> {
    let status: Value = json::from_str(status).ok()?;
    let peer = |p: &Value| {
        let ip = p["TailscaleIPs"].as_array()?.iter().find_map(|ip| ip.as_str()?.parse::<Ipv4Addr>().ok()).filter(|_| p["Online"] == true)?;
        let dns = p["DNSName"].as_str().and_then(|n| some(n.split('.').next()?));
        let name = dns.or_else(|| p["HostName"].as_str().and_then(some)).unwrap_or_else(|| ip.to_string());
        Some(mdns::Peer { name, ip })
    };
    Some(status["Peer"].as_object().into_iter().flat_map(|all| all.values()).filter_map(peer).collect())
}

/// The hosts others know that this one could reach itself, each once, with who told of it.
fn candidates(me: &str, linked: &HashSet<String>, lists: Vec<(String, Vec<Host>)>) -> Vec<(String, Host, String)> {
    let (mut seen, mut out) = (HashSet::new(), vec![]);
    for (through, hosts) in lists {
        for host in hosts {
            let Some(url) = host.url.as_deref().map(|u| bare(u).to_owned()) else { continue };
            let is_url = ["http://", "https://"].iter().any(|s| url.strip_prefix(s).is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/')));
            if host.local || !is_url || host.id == me || linked.contains(&host.id) || !seen.insert(host.id.clone()) {
                continue;
            }
            out.push((through.clone(), host, url));
        }
    }
    out
}
async fn through_links(app: &App, links: &[repo::Link]) -> Vec<FoundHost> {
    let lives = connections::connected(app).into_iter().filter(|l| l.hello.protocol == PROTOCOL);
    let asked = lives.map(|live| async move {
        let listed = tokio::time::timeout(MESH_LIMIT, live.call::<Vec<Host>>(app, "hub.hosts.list", ())).await;
        let name = links.iter().find(|l| l.id == live.id).map_or(&live.hello.name, |l| &l.name).clone();
        (name, listed.ok().and_then(Result::ok).unwrap_or_default())
    });
    let lists = futures_util::future::join_all(asked).await;
    let linked = links.iter().map(|l| l.id.clone()).collect();
    let probed = candidates(&app.identity.host_id, &linked, lists).into_iter().map(|(through, host, url)| async move {
        let health = probe(app, &url, MESH_LIMIT).await.filter(|h| h.host_id.as_ref() == Some(&host.id))?;
        Some(FoundHost {
            host_id: Some(host.id),
            name: host.name,
            url,
            via: FoundHostVia::Mesh,
            through: Some(through),
            version: host.version,
            protocol: health.protocol,
            capabilities: Some(health.capabilities),
            linked: false,
        })
    });
    futures_util::future::join_all(probed).await.into_iter().flatten().collect()
}

/// All but this host, each with whether it is linked already.
fn marked(me: &str, links: &[repo::Link], hosts: Vec<FoundHost>) -> Vec<FoundHost> {
    let is_linked = |h: &FoundHost| links.iter().any(|l| Some(&l.id) == h.host_id.as_ref() || l.url.as_deref().map(bare) == Some(&h.url));
    let others = hosts.into_iter().filter(|h| h.host_id.as_deref() != Some(me));
    others.map(|h| FoundHost { linked: is_linked(&h), ..h }).collect()
}

/// `hub.hosts.discover`.
pub async fn discover(app: &App) -> Res<HubHostsDiscoverAnswer> {
    let links = app.read(|t| repo::list(t))?;
    let nearby = async {
        if app.config.no_discovery {
            return (vec![], false);
        }
        let status = proc("tailscale").args(["status", "--json"]).limit(Duration::from_secs(3)).run().await;
        let peers = status.ok().filter(crate::platform::proc::Out::ok).and_then(|s| tailscale_peers(&s.stdout));
        let http_port = if app.config.port == 0 { DEFAULT_PORT } else { app.config.port };
        let browse = mdns::Browse { port: dns::MDNS_PORT, http_port, wait: mdns::WAIT, everyone: true, peers: peers.as_deref().unwrap_or_default() };
        (mdns::browse(browse, |url, limit| async move { probe(app, &url, limit).await }).await, peers.is_some())
    };
    let ((mut hosts, tailscale), meshed) = tokio::join!(nearby, through_links(app, &links));
    let known = |h: &FoundHost, hosts: &[FoundHost]| hosts.iter().any(|x| (h.host_id.is_some() && x.host_id == h.host_id) || x.url == h.url);
    let more: Vec<FoundHost> = meshed.into_iter().filter(|h| !known(h, &hosts)).collect();
    hosts.extend(more);
    Ok(HubHostsDiscoverAnswer { tailscale, hosts: marked(&app.identity.host_id, &app.read(|t| repo::list(t))?, hosts) })
}

/// Answers those who look for hosts, unless only this computer reaches this one.
pub async fn responding(app: App) -> Res<()> {
    if app.config.no_discovery || app.config.is_loopback() {
        return Ok(());
    }
    let ad = dns::Ad {
        host_id: app.identity.host_id.clone(),
        host_name: app.identity.host_name.clone(),
        port: app.port(),
        address: app.config.host.parse::<Ipv4Addr>().ok().filter(|ip| !ip.is_unspecified()),
        version: app.config.version.clone(),
        protocol: PROTOCOL,
    };
    match mdns::respond(ad, None, dns::MDNS_PORT) {
        Ok((_, answering)) => answering.await,
        Err(e) => warn!("discovery", "can't answer on UDP 5353, so other hosts won't find this one: {e}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_hosts_are_marked() {
        let found = |id: Option<&str>, url: &str| FoundHost { host_id: id.map(str::to_owned), url: url.into(), ..FoundHost::default() };
        let links = [repo::Link { id: "linked".into(), url: Some("http://10.0.0.9:7878/".into()), ..repo::Link::default() }];
        let all = vec![found(Some("me"), "http://a"), found(Some("linked"), "http://b"), found(None, "http://10.0.0.9:7878"), found(Some("new"), "http://c")];
        let got: Vec<_> = marked("me", &links, all).into_iter().map(|h| (h.host_id, h.linked)).collect();
        assert_eq!(got, [(Some("linked".into()), true), (None, true), (Some("new".into()), false)]);
    }

    #[test]
    fn what_others_link_may_be_linked_too() {
        let host = |id: &str, url: Option<&str>| Host { id: id.into(), url: url.map(str::to_owned), ..Host::default() };
        let from_b = vec![
            Host { local: true, ..host("B", Some("http://b")) },
            host("C", Some("http://10.0.0.5:7879/")),
            host("C", Some("http://10.0.0.5:7879")),
            host("S", Some("ssh://box")),
            host("me", Some("http://10.0.0.1:7879")),
            host("linked", Some("http://10.0.0.6:7879")),
            host("D", None),
        ];
        let from_q = vec![host("C", Some("http://10.0.0.7:7879")), host("E", Some("https://e.example.com"))];
        let got = candidates("me", &HashSet::from(["linked".into()]), vec![("b".into(), from_b), ("q".into(), from_q)]);
        let got: Vec<_> = got.iter().map(|(through, host, url)| format!("{through}|{}|{url}", host.id)).collect();
        assert_eq!(got, ["b|C|http://10.0.0.5:7879", "q|E|https://e.example.com"]);
    }

    #[test]
    fn tailscale_tells_who_is_on() {
        let status = r#"{"Peer": {"k1": {"Online": true, "TailscaleIPs": ["fd7a::1", "100.64.0.2"], "DNSName": "box.tail.ts.net."},
            "k2": {"Online": false, "TailscaleIPs": ["100.64.0.3"]}, "k3": {"Online": true, "TailscaleIPs": ["100.64.0.4"], "HostName": "Phone"}}}"#;
        let peers: Vec<_> = tailscale_peers(status).unwrap().into_iter().map(|p| format!("{} {}", p.name, p.ip)).collect();
        assert_eq!(peers, ["box 100.64.0.2", "Phone 100.64.0.4"]);
        assert_eq!((tailscale_peers("{}"), tailscale_peers("not running")), (Some(vec![]), None));
    }
}
