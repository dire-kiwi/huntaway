//! Ported from apps/mobile/src/logic/connect.ts.

use std::net::Ipv4Addr;

use crate::{BoardLink, FoundBoard};

pub const BOARD_PORT: u16 = 7879;
const PIN_DIGITS: usize = 6;
/// Tells that a board pairs by PIN (`Capability.devicePairing`).
const DEVICE_PAIRING: &str = "device_pairing";
const NOT_AN_ADDRESS: &str = "That isn't an address.";

/// Reads what a person typed or pasted: a board's link with its token, or a bare address.
pub fn parse_board_link(text: &str) -> Result<BoardLink, String> {
    let given = text.trim();
    if given.is_empty() {
        return Err("Give the board's address.".into());
    }
    if given.contains(char::is_whitespace) {
        return Err(NOT_AN_ADDRESS.into());
    }
    let (scheme, rest) = match given.split_once("://") {
        Some((scheme, rest)) if is_scheme(scheme) => (scheme.to_ascii_lowercase(), rest),
        _ => ("http".into(), given),
    };
    if scheme != "http" && scheme != "https" {
        return Err("A board's address starts with http:// or https://.".into());
    }
    let (host, rest) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    if host.is_empty() {
        return Err("That address has no host.".into());
    }
    if !is_host(host) {
        return Err(NOT_AN_ADDRESS.into());
    }
    let before_hash = rest.split('#').next().unwrap_or("");
    let query = before_hash.split_once('?').map_or("", |(_, query)| query);
    Ok(BoardLink { url: format!("{scheme}://{}", host.to_lowercase()), token: token_in(query) })
}

fn is_scheme(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic()) && text.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

fn is_host(host: &str) -> bool {
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => match rest.split_once(']') {
            Some((name, port)) if !name.is_empty() && name.chars().all(|c| c.is_ascii_hexdigit() || ":.".contains(c)) => (name, port),
            _ => return false,
        },
        None => host.split_at(host.find(':').unwrap_or(host.len())),
    };
    let named = host.starts_with('[') || (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "._~%-".contains(c)));
    named && (port.is_empty() || port.strip_prefix(':').is_some_and(|port| digits(port, 5).is_some_and(|n| n <= 65_535)))
}

fn digits(text: &str, most: usize) -> Option<u32> {
    if text.is_empty() || text.len() > most || !text.bytes().all(|b| b.is_ascii_digit()) { None } else { text.parse().ok() }
}

fn token_in(query: &str) -> String {
    query
        .split('&')
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
        .find(|(name, _)| *name == "token")
        .map_or(String::new(), |(_, value)| percent_decoded(&value.replace('+', " ")).unwrap_or_else(|| value.into()))
}

/// `text` as a value of an address' query.
pub fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.extend([b >> 4, b & 15].map(|half| char::from(b"0123456789ABCDEF"[usize::from(half)])));
        }
    }
    out
}

fn percent_decoded(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let hex = |b: Option<u8>| char::from(b?).to_digit(16);
        out.push(u8::try_from(hex(bytes.next())? * 16 + hex(bytes.next())?).ok()?);
    }
    String::from_utf8(out).ok()
}

/// Whether the token would cross a network in the clear.
pub fn insecure(url: &str) -> bool {
    let Some(host) = url.strip_prefix("http://") else { return false };
    let name = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    !["localhost", "127.0.0.1", "[::1]", "10.0.2.2"].contains(&name)
}

pub fn is_private_lan(ip: &str) -> bool {
    ip.trim().parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_private())
}

/// The other addresses of `ip`'s /24, nearest first.
pub fn neighbours(ip: &str) -> Vec<String> {
    let Some([a, b, c, own]) = ip.trim().parse::<Ipv4Addr>().ok().filter(Ipv4Addr::is_private).map(|ip| ip.octets()) else {
        return Vec::new();
    };
    let mut last: Vec<u8> = (1..=254).filter(|d| *d != own).collect();
    last.sort_by_key(|d| (d.abs_diff(own), *d));
    last.into_iter().map(|d| format!("{a}.{b}.{c}.{d}")).collect()
}

pub fn candidates(ip: Option<&str>, extra: &[String], port: u16) -> Vec<String> {
    let mut hosts = Vec::new();
    for host in extra.iter().cloned().chain(ip.map(neighbours).unwrap_or_default()) {
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    hosts.into_iter().map(|host| format!("http://{host}:{port}")).collect()
}

pub fn parse_port(text: &str) -> Option<u16> {
    digits(text.trim(), 5).and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0)
}

pub fn pin_of(text: &str) -> Option<String> {
    let pin: String = text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (pin.len() == PIN_DIGITS && pin.bytes().all(|b| b.is_ascii_digit())).then_some(pin)
}

/// The board that answered `health` at `url`, or nothing if that wasn't a board's answer.
pub(crate) fn found_board(url: &str, health: &serde_json::Value) -> Option<FoundBoard> {
    let host_id = health.get("host_id")?.as_str()?.to_owned();
    let bare = || url.trim_start_matches("http://").trim_start_matches("https://").to_owned();
    Some(FoundBoard {
        url: url.into(),
        name: health.get("name").and_then(|n| n.as_str()).map_or_else(bare, str::to_owned),
        host_id,
        pairs: health.get("capabilities").and_then(|c| c.as_array()).is_some_and(|c| c.iter().any(|c| c == DEVICE_PAIRING)),
    })
}

