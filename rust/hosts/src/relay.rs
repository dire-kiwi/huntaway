//! The relay (apps/server/src/hosts/Relay.ts; docs/plan/08-hosts.md, Relay, The mesh): a client asks its hub for a
//! ticket to another host, then opens `/api/relay/<ticket>`; the hub asks that host's connection for a socket and pipes
//! the two until either closes, never decoding what passes. A ticket is single-use, good for a minute and bound to the
//! session that asked: the relayed socket carries that session's scopes (never `link`), sealed for the host, for 12
//! hours at most. A host that dialled in asks for a ticket to this hub itself (`link.ticket`), while this hub's link to
//! it has its Mesh switch on.
//!
//! A ticket given for a session that came over a link (a `Self` one, or one asked for under a session with `via_link`)
//! holds while that link's connection does (`Guard`): its relay ends when that connection goes, or when the link's Mesh
//! switch is turned off for a host that dialled in.
//!
//! A host the mesh reaches through a neighbour (`Mesh.through`) is reached by a ticket of that neighbour's, asked for on
//! this host's connection to it (`hub.hosts.openRelay` with `as`). A paired device's relays end when it is unpaired.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use huntaway_protocol::contracts::{
    AssertedSession, AssertedSessionKind, ConflictReason, Scope as WireScope,
};
use huntaway_protocol::errors::RpcError;
use huntaway_protocol::session::{BOARD_SCOPES, Scope, Session, SessionKind};
use huntaway_store::rows::link::LinkMode;

use crate::connections::{Connections, Live, Via, random_hex, shared_with, stream_path};
use crate::devices::Devices;
use crate::mesh::Mesh;
use crate::pipe::End;
use crate::seal::{now_ms, scope_of, wire_kind, wire_scope};

/// How long a ticket waits to be used.
pub const TICKET_LIFE: Duration = Duration::from_secs(60);
/// How long a relayed socket's session lasts; the client dials again with a new ticket after.
pub const RELAYED: Duration = Duration::from_secs(12 * 3600);
/// How long a session this hub gives a host that dialled in may last.
const LINKED: Duration = Duration::from_secs(7 * 24 * 3600);

/// What a client may reach through the relay (`PATH`): a host's RPC, or a terminal, a task's browser or a language
/// server by its ticket.
pub fn relayable(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/api/") else {
        return false;
    };
    let ticket = |t: &str| {
        !t.is_empty()
            && t.len() <= 200
            && t.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    };
    rest == "rpc"
        || ["terminal/", "browser/", "lsp/"]
            .iter()
            .any(|p| rest.strip_prefix(p).is_some_and(ticket))
}

#[derive(Clone)]
enum Target {
    /// A host this hub links.
    Link(String),
    /// This hub itself, for the host that dialled in over `via`.
    Own { via: String },
    /// A host the mesh reaches through the neighbour `hop`.
    Mesh { host: String, hop: String },
}

/// The link a ticket's session came over, and its connection then.
#[derive(Clone)]
struct Guard {
    link: String,
    live: Arc<Live>,
}

#[derive(Clone)]
struct Ticket {
    target: Target,
    path: String,
    session: AssertedSession,
    expires: i64,
    guard: Option<Guard>,
    /// The device paired here that asked for it (HE-91): its relay ends when the device is unpaired.
    device: Option<String>,
}

/// The client a neighbour relays for (`as`): its session as that neighbour has it.
#[derive(Debug, Clone)]
pub struct RelayedFor {
    pub kind: SessionKind,
    pub scopes: Vec<Scope>,
    pub device_id: Option<String>,
}

