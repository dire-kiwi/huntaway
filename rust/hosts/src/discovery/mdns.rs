//! The responder and the browser of mDNS discovery (apps/server/src/hosts/discovery/mdns.ts), over [`Udp`].

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use huntaway_protocol::rpc::hub::FoundHostVia;
use tokio::sync::{mpsc, watch};

use super::dns::{
    Ad, Found, MDNS_GROUP, MDNS_PORT, Peer, asks_for_us, hosts_heard, is_private, is_tailscale,
    lan_addresses, parse, query, response,
};
use super::udp::{Bound, Boxed, Udp, UdpMessage, UdpSocket};

/// How often the responder's socket is renewed.
pub const RENEW: Duration = Duration::from_secs(30);
/// How long a browse waits for answers.
pub const WAIT: Duration = Duration::from_millis(1500);

/// A task that stops when this is dropped.
struct Owned(tokio::task::JoinHandle<()>);

impl Drop for Owned {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A responder: the port it answers on, and how many times its socket was renewed. It stops when dropped.
pub struct Responder {
    pub port: u16,
    pub renewed: watch::Receiver<u64>,
    _renewing: Owned,
}

#[derive(Debug, Clone, Default)]
pub struct RespondOptions {
    /// Tests answer direct queries on loopback only: a port of their own (0) and `127.0.0.1`.
    pub port: Option<u16>,
    pub address: Option<String>,
    pub renew: Option<Duration>,
}

/// Sends `msg` to the group out of each of `ips` in turn (each once the last has gone).
pub async fn send_out(sock: &dyn UdpSocket, msg: &[u8], ips: &[String], port: u16, group: &str) {
    for ip in ips {
        sock.send_via(msg, port, group, ip).await;
    }
}

/// A socket on `port` that answers queries for `ad`, joined on the networks there are now; it closes when dropped.
fn answer_on(
    ad: Arc<Ad>,
    udp: Arc<dyn Udp>,
    port: u16,
    address: Option<&str>,
) -> Result<(u16, Owned), String> {
    let Bound {
        socket,
        mut messages,
    } = udp.bind(port, address)?;
    let lan = {
        let udp = udp.clone();
        move || lan_addresses(&udp.interfaces())
    };
    if address.is_none() {
        socket.set_multicast_ttl(255);
        for ip in lan() {
            socket.join(MDNS_GROUP, &ip);
        }
    }
    let bound = socket.port();
    // One query at a time: the answers to two that come together mustn't interleave their interfaces.
    let task = tokio::spawn(async move {
        while let Some(m) = messages.recv().await {
            let Some(p) = parse(&m.data) else { continue };
            if !asks_for_us(&p) {
                continue;
            }
            let ips = lan();
            if m.port != MDNS_PORT {
                // A "legacy unicast" query (RFC 6762 §6.7): answered to its sender, with its id, if that is on a private
                // network.
                if is_private(&m.address) {
                    socket
                        .send(&response(&ad, &ips, p.id), m.port, &m.address)
                        .await;
                }
                continue;
            }
            // On the group, out of each network we're on now, for the hubs listening there.
            send_out(
                &*socket,
                &response(&ad, &ips, 0),
                &ips,
                MDNS_PORT,
                MDNS_GROUP,
            )
            .await;
        }
    });
    Ok((bound, Owned(task)))
}

/// Advertises `ad` on mDNS until the responder is dropped: answers queries for the service on the group, and direct ones
/// (from another port than 5353, such as a hub asking a Tailscale peer) to whoever asked, if that is on a private
/// network. None if the port can't be had.
///
/// Every `renew` the socket is swapped for a new one, joined on the networks there are then: Linux keeps a socket's
/// membership of an interface that has gone until the socket closes, up to 20 a socket (net.ipv4.igmp_max_memberships),
/// so a VPN that reconnects would soon leave one unable to join any. The new socket is bound before the old one closes,
/// so no query falls between them. Needs a tokio runtime.
pub fn respond(ad: Ad, udp: Arc<dyn Udp>, options: RespondOptions) -> Option<Responder> {
    let ad = Arc::new(ad);
    let address = options.address.clone();
    let (port, first) = answer_on(
        ad.clone(),
        udp.clone(),
        options.port.unwrap_or(MDNS_PORT),
        address.as_deref(),
    )
    .ok()?;
    let every = options.renew.unwrap_or(RENEW);
    let (renewed_tx, renewed) = watch::channel(0u64);
    let renewing = tokio::spawn(async move {
        let mut current = first;
        loop {
            tokio::time::sleep(every).await;
            // The port couldn't be had again: the old socket goes on.
            let Ok((_, next)) = answer_on(ad.clone(), udp.clone(), port, address.as_deref()) else {
                continue;
            };
            drop(std::mem::replace(&mut current, next));
            renewed_tx.send_modify(|n| *n += 1);
        }
    });
    Some(Responder {
        port,
        renewed,
        _renewing: Owned(renewing),
    })
}

/// What a host says of itself on `/api/health`.
#[derive(Debug, Clone, PartialEq)]
pub struct Probed {
    pub host_id: Option<String>,
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub capabilities: Vec<String>,
}

/// What a URL says on `/api/health` within the timeout, if it answers as a host does.
pub type Probe = Arc<dyn Fn(String, Duration) -> Boxed<'static, Option<Probed>> + Send + Sync>;

pub struct BrowseOptions {
    /// Where peers' mDNS answers.
    pub port: Option<u16>,
    /// The HTTP port Tailscale peers are tried on.
    pub http_port: u16,
    /// How long it gathers answers: `WAIT` when none (tests end it on what arrived).
    pub wait: Option<Boxed<'static, ()>>,
    /// Tests: ask these addresses directly instead of the group (from a port of our own, so the answers come to it).
    pub targets: Option<Vec<String>>,
    /// The online Tailscale peers, or none without Tailscale.
    pub peers: Option<Vec<Peer>>,
    pub probe: Probe,
}

/// What a browse found: the hosts, and whether Tailscale is up.
#[derive(Debug, Clone, PartialEq)]
pub struct Browsed {
    pub hosts: Vec<Found>,
    pub tailscale: bool,
}

/// Asks for hosts on the LAN and Tailscale, and gathers the answers for the wait.
pub async fn browse(o: BrowseOptions, udp: Arc<dyn Udp>) -> Browsed {
    let port = o.port.unwrap_or(MDNS_PORT);
    let peers = o.peers.clone().unwrap_or_default();
    let peer_ips: Vec<String> = {
        let mut seen = Vec::new();
        for p in &peers {
            if !seen.contains(&p.ip) {
                seen.push(p.ip.clone());
            }
        }
        seen
    };
    let mut found: Vec<(String, Found)> = Vec::new();
    let mut answered: HashSet<String> = HashSet::new();

    let mut heard = |m: UdpMessage, found: &mut Vec<(String, Found)>| {
        for (ip, h) in hosts_heard(&m.data, &m.address) {
            answered.insert(m.address.clone());
            let via = if peer_ips.contains(&ip) || is_tailscale(&ip) {
                FoundHostVia::Tailscale
            } else {
                FoundHostVia::Lan
            };
            // Once on each: a host on several networks answers on each of them.
            let key = format!("{} {}", h.host_id, via.as_str());
            if !found.iter().any(|(k, _)| *k == key) {
                found.push((
                    key,
                    Found {
                        host_id: Some(h.host_id),
                        name: h.name,
                        url: h.url,
                        via,
                        through: None,
                        version: h.version,
                        protocol: h.protocol,
                        capabilities: None,
                    },
                ));
            }
        }
    };

    // Tailscale peers on their HTTP port too, meanwhile: one whose firewall drops the unicast query is found that way.
    let probing = futures_util::future::join_all(peers.iter().map(|p| {
        let probe = o.probe.clone();
        let url = format!("http://{}:{}", p.ip, o.http_port);
        let p = p.clone();
        async move { (p, probe(url, WAIT).await) }
    }));
    let listening = async {
        let (tx, mut rx) = mpsc::unbounded_channel::<UdpMessage>();
        let mut keep: Vec<Arc<dyn UdpSocket>> = Vec::new();
        let mut forwarders = Vec::new();
        let mut listen = |b: Bound| {
            let tx = tx.clone();
            let mut messages = b.messages;
            keep.push(b.socket.clone());
            forwarders.push(Owned(tokio::spawn(async move {
                while let Some(m) = messages.recv().await {
                    if tx.send(m).is_err() {
                        break;
                    }
                }
            })));
            b.socket
        };
        // On the group, answers go to port 5353, so we listen there too (beside this host's own responder), on each
        // network.
        if o.targets.is_none()
            && let Ok(group) = udp.bind(MDNS_PORT, None)
        {
            let ips = lan_addresses(&udp.interfaces());
            let sock = listen(group);
            for ip in &ips {
                sock.join(MDNS_GROUP, ip);
            }
            sock.set_multicast_ttl(255);
            send_out(&*sock, &query(0), &ips, MDNS_PORT, MDNS_GROUP).await;
        }
        // Direct queries go from a port of our own, not 5353, so they're answered to it (RFC 6762 §6.7's legacy unicast).
        if let Ok(direct) = udp.bind(0, None) {
            let sock = listen(direct);
            let q = query(1);
            for t in o.targets.iter().flatten().chain(peer_ips.iter()) {
                sock.send(&q, port, t).await;
            }
        }
        drop(tx);
        let mut wait = o.wait.unwrap_or_else(|| Box::pin(tokio::time::sleep(WAIT)));
        let mut messages = Vec::new();
        loop {
            tokio::select! {
                biased;
                m = rx.recv() => match m {
                    Some(m) => messages.push(m),
                    None => { (&mut wait).await; break }
                },
                _ = &mut wait => break,
            }
        }
        // What had arrived by then counts too.
        while let Ok(m) = rx.try_recv() {
            messages.push(m);
        }
        drop(forwarders);
        drop(keep);
        messages
    };
    let (probed, messages) = tokio::join!(probing, listening);
    for m in messages {
        heard(m, &mut found);
    }
    for (p, h) in probed {
        let Some(h) = h else { continue };
        if answered.contains(&p.ip) {
            continue;
        }
        let url = format!("http://{}:{}", p.ip, o.http_port);
        let host = Found {
            host_id: h.host_id,
            name: p.name,
            url: url.clone(),
            via: FoundHostVia::Tailscale,
            through: None,
            version: h.version,
            protocol: h.protocol,
            capabilities: Some(h.capabilities),
        };
        match found.iter_mut().find(|(k, _)| *k == url) {
            Some((_, f)) => *f = host,
            None => found.push((url, host)),
        }
    }
    Browsed {
        hosts: found.into_iter().map(|(_, f)| f).collect(),
        tailscale: o.peers.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::dns::Interfaces;
    use super::super::udp::SystemUdp;
    use super::*;
    use std::sync::Mutex;

    // The responder and the browser (mdns.test.ts). Never on the real mDNS port or group: real sockets bind 127.0.0.1
    // on ports of their own, through a `Udp` that panics on 5353, on a multicast send or join, and on any address but
    // loopback, and sees no network interfaces (so nothing is joined or sent out of one); the multicast cases use a fake.

    const LOOPBACK: &str = "127.0.0.1";

    fn ad(host_id: &str, port: u16) -> Ad {
        Ad {
            host_id: host_id.into(),
            host_name: format!("name-{host_id}"),
            port,
            address: None,
            version: "1.2.3".into(),
            protocol: 1,
        }
    }

    /// A datagram that arrived, and the port it arrived on.
    type Arrival = (UdpMessage, u16);

    struct Guarded {
        inner: Arc<dyn UdpSocket>,
    }

    impl UdpSocket for Guarded {
        fn port(&self) -> u16 {
            self.inner.port()
        }
        fn send<'a>(&'a self, data: &'a [u8], port: u16, address: &'a str) -> Boxed<'a, ()> {
            assert!(
                port != MDNS_PORT && address == LOOPBACK,
                "a test tried to send to {address}:{port}"
            );
            self.inner.send(data, port, address)
        }
        fn send_via<'a>(&'a self, _: &'a [u8], _: u16, _: &'a str, _: &'a str) -> Boxed<'a, ()> {
            panic!("a test tried a multicast send")
        }
        fn join(&self, _: &str, _: &str) {
            panic!("a test tried to join a multicast group")
        }
        fn set_multicast_ttl(&self, _: u32) {
            panic!("a test tried to set a multicast TTL")
        }
    }

