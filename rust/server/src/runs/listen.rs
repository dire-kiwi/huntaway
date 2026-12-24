//! Which programs listen on a port, as Linux's `/proc` has it: a computer without one has none to tell.

use std::collections::HashSet;
use std::fs;

pub const SUPPORTED: bool = cfg!(target_os = "linux");

#[derive(Clone, Debug, PartialEq)]
pub struct Listening {
    pub inode: String,
    pub address: String,
    pub port: u16,
}

/// An address as `/proc/net/tcp` writes it: the words of it in this computer's byte order.
fn address(hex: &str) -> Option<String> {
    let words: Vec<u32> = hex.as_bytes().chunks(8).map(|w| u32::from_str_radix(std::str::from_utf8(w).ok()?, 16).ok()).collect::<Option<_>>()?;
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    if let Ok(four) = <[u8; 4]>::try_from(bytes.as_slice()) {
        return Some(std::net::Ipv4Addr::from(four).to_string());
    }
    let six = std::net::Ipv6Addr::from(<[u8; 16]>::try_from(bytes.as_slice()).ok()?);
    Some(six.to_ipv4_mapped().map_or_else(|| six.to_string(), |four| four.to_string()))
}

pub fn parse_tcp(text: &str) -> Vec<Listening> {
    let one = |line: &str| {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (at, port) = f.get(1).filter(|_| f.len() >= 10 && f[3] == "0A")?.split_once(':')?;
        Some(Listening { inode: f[9].to_owned(), address: address(at)?, port: u16::from_str_radix(port, 16).ok()? })
    };
    text.lines().skip(1).filter_map(one).collect()
}
pub fn listening() -> Vec<Listening> {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().flat_map(|f| parse_tcp(&fs::read_to_string(f).unwrap_or_default())).collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub group: u32,
    pub session: u32,
}
fn parse_stat(pid: u32, text: &str) -> Option<Proc> {
    let mut f = text.get(text.rfind(')')? + 2..)?.split(' ').skip(1).map(|n| n.parse().ok());
    Some(Proc { pid, parent: f.next()??, group: f.next()??, session: f.next()?? })
}
pub fn processes() -> Vec<Proc> {
    let pids = fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    pids.filter_map(|pid| parse_stat(pid, &fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)).collect()
}
/// The sockets a process has open.
pub fn sockets(pid: u32) -> Vec<String> {
    let links = fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten().filter_map(|e| fs::read_link(e.path()).ok());
    links.filter_map(|to| Some(to.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned())).collect()
}

/// Whether each of the agent's own shells, which are sessions of their own, has a program that listens.
pub fn shells_listen(agent: u32) -> bool {
    let open: HashSet<String> = listening().into_iter().map(|l| l.inode).collect();
    let all = processes();
    let shells: HashSet<u32> = all.iter().filter(|p| p.parent == agent && p.session == p.pid).map(|p| p.pid).collect();
    let serves = |shell: &u32| all.iter().filter(|p| p.session == *shell).any(|p| sockets(p.pid).iter().any(|s| open.contains(s)));
    !shells.is_empty() && shells.iter().all(serves)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        assert_eq!(address("0100007F").as_deref(), Some("127.0.0.1"));
        assert_eq!(address("00000000000000000000000001000000").as_deref(), Some("::1"));
        assert_eq!(address("0000000000000000FFFF00000100007F").as_deref(), Some("127.0.0.1"));
        assert_eq!(address("nonsense"), None);
    }

    #[test]
    fn a_table_of_sockets() {
        let text = "  sl  local_address rem_address   st tx rx tr tm->when retrnsmt   uid  timeout inode\n\
             0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0 100 0 0 10 0\n\
             1: 0100007F:1F91 0100007F:C350 01 00000000:00000000 00:00000000 00000000  1000        0 12346 1 0 20 4 30 10 -1\n";
        assert_eq!(parse_tcp(text), [Listening { inode: "12345".into(), address: "127.0.0.1".into(), port: 8080 }]);
        let stat = parse_stat(7, "7 (a) b) S 1 7 7 0 -1");
        assert_eq!(stat, Some(Proc { pid: 7, parent: 1, group: 7, session: 7 }));
    }
}
