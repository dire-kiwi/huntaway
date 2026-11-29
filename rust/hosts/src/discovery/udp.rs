//! UDP sockets and the machine's network interfaces, for mDNS (apps/server/src/hosts/discovery/Udp.ts): behind a small
//! trait, so tests give real sockets on 127.0.0.1 or fakes. The real one is socket2 (address reuse, multicast) under a
//! tokio socket, and getifaddrs for the interfaces. A socket sends each multicast datagram out of the interface it names
//! (`send_via`), the interface set and the datagram sent together, one at a time.

use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::pin::Pin;
use std::sync::Arc;

use socket2::{Domain, Protocol, Socket as RawSocket, Type};
use tokio::sync::mpsc;

use super::dns::{InterfaceAddress, Interfaces};

/// A future of a socket's or a service's.
pub type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A datagram that arrived, and who sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct UdpMessage {
    pub data: Vec<u8>,
    pub address: String,
    pub port: u16,
}

/// A bound UDP socket; closed when the last of it (and its messages) is dropped.
pub trait UdpSocket: Send + Sync {
    /// The port it is bound to.
    fn port(&self) -> u16;
    /// Sends `data` to `address:port`, once it has gone (a failure is logged, not raised).
    fn send<'a>(&'a self, data: &'a [u8], port: u16, address: &'a str) -> Boxed<'a, ()>;
    /// Sends `data` to the multicast `group:port` out of the interface with address `via`, once it has gone.
    fn send_via<'a>(
        &'a self,
        data: &'a [u8],
        port: u16,
        group: &'a str,
        via: &'a str,
    ) -> Boxed<'a, ()>;
    /// Joins multicast `group` on the interface with address `via` (one joined already is no failure).
    fn join(&self, group: &str, via: &str);
    fn set_multicast_ttl(&self, ttl: u32);
}

/// A socket and what arrives on it, in order, for as long as it is open.
pub struct Bound {
    pub socket: Arc<dyn UdpSocket>,
    pub messages: mpsc::Receiver<UdpMessage>,
}

/// UDP and the machine's interfaces (`UdpShape`).
pub trait Udp: Send + Sync {
    /// A UDP socket on `port` (0: a free one), on `address` or every address, shared with other sockets on that port.
    fn bind(&self, port: u16, address: Option<&str>) -> Result<Bound, String>;
    /// This machine's network interfaces now.
    fn interfaces(&self) -> Interfaces;
}

/// How many datagrams wait unread before new ones are dropped.
const BACKLOG: usize = 1024;

/// The real UDP: socket2 under tokio, and getifaddrs.
pub struct SystemUdp;

struct SystemSocket {
    socket: Arc<tokio::net::UdpSocket>,
    port: u16,
    /// Holds a multicast interface from when it is set until its datagram has gone.
    sending: tokio::sync::Mutex<()>,
    reader: tokio::task::AbortHandle,
}

impl Drop for SystemSocket {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

fn ipv4(text: &str) -> Option<Ipv4Addr> {
    text.parse().ok()
}

impl UdpSocket for SystemSocket {
    fn port(&self) -> u16 {
        self.port
    }

    fn send<'a>(&'a self, data: &'a [u8], port: u16, address: &'a str) -> Boxed<'a, ()> {
        Box::pin(async move {
            let Some(ip) = ipv4(address) else {
                tracing::debug!("discovery: sending to {address}: not an IPv4 address");
                return;
            };
            if let Err(e) = self.socket.send_to(data, SocketAddrV4::new(ip, port)).await {
                tracing::debug!("discovery: sending to {address}: {e}");
            }
        })
    }

    fn send_via<'a>(
        &'a self,
        data: &'a [u8],
        port: u16,
        group: &'a str,
        via: &'a str,
    ) -> Boxed<'a, ()> {
        Box::pin(async move {
            let (Some(group), Some(via_ip)) = (ipv4(group), ipv4(via)) else {
                return;
            };
            let _held = self.sending.lock().await;
            let raw = socket2::SockRef::from(&*self.socket);
            if let Err(e) = raw.set_multicast_if_v4(&via_ip) {
                tracing::debug!("discovery: sending out of {via}: {e}");
                return;
            }
            if let Err(e) = self
                .socket
                .send_to(data, SocketAddrV4::new(group, port))
                .await
            {
                tracing::debug!("discovery: sending out of {via}: {e}");
            }
        })
    }

    fn join(&self, group: &str, via: &str) {
        let (Some(group), Some(via_ip)) = (ipv4(group), ipv4(via)) else {
            return;
        };
        // A socket's memberships are capped (net.ipv4.igmp_max_memberships, 20 by default); one joined already (two
        // addresses on one interface) fails too.
        if let Err(e) = self.socket.join_multicast_v4(group, via_ip) {
            tracing::debug!("discovery: joining mDNS on {via}: {e}");
        }
    }

    fn set_multicast_ttl(&self, ttl: u32) {
        let _ = self.socket.set_multicast_ttl_v4(ttl);
    }
}

