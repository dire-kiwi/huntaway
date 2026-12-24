//! The little of DNS that finding hosts with mDNS takes: asking for `_huntaway._tcp.local`, answering for this host, and
//! reading both.

use std::net::Ipv4Addr;

use crate::contract::types::FoundHost;
use crate::platform::text::{cut_at, head, some};

pub const MDNS_PORT: u16 = 5353;
pub const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const SERVICE: &str = "_huntaway._tcp.local";
const TTL: u32 = 120;
const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;
const ANY: u16 = 255;

/// What a host says of itself.
#[derive(Clone, Debug, Default)]
pub struct Ad {
    pub host_id: String,
    pub host_name: String,
    pub port: u16,
    /// The one address it is reached at, when it isn't at each it has.
    pub address: Option<Ipv4Addr>,
    pub version: String,
    pub protocol: i64,
}

#[derive(Debug, Default)]
pub struct Message {
    pub id: u16,
    pub is_response: bool,
    questions: Vec<(String, u16)>,
    records: Vec<Record>,
}
#[derive(Debug)]
struct Record {
    name: String,
    data: Data,
}
#[derive(Debug)]
enum Data {
    Ptr(String),
    Srv(u16),
    Txt(Vec<(String, String)>),
    Other,
}

fn name(name: &str) -> Vec<u8> {
    let mut out = vec![];
    for part in name.split('.').filter(|p| !p.is_empty()) {
        counted(&mut out, part, 63);
    }
    out.push(0);
    out
}
fn counted(out: &mut Vec<u8>, text: &str, max: u8) {
    let bytes = cut_at(text, max.into()).as_bytes();
    out.push(u8::try_from(bytes.len()).unwrap_or(max));
    out.extend(bytes);
}
fn numbers(out: &mut Vec<u8>, numbers: &[u16]) {
    for n in numbers {
        out.extend(n.to_be_bytes());
    }
}
fn record(out: &mut Vec<u8>, of: &str, kind: u16, data: &[u8], is_only: bool) {
    out.extend(name(of));
    numbers(out, &[kind, if is_only { 0x8001 } else { 1 }]);
    out.extend(TTL.to_be_bytes());
    numbers(out, &[u16::try_from(data.len()).unwrap_or(u16::MAX)]);
    out.extend(data);
}

/// Asks which hosts there are.
pub fn query(id: u16) -> Vec<u8> {
    let mut out = vec![];
    numbers(&mut out, &[id, 0, 1, 0, 0, 0]);
    out.extend(name(SERVICE));
    numbers(&mut out, &[PTR, 1]);
    out
}
/// This host's answer.
pub fn response(ad: &Ad, addresses: &[Ipv4Addr], id: u16) -> Vec<u8> {
    let short = head(&ad.host_id, 8);
    let shown = ad.host_name.replace('.', " ");
    let instance = format!("{} {short}.{SERVICE}", some(head(&shown, 40)).unwrap_or_else(|| "huntaway".into()));
    let target = format!("huntaway-{short}.local");
    let mut texts = vec![("id", ad.host_id.clone()), ("name", ad.host_name.clone()), ("v", ad.version.clone()), ("proto", ad.protocol.to_string())];
    texts.extend(ad.address.map(|a| ("address", a.to_string())));
    let mut text = vec![];
    for (key, value) in texts {
        counted(&mut text, &format!("{key}={value}"), 255);
    }
    let mut service = vec![];
    numbers(&mut service, &[0, 0, ad.port]);
    service.extend(name(&target));
    let own = ad.address.map(|a| vec![a]);
    let addresses = own.as_deref().unwrap_or(addresses);

    let mut out = vec![];
    numbers(&mut out, &[id, 0x8400, 0, u16::try_from(3 + addresses.len()).unwrap_or(3), 0, 0]);
    record(&mut out, SERVICE, PTR, &name(&instance), false);
    record(&mut out, &instance, SRV, &service, true);
    record(&mut out, &instance, TXT, &text, true);
    for address in addresses {
        record(&mut out, &target, A, &address.octets(), true);
    }
    out
}