/// The session a ticket asserts for the client `session` asks for, until `exp` (`assertedFor`). `as` only ever
/// narrows: the client's session gets no more than the asker's own scopes, and never `link`. A device stays itself.
pub fn asserted_for(session: &Session, relayed: Option<&RelayedFor>, exp: i64) -> AssertedSession {
    let own = RelayedFor {
        kind: session.kind,
        scopes: session.scopes.clone(),
        device_id: session.device_id.clone(),
    };
    let who = if session.kind == SessionKind::Device {
        RelayedFor {
            scopes: relayed
                .map(|r| r.scopes.clone())
                .unwrap_or_else(|| own.scopes.clone()),
            ..own
        }
    } else {
        relayed.cloned().unwrap_or(own)
    };
    AssertedSession {
        kind: if who.kind == SessionKind::Link {
            AssertedSessionKind::Board
        } else {
            wire_kind(who.kind)
        },
        scopes: who
            .scopes
            .iter()
            .filter(|s| **s != Scope::Link && session.has(**s))
            .map(|s| wire_scope(*s))
            .collect(),
        device_id: if who.kind == SessionKind::Device {
            who.device_id
        } else {
            None
        },
        exp,
    }
}

/// A relay a client may now open: the socket to the host, and when its session ends.
pub struct Opened {
    conns: Arc<Connections>,
    devices: Arc<Devices>,
    ticket: Ticket,
    pub expires: i64,
}

impl Opened {
    /// The socket to the host.
    pub async fn end(&self) -> Result<End, RpcError> {
        match &self.ticket.target {
            Target::Link(host) => {
                let live = self.conns.live(host)?;
                self.conns
                    .open(&live, &self.ticket.path, &self.ticket.session)
                    .await
            }
            Target::Own { via } => {
                self.conns
                    .self_socket(&self.ticket.path, &self.ticket.session, via)
                    .await
            }
            Target::Mesh { host, hop } => self.through_hop(host, hop).await,
        }
    }

    /// The socket to a mesh host: a ticket of the neighbour's, then its `/api/relay/<ticket>` on this hub's way to it.
    async fn through_hop(&self, host: &str, hop: &str) -> Result<End, RpcError> {
        let live = self.conns.live(hop)?;
        let t = &self.ticket.session;
        let kind = if t.kind == AssertedSessionKind::Device {
            "device"
        } else {
            "board"
        };
        let ask = serde_json::json!({
            "host_id": host,
            "path": self.ticket.path,
            "as": { "kind": kind, "scopes": t.scopes, "device_id": t.device_id },
        });
        let offline = || RpcError::HostOffline {
            host_id: host.to_owned(),
            host_name: host.to_owned(),
        };
        let answer = live
            .client
            .call_value("hub.hosts.openRelay", ask)
            .await
            .map_err(|_| offline())?;
        let ticket = answer
            .get("ticket")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(offline)?;
        self.conns
            .open(&live, &format!("/api/relay/{ticket}"), t)
            .await
    }

    /// Resolves once the relay must end before it expires: the link its session came over went, or no longer lets it
    /// in, or the device it is for was unpaired.
    pub async fn revoked(&self) {
        match &self.ticket.device {
            None => self.guard_gone().await,
            Some(device) => tokio::select! {
                _ = self.guard_gone() => {}
                _ = self.devices.revoked(device) => {}
            },
        }
    }

    async fn guard_gone(&self) {
        let Some(guard) = &self.ticket.guard else {
            return std::future::pending().await;
        };
        let mut changes = self.conns.changes();
        loop {
            if !holds(&self.conns, guard) {
                return;
            }
            if changes.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    }
}

/// Whether `guard`'s connection is still its link's, and the link still lets it in.
fn holds(conns: &Connections, guard: &Guard) -> bool {
    conns
        .live(&guard.link)
        .is_ok_and(|now| Arc::ptr_eq(&now, &guard.live))
        && shared_with(guard.live.via, conns.row(&guard.link).as_ref())
}

pub struct Relay {
    conns: Arc<Connections>,
    mesh: Arc<Mesh>,
    devices: Arc<Devices>,
    tickets: Mutex<HashMap<String, Ticket>>,
}

impl Relay {
    pub fn new(conns: Arc<Connections>, mesh: Arc<Mesh>, devices: Arc<Devices>) -> Relay {
        Relay {
            conns,
            mesh,
            devices,
            tickets: Mutex::default(),
        }
    }