    /// Real sockets on loopback only, and every datagram that arrives (once it is on its way to the socket's reader).
    struct LoopbackUdp {
        arrived: mpsc::UnboundedSender<Arrival>,
    }

    impl Udp for LoopbackUdp {
        fn bind(&self, port: u16, address: Option<&str>) -> Result<Bound, String> {
            assert!(
                port != MDNS_PORT && (port == 0 || address == Some(LOOPBACK)),
                "a test tried to bind {address:?}:{port}"
            );
            // A port of its own is bound on loopback whatever was asked: nothing here listens on the network.
            let Bound {
                socket,
                mut messages,
            } = SystemUdp.bind(port, Some(LOOPBACK))?;
            let (tx, out) = mpsc::channel(1024);
            let arrived = self.arrived.clone();
            let to = socket.port();
            tokio::spawn(async move {
                while let Some(m) = messages.recv().await {
                    if tx.send(m.clone()).await.is_err() {
                        break;
                    }
                    let _ = arrived.send((m, to));
                }
            });
            Ok(Bound {
                socket: Arc::new(Guarded { inner: socket }),
                messages: out,
            })
        }
        fn interfaces(&self) -> Interfaces {
            vec![]
        }
    }

    fn loopback() -> (Arc<dyn Udp>, mpsc::UnboundedReceiver<Arrival>) {
        let (arrived, rx) = mpsc::unbounded_channel();
        (Arc::new(LoopbackUdp { arrived }), rx)
    }

