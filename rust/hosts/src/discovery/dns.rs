//! mDNS for finding hosts (apps/server/src/hosts/discovery/dns.ts; inventory 05 §2.4, §3.5): DNS-SD service
//! `_huntaway._tcp.local` (RFC 6762/6763), as much of a DNS message as that needs, written by hand as plain functions.
//! A host says how to reach it (its id, name, HTTP port, version and RPC protocol) and never its token. Byte for byte the
//! TypeScript's messages, so a TypeScript host and a Rust one find each other.

use std::collections::BTreeMap;

use huntaway_protocol::rpc::hub::FoundHostVia;
use serde::Deserialize;

pub const MDNS_PORT: u16 = 5353;
pub const MDNS_GROUP: &str = "224.0.0.251";
pub const SERVICE: &str = "_huntaway._tcp.local";
const TTL: u32 = 120;
pub const A: u16 = 1;
pub const PTR: u16 = 12;
pub const TXT: u16 = 16;
pub const SRV: u16 = 33;
const ANY: u16 = 255;

/// What a host says about itself: how to reach it, not how to get in.
#[derive(Debug, Clone, PartialEq)]
pub struct Ad {
    pub host_id: String,
    pub host_name: String,
    pub port: u16,
    /// The address it listens on, when it listens on one only (`--host 192.168.1.5`).
    pub address: Option<String>,
    pub version: String,
    /// The RPC protocol it speaks.
    pub protocol: i64,
}

/// A host found, before it is marked linked or not (`Found`: `FoundHost` without `linked`).
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub host_id: Option<String>,
    pub name: String,
    pub url: String,
    pub via: FoundHostVia,
    /// For `mesh`: the linked host that links it.
    pub through: Option<String>,
    pub version: Option<String>,
    pub protocol: Option<i64>,
    pub capabilities: Option<Vec<String>>,
}

/// A host a response advertises, before it is known how it was found (`Omit<Found, "via">`).
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub host_id: String,
    pub name: String,
    pub url: String,
    pub version: Option<String>,
    pub protocol: Option<i64>,
}

/// A network interface's address, as Node's `os.networkInterfaces()` gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceAddress {
    pub address: String,
    pub ipv4: bool,
    pub internal: bool,
}

/// The machine's interfaces by name, in the order they were listed.
pub type Interfaces = Vec<(String, Vec<InterfaceAddress>)>;

fn ipv4_num(ip: &str) -> Option<u32> {
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut n: u32 = 0;
    for p in parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // `\d+` then `Number(p) > 255`: leading zeros are fine, any length of digits is read as a number.
        let v: u64 = p.trim_start_matches('0').parse().unwrap_or(0);
        if p.trim_start_matches('0').len() > 3 || v > 255 {
            return None;
        }
        n = (n << 8) | v as u32;
    }
    Some(n)
}

fn in_net(ip: &str, net: &str, bits: u32) -> bool {
    let a = ipv4_num(ip.strip_prefix("::ffff:").unwrap_or(ip));
    let (Some(a), Some(n)) = (a, ipv4_num(net)) else {
        return false;
    };
    let mask = if bits == 0 {
        0
    } else {
        u32::MAX << (32 - bits)
    };
    (a & mask) == (n & mask)
}

/// Tailscale's addresses (the CGNAT range it hands out).
pub fn is_tailscale(ip: &str) -> bool {
    in_net(ip, "100.64.0.0", 10)
}

const PRIVATE: &[(&str, u32)] = &[
    ("127.0.0.0", 8),
    ("10.0.0.0", 8),
    ("172.16.0.0", 12),
    ("192.168.0.0", 16),
    ("169.254.0.0", 16),
];

/// Addresses a direct (unicast) query is answered from: loopback, private networks, link-local and Tailscale.
pub fn is_private(ip: &str) -> bool {
    PRIVATE.iter().any(|(net, bits)| in_net(ip, net, *bits)) || is_tailscale(ip)
}

/// Bridges for containers and VMs on this machine, which no other machine is on.
fn is_bridge(name: &str) -> bool {
    [
        "docker", "br-", "veth", "virbr", "vnet", "cni", "flannel", "podman", "lxc", "lxd",
        "vmnet", "vboxnet",
    ]
    .iter()
    .any(|p| name.starts_with(p))
}

