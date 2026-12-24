//! Finding the hosts on this network, and being found: mDNS for the network's own, and a question to each machine of the
//! user's Tailscale, which has no multicast.

use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use socket2::{Domain, Protocol, SockRef, Socket, Type};
use tokio::net::UdpSocket;

use super::Probed;
use super::dns::{Ad, MDNS_GROUP, MDNS_PORT, asks_for_us, hosts_heard, parse, query, response};
use crate::contract::types::{FoundHost, FoundHostVia};
use crate::debug;

/// How often the socket is opened anew, as the networks this computer is on change.
const RENEW: Duration = Duration::from_secs(30);
pub const WAIT: Duration = Duration::from_millis(1500);

pub fn is_tailscale(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}
fn is_near(ip: Ipv4Addr) -> bool {
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || is_tailscale(ip)
}

/// This computer's addresses on its networks, but not those of its containers and virtual machines.
fn addresses() -> Vec<Ipv4Addr> {
    const BRIDGES: &[&str] = &["docker", "br-", "veth", "virbr", "vnet", "cni", "flannel", "podman", "lxc", "lxd", "vmnet", "vboxnet"];
    let mut out: Vec<Ipv4Addr> = vec![];
    let mut first = std::ptr::null_mut();
    // SAFETY: the list it makes is read before it is freed, and each of its addresses as the kind it says it is.
    unsafe {
        if libc::getifaddrs(&raw mut first) != 0 {
            return out;
        }
        let mut at = first;
        while let Some(one) = at.as_ref() {
            at = one.ifa_next;
            let Some(address) = one.ifa_addr.as_ref() else { continue };
            if i32::from(address.sa_family) != libc::AF_INET {
                continue;
            }
            let address = one.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
            let ip = Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
            let name = CStr::from_ptr(one.ifa_name).to_string_lossy();
            let skipped = ip.is_loopback() || is_tailscale(ip) || BRIDGES.iter().any(|b| name.starts_with(b));
            if !skipped && !out.contains(&ip) {
                out.push(ip);
            }
        }
        libc::freeifaddrs(first);
    }
    out
}

/// A socket on a port that others may listen on too.
fn bind(at: SocketAddrV4) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    #[cfg(target_os = "macos")]
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::V4(at).into())?;
    UdpSocket::from_std(socket.into())
}
/// Has a socket hear what is said to the group, on each network.
fn join(socket: &UdpSocket, networks: &[Ipv4Addr]) {
    let _ = socket.set_multicast_ttl_v4(255);
    for ip in networks {
        if let Err(e) = socket.join_multicast_v4(MDNS_GROUP, *ip) {
            debug!("discovery", "joining mDNS on {ip}: {e}");
        }
    }
}
/// Says something on each network in turn.
async fn tell(socket: &UdpSocket, message: &[u8], networks: &[Ipv4Addr]) {
    for ip in networks {
        let sent = match SockRef::from(socket).set_multicast_if_v4(ip) {
            Ok(()) => socket.send_to(message, (MDNS_GROUP, MDNS_PORT)).await.map(|_| ()),
            Err(e) => Err(e),
        };
        if let Err(e) = sent {
            debug!("discovery", "sending out of {ip}: {e}");
        }
    }
}
async fn hear(socket: &UdpSocket, into: &mut [u8]) -> Option<(usize, SocketAddrV4)> {
    loop {
        match socket.recv_from(into).await {
            Ok((n, SocketAddr::V4(from))) => return Some((n, from)),
            Ok(_) => {}
            // What an earlier message was told, not this one.
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
            Err(_) => return None,
        }
    }
}

async fn answer(socket: &UdpSocket, ad: &Ad) {
    let mut space = vec![0; 9000];
    while let Some((n, from)) = hear(socket, &mut space).await {
        let Some(asked) = parse(&space[..n]).filter(asks_for_us) else { continue };
        let networks = addresses();
        if from.port() == MDNS_PORT {
            tell(socket, &response(ad, &networks, 0), &networks).await;
        } else if is_near(*from.ip()) {
            let _ = socket.send_to(&response(ad, &networks, asked.id), from).await;
        }
    }
}
/// Answers for this host from a socket on this address, or on every one: the port it has, or why it can't.
pub fn respond(ad: Ad, at: Option<Ipv4Addr>, port: u16) -> std::io::Result<(u16, impl Future<Output = ()> + Send)> {
    let open = move |port| {
        let socket = bind(SocketAddrV4::new(at.unwrap_or(Ipv4Addr::UNSPECIFIED), port))?;
        if at.is_none() {
            join(&socket, &addresses());
        }
        std::io::Result::Ok(socket)
    };
    let mut socket = open(port)?;
    let port = socket.local_addr()?.port();
    let answering = async move {
        loop {
            tokio::select! {
                () = answer(&socket, &ad) => tokio::time::sleep(Duration::from_secs(1)).await,
                () = tokio::time::sleep(RENEW) => {}
            }
            if let Ok(next) = open(port) {
                socket = next;
            }
        }
    };
    Ok((port, answering))
}

/// A machine of the user's Tailscale that is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    pub name: String,
    pub ip: Ipv4Addr,
}