/// Adds a board that isn't there yet; one that answered at two addresses stays under the first.
pub(crate) fn add_found(found: &mut Vec<FoundBoard>, board: FoundBoard) -> bool {
    let new = found.iter().all(|f| f.host_id != board.host_id);
    if new {
        found.push(board);
    }
    new
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_links_bare_addresses_and_ipv6_and_rejects_the_rest() {
        let link = |url: &str, token: &str| Ok(BoardLink { url: url.into(), token: token.into() });
        let no = |why: &str| Err(why.to_owned());
        assert_eq!(parse_board_link("http://my-box:7878/?token=abc%2Fdef"), link("http://my-box:7878", "abc/def"));
        assert_eq!(parse_board_link("  192.168.1.5:7878 "), link("http://192.168.1.5:7878", ""));
        assert_eq!(parse_board_link("https://Board.example.ts.net/"), link("https://board.example.ts.net", ""));
        assert_eq!(parse_board_link("http://[::1]:7879/board#x"), link("http://[::1]:7879", ""));
        assert_eq!(parse_board_link("http://box/a?b=1&token=x%zz#token=no"), link("http://box", "x%zz"));
        assert_eq!(parse_board_link(""), no("Give the board's address."));
        assert_eq!(parse_board_link("ftp://box"), no("A board's address starts with http:// or https://."));
        assert_eq!(parse_board_link("http://"), no("That address has no host."));
        for bad in ["http://box:99999", "two words", "://box", "http://[::1", "http://a@b"] {
            assert_eq!(parse_board_link(bad), no("That isn't an address."), "{bad}");
        }
    }

    #[test]
    fn detects_insecure_http() {
        let urls = ["http://box:7878", "https://box", "http://127.0.0.1:7878", "http://10.0.2.2:7878", "http://[::1]"];
        assert_eq!(urls.map(insecure), [true, false, false, false, false]);
    }

    #[test]
    fn asks_private_neighbours_nearest_first() {
        let n = neighbours("192.168.1.20");
        assert_eq!(n.len(), 253);
        assert_eq!(n[..3], ["192.168.1.19", "192.168.1.21", "192.168.1.18"]);
        for skip in ["192.168.1.20", "192.168.1.0", "192.168.1.255"] {
            assert!(!n.contains(&skip.to_owned()));
        }
        for ip in ["100.101.102.103", "8.8.8.8", "0.0.0.0", "192.168.1", "fe80::1"] {
            assert!(neighbours(ip).is_empty());
        }
        assert_eq!(["10.0.0.5", "172.16.3.4", "172.31.0.1", "192.168.0.9"].map(is_private_lan), [true; 4]);
        assert_eq!(["172.32.0.1", "172.15.0.1", "192.169.0.1", "100.64.0.1"].map(is_private_lan), [false; 4]);
    }

    #[test]
    fn builds_candidates_and_reads_ports_and_pins() {
        let urls = candidates(Some("10.0.2.15"), &["10.0.2.2".into(), "127.0.0.1".into()], BOARD_PORT);
        assert_eq!(urls[..2], ["http://10.0.2.2:7879", "http://127.0.0.1:7879"]);
        assert_eq!(urls.iter().filter(|u| *u == "http://10.0.2.2:7879").count(), 1);
        assert_eq!(candidates(None, &["127.0.0.1".into()], 8080), ["http://127.0.0.1:8080"]);
        assert_eq!([" 7879 ", "0", "70000", "x"].map(parse_port), [Some(7879), None, None, None]);
        let pins = ["123 456", "123-456", "12345", "abcdef", "1234567"].map(pin_of);
        assert_eq!(pins, [Some("123456".to_owned()), Some("123456".to_owned()), None, None, None]);
    }

    #[test]
    fn names_found_boards_and_keeps_each_once() {
        let mut health = json!({ "ok": true, "host_id": "h1", "version": "1", "capabilities": ["device_pairing"], "name": "studio" });
        let studio = FoundBoard { url: "http://10.0.0.2:7879".into(), name: "studio".into(), host_id: "h1".into(), pairs: true };
        assert_eq!(found_board("http://10.0.0.2:7879", &health), Some(studio.clone()));
        health["capabilities"] = json!([]);
        health.as_object_mut().unwrap().remove("name");
        let older = found_board("http://10.0.0.2:7879", &health).unwrap();
        assert_eq!((older.name.as_str(), older.pairs), ("10.0.0.2:7879", false));
        assert_eq!(found_board("http://10.0.0.3", &json!({ "hello": 1 })), None);
        let mut found = Vec::new();
        assert!(add_found(&mut found, studio.clone()));
        assert!(!add_found(&mut found, FoundBoard { url: "http://127.0.0.1:7879".into(), ..studio.clone() }));
        assert_eq!(found, [studio]);
    }
}