/// This machine's IPv4 addresses that multicast goes out on: not loopback, Tailscale or container bridges.
pub fn lan_addresses(ifaces: &Interfaces) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (name, list) in ifaces {
        if is_bridge(name) {
            continue;
        }
        for i in list {
            if i.ipv4 && !i.internal && !is_tailscale(&i.address) && !out.contains(&i.address) {
                out.push(i.address.clone());
            }
        }
    }
    out
}

// ---------- DNS messages, as much of them as DNS-SD needs ----------

/// A label or TXT string: its length, then its bytes (at most 63 for a label, 255 for a string). Cut by bytes, as
/// `TextEncoder`'s output is.
fn counted(out: &mut Vec<u8>, text: &str, max: usize) {
    let bytes = &text.as_bytes()[..text.len().min(max)];
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
}

fn encode_name(out: &mut Vec<u8>, name: &str) {
    for p in name.split('.').filter(|p| !p.is_empty()) {
        counted(out, p, 63);
    }
    out.push(0);
}

fn name_bytes(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    encode_name(&mut out, name);
    out
}

/// A DNS record in a message: its name, type and data, and what is read of the types used here.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Record {
    pub name: String,
    pub kind: u16,
    pub ptr: Option<String>,
    pub srv: Option<(u16, String)>,
    pub txt: Option<BTreeMap<String, String>>,
    pub a: Option<String>,
}

/// A DNS message as read: its id, whether it is a response, its questions' (name, type)s and its records.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub id: u16,
    pub response: bool,
    pub questions: Vec<(String, u16)>,
    pub records: Vec<Record>,
}

/// Reading ran off the end of the message, or a name looped.
struct NotDns;

fn byte_at(msg: &[u8], at: usize) -> Result<u8, NotDns> {
    msg.get(at).copied().ok_or(NotDns)
}

fn read_u16(msg: &[u8], at: usize) -> Result<u16, NotDns> {
    Ok(((byte_at(msg, at)? as u16) << 8) | byte_at(msg, at + 1)? as u16)
}

/// A label's text, as `TextDecoder` reads it (bad UTF-8 replaced); the label cut short at the end of the message.
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The name at `start` (following compression pointers), and where what follows it starts.
fn read_name(msg: &[u8], start: usize) -> Result<(String, usize), NotDns> {
    let mut labels: Vec<String> = Vec::new();
    let mut at = start;
    let mut end: Option<usize> = None;
    for _ in 0..64 {
        let len = byte_at(msg, at)? as usize;
        if len == 0 {
            return Ok((labels.join("."), end.unwrap_or(at + 1)));
        }
        if len & 0xc0 == 0xc0 {
            if end.is_none() {
                end = Some(at + 2);
            }
            at = ((len & 0x3f) << 8) | byte_at(msg, at + 1)? as usize;
            continue;
        }
        let from = (at + 1).min(msg.len());
        let to = (at + 1 + len).min(msg.len());
        labels.push(text(&msg[from..to]));
        at += 1 + len;
    }
    Err(NotDns)
}