fn number(message: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]))
}
/// The name there, and what comes after it.
fn read_name(message: &[u8], start: usize) -> Option<(String, usize)> {
    let (mut labels, mut at, mut end) = (vec![], start, None);
    // A name may go on elsewhere, but not forever.
    for _ in 0..64 {
        let length = usize::from(*message.get(at)?);
        if length == 0 {
            return Some((labels.join("."), end.unwrap_or(at + 1)));
        }
        if length & 0xc0 == 0xc0 {
            end.get_or_insert(at + 2);
            at = usize::from(number(message, at)? & 0x3fff);
        } else {
            labels.push(String::from_utf8_lossy(message.get(at + 1..=at + length)?).into_owned());
            at += 1 + length;
        }
    }
    None
}
fn read_record(message: &[u8], at: usize) -> Option<(Record, usize)> {
    let (name, next) = read_name(message, at)?;
    let kind = number(message, next)?;
    let start = next + 10;
    let end = start + usize::from(number(message, next + 8)?);
    let data = message.get(start..end)?;
    let data = match kind {
        PTR => Data::Ptr(read_name(message, start)?.0),
        SRV => Data::Srv(number(data, 4)?),
        TXT => {
            let (mut texts, mut at) = (vec![], 0);
            while at < data.len() {
                let length = usize::from(data[at]);
                let text = String::from_utf8_lossy(&data[at + 1..data.len().min(at + 1 + length)]).into_owned();
                at += 1 + length;
                if let Some((key, value)) = text.split_once('=').filter(|(key, _)| !key.is_empty()) {
                    texts.push((key.to_lowercase(), value.to_owned()));
                }
            }
            Data::Txt(texts)
        }
        _ => Data::Other,
    };
    Some((Record { name, data }, end))
}
pub fn parse(message: &[u8]) -> Option<Message> {
    let mut out = Message { id: number(message, 0)?, is_response: number(message, 2)? & 0x8000 != 0, ..Message::default() };
    let count = [6, 8, 10].iter().map(|at| number(message, *at).map(u32::from)).sum::<Option<u32>>()?;
    let mut at = 12;
    for _ in 0..number(message, 4)? {
        let (name, next) = read_name(message, at)?;
        out.questions.push((name, number(message, next)?));
        at = next + 4;
    }
    for _ in 0..count {
        let (record, next) = read_record(message, at)?;
        out.records.push(record);
        at = next;
    }
    Some(out)
}

pub fn asks_for_us(m: &Message) -> bool {
    !m.is_response && m.questions.iter().any(|(name, kind)| name.eq_ignore_ascii_case(SERVICE) && matches!(*kind, PTR | ANY))
}

/// The hosts that an answer names, with where each is; whoever is told says how it was found.
pub fn hosts_heard(message: &[u8], from: Ipv4Addr) -> Vec<(Ipv4Addr, FoundHost)> {
    let Some(m) = parse(message).filter(|m| m.is_response) else { return vec![] };
    let mut out = vec![];
    for r in &m.records {
        let Data::Ptr(instance) = &r.data else { continue };
        if !r.name.eq_ignore_ascii_case(SERVICE) {
            continue;
        }
        let its = || m.records.iter().filter(|r| r.name.eq_ignore_ascii_case(instance));
        let port = its().find_map(|r| if let Data::Srv(port) = r.data { Some(port) } else { None });
        let texts = its().find_map(|r| if let Data::Txt(texts) = &r.data { Some(texts) } else { None });
        let (Some(port), Some(texts)) = (port, texts) else { continue };
        let text = |key: &str| texts.iter().rev().find(|(k, _)| k == key).and_then(|(_, v)| some(v));
        let Some(id) = text("id") else { continue };
        let ip = text("address").and_then(|a| a.parse().ok()).unwrap_or(from);
        let host = FoundHost {
            name: text("name").unwrap_or_else(|| id.clone()),
            host_id: Some(id),
            url: format!("http://{ip}:{port}"),
            version: text("v"),
            protocol: text("proto").and_then(|p| p.parse().ok()),
            ..FoundHost::default()
        };
        out.push((ip, host));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FROM: Ipv4Addr = Ipv4Addr::new(10, 0, 0, 7);

    #[test]
    fn an_answer_names_its_host() {
        let ad = Ad { host_id: "0123456789".into(), host_name: "my.box".into(), port: 7879, version: "1.2".into(), protocol: 1, ..Ad::default() };
        let heard = hosts_heard(&response(&ad, &[FROM], 7), FROM);
        let [(ip, host)] = heard.as_slice() else { panic!("{heard:?}") };
        assert_eq!((*ip, host.url.as_str(), host.name.as_str(), host.host_id.as_deref()), (FROM, "http://10.0.0.7:7879", "my.box", Some("0123456789")));
        assert_eq!((host.version.as_deref(), host.protocol), (Some("1.2"), Some(1)));
        let elsewhere = Ad { address: Some(Ipv4Addr::new(192, 168, 1, 2)), ..ad };
        assert_eq!(hosts_heard(&response(&elsewhere, &[], 0), FROM)[0].1.url, "http://192.168.1.2:7879");
        assert!(hosts_heard(&query(1), FROM).is_empty());
    }

    #[test]
    fn only_a_question_for_huntaway_is_answered() {
        assert!(asks_for_us(&parse(&query(3)).unwrap()));
        let other = String::from_utf8(query(0)).unwrap().replace("_huntaway", "_otherone");
        assert!(!asks_for_us(&parse(other.as_bytes()).unwrap()));
        assert!(!asks_for_us(&parse(&response(&Ad::default(), &[], 0)).unwrap()));
        for bad in [&b""[..], b"x", &query(1)[..20], &[b'x'; 600]] {
            assert!(parse(bad).is_none(), "{bad:?}");
        }
        // A name that goes on where it began.
        let mut looped = vec![];
        numbers(&mut looped, &[0, 0, 1, 0, 0, 0, 0xc00c, PTR, 1]);
        assert!(parse(&looped).is_none());
    }
}
