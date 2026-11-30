//! What `/proc` says, read as text (apps/server/src/runs/devServers/proc.ts; huntaway's agent/servers.ts): the
//! listening sockets of `/proc/net/tcp` and `tcp6`, the task a process's environment names, and a process's parent and
//! group. Plain functions; [`super::DevServers`] reads the files.

use std::collections::{HashMap, HashSet};

use huntaway_protocol::contracts::TaskServer;

use crate::leftovers::{LeftoverProc, server_words, shim_of};

/// The variable naming the task in its agents' environment, which the processes they start inherit.
pub const TASK_ENV: &str = "HUNTAWAY_TASK_ID";

/// A listening socket: its inode, address and port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listening {
    pub inode: String,
    pub address: String,
    pub port: i64,
}

/// `s` cut into pieces of `n` characters (a short piece at the end is left out).
fn chunks(s: &str, n: usize) -> Vec<&str> {
    let mut out = vec![];
    let mut i = 0;
    while i + n <= s.len() {
        match s.get(i..i + n) {
            Some(c) => out.push(c),
            None => break,
        }
        i += n;
    }
    out
}

/// JavaScript's `parseInt(x, 16)` of hex digits (NaN as 0).
fn hex(x: &str) -> i64 {
    let digits: String = x.chars().take_while(char::is_ascii_hexdigit).collect();
    i64::from_str_radix(&digits, 16).unwrap_or(0)
}

/// `0100007F` (little-endian IPv4) or the 32 hex digits of an IPv6 address in /proc/net/tcp6, as text.
pub fn address(h: &str) -> String {
    if h.len() == 8 {
        let b: Vec<i64> = chunks(h, 2).into_iter().map(hex).collect();
        return format!("{}.{}.{}.{}", b[3], b[2], b[1], b[0]);
    }
    // Four little-endian 32-bit words.
    let lower = h.to_lowercase();
    let words: String = chunks(&lower, 8)
        .into_iter()
        .map(|w| chunks(w, 2).into_iter().rev().collect::<String>())
        .collect();
    let groups: Vec<String> = chunks(&words, 4)
        .into_iter()
        .map(|g| {
            let t = g.trim_start_matches('0');
            if t.is_empty() && !g.is_empty() {
                "0".to_owned()
            } else {
                t.to_owned()
            }
        })
        .collect();
    let text = groups.join(":");
    if text == "0:0:0:0:0:0:0:0" {
        return "::".into();
    }
    if text == "0:0:0:0:0:0:0:1" {
        return "::1".into();
    }
    if let Some(rest) = text.strip_prefix("0:0:0:0:0:ffff:")
        && let Some((a, b)) = rest.split_once(':')
        && !a.is_empty()
        && !b.is_empty()
        && a.chars().chain(b.chars()).all(|c| c.is_ascii_hexdigit())
    {
        let (hi, lo) = (hex(a), hex(b));
        return format!("{}.{}.{}.{}", hi >> 8, hi & 255, lo >> 8, lo & 255);
    }
    text
}

/// The listening sockets in a `/proc/net/tcp`-style table.
pub fn parse_tcp(text: &str) -> Vec<Listening> {
    let mut out = vec![];
    for line in text.split('\n').skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        // sl local_address rem_address st tx:rx tr:when retrnsmt uid timeout inode
        if f.len() < 10 || f[3] != "0A" {
            continue;
        }
        let mut parts = f[1].split(':');
        let (Some(addr), Some(port)) = (parts.next(), parts.next()) else {
            continue;
        };
        if addr.is_empty() || port.is_empty() {
            continue;
        }
        out.push(Listening {
            inode: f[9].to_owned(),
            address: address(addr),
            port: hex(port),
        });
    }
    out
}

/// The task a process's environment names ([`TASK_ENV`]), if any.
pub fn task_of(environ: &str) -> Option<String> {
    let prefix = format!("{TASK_ENV}=");
    for kv in environ.split('\0') {
        if let Some(v) = kv.strip_prefix(&prefix) {
            return (!v.is_empty()).then(|| v.to_owned());
        }
    }
    None
}

/// What `/proc/<pid>/stat` says of a process: its parent, process group and session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    pub ppid: i32,
    pub pgid: i32,
    pub sid: i32,
}

pub fn parse_stat(text: &str) -> Option<Stat> {
    // The command (field 2) is in parentheses and may hold spaces.
    let from = text.rfind(')').map(|i| i + 2).unwrap_or(1);
    let f: Vec<&str> = text.get(from..).unwrap_or("").split(' ').collect();
    // `Number("")` is 0.
    let num = |i: usize| -> Option<i32> {
        let s = f.get(i)?.trim();
        if s.is_empty() {
            Some(0)
        } else {
            s.parse().ok()
        }
    };
    Some(Stat {
        ppid: num(1)?,
        pgid: num(2)?,
        sid: num(3)?,
    })
}

/// A process as [`shells_serve`] sees it: its parent, its session, and the socket inodes it has open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionProc {
    pub pid: i32,
    pub ppid: i32,
    pub sid: i32,
    pub sockets: Vec<String>,
}