fn rr(out: &mut Vec<u8>, name: &str, kind: u16, data: &[u8], flush: bool) {
    encode_name(out, name);
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&(if flush { 0x8001u16 } else { 1 }).to_be_bytes());
    out.extend_from_slice(&TTL.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

fn message(id: u16, flags: u16, questions: &[Vec<u8>], answers: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for n in [
        id,
        flags,
        questions.len() as u16,
        answers.len() as u16,
        0,
        0,
    ] {
        out.extend_from_slice(&n.to_be_bytes());
    }
    for q in questions.iter().chain(answers) {
        out.extend_from_slice(q);
    }
    out
}

/// A query for the service's instances.
pub fn query(id: u16) -> Vec<u8> {
    let mut q = name_bytes(SERVICE);
    q.extend_from_slice(&PTR.to_be_bytes());
    q.extend_from_slice(&1u16.to_be_bytes());
    message(id, 0, &[q], &[])
}

/// The first `n` UTF-16 code units of `s`, as JavaScript's `slice(0, n)` (a pair cut in half is dropped, not mangled).
fn js_slice(s: &str, n: usize) -> String {
    let mut units = 0;
    let mut out = String::new();
    for c in s.chars() {
        units += c.len_utf16();
        if units > n {
            break;
        }
        out.push(c);
    }
    out
}

/// JavaScript's `trim()`: white space and line terminators at either end.
fn js_trim(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// The DNS-SD label for a host: its name and the start of its id, so two hosts called the same still differ.
fn instance(ad: &Ad) -> String {
    let name = js_slice(&ad.host_name.replace('.', " "), 40);
    let name = match js_trim(&name) {
        "" => "huntaway",
        n => n,
    };
    format!("{name} {}.{SERVICE}", js_slice(&ad.host_id, 8))
}

/// The answer advertising `ad`: PTR, SRV, TXT, and an A record for each of `addresses` (or its own address).
pub fn response(ad: &Ad, addresses: &[String], id: u16) -> Vec<u8> {
    let inst = instance(ad);
    let target = format!("huntaway-{}.local", js_slice(&ad.host_id, 8));
    let mut txt: Vec<(&str, String)> = vec![
        ("id", ad.host_id.clone()),
        ("name", ad.host_name.clone()),
        ("v", ad.version.clone()),
        ("proto", ad.protocol.to_string()),
    ];
    if let Some(address) = &ad.address {
        txt.push(("address", address.clone()));
    }
    let own = ad.address.as_ref().map(|a| vec![a.clone()]);
    let mut answers = Vec::new();
    let mut ptr = Vec::new();
    rr(&mut ptr, SERVICE, PTR, &name_bytes(&inst), false);
    answers.push(ptr);
    let mut srv_data = vec![0, 0, 0, 0];
    srv_data.extend_from_slice(&ad.port.to_be_bytes());
    encode_name(&mut srv_data, &target);
    let mut srv = Vec::new();
    rr(&mut srv, &inst, SRV, &srv_data, true);
    answers.push(srv);
    let mut txt_data = Vec::new();
    for (k, v) in &txt {
        counted(&mut txt_data, &format!("{k}={v}"), 255);
    }
    let mut txt_rr = Vec::new();
    rr(&mut txt_rr, &inst, TXT, &txt_data, true);
    answers.push(txt_rr);
    for ip in own.as_deref().unwrap_or(addresses) {
        if let Some(n) = ipv4_num(ip) {
            let mut a = Vec::new();
            rr(&mut a, &target, A, &n.to_be_bytes(), true);
            answers.push(a);
        }
    }
    message(id, 0x8400, &[], &answers)
}

fn read_record(msg: &[u8], at: usize) -> Result<(Record, usize), NotDns> {
    let (name, next) = read_name(msg, at)?;
    let kind = read_u16(msg, next)?;
    let len = read_u16(msg, next + 8)? as usize;
    let start = next + 10;
    if start + len > msg.len() {
        return Err(NotDns);
    }
    let data = &msg[start..start + len];
    let end = start + len;
    let mut r = Record {
        name,
        kind,
        ..Record::default()
    };
    match kind {
        PTR => r.ptr = Some(read_name(msg, start)?.0),
        SRV => r.srv = Some((read_u16(msg, start + 4)?, read_name(msg, start + 6)?.0)),
        A if len == 4 => {
            r.a = Some(format!("{}.{}.{}.{}", data[0], data[1], data[2], data[3]));
        }
        TXT => {
            let mut txt = BTreeMap::new();
            let mut j = 0;
            while j < len {
                let n = data[j] as usize;
                let s = text(&data[(j + 1).min(len)..(j + 1 + n).min(len)]);
                j += 1 + n;
                if let Some(eq) = s.find('=')
                    && eq > 0
                {
                    txt.insert(s[..eq].to_lowercase(), s[eq + 1..].to_owned());
                }
            }
            r.txt = Some(txt);
        }
        _ => {}
    }
    Ok((r, end))
}

/// A DNS message read, or none for one that isn't (too short, running off its end, names that loop).
pub fn parse(msg: &[u8]) -> Option<Message> {
    if msg.len() < 12 {
        return None;
    }
    let go = || -> Result<Message, NotDns> {
        let id = read_u16(msg, 0)?;
        let flags = read_u16(msg, 2)?;
        let qd = read_u16(msg, 4)?;
        let count =
            read_u16(msg, 6)? as usize + read_u16(msg, 8)? as usize + read_u16(msg, 10)? as usize;
        let mut at = 12;
        let mut questions = Vec::new();
        for _ in 0..qd {
            let (name, next) = read_name(msg, at)?;
            questions.push((name, read_u16(msg, next)?));
            at = next + 4;
        }
        let mut records = Vec::new();
        for _ in 0..count {
            let (record, next) = read_record(msg, at)?;
            records.push(record);
            at = next;
        }
        Ok(Message {
            id,
            response: flags & 0x8000 != 0,
            questions,
            records,
        })
    };
    go().ok()
}

/// `ip` as a dotted IPv4 address (an IPv4-mapped IPv6 one unwrapped), or none for anything else.
fn as_ipv4(ip: &str) -> Option<String> {
    let plain = ip.strip_prefix("::ffff:").unwrap_or(ip);
    ipv4_num(plain).map(|_| plain.to_owned())
}

/// `Number(text)` when it is an integer (`Number.isInteger`): decimal text (an exponent allowed, white space around it),
/// or hex, octal or binary, as JavaScript reads it.
fn js_integer(text: &str) -> Option<i64> {
    let t = js_trim(text);
    if t.is_empty() {
        return Some(0);
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return i64::from_str_radix(rest, radix).ok();
        }
    }
    if !t
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
    {
        return None;
    }
    let n: f64 = t.parse().ok()?;
    (n.is_finite() && n.fract() == 0.0).then_some(n as i64)
}

/// The hosts a response advertises, each with the address it is reached at: the one its TXT record's `address=` names
/// when that is an IPv4 address, else `from` (the sender). The TXT record comes from anyone on the network, so nothing
/// else of it goes into a URL; a sender that is not IPv4 is skipped.
pub fn hosts_heard(msg: &[u8], from: &str) -> Vec<(String, Heard)> {
    let Some(p) = parse(msg) else {
        return vec![];
    };
    if !p.response {
        return vec![];
    }
    let mut out = Vec::new();
    for ptr in &p.records {
        let Some(target) = &ptr.ptr else { continue };
        if ptr.kind != PTR || ptr.name.to_lowercase() != SERVICE {
            continue;
        }
        let inst = target.to_lowercase();
        let srv = p
            .records
            .iter()
            .find(|r| r.srv.is_some() && r.name.to_lowercase() == inst)
            .and_then(|r| r.srv.clone());
        let txt = p
            .records
            .iter()
            .find(|r| r.txt.is_some() && r.name.to_lowercase() == inst)
            .and_then(|r| r.txt.clone());
        let (Some((port, _)), Some(txt)) = (srv, txt) else {
            continue;
        };
        let Some(id) = txt.get("id").filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(ip) =
            as_ipv4(txt.get("address").map(String::as_str).unwrap_or("")).or_else(|| as_ipv4(from))
        else {
            continue;
        };
        let protocol = txt
            .get("proto")
            .filter(|p| !p.is_empty())
            .and_then(|p| js_integer(p));
        out.push((
            ip.clone(),
            Heard {
                host_id: id.clone(),
                name: txt
                    .get("name")
                    .filter(|n| !n.is_empty())
                    .unwrap_or(id)
                    .clone(),
                url: format!("http://{ip}:{port}"),
                version: txt.get("v").filter(|v| !v.is_empty()).cloned(),
                protocol,
            },
        ));
    }
    out
}

/// The hosts a response advertises (`hosts_heard` without where each was heard).
pub fn hosts_in(msg: &[u8], from: &str) -> Vec<Heard> {
    hosts_heard(msg, from).into_iter().map(|(_, h)| h).collect()
}

/// Whether a message is a query for the service (or for anything, as `ANY`).
pub fn asks_for_us(p: &Message) -> bool {
    !p.response
        && p.questions
            .iter()
            .any(|(name, kind)| name.to_lowercase() == SERVICE && (*kind == PTR || *kind == ANY))
}

// ---------- Tailscale ----------

/// A Tailscale peer that's online.
#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    pub name: String,
    pub ip: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Status {
    #[serde(default)]
    peer: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct StatusPeer {
    #[serde(default)]
    online: Option<bool>,
    #[serde(default, rename = "TailscaleIPs")]
    tailscale_ips: Option<Vec<String>>,
    #[serde(default, rename = "DNSName")]
    dns_name: Option<String>,
    #[serde(default)]
    host_name: Option<String>,
}

/// The online peers in `tailscale status --json`'s output; none for output that isn't that.
pub fn parse_tailscale_status(text: &str) -> Option<Vec<Peer>> {
    let status: Status = huntaway_protocol::json_text::from_str(text).ok()?;
    let mut out = Vec::new();
    for value in status.peer.unwrap_or_default().into_values() {
        let p: StatusPeer = serde_json::from_value(value).ok()?;
        if p.online != Some(true) {
            continue;
        }
        let Some(ip) = p
            .tailscale_ips
            .unwrap_or_default()
            .into_iter()
            .find(|a| ipv4_num(a).is_some())
        else {
            continue;
        };
        let dns = p
            .dns_name
            .as_deref()
            .map(|d| d.split('.').next().unwrap_or("").to_owned())
            .unwrap_or_default();
        let name = if !dns.is_empty() {
            dns
        } else {
            p.host_name
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| ip.clone())
        };
        out.push(Peer { name, ip });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The old discovery.test.ts's pure cases (dns.test.ts): the DNS-SD record, which addresses are answered and used,
    // Tailscale's status.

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

    fn with_address(mut a: Ad, address: &str) -> Ad {
        a.address = Some(address.into());
        a
    }

    #[test]
    fn an_advertisement_reads_back_as_the_host_at_the_address_it_came_from() {
        let msg = response(&ad("0123456789abcdef", 7999), &["192.168.1.20".into()], 0);
        let p = parse(&msg).unwrap();
        assert!(p.response);
        assert_eq!(
            p.records.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![12, 33, 16, 1]
        );
        assert_eq!(p.records[3].a.as_deref(), Some("192.168.1.20"));
        assert_eq!(
            hosts_in(&msg, "10.0.0.5"),
            vec![Heard {
                host_id: "0123456789abcdef".into(),
                name: "name-0123456789abcdef".into(),
                url: "http://10.0.0.5:7999".into(),
                version: Some("1.2.3".into()),
                protocol: Some(1),
            }]
        );
        // A query isn't a response, and nonsense is nothing.
        assert_eq!(hosts_in(&query(0), "10.0.0.5"), vec![]);
        assert_eq!(
            hosts_in(b"hello there, this is not DNS", "10.0.0.5"),
            vec![]
        );
        assert_eq!(
            parse(&query(0)).unwrap().questions,
            vec![(SERVICE.to_owned(), 12)]
        );
        // Cut short, it is no message at all.
        assert!(parse(&msg[..msg.len() - 3]).is_none());
    }

    #[test]
    fn the_records_are_the_typescripts_bytes() {
        // dns.ts's `query()`, `response(ad("0123456789abcdef", 7999), ["192.168.1.20"])`, and a response with id 7 for
        // a host on one address with a dotted, non-ASCII name (node, as hex: ts-records.hex).
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let ts: Vec<&str> = include_str!("ts-records.hex").lines().collect();
        assert_eq!(hex(&query(0)), ts[0]);
        assert_eq!(
            hex(&response(
                &ad("0123456789abcdef", 7999),
                &["192.168.1.20".into()],
                0
            )),
            ts[1]
        );
        let other = Ad {
            host_id: "h2".into(),
            host_name: "a.b.\u{fc} host".into(),
            port: 7878,
            address: Some("192.168.1.9".into()),
            version: "0.1.0".into(),
            protocol: 3,
        };
        assert_eq!(hex(&response(&other, &["10.0.0.1".into()], 7)), ts[2]);
    }

    #[test]
    fn a_host_that_listens_on_one_address_gives_that_address() {
        let msg = response(&with_address(ad("h2", 7878), "192.168.1.9"), &[], 0);
        assert_eq!(hosts_in(&msg, "10.0.0.5")[0].url, "http://192.168.1.9:7878");
    }

    // Review of HE-6: the TXT record's `address=` is anyone's on the network.
    #[test]
    fn an_address_that_isnt_ipv4_is_not_taken_the_host_is_where_it_was_heard_from() {
        for address in [
            "a b",
            "[",
            "::1",
            "x/y@z",
            "evil.example",
            "1.2.3.4/x",
            "999.1.1.1",
        ] {
            let heard = hosts_heard(
                &response(&with_address(ad("h4", 7878), address), &[], 0),
                "10.0.0.5",
            );
            let got: Vec<(String, String)> = heard.into_iter().map(|(ip, h)| (ip, h.url)).collect();
            assert_eq!(
                got,
                vec![("10.0.0.5".to_owned(), "http://10.0.0.5:7878".to_owned())],
                "{address}"
            );
        }
        // An IPv4-mapped sender is its IPv4 address; one that is no IPv4 address at all is not listed.
        assert_eq!(
            hosts_in(&response(&ad("h5", 7878), &[], 0), "::ffff:10.0.0.6")[0].url,
            "http://10.0.0.6:7878"
        );
        assert_eq!(
            hosts_in(
                &response(&with_address(ad("h6", 7878), "["), &[], 0),
                "fe80::1"
            ),
            vec![]
        );
    }

    #[test]
    fn the_record_never_carries_more_than_how_to_reach_the_host() {
        let text = String::from_utf8_lossy(&response(&ad("h3", 7000), &["10.0.0.1".into()], 0))
            .into_owned();
        for key in ["id=h3", "name=name-h3", "v=1.2.3", "proto=1"] {
            assert!(text.contains(key), "{key}");
        }
        assert!(!text.contains("token"));
    }

    fn iface(address: &str, internal: bool) -> InterfaceAddress {
        InterfaceAddress {
            address: address.into(),
            ipv4: true,
            internal,
        }
    }

    #[test]
    fn only_direct_queries_from_private_loopback_and_tailscale_addresses_are_answered() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.20.0.1",
            "192.168.0.5",
            "169.254.1.1",
            "100.101.102.103",
            "::ffff:192.168.1.2",
        ] {
            assert!(is_private(ip), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "100.128.0.1", "::1", "fe80::1"] {
            assert!(!is_private(ip), "{ip}");
        }
    }

    #[test]
    fn multicast_goes_out_on_each_ipv4_network_but_loopback_and_tailscale() {
        let ifaces: Interfaces = vec![
            ("lo".into(), vec![iface("127.0.0.1", true)]),
            (
                "eth0".into(),
                vec![
                    iface("192.168.1.20", false),
                    InterfaceAddress {
                        address: "fe80::1".into(),
                        ipv4: false,
                        internal: false,
                    },
                ],
            ),
            ("wlan0".into(), vec![iface("10.0.5.7", false)]),
            ("tailscale0".into(), vec![iface("100.100.1.2", false)]),
            ("docker0".into(), vec![iface("172.17.0.1", false)]),
            ("br-1d1ed880e0f0".into(), vec![iface("172.27.0.1", false)]),
        ];
        assert_eq!(lan_addresses(&ifaces), vec!["192.168.1.20", "10.0.5.7"]);
    }

    #[test]
    fn tailscale_status_online_peers_by_their_magicdns_name_with_their_ipv4_address() {
        let peers = parse_tailscale_status(
            r#"{
      "Self": { "HostName": "me", "TailscaleIPs": ["100.64.0.1"], "Online": true },
      "Peer": {
        "a": { "HostName": "Desk Top", "DNSName": "desktop.tail1234.ts.net.", "TailscaleIPs": ["100.64.0.2", "fd7a:115c::2"], "Online": true },
        "b": { "HostName": "phone", "DNSName": "phone.tail1234.ts.net.", "TailscaleIPs": ["100.64.0.3"], "Online": false },
        "c": { "HostName": "nas", "TailscaleIPs": ["fd7a:115c::4", "100.64.0.4"], "Online": true }
      }
    }"#,
        );
        assert_eq!(
            peers,
            Some(vec![
                Peer {
                    name: "desktop".into(),
                    ip: "100.64.0.2".into()
                },
                Peer {
                    name: "nas".into(),
                    ip: "100.64.0.4".into()
                },
            ])
        );
        assert_eq!(parse_tailscale_status("not json"), None);
        assert_eq!(parse_tailscale_status("{}"), Some(vec![]));
    }

    #[test]
    fn names_that_loop_or_run_off_the_end_are_not_dns() {
        // A question whose name points at itself.
        let mut msg = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        msg.extend_from_slice(&[0xc0, 12, 0, 12, 0, 1]);
        assert!(parse(&msg).is_none());
        assert!(parse(&[0; 11]).is_none());
    }
}