impl Udp for SystemUdp {
    fn bind(&self, port: u16, address: Option<&str>) -> Result<Bound, String> {
        let ip = match address {
            None => Ipv4Addr::UNSPECIFIED,
            Some(a) => ipv4(a).ok_or_else(|| format!("{a} isn't an IPv4 address"))?,
        };
        let raw = RawSocket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
            .map_err(|e| e.to_string())?;
        // Node's `reuseAddr: true`: shared with other sockets on the port (this host's responder, a browse, avahi).
        raw.set_reuse_address(true).map_err(|e| e.to_string())?;
        raw.set_nonblocking(true).map_err(|e| e.to_string())?;
        raw.bind(&SocketAddr::V4(SocketAddrV4::new(ip, port)).into())
            .map_err(|e| e.to_string())?;
        let socket = tokio::net::UdpSocket::from_std(raw.into()).map_err(|e| e.to_string())?;
        let port = socket.local_addr().map_err(|e| e.to_string())?.port();
        let socket = Arc::new(socket);
        let (tx, messages) = mpsc::channel(BACKLOG);
        let reading = socket.clone();
        let reader = tokio::spawn(async move {
            let mut buf = vec![0u8; 65536];
            loop {
                match reading.recv_from(&mut buf).await {
                    Ok((n, from)) => {
                        let message = UdpMessage {
                            data: buf[..n].to_vec(),
                            address: from.ip().to_string(),
                            port: from.port(),
                        };
                        match tx.try_send(message) {
                            Err(mpsc::error::TrySendError::Closed(_)) => break,
                            _ => continue,
                        }
                    }
                    // An ICMP "port unreachable" for an earlier send, say: the socket goes on.
                    Err(_) => continue,
                }
            }
        })
        .abort_handle();
        Ok(Bound {
            socket: Arc::new(SystemSocket {
                socket,
                port,
                sending: tokio::sync::Mutex::new(()),
                reader,
            }),
            messages,
        })
    }

    fn interfaces(&self) -> Interfaces {
        system_interfaces()
    }
}

/// The machine's interfaces and their IPv4 and IPv6 addresses, by name in the order getifaddrs lists them.
pub fn system_interfaces() -> Interfaces {
    let mut out: Interfaces = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list we read and then free with freeifaddrs.
    if unsafe { libc::getifaddrs(&mut list) } != 0 {
        return out;
    }
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is a node of the list getifaddrs gave, which stays valid until freeifaddrs.
        let ifa = unsafe { &*at };
        at = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
            continue;
        }
        // SAFETY: a nul-terminated name and an address of the family it says, as getifaddrs gives them.
        let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
            .to_string_lossy()
            .into_owned();
        let family = unsafe { (*ifa.ifa_addr).sa_family } as i32;
        let address = match family {
            libc::AF_INET => {
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                Some((
                    Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)).to_string(),
                    true,
                ))
            }
            libc::AF_INET6 => {
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                Some((
                    std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr).to_string(),
                    false,
                ))
            }
            _ => None,
        };
        let Some((address, ipv4)) = address else {
            continue;
        };
        let internal = ifa.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
        let entry = InterfaceAddress {
            address,
            ipv4,
            internal,
        };
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some((_, list)) => list.push(entry),
            None => out.push((name, vec![entry])),
        }
    }
    // SAFETY: the list getifaddrs gave, freed once.
    unsafe { libc::freeifaddrs(list) };
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_has_a_loopback_interface() {
        let all = system_interfaces();
        assert!(
            all.iter()
                .any(|(_, list)| list.iter().any(|a| a.internal && a.address == "127.0.0.1")),
            "{all:?}"
        );
    }

    #[tokio::test]
    async fn two_sockets_on_loopback_talk() {
        let udp = SystemUdp;
        let a = udp.bind(0, Some("127.0.0.1")).unwrap();
        let mut b = udp.bind(0, Some("127.0.0.1")).unwrap();
        a.socket.send(b"hi", b.socket.port(), "127.0.0.1").await;
        let got = b.messages.recv().await.unwrap();
        assert_eq!(
            (got.data.as_slice(), got.address.as_str(), got.port),
            (&b"hi"[..], "127.0.0.1", a.socket.port())
        );
    }
}