    fn issue(
        &self,
        target: Target,
        path: &str,
        session: AssertedSession,
        guard: Option<Guard>,
        device: Option<String>,
    ) -> String {
        let now = now_ms();
        let ticket = random_hex(32);
        let mut all = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        // Expired tickets go as new ones come.
        all.retain(|_, t| t.expires > now);
        all.insert(
            ticket.clone(),
            Ticket {
                target,
                path: path.to_owned(),
                session,
                expires: now + TICKET_LIFE.as_millis() as i64,
                guard,
                device,
            },
        );
        ticket
    }

    /// The guard for a ticket `session` asks for: the connection of the link it came over, if any. One that came over a
    /// host's dial-in is refused unless that link lets it in.
    fn guard_of(&self, session: &Session) -> Result<Option<Guard>, RpcError> {
        let Some(via) = &session.via_link else {
            return Ok(None);
        };
        let live = self.conns.live(via).ok();
        let row = self.conns.row(via);
        if row.as_ref().is_some_and(|r| r.mode == LinkMode::Inbound)
            && !live
                .as_ref()
                .is_some_and(|l| shared_with(l.via, row.as_ref()))
        {
            return Err(RpcError::not_found("host", via.clone()));
        }
        Ok(live.map(|live| Guard {
            link: via.clone(),
            live,
        }))
    }

    /// `hub.hosts.openRelay`: a ticket to `host`'s `path` for `session` (or, on a neighbour's own connection, for the
    /// client it relays: `as`).
    pub fn open(
        &self,
        session: &Session,
        host: &str,
        path: &str,
        relayed: Option<&RelayedFor>,
    ) -> Result<String, RpcError> {
        if host == self.conns.parts.host_id {
            return Err(RpcError::invalid(
                "host_id",
                "this host is reached directly, not through the relay",
            ));
        }
        if !relayable(path) {
            return Err(RpcError::invalid(
                "path",
                "only a host's /api/rpc, a terminal, a task's browser or a language server can be relayed",
            ));
        }
        if session.kind == SessionKind::Link && relayed.is_none() {
            return Err(RpcError::Conflict {
                reason: ConflictReason::InUse,
                detail: "a host's own connection is relayed further only for a client of its own"
                    .into(),
            });
        }
        let asserted = asserted_for(session, relayed, now_ms() + RELAYED.as_millis() as i64);
        let guard = self.guard_of(session)?;
        // A device's own session here (not one a link asserts for a device of another board's).
        let device = (session.kind == SessionKind::Device && session.via_link.is_none())
            .then(|| session.device_id.clone())
            .flatten();
        if self.conns.row(host).is_some() {
            let live = self.conns.live(host)?;
            return Ok(self.issue(Target::Link(live.id.clone()), path, asserted, guard, device));
        }
        let Some(hop) = self.mesh.through(host) else {
            return Err(RpcError::not_found("host", host));
        };
        self.conns.live(&hop)?;
        Ok(self.issue(
            Target::Mesh {
                host: host.to_owned(),
                hop,
            },
            path,
            asserted,
            guard,
            device,
        ))
    }

    /// `link.ticket`: a ticket to this host's own `path`, for the host that dialled in on RPC connection `over`.
    pub fn for_dial_in(
        &self,
        over: u64,
        path: &str,
        session: &AssertedSession,
    ) -> Result<String, RpcError> {
        let name = &self.conns.parts.host_name;
        let refused = |reason: String| RpcError::LinkRefused { reason };
        let Some(live) = self
            .conns
            .dial_in_over(over)
            .filter(|l| l.via == Via::DialIn)
        else {
            return Err(refused(format!(
                "{name} gives tickets only to a host that dialled in, on the connection it attached on"
            )));
        };
        let row = self.conns.row(&live.id);
        if !row
            .as_ref()
            .is_some_and(|r| r.mode == LinkMode::Inbound && r.mesh)
        {
            return Err(refused(format!(
                "{name} doesn't let this host reach it back"
            )));
        }
        if !stream_path(path) {
            return Err(refused(format!(
                "{path} isn't something a host is asked for"
            )));
        }
        // What the socket may do is this hub's to say: no more than a board user's scopes, never `link`, and a device's
        // no more than a device's.
        let device = session.kind == AssertedSessionKind::Device;
        let scopes = session
            .scopes
            .iter()
            .filter(|s| {
                let s = scope_of(**s);
                BOARD_SCOPES.contains(&s) && (!device || matches!(s, Scope::Read | Scope::Operate))
            })
            .copied()
            .collect::<Vec<WireScope>>();
        let asserted = AssertedSession {
            kind: if device {
                AssertedSessionKind::Device
            } else {
                AssertedSessionKind::Board
            },
            scopes,
            device_id: if device {
                session.device_id.clone()
            } else {
                None
            },
            exp: session.exp.min(now_ms() + LINKED.as_millis() as i64),
        };
        let guard = Guard {
            link: live.id.clone(),
            live: live.clone(),
        };
        Ok(self.issue(
            Target::Own {
                via: live.id.clone(),
            },
            path,
            asserted,
            Some(guard),
            None,
        ))
    }