    /// Resolves once `n` datagrams arrived anywhere but on port `not`.
    fn arrivals(
        mut rx: mpsc::UnboundedReceiver<Arrival>,
        n: usize,
        not: u16,
    ) -> Boxed<'static, ()> {
        Box::pin(async move {
            let mut seen = 0;
            while seen < n {
                match rx.recv().await {
                    Some((_, to)) if to != not => seen += 1,
                    Some(_) => {}
                    None => return,
                }
            }
        })
    }

    fn no_probe() -> Probe {
        Arc::new(|_, _| Box::pin(async { None }))
    }

    fn on_loopback() -> RespondOptions {
        RespondOptions {
            port: Some(0),
            address: Some(LOOPBACK.into()),
            renew: None,
        }
    }

    #[tokio::test]
    async fn a_query_on_localhost_finds_the_host_answering_there_once_however_often_it_answers() {
        let (udp, arrived) = loopback();
        let r = respond(ad("h1", 7999), udp.clone(), on_loopback()).unwrap();
        // The browser asks from a port of its own; its answers come there.
        let found = browse(
            BrowseOptions {
                port: Some(r.port),
                http_port: 1,
                wait: Some(arrivals(arrived, 2, r.port)),
                targets: Some(vec![LOOPBACK.into(), LOOPBACK.into()]),
                peers: None,
                probe: no_probe(),
            },
            udp,
        )
        .await;
        assert!(!found.tailscale);
        assert_eq!(
            found.hosts,
            vec![Found {
                host_id: Some("h1".into()),
                name: "name-h1".into(),
                url: "http://127.0.0.1:7999".into(),
                via: FoundHostVia::Lan,
                through: None,
                version: Some("1.2.3".into()),
                protocol: Some(1),
                capabilities: None,
            }]
        );
    }

    #[tokio::test]
    async fn queries_for_other_services_responses_and_nonsense_get_no_answer() {
        let (udp, arrived) = loopback();
        let r = respond(ad("h1", 7999), udp.clone(), on_loopback()).unwrap();
        let q = udp.bind(0, Some(LOOPBACK)).unwrap();
        // The same length of name, for another service.
        let mut other = query(0);
        let at = other.windows(9).position(|w| w == b"_huntaway").unwrap();
        other[at..at + 9].copy_from_slice(b"_otherone");
        for m in [other, response(&ad("x", 1), &[], 0), vec![b'x'; 600]] {
            q.socket.send(&m, r.port, LOOPBACK).await;
        }
        // Then a query it answers (with its id): the responder takes them in turn, so answers to the others would come
        // first.
        q.socket.send(&query(7), r.port, LOOPBACK).await;
        let mut arrived = arrived;
        let first = loop {
            let (m, to) = arrived.recv().await.unwrap();
            if to != r.port {
                break m;
            }
        };
        assert_eq!(parse(&first.data).map(|p| p.id), Some(7));
        drop(q);
    }

    fn probe_answering(asked: Arc<Mutex<Vec<String>>>, health: Probed) -> Probe {
        Arc::new(move |url, _| {
            asked.lock().unwrap().push(url);
            let health = health.clone();
            Box::pin(async move { Some(health) })
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_tailscale_peer_that_doesnt_answer_mdns_is_found_on_its_http_ports_health() {
        let (udp, _arrived) = loopback();
        // A UDP port nothing answers on.
        let quiet = udp.bind(0, Some(LOOPBACK)).unwrap();
        let asked = Arc::new(Mutex::new(vec![]));
        let health = Probed {
            host_id: Some("h9".into()),
            version: Some("0.1.0".into()),
            protocol: Some(1),
            capabilities: vec![],
        };
        let found = browse(
            BrowseOptions {
                port: Some(quiet.socket.port()),
                http_port: 7123,
                wait: None,
                targets: Some(vec![]),
                peers: Some(vec![Peer {
                    name: "box".into(),
                    ip: LOOPBACK.into(),
                }]),
                probe: probe_answering(asked.clone(), health),
            },
            udp,
        )
        .await;
        assert!(found.tailscale);
        assert_eq!(
            *asked.lock().unwrap(),
            vec!["http://127.0.0.1:7123".to_owned()]
        );
        assert_eq!(
            found.hosts,
            vec![Found {
                host_id: Some("h9".into()),
                name: "box".into(),
                url: "http://127.0.0.1:7123".into(),
                via: FoundHostVia::Tailscale,
                through: None,
                version: Some("0.1.0".into()),
                protocol: Some(1),
                capabilities: Some(vec![]),
            }]
        );
    }

    #[tokio::test]
    async fn a_tailscale_peer_that_answers_mdns_isnt_listed_again_from_its_http_port() {
        let (udp, arrived) = loopback();
        let r = respond(ad("h3", 7000), udp.clone(), on_loopback()).unwrap();
        let health = Probed {
            host_id: Some("h3".into()),
            version: Some("1.2.3".into()),
            protocol: Some(1),
            capabilities: vec![],
        };
        let found = browse(
            BrowseOptions {
                port: Some(r.port),
                http_port: 7123,
                wait: Some(arrivals(arrived, 1, r.port)),
                targets: Some(vec![]),
                peers: Some(vec![Peer {
                    name: "box".into(),
                    ip: LOOPBACK.into(),
                }]),
                probe: probe_answering(Arc::default(), health),
            },
            udp,
        )
        .await;
        let got: Vec<_> = found
            .hosts
            .iter()
            .map(|h| (h.host_id.as_deref(), h.url.as_str(), h.via))
            .collect();
        assert_eq!(
            got,
            vec![(Some("h3"), "http://127.0.0.1:7000", FoundHostVia::Tailscale)]
        );
    }

    // A socket keeps memberships of interfaces that have gone until it closes, and has room for 20: it's renewed.
    #[tokio::test(start_paused = true)]
    async fn a_responder_renews_its_socket_every_so_often_on_the_same_port_and_answers_all_along() {
        let (udp, arrived) = loopback();
        let arrived = Arc::new(tokio::sync::Mutex::new(arrived));
        let r = respond(ad("h4", 7004), udp.clone(), on_loopback()).unwrap();
        let port = r.port;
        let find = |wait: Option<Boxed<'static, ()>>| {
            browse(
                BrowseOptions {
                    port: Some(port),
                    http_port: 1,
                    wait,
                    targets: Some(vec![LOOPBACK.into()]),
                    peers: None,
                    probe: no_probe(),
                },
                udp.clone(),
            )
        };
        let one_answer = || -> Boxed<'static, ()> {
            let arrived = arrived.clone();
            Box::pin(async move {
                let mut rx = arrived.lock().await;
                while let Some((_, to)) = rx.recv().await {
                    if to != port {
                        return;
                    }
                }
            })
        };
        let mut renewed = r.renewed.clone();
        for i in 1..=3u64 {
            renewed.wait_for(|n| *n >= i).await.unwrap();
            let urls: Vec<String> = find(Some(one_answer()))
                .await
                .hosts
                .into_iter()
                .map(|h| h.url)
                .collect();
            assert_eq!(urls, vec!["http://127.0.0.1:7004".to_owned()]);
        }
        // Closed, it answers no more.
        drop(r);
        // The renewing task, then the answering one, stop as they are next run.
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
        assert_eq!(find(None).await.hosts, vec![]);
    }

    /// A socket whose datagrams go out of the interface set when they go, a moment after they are sent.
    struct FakeSocket {
        iface: Mutex<String>,
        out: mpsc::UnboundedSender<String>,
    }

    impl UdpSocket for FakeSocket {
        fn port(&self) -> u16 {
            MDNS_PORT
        }
        fn send<'a>(&'a self, _: &'a [u8], _: u16, _: &'a str) -> Boxed<'a, ()> {
            Box::pin(async {})
        }
        fn send_via<'a>(&'a self, _: &'a [u8], _: u16, _: &'a str, via: &'a str) -> Boxed<'a, ()> {
            Box::pin(async move {
                *self.iface.lock().unwrap() = via.to_owned();
                tokio::task::yield_now().await;
                let iface = self.iface.lock().unwrap().clone();
                let _ = self.out.send(iface);
            })
        }
        fn join(&self, _: &str, _: &str) {}
        fn set_multicast_ttl(&self, _: u32) {}
    }

    fn fake_socket(out: mpsc::UnboundedSender<String>) -> Arc<FakeSocket> {
        Arc::new(FakeSocket {
            iface: Mutex::default(),
            out,
        })
    }

    #[tokio::test]
    async fn multicast_goes_out_of_each_network_in_turn_not_all_of_it_out_of_the_last() {
        let (tx, mut out) = mpsc::unbounded_channel();
        let sock = fake_socket(tx);
        send_out(
            &*sock,
            &query(0),
            &["10.9.0.1".into(), "10.9.1.1".into()],
            MDNS_PORT,
            MDNS_GROUP,
        )
        .await;
        assert_eq!(out.recv().await.unwrap(), "10.9.0.1");
        assert_eq!(out.recv().await.unwrap(), "10.9.1.1");
    }

    struct FakeUdp {
        socket: Arc<FakeSocket>,
        incoming: Mutex<Option<mpsc::Receiver<UdpMessage>>>,
    }

    impl Udp for FakeUdp {
        fn bind(&self, _: u16, _: Option<&str>) -> Result<Bound, String> {
            Ok(Bound {
                socket: self.socket.clone(),
                messages: self.incoming.lock().unwrap().take().expect("bound once"),
            })
        }
        fn interfaces(&self) -> Interfaces {
            let iface = |a: &str| super::super::dns::InterfaceAddress {
                address: a.into(),
                ipv4: true,
                internal: false,
            };
            vec![
                ("eth0".into(), vec![iface("10.9.0.1")]),
                ("eth1".into(), vec![iface("10.9.1.1")]),
            ]
        }
    }

    #[tokio::test]
    async fn a_responders_answers_to_queries_that_come_together_dont_interleave() {
        let (tx, mut out) = mpsc::unbounded_channel();
        let (send, incoming) = mpsc::channel(8);
        let udp = Arc::new(FakeUdp {
            socket: fake_socket(tx),
            incoming: Mutex::new(Some(incoming)),
        });
        let _r = respond(ad("h5", 7005), udp, RespondOptions::default()).unwrap();
        // Two queries on the group at once.
        for _ in 0..2 {
            send.send(UdpMessage {
                data: query(0),
                address: "10.9.0.7".into(),
                port: MDNS_PORT,
            })
            .await
            .unwrap();
        }
        let mut sent = vec![];
        for _ in 0..4 {
            sent.push(out.recv().await.unwrap());
        }
        assert_eq!(sent, vec!["10.9.0.1", "10.9.1.1", "10.9.0.1", "10.9.1.1"]);
    }
}