/// Whether every background shell of the agent `agent` is a server (HA-409): Claude Code starts each in a session of
/// its own, a child of the agent that leads it, and a server is one whose session has a process listening on a TCP
/// port (one of `listening`'s inodes). False with none.
pub fn shells_serve(procs: &[SessionProc], listening: &HashSet<String>, agent: i32) -> bool {
    let shells: HashSet<i32> = procs
        .iter()
        .filter(|p| p.ppid == agent && p.sid == p.pid)
        .map(|p| p.pid)
        .collect();
    if shells.is_empty() {
        return false;
    }
    let serving: HashSet<i32> = procs
        .iter()
        .filter(|p| shells.contains(&p.sid) && p.sockets.iter().any(|i| listening.contains(i)))
        .map(|p| p.sid)
        .collect();
    serving.len() == shells.len()
}

/// A process's command line from `/proc/<pid>/cmdline`, its arguments joined, cut to 200 characters.
pub fn command_line(cmdline: &str) -> String {
    let c = cmdline
        .split('\0')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if c.chars().count() > 200 {
        format!("{}…", c.chars().take(199).collect::<String>())
    } else {
        c
    }
}

/// The socket inode a `/proc/<pid>/fd/<n>` link names, if it is a socket.
pub fn socket_inode(link: &str) -> Option<String> {
    let inner = link.strip_prefix("socket:[")?.strip_suffix(']')?;
    (!inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit())).then(|| inner.to_owned())
}

/// `s` shown shared with tailcat since `forwarded` (HE-83), or not shared for None.
pub fn shared_since(s: &TaskServer, forwarded: Option<&str>) -> TaskServer {
    TaskServer {
        forwarded: forwarded.map(str::to_owned),
        ..s.clone()
    }
}

/// Whether a server on `host` is reached as localhost (what tailcat proxies to, HE-85): on loopback, or on every
/// address.
pub fn on_localhost(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "::1" | "0.0.0.0" | "::")
}

/// What a task shows after a scan found `found`, given what it showed (`before`): when each was first seen kept, one per
/// port (HE-85: of a port's, one reached as localhost if there is one), by port, and whether its port is shared with
/// tailcat (`forwarded`). None when nothing changed.
pub fn shown(before: &[TaskServer], found: &[TaskServer]) -> Option<Vec<TaskServer>> {
    let all: Vec<TaskServer> = found
        .iter()
        .map(|f| {
            let old = before.iter().find(|b| b.port == f.port && b.pid == f.pid);
            let forwarded = before
                .iter()
                .find(|b| b.port == f.port)
                .and_then(|b| b.forwarded.as_deref());
            let base = match old {
                None => f.clone(),
                Some(o) => TaskServer {
                    since: o.since.clone(),
                    ..f.clone()
                },
            };
            shared_since(&base, forwarded)
        })
        .collect();
    let mut list: Vec<TaskServer> = all
        .iter()
        .enumerate()
        .filter(|(i, f)| {
            let pick = all
                .iter()
                .position(|g| g.port == f.port && on_localhost(&g.address))
                .or_else(|| all.iter().position(|g| g.port == f.port));
            pick == Some(*i)
        })
        .map(|(_, f)| f.clone())
        .collect();
    list.sort_by_key(|s| s.port);
    let same = list.len() == before.len() && list.iter().zip(before).all(|(a, b)| a == b);
    (!same).then_some(list)
}

/// Of `procs`, those a done or deleted task's agents left running (HA-409): whose environment names `task` (by pid,
/// `task_of_pid`), but never the board (`me`), what it descends from or what it started; nor a board's server or an
/// ia-shim, or anything under one, nor `own` (the task's live runs' agents and shims).
pub fn left_running(
    procs: &[LeftoverProc],
    task_of_pid: &HashMap<i32, Option<String>>,
    task: &str,
    me: i32,
    own: &HashSet<i32>,
) -> Vec<LeftoverProc> {
    let by_pid: HashMap<i32, &LeftoverProc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut mine = HashSet::new();
    let mut p = me;
    for _ in 0..64 {
        if p <= 1 {
            break;
        }
        mine.insert(p);
        p = by_pid.get(&p).map(|q| q.ppid).unwrap_or(0);
    }
    let mut guarded: HashSet<i32> = procs
        .iter()
        .filter(|p| server_words(p).is_some() || shim_of(p).is_some())
        .map(|p| p.pid)
        .collect();
    guarded.insert(me);
    let under = |p: &LeftoverProc| {
        let mut q = Some(p);
        for _ in 0..64 {
            let Some(r) = q else { break };
            if r.pid <= 1 {
                break;
            }
            if guarded.contains(&r.pid) {
                return true;
            }
            q = by_pid.get(&r.ppid).copied();
        }
        false
    };
    procs
        .iter()
        .filter(|p| {
            task_of_pid.get(&p.pid).and_then(|t| t.as_deref()) == Some(task)
                && !mine.contains(&p.pid)
                && !own.contains(&p.pid)
                && !under(p)
        })
        .cloned()
        .collect()
}