    /// Uses up `ticket`: the socket to open, if the ticket is good (none) and its host still connected
    /// (`HostOffline`).
    pub fn take(&self, ticket: &str) -> Result<Option<Opened>, RpcError> {
        let now = now_ms();
        let Some(found) = self
            .tickets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(ticket)
        else {
            return Ok(None);
        };
        if found.expires <= now {
            return Ok(None);
        }
        // Its link's connection gone, or that link no longer letting it in: as good as used.
        if let Some(guard) = &found.guard
            && !holds(&self.conns, guard)
        {
            return Ok(None);
        }
        match &found.target {
            Target::Link(host) => {
                self.conns.live(host)?;
            }
            Target::Mesh { hop, .. } => {
                self.conns.live(hop)?;
            }
            Target::Own { .. } => {}
        }
        Ok(Some(Opened {
            conns: self.conns.clone(),
            devices: self.devices.clone(),
            expires: found.session.exp,
            ticket: found,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(kind: SessionKind, scopes: &[Scope], via: Option<&str>) -> Session {
        Session {
            kind,
            scopes: scopes.to_vec(),
            device_id: (kind == SessionKind::Device).then(|| "d1".to_owned()),
            via_link: via.map(str::to_owned),
        }
    }

    // Relay.test.ts's cases of `assertedFor`.
    #[test]
    fn as_only_ever_narrows_and_never_gives_link() {
        let board = Session::board();
        let a = asserted_for(&board, None, 5);
        assert_eq!(a.kind, AssertedSessionKind::Board);
        assert_eq!(a.scopes.len(), 6);
        assert_eq!(a.exp, 5);
        let link = session(
            SessionKind::Link,
            &[Scope::Read, Scope::Operate, Scope::Link],
            None,
        );
        let wider = RelayedFor {
            kind: SessionKind::Board,
            scopes: vec![Scope::Read, Scope::Admin, Scope::Link],
            device_id: None,
        };
        let a = asserted_for(&link, Some(&wider), 1);
        assert_eq!(a.kind, AssertedSessionKind::Board);
        assert_eq!(a.scopes, vec![WireScope::Read]);
        // A link's own session with no `as` asserts a board user's, never `link`.
        let a = asserted_for(&link, None, 1);
        assert_eq!(
            (a.kind, a.scopes.clone()),
            (
                AssertedSessionKind::Board,
                vec![WireScope::Read, WireScope::Operate]
            )
        );
    }

    #[test]
    fn a_device_stays_itself() {
        let device = session(SessionKind::Device, &[Scope::Read, Scope::Operate], None);
        let posing = RelayedFor {
            kind: SessionKind::Board,
            scopes: vec![Scope::Read, Scope::Admin],
            device_id: Some("other".into()),
        };
        let a = asserted_for(&device, Some(&posing), 1);
        assert_eq!(a.kind, AssertedSessionKind::Device);
        assert_eq!(a.device_id.as_deref(), Some("d1"));
        assert_eq!(a.scopes, vec![WireScope::Read]);
    }

    #[test]
    fn what_a_client_may_reach() {
        assert!(relayable("/api/rpc"));
        assert!(relayable("/api/terminal/t1"));
        assert!(relayable("/api/browser/b"));
        assert!(relayable("/api/lsp/l"));
        assert!(!relayable(&format!("/api/relay/{}", "a".repeat(64))));
        assert!(!relayable("/api/hooks/x"));
    }
}