pub struct Browse<'a> {
    /// Where hosts answer: 5353, but in tests.
    pub port: u16,
    /// Where a host is on a machine that doesn't answer.
    pub http_port: u16,
    pub wait: Duration,
    /// Whether to ask the whole network.
    pub everyone: bool,
    pub peers: &'a [Peer],
}

/// Asks who is there, and waits a moment for the answers.
pub async fn browse<P: Future<Output = Option<Probed>>>(o: Browse<'_>, probe: impl Fn(String, Duration) -> P) -> Vec<FoundHost> {
    let (mut found, mut answered) = (HashMap::<String, FoundHost>::new(), HashSet::new());
    let mut order = vec![];
    let ips: HashSet<Ipv4Addr> = o.peers.iter().map(|p| p.ip).collect();
    let group = if o.everyone { bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT)).ok() } else { None };
    let direct = bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).ok();
    if let Some(group) = &group {
        let networks = addresses();
        join(group, &networks);
        tell(group, &query(0), &networks).await;
    }
    if let Some(direct) = &direct {
        for ip in &ips {
            let _ = direct.send_to(&query(1), (*ip, o.port)).await;
        }
    }
    let listening = async {
        let (mut one, mut other) = (vec![0; 9000], vec![0; 9000]);
        let heard = async |socket: Option<&UdpSocket>, space: &mut Vec<u8>| match socket {
            Some(socket) => hear(socket, space).await,
            None => None,
        };
        loop {
            let (from, hosts) = tokio::select! {
                Some((n, from)) = heard(group.as_ref(), &mut one) => (from, hosts_heard(&one[..n], *from.ip())),
                Some((n, from)) = heard(direct.as_ref(), &mut other) => (from, hosts_heard(&other[..n], *from.ip())),
                else => std::future::pending().await,
            };
            for (ip, host) in hosts {
                answered.insert(*from.ip());
                let via = if ips.contains(&ip) || is_tailscale(ip) { FoundHostVia::Tailscale } else { FoundHostVia::Lan };
                let key = format!("{} {via}", host.host_id.as_deref().unwrap_or_default());
                found.entry(key.clone()).or_insert_with(|| {
                    order.push(key);
                    FoundHost { via, ..host }
                });
            }
        }
    };
    let probing = futures_util::future::join_all(o.peers.iter().map(|p| probe(format!("http://{}:{}", p.ip, o.http_port), o.wait)));
    let (_, probed) = tokio::join!(tokio::time::timeout(o.wait, listening), probing);
    let mut all: Vec<FoundHost> = order.iter().filter_map(|key| found.remove(key)).collect();
    for (peer, health) in o.peers.iter().zip(probed) {
        let Some(health) = health.filter(|_| !answered.contains(&peer.ip)) else { continue };
        all.push(FoundHost {
            host_id: health.host_id,
            name: peer.name.clone(),
            url: format!("http://{}:{}", peer.ip, o.http_port),
            via: FoundHostVia::Tailscale,
            version: health.version,
            protocol: health.protocol,
            capabilities: Some(health.capabilities),
            ..FoundHost::default()
        });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ad(id: &str, port: u16) -> Ad {
        Ad { host_id: id.into(), host_name: format!("name-{id}"), port, version: "1.2.3".into(), protocol: 1, ..Ad::default() }
    }
    /// Asks this computer alone, on a port of the test's own.
    fn here(port: u16, peers: &[Peer]) -> Browse<'_> {
        Browse { port, http_port: 7123, wait: Duration::from_millis(500), everyone: false, peers }
    }

    #[tokio::test]
    async fn a_host_that_answers_is_found_once() {
        let peers = [Peer { name: "box".into(), ip: Ipv4Addr::LOCALHOST }];
        let (port, answering) = respond(ad("h1", 7999), Some(Ipv4Addr::LOCALHOST), 0).unwrap();
        let health = Probed { host_id: Some("h1".into()), version: Some("1.2.3".into()), protocol: Some(1), capabilities: vec![] };
        let probe = |_, _| std::future::ready(Some(health.clone()));
        let hosts = tokio::select! {
            hosts = browse(here(port, &peers), probe) => hosts,
            () = answering => panic!("it answers all along"),
        };
        let got: Vec<_> = hosts.iter().map(|h| (h.host_id.as_deref(), h.url.as_str(), h.via)).collect();
        assert_eq!(got, [(Some("h1"), "http://127.0.0.1:7999", FoundHostVia::Tailscale)]);

        // One that doesn't answer is asked over HTTP.
        let quiet = bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).unwrap();
        let hosts = browse(here(quiet.local_addr().unwrap().port(), &peers), probe).await;
        assert_eq!(hosts.iter().map(|h| (h.name.as_str(), h.url.as_str())).collect::<Vec<_>>(), [("box", "http://127.0.0.1:7123")]);
    }

    #[test]
    fn only_those_near_are_answered() {
        let near = |ip: &str| is_near(ip.parse().unwrap());
        assert!(near("127.0.0.1") && near("10.1.2.3") && near("172.31.0.1") && near("192.168.0.4") && near("169.254.1.1") && near("100.64.0.1"));
        assert!(!near("8.8.8.8") && !near("172.32.0.1") && !near("100.128.0.1"));
    }
}
